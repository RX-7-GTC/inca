//! The half-edge mesh: struct-of-arrays connectivity, build from a face list, queries,
//! tombstone deletion, `gc()` and the invariant checker. See `docs/inca-mesh.md`.

use crate::attr::{AttrVec, Attributes, DisplayEdge, MatId, MaterialLayer, Sharp, UvLayer};
use crate::{BitSet, EdgeId, FaceId, HalfEdgeId, IdMap, Remap, VertId};
use glam::{DVec2, DVec3};
use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

/// Versions are drawn from one process-wide counter, so a value identifies one state of one mesh
/// (a clone shares its source's versions until either side is mutated).
fn next_version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

/// Change counters for derived caches. Each is bumped by the mutators of its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Versions {
    /// connectivity, element ids, deletion, gc
    pub topology: u64,
    /// vertex positions
    pub positions: u64,
    /// attribute layers and the soft angle
    pub attributes: u64,
}

impl Versions {
    fn fresh() -> Self {
        Versions { topology: next_version(), positions: next_version(), attributes: next_version() }
    }
}

/// Opaque client data that is valid only while topology and attributes are unchanged
/// (used by the PolyMesh conversion for data the typed layers cannot hold verbatim).
#[derive(Clone)]
struct Sidecar {
    topology: u64,
    attributes: u64,
    data: Arc<dyn Any + Send + Sync>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// `faces[face][corner] == index` but there are fewer vertices.
    VertexOutOfRange { face: usize, corner: usize, index: u32 },
    /// More elements than `u32` handles can address.
    TooLarge,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::VertexOutOfRange { face, corner, index } => write!(f, "face {face} corner {corner} uses vertex {index}, which does not exist"),
            BuildError::TooLarge => f.write_str("mesh too large for u32 handles"),
        }
    }
}

impl std::error::Error for BuildError {}

/// Why an in-place edit was refused. The mesh is unchanged when one is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The face is deleted or out of range.
    DeadFace(FaceId),
    /// The new vertex list does not have one entry per corner.
    CornerCount { face: FaceId, expected: usize, got: usize },
    /// `verts[corner]` is not a live vertex.
    DeadVertex { corner: usize, vert: VertId },
    /// More elements than `u32` handles can address.
    TooLarge,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::DeadFace(face) => write!(f, "face {face:?} is not live"),
            EditError::CornerCount { face, expected, got } => write!(f, "face {face:?} has {expected} corners, got {got} vertices"),
            EditError::DeadVertex { corner, vert } => write!(f, "corner {corner} uses vertex {vert:?}, which is not live"),
            EditError::TooLarge => f.write_str("mesh too large for u32 handles"),
        }
    }
}

impl std::error::Error for EditError {}

/// The edges a face edit touches (see `Mesh::plan_face_edges`).
struct FacePlan {
    /// edge of each new corner; fresh edges have the ids `alloc_edge` will hand out next
    es: Vec<EdgeId>,
    /// how many fresh edges to allocate
    fresh: usize,
    /// every touched edge, ascending, with its other live face half-edges in radial order
    lists: Vec<(EdgeId, Vec<HalfEdgeId>)>,
    /// boundary half-edges of the touched edges (re-created by `pair_edge`)
    doomed: Vec<HalfEdgeId>,
}

/// Index-based half-edge mesh with n-gons. See the crate docs for the conventions.
#[derive(Clone)]
pub struct Mesh {
    he_next: Vec<HalfEdgeId>,
    he_prev: Vec<HalfEdgeId>,
    he_twin: Vec<HalfEdgeId>,
    /// next half-edge in the cycle of all half-edges of the same edge
    he_radial: Vec<HalfEdgeId>,
    /// tail (origin) vertex; for a face half-edge this is the corner's vertex
    he_vert: Vec<VertId>,
    /// `INVALID` = boundary half-edge
    he_face: Vec<FaceId>,
    he_edge: Vec<EdgeId>,
    /// an outgoing half-edge, a boundary one if the vertex has any; `INVALID` = isolated
    vert_he: Vec<HalfEdgeId>,
    /// a face half-edge of the edge (the first one in corner order after a build)
    edge_he: Vec<HalfEdgeId>,
    /// the face's first corner; `INVALID` = face with zero corners
    face_he: Vec<HalfEdgeId>,
    pos: Vec<DVec3>,
    dead_v: BitSet,
    dead_h: BitSet,
    dead_e: BitSet,
    dead_f: BitSet,
    live: [usize; 4],
    /// edge is not "one face half-edge, or two in opposite directions"; its face half-edges each have their own boundary twin
    edge_nm: BitSet,
    /// the vertex's outgoing half-edges form more than one rotation orbit (it has a closed fan plus other fans)
    vert_complex: BitSet,
    attrs: Attributes,
    soft_angle: f64,
    versions: Versions,
    sidecar: Option<Sidecar>,
}

const LV: usize = 0;
const LH: usize = 1;
const LE: usize = 2;
const LF: usize = 3;

impl Default for Mesh {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Mesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mesh")
            .field("verts", &self.n_verts())
            .field("half_edges", &self.n_half_edges())
            .field("edges", &self.n_edges())
            .field("faces", &self.n_faces())
            .field("attrs", &self.attrs)
            .field("soft_angle", &self.soft_angle)
            .field("versions", &self.versions)
            .field("sidecar", &self.sidecar.is_some())
            .finish()
    }
}

/// Rows of items grouped by key (stable): `off[k]..off[k + 1]` indexes `items` for key `k`.
fn csr(n_keys: usize, n_items: usize, key: impl Fn(usize) -> usize) -> (Vec<usize>, Vec<HalfEdgeId>) {
    let mut off = vec![0usize; n_keys + 1];
    for i in 0..n_items {
        off[key(i) + 1] += 1;
    }
    for k in 0..n_keys {
        off[k + 1] += off[k];
    }
    let mut fill = off.clone();
    let mut items = vec![HalfEdgeId::INVALID; n_items];
    for i in 0..n_items {
        let k = key(i);
        items[fill[k]] = HalfEdgeId::new(i);
        fill[k] += 1;
    }
    (off, items)
}

