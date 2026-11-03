//! Derived data of a kernel [`Mesh`]: face normals, per-corner (smoothed) normals and triangulation,
//! plus [`DerivedCache`], which memoizes them against the mesh's version counters.
//!
//! The results reproduce `PolyMesh::face_normal`, `PolyMesh::corner_normals` and
//! `PolyMesh::triangulate_all` of inca-core bit for bit (same arithmetic in the same order, same
//! smoothing-group walk, same triangles in the same order).
//!
//! # Layout
//!
//! Results are indexed by kernel ids, dead slots included, so they stay valid until the next `gc()`
//! (which bumps the topology version and therefore invalidates the cache):
//! - [`FaceNormals`]: by [`FaceId`]; dead faces hold zero.
//! - [`CornerNormals`]: by [`HalfEdgeId`]; only face half-edges (corners) carry a normal, the rest are zero.
//! - [`Triangulation`]: CSR by [`FaceId`]; triangles are local corner indices `[0, face_len)` into
//!   `face_corners(f)`, exactly like `triangulate_face`.
//!
//! # Cache design
//!
//! `Mesh` carries three version counters ([`Versions`]): `topology` (connectivity, element ids,
//! deletion, gc, new vertices), `positions` and `attributes` (layers and the soft angle). Each is drawn
//! from a process-wide counter, so a counter value names one state of one mesh (a clone shares its
//! source's values until either side is edited), and no per-mesh id is needed: `DerivedCache` stores the
//! counters its entries were computed at and compares them to the mesh it is asked about. A cache is
//! meant for one mesh (or its undo-clones); handing it another mesh just recomputes.
//!
//! | product        | depends on                                  | key                        |
//! |----------------|---------------------------------------------|----------------------------|
//! | face normals   | connectivity, positions                     | `(topology, positions)`    |
//! | triangulation  | connectivity, positions                     | `(topology, positions)`    |
//! | corner normals | face normals, `sharp` layer, `soft_angle`   | `(topology, positions)` + attribute snapshot |
//!
//! Every getter returns an `Arc` of the entry. A repeat call with no edit is a few integer compares
//! and an `Arc` clone (O(1)); the arrays are shared, never copied. An edit invalidates only what
//! depends on it: a position edit keeps nothing (all three read positions), a topology edit likewise,
//! while an attribute edit only reaches the corner normals. The `attributes` counter also moves for
//! UV, material and display-edge edits that corner normals do not read, so on a counter mismatch the
//! corner-normal entry compares its snapshot of `(soft_angle, sharp layer)` with the mesh (an O(edges)
//! slice compare, far cheaper than a recompute) and keeps the entry if they are equal. Corner normals
//! are derived from the cached face normals, so a hard/soft change recomputes the corner pass only.
//!
//! Computation is data-parallel (rayon) from [`PAR_MIN_FACES`] faces up, like the PolyMesh code. Every
//! output slot is produced by exactly one task from read-only inputs and the outputs are collected in
//! index order, so there are no cross-thread float reductions and serial and parallel runs are
//! bit-identical. [`DerivedStats`] counts recomputations (for tests and diagnostics).

use crate::{Mesh, Sharp, Versions};
use crate::{FaceId, HalfEdgeId};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

/// Below this many faces the per-face loops stay serial (rayon overhead dominates).
pub const PAR_MIN_FACES: usize = 4096;

const D2R: f64 = std::f64::consts::PI / 180.0;

#[inline]
fn newell_acc(n: &mut DVec3, a: DVec3, b: DVec3) {
    n.x += (a.y - b.y) * (a.z + b.z);
    n.y += (a.z - b.z) * (a.x + b.x);
    n.z += (a.x - b.x) * (a.y + b.y);
}

/// Newell normal (not normalized, half the area vector) of face `f`.
fn newell_face(m: &Mesh, pos: &[DVec3], f: FaceId) -> DVec3 {
    let start = m.face_he(f);
    let mut n = DVec3::ZERO;
    if start.is_valid() {
        let mut h = start;
        loop {
            let nx = m.next(h);
            newell_acc(&mut n, pos[m.tail(h).idx()], pos[m.tail(nx).idx()]);
            h = nx;
            if h == start {
                break;
            }
        }
    }
    n * 0.5
}

/// Newell normal of a point loop (not normalized).
fn newell_pts(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    let k = pts.len();
    for i in 0..k {
        newell_acc(&mut n, pts[i], pts[(i + 1) % k]);
    }
    n * 0.5
}

// ------------------------------------------------------------------------ face normals

/// Per-face normals.
#[derive(Clone, Debug, Default)]
pub struct FaceNormals {
    raw: Vec<DVec3>,
    unit: Vec<DVec3>,
}

impl FaceNormals {
    /// Compute without a cache.
    pub fn compute(m: &Mesh) -> FaceNormals {
        let pos = m.positions();
        let one = |i: usize| {
            let f = FaceId::new(i);
            if m.is_face_dead(f) {
                (DVec3::ZERO, DVec3::ZERO)
            } else {
                let r = newell_face(m, pos, f);
                (r, r.normalize_or_zero())
            }
        };
        let cap = m.face_capacity();
        let (raw, unit): (Vec<DVec3>, Vec<DVec3>) = if m.n_faces() >= PAR_MIN_FACES { (0..cap).into_par_iter().map(one).unzip() } else { (0..cap).map(one).unzip() };
        FaceNormals { raw, unit }
    }
    /// Unit normal (`normalize_or_zero` of the Newell vector); zero for degenerate or dead faces.
    #[inline]
    pub fn unit(&self, f: FaceId) -> DVec3 {
        self.unit[f.idx()]
    }
    /// The Newell vector (`PolyMesh::face_normal`): the normal scaled by half the face's projected area.
    #[inline]
    pub fn raw(&self, f: FaceId) -> DVec3 {
        self.raw[f.idx()]
    }
    /// All unit normals indexed by `FaceId`.
    pub fn units(&self) -> &[DVec3] {
        &self.unit
    }
    /// All Newell vectors indexed by `FaceId`.
    pub fn raws(&self) -> &[DVec3] {
        &self.raw
    }
}

// ------------------------------------------------------------------------ corner normals

/// Faces already visited while walking around one corner's vertex: a short list scanned linearly
/// (vertex valence is small), spilling into a set for high-valence fans.
#[derive(Default)]
struct Seen {
    list: Vec<u32>,
    set: HashSet<u32>,
}

impl Seen {
    const SPILL: usize = 32;
    fn reset(&mut self, first: u32) {
        self.list.clear();
        if !self.set.is_empty() {
            self.set.clear();
        }
        self.list.push(first);
    }
    fn contains(&self, g: u32) -> bool {
        if self.set.is_empty() {
            self.list.contains(&g)
        } else {
            self.set.contains(&g)
        }
    }
    fn insert(&mut self, g: u32) {
        if self.set.is_empty() {
            self.list.push(g);
            if self.list.len() > Self::SPILL {
                self.set.extend(self.list.drain(..));
            }
        } else {
            self.set.insert(g);
        }
    }
}

/// Per-corner smooth normals.
///
/// Semantics of `PolyMesh::corner_normals`: the normal at a corner is the normalized sum of the unit
/// normals of the faces reached by walking around the corner's vertex across "soft" edges, in both
/// directions, starting with the corner's own face. An edge is soft if its `sharp` entry says `Soft`;
/// hard if `Hard`; for `Auto` (or no `sharp` layer) it is soft when the dot product of the two faces'
/// unit normals is at least `cos(soft_angle) - 1e-9` (`soft_angle` clamped to 0..=180 degrees). The
/// walk stops at boundary edges, at a hard edge, at an already-visited face and, on a non-manifold
/// edge, it continues into the lowest-numbered other face. Degenerate faces have a zero unit normal;
/// a corner whose sum is zero gets a zero normal.
#[derive(Clone, Debug, Default)]
pub struct CornerNormals {
    normals: Vec<DVec3>,
}

impl CornerNormals {
    /// Compute without a cache, from already computed face normals of the same mesh state.
    pub fn compute(m: &Mesh, faces: &FaceNormals) -> CornerNormals {
        let cos_soft = (m.soft_angle().clamp(0.0, 180.0) * D2R).cos();
        let sharp = m.attrs().sharp.as_ref().map(|l| l.as_slice());
        let one = |seen: &mut Seen, i: usize| -> DVec3 {
            let h = HalfEdgeId::new(i);
            if m.is_he_dead(h) || !m.face(h).is_valid() {
                DVec3::ZERO
            } else {
                corner_normal(m, faces.units(), sharp, cos_soft, seen, h)
            }
        };
        let cap = m.half_edge_capacity();
        let normals = if m.n_faces() >= PAR_MIN_FACES {
            (0..cap).into_par_iter().map_init(Seen::default, |seen, i| one(seen, i)).collect()
        } else {
            let mut seen = Seen::default();
            (0..cap).map(|i| one(&mut seen, i)).collect()
        };
        CornerNormals { normals }
    }
    /// Normal of corner `h` (a face half-edge); zero for boundary and dead half-edges.
    #[inline]
    pub fn get(&self, h: HalfEdgeId) -> DVec3 {
        self.normals[h.idx()]
    }
    /// All normals indexed by `HalfEdgeId`.
    pub fn as_slice(&self) -> &[DVec3] {
        &self.normals
    }
}