impl Mesh {
    pub fn new() -> Self {
        Mesh {
            he_next: vec![],
            he_prev: vec![],
            he_twin: vec![],
            he_radial: vec![],
            he_vert: vec![],
            he_face: vec![],
            he_edge: vec![],
            vert_he: vec![],
            edge_he: vec![],
            face_he: vec![],
            pos: vec![],
            dead_v: BitSet::default(),
            dead_h: BitSet::default(),
            dead_e: BitSet::default(),
            dead_f: BitSet::default(),
            live: [0; 4],
            edge_nm: BitSet::default(),
            vert_complex: BitSet::default(),
            attrs: Attributes::default(),
            soft_angle: 60.0,
            versions: Versions::fresh(),
            sidecar: None,
        }
    }

    /// Build from positions and faces (vertex indices per face, in corner order). Accepts any input that
    /// `PolyMesh` accepts except out-of-range indices: n-gons, faces with 0, 1 or 2 corners, repeated
    /// vertices, duplicate faces, non-manifold edges, inconsistent winding, isolated vertices.
    ///
    /// Ids: vertex `i` = `VertId(i)`, face `i` = `FaceId(i)`, edges numbered by first use scanning faces then
    /// corners (`PolyMesh::topo()` order), and the corners of face `f` are the consecutive half-edges
    /// `HalfEdgeId(c_f) .. HalfEdgeId(c_f + len_f)` where `c_f` is the corner count of the faces before `f`.
    /// Boundary half-edges follow all face half-edges.
    pub fn from_faces<F: AsRef<[u32]>>(positions: Vec<DVec3>, faces: &[F]) -> Result<Mesh, BuildError> {
        let nv = positions.len();
        let nc: usize = faces.iter().map(|f| f.as_ref().len()).sum();
        if nv >= u32::MAX as usize || faces.len() >= u32::MAX as usize || nc >= (u32::MAX / 2) as usize {
            return Err(BuildError::TooLarge);
        }
        for (fi, f) in faces.iter().enumerate() {
            if let Some((ci, &index)) = f.as_ref().iter().enumerate().find(|(_, &i)| i as usize >= nv) {
                return Err(BuildError::VertexOutOfRange { face: fi, corner: ci, index });
            }
        }
        let mut m = Mesh::new();
        m.pos = positions;
        m.vert_he = vec![HalfEdgeId::INVALID; nv];
        m.dead_v = BitSet::new(nv);
        m.vert_complex = BitSet::new(nv);
        m.live[LV] = nv;
        let mut emap: HashMap<(u32, u32), EdgeId> = HashMap::with_capacity(nc / 2 + 1);
        for f in faces {
            let f = f.as_ref();
            let n = f.len();
            let fid = m.alloc_face();
            let base = m.he_vert.len();
            if n > 0 {
                m.face_he[fid.idx()] = HalfEdgeId::new(base);
            }
            for i in 0..n {
                let (a, b) = (f[i], f[(i + 1) % n]);
                let key = if a < b { (a, b) } else { (b, a) };
                let e = match emap.get(&key) {
                    Some(&e) => e,
                    None => {
                        let e = m.alloc_edge();
                        emap.insert(key, e);
                        e
                    }
                };
                let h = m.alloc_he(VertId(a), fid, e);
                m.he_next[h.idx()] = HalfEdgeId::new(base + (i + 1) % n);
                m.he_prev[h.idx()] = HalfEdgeId::new(base + (i + n - 1) % n);
            }
        }
        let ne = m.edge_he.len();
        let (eoff, ehes) = csr(ne, nc, |h| m.he_edge[h].idx());
        for e in 0..ne {
            m.pair_edge(EdgeId::new(e), &ehes[eoff[e]..eoff[e + 1]]);
        }
        let (voff, vhes) = csr(nv, nc, |h| m.he_vert[h].idx());
        let mut scratch = vec![];
        for v in 0..nv {
            m.relink_vertex(VertId::new(v), &vhes[voff[v]..voff[v + 1]], &mut scratch);
        }
        Ok(m)
    }

    // ---------------------------------------------------------------- allocation

    fn alloc_he(&mut self, v: VertId, f: FaceId, e: EdgeId) -> HalfEdgeId {
        let h = HalfEdgeId::new(self.he_vert.len());
        self.he_next.push(HalfEdgeId::INVALID);
        self.he_prev.push(HalfEdgeId::INVALID);
        self.he_twin.push(HalfEdgeId::INVALID);
        self.he_radial.push(HalfEdgeId::INVALID);
        self.he_vert.push(v);
        self.he_face.push(f);
        self.he_edge.push(e);
        self.dead_h.push(false);
        self.live[LH] += 1;
        self.attrs.push_he();
        h
    }
    fn alloc_edge(&mut self) -> EdgeId {
        let e = EdgeId::new(self.edge_he.len());
        self.edge_he.push(HalfEdgeId::INVALID);
        self.dead_e.push(false);
        self.edge_nm.push(false);
        self.live[LE] += 1;
        self.attrs.push_edge();
        e
    }
    fn alloc_face(&mut self) -> FaceId {
        let f = FaceId::new(self.face_he.len());
        self.face_he.push(HalfEdgeId::INVALID);
        self.dead_f.push(false);
        self.live[LF] += 1;
        self.attrs.push_face();
        f
    }

    /// Append an isolated vertex.
    pub fn add_vertex(&mut self, p: DVec3) -> VertId {
        let v = VertId::new(self.pos.len());
        self.pos.push(p);
        self.vert_he.push(HalfEdgeId::INVALID);
        self.dead_v.push(false);
        self.vert_complex.push(false);
        self.live[LV] += 1;
        self.attrs.push_vert();
        self.versions.topology = next_version();
        v
    }

    // ---------------------------------------------------------------- linking

    /// Head of a face half-edge from its `next` (valid before twins exist).
    fn face_head(&self, h: HalfEdgeId) -> VertId {
        self.he_vert[self.he_next[h.idx()].idx()]
    }