/// The lowest-numbered face on `e` other than `cur`.
fn other_face(m: &Mesh, e: crate::EdgeId, cur: FaceId) -> Option<FaceId> {
    m.edge_faces(e).filter(|&g| g != cur).min()
}

fn corner_normal(m: &Mesh, unit: &[DVec3], sharp: Option<&[Sharp]>, cos_soft: f64, seen: &mut Seen, h: HalfEdgeId) -> DVec3 {
    let f0 = m.face(h);
    let v = m.tail(h);
    let mut acc = unit[f0.idx()];
    seen.reset(f0.0);
    let p = m.prev(h);
    // [previous neighbour, next neighbour]: (edge to it, its vertex)
    for (mut e, mut via) in [(m.edge(p), m.tail(p)), (m.edge(h), m.tail(m.next(h)))] {
        let mut cur = f0;
        loop {
            let Some(g) = other_face(m, e, cur) else { break };
            if seen.contains(g.0) {
                break;
            }
            let soft = match sharp.map(|s| s[e.idx()]) {
                Some(Sharp::Soft) => true,
                Some(Sharp::Hard) => false,
                _ => unit[cur.idx()].dot(unit[g.idx()]) >= cos_soft - 1e-9,
            };
            if !soft {
                break;
            }
            seen.insert(g.0);
            acc += unit[g.idx()];
            // g's first corner at v, and the edge of g around v that is not the one we came by
            let Some(c) = m.face_corners(g).find(|&c| m.tail(c) == v) else { break };
            let pc = m.prev(c);
            let a = m.tail(pc);
            if a == via {
                via = m.tail(m.next(c));
                e = m.edge(c);
            } else {
                via = a;
                e = m.edge(pc);
            }
            cur = g;
        }
    }
    acc.normalize_or_zero()
}

// ------------------------------------------------------------------------ triangulation

/// Triangles of every face, flat: face `f` owns `tris[off[f]..off[f + 1]]`, each triangle three local
/// corner indices into `face_corners(f)`, in the order of `PolyMesh::triangulate_all`.
#[derive(Clone, Debug, Default)]
pub struct Triangulation {
    off: Vec<u32>,
    tris: Vec<[u32; 3]>,
}

impl Triangulation {
    const CHUNK: usize = 1024;

    /// Compute without a cache.
    pub fn compute(m: &Mesh) -> Triangulation {
        let cap = m.face_capacity();
        let pos = m.positions();
        let chunk = |c: usize| -> (Vec<u32>, Vec<[u32; 3]>) {
            let (lo, hi) = (c * Self::CHUNK, ((c + 1) * Self::CHUNK).min(cap));
            let mut counts = Vec::with_capacity(hi - lo);
            let mut out = Vec::with_capacity((hi - lo) * 2);
            let mut pts: Vec<DVec3> = vec![];
            for i in lo..hi {
                let f = FaceId::new(i);
                let before = out.len();
                if !m.is_face_dead(f) {
                    pts.clear();
                    pts.extend(m.face_verts(f).map(|v| pos[v.idx()]));
                    triangulate_into(&pts, &mut out);
                }
                counts.push((out.len() - before) as u32);
            }
            (counts, out)
        };
        let n_chunks = cap.div_ceil(Self::CHUNK);
        let parts: Vec<(Vec<u32>, Vec<[u32; 3]>)> = if m.n_faces() >= PAR_MIN_FACES { (0..n_chunks).into_par_iter().map(chunk).collect() } else { (0..n_chunks).map(chunk).collect() };
        let total: usize = parts.iter().map(|p| p.1.len()).sum();
        let mut off = Vec::with_capacity(cap + 1);
        let mut tris = Vec::with_capacity(total);
        off.push(0u32);
        for (counts, t) in parts {
            for c in counts {
                off.push(off[off.len() - 1] + c);
            }
            tris.extend(t);
        }
        Triangulation { off, tris }
    }
    /// Triangles of face `f` as local corner indices (empty for dead faces and faces with < 3 corners).
    #[inline]
    pub fn face(&self, f: FaceId) -> &[[u32; 3]] {
        &self.tris[self.off[f.idx()] as usize..self.off[f.idx() + 1] as usize]
    }
    /// All triangles, face after face.
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.tris
    }
    /// Triangle range of each face: `offsets()[f]..offsets()[f + 1]` indexes `triangles()`.
    pub fn offsets(&self) -> &[u32] {
        &self.off
    }
    pub fn len(&self) -> usize {
        self.tris.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }
}

/// Triangulate a planar-ish polygon (`triangulate` of inca-core): convex quads and triangles fan,
/// others go through earcut.
fn triangulate_into(pts: &[DVec3], out: &mut Vec<[u32; 3]>) {
    let n = pts.len();
    if n < 3 {
        return;
    }
    if n == 3 {
        out.push([0, 1, 2]);
        return;
    }
    let nrm = newell_pts(pts).normalize_or_zero();
    if n == 4 {
        // split along the shorter diagonal unless that makes a fold
        let d02 = pts[0].distance_squared(pts[2]);
        let d13 = pts[1].distance_squared(pts[3]);
        let ok = |a: usize, b: usize, c: usize| (pts[b] - pts[a]).cross(pts[c] - pts[a]).dot(nrm) > 0.0;
        let s02 = ok(0, 1, 2) && ok(0, 2, 3);
        let s13 = ok(1, 2, 3) && ok(1, 3, 0);
        if s02 && (d02 <= d13 || !s13) {
            out.extend([[0, 1, 2], [0, 2, 3]]);
        } else if s13 {
            out.extend([[1, 2, 3], [1, 3, 0]]);
        } else {
            out.extend([[0, 1, 2], [0, 2, 3]]);
        }
        return;
    }
    // project to the polygon plane
    let u = if nrm.x.abs() < 0.9 { DVec3::X.cross(nrm) } else { DVec3::Y.cross(nrm) }.normalize_or_zero();
    let w = nrm.cross(u);
    let mut flat = Vec::with_capacity(n * 2);
    for p in pts {
        flat.push(p.dot(u));
        flat.push(p.dot(w));
    }
    match earcutr::earcut(&flat, &[], 2) {
        Ok(idx) if idx.len() >= 3 => out.extend(idx.chunks(3).map(|c| {
            // keep the polygon's winding
            let (a, b, c) = (c[0], c[1], c[2]);
            if (pts[b] - pts[a]).cross(pts[c] - pts[a]).dot(nrm) < 0.0 {
                [a as u32, c as u32, b as u32]
            } else {
                [a as u32, b as u32, c as u32]
            }
        })),
        _ => out.extend((1..n - 1).map(|i| [0, i as u32, i as u32 + 1])),
    }
}

// ------------------------------------------------------------------------ cache

/// How many times each product has been recomputed by a [`DerivedCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DerivedStats {
    pub face_normals: u32,
    pub corner_normals: u32,
    pub triangulation: u32,
}

struct Entry<T> {
    topology: u64,
    positions: u64,
    value: Arc<T>,
}

impl<T> Entry<T> {
    fn fresh(&self, v: Versions) -> bool {
        self.topology == v.topology && self.positions == v.positions
    }
}

struct CornerEntry {
    base: Entry<CornerNormals>,
    attributes: u64,
    soft_angle: u64,
    sharp: Option<Vec<Sharp>>,
}

/// Memo of the derived data of one mesh, keyed by its version counters. See the module docs for the design.
#[derive(Default)]
pub struct DerivedCache {
    face: Option<Entry<FaceNormals>>,
    corner: Option<CornerEntry>,
    tri: Option<Entry<Triangulation>>,
    stats: DerivedStats,
}