    /// Twin up the live face half-edges `l` (non-empty) of edge `e`: two in opposite directions become
    /// twins; otherwise every one gets its own new boundary twin and the edge is flagged non-manifold.
    fn pair_edge(&mut self, e: EdgeId, l: &[HalfEdgeId]) {
        debug_assert!(!l.is_empty());
        let opposite = |m: &Self, a: HalfEdgeId, b: HalfEdgeId| m.he_vert[a.idx()] == m.face_head(b) && m.face_head(a) == m.he_vert[b.idx()];
        let manifold = match *l {
            [_] => true,
            [a, b] => opposite(self, a, b),
            _ => false,
        };
        if let ([a, b], true) = (l, manifold) {
            let (a, b) = (*a, *b);
            self.he_twin[a.idx()] = b;
            self.he_twin[b.idx()] = a;
            self.he_radial[a.idx()] = b;
            self.he_radial[b.idx()] = a;
        } else {
            let first = l[0];
            let mut last = HalfEdgeId::INVALID;
            for &h in l {
                let b = self.alloc_he(self.face_head(h), FaceId::INVALID, e);
                self.he_twin[h.idx()] = b;
                self.he_twin[b.idx()] = h;
                self.he_radial[h.idx()] = b;
                if last.is_valid() {
                    self.he_radial[last.idx()] = h;
                }
                last = b;
            }
            self.he_radial[last.idx()] = first;
        }
        self.edge_he[e.idx()] = l[0];
        self.edge_nm.set(e.idx(), !manifold);
    }

    /// Link the boundary half-edges around `v` and pick `vert_he`, given all live face half-edges
    /// leaving `v` (`out`) and final twins on every edge at `v`. Each incoming boundary half-edge is
    /// matched with the outgoing boundary half-edge at the far side of its fan; with several open fans,
    /// fan `i`'s incoming boundary continues into fan `i + 1`, so one rotation visits them all.
    fn relink_vertex(&mut self, v: VertId, out: &[HalfEdgeId], scratch: &mut Vec<(HalfEdgeId, HalfEdgeId)>) {
        scratch.clear();
        for &o in out {
            let t = self.he_twin[o.idx()];
            if !self.he_face[t.idx()].is_valid() {
                scratch.push((t, HalfEdgeId::INVALID));
            }
        }
        scratch.sort_unstable_by_key(|s| s.0);
        let cap = self.he_vert.len();
        for s in scratch.iter_mut() {
            let mut x = self.he_twin[s.0.idx()];
            let mut guard = 0;
            loop {
                x = self.he_twin[self.he_prev[x.idx()].idx()];
                if !self.he_face[x.idx()].is_valid() {
                    break;
                }
                guard += 1;
                assert!(guard <= cap, "corrupt fan at {v:?}");
            }
            s.1 = x;
        }
        let m = scratch.len();
        for i in 0..m {
            let b = scratch[i].0;
            let g = scratch[(i + 1) % m].1;
            self.he_next[b.idx()] = g;
            self.he_prev[g.idx()] = b;
        }
        let vh = if m > 0 { scratch.iter().map(|s| s.1).min() } else { out.iter().copied().min() };
        let vh = vh.unwrap_or(HalfEdgeId::INVALID);
        self.vert_he[v.idx()] = vh;
        let complex = vh.is_valid() && self.orbit(vh).count() != out.len() + m;
        self.vert_complex.set(v.idx(), complex);
    }

    // ---------------------------------------------------------------- element access

    #[inline]
    pub fn next(&self, h: HalfEdgeId) -> HalfEdgeId {
        self.he_next[h.idx()]
    }
    #[inline]
    pub fn prev(&self, h: HalfEdgeId) -> HalfEdgeId {
        self.he_prev[h.idx()]
    }
    #[inline]
    pub fn twin(&self, h: HalfEdgeId) -> HalfEdgeId {
        self.he_twin[h.idx()]
    }
    /// Next half-edge on the same edge (cycles through all half-edges of a non-manifold edge).
    #[inline]
    pub fn radial(&self, h: HalfEdgeId) -> HalfEdgeId {
        self.he_radial[h.idx()]
    }
    /// Tail (origin) vertex; the corner vertex for a face half-edge.
    #[inline]
    pub fn tail(&self, h: HalfEdgeId) -> VertId {
        self.he_vert[h.idx()]
    }
    #[inline]
    pub fn head(&self, h: HalfEdgeId) -> VertId {
        self.he_vert[self.he_twin[h.idx()].idx()]
    }
    /// `INVALID` for a boundary half-edge.
    #[inline]
    pub fn face(&self, h: HalfEdgeId) -> FaceId {
        self.he_face[h.idx()]
    }
    #[inline]
    pub fn edge(&self, h: HalfEdgeId) -> EdgeId {
        self.he_edge[h.idx()]
    }
    #[inline]
    pub fn vert_he(&self, v: VertId) -> HalfEdgeId {
        self.vert_he[v.idx()]
    }
    #[inline]
    pub fn edge_he(&self, e: EdgeId) -> HalfEdgeId {
        self.edge_he[e.idx()]
    }
    #[inline]
    pub fn face_he(&self, f: FaceId) -> HalfEdgeId {
        self.face_he[f.idx()]
    }

    // ---------------------------------------------------------------- counts and liveness

    pub fn n_verts(&self) -> usize {
        self.live[LV]
    }
    pub fn n_half_edges(&self) -> usize {
        self.live[LH]
    }
    pub fn n_edges(&self) -> usize {
        self.live[LE]
    }
    pub fn n_faces(&self) -> usize {
        self.live[LF]
    }
    /// Array lengths, dead slots included.
    pub fn vert_capacity(&self) -> usize {
        self.pos.len()
    }
    pub fn half_edge_capacity(&self) -> usize {
        self.he_vert.len()
    }
    pub fn edge_capacity(&self) -> usize {
        self.edge_he.len()
    }
    pub fn face_capacity(&self) -> usize {
        self.face_he.len()
    }
    pub fn has_garbage(&self) -> bool {
        self.n_verts() != self.vert_capacity() || self.n_half_edges() != self.half_edge_capacity() || self.n_edges() != self.edge_capacity() || self.n_faces() != self.face_capacity()
    }