impl DerivedCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recomputation counters since creation (or the last `clear`).
    pub fn stats(&self) -> DerivedStats {
        self.stats
    }

    /// Drop every entry (and reset the counters).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Unit and Newell face normals.
    pub fn face_normals(&mut self, m: &Mesh) -> Arc<FaceNormals> {
        let v = m.versions();
        if let Some(e) = self.face.as_ref().filter(|e| e.fresh(v)) {
            return Arc::clone(&e.value);
        }
        let value = Arc::new(FaceNormals::compute(m));
        self.stats.face_normals += 1;
        self.face = Some(Entry { topology: v.topology, positions: v.positions, value: Arc::clone(&value) });
        value
    }

    /// Smooth per-corner normals (see [`CornerNormals`]).
    pub fn corner_normals(&mut self, m: &Mesh) -> Arc<CornerNormals> {
        let faces = self.face_normals(m);
        let v = m.versions();
        let soft_angle = m.soft_angle().to_bits();
        let sharp = m.attrs().sharp.as_ref().map(|l| l.as_slice());
        if let Some(c) = self.corner.as_mut().filter(|c| c.base.fresh(v)) {
            if c.attributes == v.attributes {
                return Arc::clone(&c.base.value);
            }
            // the attributes counter also moves for UV/material/display edits: compare what we read
            if c.soft_angle == soft_angle && c.sharp.as_deref() == sharp {
                c.attributes = v.attributes;
                return Arc::clone(&c.base.value);
            }
        }
        let value = Arc::new(CornerNormals::compute(m, &faces));
        self.stats.corner_normals += 1;
        self.corner = Some(CornerEntry { base: Entry { topology: v.topology, positions: v.positions, value: Arc::clone(&value) }, attributes: v.attributes, soft_angle, sharp: sharp.map(<[Sharp]>::to_vec) });
        value
    }

    /// Triangulation of every face.
    pub fn triangulation(&mut self, m: &Mesh) -> Arc<Triangulation> {
        let v = m.versions();
        if let Some(e) = self.tri.as_ref().filter(|e| e.fresh(v)) {
            return Arc::clone(&e.value);
        }
        let value = Arc::new(Triangulation::compute(m));
        self.stats.triangulation += 1;
        self.tri = Some(Entry { topology: v.topology, positions: v.positions, value: Arc::clone(&value) });
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    fn quad_pair() -> Mesh {
        let p = vec![DVec3::ZERO, DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y, DVec3::new(2.0, 0.0, 0.0), DVec3::new(2.0, 1.0, 0.0)];
        Mesh::from_faces(p, &[vec![0u32, 1, 2, 3], vec![1, 4, 5, 2]]).unwrap()
    }

    #[test]
    fn cache_hits_and_invalidations() {
        let mut m = quad_pair();
        let mut c = DerivedCache::new();
        let (a, b, t) = (c.face_normals(&m), c.corner_normals(&m), c.triangulation(&m));
        assert_eq!(c.stats(), DerivedStats { face_normals: 1, corner_normals: 1, triangulation: 1 });
        assert!(Arc::ptr_eq(&a, &c.face_normals(&m)) && Arc::ptr_eq(&b, &c.corner_normals(&m)) && Arc::ptr_eq(&t, &c.triangulation(&m)));
        assert_eq!(c.stats(), DerivedStats { face_normals: 1, corner_normals: 1, triangulation: 1 });
        assert_eq!(a.unit(FaceId(0)), DVec3::Z);
        assert_eq!(t.face(FaceId(1)).len(), 2);
        assert_eq!(b.get(m.face_he(FaceId(0))), DVec3::Z);

        // a uv edit moves the attributes counter but not what corner normals read
        m.enable_uv();
        c.corner_normals(&m);
        assert_eq!(c.stats().corner_normals, 1);
        // a sharp edit recomputes corner normals only
        m.enable_sharp();
        c.corner_normals(&m);
        c.triangulation(&m);
        assert_eq!(c.stats(), DerivedStats { face_normals: 1, corner_normals: 2, triangulation: 1 });
        let e = m.find_edge(crate::VertId(1), crate::VertId(2));
        m.attrs_mut().sharp.as_mut().unwrap().set(e.idx(), Sharp::Hard);
        c.corner_normals(&m);
        assert_eq!(c.stats(), DerivedStats { face_normals: 1, corner_normals: 3, triangulation: 1 });
        // positions invalidate everything
        m.set_pos(crate::VertId(5), DVec3::new(2.0, 1.0, 1.0));
        c.corner_normals(&m);
        c.triangulation(&m);
        assert_eq!(c.stats(), DerivedStats { face_normals: 2, corner_normals: 4, triangulation: 2 });
    }
}