    pub fn is_vert_dead(&self, v: VertId) -> bool {
        self.dead_v.get(v.idx())
    }
    pub fn is_he_dead(&self, h: HalfEdgeId) -> bool {
        self.dead_h.get(h.idx())
    }
    pub fn is_edge_dead(&self, e: EdgeId) -> bool {
        self.dead_e.get(e.idx())
    }
    pub fn is_face_dead(&self, f: FaceId) -> bool {
        self.dead_f.get(f.idx())
    }
    fn vert_live(&self, v: VertId) -> bool {
        v.idx() < self.vert_capacity() && !self.dead_v.get(v.idx())
    }
    fn face_live(&self, f: FaceId) -> bool {
        f.idx() < self.face_capacity() && !self.dead_f.get(f.idx())
    }
    fn edge_live(&self, e: EdgeId) -> bool {
        e.idx() < self.edge_capacity() && !self.dead_e.get(e.idx())
    }

    /// Live elements in id order.
    pub fn verts(&self) -> impl Iterator<Item = VertId> + '_ {
        (0..self.vert_capacity()).filter(|&i| !self.dead_v.get(i)).map(VertId::new)
    }
    pub fn half_edges(&self) -> impl Iterator<Item = HalfEdgeId> + '_ {
        (0..self.half_edge_capacity()).filter(|&i| !self.dead_h.get(i)).map(HalfEdgeId::new)
    }
    pub fn edges(&self) -> impl Iterator<Item = EdgeId> + '_ {
        (0..self.edge_capacity()).filter(|&i| !self.dead_e.get(i)).map(EdgeId::new)
    }
    pub fn faces(&self) -> impl Iterator<Item = FaceId> + '_ {
        (0..self.face_capacity()).filter(|&i| !self.dead_f.get(i)).map(FaceId::new)
    }

    // ---------------------------------------------------------------- queries

    /// The face's corners (face half-edges) in order; empty for a zero-corner face.
    pub fn face_corners(&self, f: FaceId) -> impl Iterator<Item = HalfEdgeId> + '_ {
        let start = self.face_he[f.idx()];
        std::iter::successors(start.is_valid().then_some(start), move |&h| Some(self.he_next[h.idx()]).filter(|&n| n != start))
    }
    pub fn face_verts(&self, f: FaceId) -> impl Iterator<Item = VertId> + '_ {
        self.face_corners(f).map(|h| self.he_vert[h.idx()])
    }
    pub fn face_len(&self, f: FaceId) -> usize {
        self.face_corners(f).count()
    }

    /// Rotation orbit `h -> next(twin(h))` from `start` (all half-edges leaving `tail(start)` reachable that way).
    fn orbit(&self, start: HalfEdgeId) -> impl Iterator<Item = HalfEdgeId> + '_ {
        std::iter::successors(Some(start), move |&h| Some(self.he_next[self.he_twin[h.idx()].idx()]).filter(|&n| n != start))
    }

    /// One-ring: half-edges leaving `v` (face and boundary ones), by rotation from `vert_he`. Covers every
    /// outgoing half-edge unless `is_complex_vert(v)` (a closed fan plus other fans); see `outgoing_all`.
    pub fn outgoing(&self, v: VertId) -> impl Iterator<Item = HalfEdgeId> + '_ {
        let start = self.vert_he[v.idx()];
        let mut it = start.is_valid().then(|| self.orbit(start));
        std::iter::from_fn(move || it.as_mut()?.next())
    }

    /// Every half-edge leaving `v`, also for complex vertices (those fall back to a full scan).
    pub fn outgoing_all(&self, v: VertId) -> Vec<HalfEdgeId> {
        if self.vert_complex.get(v.idx()) {
            self.half_edges().filter(|&h| self.he_vert[h.idx()] == v).collect()
        } else {
            self.outgoing(v).collect()
        }
    }

    /// Live face half-edges leaving `v` (all of them, also for complex vertices).
    fn outgoing_face_hes(&self, v: VertId) -> Vec<HalfEdgeId> {
        let mut o = self.outgoing_all(v);
        o.retain(|&h| self.he_face[h.idx()].is_valid());
        o
    }

    /// Faces with a corner at `v` (a face is listed once per corner at `v`).
    pub fn vert_faces(&self, v: VertId) -> Vec<FaceId> {
        self.outgoing_face_hes(v).into_iter().map(|h| self.he_face[h.idx()]).collect()
    }

    /// Number of distinct edges at `v` (a self-loop counts once).
    pub fn valence(&self, v: VertId) -> usize {
        let mut es: Vec<EdgeId> = self.outgoing_all(v).into_iter().map(|h| self.he_edge[h.idx()]).collect();
        es.sort_unstable();
        es.dedup();
        es.len()
    }

    /// Endpoints of the edge as (tail, head) of `edge_he`.
    pub fn edge_verts(&self, e: EdgeId) -> (VertId, VertId) {
        let h = self.edge_he[e.idx()];
        (self.tail(h), self.head(h))
    }
    /// Endpoints with the lower id first (the `PolyMesh::topo()` edge key).
    pub fn edge_pair(&self, e: EdgeId) -> (VertId, VertId) {
        let (a, b) = self.edge_verts(e);
        if a <= b {
            (a, b)
        } else {
            (b, a)
        }
    }

    /// All half-edges of the edge (face and boundary), from `edge_he` along the radial cycle.
    pub fn edge_half_edges(&self, e: EdgeId) -> impl Iterator<Item = HalfEdgeId> + '_ {
        let start = self.edge_he[e.idx()];
        std::iter::successors(start.is_valid().then_some(start), move |&h| Some(self.he_radial[h.idx()]).filter(|&n| n != start))
    }
    /// Faces using the edge, once per face half-edge on it.
    pub fn edge_faces(&self, e: EdgeId) -> impl Iterator<Item = FaceId> + '_ {
        self.edge_half_edges(e).map(|h| self.he_face[h.idx()]).filter(|f| f.is_valid())
    }
    pub fn edge_face_count(&self, e: EdgeId) -> usize {
        self.edge_faces(e).count()
    }

    #[inline]
    pub fn is_boundary_he(&self, h: HalfEdgeId) -> bool {
        !self.he_face[h.idx()].is_valid()
    }
    /// Some half-edge of the edge has no face (true for open edges and for every non-manifold edge).
    pub fn is_boundary_edge(&self, e: EdgeId) -> bool {
        self.edge_half_edges(e).any(|h| self.is_boundary_he(h))
    }
    /// The vertex is isolated or has a boundary half-edge.
    pub fn is_boundary_vert(&self, v: VertId) -> bool {
        let h = self.vert_he[v.idx()];
        !h.is_valid() || self.is_boundary_he(h)
    }
    pub fn is_isolated(&self, v: VertId) -> bool {
        !self.vert_he[v.idx()].is_valid()
    }
    /// One face half-edge, or two in opposite directions.
    pub fn is_manifold_edge(&self, e: EdgeId) -> bool {
        !self.edge_nm.get(e.idx())
    }
    /// The vertex has a closed fan plus at least one other fan, so `outgoing` sees only part of it.
    pub fn is_complex_vert(&self, v: VertId) -> bool {
        self.vert_complex.get(v.idx())
    }

    /// A half-edge from `a` to `b` (a face one if any), or `INVALID`.
    pub fn find_half_edge(&self, a: VertId, b: VertId) -> HalfEdgeId {
        if !self.vert_live(a) || !self.vert_live(b) {
            return HalfEdgeId::INVALID;
        }
        let hs = self.outgoing_all(a);
        let mut it = hs.iter().copied().filter(|&h| self.head(h) == b);
        let first = it.next().unwrap_or(HalfEdgeId::INVALID);
        if first.is_valid() && self.is_boundary_he(first) {
            if let Some(h) = it.find(|&h| !self.is_boundary_he(h)) {
                return h;
            }
        }
        first
    }
    /// The edge between `a` and `b` (either order), or `INVALID`.
    pub fn find_edge(&self, a: VertId, b: VertId) -> EdgeId {
        let h = self.find_half_edge(a, b);
        if h.is_valid() {
            self.he_edge[h.idx()]
        } else {
            EdgeId::INVALID
        }
    }

    // ---------------------------------------------------------------- positions

    #[inline]
    pub fn pos(&self, v: VertId) -> DVec3 {
        self.pos[v.idx()]
    }
    /// All positions indexed by `VertId` (dead slots included).
    pub fn positions(&self) -> &[DVec3] {
        &self.pos
    }
    pub fn set_pos(&mut self, v: VertId, p: DVec3) {
        self.pos[v.idx()] = p;
        self.versions.positions = next_version();
    }
    /// Mutable positions; bumps the positions version.
    pub fn positions_mut(&mut self) -> &mut [DVec3] {
        self.versions.positions = next_version();
        &mut self.pos
    }

    // ---------------------------------------------------------------- attributes

    pub fn attrs(&self) -> &Attributes {
        &self.attrs
    }
    /// Mutable layers (bumps the attributes version). Layer lengths are fixed; only `None`/`Some` and
    /// element values may change, and a new `Some` layer must come from the `enable_*` helpers.
    pub fn attrs_mut(&mut self) -> &mut Attributes {
        self.versions.attributes = next_version();
        &mut self.attrs
    }
    pub fn enable_uv(&mut self) -> &mut UvLayer {
        let (nh, nf) = (self.half_edge_capacity(), self.face_capacity());
        self.attrs_mut().uv.get_or_insert_with(|| UvLayer { corner: AttrVec::new(nh, DVec2::ZERO), has_face: BitSet::new(nf) })
    }
    pub fn enable_materials(&mut self) -> &mut MaterialLayer {
        let nf = self.face_capacity();
        self.attrs_mut().material.get_or_insert_with(|| MaterialLayer { palette: vec![], face: AttrVec::new(nf, MatId::NONE) })
    }
    pub fn enable_sharp(&mut self) -> &mut AttrVec<Sharp> {
        let ne = self.edge_capacity();
        self.attrs_mut().sharp.get_or_insert_with(|| AttrVec::new(ne, Sharp::Auto))
    }
    pub fn enable_display_edges(&mut self) -> &mut AttrVec<Option<DisplayEdge>> {
        let ne = self.edge_capacity();
        self.attrs_mut().display.get_or_insert_with(|| AttrVec::new(ne, None))
    }
    /// Edges whose dihedral angle (degrees) is below this are smooth-shaded unless `sharp` overrides.
    pub fn soft_angle(&self) -> f64 {
        self.soft_angle
    }
    pub fn set_soft_angle(&mut self, a: f64) {
        self.soft_angle = a;
        self.versions.attributes = next_version();
    }

    pub fn versions(&self) -> Versions {
        self.versions
    }

    /// Attach client data valid for the current topology and attributes.
    pub fn set_sidecar<T: Any + Send + Sync>(&mut self, data: T) {
        self.sidecar = Some(Sidecar { topology: self.versions.topology, attributes: self.versions.attributes, data: Arc::new(data) });
    }
    /// The sidecar, if it has type `T` and neither topology nor attributes changed since it was set.
    pub fn sidecar<T: Any>(&self) -> Option<&T> {
        let s = self.sidecar.as_ref()?;
        if s.topology != self.versions.topology || s.attributes != self.versions.attributes {
            return None;
        }
        s.data.downcast_ref()
    }
    pub fn clear_sidecar(&mut self) {
        self.sidecar = None;
    }

    // ---------------------------------------------------------------- deletion

    fn kill_he(&mut self, h: HalfEdgeId) {
        if !self.dead_h.get(h.idx()) {
            self.dead_h.insert(h.idx());
            self.live[LH] -= 1;
        }
    }

    /// Tombstone a face. Its corners and boundary half-edges go, edges without faces go, the remaining
    /// half-edges are re-twinned and boundary loops relinked. Vertices stay (possibly isolated).
    /// Returns false if the face was already dead.
    pub fn delete_face(&mut self, f: FaceId) -> bool {
        if !self.face_live(f) {
            return false;
        }
        let corners: Vec<HalfEdgeId> = self.face_corners(f).collect();
        let mut verts: Vec<VertId> = corners.iter().map(|&h| self.tail(h)).collect();
        verts.sort_unstable();
        verts.dedup();
        let mut edges: Vec<EdgeId> = corners.iter().map(|&h| self.edge(h)).collect();
        edges.sort_unstable();
        edges.dedup();
        let outs: Vec<Vec<HalfEdgeId>> = verts
            .iter()
            .map(|&v| {
                let mut o = self.outgoing_face_hes(v);
                o.retain(|&h| self.he_face[h.idx()] != f);
                o
            })
            .collect();
        let mut keep: Vec<Vec<HalfEdgeId>> = Vec::with_capacity(edges.len());
        let mut doomed = corners.clone();
        for &e in &edges {
            let mut l = vec![];
            for h in self.edge_half_edges(e) {
                match self.he_face[h.idx()] {
                    g if !g.is_valid() => doomed.push(h),
                    g if g == f => {}
                    _ => l.push(h),
                }
            }
            keep.push(l);
        }
        for h in doomed {
            self.kill_he(h);
        }
        self.dead_f.insert(f.idx());
        self.live[LF] -= 1;
        for (&e, l) in edges.iter().zip(&keep) {
            if l.is_empty() {
                self.dead_e.insert(e.idx());
                self.live[LE] -= 1;
                self.edge_nm.set(e.idx(), false);
            } else {
                self.pair_edge(e, l);
            }
        }
        let mut scratch = vec![];
        for (&v, o) in verts.iter().zip(&outs) {
            self.relink_vertex(v, o, &mut scratch);
        }
        self.versions.topology = next_version();
        true
    }

    /// Delete every face using the edge (the edge goes with its last face).
    pub fn delete_edge(&mut self, e: EdgeId) -> bool {
        if !self.edge_live(e) {
            return false;
        }
        let mut fs: Vec<FaceId> = self.edge_faces(e).collect();
        fs.sort_unstable();
        fs.dedup();
        for f in fs {
            self.delete_face(f);
        }
        true
    }

    /// Delete every face with a corner at `v`, then the vertex itself.
    pub fn delete_vertex(&mut self, v: VertId) -> bool {
        if !self.vert_live(v) {
            return false;
        }
        let mut fs = self.vert_faces(v);
        fs.sort_unstable();
        fs.dedup();
        for f in fs {
            self.delete_face(f);
        }
        self.vert_he[v.idx()] = HalfEdgeId::INVALID;
        self.vert_complex.set(v.idx(), false);
        self.dead_v.insert(v.idx());
        self.live[LV] -= 1;
        self.versions.topology = next_version();
        true
    }

    // ---------------------------------------------------------------- face edits

    /// Append a face with corners `verts`, in order. Anything `from_faces` accepts is accepted: any
    /// length (0, 1 and 2 corners included), repeated vertices, faces that make an edge non-manifold.
    /// Every edge the face uses is re-paired by the non-manifold policy and the boundary loops around
    /// its vertices are relinked, so the result equals `from_faces` of the whole face list up to
    /// half-edge numbering.
    ///
    /// Ids: the face gets the next `FaceId`; its corners are consecutive new half-edges starting at
    /// `face_he`; new edges get the next `EdgeId`s in corner order (first use). The face is listed last
    /// in `edge_faces` of each edge it uses. So a mesh from `from_faces` that only grows by `add_vertex`
    /// and `add_face` keeps `edges()` in `PolyMesh::topo()` order. New attribute slots take their
    /// layer's fill value. Bumps the topology version.
    pub fn add_face(&mut self, verts: &[VertId]) -> Result<FaceId, BuildError> {
        let fi = self.face_capacity();
        if let Some((corner, &v)) = verts.iter().enumerate().find(|(_, &v)| !self.vert_live(v)) {
            return Err(BuildError::VertexOutOfRange { face: fi, corner, index: v.0 });
        }
        let n = verts.len();
        let mut vs: Vec<VertId> = verts.to_vec();
        vs.sort_unstable();
        vs.dedup();
        let outs: Vec<Vec<HalfEdgeId>> = vs.iter().map(|&v| self.outgoing_face_hes(v)).collect();
        let plan = self.plan_face_edges(verts, FaceId::INVALID, &[]);
        if fi + 1 >= u32::MAX as usize || !self.fits(n, &plan) {
            return Err(BuildError::TooLarge);
        }
        let f = self.alloc_face();
        for _ in 0..plan.fresh {
            self.alloc_edge();
        }
        let base = self.half_edge_capacity();
        let corners: Vec<HalfEdgeId> = (0..n).map(|i| self.alloc_he(verts[i], f, plan.es[i])).collect();
        for i in 0..n {
            self.he_next[base + i] = HalfEdgeId::new(base + (i + 1) % n);
            self.he_prev[base + i] = HalfEdgeId::new(base + (i + n - 1) % n);
        }
        if n > 0 {
            self.face_he[f.idx()] = HalfEdgeId::new(base);
        }
        self.finish_face_edit(&corners, plan, &vs, outs);
        Ok(f)
    }

    /// Replace the vertices of face `f`'s corners in place: corner `i` gets `verts[i]`. The face id, its
    /// corner half-edges (and so their corner attributes, such as UVs) and `face_he` stay. Edges left
    /// without faces die (their attributes go with them); a pair the face now uses that had no edge gets
    /// a new `EdgeId`. Vertices that lose their last face become isolated; they are not deleted.
    /// Unchanged vertices are a no-op that bumps nothing; otherwise bumps the topology version.
    pub fn set_face_verts(&mut self, f: FaceId, verts: &[VertId]) -> Result<(), EditError> {
        if !self.face_live(f) {
            return Err(EditError::DeadFace(f));
        }
        let corners: Vec<HalfEdgeId> = self.face_corners(f).collect();
        if corners.len() != verts.len() {
            return Err(EditError::CornerCount { face: f, expected: corners.len(), got: verts.len() });
        }
        if let Some((corner, &vert)) = verts.iter().enumerate().find(|(_, &v)| !self.vert_live(v)) {
            return Err(EditError::DeadVertex { corner, vert });
        }
        if corners.iter().zip(verts).all(|(&h, &v)| self.tail(h) == v) {
            return Ok(());
        }
        let mut vs: Vec<VertId> = corners.iter().map(|&h| self.tail(h)).chain(verts.iter().copied()).collect();
        vs.sort_unstable();
        vs.dedup();
        let outs: Vec<Vec<HalfEdgeId>> = vs
            .iter()
            .map(|&v| {
                let mut o = self.outgoing_face_hes(v);
                o.retain(|&h| self.he_face[h.idx()] != f);
                o
            })
            .collect();
        let old: Vec<EdgeId> = corners.iter().map(|&h| self.edge(h)).collect();
        let plan = self.plan_face_edges(verts, f, &old);
        if !self.fits(0, &plan) {
            return Err(EditError::TooLarge);
        }
        for _ in 0..plan.fresh {
            self.alloc_edge();
        }
        for (i, &c) in corners.iter().enumerate() {
            self.he_vert[c.idx()] = verts[i];
            self.he_edge[c.idx()] = plan.es[i];
        }
        self.finish_face_edit(&corners, plan, &vs, outs);
        Ok(())
    }

    /// Edges for the corners `verts` of a face being added or rewired (`skip` = its current id, whose
    /// half-edges are left out of the lists; `old` = edges it uses now). Read-only: an unused pair gets
    /// the id the next `alloc_edge` returns, shared by repeats of the pair within the face.
    fn plan_face_edges(&self, verts: &[VertId], skip: FaceId, old: &[EdgeId]) -> FacePlan {
        let n = verts.len();
        let ne0 = self.edge_capacity();
        let mut fresh: HashMap<(VertId, VertId), EdgeId> = HashMap::new();
        let mut es = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = (verts[i], verts[(i + 1) % n]);
            let key = if a <= b { (a, b) } else { (b, a) };
            let e = match fresh.get(&key) {
                Some(&e) => e,
                None => {
                    let e = self.find_edge(a, b);
                    if e.is_valid() {
                        e
                    } else {
                        let e = EdgeId::new(ne0 + fresh.len());
                        fresh.insert(key, e);
                        e
                    }
                }
            };
            es.push(e);
        }
        let mut touched: Vec<EdgeId> = es.iter().chain(old).copied().collect();
        touched.sort_unstable();
        touched.dedup();
        let mut doomed = vec![];
        let lists = touched
            .into_iter()
            .map(|e| {
                let mut l = vec![];
                if e.idx() < ne0 {
                    for h in self.edge_half_edges(e) {
                        match self.he_face[h.idx()] {
                            g if !g.is_valid() => doomed.push(h),
                            g if g == skip => {}
                            _ => l.push(h),
                        }
                    }
                }
                (e, l)
            })
            .collect();
        FacePlan { es, fresh: fresh.len(), lists, doomed }
    }

    /// Room for `corners` new corners plus the boundary twins `pair_edge` may create for the plan.
    fn fits(&self, corners: usize, plan: &FacePlan) -> bool {
        let face_hes: usize = plan.lists.iter().map(|l| l.1.len()).sum::<usize>() + plan.es.len();
        let hes = self.half_edge_capacity() as u64 + corners as u64 + face_hes as u64;
        hes < u32::MAX as u64 && ((self.edge_capacity() + plan.fresh) as u64) < u32::MAX as u64
    }

    /// Second half of a face edit, once the face's `corners` carry their new vertices and edges: kill the
    /// old boundary half-edges, re-pair every touched edge (killing those left without face half-edges)
    /// and relink the boundary loops at `vs` (sorted; `outs` = their other live face half-edges).
    fn finish_face_edit(&mut self, corners: &[HalfEdgeId], plan: FacePlan, vs: &[VertId], mut outs: Vec<Vec<HalfEdgeId>>) {
        let FacePlan { es, mut lists, doomed, .. } = plan;
        for h in doomed {
            self.kill_he(h);
        }
        for (i, &c) in corners.iter().enumerate() {
            let k = lists.binary_search_by_key(&es[i], |x| x.0).expect("planned edge");
            lists[k].1.push(c);
        }
        // Corner ids ascend in (face id, corner index) order, since faces and their corners are only
        // ever appended and gc keeps order. Sorting keeps every radial cycle in that order, which is
        // `topo().edge_faces` order, also after `set_face_verts` moved a face onto an edge.
        for (_, l) in lists.iter_mut() {
            l.sort_unstable();
        }
        for (e, l) in &lists {
            if l.is_empty() {
                self.dead_e.insert(e.idx());
                self.live[LE] -= 1;
                self.edge_nm.set(e.idx(), false);
            } else {
                self.pair_edge(*e, l);
            }
        }
        for &c in corners {
            let k = vs.binary_search(&self.he_vert[c.idx()]).expect("planned vertex");
            outs[k].push(c);
        }
        let mut scratch = vec![];
        for (&v, o) in vs.iter().zip(&outs) {
            self.relink_vertex(v, o, &mut scratch);
        }
        self.versions.topology = next_version();
    }

    /// Compact all domains, preserving the relative order of survivors, and return the old -> new tables
    /// (also apply them to any `Selection` or external ids). No-op (identity tables) without garbage.
    pub fn gc(&mut self) -> Remap {
        let r = Remap {
            verts: IdMap::from_keep(self.vert_capacity(), |i| !self.dead_v.get(i)),
            half_edges: IdMap::from_keep(self.half_edge_capacity(), |i| !self.dead_h.get(i)),
            edges: IdMap::from_keep(self.edge_capacity(), |i| !self.dead_e.get(i)),
            faces: IdMap::from_keep(self.face_capacity(), |i| !self.dead_f.get(i)),
        };
        if r.is_identity() {
            return r;
        }
        let hm = |v: &[HalfEdgeId]| -> Vec<HalfEdgeId> { r.half_edges.compact(v).into_iter().map(|h| r.half_edge(h)).collect() };
        let vm = |v: &[HalfEdgeId], map: &IdMap| -> Vec<HalfEdgeId> { map.compact(v).into_iter().map(|h| r.half_edge(h)).collect() };
        self.he_next = hm(&self.he_next);
        self.he_prev = hm(&self.he_prev);
        self.he_twin = hm(&self.he_twin);
        self.he_radial = hm(&self.he_radial);
        self.he_vert = r.half_edges.compact(&self.he_vert).into_iter().map(|v| r.vert(v)).collect();
        self.he_face = r.half_edges.compact(&self.he_face).into_iter().map(|f| r.face(f)).collect();
        self.he_edge = r.half_edges.compact(&self.he_edge).into_iter().map(|e| r.edge(e)).collect();
        self.vert_he = vm(&self.vert_he, &r.verts);
        self.edge_he = vm(&self.edge_he, &r.edges);
        self.face_he = vm(&self.face_he, &r.faces);
        self.pos = r.verts.compact(&self.pos);
        self.edge_nm = self.edge_nm.remapped(&r.edges);
        self.vert_complex = self.vert_complex.remapped(&r.verts);
        self.dead_v = BitSet::new(self.pos.len());
        self.dead_h = BitSet::new(self.he_vert.len());
        self.dead_e = BitSet::new(self.edge_he.len());
        self.dead_f = BitSet::new(self.face_he.len());
        self.attrs.compact(&r);
        self.versions.topology = next_version();
        r
    }

    // ---------------------------------------------------------------- invariants

    /// Check every connectivity invariant (see `docs/inca-mesh.md`). `Err` names the first violation.
    pub fn check(&self) -> Result<(), String> {
        let (nv, nh, ne, nf) = (self.vert_capacity(), self.half_edge_capacity(), self.edge_capacity(), self.face_capacity());
        for (name, l, want) in [
            ("he_next", self.he_next.len(), nh),
            ("he_prev", self.he_prev.len(), nh),
            ("he_twin", self.he_twin.len(), nh),
            ("he_radial", self.he_radial.len(), nh),
            ("he_face", self.he_face.len(), nh),
            ("he_edge", self.he_edge.len(), nh),
            ("dead_h", self.dead_h.len(), nh),
            ("vert_he", self.vert_he.len(), nv),
            ("dead_v", self.dead_v.len(), nv),
            ("vert_complex", self.vert_complex.len(), nv),
            ("dead_e", self.dead_e.len(), ne),
            ("edge_nm", self.edge_nm.len(), ne),
            ("dead_f", self.dead_f.len(), nf),
        ] {
            if l != want {
                return Err(format!("{name} len {l} != {want}"));
            }
        }
        if self.live != [nv - self.dead_v.count_ones(), nh - self.dead_h.count_ones(), ne - self.dead_e.count_ones(), nf - self.dead_f.count_ones()] {
            return Err("live counts out of sync".into());
        }
        self.attrs.check(nv, nh, ne, nf)?;
        let hl = |h: HalfEdgeId| h.idx() < nh && !self.dead_h.get(h.idx());
        let mut out_count = vec![0usize; nv];
        let mut has_bnd_out = BitSet::new(nv);
        let mut face_count = vec![0usize; nf];
        let mut edge_count = vec![0usize; ne];
        for h in self.half_edges() {
            let (n, p, t, r) = (self.next(h), self.prev(h), self.twin(h), self.radial(h));
            for (what, x) in [("next", n), ("prev", p), ("twin", t), ("radial", r)] {
                if !hl(x) {
                    return Err(format!("{h:?}.{what} = {x:?} is not live"));
                }
            }
            if self.prev(n) != h || self.next(p) != h {
                return Err(format!("{h:?}: next/prev not inverse"));
            }
            if t == h || self.twin(t) != h {
                return Err(format!("{h:?}: twin not an involution"));
            }
            let (v, e, f) = (self.tail(h), self.edge(h), self.face(h));
            if !self.vert_live(v) {
                return Err(format!("{h:?}: tail {v:?} not live"));
            }
            if !self.edge_live(e) || self.edge(t) != e || self.edge(r) != e {
                return Err(format!("{h:?}: edge {e:?} dead or not shared with twin/radial"));
            }
            if self.tail(n) != self.tail(t) {
                return Err(format!("{h:?}: tail(next) != tail(twin)"));
            }
            if self.face(n) != f {
                return Err(format!("{h:?}: next leaves the face"));
            }
            if f.is_valid() {
                if !self.face_live(f) {
                    return Err(format!("{h:?}: face {f:?} not live"));
                }
                face_count[f.idx()] += 1;
            } else {
                if self.is_boundary_he(t) {
                    return Err(format!("{h:?}: boundary half-edge with boundary twin"));
                }
                has_bnd_out.insert(v.idx());
            }
            out_count[v.idx()] += 1;
            edge_count[e.idx()] += 1;
        }
        for f in self.faces() {
            let s = self.face_he(f);
            if !s.is_valid() {
                if face_count[f.idx()] != 0 {
                    return Err(format!("{f:?}: empty face owns half-edges"));
                }
                continue;
            }
            if !hl(s) || self.face(s) != f {
                return Err(format!("{f:?}: face_he not a corner of the face"));
            }
            if self.face_corners(f).take(nh + 1).count() != face_count[f.idx()] {
                return Err(format!("{f:?}: corner cycle does not cover the face's half-edges"));
            }
        }
        for v in self.verts() {
            let s = self.vert_he(v);
            if !s.is_valid() {
                if out_count[v.idx()] != 0 {
                    return Err(format!("{v:?}: isolated but has outgoing half-edges"));
                }
                continue;
            }
            if !hl(s) || self.tail(s) != v {
                return Err(format!("{v:?}: vert_he not outgoing"));
            }
            if has_bnd_out.get(v.idx()) && !self.is_boundary_he(s) {
                return Err(format!("{v:?}: vert_he should be a boundary half-edge"));
            }
            let orbit = self.orbit(s).take(nh + 1).count();
            if (orbit != out_count[v.idx()]) != self.is_complex_vert(v) {
                return Err(format!("{v:?}: complex flag wrong (orbit {orbit}, outgoing {})", out_count[v.idx()]));
            }
        }
        let mut pairs = HashSet::new();
        for e in self.edges() {
            let s = self.edge_he(e);
            if !hl(s) || self.edge(s) != e || self.is_boundary_he(s) {
                return Err(format!("{e:?}: edge_he not a face half-edge of the edge"));
            }
            let hs: Vec<HalfEdgeId> = self.edge_half_edges(e).take(nh + 1).collect();
            if hs.len() != edge_count[e.idx()] {
                return Err(format!("{e:?}: radial cycle does not cover the edge's half-edges"));
            }
            let fh: Vec<HalfEdgeId> = hs.iter().copied().filter(|&h| !self.is_boundary_he(h)).collect();
            let manifold = match fh[..] {
                [_] => true,
                [a, b] => self.twin(a) == b,
                _ => false,
            };
            if manifold == self.edge_nm.get(e.idx()) {
                return Err(format!("{e:?}: non-manifold flag wrong"));
            }
            if !pairs.insert(self.edge_pair(e)) {
                return Err(format!("{e:?}: second edge between {:?}", self.edge_pair(e)));
            }
        }
        Ok(())
    }
}
