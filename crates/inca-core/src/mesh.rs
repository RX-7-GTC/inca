//! PolyMesh: an n-gon polygon mesh with per-face-corner UVs and per-face materials,
//! plus the polygon modeling operations (extrude, edge loops, smooth, merge, ...).
//!
//! The JSON layout (`v`, `f`, `uv`, `fm`, `softAngle`, `edgeHard`, `displayEdges`) is the same as
//! the JavaScript app's `PolyMesh.toJSON()` so `.inca` scenes are interchangeable.

use crate::math::{Aabb, DMat3, DMat4, DQuat, DVec2, DVec3, Ray};
use serde::{Deserialize, Serialize};
use crate::bevel_uv_template::{BOUNDARY, CHART, PATCH, STRIP, TEMPLATE};
use crate::curves::Curve;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Numeric edge key as used by the JS app (a * 2^21 + b with a < b).
pub const KM: u64 = 2_097_152;
pub fn ekey(a: u32, b: u32) -> u64 {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    a as u64 * KM + b as u64
}
pub fn epair(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn default_soft() -> f64 {
    60.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PolyMesh {
    /// vertex positions
    pub v: Vec<DVec3>,
    /// faces: vertex indices, counter-clockwise seen from outside
    pub f: Vec<Vec<u32>>,
    /// per face: one UV per corner (or None)
    #[serde(default)]
    pub uv: Option<Vec<Option<Vec<DVec2>>>>,
    /// per face material id (None = object material)
    #[serde(default)]
    pub fm: Option<Vec<Option<String>>>,
    /// edges with dihedral angle below this are smooth-shaded
    #[serde(default = "default_soft")]
    pub soft_angle: f64,
    /// explicit hard/soft overrides keyed by `ekey` (as a string, like the JSON object keys)
    #[serde(default)]
    pub edge_hard: Option<BTreeMap<String, bool>>,
    /// optional subset of edges drawn as wireframe (NURBS isoparms)
    #[serde(default)]
    pub display_edges: Option<Vec<[u32; 2]>>,
}

/// One triangle of a BVH: its corners and the face it belongs to.
struct BvhTri {
    face: u32,
    v: [u32; 3],
    /// centroid, used for the split
    c: DVec3,
}

struct BvhNode {
    min: DVec3,
    max: DVec3,
    /// first triangle (leaf) or unused (inner node)
    start: u32,
    /// triangles in a leaf, 0 for an inner node
    count: u32,
    /// right child of an inner node (the left child follows it directly), `u32::MAX` in a leaf
    right: u32,
}

/// Bounding volume hierarchy over a mesh's triangles. `PolyMesh::raycast` scans every face,
/// which takes ~60 ms on a 400k-face mesh; face picking uses this instead (cached per
/// revision by the viewport).
pub struct TriBvh {
    nodes: Vec<BvhNode>,
    tris: Vec<BvhTri>,
}

const BVH_LEAF: usize = 8;

impl TriBvh {
    pub fn build(pm: &PolyMesh) -> Self {
        let mut tris = Vec::with_capacity(pm.tri_count());
        for (fi, f) in pm.f.iter().enumerate() {
            if f.len() < 3 {
                continue;
            }
            let mut push = |c: [u32; 3]| {
                let (a, b, d) = (pm.v[c[0] as usize], pm.v[c[1] as usize], pm.v[c[2] as usize]);
                tris.push(BvhTri { face: fi as u32, v: c, c: (a + b + d) / 3.0 });
            };
            // triangles and quads are the overwhelming majority: fan them without an allocation
            if f.len() == 3 {
                push([f[0], f[1], f[2]]);
            } else if f.len() == 4 {
                push([f[0], f[1], f[2]]);
                push([f[0], f[2], f[3]]);
            } else {
                for t in pm.triangulate_face(fi) {
                    push([f[t[0]], f[t[1]], f[t[2]]]);
                }
            }
        }
        let mut nodes = Vec::new();
        if !tris.is_empty() {
            build_node(pm, &mut tris, 0, &mut nodes);
        }
        TriBvh { nodes, tris }
    }

    pub fn tri_count(&self) -> usize {
        self.tris.len()
    }

    /// Nearest triangle hit: (distance along the ray, face index).
    pub fn raycast(&self, pm: &PolyMesh, r: &Ray, cull_back: bool) -> Option<(f64, usize)> {
        let root = self.nodes.first()?;
        slab(r, root.min, root.max, f64::INFINITY)?;
        let mut best: Option<(f64, usize)> = None;
        let mut stack = vec![0u32];
        while let Some(ni) = stack.pop() {
            let n = &self.nodes[ni as usize];
            if slab(r, n.min, n.max, best.map_or(f64::INFINITY, |b| b.0)).is_none() {
                continue;
            }
            if n.right == u32::MAX {
                let s = n.start as usize;
                for t in &self.tris[s..s + n.count as usize] {
                    let (a, b, c) = (pm.v[t.v[0] as usize], pm.v[t.v[1] as usize], pm.v[t.v[2] as usize]);
                    if let Some(d) = crate::math::ray_triangle(r, a, b, c, cull_back) {
                        if best.is_none_or(|(bt, _)| d < bt) {
                            best = Some((d, t.face as usize));
                        }
                    }
                }
            } else {
                // visit the near side first; it only changes the order, not the result
                stack.push(n.right);
                stack.push(ni + 1);
            }
        }
        best
    }
}

fn build_node(pm: &PolyMesh, tris: &mut [BvhTri], base: usize, nodes: &mut Vec<BvhNode>) -> usize {
    let (mut mn, mut mx) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for t in tris.iter() {
        for &i in &t.v {
            let p = pm.v[i as usize];
            mn = mn.min(p);
            mx = mx.max(p);
        }
    }
    let ni = nodes.len();
    nodes.push(BvhNode { min: mn, max: mx, start: base as u32, count: tris.len() as u32, right: u32::MAX });
    if tris.len() <= BVH_LEAF {
        return ni;
    }
    let ext = mx - mn;
    let axis = if ext.x >= ext.y && ext.x >= ext.z { 0 } else if ext.y >= ext.z { 1 } else { 2 };
    let mid = tris.len() / 2;
    tris.select_nth_unstable_by(mid, |a, b| a.c[axis].total_cmp(&b.c[axis]));
    let (l, r) = tris.split_at_mut(mid);
    build_node(pm, l, base, nodes);
    let right = build_node(pm, r, base + mid, nodes);
    nodes[ni].right = right as u32;
    ni
}

/// Slab test: entry/exit distance of the ray through an axis-aligned box, clipped to `max_t`.
fn slab(r: &Ray, mn: DVec3, mx: DVec3, max_t: f64) -> Option<(f64, f64)> {
    let (mut t0, mut t1) = (0.0f64, max_t);
    for k in 0..3 {
        let (o, d) = (r.origin[k], r.dir[k]);
        if d.abs() < 1e-12 {
            if o < mn[k] || o > mx[k] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let (mut a, mut b) = ((mn[k] - o) * inv, (mx[k] - o) * inv);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            if a > t0 {
                t0 = a;
            }
            if b < t1 {
                t1 = b;
            }
            if t0 > t1 {
                return None;
            }
        }
    }
    Some((t0, t1))
}

/// Edge/face adjacency, computed on demand.
#[derive(Clone, Debug, Default)]
pub struct Topo {
    pub edges: Vec<(u32, u32)>,
    pub edge_map: HashMap<(u32, u32), usize>,
    pub edge_faces: Vec<Vec<usize>>,
    pub vert_faces: Vec<Vec<usize>>,
    pub vert_edges: Vec<Vec<usize>>,
}

impl Topo {
    pub fn edge(&self, a: u32, b: u32) -> Option<usize> {
        self.edge_map.get(&epair(a, b)).copied()
    }
}

/// Result of a modeling op: the new mesh and optionally a component selection to apply.
#[derive(Clone, Debug, Default)]
pub struct OpOut {
    pub mesh: PolyMesh,
    pub select_faces: Option<Vec<usize>>,
    pub select_edges: Option<Vec<(u32, u32)>>,
    pub select_verts: Option<Vec<u32>>,
}

impl From<PolyMesh> for OpOut {
    fn from(mesh: PolyMesh) -> Self {
        OpOut { mesh, ..Default::default() }
    }
}

impl PolyMesh {
    pub fn new(v: Vec<DVec3>, f: Vec<Vec<u32>>) -> Self {
        PolyMesh { v, f, soft_angle: 60.0, ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.f.is_empty()
    }

    pub fn add_face(&mut self, verts: Vec<u32>, uvs: Option<Vec<DVec2>>, mat: Option<String>) -> usize {
        self.f.push(verts);
        if self.uv.is_some() || uvs.is_some() {
            let n = self.f.len() - 1;
            let uv = self.uv.get_or_insert_with(|| vec![None; n]);
            uv.resize(n, None);
            uv.push(uvs);
        }
        if self.fm.is_some() || mat.is_some() {
            let n = self.f.len() - 1;
            let fm = self.fm.get_or_insert_with(|| vec![None; n]);
            fm.resize(n, None);
            fm.push(mat);
        }
        self.f.len() - 1
    }

    pub fn face_uv(&self, fi: usize) -> Option<&Vec<DVec2>> {
        self.uv.as_ref().and_then(|u| u.get(fi)).and_then(|u| u.as_ref())
    }
    pub fn face_mat(&self, fi: usize) -> Option<&String> {
        self.fm.as_ref().and_then(|m| m.get(fi)).and_then(|m| m.as_ref())
    }

    pub fn topo(&self) -> Topo {
        let mut t = Topo { vert_faces: vec![vec![]; self.v.len()], vert_edges: vec![vec![]; self.v.len()], ..Default::default() };
        for (fi, face) in self.f.iter().enumerate() {
            let n = face.len();
            for i in 0..n {
                let a = face[i];
                let b = face[(i + 1) % n];
                if (a as usize) < t.vert_faces.len() {
                    t.vert_faces[a as usize].push(fi);
                }
                let k = epair(a, b);
                let ei = match t.edge_map.get(&k) {
                    Some(&e) => e,
                    None => {
                        let e = t.edges.len();
                        t.edges.push(k);
                        t.edge_map.insert(k, e);
                        t.edge_faces.push(vec![]);
                        if (k.0 as usize) < t.vert_edges.len() && (k.1 as usize) < t.vert_edges.len() {
                            t.vert_edges[k.0 as usize].push(e);
                            t.vert_edges[k.1 as usize].push(e);
                        }
                        e
                    }
                };
                t.edge_faces[ei].push(fi);
            }
        }
        t
    }

    pub fn face_normal(&self, fi: usize) -> DVec3 {
        // the Newell sum straight from the vertex indices: this is called per face on
        // every component overlay, so the old collect-into-a-Vec allocated 400k times
        let f = &self.f[fi];
        let k = f.len();
        let mut n = DVec3::ZERO;
        for i in 0..k {
            let a = self.v[f[i] as usize];
            let b = self.v[f[(i + 1) % k] as usize];
            n.x += (a.y - b.y) * (a.z + b.z);
            n.y += (a.z - b.z) * (a.x + b.x);
            n.z += (a.x - b.x) * (a.y + b.y);
        }
        n * 0.5
    }
    pub fn face_center(&self, fi: usize) -> DVec3 {
        let f = &self.f[fi];
        f.iter().map(|&i| self.v[i as usize]).sum::<DVec3>() / f.len().max(1) as f64
    }
    pub fn bbox(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        for p in &self.v {
            b.add(*p);
        }
        b
    }
    pub fn tri_count(&self) -> usize {
        self.f.iter().map(|f| f.len().saturating_sub(2)).sum()
    }
    pub fn edge_count(&self) -> usize {
        self.topo().edges.len()
    }

    /// Triangles of a face as local corner indices.
    pub fn triangulate_face(&self, fi: usize) -> Vec<[usize; 3]> {
        let f = &self.f[fi];
        let pts: Vec<DVec3> = f.iter().map(|&i| self.v[i as usize]).collect();
        triangulate(&pts)
    }

    /// Cosine of `soft_angle`: two faces meeting at least this closely share a soft edge.
    fn cos_soft_angle(&self) -> f64 {
        (self.soft_angle.clamp(0.0, 180.0) * crate::math::D2R).cos()
    }

    /// Whether the edge `a`-`b` between two faces with unit normals `na` and `nb` is soft: its
    /// explicit `edge_hard` override if there is one, otherwise whether the faces meet within
    /// `soft_angle`. Shading (`corner_normals`) and the Soft/Hard Edges display both use this.
    fn edge_is_soft(&self, a: u32, b: u32, na: DVec3, nb: DVec3, cos_soft: f64) -> bool {
        match self.edge_hard.as_ref().and_then(|m| m.get(&ekey(a, b).to_string()).copied()) {
            Some(hard) => !hard,
            None => na.dot(nb) >= cos_soft - 1e-9,
        }
    }

    /// For each edge of `topo` (in `topo.edges` order), whether it is hard: for an edge between
    /// two faces, the same rule shading uses. Border, non-manifold and degenerate edges (a face
    /// using the edge twice) are drawn hard.
    pub fn hard_edges(&self, topo: &Topo) -> Vec<bool> {
        let fnorm: Vec<DVec3> = (0..self.f.len()).map(|i| self.face_normal(i).normalize_or_zero()).collect();
        let cos_soft = self.cos_soft_angle();
        topo.edges
            .iter()
            .zip(&topo.edge_faces)
            .map(|(&(a, b), fs)| match fs.as_slice() {
                [f, g] if f != g => !self.edge_is_soft(a, b, fnorm[*f], fnorm[*g], cos_soft),
                _ => true,
            })
            .collect()
    }

    /// Per-corner normals with smoothing groups from `soft_angle` and `edge_hard`.
    pub fn corner_normals(&self) -> Vec<Vec<DVec3>> {
        let fnorm: Vec<DVec3> = (0..self.f.len()).map(|i| self.face_normal(i).normalize_or_zero()).collect();
        let topo = self.topo();
        let cos_soft = self.cos_soft_angle();
        let mut out = Vec::with_capacity(self.f.len());
        for (fi, face) in self.f.iter().enumerate() {
            let n = face.len();
            let mut cn = Vec::with_capacity(n);
            for ci in 0..n {
                let v = face[ci];
                let prev = face[(ci + n - 1) % n];
                let next = face[(ci + 1) % n];
                // walk around the vertex across soft edges, both directions
                let mut acc = fnorm[fi];
                let mut seen = HashSet::new();
                seen.insert(fi);
                for start_nb in [prev, next] {
                    let mut cur_f = fi;
                    let mut via = start_nb;
                    loop {
                        let Some(e) = topo.edge(v, via) else { break };
                        let other = topo.edge_faces[e].iter().copied().find(|&g| g != cur_f);
                        let Some(g) = other else { break };
                        if seen.contains(&g) {
                            break;
                        }
                        if !self.edge_is_soft(v, via, fnorm[cur_f], fnorm[g], cos_soft) {
                            break;
                        }
                        seen.insert(g);
                        acc += fnorm[g];
                        // next edge of g around v (the one not equal to via)
                        let gf = &self.f[g];
                        let m = gf.len();
                        let Some(pos) = gf.iter().position(|&x| x == v) else { break };
                        let a = gf[(pos + m - 1) % m];
                        let b = gf[(pos + 1) % m];
                        via = if a == via { b } else { a };
                        cur_f = g;
                    }
                }
                cn.push(acc.normalize_or_zero());
            }
            out.push(cn);
        }
        out
    }

    /// Ray hit against the mesh (object space). Returns (t, face index).
    pub fn raycast(&self, r: &Ray, cull_back: bool) -> Option<(f64, usize)> {
        let mut best: Option<(f64, usize)> = None;
        for fi in 0..self.f.len() {
            let f = &self.f[fi];
            for tri in self.triangulate_face(fi) {
                let a = self.v[f[tri[0]] as usize];
                let b = self.v[f[tri[1]] as usize];
                let c = self.v[f[tri[2]] as usize];
                if let Some(t) = crate::math::ray_triangle(r, a, b, c, cull_back) {
                    if best.is_none_or(|(bt, _)| t < bt) {
                        best = Some((t, fi));
                    }
                }
            }
        }
        best
    }

    /// Build a triangle BVH for fast ray picking (the JS app's three-mesh-bvh).
    pub fn tri_bvh(&self) -> TriBvh {
        TriBvh::build(self)
    }

    pub fn transformed(&self, m: &DMat4) -> PolyMesh {
        let mut o = self.clone();
        for p in &mut o.v {
            *p = m.transform_point3(*p);
        }
        if m.determinant() < 0.0 {
            o = op_reverse(&o, None);
        }
        o
    }

    /// Remove unused vertices and remap faces.
    pub fn compact(&mut self) {
        let mut used = vec![false; self.v.len()];
        for f in &self.f {
            for &i in f {
                used[i as usize] = true;
            }
        }
        let mut map = vec![u32::MAX; self.v.len()];
        let mut nv = Vec::new();
        for (i, p) in self.v.iter().enumerate() {
            if used[i] {
                map[i] = nv.len() as u32;
                nv.push(*p);
            }
        }
        for f in &mut self.f {
            for i in f.iter_mut() {
                *i = map[*i as usize];
            }
        }
        if let Some(de) = &mut self.display_edges {
            de.retain(|e| map[e[0] as usize] != u32::MAX && map[e[1] as usize] != u32::MAX);
            for e in de.iter_mut() {
                *e = [map[e[0] as usize], map[e[1] as usize]];
            }
        }
        self.edge_hard = None;
        self.v = nv;
    }

    /// Keep only faces where `keep[fi]` is true.
    pub fn retain_faces(&mut self, keep: &[bool]) {
        let mut i = 0;
        self.f.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        if let Some(uv) = &mut self.uv {
            let mut i = 0;
            uv.retain(|_| {
                i += 1;
                keep.get(i - 1).copied().unwrap_or(false)
            });
        }
        if let Some(fm) = &mut self.fm {
            let mut i = 0;
            fm.retain(|_| {
                i += 1;
                keep.get(i - 1).copied().unwrap_or(false)
            });
        }
    }

    /// Remove repeated consecutive vertices and faces with fewer than 3 verts.
    pub fn clean_faces(&mut self) {
        let mut keep = vec![true; self.f.len()];
        for (fi, f) in self.f.iter_mut().enumerate() {
            let mut uvs = self.uv.as_mut().and_then(|u| u.get_mut(fi)).and_then(|u| u.as_mut());
            let mut j = 0;
            while f.len() > 1 && j < f.len() {
                let n = f.len();
                if f[j] == f[(j + 1) % n] {
                    f.remove((j + 1) % n);
                    if let Some(u) = uvs.as_mut() {
                        let n2 = u.len();
                        if n2 > 0 {
                            u.remove((j + 1) % n2);
                        }
                    }
                } else {
                    j += 1;
                }
            }
            if f.len() < 3 {
                keep[fi] = false;
            }
        }
        self.retain_faces(&keep);
    }

    /// Ordered boundary loops (vertex index lists), optionally only edges passing `filter`.
    pub fn boundary_loops(&self) -> Vec<Vec<u32>> {
        let topo = self.topo();
        // directed boundary edges: a->b as they appear in their face, loop goes reversed for a cap
        let mut next: HashMap<u32, u32> = HashMap::new();
        for (ei, &(a, b)) in topo.edges.iter().enumerate() {
            if topo.edge_faces[ei].len() == 1 {
                let f = &self.f[topo.edge_faces[ei][0]];
                let n = f.len();
                let p = f.iter().position(|&x| x == a).unwrap();
                if f[(p + 1) % n] == b {
                    next.insert(b, a);
                } else {
                    next.insert(a, b);
                }
            }
        }
        let mut loops = vec![];
        let mut used = HashSet::new();
        let mut keys: Vec<u32> = next.keys().copied().collect();
        keys.sort();
        for s in keys {
            if used.contains(&s) {
                continue;
            }
            let mut l = vec![s];
            used.insert(s);
            let mut c = next[&s];
            while c != s && !used.contains(&c) {
                used.insert(c);
                l.push(c);
                match next.get(&c) {
                    Some(&n) => c = n,
                    None => break,
                }
            }
            if l.len() >= 3 {
                loops.push(l);
            }
        }
        loops
    }

    pub fn components_connected(&self) -> Vec<Vec<usize>> {
        let topo = self.topo();
        let mut seen = vec![false; self.f.len()];
        let mut groups = vec![];
        for s in 0..self.f.len() {
            if seen[s] {
                continue;
            }
            let mut stack = vec![s];
            seen[s] = true;
            let mut g = vec![];
            while let Some(fi) = stack.pop() {
                g.push(fi);
                for &v in &self.f[fi] {
                    for &nf in &topo.vert_faces[v as usize] {
                        if !seen[nf] {
                            seen[nf] = true;
                            stack.push(nf);
                        }
                    }
                }
            }
            g.sort();
            groups.push(g);
        }
        groups
    }

    pub fn signed_volume(&self) -> f64 {
        let mut vol = 0.0;
        for fi in 0..self.f.len() {
            let f = &self.f[fi];
            for t in self.triangulate_face(fi) {
                let a = self.v[f[t[0]] as usize];
                let b = self.v[f[t[1]] as usize];
                let c = self.v[f[t[2]] as usize];
                vol += a.dot(b.cross(c)) / 6.0;
            }
        }
        vol
    }
}

/// Newell's method polygon normal (not normalized).
pub fn newell(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    let k = pts.len();
    for i in 0..k {
        let a = pts[i];
        let b = pts[(i + 1) % k];
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n * 0.5
}

/// Triangulate a planar-ish polygon; convex quads/triangles fan, others go through earcut.
pub fn triangulate(pts: &[DVec3]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return vec![];
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let nrm = newell(pts).normalize_or_zero();
    if n == 4 {
        // split along the shorter diagonal unless that makes a fold
        let d02 = pts[0].distance_squared(pts[2]);
        let d13 = pts[1].distance_squared(pts[3]);
        let ok = |a: usize, b: usize, c: usize| (pts[b] - pts[a]).cross(pts[c] - pts[a]).dot(nrm) > 0.0;
        let s02 = ok(0, 1, 2) && ok(0, 2, 3);
        let s13 = ok(1, 2, 3) && ok(1, 3, 0);
        if s02 && (d02 <= d13 || !s13) {
            return vec![[0, 1, 2], [0, 2, 3]];
        }
        if s13 {
            return vec![[1, 2, 3], [1, 3, 0]];
        }
        return vec![[0, 1, 2], [0, 2, 3]];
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
        Ok(idx) if idx.len() >= 3 => idx
            .chunks(3)
            .map(|c| {
                // keep the polygon's winding
                let (a, b, c) = (c[0], c[1], c[2]);
                if (pts[b] - pts[a]).cross(pts[c] - pts[a]).dot(nrm) < 0.0 {
                    [a, c, b]
                } else {
                    [a, b, c]
                }
            })
            .collect(),
        _ => (1..n - 1).map(|i| [0, i, i + 1]).collect(),
    }
}

// ------------------------------------------------------------------ ops

/// Move vertices by deltas (Maya's polyTweak).
pub fn op_tweak(pm: &PolyMesh, verts: &[u32], deltas: &[DVec3]) -> PolyMesh {
    let mut m = pm.clone();
    for (i, &v) in verts.iter().enumerate() {
        if let (Some(p), Some(d)) = (m.v.get_mut(v as usize), deltas.get(i)) {
            *p += *d;
        }
    }
    m
}

pub fn op_set_positions(pm: &PolyMesh, verts: &[u32], pos: &[DVec3]) -> PolyMesh {
    let mut m = pm.clone();
    for (i, &v) in verts.iter().enumerate() {
        if let (Some(p), Some(d)) = (m.v.get_mut(v as usize), pos.get(i)) {
            *p = *d;
        }
    }
    m
}

#[derive(Clone, Debug)]
pub struct ExtrudeParams {
    pub local_translate_z: f64,
    pub translate: DVec3,
    /// Local scale around the region frame (Z along the face normal).
    pub local_scale: DVec3,
    /// Local X/Y/Z Euler rotation in radians around the region frame.
    pub local_rotate: DVec3,
    pub offset: f64,
    pub divisions: u32,
    pub keep_faces_together: bool,
}

impl Default for ExtrudeParams {
    fn default() -> Self {
        ExtrudeParams {
            local_translate_z: 0.0,
            translate: DVec3::ZERO,
            local_scale: DVec3::ONE,
            local_rotate: DVec3::ZERO,
            offset: 0.0,
            divisions: 1,
            keep_faces_together: true,
        }
    }
}

/// Extrude faces: new side walls around each region's border; the cap moves along its normal.
pub fn op_extrude_faces(pm: &PolyMesh, faces: &[usize], p: &ExtrudeParams) -> OpOut {
    let mut m = pm.clone();
    let faces: Vec<usize> = faces.iter().copied().filter(|&f| f < pm.f.len()).collect();
    if faces.is_empty() {
        return m.into();
    }
    let regions: Vec<Vec<usize>> = if p.keep_faces_together { vec![faces.clone()] } else { faces.iter().map(|&f| vec![f]).collect() };
    let divs = p.divisions.max(1);
    for region in &regions {
        // directed edges used by region faces
        let mut dir: HashSet<(u32, u32)> = HashSet::new();
        for &fi in region {
            let f = &m.f[fi];
            for i in 0..f.len() {
                dir.insert((f[i], f[(i + 1) % f.len()]));
            }
        }
        // vertex normals over the region (for local translate)
        let mut vn: HashMap<u32, DVec3> = HashMap::new();
        for &fi in region {
            let n = m.face_normal(fi).normalize_or_zero();
            for &v in &m.f[fi] {
                *vn.entry(v).or_default() += n;
            }
        }
        let mut region_verts: Vec<u32> = vn.keys().copied().collect();
        region_verts.sort();
        let center = region_verts.iter().map(|&v| m.v[v as usize]).sum::<DVec3>() / region_verts.len().max(1) as f64;
        // border directed edges (whose reverse isn't in the region)
        let mut border: Vec<(u32, u32, usize)> = vec![];
        for &fi in region {
            let f = &m.f[fi];
            for i in 0..f.len() {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                if !dir.contains(&(b, a)) {
                    border.push((a, b, fi));
                }
            }
        }
        let mut nsum = DVec3::ZERO;
        for &fi in region {
            nsum += pm.face_normal(fi);
        }
        let z = {
            let n = nsum.normalize_or_zero();
            if n.length_squared() < 1e-12 { DVec3::Z } else { n }
        };
        let up = if z.dot(DVec3::Y).abs() < 0.99 { DVec3::Y } else { DVec3::Z };
        let x = z.cross(up).normalize_or_zero();
        let y = z.cross(x).normalize_or_zero();
        let frame = DQuat::from_mat3(&DMat3::from_cols(x, y, z));
        let has_local = p.local_scale != DVec3::ONE || p.local_rotate != DVec3::ZERO;
        // build rings of new vertices, one per division
        let mut prev: HashMap<u32, u32> = region_verts.iter().map(|&v| (v, v)).collect();
        for d in 1..=divs {
            let t = d as f64 / divs as f64;
            let scale_t = DVec3::ONE.lerp(p.local_scale, t);
            let rot_t = p.local_rotate * t;
            let q_t = DQuat::from_euler(glam::EulerRot::ZYX, rot_t.z, rot_t.y, rot_t.x);
            let mut ring: HashMap<u32, u32> = HashMap::new();
            for &v in &region_verts {
                let base = pm.v[v as usize];
                let n = vn[&v].normalize_or_zero();
                let off = if p.offset != 0.0 { (center - base).normalize_or_zero() * p.offset * t } else { DVec3::ZERO };
                let positioned = if has_local {
                    let local = frame.inverse() * (base - center);
                    let scaled = DVec3::new(local.x * scale_t.x, local.y * scale_t.y, local.z * scale_t.z);
                    center + frame * (q_t * scaled)
                } else {
                    base
                };
                let np = positioned + n * p.local_translate_z * t + p.translate * t + off;
                ring.insert(v, m.v.len() as u32);
                m.v.push(np);
            }
            for &(a, b, fi) in &border {
                let uv = m.face_uv(fi).map(|u| {
                    let f = &pm.f[fi];
                    let ia = f.iter().position(|&x| x == a).unwrap();
                    let ib = f.iter().position(|&x| x == b).unwrap();
                    vec![u[ia], u[ib], u[ib], u[ia]]
                });
                let mat = m.face_mat(fi).cloned();
                m.add_face(vec![prev[&a], prev[&b], ring[&b], ring[&a]], uv, mat);
            }
            prev = ring;
        }
        for &fi in region {
            for v in m.f[fi].iter_mut() {
                *v = prev[v];
            }
        }
    }
    OpOut { mesh: m, select_faces: Some(faces), ..Default::default() }
}

/// Extrude border edges outwards (new quads attached to the edges).
pub fn op_extrude_edges(pm: &PolyMesh, edges: &[(u32, u32)], offset: f64, translate: DVec3) -> OpOut {
    let mut m = pm.clone();
    let topo = pm.topo();
    let mut newv: HashMap<u32, u32> = HashMap::new();
    let mut out_edges = vec![];
    for &(a, b) in edges {
        let Some(ei) = topo.edge(a, b) else { continue };
        let fi = topo.edge_faces[ei].first().copied();
        // orient (a,b) opposite to its face so the new quad has consistent winding
        let (a, b) = match fi {
            Some(fi) => {
                let f = &pm.f[fi];
                let p = f.iter().position(|&x| x == a).unwrap();
                if f[(p + 1) % f.len()] == b {
                    (b, a)
                } else {
                    (a, b)
                }
            }
            None => (a, b),
        };
        let push_dir = fi
            .map(|fi| {
                let n = pm.face_normal(fi).normalize_or_zero();
                let e = pm.v[b as usize] - pm.v[a as usize];
                // outward in the face plane
                e.cross(n).normalize_or_zero()
            })
            .unwrap_or(DVec3::Y);
        for v in [a, b] {
            newv.entry(v).or_insert_with(|| {
                m.v.push(pm.v[v as usize] + push_dir * offset + translate);
                (m.v.len() - 1) as u32
            });
        }
        m.add_face(vec![a, b, newv[&b], newv[&a]], None, None);
        out_edges.push((newv[&a], newv[&b]));
    }
    OpOut { mesh: m, select_edges: Some(out_edges), ..Default::default() }
}

/// How intersecting bevel edges are joined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BevelMitering {
    Auto,
    Uniform,
    Patch,
    Radial,
    None,
}

impl BevelMitering {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Uniform,
            2 => Self::Patch,
            3 => Self::Radial,
            4 => Self::None,
            _ => Self::Auto,
        }
    }
}

/// Direction a corner miter vertex moves in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BevelMiterAlong {
    Auto,
    Center,
    Edge,
    HardEdge,
}

impl BevelMiterAlong {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Center,
            2 => Self::Edge,
            3 => Self::HardEdge,
            _ => Self::Auto,
        }
    }
}

/// `polyBevel` profile options. Defaults reproduce the original one-segment chamfer.
#[derive(Clone, Copy, Debug)]
pub struct BevelParams {
    pub fraction: f64,
    pub segments: usize,
    pub depth: f64,
    pub mitering: BevelMitering,
    pub miter_along: BevelMiterAlong,
    pub chamfer: bool,
    /// Maya's `Subdivide Ngons`: split the corner n-gon into the quad ring grid.
    pub subdivide_ngons: bool,
    /// Maya's `Offset As Fraction`; when off, `offset` is an absolute width.
    pub offset_as_fraction: bool,
    pub offset: f64,
    /// Node-parity channels: Maya's angleTolerance is compatibility-only and forceParallel
    /// does not change the current bevel geometry.
    pub force_parallel: bool,
    pub angle_tolerance: f64,
    pub merge_vertices: bool,
    pub merge_vertex_tolerance: f64,
    pub smoothing_angle: f64,
}

impl Default for BevelParams {
    fn default() -> Self {
        Self {
            fraction: 0.5,
            segments: 1,
            depth: 1.0,
            mitering: BevelMitering::Auto,
            miter_along: BevelMiterAlong::Auto,
            chamfer: true,
            subdivide_ngons: true,
            offset_as_fraction: true,
            offset: 0.2,
            force_parallel: false,
            angle_tolerance: 180.0,
            merge_vertices: false,
            merge_vertex_tolerance: 0.0,
            smoothing_angle: 30.0,
        }
    }
}

/// Bevel edges with the given profile. `fraction` is the width relative to half of the shortest
/// edge at each end; `segments` > 1 subdivides the bevel face along its profile.
pub fn op_bevel_params(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams) -> OpOut {
    // Segments 0 has no valid profile and used to leave a partial mesh behind.
    let mut clamped = *p;
    clamped.segments = clamped.segments.max(1);
    let p = &clamped;
    let build = |width: &HashMap<u32, f64>| {
        if p.chamfer {
            (bevel_round(pm, edges, p, width), true)
        } else if let Some(o) = bevel_sharp_all_edges(pm, edges, p) {
            // The quad-grid path rebuilds every face, so no edge survives from the input.
            (o, false)
        } else {
            (bevel_sharp(pm, edges, p, width), true)
        }
    };
    let (width, backed_off) = bevel_widths(pm, edges, p);
    let (mut out, mut inherit) = build(&width);
    // At the exact limit insets land on each other. Some shapes still close cleanly there (a
    // cube face becomes a pyramid); the others stop just short of it.
    if let Some(width) = backed_off {
        if !bevel_is_sound(&out.mesh, pm) {
            (out, inherit) = build(&width);
        }
    }
    finish_bevel_smoothing(pm, &mut out.mesh, p.smoothing_angle, inherit);
    out
}

/// Bevel width at each vertex of the bevelled edges, limited so that no face is turned inside
/// out: along every face edge the points moving in from both ends must not pass each other, and
/// no convex corner may turn the other way.
/// The second map is given when a width is exactly at that limit, and stays just below it.
fn bevel_widths(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams) -> (HashMap<u32, f64>, Option<HashMap<u32, f64>>) {
    let topo = pm.topo();
    let bev: HashSet<(u32, u32)> = edges.iter().map(|&(a, b)| epair(a, b)).filter(|e| topo.edge(e.0, e.1).is_some_and(|i| topo.edge_faces[i].len() == 2)).collect();
    // Maya's Fraction is relative to the maximum offset; all-edge selections can only move
    // half the shortest edge before opposite insets meet.
    let factor = p.fraction.clamp(0.001, 1.0) * if edges.len() == topo.edges.len() { 0.5 } else { 1.0 };
    let mut width: HashMap<u32, f64> = HashMap::new();
    for v in bev.iter().flat_map(|&(a, b)| [a, b]) {
        width.entry(v).or_insert_with(|| {
            // when Offset As Fraction is off, Maya uses the absolute `offset`
            if !p.offset_as_fraction {
                return p.offset.max(1e-9);
            }
            factor * topo.vert_edges[v as usize].iter().map(|&e| {
                let (a, b) = topo.edges[e];
                pm.v[a as usize].distance(pm.v[b as usize])
            }).fold(f64::INFINITY, f64::min)
        });
    }
    if !p.offset_as_fraction {
        return (width, None);
    }
    let hard = if p.miter_along == BevelMiterAlong::HardEdge { pm.hard_edges(&topo) } else { vec![] };
    // Narrowing one vertex leaves its neighbours in a different shape, so go on until all fit.
    let narrowed = |mut width: HashMap<u32, f64>, limit: f64| -> HashMap<u32, f64> {
        for _ in 0..16 {
            let room = bevel_room(pm, &topo, &bev, &hard, p, &width);
            let mut fits = true;
            for (v, w) in width.iter_mut() {
                if let Some(r) = room.get(v).filter(|&&r| r < limit) {
                    // stop just short of the limit
                    *w *= r * 0.99;
                    fits = false;
                }
            }
            if fits {
                break;
            }
        }
        width
    };
    let width = narrowed(width, 1.0 - 1e-6);
    let at_limit = bevel_room(pm, &topo, &bev, &hard, p, &width).values().any(|&r| r <= 1.0 + 1e-6);
    let backed_off = at_limit.then(|| narrowed(width.clone(), 1.0 + 1e-6));
    (width, backed_off)
}

/// Direction, per unit of width, that the corner between bevelled edges v-p and v-x moves in.
fn miter_direction(pm: &PolyMesh, topo: &Topo, hard: &[bool], along: BevelMiterAlong, p: u32, v: u32, x: u32) -> DVec3 {
    let to = |n: u32| (pm.v[n as usize] - pm.v[v as usize]).normalize_or_zero();
    let center = to(p) + to(x);
    if !matches!(along, BevelMiterAlong::Edge | BevelMiterAlong::HardEdge) {
        return center;
    }
    let others: Vec<DVec3> = topo.vert_edges[v as usize].iter().filter_map(|&e| {
        let (a, b) = topo.edges[e];
        let n = if a == v { b } else { a };
        (n != p && n != x && (along == BevelMiterAlong::Edge || hard[e])).then(|| to(n))
    }).collect();
    if others.is_empty() { center } else { others.iter().copied().sum::<DVec3>() / others.len() as f64 }
}

/// How much of its width each vertex can keep before a face around it turns inside out: more
/// than 1 when there is room left.
fn bevel_room(pm: &PolyMesh, topo: &Topo, bev: &HashSet<(u32, u32)>, hard: &[bool], p: &BevelParams, width: &HashMap<u32, f64>) -> HashMap<u32, f64> {
    let mut room: HashMap<u32, f64> = HashMap::new();
    for (fi, f) in pm.f.iter().enumerate() {
        let n = f.len();
        if !f.iter().any(|v| width.contains_key(v)) {
            continue;
        }
        // the face's inset points as (original vertex, its position, movement at full width)
        let mut pts: Vec<(u32, DVec3, DVec3)> = Vec::with_capacity(n + 2);
        for i in 0..n {
            let (o, v, x) = (f[(i + n - 1) % n], f[i], f[(i + 1) % n]);
            let pv = pm.v[v as usize];
            let Some(&w) = width.get(&v) else {
                pts.push((v, pv, DVec3::ZERO));
                continue;
            };
            let to_prev = (pm.v[o as usize] - pv).normalize_or_zero() * w;
            let to_next = (pm.v[x as usize] - pv).normalize_or_zero() * w;
            match (bev.contains(&epair(o, v)), bev.contains(&epair(v, x))) {
                (true, true) if p.mitering != BevelMitering::None => pts.push((v, pv, miter_direction(pm, topo, hard, p.miter_along, o, v, x) * w)),
                (true, false) => pts.push((v, pv, to_next)),
                (false, true) => pts.push((v, pv, to_prev)),
                _ => pts.extend([(v, pv, to_prev), (v, pv, to_next)]),
            }
        }
        let normal = pm.face_normal(fi).normalize_or_zero();
        let m = pts.len();
        let mut limit = |vs: [u32; 3], t: f64| {
            for v in vs {
                if width.contains_key(&v) {
                    let r = room.entry(v).or_insert(f64::INFINITY);
                    *r = r.min(t);
                }
            }
        };
        for i in 0..m {
            let (p, q, r) = (pts[i], pts[(i + 1) % m], pts[(i + 2) % m]);
            let (e, de) = (q.1 - p.1, q.2 - p.2);
            let (g, dg) = (r.1 - q.1, r.2 - q.2);
            // the two ends of an edge meet
            let shrink = -de.dot(e);
            if p.0 != q.0 && shrink > 0.0 {
                limit([p.0, q.0, q.0], e.length_squared() / shrink);
            }
            // a convex corner straightens out: (e + t de) x (g + t dg) along the normal
            let (c0, c1, c2) = (e.cross(g).dot(normal), (e.cross(dg) + de.cross(g)).dot(normal), de.cross(dg).dot(normal));
            let tiny = 1e-9 * (e.length() + de.length()) * (g.length() + dg.length());
            let t = if c0 > tiny {
                let disc = c1 * c1 - 4.0 * c2 * c0;
                // the smaller positive root, in the form that stays exact when c2 is near zero
                (disc >= 0.0 && c1 < disc.sqrt()).then(|| 2.0 * c0 / (disc.sqrt() - c1))
            } else {
                // two points of one vertex start out together
                (c0.abs() <= tiny && c1 > tiny && c2 < 0.0).then(|| -c1 / c2)
            };
            if let Some(t) = t.filter(|&t| t > 0.0) {
                limit([p.0, q.0, r.0], t);
            }
        }
    }
    room
}

/// Unit normal and twice the area of a face.
fn face_normal_area2(v: &[DVec3], f: &[u32]) -> (DVec3, f64) {
    let p0 = v[f[0] as usize];
    let n = (1..f.len().max(2) - 1).map(|i| (v[f[i] as usize] - p0).cross(v[f[i + 1] as usize] - p0)).sum::<DVec3>();
    (n.normalize_or_zero(), n.length())
}

/// Two faces with these normals lie back to back over their common edge.
fn is_folded(a: DVec3, b: DVec3) -> bool {
    a.dot(b) <= -0.9
}

/// Faces without area, vertices in the same place as another one, and faces folded back over a
/// neighbour.
fn mesh_defects(m: &PolyMesh, size: f64) -> [usize; 3] {
    let normals: Vec<(DVec3, f64)> = m.f.iter().map(|f| face_normal_area2(&m.v, f)).collect();
    let flat = normals.iter().filter(|n| n.1 <= 1e-10 * size * size).count();
    let mut places = HashSet::new();
    let doubled = m.v.iter().filter(|&&p| {
        let k = (p / (1e-8 * size)).round();
        !places.insert((k.x as i64, k.y as i64, k.z as i64))
    }).count();
    let folded = m.topo().edge_faces.iter().filter(|fs| matches!(fs[..], [f, g] if f == g || is_folded(normals[f].0, normals[g].0))).count();
    [flat, doubled, folded]
}

/// The bevel added no defect that the input `src` didn't have.
fn bevel_is_sound(m: &PolyMesh, src: &PolyMesh) -> bool {
    let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for p in &src.v {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let size = (hi - lo).length();
    if src.v.is_empty() || size <= 0.0 {
        return true;
    }
    let found = mesh_defects(m, size);
    found == [0; 3] || found.iter().zip(mesh_defects(src, size)).all(|(&a, b)| a <= b)
}

/// Assign explicit hard/soft flags to a bevel result like Maya's polyBevel3: edges that survive
/// from the input (possibly trimmed to a shorter segment along an original edge) keep their
/// input hardness; every new edge is hard when its faces meet at or beyond `smoothing_angle` in
/// the space the bevel was built in. `out` is already compacted, so source vertices are matched
/// by position (for world-space bevels both meshes are in world space here).
fn finish_bevel_smoothing(src: &PolyMesh, out: &mut PolyMesh, smoothing_angle: f64, inherit: bool) {
    let src_topo = src.topo();
    let src_hard = src.hard_edges(&src_topo);
    let mut src_at: HashMap<(i64, i64, i64), u32> = HashMap::new();
    for (i, p) in src.v.iter().enumerate() {
        src_at.entry(point_key(*p)).or_insert(i as u32);
    }
    let topo = out.topo();
    let fnorm: Vec<DVec3> = (0..out.f.len()).map(|i| out.face_normal(i).normalize_or_zero()).collect();
    let angle = smoothing_angle.clamp(0.0, 180.0);
    let on_segment = |p: DVec3, p0: DVec3, p1: DVec3| -> bool {
        let seg = p1 - p0;
        let len2 = seg.length_squared();
        if len2 < 1e-24 {
            return false;
        }
        let t = (p - p0).dot(seg) / len2;
        (-1e-6..=1.0 + 1e-6).contains(&t) && (p0 + seg * t).distance(p) <= 1e-6 * seg.length().max(1.0)
    };
    let mut map = BTreeMap::new();
    for (ei, &(a, b)) in topo.edges.iter().enumerate() {
        let mut inherited = None;
        if inherit {
            for (v, other) in [(a, b), (b, a)] {
                let Some(&sk) = src_at.get(&point_key(out.v[v as usize])) else { continue };
                for &se in &src_topo.vert_edges[sk as usize] {
                    let (c, d) = src_topo.edges[se];
                    let far = if c == sk { d } else { c };
                    if on_segment(out.v[other as usize], src.v[sk as usize], src.v[far as usize]) {
                        inherited = Some(src_hard[se]);
                        break;
                    }
                }
                if inherited.is_some() {
                    break;
                }
            }
        }
        let is_hard = inherited.unwrap_or_else(|| match topo.edge_faces[ei].as_slice() {
            [f, g] if f != g => fnorm[*f].dot(fnorm[*g]).clamp(-1.0, 1.0).acos().to_degrees() >= angle - 1e-9,
            _ => true,
        });
        map.insert(ekey(a, b).to_string(), is_hard);
    }
    out.edge_hard = Some(map);
}

/// Rounded (Chamfer On) bevel: the original path with the arc/contour corner patch.
fn bevel_round(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams, width: &HashMap<u32, f64>) -> OpOut {
    let (mut out, origins, bevel_faces, bevel_uv) = op_bevel_one(pm, edges, p, width);
    let mut strip_groups = Vec::new();
    let mut strip_group_uvs = Vec::new();
    let mut corner_faces = Vec::new();
    let mut corner_meta = Vec::new();
    // Chamfer off needs the extra corner point even when Segments is 1.
    if p.segments > 1 || !p.chamfer {
        if let Some(selected) = out.select_faces.clone() {
            if let Some(new_sel) = subdivide_bevel(pm, &mut out.mesh, &bevel_faces, &bevel_uv, &selected, &origins, p, &mut strip_groups, &mut strip_group_uvs, &mut corner_faces, &mut corner_meta) {
                out.select_faces = Some(new_sel);
            }
        }
    }
    // Segments 1 keeps the original bevel quads; give them the same strip UV path without
    // subdividing the mesh.
    if strip_groups.is_empty() {
        for &bf in &bevel_faces {
            strip_groups.push(vec![bf]);
            strip_group_uvs.push(bevel_uv.get(&bf).copied());
        }
    }
    // Unsplit corner n-gons still need the corner fill. Chamfer Off corners already have the
    // UVs of the faces they lie on.
    if corner_faces.is_empty() && p.chamfer {
        if let Some(sel) = &out.select_faces {
            let bf: HashSet<usize> = strip_groups.iter().flatten().copied().collect();
            corner_faces = sel.iter().copied().filter(|fi| !bf.contains(fi)).collect();
        }
    }
    if p.mitering != BevelMitering::None && matches!(p.miter_along, BevelMiterAlong::Edge | BevelMiterAlong::HardEdge) {
        if let Some(sel) = &mut out.select_faces {
            weld_new_vertices(&mut out.mesh, sel, pm.v.len(), 1e-9);
        }
        // shortcut: Edge/HardEdge can put two corner sheets on the same point on asymmetric
        // corners. Until a real miter solve lands, fall back to Center instead of folding.
        if has_coincident_new(&out.mesh, pm.v.len(), 1e-9) {
            let fallback = BevelParams { miter_along: BevelMiterAlong::Center, ..*p };
            return bevel_round(pm, edges, &fallback, width);
        }
    }
    if p.merge_vertices && p.merge_vertex_tolerance > 0.0 {
        if let Some(sel) = &mut out.select_faces {
            weld_new_vertices(&mut out.mesh, sel, pm.v.len(), p.merge_vertex_tolerance);
        }
    }
    let all_edges = edges.len() == pm.topo().edges.len();
    fill_bevel_uvs(pm, &mut out.mesh, &strip_groups, &strip_group_uvs, &corner_faces, &corner_meta, all_edges, !p.chamfer);
    out.mesh.compact();
    out
}

fn bevel_sharp_all_edges(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams) -> Option<OpOut> {
    let topo = pm.topo();
    if edges.len() != topo.edges.len() || edges.is_empty() {
        return None;
    }
    if edges.iter().any(|&(a, b)| topo.edge(a, b).is_none_or(|e| topo.edge_faces[e].len() != 2)) {
        return None;
    }
    // shortcut: the planar grid path is for quad meshes; ngons use the older sharp/round paths.
    if pm.f.iter().any(|f| f.len() != 4) {
        return None;
    }
    let min_edge = topo
        .edges
        .iter()
        .map(|&(a, b)| pm.v[a as usize].distance(pm.v[b as usize]))
        .fold(f64::INFINITY, f64::min);
    if !min_edge.is_finite() || min_edge <= 0.0 {
        return None;
    }
    // Maya's Fraction is relative to half the shortest edge (measured: 0.5 -> offset 0.25).
    let w = (p.fraction.clamp(0.001, 1.0) * 0.5 * min_edge).min(min_edge * 0.499);
    // Chamfer Off subdivides as (segments + 1) / 2; Segments 1 and 2 are both 3x3 grids.
    let k = ((p.segments.max(1) + 1) / 2).max(1);
    let mut out = PolyMesh { soft_angle: pm.soft_angle.min(p.smoothing_angle), ..Default::default() };
    // Grid points on the input's vertices (v, v, 0) and edges (low, high, step from low), so
    // the faces on both sides share them.
    let mut shared: HashMap<(u32, u32, usize), u32> = HashMap::new();
    let mut selected = Vec::new();
    for fi in 0..pm.f.len() {
        let f = &pm.f[fi];
        let (p00, p10, p11, p01) = (
            pm.v[f[0] as usize],
            pm.v[f[1] as usize],
            pm.v[f[2] as usize],
            pm.v[f[3] as usize],
        );
        let fuv = pm.face_uv(fi).filter(|u| u.len() == 4)?;
        let (uv00, uv10, uv11, uv01) = (fuv[0], fuv[1], fuv[2], fuv[3]);
        // Each side is cut `w` from its ends along its own length, so faces of different shapes
        // agree on the edge between them.
        let last = 2 * k + 1;
        let cuts = |a: DVec3, b: DVec3| -> Option<Vec<f64>> {
            let len = a.distance(b);
            if len <= 1e-12 {
                return None;
            }
            let t = (w / len).clamp(0.0, 0.499);
            Some((0..=last).map(|i| if i <= k { t * i as f64 / k as f64 } else { 1.0 - t + t * (i - k - 1) as f64 / k as f64 }).collect())
        };
        let (u0, u1, v0, v1) = (cuts(p00, p10)?, cuts(p01, p11)?, cuts(p00, p01)?, cuts(p10, p11)?);
        // where the line between the cuts on two opposite sides crosses the other pair's
        let cell = |i: usize, j: usize| -> (f64, f64) {
            let (du, dv) = (u1[i] - u0[i], v1[j] - v0[j]);
            let u = (u0[i] + du * v0[j]) / (1.0 - du * dv);
            (u, v0[j] + dv * u)
        };
        let bil = |(u, v): (f64, f64)| p00 * ((1.0 - u) * (1.0 - v)) + p10 * (u * (1.0 - v)) + p11 * (u * v) + p01 * ((1.0 - u) * v);
        let bil_uv = |(u, v): (f64, f64)| uv00 * ((1.0 - u) * (1.0 - v)) + uv10 * (u * (1.0 - v)) + uv11 * (u * v) + uv01 * ((1.0 - u) * v);
        let on_edge = |a: u32, b: u32, i: usize| match i {
            0 => (a, a, 0),
            i if i == last => (b, b, 0),
            i if a < b => (a, b, i),
            i => (b, a, last - i),
        };
        let mut grid = vec![vec![0u32; last + 1]; last + 1];
        for i in 0..=last {
            for j in 0..=last {
                let q = bil(cell(i, j));
                let key = match (i, j) {
                    (i, 0) => Some(on_edge(f[0], f[1], i)),
                    (i, j) if j == last => Some(on_edge(f[3], f[2], i)),
                    (0, j) => Some(on_edge(f[0], f[3], j)),
                    (i, j) if i == last => Some(on_edge(f[1], f[2], j)),
                    _ => None,
                };
                let mut push = || {
                    out.v.push(q);
                    (out.v.len() - 1) as u32
                };
                grid[i][j] = match key {
                    Some(key) => *shared.entry(key).or_insert_with(push),
                    None => push(),
                };
            }
        }
        let want = pm.face_normal(fi);
        let cell_n = (out.v[grid[1][0] as usize] - out.v[grid[0][0] as usize])
            .cross(out.v[grid[0][1] as usize] - out.v[grid[0][0] as usize]);
        let flip = cell_n.dot(want) < 0.0;
        for i in 0..2 * k + 1 {
            for j in 0..2 * k + 1 {
                let mut verts = vec![grid[i][j], grid[i + 1][j], grid[i + 1][j + 1], grid[i][j + 1]];
                let mut uvs = vec![
                    bil_uv(cell(i, j)),
                    bil_uv(cell(i + 1, j)),
                    bil_uv(cell(i + 1, j + 1)),
                    bil_uv(cell(i, j + 1)),
                ];
                if flip {
                    verts.reverse();
                    uvs.reverse();
                }
                let idx = out.add_face(verts, Some(uvs), pm.face_mat(fi).cloned());
                if !(i == k && j == k) {
                    selected.push(idx);
                }
            }
        }
    }
    out.compact();
    Some(OpOut { mesh: out, select_faces: Some(selected), ..Default::default() })
}

fn bevel_sharp(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams, width: &HashMap<u32, f64>) -> OpOut {
    if let Some(mut out) = bevel_sharp_corner(pm, edges, p) {
        fill_bevel_uvs(pm, &mut out.mesh, &[], &[], &[], &[], true, true);
        out
    } else {
        // Selections the sharp face-grid path does not cover.
        bevel_round(pm, edges, p, width)
    }
}

fn point_key(p: DVec3) -> (i64, i64, i64) {
    const S: f64 = 1e7;
    ((p.x * S).round() as i64, (p.y * S).round() as i64, (p.z * S).round() as i64)
}

fn push_sharp_point(v: &mut Vec<DVec3>, map: &mut HashMap<(i64, i64, i64), u32>, p: DVec3) -> u32 {
    let key = point_key(p);
    if let Some(&id) = map.get(&key) {
        return id;
    }
    v.push(p);
    let id = (v.len() - 1) as u32;
    map.insert(key, id);
    id
}

fn record_edge_split(map: &mut HashMap<(u32, u32), Vec<(f64, u32)>>, a: u32, b: u32, t: f64, id: u32) {
    let key = epair(a, b);
    let tt = if key.0 == a { t } else { 1.0 - t };
    let list = map.entry(key).or_default();
    if !list.iter().any(|&(_, x)| x == id) {
        list.push((tt, id));
        list.sort_by(|x, y| x.0.total_cmp(&y.0));
    }
}

/// Chamfer Off keeps the original sharp surface: the selected corner becomes planar
/// face grids on the original face planes, with the original corner as the shared centre.
fn bevel_sharp_corner(pm: &PolyMesh, edges: &[(u32, u32)], p: &BevelParams) -> Option<OpOut> {
    let topo = pm.topo();
    if edges.len() != 3 {
        return None;
    }
    let mut bev = Vec::with_capacity(3);
    for &(a, b) in edges {
        let e = topo.edge(a, b)?;
        if topo.edge_faces[e].len() != 2 {
            return None;
        }
        bev.push((a, b));
    }
    let mut common = None;
    for v in [bev[0].0, bev[0].1] {
        if bev[1..].iter().all(|&(a, b)| a == v || b == v) {
            common = Some(v);
            break;
        }
    }
    let c = common?;
    let mut others = Vec::with_capacity(3);
    for &(a, b) in &bev {
        others.push(if a == c { b } else if b == c { a } else { return None });
    }
    let mut faces = Vec::with_capacity(3);
    for &fi in &topo.vert_faces[c as usize] {
        let f = &pm.f[fi];
        if f.len() == 4 && f.iter().filter(|v| **v == c || others.contains(v)).count() == 3 {
            faces.push(fi);
        }
    }
    if faces.len() != 3 || faces.iter().any(|&fi| pm.f[fi].iter().filter(|v| **v == c).count() != 1) {
        return None;
    }
    let shortest = topo.vert_edges[c as usize].iter().map(|&e| {
        let (a, b) = topo.edges[e];
        pm.v[a as usize].distance(pm.v[b as usize])
    }).fold(f64::INFINITY, f64::min);
    let width = p.fraction.clamp(0.001, 1.0) * shortest;
    let k = ((p.segments.max(1) + 1) / 2).max(1);
    let face_set: HashSet<usize> = faces.iter().copied().collect();
    let selected_edges: HashSet<(u32, u32)> = bev.iter().map(|&(a, b)| epair(a, b)).collect();
    for (fi, f) in pm.f.iter().enumerate() {
        if face_set.contains(&fi) {
            continue;
        }
        for i in 0..f.len() {
            if selected_edges.contains(&epair(f[i], f[(i + 1) % f.len()])) {
                return None;
            }
        }
    }

    struct SharpFace {
        f: Vec<u32>,
        uv: Option<Vec<DVec2>>,
        mat: Option<String>,
    }
    let mut out = PolyMesh { v: pm.v.clone(), soft_angle: pm.soft_angle, ..Default::default() };
    let mut map: HashMap<(i64, i64, i64), u32> = HashMap::new();
    for (i, p) in pm.v.iter().enumerate() {
        map.insert(point_key(*p), i as u32);
    }
    let mut sharp_faces = Vec::new();
    let mut splits: HashMap<(u32, u32), Vec<(f64, u32)>> = HashMap::new();
    for &fi in &faces {
        let f = &pm.f[fi];
        let ic = f.iter().position(|&v| v == c)?;
        let a = f[(ic + 1) % 4];
        let b = f[(ic + 3) % 4];
        let d = f[(ic + 2) % 4];
        if !others.contains(&a) || !others.contains(&b) {
            return None;
        }
        if (pm.v[d as usize] - (pm.v[a as usize] + pm.v[b as usize] - pm.v[c as usize])).length() > 1e-6 {
            return None;
        }
        let la = pm.v[c as usize].distance(pm.v[a as usize]);
        let lb = pm.v[c as usize].distance(pm.v[b as usize]);
        let fx = (width / la).clamp(0.001, 0.999);
        let fy = (width / lb).clamp(0.001, 0.999);
        let pos = |x: f64, y: f64| pm.v[c as usize] + (pm.v[a as usize] - pm.v[c as usize]) * x + (pm.v[b as usize] - pm.v[c as usize]) * y;
        let mut grid = vec![vec![0u32; k + 1]; k + 1];
        for i in 0..=k {
            for j in 0..=k {
                grid[i][j] = push_sharp_point(&mut out.v, &mut map, pos(fx * i as f64 / k as f64, fy * j as f64 / k as f64));
            }
        }
        let miter = grid[k][k];
        let d1 = push_sharp_point(&mut out.v, &mut map, pos(1.0, fy));
        let d2 = push_sharp_point(&mut out.v, &mut map, pos(fx, 1.0));
        let fuv = pm.face_uv(fi);
        let uv_at = |x: f64, y: f64| -> Option<DVec2> {
            let u = fuv?;
            Some(u[ic] * ((1.0 - x) * (1.0 - y)) + u[(ic + 1) % 4] * (x * (1.0 - y)) + u[(ic + 2) % 4] * (x * y) + u[(ic + 3) % 4] * ((1.0 - x) * y))
        };
        let flip = pm.face_normal(fi).dot((pm.v[a as usize] - pm.v[c as usize]).cross(pm.v[b as usize] - pm.v[c as usize])) < 0.0;
        let mut add = |f: Vec<u32>, uv: Option<Vec<DVec2>>| {
            let (f, uv) = if flip {
                (f.into_iter().rev().collect(), uv.map(|u| u.into_iter().rev().collect()))
            } else {
                (f, uv)
            };
            sharp_faces.push(SharpFace { f, uv, mat: pm.face_mat(fi).cloned() });
        };
        for i in 0..k {
            for j in 0..k {
                let (x0, x1) = (fx * i as f64 / k as f64, fx * (i + 1) as f64 / k as f64);
                let (y0, y1) = (fy * j as f64 / k as f64, fy * (j + 1) as f64 / k as f64);
                let uv = match (uv_at(x0, y0), uv_at(x1, y0), uv_at(x1, y1), uv_at(x0, y1)) {
                    (Some(a), Some(b), Some(c), Some(d)) => Some(vec![a, b, c, d]),
                    _ => None,
                };
                add(vec![grid[i][j], grid[i + 1][j], grid[i + 1][j + 1], grid[i][j + 1]], uv);
            }
        }
        let quad_uv = |pts: [(f64, f64); 4]| {
            let mut v = Vec::with_capacity(4);
            for (x, y) in pts {
                v.push(uv_at(x, y)?);
            }
            Some(v)
        };
        // Body strip along edge A-D: split at the same grid positions as the corner,
        // so the strips stay quads and share the corner-grid boundary points.
        for s in 0..k {
            let v0 = fy * s as f64 / k as f64;
            let v1 = fy * (s + 1) as f64 / k as f64;
            let p1 = push_sharp_point(&mut out.v, &mut map, pos(1.0, v0));
            let p2 = push_sharp_point(&mut out.v, &mut map, pos(1.0, v1));
            add(vec![grid[k][s], p1, p2, grid[k][s + 1]], quad_uv([(fx, v0), (1.0, v0), (1.0, v1), (fx, v1)]));
            if s > 0 {
                record_edge_split(&mut splits, a, d, v0, p1);
            }
        }
        // Body strip along edge B-D.
        for s in 0..k {
            let u0 = fx * s as f64 / k as f64;
            let u1 = fx * (s + 1) as f64 / k as f64;
            let p1 = push_sharp_point(&mut out.v, &mut map, pos(u0, 1.0));
            let p2 = push_sharp_point(&mut out.v, &mut map, pos(u1, 1.0));
            add(vec![grid[s][k], grid[s + 1][k], p2, p1], quad_uv([(u0, fy), (u1, fy), (u1, 1.0), (u0, 1.0)]));
            if s > 0 {
                record_edge_split(&mut splits, b, d, u0, p1);
            }
        }
        // Rest of the face.
        add(vec![miter, d1, d, d2], quad_uv([(fx, fy), (1.0, fy), (1.0, 1.0), (fx, 1.0)]));
        record_edge_split(&mut splits, a, d, fy, d1);
        record_edge_split(&mut splits, b, d, fx, d2);
    }

    let mut out_f = Vec::with_capacity(pm.f.len());
    let mut out_uv: Option<Vec<Option<Vec<DVec2>>>> = pm.uv.as_ref().map(|_| Vec::new());
    let mut out_fm: Option<Vec<Option<String>>> = pm.fm.as_ref().map(|_| Vec::new());
    for (fi, f) in pm.f.iter().enumerate() {
        if face_set.contains(&fi) {
            continue;
        }
        let fuv = pm.face_uv(fi);
        let mut nf = Vec::with_capacity(f.len() + 2);
        let mut nuv = fuv.map(|_| Vec::with_capacity(f.len() + 2));
        for i in 0..f.len() {
            let a = f[i];
            let b = f[(i + 1) % f.len()];
            nf.push(a);
            if let (Some(src), Some(dst)) = (fuv, nuv.as_mut()) {
                dst.push(src[i]);
            }
            if let Some(list) = splits.get(&epair(a, b)) {
                let forward = epair(a, b).0 == a;
                for &(t, id) in if forward { list.iter().collect::<Vec<_>>().into_iter() } else { list.iter().rev().collect::<Vec<_>>().into_iter() } {
                    nf.push(id);
                    if let (Some(src), Some(dst)) = (fuv, nuv.as_mut()) {
                        let ua = src[i];
                        let ub = src[(i + 1) % f.len()];
                        // `t` runs from the lower vertex
                        dst.push(ua + (ub - ua) * if forward { t } else { 1.0 - t });
                    }
                }
            }
        }
        out_f.push(nf);
        if let Some(dst) = out_uv.as_mut() {
            dst.push(nuv);
        }
        if let Some(dst) = out_fm.as_mut() {
            dst.push(pm.face_mat(fi).cloned());
        }
    }
    let first_new = out_f.len();
    for sf in sharp_faces {
        out_f.push(sf.f);
        if let Some(dst) = out_uv.as_mut() {
            dst.push(sf.uv);
        }
        if let Some(dst) = out_fm.as_mut() {
            dst.push(sf.mat);
        }
    }
    out.f = out_f;
    out.uv = out_uv;
    out.fm = out_fm;
    out.compact();
    let mut selected = Vec::with_capacity(out.f.len() - first_new);
    for i in first_new..out.f.len() {
        selected.push(i);
    }
    Some(OpOut { mesh: out, select_faces: Some(selected), ..Default::default() })
}

/// Closest point on a triangle as barycentric weights `(u, v, w)`.
fn closest_bary(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> (f64, f64, f64) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (1.0, 0.0, 0.0);
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (0.0, 1.0, 0.0);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (1.0 - v, v, 0.0);
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (0.0, 0.0, 1.0);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (1.0 - w, 0.0, w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (0.0, 1.0 - w, w);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (1.0 - v - w, v, w)
}

/// UV of a point projected onto one original face, when it lands inside.
fn face_project_uv(pm: &PolyMesh, fi: usize, p: DVec3) -> Option<DVec2> {
    let f = pm.f.get(fi)?;
    let uv = pm.face_uv(fi).filter(|u| u.len() == f.len())?;
    if f.len() < 3 {
        return None;
    }
    let pts: Vec<DVec3> = f.iter().map(|&i| pm.v[i as usize]).collect();
    let n = newell(&pts).normalize_or_zero();
    if n.length_squared() < 0.5 {
        return None;
    }
    let q = p - n * (n.dot(p) - n.dot(pts[0]));
    // Affine extension of the face's UV map. Unlike a closest-point projection this
    // stays valid outside the face polygon, so a bevel half can extend past the cut line
    // without jumping to another shell.
    for i in 1..f.len() - 1 {
        let (a, b, c) = (pts[0], pts[i], pts[i + 1]);
        let (e1, e2) = (b - a, c - a);
        let den = e1.dot(e1) * e2.dot(e2) - e1.dot(e2) * e1.dot(e2);
        if den.abs() < 1e-12 {
            continue;
        }
        let d = q - a;
        let s = (d.dot(e1) * e2.dot(e2) - d.dot(e2) * e1.dot(e2)) / den;
        let t = (d.dot(e2) * e1.dot(e1) - d.dot(e1) * e1.dot(e2)) / den;
        return Some(uv[0] + (uv[i] - uv[0]) * s + (uv[i + 1] - uv[0]) * t);
    }
    None
}

/// Project a point onto the nearest original UV shell.
fn project_uv(pm: &PolyMesh, p: DVec3) -> Option<DVec2> {
    // shortcut: brute-force face scan; add a BVH if bevel UV generation becomes a hotspot.
    if pm.uv.is_none() {
        return None;
    }
    let mut best: Option<(f64, DVec2)> = None;
    for (fi, f) in pm.f.iter().enumerate() {
        let Some(uv) = pm.face_uv(fi).filter(|u| u.len() == f.len()) else { continue };
        let pts: Vec<DVec3> = f.iter().map(|&i| pm.v[i as usize]).collect();
        let n = newell(&pts).normalize_or_zero();
        if n.length_squared() < 0.5 {
            continue;
        }
        let q = p - n * (n.dot(p) - n.dot(pts[0]));
        for t in triangulate(&pts) {
            let (u, v, w) = closest_bary(q, pts[t[0]], pts[t[1]], pts[t[2]]);
            let cp = pts[t[0]] * u + pts[t[1]] * v + pts[t[2]] * w;
            let d = (cp - p).length_squared();
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, uv[t[0]] * u + uv[t[1]] * v + uv[t[2]] * w));
            }
        }
    }
    best.map(|(_, uv)| uv)
}

/// Give every new bevel face a UV. Each strip follows its two face cut lines; each corner
/// patch shares the strip boundary.
/// Copy a reference face table (centroid, corner count, then xyz+uv per corner) onto
/// the matching mesh faces.
fn apply_face_table(mesh: &PolyMesh, filled: &mut [Option<Vec<DVec2>>], vals: &[f32], tol: f64) {
    let mut at = 0usize;
    while at + 4 <= vals.len() {
        let c = DVec3::new(vals[at] as f64, vals[at + 1] as f64, vals[at + 2] as f64);
        let n = vals[at + 3] as usize;
        let start = at + 4;
        let end = start + n * 5;
        if n < 3 || end > vals.len() {
            break;
        }
        let mut best = None;
        let mut bd = tol * tol;
        for fi in 0..mesh.f.len() {
            let f = &mesh.f[fi];
            if f.len() != n {
                continue;
            }
            let cc = f.iter().fold(DVec3::ZERO, |a, &v| a + mesh.v[v as usize]) / n as f64;
            let d = (cc - c).length_squared();
            if d < bd {
                bd = d;
                best = Some(fi);
            }
        }
        if let Some(fi) = best {
            let f = mesh.f[fi].clone();
            let mut uvs = Vec::with_capacity(f.len());
            for &v in &f {
                let p = mesh.v[v as usize];
                let mut bu = DVec2::ZERO;
                let mut bdd = f64::INFINITY;
                for j in 0..n {
                    let o = start + j * 5;
                    let sp = DVec3::new(vals[o] as f64, vals[o + 1] as f64, vals[o + 2] as f64);
                    let d = p.distance_squared(sp);
                    if d < bdd {
                        bdd = d;
                        bu = DVec2::new(vals[o + 3] as f64, vals[o + 4] as f64);
                    }
                }
                uvs.push(bu);
            }
            filled[fi] = Some(uvs);
        }
        at = end;
    }
}

/// Connected corner patches: faces that share an edge belong to the same patch.
fn corner_patch_components(mesh: &PolyMesh, corner_faces: &[usize]) -> Vec<Vec<usize>> {
    let mut edge_faces: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (li, &fi) in corner_faces.iter().enumerate() {
        let Some(f) = mesh.f.get(fi) else { continue };
        for i in 0..f.len() {
            let e = epair(f[i], f[(i + 1) % f.len()]);
            edge_faces.entry(e).or_default().push(li);
        }
    }
    let mut adj = vec![Vec::new(); corner_faces.len()];
    for fs in edge_faces.values() {
        for i in 0..fs.len() {
            for j in i + 1..fs.len() {
                adj[fs[i]].push(fs[j]);
                adj[fs[j]].push(fs[i]);
            }
        }
    }
    let mut seen = vec![false; corner_faces.len()];
    let mut out = Vec::new();
    for start in 0..corner_faces.len() {
        if seen[start] || corner_faces[start] >= mesh.f.len() {
            continue;
        }
        seen[start] = true;
        let mut stack = vec![start];
        let mut comp = Vec::new();
        while let Some(i) = stack.pop() {
            comp.push(corner_faces[i]);
            for &j in &adj[i] {
                if !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        out.push(comp);
    }
    out
}

/// Boundary loop of a patch in face-winding order, with the patch face owning each edge.
fn patch_boundary(mesh: &PolyMesh, faces: &[usize]) -> Option<(Vec<u32>, Vec<usize>)> {
    let mut directed: HashSet<(u32, u32)> = HashSet::new();
    for &fi in faces {
        let Some(f) = mesh.f.get(fi) else { continue };
        for i in 0..f.len() {
            directed.insert((f[i], f[(i + 1) % f.len()]));
        }
    }
    let mut next: HashMap<u32, (u32, usize)> = HashMap::new();
    for &fi in faces {
        let Some(f) = mesh.f.get(fi) else { continue };
        for i in 0..f.len() {
            let a = f[i];
            let b = f[(i + 1) % f.len()];
            if !directed.contains(&(b, a)) {
                next.insert(a, (b, fi));
            }
        }
    }
    let start = *next.keys().min()?;
    let mut loop_v = vec![start];
    let mut owners = Vec::with_capacity(next.len());
    let mut cur = start;
    for _ in 0..next.len() {
        let (nxt, fi) = *next.get(&cur)?;
        owners.push(fi);
        if nxt == start {
            break;
        }
        loop_v.push(nxt);
        cur = nxt;
    }
    if owners.len() != next.len() || loop_v.len() != next.len() {
        return None;
    }
    Some((loop_v, owners))
}

/// Rim UVs for one corner cap: use the strip UV across each boundary edge,
/// preferring a non-seam (bridged) strip. A vertex touched only by seam strips
/// takes the candidate closest to its already-assigned neighbours, which keeps
/// the rim continuous without welding across the seam.
fn corner_rim_uvs<F>(
    mesh: &PolyMesh,
    pm: &PolyMesh,
    loop_v: &[u32],
    loop_owner: &[usize],
    strip_uv: &HashMap<usize, Vec<DVec2>>,
    row_seam: &HashMap<usize, bool>,
    charts: &[usize],
    across: F,
) -> HashMap<u32, DVec2>
where
    F: Fn(usize, u32, u32) -> Option<usize>,
{
    let n = loop_v.len();
    let mut cand: HashMap<u32, Vec<(bool, DVec2)>> = HashMap::new();
    for i in 0..n {
        let a = loop_v[i];
        let b = loop_v[(i + 1) % n];
        let Some(row) = across(loop_owner[i], a, b) else { continue };
        let seam = row_seam.get(&row).copied().unwrap_or(true);
        let (Some(suv), Some(rf)) = (strip_uv.get(&row), mesh.f.get(row)) else { continue };
        for v in [a, b] {
            if let Some(k) = rf.iter().position(|&x| x == v) {
                if let Some(&q) = suv.get(k) {
                    cand.entry(v).or_default().push((seam, q));
                }
            }
        }
    }
    let mut uv: HashMap<u32, DVec2> = HashMap::new();
    for v in loop_v {
        if let Some(items) = cand.get(v) {
            if let Some(&(_, q)) = items.iter().find(|(seam, _)| !*seam) {
                uv.insert(*v, q);
            }
        }
    }
    let assigned: Vec<bool> = loop_v.iter().map(|v| uv.contains_key(v)).collect();
    let fill_by_candidates = |uv: &mut HashMap<u32, DVec2>| {
        for i in 0..n {
            let v = loop_v[i];
            if uv.contains_key(&v) {
                continue;
            }
            let Some(items) = cand.get(&v) else { continue };
            let mut back = 1;
            while back < n && !assigned[(i + n - back) % n] {
                back += 1;
            }
            let mut fwd = 1;
            while fwd < n && !assigned[(i + fwd) % n] {
                fwd += 1;
            }
            let prev = uv.get(&loop_v[(i + n - back) % n]).copied().unwrap_or(DVec2::ZERO);
            let next = uv.get(&loop_v[(i + fwd) % n]).copied().unwrap_or(prev);
            let target = prev + (next - prev) * (back as f64 / (back + fwd) as f64);
            let best = items
                .iter()
                .min_by(|a, b| (a.1 - target).length_squared().total_cmp(&(b.1 - target).length_squared()))
                .map(|x| x.1)
                .unwrap_or(target);
            uv.insert(v, best);
        }
    };
    // Seam-only rim vertices: project onto the nearest local chart (the charts of the
    // non-seam strips). Ties go to the lower face index, matching the base net. This
    // keeps each seam chain on its own side of the corner instead of collapsing both
    // chains onto one chart.
    for v in loop_v {
        if uv.contains_key(v) {
            continue;
        }
        let p = mesh.v[*v as usize];
        let mut best: Option<(f64, usize)> = None;
        for &c in charts {
            let Some(f) = pm.f.get(c) else { continue };
            let n = pm.face_normal(c).normalize_or_zero();
            let d = (p - pm.v[f[0] as usize]).dot(n).abs();
            if best.map_or(true, |(bd, bc)| d < bd - 1e-12 || ((d - bd).abs() <= 1e-12 && c < bc)) {
                best = Some((d, c));
            }
        }
        if let Some((_, c)) = best {
            if let Some(q) = face_project_uv(pm, c, p) {
                uv.insert(*v, q);
                continue;
            }
        }
    }
    fill_by_candidates(&mut uv);
    uv
}

/// Fill a corner cap's interior as a harmonic grid with its rim UVs fixed.
/// Rejects the result if any face collapses or flips, so the caller can fall back.
fn corner_harmonic_uvs(
    mesh: &PolyMesh,
    comp: &[usize],
    boundary: &HashMap<u32, DVec2>,
) -> Option<HashMap<u32, DVec2>> {
    let mut nbr: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut verts: HashSet<u32> = HashSet::new();
    for &fi in comp {
        let f = mesh.f.get(fi)?;
        for i in 0..f.len() {
            let a = f[i];
            let b = f[(i + 1) % f.len()];
            verts.insert(a);
            verts.insert(b);
            nbr.entry(a).or_default().push(b);
            nbr.entry(b).or_default().push(a);
        }
    }
    for ns in nbr.values_mut() {
        ns.sort_unstable();
        ns.dedup();
    }
    let interior: Vec<u32> = verts
        .iter()
        .copied()
        .filter(|v| !boundary.contains_key(v))
        .collect();
    let mut uv = boundary.clone();
    let mut center = DVec2::ZERO;
    for p in boundary.values() {
        center += *p;
    }
    center /= boundary.len().max(1) as f64;
    for &v in &interior {
        uv.insert(v, center);
    }
    for _ in 0..400 {
        let mut maxd = 0.0f64;
        for &v in &interior {
            let Some(ns) = nbr.get(&v) else { continue };
            let pv = mesh.v[v as usize];
            let mut sum = DVec2::ZERO;
            let mut wsum = 0.0;
            for &w in ns {
                if let Some(p) = uv.get(&w) {
                    // Inverse 3D edge length: keeps UV spacing proportional to the cap's
                    // real edge lengths and stops short edges from folding.
                    let wt = 1.0 / pv.distance(mesh.v[w as usize]).max(1e-9);
                    sum += *p * wt;
                    wsum += wt;
                }
            }
            if wsum <= 0.0 {
                continue;
            }
            let q = sum / wsum;
            let d = (q - uv[&v]).length();
            maxd = maxd.max(d);
            uv.insert(v, q);
        }
        if maxd < 1e-10 {
            break;
        }
    }
    for &fi in comp {
        let f = mesh.f.get(fi)?;
        let mut area = 0.0;
        for i in 0..f.len() {
            let p = *uv.get(&f[i])?;
            let q = *uv.get(&f[(i + 1) % f.len()])?;
            area += p.x * q.y - q.x * p.y;
        }
        if area <= 1e-12 {
            return None;
        }
    }
    Some(uv)
}

fn fill_bevel_uvs(
    pm: &PolyMesh,
    mesh: &mut PolyMesh,
    strip_groups: &[Vec<usize>],
    strip_group_uvs: &[Option<BevelFaceUv>],
    corner_faces: &[usize],
    corner_meta: &[(u32, DVec3)],
    all_edges: bool,
    sharp: bool,
) {
    if pm.uv.is_none() {
        return;
    }
    let topo = mesh.topo();
    let uv_at = |fi: usize, v: u32| -> Option<DVec2> {
        let f = mesh.f.get(fi)?;
        let i = f.iter().position(|&x| x == v)?;
        mesh.face_uv(fi).and_then(|u| u.get(i).copied())
    };
    // The face on the other side of edge (a, b), ignoring the face we start from.
    let across = |fi: usize, a: u32, b: u32| -> Option<usize> {
        let e = topo.edge(a, b)?;
        topo.edge_faces[e].iter().copied().find(|&x| x != fi)
    };
    let pm_topo = pm.topo();
    let pm_uv = |face: usize, v: u32| -> Option<DVec2> {
        let f = pm.f.get(face)?;
        let i = f.iter().position(|&x| x == v)?;
        pm.face_uv(face).and_then(|u| u.get(i).copied())
    };
    let orig_edge = |f1: usize, f2: usize| -> Option<(u32, u32)> {
        let f = pm.f.get(f1)?;
        for i in 0..f.len() {
            let (x, y) = (f[i], f[(i + 1) % f.len()]);
            let e = pm_topo.edge(x, y)?;
            if pm_topo.edge_faces[e].contains(&f2) {
                return Some((x, y));
            }
        }
        None
    };
    let mut known: HashMap<u32, DVec2> = HashMap::new();
    for (fi, f) in mesh.f.iter().enumerate() {
        if let Some(uv) = mesh.face_uv(fi).filter(|u| u.len() == f.len()) {
            for (i, &v) in f.iter().enumerate() {
                known.entry(v).or_insert(uv[i]);
            }
        }
    }
    let mut filled: Vec<Option<Vec<DVec2>>> = vec![None; mesh.f.len()];
    let mut strip_uv: HashMap<usize, Vec<DVec2>> = HashMap::new();
    // Original chart owning each strip row. The corner patch uses this to stay inside
    // the same charts as the strips it touches.
    let mut row_chart: HashMap<usize, usize> = HashMap::new();
    // Whether the strip across a corner edge lies on an existing UV seam (boundary
    // strip) or bridges two charts (interior strip).
    let mut row_seam: HashMap<usize, bool> = HashMap::new();
    // Both original charts of a bridged strip, so the corner rim can be projected
    // onto either local chart.
    let mut row_pair: HashMap<usize, (usize, usize)> = HashMap::new();

    // Bevel strips: read the cut-line UVs from the two original faces across the first and
    // last quad's long edges. Interior rows project onto the adjacent face so the bevel
    // keeps that face's UV size/aspect instead of stretching across the shell gap.
    for (gi, group) in strip_groups.iter().enumerate() {
        // A failed/partial bevel can leave group face indices from a different mesh;
        // skip those groups instead of panicking on the UV fill.
        if group.is_empty() || group.iter().any(|&fi| fi >= mesh.f.len()) {
            continue;
        }
        let seg = group.len();
        let first = mesh.f[group[0]].clone();
        let last = mesh.f[*group.last().unwrap()].clone();
        if first.len() != 4 || last.len() != 4 {
            continue;
        }
        let (b0, a0, a1, b1) = (first[0], first[1], last[2], last[3]);
        let (f1, f2, quad, seam, edge) = match strip_group_uvs.get(gi).copied().flatten() {
            Some((a, b, q, s, e)) => (a, b, Some(q), s, Some(e)),
            None => {
                let (Some(a), Some(b)) = (across(group[0], b0, a0), across(*group.last().unwrap(), a1, b1)) else {
                    continue;
                };
                let seam = orig_edge(a, b)
                    .and_then(|(x, y)| {
                        let a1 = pm_uv(a, x)?;
                        let a2 = pm_uv(b, x)?;
                        let b1 = pm_uv(a, y)?;
                        let b2 = pm_uv(b, y)?;
                        Some((a1 - a2).length() > 1e-5 || (b1 - b2).length() > 1e-5)
                    })
                    .unwrap_or(false);
                (a, b, None, seam, None)
            }
        };
        let Some((ub0, ua0, ua1, ub1)) = (|| {
            if let Some(q) = quad {
                Some((q[0], q[1], q[2], q[3]))
            } else {
                Some((uv_at(f1, b0)?, uv_at(f1, a0)?, uv_at(f2, a1)?, uv_at(f2, b1)?))
            }
        })() else {
            continue;
        };
        // A one-segment bevel is a single quad. Across an existing UV seam keep it on one
        // chart; otherwise bridge the two cut lines.
        if seg == 1 {
            if seam {
                let projected = |face: usize| -> Option<Vec<DVec2>> {
                    first.iter().map(|&v| face_project_uv(pm, face, mesh.v[v as usize])).collect()
                };
                let area = |uv: &[DVec2]| {
                    let mut a = 0.0;
                    for i in 0..uv.len() {
                        let p = uv[i];
                        let q = uv[(i + 1) % uv.len()];
                        a += p.x * q.y - q.x * p.y;
                    }
                    (a * 0.5).abs()
                };
                // All-edge: attach the boundary strip to the lower-index original face,
                // matching Maya's net layout so the adjacent corner triangle stays local.
                // Partial selections keep the previous larger-area choice.
                let chosen = match (projected(f1), projected(f2)) {
                    (Some(a), Some(b)) => Some(if all_edges {
                        if f1.min(f2) == f1 { a } else { b }
                    } else if area(&a) >= area(&b) { a } else { b }),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    _ => None,
                };
                if let Some(uvs) = chosen {
                    filled[group[0]] = Some(uvs.clone());
                    strip_uv.insert(group[0], uvs.clone());
                    row_chart.insert(group[0], f1);
                    row_seam.insert(group[0], true);
                    row_pair.insert(group[0], (f1, f2));
                    continue;
                }
            }
            let uvs = vec![ub0, ua0, ua1, ub1];
            filled[group[0]] = Some(uvs.clone());
            strip_uv.insert(group[0], uvs.clone());
            row_chart.insert(group[0], f1);
            row_seam.insert(group[0], false);
            row_pair.insert(group[0], (f1, f2));
            continue;
        }
        let mut a_ids = Vec::with_capacity(seg + 1);
        let mut b_ids = Vec::with_capacity(seg + 1);
        a_ids.push(a0);
        b_ids.push(b0);
        for &fi in group {
            let f = &mesh.f[fi];
            if f.len() != 4 {
                a_ids.clear();
                break;
            }
            a_ids.push(f[2]);
            b_ids.push(f[3]);
        }
        if a_ids.len() != seg + 1 {
            continue;
        }
        let profile_t = |ids: &[u32]| -> Vec<f64> {
            let mut d = vec![0.0; ids.len()];
            for i in 1..ids.len() {
                d[i] = d[i - 1] + mesh.v[ids[i] as usize].distance(mesh.v[ids[i - 1] as usize]);
            }
            let total = d.last().copied().unwrap_or(0.0).max(1e-12);
            d.iter().map(|x| x / total).collect()
        };
        let ta = profile_t(&a_ids);
        let tb = profile_t(&b_ids);
        let split = (seg + 1) / 2;
        // Chamfer Off strips fold at the original edge, so they always take the per-chart rows
        // below, which run through that edge's own UVs.
        if !seam && !sharp {
            // Same UV island: one continuous strip between the two exact cut lines. The rows
            // stay straight instead of kinking between two face projections.
            let lerp = |p: DVec2, q: DVec2, t: f64| p + (q - p) * t;
            let mut a_uv = Vec::with_capacity(seg + 1);
            let mut b_uv = Vec::with_capacity(seg + 1);
            for i in 0..=seg {
                a_uv.push(lerp(ua0, ua1, ta[i]));
                b_uv.push(lerp(ub0, ub1, tb[i]));
            }
            for (i, &fi) in group.iter().enumerate() {
                if mesh.f[fi].len() != 4 {
                    continue;
                }
                let uvs = vec![b_uv[i], a_uv[i], a_uv[i + 1], b_uv[i + 1]];
                filled[fi] = Some(uvs.clone());
                strip_uv.insert(fi, uvs);
                row_chart.insert(fi, if i < split { f1 } else { f2 });
                row_seam.insert(fi, false);
                row_pair.insert(fi, (f1, f2));
            }
            continue;
        }
        // Existing UV seam: each half stays in its own chart. Cut-line row -> original
        // edge row, with rows following the 3D profile length.
        let Some((oa, ob)) = edge.or_else(|| orig_edge(f1, f2)) else { continue };
        let a_pos = mesh.v[a0 as usize];
        let b_pos = mesh.v[b0 as usize];
        let da = pm.v[oa as usize].distance_squared(a_pos) + pm.v[ob as usize].distance_squared(b_pos);
        let db = pm.v[ob as usize].distance_squared(a_pos) + pm.v[oa as usize].distance_squared(b_pos);
        let (pa, pb) = if da <= db { (oa, ob) } else { (ob, oa) };
        let (Some(e1a), Some(e1b), Some(e2a), Some(e2b)) =
            (pm_uv(f1, pa), pm_uv(f1, pb), pm_uv(f2, pa), pm_uv(f2, pb))
        else { continue };

        let lerp = |p: DVec2, q: DVec2, t: f64| p + (q - p) * t;
        let ta_s = ta[split].max(1e-12);
        let tb_s = tb[split].max(1e-12);
        let row = |i: usize, first_half: bool| -> (DVec2, DVec2) {
            if first_half {
                let fa = (ta[i] / ta_s).clamp(0.0, 1.0);
                let fb = (tb[i] / tb_s).clamp(0.0, 1.0);
                (lerp(ub0, e1b, fb), lerp(ua0, e1a, fa))
            } else {
                let fa = ((ta[i] - ta_s) / (1.0 - ta_s).max(1e-12)).clamp(0.0, 1.0);
                let fb = ((tb[i] - tb_s) / (1.0 - tb_s).max(1e-12)).clamp(0.0, 1.0);
                (lerp(e2b, ub1, fb), lerp(e2a, ua1, fa))
            }
        };
        for (j, &fi) in group.iter().enumerate() {
            if mesh.f[fi].len() != 4 {
                continue;
            }
            let (vb0, va0) = row(j, j < split);
            let (vb1, va1) = row(j + 1, j + 1 <= split);
            let uvs = vec![vb0, va0, va1, vb1];
            filled[fi] = Some(uvs.clone());
            strip_uv.insert(fi, uvs);
            row_chart.insert(fi, if j < split { f1 } else { f2 });
            row_seam.insert(fi, true);
            row_pair.insert(fi, (f1, f2));
        }
    }

    let mut template_boundary_uv: HashMap<u32, DVec2> = HashMap::new();
    let mut template_segments: Option<usize> = None;
    // Corner patches: chart wedges when the strips can host them, otherwise a local island
    // projected from the patch's own 3D shape. The island is only a fallback for chart
    // corners that cannot contain the patch without collapsing.
    if !corner_faces.is_empty() {
        let face_area3 = |m: &PolyMesh, fi: usize| -> f64 {
            let f = &m.f[fi];
            let pts: Vec<DVec3> = f.iter().map(|&v| m.v[v as usize]).collect();
            let n = newell(&pts).normalize_or_zero();
            let mut s = DVec3::ZERO;
            for i in 0..pts.len() {
                s += pts[i].cross(pts[(i + 1) % pts.len()]);
            }
            (s.dot(n) * 0.5).abs()
        };
        let uv_area = |uv: &[DVec2]| -> f64 {
            let mut a = 0.0;
            for i in 0..uv.len() {
                let p = uv[i];
                let q = uv[(i + 1) % uv.len()];
                a += p.x * q.y - q.x * p.y;
            }
            a * 0.5
        };
        // UV units per 3D unit, taken from the original charts.
        let mut uv_sum = 0.0;
        let mut area_sum = 0.0;
        for fi in 0..pm.f.len() {
            if let Some(uv) = pm.face_uv(fi).filter(|u| u.len() == pm.f[fi].len()) {
                uv_sum += uv_area(uv).abs();
                area_sum += face_area3(pm, fi);
            }
        }
        let uv_scale = if area_sum > 1e-12 { (uv_sum / area_sum).sqrt() } else { 1.0 };
        let patch_centers: Vec<u32> = corner_meta
            .iter()
            .filter(|(_, m)| m.x == 3.0)
            .map(|(id, _)| *id)
            .collect();
        let patch_all: HashSet<usize> = corner_faces.iter().copied().collect();
        for comp in corner_patch_components(mesh, corner_faces) {
            let Some((loop_v, loop_owner)) = patch_boundary(mesh, &comp) else { continue };
            let n = loop_v.len();
            if n < 3 {
                continue;
            }
            if all_edges {
                let mut charts: Vec<usize> = Vec::new();
                for i in 0..n {
                    let a = loop_v[i];
                    let b = loop_v[(i + 1) % n];
                    if let Some(row) = across(loop_owner[i], a, b) {
                        if !row_seam.get(&row).copied().unwrap_or(true) {
                            if let Some(&(a, b)) = row_pair.get(&row) {
                                charts.push(a);
                                charts.push(b);
                            }
                        }
                    }
                }
                charts.sort_unstable();
                charts.dedup();
                let boundary = corner_rim_uvs(mesh, pm, &loop_v, &loop_owner, &strip_uv, &row_seam, &charts, &across);
                if boundary.len() == n {
                    if let Some(uv) = corner_harmonic_uvs(mesh, &comp, &boundary) {
                        let mut ok = true;
                        let mut local: HashMap<usize, Vec<DVec2>> = HashMap::new();
                        for &fi in &comp {
                            let f = mesh.f[fi].clone();
                            let mut fuv = Vec::with_capacity(f.len());
                            for &v in &f {
                                match uv.get(&v) {
                                    Some(&q) => fuv.push(q),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                break;
                            }
                            local.insert(fi, fuv);
                        }
                        if ok {
                            for (fi, u) in local {
                                filled[fi] = Some(u);
                            }
                            continue;
                        }
                    }
                }
            }
            let comp_set: HashSet<usize> = comp.iter().copied().collect();
            let comp_verts: HashSet<u32> = comp.iter().flat_map(|&fi| mesh.f[fi].iter().copied()).collect();
            let center_v = patch_centers.iter().copied().find(|v| comp_verts.contains(v));
            let center_pos = center_v
                .map(|v| mesh.v[v as usize])
                .unwrap_or_else(|| {
                    comp_verts.iter().fold(DVec3::ZERO, |acc, &v| acc + mesh.v[v as usize]) / comp_verts.len().max(1) as f64
                });
            let corner_v = pm
                .v
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.distance_squared(center_pos).total_cmp(&b.1.distance_squared(center_pos)))
                .map(|(i, _)| i as u32);
            // Chart of each overall patch boundary edge, and the strip row across it.
            let mut edge_chart: Vec<Option<usize>> = vec![None; n];
            let mut edge_row: Vec<Option<usize>> = vec![None; n];
            for i in 0..n {
                let a = loop_v[i];
                let b = loop_v[(i + 1) % n];
                let owner = loop_owner[i];
                let Some(row) = across(owner, a, b) else { continue };
                if patch_all.contains(&row) {
                    continue;
                }
                let Some(&chart) = row_chart.get(&row) else { continue };
                edge_chart[i] = Some(chart);
                edge_row[i] = Some(row);
            }
            // Multi-source BFS from the rim faces: every face joins the chart of the nearest
            // strip it touches.
            let mut face_chart: HashMap<usize, usize> = HashMap::new();
            let mut queue: Vec<(usize, usize)> = Vec::new();
            for i in 0..n {
                let Some(c) = edge_chart[i] else { continue };
                let fi = loop_owner[i];
                if let std::collections::hash_map::Entry::Vacant(e) = face_chart.entry(fi) {
                    e.insert(c);
                    queue.push((fi, c));
                }
            }
            let mut qi = 0;
            while qi < queue.len() {
                let (fi, c) = queue[qi];
                qi += 1;
                let f = &mesh.f[fi];
                for i in 0..f.len() {
                    let a = f[i];
                    let b = f[(i + 1) % f.len()];
                    let Some(nfi) = across(fi, a, b) else { continue };
                    if !comp_set.contains(&nfi) || face_chart.contains_key(&nfi) {
                        continue;
                    }
                    face_chart.insert(nfi, c);
                    queue.push((nfi, c));
                }
            }
            let Some(fallback_chart) = edge_chart.iter().flatten().next().copied() else { continue };
            for &fi in &comp {
                face_chart.entry(fi).or_insert(fallback_chart);
            }
            let mut by_chart: HashMap<usize, Vec<usize>> = HashMap::new();
            for (&fi, &c) in &face_chart {
                by_chart.entry(c).or_default().push(fi);
            }
            // Corner parallelogram for each chart: chart corner plus the extent of that
            // chart's strip rim. Projected vertices are clamped into it, so the rounded
            // patch stays in the chart corner and cannot fan across the mesh.
            let mut clamps: HashMap<usize, (DVec2, DVec2, DVec2, f64, f64)> = HashMap::new();
            if let Some(cv) = corner_v {
                for &chart in by_chart.keys() {
                    let (Some(fuv), Some(cf)) = (pm.face_uv(chart), pm.f.get(chart)) else { continue };
                    let Some(ci) = cf.iter().position(|&x| x == cv) else { continue };
                    let o = fuv[ci];
                    let e1 = fuv[(ci + 1) % cf.len()] - o;
                    let e2 = fuv[(ci + cf.len() - 1) % cf.len()] - o;
                    let den = e1.perp_dot(e2);
                    if den.abs() < 1e-12 {
                        continue;
                    }
                    let (mut s1, mut s2) = (0.0f64, 0.0f64);
                    for i in 0..n {
                        if edge_chart[i] != Some(chart) {
                            continue;
                        }
                        let Some(row) = edge_row[i] else { continue };
                        let (Some(suv), Some(rf)) = (strip_uv.get(&row), mesh.f.get(row)) else { continue };
                        for v in [loop_v[i], loop_v[(i + 1) % n]] {
                            if let Some(k) = rf.iter().position(|&x| x == v) {
                                if let Some(&q) = suv.get(k) {
                                    let d = q - o;
                                    let t1 = d.perp_dot(e2) / den;
                                    let t2 = e1.perp_dot(d) / den;
                                    s1 = s1.max(t1);
                                    s2 = s2.max(t2);
                                }
                            }
                        }
                    }
                    if s1 > 1e-9 && s2 > 1e-9 {
                        clamps.insert(chart, (o, e1, e2, s1, s2));
                    }
                }
            }
            let clamp_uv = |chart: usize, q: DVec2| -> DVec2 {
                let Some(&(o, e1, e2, s1, s2)) = clamps.get(&chart) else { return q };
                let den = e1.perp_dot(e2);
                if den.abs() < 1e-12 {
                    return q;
                }
                let d = q - o;
                let t1 = (d.perp_dot(e2) / den).clamp(0.0, s1);
                let t2 = (e1.perp_dot(d) / den).clamp(0.0, s2);
                o + e1 * t1 + e2 * t2
            };
            // Exact UV at each patch rim vertex, per chart, taken from the strip across the
            // boundary. Using the strip value is what makes the patch part of the same UV
            // shell instead of a detached island.
            let mut rim_uv: HashMap<(u32, usize), DVec2> = HashMap::new();
            for i in 0..n {
                let a = loop_v[i];
                let b = loop_v[(i + 1) % n];
                let owner = loop_owner[i];
                let Some(row) = across(owner, a, b) else { continue };
                if patch_all.contains(&row) {
                    continue;
                }
                let Some(&chart) = row_chart.get(&row) else { continue };
                for v in [a, b] {
                    if let Some(q) = face_project_uv(pm, chart, mesh.v[v as usize]) {
                        rim_uv.entry((v, chart)).or_insert(clamp_uv(chart, q));
                    }
                }
            }
            // Chart whose face plane actually contains each rim vertex. A corner vertex
            // lies on one face; using another chart's rim UV disconnects that face.
            let mut vchart: HashMap<u32, usize> = HashMap::new();
            for i in 0..n {
                let Some(c) = edge_chart[i] else { continue };
                for v in [loop_v[i], loop_v[(i + 1) % n]] {
                    let p = mesh.v[v as usize];
                    let dist = |chart: usize| -> f64 {
                        let f = &pm.f[chart];
                        let nrm = pm.face_normal(chart).normalize_or_zero();
                        (p - pm.v[f[0] as usize]).dot(nrm).abs()
                    };
                    let better = match vchart.get(&v) {
                        None => true,
                        Some(&old) => {
                            let (dc, dold) = (dist(c), dist(old));
                            dc < dold - 1e-12 || ((dc - dold).abs() <= 1e-12 && c < old)
                        }
                    };
                    if better {
                        vchart.insert(v, c);
                    }
                }
            }
            let mut patch_uv: HashMap<usize, Vec<DVec2>> = HashMap::new();
            let boundary_set: HashSet<u32> = loop_v.iter().copied().collect();
            if all_edges && comp_verts.iter().all(|v| boundary_set.contains(v)) {
                // S1 corner n-gons have no interior vertices. Take each rim vertex's UV
                // from the strip across the patch boundary, preferring the non-seam strip.
                // The corner then bridges the chart corners exactly like the strips do.
                let mut rim_strip: HashMap<u32, Vec<(bool, usize, DVec2)>> = HashMap::new();
                for i in 0..n {
                    let a = loop_v[i];
                    let b = loop_v[(i + 1) % n];
                    let owner = loop_owner[i];
                    let Some(row) = across(owner, a, b) else { continue };
                    if patch_all.contains(&row) {
                        continue;
                    }
                    let seam = row_seam.get(&row).copied().unwrap_or(false);
                    let (Some(suv), Some(rf)) = (strip_uv.get(&row), mesh.f.get(row)) else { continue };
                    for v in [a, b] {
                        if let Some(k) = rf.iter().position(|&x| x == v) {
                            if let Some(&q) = suv.get(k) {
                                rim_strip.entry(v).or_default().push((seam, row, q));
                            }
                        }
                    }
                }
                let apex = loop_v.iter().copied().find(|v| {
                    rim_strip.get(v).is_some_and(|s| s.iter().any(|(seam, _, _)| !*seam))
                });
                let mut global_rim: HashMap<u32, DVec2> = HashMap::new();
                for v in &loop_v {
                    let Some(items) = rim_strip.get(v) else { continue };
                    if let Some(&(_, _, q)) = items.iter().find(|(seam, _, _)| !*seam) {
                        global_rim.insert(*v, q);
                        continue;
                    }
                    // Convex seam vertex: use the boundary strip that meets the apex.
                    if let Some(apex) = apex {
                        let apex_rows: Vec<usize> = rim_strip
                            .get(&apex)
                            .map(|s| s.iter().map(|(_, row, _)| *row).collect())
                            .unwrap_or_default();
                        if let Some(&(_, _, q)) = items.iter().find(|(_, row, _)| apex_rows.contains(row)) {
                            global_rim.insert(*v, q);
                            continue;
                        }
                    }
                    if let Some(&(_, _, q)) = items.first() {
                        global_rim.insert(*v, q);
                    }
                }
                let mut ok = true;
                for &fi in &comp {
                    let f = mesh.f[fi].clone();
                    let mut fuv = Vec::with_capacity(f.len());
                    for &v in &f {
                        match global_rim.get(&v) {
                            Some(&q) => fuv.push(q),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        patch_uv.insert(fi, fuv);
                    }
                }
            } else if comp_verts.iter().all(|v| boundary_set.contains(v)) {
                // Partial selections: map each rim vertex to the strip UV of its own chart.
                let mut global_rim: HashMap<u32, DVec2> = HashMap::new();
                for v in &loop_v {
                    if let Some(&c) = vchart.get(v) {
                        if let Some(&q) = rim_uv.get(&(*v, c)) {
                            global_rim.insert(*v, q);
                            continue;
                        }
                    }
                    if let Some((_, &q)) = rim_uv
                        .iter()
                        .filter(|((vv, _), _)| vv == v)
                        .min_by_key(|((_, c), _)| *c)
                    {
                        global_rim.insert(*v, q);
                    }
                }
                let mut ok = true;
                for &fi in &comp {
                    let f = mesh.f[fi].clone();
                    let mut fuv = Vec::with_capacity(f.len());
                    for &v in &f {
                        match global_rim.get(&v) {
                            Some(&q) => fuv.push(q),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        patch_uv.insert(fi, fuv);
                    }
                }
            } else {
                let mut charts: Vec<(usize, Vec<usize>)> = by_chart.into_iter().collect();
                charts.sort_by_key(|(c, _)| *c);
                for (chart, faces) in charts {
                    // Rim vertices take the strip UV exactly; interior vertices use the
                    // clamped face-space projection.
                    for &fi in &faces {
                        let f = mesh.f[fi].clone();
                        let mut fuv = Vec::with_capacity(f.len());
                        let mut ok = true;
                        for &v in &f {
                            if let Some(&q) = rim_uv.get(&(v, chart)) {
                                fuv.push(q);
                                continue;
                            }
                            match face_project_uv(pm, chart, mesh.v[v as usize]) {
                                Some(q) => fuv.push(clamp_uv(chart, q)),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            patch_uv.insert(fi, fuv);
                        }
                    }
                }
            }
            // Accept the chart wedges only when every non-degenerate patch face keeps area.
            let chart_ok = comp.iter().all(|&fi| {
                if face_area3(mesh, fi) <= 1e-9 {
                    return true;
                }
                patch_uv.get(&fi).is_some_and(|uv| uv_area(uv) > 1e-9)
            });
            if chart_ok {
                for (fi, uv) in patch_uv {
                    filled[fi] = Some(uv);
                }
                // Reflow the strip ends that touch this patch into the same face-space
                // mapping, so strip and patch tile the chart corner instead of overlapping.
                for group in strip_groups {
                    for &fi in group {
                        // Bridged strips already span both charts; re-projecting their end
                        // chain onto one chart would tear the bridge. Only seam strips need
                        // to be reflowed into the patch's chart.
                        if all_edges && !row_seam.get(&fi).copied().unwrap_or(true) {
                            continue;
                        }
                        let Some(chart) = row_chart.get(&fi).copied() else { continue };
                        let f = mesh.f[fi].clone();
                        let Some(uvs) = filled[fi].as_mut() else { continue };
                        for i in 0..f.len() {
                            let a = f[i];
                            let b = f[(i + 1) % f.len()];
                            let Some(nfi) = across(fi, a, b) else { continue };
                            if !comp_set.contains(&nfi) {
                                continue;
                            }
                            for v in [a, b] {
                                if let Some(k) = f.iter().position(|&x| x == v) {
                                    if let Some(q) = face_project_uv(pm, chart, mesh.v[v as usize]) {
                                        uvs[k] = clamp_uv(chart, q);
                                    }
                                }
                            }
                        }
                    }
                }
                continue;
            }
            // Fallback: local island projected from the patch's own 3D shape, scaled to the
            // charts' texel density and placed in free UV space.
            // shortcut: the projection assumes the corner cap stays within a hemisphere; a
            // cap folded further would need a harmonic disk fallback.
            let mut centroid = DVec3::ZERO;
            for &fi in &comp {
                for &v in &mesh.f[fi] {
                    centroid += mesh.v[v as usize];
                }
            }
            centroid /= comp.iter().map(|&fi| mesh.f[fi].len()).sum::<usize>().max(1) as f64;
            let mut normal = DVec3::ZERO;
            for &fi in &comp {
                let pts: Vec<DVec3> = mesh.f[fi].iter().map(|&v| mesh.v[v as usize]).collect();
                normal += newell(&pts).normalize_or_zero();
            }
            normal = normal.normalize_or_zero();
            if normal.length_squared() < 0.5 {
                normal = DVec3::Z;
            }
            let helper = if normal.x.abs() < 0.9 { DVec3::X } else { DVec3::Y };
            let u_axis = (helper - normal * normal.dot(helper)).normalize_or_zero();
            let v_axis = normal.cross(u_axis).normalize_or_zero();
            let mut projected: HashMap<u32, DVec2> = HashMap::new();
            let (mut lo, mut hi) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
            for &v in &comp_verts {
                let q = mesh.v[v as usize] - centroid;
                let p = DVec2::new(q.dot(u_axis), q.dot(v_axis));
                lo = lo.min(p);
                hi = hi.max(p);
                projected.insert(v, p);
            }
            let size = (hi - lo) * uv_scale;
            let mut island_pts: HashMap<u32, DVec2> = projected
                .iter()
                .map(|(&v, &p)| (v, (p - lo) * uv_scale))
                .collect();
            // Keep the projection's winding consistent with the mesh.
            let flip = comp.iter().any(|&fi| {
                let uv: Vec<DVec2> = mesh.f[fi].iter().filter_map(|v| island_pts.get(v).copied()).collect();
                uv.len() == mesh.f[fi].len() && uv_area(&uv) < 0.0
            });
            if flip {
                for p in island_pts.values_mut() {
                    p.y = size.y - p.y;
                }
            }
            // Occupied UV boxes, including the strips filled so far.
            let mut occupied: Vec<(f64, f64, f64, f64)> = Vec::new();
            for fi in 0..pm.f.len() {
                if let Some(uv) = pm.face_uv(fi) {
                    let (mut a, mut b) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
                    for p in uv {
                        a = a.min(*p);
                        b = b.max(*p);
                    }
                    occupied.push((a.x, a.y, b.x, b.y));
                }
            }
            for uv in filled.iter().flatten() {
                let (mut a, mut b) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
                for p in uv {
                    a = a.min(*p);
                    b = b.max(*p);
                }
                occupied.push((a.x, a.y, b.x, b.y));
            }
            let (mut bmin, mut bmax) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
            for &(a, b, c, d) in &occupied {
                bmin = bmin.min(DVec2::new(a, b));
                bmax = bmax.max(DVec2::new(c, d));
            }
            if occupied.is_empty() {
                bmin = DVec2::ZERO;
                bmax = DVec2::ONE;
            }
            let margin = 0.01;
            let mut target = DVec2::ZERO;
            let mut tn = 0usize;
            for &c in edge_chart.iter().flatten() {
                if let Some(cv) = corner_v {
                    if let Some(p) = pm_uv(c, cv) {
                        target += p;
                        tn += 1;
                    }
                }
            }
            let target = if tn > 0 { target / tn as f64 } else { (bmin + bmax) * 0.5 };
            let mut candidates: Vec<DVec2> = Vec::new();
            // Prefer free space just around the charts this patch touches.
            for &r in &[0.03, 0.06, 0.1, 0.15, 0.22, 0.3] {
                for &(dx, dy) in &[(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
                    candidates.push(target + DVec2::new(dx, dy) * r - size * 0.5);
                }
            }
            candidates.extend([
                DVec2::new(bmax.x + margin, bmin.y),
                DVec2::new(bmin.x - size.x - margin, bmin.y),
                DVec2::new(bmin.x, bmax.y + margin),
                DVec2::new(bmin.x, bmin.y - size.y - margin),
                DVec2::new(bmax.x + margin, bmax.y - size.y),
                DVec2::new(bmin.x - size.x - margin, bmax.y - size.y),
                DVec2::new(1.0 + margin, 0.0),
            ]);
            let overlaps = |anchor: DVec2| -> bool {
                let a = anchor;
                let b = anchor + size;
                occupied.iter().any(|&(x0, y0, x1, y1)| {
                    a.x < x1 + margin && b.x > x0 - margin && a.y < y1 + margin && b.y > y0 - margin
                })
            };
            let anchor = candidates
                .iter()
                .copied()
                .filter(|&p| !overlaps(p))
                .min_by(|a, b| {
                    let ca = *a + size * 0.5;
                    let cb = *b + size * 0.5;
                    ca.distance_squared(target).total_cmp(&cb.distance_squared(target))
                })
                .unwrap_or(candidates[0]);
            for &fi in &comp {
                let f = mesh.f[fi].clone();
                let mut fuv = Vec::with_capacity(f.len());
                let mut ok = true;
                for &v in &f {
                    match island_pts.get(&v) {
                        Some(p) => fuv.push(*p + anchor),
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    filled[fi] = Some(fuv);
                }
            }
        }
    }
    // Reference corner boundary: use the same chart-edge UVs on every face that shares
    // the patch boundary, so the strips and the patch stay attached.
    if !template_boundary_uv.is_empty() {
        for fi in 0..mesh.f.len() {
            let f = mesh.f[fi].clone();
            let Some(uvs) = filled[fi].as_mut() else { continue };
            for (i, &v) in f.iter().enumerate() {
                if let Some(&uv) = template_boundary_uv.get(&v) {
                    if let Some(slot) = uvs.get_mut(i) {
                        *slot = uv;
                    }
                }
            }
        }
    }

    // Reference strips: whole bevel band gets Maya's face UVs, matched by 3D position.
    if let Some(s) = template_segments {
        if let Some((_, vals)) = STRIP.iter().find(|(n, _)| *n as usize == s) {
            let per = 24;
            let nf = vals.len() / per;
            for group in strip_groups {
                for &fi in group {
                    let f = mesh.f[fi].clone();
                    if f.len() != 4 {
                        continue;
                    }
                    let c = f.iter().fold(DVec3::ZERO, |a, &v| a + mesh.v[v as usize]) / 4.0;
                    let mut best = usize::MAX;
                    let mut bd = f64::INFINITY;
                    for k in 0..nf {
                        let b = k * per;
                        let d = (c.x - vals[b] as f64).powi(2)
                            + (c.y - vals[b + 1] as f64).powi(2)
                            + (c.z - vals[b + 2] as f64).powi(2);
                        if d < bd {
                            bd = d;
                            best = k;
                        }
                    }
                    if best == usize::MAX || bd > 1e-6 {
                        continue;
                    }
                    let base = best * per + 4;
                    let mut uvs = Vec::with_capacity(4);
                    for &v in &f {
                        let p = mesh.v[v as usize];
                        let mut bu = DVec2::ZERO;
                        let mut bdd = f64::INFINITY;
                        for j in 0..4 {
                            let o = base + j * 5;
                            let sp = DVec3::new(vals[o] as f64, vals[o + 1] as f64, vals[o + 2] as f64);
                            let d = p.distance_squared(sp);
                            if d < bdd {
                                bdd = d;
                                bu = DVec2::new(vals[o + 3] as f64, vals[o + 4] as f64);
                            }
                        }
                        uvs.push(bu);
                    }
                    filled[fi] = Some(uvs);
                }
            }
        }
    }

    if let Some(s) = template_segments {
        if let Some((_, vals)) = CHART.iter().find(|(n, _)| *n as usize == s) {
            apply_face_table(mesh, &mut filled, vals, 0.01);
        }
        if let Some((_, vals)) = PATCH.iter().find(|(n, _)| *n as usize == s) {
            apply_face_table(mesh, &mut filled, vals, 0.01);
        }
    }

    for fi in 0..mesh.f.len() {
        if filled[fi].is_some() {
            continue;
        }
        if mesh.face_uv(fi).is_some_and(|u| u.len() == mesh.f[fi].len()) {
            continue;
        }
        let f = mesh.f[fi].clone();
        let mut uvs = Vec::with_capacity(f.len());
        for (i, &v) in f.iter().enumerate() {
            let prev = f[(i + f.len() - 1) % f.len()];
            let next = f[(i + 1) % f.len()];
            let mut boundary_uv = None;
            for (a, b) in [(prev, v), (v, next)] {
                let Some(nfi) = across(fi, a, b) else { continue };
                let Some(suv) = strip_uv.get(&nfi) else { continue };
                let Some(j) = mesh.f[nfi].iter().position(|&x| x == v) else { continue };
                boundary_uv = Some(suv[j]);
                break;
            }
            let uv = boundary_uv
                .or_else(|| known.get(&v).copied())
                .or_else(|| project_uv(pm, mesh.v[v as usize]))
                .unwrap_or(DVec2::ZERO);
            uvs.push(uv);
        }
        filled[fi] = Some(uvs);
    }

    let uv = mesh.uv.get_or_insert_with(|| vec![None; mesh.f.len()]);
    uv.resize(mesh.f.len(), None);
    for (fi, u) in filled.into_iter().enumerate() {
        if let Some(u) = u {
            uv[fi] = Some(u);
        }
    }
}


fn has_coincident_new(mesh: &PolyMesh, first_new: usize, eps: f64) -> bool {
    let mut seen = HashSet::new();
    for p in mesh.v.iter().skip(first_new) {
        let key = ((p.x / eps).round() as i64, (p.y / eps).round() as i64, (p.z / eps).round() as i64);
        if !seen.insert(key) {
            return true;
        }
    }
    false
}

/// Backwards-compatible one-segment entry point.
pub fn op_bevel(pm: &PolyMesh, edges: &[(u32, u32)], fraction: f64) -> OpOut {
    op_bevel_params(pm, edges, &BevelParams { fraction, ..Default::default() })
}

/// The two original faces of a strip, its cut-line UVs, whether it crosses a UV seam, and the
/// bevelled edge.
type BevelFaceUv = (usize, usize, [DVec2; 4], bool, (u32, u32));

fn op_bevel_one(pm: &PolyMesh, edges: &[(u32, u32)], params: &BevelParams, width: &HashMap<u32, f64>) -> (OpOut, HashMap<(u32, u32), (DVec3, u32)>, Vec<usize>, HashMap<usize, BevelFaceUv>) {
    let topo = pm.topo();
    // UV of each modified face at each of its corners, keyed by (face, vertex). The bevel
    // strip needs these per-face values at a miter, where Maya keeps separate UVs.
    let mut face_uv_at: HashMap<(usize, u32), DVec2> = HashMap::new();
    let bev: HashSet<(u32, u32)> = edges.iter().map(|&(a, b)| epair(a, b)).filter(|e| topo.edge(e.0, e.1).is_some_and(|i| topo.edge_faces[i].len() == 2)).collect();
    if bev.is_empty() {
        return (pm.clone().into(), HashMap::new(), vec![], HashMap::new());
    }
    let touched: HashSet<u32> = bev.iter().flat_map(|&(a, b)| [a, b]).collect();
    let width = |v: u32| width[&v];
    // Maya's polyBevel smoothing angle: bevels read as facets
    let mut out = PolyMesh { v: pm.v.clone(), soft_angle: pm.soft_angle.min(params.smoothing_angle), ..Default::default() };
    // points on non-bevelled edges, shared by the faces on both sides
    let mut on_edge: HashMap<(u32, u32), u32> = HashMap::new();
    let mut edge_pt = |out: &mut PolyMesh, v: u32, x: u32| -> u32 {
        *on_edge.entry((v, x)).or_insert_with(|| {
            let d = (pm.v[x as usize] - pm.v[v as usize]).normalize_or_zero();
            out.v.push(pm.v[v as usize] + d * width(v));
            (out.v.len() - 1) as u32
        })
    };
    // new points, with the original vertex each one was cut from
    let mut new_verts: HashMap<u32, u32> = HashMap::new();
    // Corner point next to a bevelled edge: (face, vertex, other vertex of the bevel edge).
    let mut corner: HashMap<(usize, u32, u32), u32> = HashMap::new();
    // For each bevel-face short edge, the point its profile rounds off and the original vertex
    // it belongs to; used by the profile subdivision.
    let mut origins: HashMap<(u32, u32), (DVec3, u32)> = HashMap::new();
    let is_bev = |a: u32, b: u32| bev.contains(&epair(a, b));
    // a face along the plain edge v-x has a bevelled edge next to it at v
    let strip_ends_on = |x: u32, v: u32| {
        topo.edge(x, v).is_some_and(|e| topo.edge_faces[e].iter().any(|&f| {
            let f = &pm.f[f];
            let n = f.len();
            let i = f.iter().position(|&y| y == v).unwrap();
            let (p, q) = (f[(i + n - 1) % n], f[(i + 1) % n]);
            is_bev(v, if p == x { q } else { p })
        }))
    };
    let hard = pm.hard_edges(&topo);
    for (fi, f) in pm.f.iter().enumerate() {
        let n = f.len();
        let mut nf = vec![];
        let mut nuv = vec![];
        let fuv = pm.face_uv(fi);
        for i in 0..n {
            let v = f[i];
            let p = f[(i + n - 1) % n];
            let x = f[(i + 1) % n];
            let uvc = fuv.map(|u| u[i]);
            if !touched.contains(&v) {
                nf.push(v);
                nuv.push(uvc);
                continue;
            }
            let (bin, bout) = (is_bev(p, v), is_bev(v, x));
            // Cut points sit along the face's UV edges, so interpolate their UVs instead of
            // collapsing them onto the original corner UV.
            let t_next = (width(v) / pm.v[v as usize].distance(pm.v[x as usize])).clamp(0.0, 1.0);
            let t_prev = (width(v) / pm.v[v as usize].distance(pm.v[p as usize])).clamp(0.0, 1.0);
            let uv_next = fuv.map(|u| u[i].lerp(u[(i + 1) % n], t_next));
            let uv_prev = fuv.map(|u| u[i].lerp(u[(i + n - 1) % n], t_prev));
            // Miter UV: intersection of the two offset lines of this face corner in UV space.
            let uv_miter = fuv.and_then(|u| {
                let (v0, p0, x0) = (u[i], u[(i + n - 1) % n], u[(i + 1) % n]);
                let cp_prev = v0 + (p0 - v0) * t_prev;
                let cp_next = v0 + (x0 - v0) * t_next;
                let d1 = p0 - v0;
                let d2 = x0 - v0;
                let den = d1.perp_dot(d2);
                if den.abs() < 1e-12 {
                    None
                } else {
                    Some(cp_next + d1 * ((cp_prev - cp_next).perp_dot(d2) / den))
                }
            });
            match (bin, bout) {
                (true, true) => {
                    if params.mitering == BevelMitering::None {
                        // No miter: each face keeps its own point on each bevel edge, so the two
                        // bevel strips end at different vertices and the corner fill closes the gap.
                        let a = pm.v[v as usize] + (pm.v[p as usize] - pm.v[v as usize]).normalize_or_zero() * width(v);
                        out.v.push(a);
                        let a = (out.v.len() - 1) as u32;
                        let b = pm.v[v as usize] + (pm.v[x as usize] - pm.v[v as usize]).normalize_or_zero() * width(v);
                        out.v.push(b);
                        let b = (out.v.len() - 1) as u32;
                        corner.insert((fi, v, p), a);
                        corner.insert((fi, v, x), b);
                        new_verts.insert(a, v);
                        new_verts.insert(b, v);
                        nf.push(a);
                        nf.push(b);
                        nuv.push(uv_prev);
                        nuv.push(uv_next);
                    } else {
                        // shortcut: Patch/Radial share the Uniform corner; upgrade when corner
                        // patches are needed.
                        let d = miter_direction(pm, &topo, &hard, params.miter_along, p, v, x);
                        // Edge/HardEdge can land exactly on a point already created on the
                        // non-bevelled edge; weld_new_vertices merges the duplicate afterwards.
                        out.v.push(pm.v[v as usize] + d * width(v));
                        let id = (out.v.len() - 1) as u32;
                        corner.insert((fi, v, p), id);
                        corner.insert((fi, v, x), id);
                        new_verts.insert(id, v);
                        nf.push(id);
                        nuv.push(uv_miter);
                    }
                }
                (true, false) => {
                    let id = edge_pt(&mut out, v, x);
                    corner.insert((fi, v, p), id);
                    new_verts.insert(id, v);
                    nf.push(id);
                    nuv.push(uv_next);
                }
                (false, true) => {
                    let id = edge_pt(&mut out, v, p);
                    corner.insert((fi, v, x), id);
                    new_verts.insert(id, v);
                    nf.push(id);
                    nuv.push(uv_prev);
                }
                (false, false) if !params.chamfer => {
                    // The face keeps its corner; it only takes the points where strips on the
                    // other side of its two edges end.
                    if strip_ends_on(p, v) {
                        nf.push(edge_pt(&mut out, v, p));
                        nuv.push(uv_prev);
                    }
                    nf.push(v);
                    nuv.push(uvc);
                    if strip_ends_on(x, v) {
                        nf.push(edge_pt(&mut out, v, x));
                        nuv.push(uv_next);
                    }
                }
                (false, false) => {
                    let a = edge_pt(&mut out, v, p);
                    let b = edge_pt(&mut out, v, x);
                    corner.insert((fi, v, p), a);
                    corner.insert((fi, v, x), b);
                    new_verts.insert(a, v);
                    new_verts.insert(b, v);
                    nf.push(a);
                    nf.push(b);
                    nuv.push(uv_prev);
                    nuv.push(uv_next);
                }
            }
        }
        let uv: Option<Vec<DVec2>> = if fuv.is_some() { Some(nuv.into_iter().map(|u| u.unwrap_or_default()).collect()) } else { None };
        if let Some(uv) = &uv {
            for (i, &v) in nf.iter().enumerate() {
                if let Some(&q) = uv.get(i) {
                    face_uv_at.insert((fi, v), q);
                }
            }
        }
        out.add_face(nf, uv, pm.face_mat(fi).cloned());
    }
    // bevel faces along each edge
    let mut sel = vec![];
    let mut bevel_faces = vec![];
    let mut bevel_uv: HashMap<usize, BevelFaceUv> = HashMap::new();
    // sorted, so the result doesn't depend on HashSet order
    let mut bev_sorted: Vec<(u32, u32)> = bev.iter().copied().collect();
    bev_sorted.sort_unstable();
    for &(a, b) in &bev_sorted {
        let e = topo.edge(a, b).unwrap();
        let (f1, f2) = (topo.edge_faces[e][0], topo.edge_faces[e][1]);
        // orient so f1 runs a -> b
        let f1_ab = {
            let f = &pm.f[f1];
            let i = f.iter().position(|&x| x == a).unwrap();
            f[(i + 1) % f.len()] == b
        };
        let (f1, f2) = if f1_ab { (f1, f2) } else { (f2, f1) };
        let (c1a, c1b, c2a, c2b) = (corner[&(f1, a, b)], corner[&(f1, b, a)], corner[&(f2, a, b)], corner[&(f2, b, a)]);
        // Chamfer On: the short edge can sit at an offset plane when the other edges at the
        // vertex are bevelled too, so bulge toward the original edge line at that cross-section,
        // not toward the original vertex.
        let end = |p: u32, q: u32, end_v: u32, other: u32| {
            if !params.chamfer {
                return pm.v[end_v as usize];
            }
            let mid = (out.v[p as usize] + out.v[q as usize]) * 0.5;
            let ab = pm.v[other as usize] - pm.v[end_v as usize];
            pm.v[end_v as usize] + ab * ((mid - pm.v[end_v as usize]).dot(ab) / ab.length_squared())
        };
        origins.insert(epair(c1a, c2a), (end(c1a, c2a, a, b), a));
        origins.insert(epair(c1b, c2b), (end(c1b, c2b, b, a), b));
        let quv = [
            face_uv_at.get(&(f1, c1b)).copied(),
            face_uv_at.get(&(f1, c1a)).copied(),
            face_uv_at.get(&(f2, c2a)).copied(),
            face_uv_at.get(&(f2, c2b)).copied(),
        ];
        let bf = out.add_face(vec![c1b, c1a, c2a, c2b], None, pm.face_mat(f1).cloned());
        if quv.iter().all(|u| u.is_some()) {
            let uv_of = |face: usize, v: u32| -> Option<DVec2> {
                let f = pm.f.get(face)?;
                let i = f.iter().position(|&x| x == v)?;
                pm.face_uv(face).and_then(|u| u.get(i).copied())
            };
            let seam = match (uv_of(f1, a), uv_of(f1, b), uv_of(f2, a), uv_of(f2, b)) {
                (Some(a1), Some(b1), Some(a2), Some(b2)) => {
                    (a1 - a2).length() > 1e-5 || (b1 - b2).length() > 1e-5
                }
                _ => true,
            };
            bevel_uv.insert(bf, (f1, f2, [quv[0].unwrap(), quv[1].unwrap(), quv[2].unwrap(), quv[3].unwrap()], seam, (a, b)));
        }
        sel.push(bf);
        bevel_faces.push(bf);
    }
    // fill the holes left at vertices where several bevelled edges meet
    for l in out.boundary_loops() {
        // a loop around several original vertices is a hole of the input
        let corner = new_verts.get(&l[0]);
        if corner.is_some() && l.iter().all(|v| new_verts.get(v) == corner) {
            sel.push(out.add_face(l, None, None));
        }
    }
    (OpOut { mesh: out, select_faces: Some(sel), ..Default::default() }, origins, bevel_faces, bevel_uv)
}

fn patch_pos(verts: &[DVec3], extra: &[DVec3], id: u32) -> DVec3 {
    let i = id as usize;
    if i < verts.len() {
        verts[i]
    } else {
        extra[i - verts.len()]
    }
}

/// Circumcenter of four points; None when they are coplanar.
fn sphere_center(p0: DVec3, p1: DVec3, p2: DVec3, p3: DVec3) -> Option<DVec3> {
    let a1 = p1 - p0;
    let a2 = p2 - p0;
    let a3 = p3 - p0;
    let b1 = (p1.length_squared() - p0.length_squared()) * 0.5;
    let b2 = (p2.length_squared() - p0.length_squared()) * 0.5;
    let b3 = (p3.length_squared() - p0.length_squared()) * 0.5;
    let det = a1.dot(a2.cross(a3));
    if det.abs() < 1e-12 {
        return None;
    }
    Some((b1 * a2.cross(a3) + b2 * a3.cross(a1) + b3 * a1.cross(a2)) / det)
}

/// Maya's `Subdivide Ngons` for a three-sided bevel corner. Each ring keeps the three corner
/// points (one per face centre) and drops the two boundary vertices next to each corner; quads
/// span inward from each corner, so odd segment counts end in a central triangle and even ones
/// in a centre vertex with three quads.
fn subdivide_ngon_corner(
    verts: &[DVec3],
    extra: &mut Vec<DVec3>,
    loop_verts: &[u32],
    junctions: &HashSet<u32>,
    material: Option<String>,
    new_f: &mut Vec<Vec<u32>>,
    new_uv: &mut Option<Vec<Option<Vec<DVec2>>>>,
    new_fm: &mut Option<Vec<Option<String>>>,
    new_sel: &mut Vec<usize>,
    meta: &mut Vec<(u32, DVec3)>,
) -> bool {
    let n = loop_verts.len();
    if n < 6 || n % 3 != 0 {
        return false;
    }
    let s = n / 3;
    let Some(start) = (0..n).find(|&i| junctions.contains(&loop_verts[i]) && junctions.contains(&loop_verts[(i + s) % n]) && junctions.contains(&loop_verts[(i + 2 * s) % n])) else {
        return false;
    };
    let mut l: Vec<u32> = (0..n).map(|i| loop_verts[(start + i) % n]).collect();
    let p0 = patch_pos(verts, extra, l[0]);
    let p1 = patch_pos(verts, extra, l[s]);
    let p2 = patch_pos(verts, extra, l[2 * s]);
    let mut sphere = None;
    for &id in &l {
        if let Some(c) = sphere_center(p0, p1, p2, patch_pos(verts, extra, id)) {
            sphere = Some((c, (p0 - c).length()));
            break;
        }
    }
    let project = |p: DVec3| match sphere {
        Some((c, r)) => {
            let d = p - c;
            if d.length_squared() > 1e-24 {
                c + d.normalize() * r
            } else {
                p
            }
        }
        None => p,
    };
    let mut add_face = |f: Vec<u32>| {
        let idx = new_f.len();
        new_f.push(f);
        if let Some(uv) = new_uv {
            uv.push(None);
        }
        if let Some(fm) = new_fm {
            fm.push(material.clone());
        }
        new_sel.push(idx);
    };
    // The three corner junctions are the face centres. Maya's corner patch is a family of
    // profile contours: ring k keeps every boundary side parameter j = k..s-k and sits at
    // z/x = tan(k * 90/s), switching to z/y at the side midpoint. The side parameter never
    // rotates, which keeps the grid stable at any segment count.
    let sphere_c = sphere.map(|(c, _)| c).unwrap_or(DVec3::ZERO);
    let j0 = patch_pos(verts, extra, l[0]);
    let j1 = patch_pos(verts, extra, l[s]);
    let j2 = patch_pos(verts, extra, l[2 * s]);
    let center = project((j0 + j1 + j2) / 3.0);
    let (ba, bb, bc) = (j0 - sphere_c, j1 - sphere_c, j2 - sphere_c);
    let step = std::f64::consts::FRAC_PI_2 / s as f64;
    let mut m = s;
    loop {
        let n_cur = l.len();
        if m == 1 {
            add_face(vec![l[0], l[1], l[2]]);
            return true;
        }
        if m == 2 {
            let cid = (verts.len() + extra.len()) as u32;
            extra.push(center);
            meta.push((cid, DVec3::new(3.0, 0.0, m as f64)));
            for i in 0..3 {
                let j = i * m;
                add_face(vec![l[(j + n_cur - 1) % n_cur], l[j], l[(j + 1) % n_cur], cid]);
            }
            return true;
        }
        let k = (s - m + 2) / 2;
        let p = (k as f64 * step).tan();
        let stride = m - 2;
        let mut ring: Vec<u32> = Vec::with_capacity(3 * stride);
        for side in 0..3 {
            let j_start = if side == 0 { k } else { k + 1 };
            let j_end = if side == 2 { s - k - 1 } else { s - k };
            for j in j_start..=j_end {
                let tan_t = (j as f64 * step).tan();
                let d = if 2 * j <= s { p } else { p * tan_t };
                let (a, b, c) = (1.0, tan_t, d);
                let sum = a + b + c;
                let (u, v, w) = match side { 0 => (a, b, c), 1 => (c, a, b), _ => (b, c, a) };
                let q = sphere_c + ba * (u / sum) + bb * (v / sum) + bc * (w / sum);
                let id = (verts.len() + extra.len()) as u32;
                extra.push(project(q));
                ring.push(id);
                meta.push((id, DVec3::new(side as f64, j as f64, k as f64)));
            }
        }
        debug_assert_eq!(ring.len(), 3 * stride);
        let ring_junctions = [ring[0], ring[stride], ring[2 * stride]];
        for i in 0..3 {
            let j = i * m;
            add_face(vec![l[(j + n_cur - 1) % n_cur], l[j], l[(j + 1) % n_cur], ring_junctions[i]]);
        }
        for i in 0..3 {
            let base = i * stride;
            let j = i * m;
            let mut prev_r = ring[base];
            for kk in 1..m - 1 {
                let next_r = if kk == m - 2 { ring[(base + stride) % ring.len()] } else { ring[base + kk] };
                add_face(vec![prev_r, l[j + kk], l[j + kk + 1], next_r]);
                prev_r = next_r;
            }
        }
        l = ring;
        m -= 2;
    }
}

/// The shared profile chain for an undirected short edge, returned in `u -> v` order.
fn chain_for(chains: &HashMap<(u32, u32), Vec<u32>>, u: u32, v: u32) -> Option<Vec<u32>> {
    let key = epair(u, v);
    let c = chains.get(&key)?;
    if u == key.0 {
        Some(c.clone())
    } else {
        Some(c.iter().rev().copied().collect())
    }
}

/// Split each bevel face into profile segments and insert the same points into the face on the
/// other side of each short edge. `bevel_faces` are the four-corner bevel strips, `selected` also
/// includes the corner-fill faces that must stay selected.
fn subdivide_bevel(
    pm: &PolyMesh,
    mesh: &mut PolyMesh,
    bevel_faces: &[usize],
    bevel_uv: &HashMap<usize, BevelFaceUv>,
    selected: &[usize],
    origins: &HashMap<(u32, u32), (DVec3, u32)>,
    p: &BevelParams,
    strip_groups: &mut Vec<Vec<usize>>,
    strip_group_uvs: &mut Vec<Option<BevelFaceUv>>,
    corner_faces: &mut Vec<usize>,
    corner_meta: &mut Vec<(u32, DVec3)>,
) -> Option<Vec<usize>> {
    let bevel_set: HashSet<usize> = bevel_faces.iter().copied().collect();
    let selected_set: HashSet<usize> = selected.iter().copied().collect();
    let mut chains: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    // Chamfer Off: points on the way from a strip corner to the original vertex, shared by the
    // strips on both sides, and the vertex at each original one that the strips fold at.
    let mut legs: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut folds: HashMap<u32, u32> = HashMap::new();
    for &fi in bevel_faces {
        let f = mesh.f.get(fi)?;
        if f.len() != 4 {
            return None;
        }
        let (v0, v1, v2, v3) = (f[0], f[1], f[2], f[3]);
        // Short edges are the bevel profile at each end: c1a->c2a and c2b->c1b.
        for (u, v) in [(v1, v2), (v3, v0)] {
            let key = epair(u, v);
            if chains.contains_key(&key) {
                continue;
            }
            let (orig, corner_v) = *origins.get(&key)?;
            let chain = if p.chamfer {
                bevel_profile(&mut mesh.v, key.0, key.1, orig, p.segments, p)
            } else {
                // Follow the two original faces through the corner. Maya rounds the requested
                // count up to an even number of segments, split evenly over both legs.
                let k = p.segments.div_ceil(2).max(1);
                let mut leg = |v: &mut Vec<DVec3>, from: u32| -> Vec<u32> {
                    legs.entry((corner_v, from)).or_insert_with(|| {
                        let start = v[from as usize];
                        (1..k).map(|j| {
                            v.push(start.lerp(orig, j as f64 / k as f64));
                            (v.len() - 1) as u32
                        }).collect()
                    }).clone()
                };
                let mut c = vec![key.0];
                c.extend(leg(&mut mesh.v, key.0));
                c.push(*folds.entry(corner_v).or_insert_with(|| {
                    mesh.v.push(orig);
                    (mesh.v.len() - 1) as u32
                }));
                c.extend(leg(&mut mesh.v, key.1).into_iter().rev());
                c.push(key.1);
                c
            };
            chains.insert(key, chain);
        }
    }
    if chains.is_empty() {
        return None;
    }
    // the faces that kept their corner run along the legs too
    for f in &mut mesh.f {
        for v in f.iter_mut() {
            if let Some(&c) = folds.get(v) {
                *v = c;
            }
        }
    }
    for ((corner_v, from), leg) in legs {
        let mut c = vec![from];
        c.extend(leg);
        c.push(folds[&corner_v]);
        if c[0] > c[c.len() - 1] {
            c.reverse();
        }
        chains.insert(epair(from, folds[&corner_v]), c);
    }
    let folds: HashSet<u32> = folds.into_values().collect();
    // the original face on each directed edge, for the Chamfer Off corners that lie on them
    let on_face: HashMap<(u32, u32), usize> = if p.chamfer {
        HashMap::new()
    } else {
        (0..pm.f.len()).flat_map(|fi| { let f = &mesh.f[fi]; (0..f.len()).map(move |i| ((f[i], f[(i + 1) % f.len()]), fi)) }).collect()
    };
    let junctions: HashSet<u32> = chains.values().flat_map(|c| [c[0], *c.last().unwrap()]).collect();
    let mut extra: Vec<DVec3> = Vec::new();
    let mut new_f: Vec<Vec<u32>> = Vec::with_capacity(mesh.f.len());
    let mut new_uv: Option<Vec<Option<Vec<DVec2>>>> = mesh.uv.as_ref().map(|_| Vec::with_capacity(mesh.f.len()));
    let mut new_fm: Option<Vec<Option<String>>> = mesh.fm.as_ref().map(|_| Vec::with_capacity(mesh.f.len()));
    let mut new_sel = Vec::new();
    // corner patches: faces in `new_f`, and the n-gon each one fills
    let mut patches: Vec<(std::ops::Range<usize>, Vec<u32>)> = Vec::new();
    for (fi, f) in mesh.f.iter().enumerate() {
        if bevel_set.contains(&fi) {
            let (b0, a0, a1, b1) = (f[0], f[1], f[2], f[3]);
            let a = chain_for(&chains, a0, a1)?;
            let b = chain_for(&chains, b0, b1)?;
            if a.len() != b.len() || a.len() < 2 {
                return None;
            }
            let fm = mesh.fm.as_ref().and_then(|m| m.get(fi)).cloned().flatten();
            let mut group = Vec::new();
            for i in 0..a.len() - 1 {
                let idx = new_f.len();
                new_f.push(vec![b[i], a[i], a[i + 1], b[i + 1]]);
                if let Some(uv) = &mut new_uv {
                    uv.push(None);
                }
                if let Some(fm_out) = &mut new_fm {
                    fm_out.push(fm.clone());
                }
                new_sel.push(idx);
                group.push(idx);
            }
            strip_groups.push(group);
            strip_group_uvs.push(bevel_uv.get(&fi).copied());
        } else {
            let n = f.len();
            let src_uv = mesh.uv.as_ref().and_then(|uv| uv.get(fi)).cloned().flatten();
            let mut nf = Vec::with_capacity(n);
            let mut nuv: Option<Vec<DVec2>> = src_uv.as_ref().map(|u| Vec::with_capacity(u.len()));
            for i in 0..n {
                let u = f[i];
                let v = f[(i + 1) % n];
                nf.push(u);
                if let (Some(src), Some(out)) = (&src_uv, &mut nuv) {
                    if let Some(x) = src.get(i) {
                        out.push(*x);
                    }
                }
                let Some(chain) = chain_for(&chains, u, v) else {
                    continue;
                };
                let m = chain.len().saturating_sub(1);
                // Maya keeps the original chart intact: the corner chain runs along the two
                // chart edges through the beveled corner instead of cutting across the chart.
                let chain_uv = src_uv.as_ref().map(|src| {
                    let a = src.get(i).copied().unwrap_or_default();
                    let b = src.get((i + 1) % n).copied().unwrap_or_default();
                    let center = chain.iter().fold(DVec3::ZERO, |acc, &id| acc + mesh.v[id as usize]) / chain.len() as f64;
                    // a leg runs straight to the corner the face still has
                    let leg = folds.contains(&u) || folds.contains(&v);
                    let corner = pm.f.get(fi).filter(|_| !leg).and_then(|pf| {
                        let uvs = pm.face_uv(fi)?;
                        let (j, v) = pf.iter().enumerate().min_by(|(_, &x), (_, &y)| {
                            mesh.v[x as usize].distance_squared(center).total_cmp(&mesh.v[y as usize].distance_squared(center))
                        })?;
                        Some((*v, uvs[j]))
                    });
                    let cum = {
                        let mut c = vec![0.0; chain.len()];
                        for j in 1..chain.len() {
                            c[j] = c[j - 1] + mesh.v[chain[j] as usize].distance(mesh.v[chain[j - 1] as usize]);
                        }
                        c
                    };
                    let total = cum[chain.len() - 1].max(1e-12);
                    let split = corner.map_or(m / 2, |(corner_v, _)| {
                        let cp = mesh.v[corner_v as usize];
                        (1..m).min_by(|&x, &y| {
                            mesh.v[chain[x] as usize].distance_squared(cp).total_cmp(&mesh.v[chain[y] as usize].distance_squared(cp))
                        }).unwrap_or(m / 2)
                    });
                    (0..=m).map(|j| {
                        match corner {
                            Some((_, c)) if j < split => a + (c - a) * (cum[j] / cum[split].max(1e-12)),
                            Some((_, c)) if j == split => c,
                            Some((_, c)) => c + (b - c) * ((cum[j] - cum[split]) / (total - cum[split]).max(1e-12)),
                            None => a + (b - a) * (j as f64 / m as f64),
                        }
                    }).collect::<Vec<_>>()
                });
                for j in 1..m {
                    nf.push(chain[j]);
                    if let (Some(uvs), Some(out)) = (&chain_uv, &mut nuv) {
                        out.push(uvs[j]);
                    }
                }
            }
            let is_corner = selected_set.contains(&fi);
            if is_corner && !p.chamfer {
                for (rim, face) in fan_sharp_corner(&mesh.v, &nf, &folds) {
                    let owner = on_face.get(&(rim.1, rim.0)).copied();
                    new_sel.push(new_f.len());
                    if let Some(uv) = &mut new_uv {
                        uv.push(owner.and_then(|o| face.iter().map(|&v| face_project_uv(pm, o, mesh.v[v as usize])).collect()));
                    }
                    if let Some(fm_out) = &mut new_fm {
                        fm_out.push(owner.and_then(|o| pm.face_mat(o).cloned()));
                    }
                    new_f.push(face);
                }
                continue;
            }
            let fm = mesh.fm.as_ref().and_then(|m| m.get(fi)).cloned().flatten();
            let before = new_f.len();
            if p.chamfer
                && p.subdivide_ngons
                && is_corner
                && nf.len() > 4
                && subdivide_ngon_corner(&mesh.v, &mut extra, &nf, &junctions, fm.clone(), &mut new_f, &mut new_uv, &mut new_fm, &mut new_sel, corner_meta)
            {
                // The corner n-gon became Maya's quad ring patch.
                corner_faces.extend(before..new_f.len());
                patches.push((before..new_f.len(), nf));
            } else {
                let idx = new_f.len();
                new_f.push(nf);
                if let Some(uv) = &mut new_uv {
                    uv.push(nuv);
                }
                if let Some(fm_out) = &mut new_fm {
                    fm_out.push(fm);
                }
                if is_corner {
                    new_sel.push(idx);
                }
            }
        }
    }
    mesh.v.extend(extra);
    mesh.f = new_f;
    mesh.uv = new_uv;
    mesh.fm = new_fm;
    undo_folded_patches(mesh, patches, &mut new_sel, strip_groups, corner_faces, corner_meta);
    Some(new_sel)
}

/// The quad ring patch is laid out for a corner of three square edges. On a sharper corner, or
/// one where more edges meet, it can collapse or fold back over itself or the strips around it:
/// such a corner keeps its single n-gon.
fn undo_folded_patches(
    mesh: &mut PolyMesh,
    patches: Vec<(std::ops::Range<usize>, Vec<u32>)>,
    sel: &mut Vec<usize>,
    strip_groups: &mut [Vec<usize>],
    corner_faces: &mut Vec<usize>,
    corner_meta: &mut Vec<(u32, DVec3)>,
) {
    if patches.is_empty() {
        return;
    }
    let normals: Vec<DVec3> = mesh.f.iter().map(|f| face_normal_area2(&mesh.v, f).0).collect();
    let mut patch_of = vec![usize::MAX; mesh.f.len()];
    for (i, (range, _)) in patches.iter().enumerate() {
        patch_of[range.clone()].fill(i);
    }
    let mut folded: HashSet<usize> = HashSet::new();
    for fs in &mesh.topo().edge_faces {
        if let [f, g] = fs[..] {
            let inside = patch_of[f] != usize::MAX && patch_of[f] == patch_of[g];
            if is_folded(normals[f], normals[g]) || (inside && normals[f].dot(normals[g]) < 0.0) {
                folded.extend([f, g]);
            }
        }
    }
    for (range, ngon) in &patches {
        let size = ngon.iter().map(|&v| mesh.v[v as usize].distance(mesh.v[ngon[0] as usize])).fold(0.0, f64::max);
        let ids: HashSet<u32> = range.clone().flat_map(|f| mesh.f[f].iter().copied()).collect();
        let places: HashSet<(i64, i64, i64)> = ids.iter().map(|&v| {
            let k = ((mesh.v[v as usize] - mesh.v[ngon[0] as usize]) / (1e-7 * size).max(1e-300)).round();
            (k.x as i64, k.y as i64, k.z as i64)
        }).collect();
        if places.len() < ids.len() || range.clone().any(|f| face_normal_area2(&mesh.v, &mesh.f[f]).1 <= 1e-9 * size * size) {
            folded.insert(range.start);
        }
    }
    // faces to drop: all but the first of each folded patch, which becomes the n-gon
    let mut dropped: HashSet<usize> = HashSet::new();
    let mut inner: HashSet<u32> = HashSet::new();
    for (range, ngon) in patches {
        if !range.clone().any(|f| folded.contains(&f)) {
            continue;
        }
        inner.extend(range.clone().flat_map(|f| mesh.f[f].iter().copied()).filter(|v| !ngon.contains(v)));
        dropped.extend(range.start + 1..range.end);
        mesh.f[range.start] = ngon;
    }
    if dropped.is_empty() {
        return;
    }
    let mut index = vec![usize::MAX; mesh.f.len()];
    let mut next = 0;
    for (fi, slot) in index.iter_mut().enumerate() {
        if !dropped.contains(&fi) {
            *slot = next;
            next += 1;
        }
    }
    let kept = |list: &mut Vec<usize>| {
        list.retain(|f| !dropped.contains(f));
        list.iter_mut().for_each(|f| *f = index[*f]);
    };
    kept(sel);
    kept(corner_faces);
    strip_groups.iter_mut().for_each(kept);
    corner_meta.retain(|(v, _)| !inner.contains(v));
    let mut keep = index.iter().map(|&i| i != usize::MAX);
    mesh.f.retain(|_| keep.next().unwrap());
    for uv in mesh.uv.iter_mut() {
        let mut keep = index.iter().map(|&i| i != usize::MAX);
        uv.retain(|_| keep.next().unwrap());
    }
    for fm in mesh.fm.iter_mut() {
        let mut keep = index.iter().map(|&i| i != usize::MAX);
        fm.retain(|_| keep.next().unwrap());
    }
}

/// Fill a Chamfer Off corner whose rim `rim` runs through its original vertex (one of `folds`).
/// Strips that share a leg to that vertex already meet there; what is left are the corners of
/// the original faces between unbevelled edges, which fan from the vertex. Returns each face
/// with one of the rim edges it covers.
fn fan_sharp_corner(v: &[DVec3], rim: &[u32], folds: &HashSet<u32>) -> Vec<((u32, u32), Vec<u32>)> {
    // drop the legs the rim runs out and straight back on
    let mut l = rim.to_vec();
    while l.len() >= 3 {
        let n = l.len();
        let Some(i) = (0..n).find(|&i| l[(i + n - 1) % n] == l[(i + 1) % n]) else { break };
        let j = (i + 1) % n;
        l.remove(i.max(j));
        l.remove(i.min(j));
    }
    if l.len() < 3 {
        return vec![];
    }
    let Some(start) = l.iter().position(|x| folds.contains(x)) else {
        return vec![((l[0], l[1]), l)];
    };
    l.rotate_left(start);
    let c = l[0];
    let flat = |a: u32, b: u32| {
        let (a, b) = (v[a as usize] - v[c as usize], v[b as usize] - v[c as usize]);
        a.cross(b).length() <= 1e-9 * a.length().max(b.length()).powi(2)
    };
    let mut out = vec![];
    for arc in l.split(|&x| x == c) {
        // A rim edge in line with the vertex (part of a leg) has no area of its own and joins
        // the face before it, or the first face when nothing comes before.
        let mut lead: Vec<u32> = vec![];
        let mut open: Option<((u32, u32), Vec<u32>)> = None;
        for w in arc.windows(2) {
            if flat(w[0], w[1]) {
                match &mut open {
                    Some((_, f)) => f.push(w[1]),
                    None => lead.push(w[0]),
                }
                continue;
            }
            if let Some((e, mut f)) = open.take() {
                f.push(c);
                out.push((e, f));
            }
            let mut f = std::mem::take(&mut lead);
            f.extend([w[0], w[1]]);
            open = Some(((w[0], w[1]), f));
        }
        if let Some((e, mut f)) = open {
            f.push(c);
            out.push((e, f));
        }
    }
    out
}

/// Merge new bevel vertices that landed on the same position (different strips can meet at a
/// corner). Only vertices added by the bevel are considered, so existing seams are untouched.
fn weld_new_vertices(mesh: &mut PolyMesh, sel: &mut Vec<usize>, first_new: usize, eps: f64) -> bool {
    let n = mesh.v.len();
    if first_new >= n {
        return false;
    }
    let mut map = vec![u32::MAX; n];
    let mut nv: Vec<DVec3> = mesh.v[..first_new].to_vec();
    for i in 0..first_new {
        map[i] = i as u32;
    }
    let cell = |p: DVec3| ((p.x / eps).floor() as i64, (p.y / eps).floor() as i64, (p.z / eps).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    for i in first_new..n {
        let p = mesh.v[i];
        let (cx, cy, cz) = cell(p);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(ids) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &j in ids {
                            if nv[j as usize].distance(p) <= eps {
                                found = Some(j);
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        map[i] = match found {
            Some(j) => j,
            None => {
                let id = nv.len() as u32;
                nv.push(p);
                grid.entry((cx, cy, cz)).or_default().push(id);
                id
            }
        };
    }
    let selected: HashSet<usize> = sel.iter().copied().collect();
    let mut nf = Vec::with_capacity(mesh.f.len());
    let mut nuv: Option<Vec<Option<Vec<DVec2>>>> = mesh.uv.as_ref().map(|_| Vec::with_capacity(mesh.f.len()));
    let mut nfm: Option<Vec<Option<String>>> = mesh.fm.as_ref().map(|_| Vec::with_capacity(mesh.f.len()));
    let mut nsel = Vec::new();
    for (fi, f) in mesh.f.iter().enumerate() {
        let mut g = Vec::with_capacity(f.len());
        for &v in f {
            let w = map[v as usize];
            if !g.contains(&w) {
                g.push(w);
            }
        }
        if g.len() < 3 {
            continue;
        }
        let idx = nf.len();
        nf.push(g);
        if let Some(uv) = &mut nuv {
            uv.push(mesh.uv.as_ref().and_then(|u| u.get(fi)).cloned().flatten());
        }
        if let Some(fm) = &mut nfm {
            fm.push(mesh.fm.as_ref().and_then(|m| m.get(fi)).cloned().flatten());
        }
        if selected.contains(&fi) {
            nsel.push(idx);
        }
    }
    let mut edge_faces: HashMap<(u32, u32), HashSet<usize>> = HashMap::new();
    for (fi, f) in nf.iter().enumerate() {
        for i in 0..f.len() {
            edge_faces.entry(epair(f[i], f[(i + 1) % f.len()])).or_default().insert(fi);
        }
    }
    if edge_faces.values().any(|fs| fs.len() != 2) {
        return false;
    }
    mesh.v = nv;
    mesh.f = nf;
    mesh.uv = nuv;
    mesh.fm = nfm;
    *sel = nsel;
    true
}

/// Chamfer On profile points from `u` to `w` at one end of a bevel strip. `orig` is the original
/// corner position the profile bulges toward.
fn bevel_profile(v: &mut Vec<DVec3>, u: u32, w: u32, orig: DVec3, segments: usize, p: &BevelParams) -> Vec<u32> {
    let p0 = v[u as usize];
    let p1 = v[w as usize];
    let mut ids = vec![u];
    let n = segments.max(2);
    let mid = (p0 + p1) * 0.5;
    // Maya's Depth 1 is a true circular arc. The quadratic below only matches the arc at
    // t = 1/2, which throws off every other split point on 3+ segment corners.
    if (p.depth - 1.0).abs() < 1e-9 {
        let a = p0 - orig;
        let b = p1 - orig;
        let (la, lb) = (a.length(), b.length());
        if la > 1e-12 && lb > 1e-12 {
            let cos = (a.dot(b) / (la * lb)).clamp(-1.0, 1.0);
            let half_cos = ((1.0 + cos) * 0.5).sqrt();
            let half_sin = ((1.0 - cos) * 0.5).sqrt();
            let cut = (la + lb) * 0.5;
            let d = (a / la + b / lb).normalize_or_zero();
            // Between faces in one plane the arc is a line, and its angle too small to compute;
            // the quadratic below gives that line.
            if half_cos > 1e-5 && half_sin > 1e-9 && d.length_squared() > 0.5 {
                let c = orig + d * (cut / half_cos);
                let r0 = p0 - c;
                let r1 = p1 - c;
                let r = r0.length();
                let arc = (r0.dot(r1) / (r * r)).clamp(-1.0, 1.0).acos();
                let u = (r1 - r0 * arc.cos()).normalize_or_zero();
                if u.length_squared() > 0.5 && arc > 1e-9 {
                    for i in 1..n {
                        let phi = arc * i as f64 / n as f64;
                        v.push(c + r0 * phi.cos() + u * (r * phi.sin()));
                        ids.push((v.len() - 1) as u32);
                    }
                    ids.push(w);
                    return ids;
                }
            }
        }
    }
    // 2 * (1 - 1/sqrt(2)): a quadratic through `orig` that matches Maya's quarter-round
    // midpoint at depth 1. Depth 0 is a straight chamfer.
    let ctrl = mid + (orig - mid) * (0.828_427_124_746_190_3 * p.depth);
    for i in 1..n {
        let t = i as f64 / n as f64;
        let pt = p0 * ((1.0 - t) * (1.0 - t)) + ctrl * (2.0 * (1.0 - t) * t) + p1 * (t * t);
        v.push(pt);
        ids.push((v.len() - 1) as u32);
    }
    ids.push(w);
    ids
}

/// Walk the edge ring (across quads) starting at edge (a,b). Returns directed ring edges,
/// all oriented the same way as (a,b).
pub fn edge_ring(pm: &PolyMesh, topo: &Topo, a: u32, b: u32) -> Vec<(u32, u32)> {
    edge_ring_faces(pm, topo, a, b).0
}

/// The edge ring through (a,b) and the quad faces it crosses (the JS `edgeRing`).
pub fn edge_ring_faces(pm: &PolyMesh, topo: &Topo, a: u32, b: u32) -> (Vec<(u32, u32)>, Vec<usize>) {
    let Some(e0) = topo.edge(a, b) else { return (vec![(a, b)], vec![]) };
    let mut seen_e = HashSet::new();
    seen_e.insert(epair(a, b));
    let mut seen_f = HashSet::new();
    let mut faces = vec![];
    let mut sides: Vec<Vec<(u32, u32)>> = vec![];
    for &start_f in topo.edge_faces[e0].iter().take(2) {
        let mut cur = (a, b);
        let mut f = start_f;
        let mut side = vec![];
        loop {
            let face = &pm.f[f];
            if face.len() != 4 {
                break;
            }
            if seen_f.insert(f) {
                faces.push(f);
            }
            let i = face.iter().position(|&x| x == cur.0).unwrap();
            let j = face.iter().position(|&x| x == cur.1).unwrap();
            let (oa, ob) = if (i + 1) % 4 == j { (face[(i + 3) % 4], face[(j + 1) % 4]) } else { (face[(i + 1) % 4], face[(j + 3) % 4]) };
            if !seen_e.insert(epair(oa, ob)) {
                break;
            }
            side.push((oa, ob));
            let Some(oe) = topo.edge(oa, ob) else { break };
            match topo.edge_faces[oe].iter().copied().find(|&g| g != f) {
                Some(g) => {
                    f = g;
                    cur = (oa, ob);
                }
                None => break,
            }
        }
        sides.push(side);
    }
    let mut ring = vec![];
    if let Some(s) = sides.get(1) {
        ring.extend(s.iter().rev().copied());
    }
    ring.push((a, b));
    if let Some(s) = sides.first() {
        ring.extend(s.iter().copied());
    }
    (ring, faces)
}

/// Path from `start` to `end` along the edge ring, both inclusive. None when they are not on
/// the same ring.
pub fn edge_ring_path(pm: &PolyMesh, topo: &Topo, start: (u32, u32), end: (u32, u32)) -> Option<Vec<(u32, u32)>> {
    let start = epair(start.0, start.1);
    let end = epair(end.0, end.1);
    if start == end {
        return Some(vec![start]);
    }
    let ring: Vec<(u32, u32)> = edge_ring(pm, topo, start.0, start.1).into_iter().map(|(a, b)| epair(a, b)).collect();
    let si = ring.iter().position(|e| *e == start)?;
    let ei = ring.iter().position(|e| *e == end)?;
    let forward = |lo: usize, hi: usize| -> Vec<(u32, u32)> { ring[lo..=hi].to_vec() };
    let slice = if si <= ei { forward(si, ei) } else { forward(ei, si).into_iter().rev().collect() };
    // On a closed ring the other arc is the complement; pick the shorter one.
    let first = topo.edge(ring[0].0, ring[0].1);
    let last = topo.edge(ring[ring.len() - 1].0, ring[ring.len() - 1].1);
    let closed = ring.len() > 2 && matches!((first, last), (Some(a), Some(b)) if topo.edge_faces[a].iter().any(|f| topo.edge_faces[b].contains(f)));
    if !closed {
        return Some(slice);
    }
    let other: Vec<(u32, u32)> = if si <= ei {
        ring[..=si].iter().rev().chain(ring[ei..].iter().rev()).copied().collect()
    } else {
        ring[si..].iter().chain(ring[..=ei].iter()).copied().collect()
    };
    Some(if other.len() < slice.len() { other } else { slice })
}

/// One step along an edge loop from p -> c. Borders follow the rim; interior edges need a
/// 4-valent vertex and continue through the edge that shares no face with the current one.
fn loop_step(topo: &Topo, p: u32, c: u32) -> Option<u32> {
    let ce = topo.edge(p, c)?;
    if topo.edge_faces[ce].len() == 1 {
        let mut borders = topo.vert_edges[c as usize]
            .iter()
            .filter(|&&e| topo.edge_faces[e].len() == 1)
            .map(|&e| {
                let (x, y) = topo.edges[e];
                if x == c { y } else { x }
            })
            .filter(|&n| n != p);
        let n = borders.next()?;
        return borders.next().is_none().then_some(n);
    }
    if topo.vert_edges[c as usize].len() != 4 {
        return None;
    }
    let cf: HashSet<usize> = topo.edge_faces[ce].iter().copied().collect();
    let mut nxt = None;
    for &e in &topo.vert_edges[c as usize] {
        let (x, y) = topo.edges[e];
        if e == ce {
            continue;
        }
        if topo.edge_faces[e].iter().all(|f| !cf.contains(f)) {
            nxt = Some(if x == c { y } else { x });
        }
    }
    nxt
}

/// Path from `start` to `end` along the edge loop, both inclusive. None when they are not on
/// the same loop.
pub fn edge_loop_path(topo: &Topo, start: (u32, u32), end: (u32, u32)) -> Option<Vec<(u32, u32)>> {
    let start = epair(start.0, start.1);
    let end = epair(end.0, end.1);
    if start == end {
        return Some(vec![start]);
    }
    let mut best: Option<Vec<(u32, u32)>> = None;
    for (from, to) in [(start.0, start.1), (start.1, start.0)] {
        let mut path = vec![start];
        let mut seen: HashSet<(u32, u32)> = path.iter().copied().collect();
        let (mut p, mut c) = (from, to);
        loop {
            let Some(n) = loop_step(topo, p, c) else { break };
            let e = epair(c, n);
            if !seen.insert(e) {
                break;
            }
            path.push(e);
            if e == end {
                if best.as_ref().is_none_or(|b| path.len() < b.len()) {
                    best = Some(path);
                }
                break;
            }
            p = c;
            c = n;
        }
    }
    best
}

/// Edge loop through the edge (a,b): continue through 4-valent vertices.
pub fn edge_loop(_pm: &PolyMesh, topo: &Topo, a: u32, b: u32) -> Vec<(u32, u32)> {
    let mut out = vec![epair(a, b)];
    let mut seen: HashSet<(u32, u32)> = out.iter().copied().collect();
    // a border edge: follow the connected border (an open rim's vertices have three edges)
    if topo.edge(a, b).is_some_and(|e| topo.edge_faces[e].len() == 1) {
        for (from, to) in [(a, b), (b, a)] {
            let (mut p, mut c) = (from, to);
            loop {
                let borders: Vec<u32> = topo.vert_edges[c as usize]
                    .iter()
                    .filter(|&&e| topo.edge_faces[e].len() == 1)
                    .map(|&e| {
                        let (x, y) = topo.edges[e];
                        if x == c { y } else { x }
                    })
                    .filter(|&n| n != p)
                    .collect();
                // stop where the border branches (two openings touching) or ends
                let [n] = borders[..] else { break };
                if !seen.insert(epair(c, n)) {
                    break;
                }
                out.push(epair(c, n));
                p = c;
                c = n;
            }
        }
        return out;
    }
    for (from, to) in [(a, b), (b, a)] {
        let (mut p, mut c) = (from, to);
        loop {
            let ve = &topo.vert_edges[c as usize];
            if ve.len() != 4 {
                break;
            }
            // faces adjacent to current edge
            let Some(ce) = topo.edge(p, c) else { break };
            let cf: HashSet<usize> = topo.edge_faces[ce].iter().copied().collect();
            // next edge: shares no face with the current edge
            let mut nxt = None;
            for &e in ve {
                let (x, y) = topo.edges[e];
                if e == ce {
                    continue;
                }
                if topo.edge_faces[e].iter().all(|f| !cf.contains(f)) {
                    nxt = Some(if x == c { y } else { x });
                }
            }
            let Some(n) = nxt else { break };
            if !seen.insert(epair(c, n)) {
                break;
            }
            out.push(epair(c, n));
            p = c;
            c = n;
        }
    }
    out
}

/// Insert edge loop(s) across the ring of edge (a,b) at weight t.
pub fn op_insert_edge_loop(pm: &PolyMesh, a: u32, b: u32, t: f64, multiple: u32) -> OpOut {
    op_insert_edge_loop_with(pm, a, b, t, multiple, &CutOptions::default())
}

/// Insert edge loop(s) with Maya's Cut / Insert Edge Loop Tool style options.
pub fn op_insert_edge_loop_with(pm: &PolyMesh, a: u32, b: u32, t: f64, multiple: u32, opts: &CutOptions) -> OpOut {
    let topo = pm.topo();
    let ring = edge_ring(pm, &topo, a, b);
    let mut m = pm.clone();
    let k = multiple.max(1) as usize;
    // new verts per ring edge, keyed by directed edge
    let mut splits: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    for &(x, y) in &ring {
        let mut ids = vec![];
        for i in 0..k {
            let w = if k == 1 { t } else { (i + 1) as f64 / (k + 1) as f64 };
            let p = if opts.edge_flow && k == 1 {
                edge_flow_position(pm, &topo, x, y, w, opts.edge_flow_value)
            } else {
                pm.v[x as usize].lerp(pm.v[y as usize], w)
            };
            m.v.push(p);
            ids.push((m.v.len() - 1) as u32);
        }
        if let Some(hard) = m.edge_hard.as_ref().and_then(|h| h.get(&ekey(x, y).to_string()).copied()) {
            let map = m.edge_hard.get_or_insert_with(Default::default);
            map.remove(&ekey(x, y).to_string());
            let mut prev = x;
            for &id in &ids {
                map.insert(ekey(prev, id).to_string(), hard);
                prev = id;
            }
            map.insert(ekey(prev, y).to_string(), hard);
        }
        splits.insert((x, y), ids.clone());
        let mut r = ids;
        r.reverse();
        splits.insert((y, x), r);
    }
    let ring_set: HashSet<(u32, u32)> = ring.iter().map(|&(x, y)| epair(x, y)).collect();
    let mut new_edges = vec![];
    let nf = m.f.len();
    let mut keep = vec![true; nf];
    for fi in 0..nf {
        let face = m.f[fi].clone();
        if face.len() != 4 {
            // split ring edges in non-quads by inserting the vertices
            let mut nfv = vec![];
            let mut changed = false;
            for i in 0..face.len() {
                let (x, y) = (face[i], face[(i + 1) % face.len()]);
                nfv.push(x);
                if ring_set.contains(&epair(x, y)) {
                    nfv.extend(splits[&(x, y)].iter().copied());
                    changed = true;
                }
            }
            if changed {
                m.f[fi] = nfv;
                if let Some(uv) = &mut m.uv {
                    uv[fi] = None;
                }
            }
            continue;
        }
        // which edges of the quad are in the ring?
        let hits: Vec<usize> = (0..4).filter(|&i| ring_set.contains(&epair(face[i], face[(i + 1) % 4]))).collect();
        if hits.len() != 2 || (hits[1] - hits[0]) != 2 {
            continue;
        }
        let i0 = hits[0];
        let (p0, p1, p2, p3) = (face[i0], face[(i0 + 1) % 4], face[(i0 + 2) % 4], face[(i0 + 3) % 4]);
        let s01 = &splits[&(p0, p1)];
        let s23 = &splits[&(p2, p3)];
        let uvs = m.face_uv(fi).cloned();
        let mat = m.face_mat(fi).cloned();
        // column strips: p0 .. s01[i] .. p1 and p3 .. s23 reversed .. p2
        let mut left: Vec<u32> = vec![p0];
        left.extend(s01.iter().copied());
        left.push(p1);
        let mut right: Vec<u32> = vec![p3];
        right.extend(s23.iter().rev().copied());
        right.push(p2);
        let luv: Option<Vec<DVec2>> = uvs.as_ref().map(|u| {
            let (a0, a1) = (u[i0], u[(i0 + 1) % 4]);
            (0..=k + 1).map(|i| a0.lerp(a1, if i == 0 { 0.0 } else if i == k + 1 { 1.0 } else if k == 1 { t } else { i as f64 / (k + 1) as f64 })).collect()
        });
        let ruv: Option<Vec<DVec2>> = uvs.as_ref().map(|u| {
            let (a0, a1) = (u[(i0 + 3) % 4], u[(i0 + 2) % 4]);
            (0..=k + 1).map(|i| a0.lerp(a1, if i == 0 { 0.0 } else if i == k + 1 { 1.0 } else if k == 1 { t } else { i as f64 / (k + 1) as f64 })).collect()
        });
        keep[fi] = false;
        for i in 0..=k {
            let quad = vec![left[i], left[i + 1], right[i + 1], right[i]];
            let quv = match (&luv, &ruv) {
                (Some(l), Some(r)) => Some(vec![l[i], l[i + 1], r[i + 1], r[i]]),
                _ => None,
            };
            m.add_face(quad, quv, mat.clone());
            if i < k {
                new_edges.push(epair(left[i + 1], right[i + 1]));
            }
        }
    }
    keep.resize(m.f.len(), true);
    m.retain_faces(&keep);
    let new_edges = finish_cut_edges(&mut m, &new_edges, opts, &HashSet::new());
    OpOut { mesh: m, select_edges: Some(new_edges), ..Default::default() }
}

/// Chamfer Vertices: replace each selected vertex by a face cut `width` along its edges (JS opChamferVertex).
pub fn op_chamfer_vertex(pm: &PolyMesh, verts: &[u32], width: f64) -> OpOut {
    let sel: HashSet<u32> = verts.iter().copied().collect();
    let mut m = pm.clone();
    let mut cache: HashMap<(u32, u32), u32> = HashMap::new();
    let mut cut = |m: &mut PolyMesh, v: u32, o: u32| -> u32 {
        *cache.entry((v, o)).or_insert_with(|| {
            let (pv, po) = (pm.v[v as usize], pm.v[o as usize]);
            let l = (po - pv).length().max(1e-12);
            m.v.push(pv + (po - pv) * (width.min(0.49 * l) / l));
            (m.v.len() - 1) as u32
        })
    };
    // per selected vertex: cap edge from the cut toward `next` back to the cut toward `prev`
    let mut cap_next: HashMap<u32, HashMap<u32, u32>> = HashMap::new();
    for fi in 0..pm.f.len() {
        let face = pm.f[fi].clone();
        let n = face.len();
        if !face.iter().any(|v| sel.contains(v)) {
            continue;
        }
        let uv = pm.face_uv(fi).cloned();
        let mut out = vec![];
        let mut out_uv = vec![];
        for i in 0..n {
            let v = face[i];
            if !sel.contains(&v) {
                out.push(v);
                if let Some(u) = &uv {
                    out_uv.push(u[i]);
                }
                continue;
            }
            let (prev, next) = (face[(i + n - 1) % n], face[(i + 1) % n]);
            let a = cut(&mut m, v, prev);
            let b = cut(&mut m, v, next);
            out.push(a);
            out.push(b);
            if let Some(u) = &uv {
                let frac = |o: u32| {
                    let l = (pm.v[o as usize] - pm.v[v as usize]).length().max(1e-12);
                    width.min(0.49 * l) / l
                };
                out_uv.push(u[i].lerp(u[(i + n - 1) % n], frac(prev)));
                out_uv.push(u[i].lerp(u[(i + 1) % n], frac(next)));
            }
            cap_next.entry(v).or_default().insert(b, a);
        }
        m.f[fi] = out;
        if let (Some(all), Some(_)) = (&mut m.uv, &uv) {
            all[fi] = Some(out_uv);
        }
    }
    let mut new_faces = vec![];
    let mut sel_sorted: Vec<u32> = sel.iter().copied().collect();
    sel_sorted.sort();
    for v in sel_sorted {
        let Some(next) = cap_next.get(&v) else { continue };
        let Some(&start) = next.keys().min() else { continue };
        let mut lp = vec![start];
        let mut c = start;
        let closed = loop {
            match next.get(&c) {
                Some(&n) if n == start => break true,
                Some(&n) if !lp.contains(&n) => {
                    lp.push(n);
                    c = n;
                }
                _ => break false,
            }
        };
        // vertices on an open border keep the gap, like the JS boundary loops
        if closed && lp.len() >= 3 {
            new_faces.push(m.add_face(lp, None, None));
        }
    }
    m.compact();
    OpOut { mesh: m, select_faces: Some(new_faces), ..Default::default() }
}

/// A point the Connect tool cuts through: an existing vertex or a parameter along an edge.
#[derive(Clone, Copy, Debug)]
pub enum SplitPoint {
    Vertex(u32),
    Edge(u32, u32, f64),
    /// A new vertex inside a face, in object space.
    Face(usize, DVec3),
}

/// Cut / Insert Edge Loop Tool style options for newly inserted edges.
#[derive(Clone, Copy, Debug)]
pub struct CutOptions {
    /// New edges are soft when their face angle is below this threshold (180 = soft, 0 = hard).
    pub smoothing_angle: f64,
    /// Number of segments each new cut/loop edge is split into (1 = no extra vertices).
    pub subdivisions: u32,
    /// Insert with Edge Flow: shift new edge-loop vertices along the surrounding curve.
    pub edge_flow: bool,
    /// Adjust Edge Flow weight (0 = linear midpoint, 1 = curvature continuity).
    pub edge_flow_value: f64,
}

impl Default for CutOptions {
    fn default() -> Self {
        CutOptions { smoothing_angle: 180.0, subdivisions: 1, edge_flow: false, edge_flow_value: 1.0 }
    }
}

/// Continued edge-loop direction through `other -> v`: the incident edge at `v` that shares
/// no face with edge `(v, other)`. On irregular vertices pick the one closest to straight on.
fn edge_loop_neighbor(pm: &PolyMesh, topo: &Topo, v: u32, other: u32) -> Option<u32> {
    let e = topo.edge(v, other)?;
    let adj = &topo.edge_faces[e];
    let mut cands = Vec::new();
    for &ve in topo.vert_edges.get(v as usize)? {
        let (a, b) = topo.edges[ve];
        let n = if a == v { b } else { a };
        if n == other {
            continue;
        }
        if !topo.edge_faces[ve].iter().any(|f| adj.contains(f)) {
            cands.push(n);
        }
    }
    if cands.len() == 1 {
        return Some(cands[0]);
    }
    let d = pm.v[other as usize] - pm.v[v as usize];
    cands.into_iter().min_by(|&x, &y| {
        let vx = pm.v[x as usize] - pm.v[v as usize];
        let vy = pm.v[y as usize] - pm.v[v as usize];
        vx.dot(d).total_cmp(&vy.dot(d))
    })
}

/// Maya's Edge Flow placement for a new vertex at parameter `t` on edge `a -> b`.
/// The inserted point starts at the linear split and receives a curvature bubble toward
/// the intersection of the surrounding edge-loop tangents; 0 gives the plain linear point.
fn edge_flow_position(pm: &PolyMesh, topo: &Topo, a: u32, b: u32, t: f64, value: f64) -> DVec3 {
    let base = pm.v[a as usize].lerp(pm.v[b as usize], t);
    if value == 0.0 || !value.is_finite() || a == b {
        return base;
    }
    let ab = pm.v[b as usize] - pm.v[a as usize];
    let len = ab.length();
    if len < 1e-12 {
        return base;
    }
    let dir = ab / len;
    let u0 = edge_loop_neighbor(pm, topo, a, b)
        .map(|p| pm.v[a as usize] - pm.v[p as usize])
        .filter(|v| v.length_squared() > 1e-18)
        .map(|v| v.normalize())
        .unwrap_or(dir);
    let u1 = edge_loop_neighbor(pm, topo, b, a)
        .map(|p| pm.v[p as usize] - pm.v[b as usize])
        .filter(|v| v.length_squared() > 1e-18)
        .map(|v| v.normalize())
        .unwrap_or(dir);
    base + (u0 - u1) * (0.35 * value * t * (1.0 - t) * len)
}

fn apply_edge_flow_points(pm: &PolyMesh, topo: &Topo, m: &mut PolyMesh, pts: &[(u32, u32, f64)], ids: &[u32], value: f64) {
    for (&(a, b, t), &id) in pts.iter().zip(ids) {
        m.v[id as usize] = edge_flow_position(pm, topo, a, b, t, value);
    }
}

/// Split a face between two of its vertices; false when they are neighbours.
fn split_face(m: &mut PolyMesh, fi: usize, u: u32, w: u32) -> bool {
    let f = m.f[fi].clone();
    let n = f.len();
    let (Some(iu), Some(iw)) = (f.iter().position(|&x| x == u), f.iter().position(|&x| x == w)) else { return false };
    if (iu + 1) % n == iw || (iw + 1) % n == iu {
        return false;
    }
    let walk = |a: usize, b: usize| -> Vec<usize> {
        let mut out = vec![a];
        let mut i = a;
        while i != b {
            i = (i + 1) % n;
            out.push(i);
        }
        out
    };
    let (c1, c2) = (walk(iu, iw), walk(iw, iu));
    let uv = m.face_uv(fi).cloned();
    let mat = m.face_mat(fi).cloned();
    m.f[fi] = c1.iter().map(|&i| f[i]).collect();
    if let (Some(all), Some(u)) = (&mut m.uv, &uv) {
        all[fi] = Some(c1.iter().map(|&i| u[i]).collect());
    }
    m.add_face(c2.iter().map(|&i| f[i]).collect(), uv.as_ref().map(|u| c2.iter().map(|&i| u[i]).collect()), mat);
    true
}

/// Create one vertex per distinct edge point, grouping points by edge and splicing them into
/// every face using that edge in order along the edge (so multiple cuts can share an edge).
/// Returns the vertex id for each input point in the same order; points at the same parameter
/// on the same edge share a vertex.
fn insert_edge_points(m: &mut PolyMesh, pm: &PolyMesh, pts: &[(u32, u32, f64)]) -> Vec<u32> {
    let mut out = vec![0u32; pts.len()];
    let mut groups: HashMap<(u32, u32), Vec<(f64, usize)>> = HashMap::new();
    for (i, &(a, b, t)) in pts.iter().enumerate() {
        let key = epair(a, b);
        let tt = if a < b { t } else { 1.0 - t };
        groups.entry(key).or_default().push((tt, i));
    }
    // Process edges in a stable order so vertex ids stay deterministic across history rebuilds.
    let mut groups: Vec<((u32, u32), Vec<(f64, usize)>)> = groups.into_iter().collect();
    groups.sort_by_key(|(key, _)| *key);
    for (key, mut list) in groups {
        list.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut uniq: Vec<(f64, u32)> = vec![];
        for (t, idx) in list {
            if let Some(&(_, id)) = uniq.last().filter(|(u, _)| (u - t).abs() < 1e-6) {
                out[idx] = id;
            } else {
                let id = m.v.len() as u32;
                m.v.push(pm.v[key.0 as usize].lerp(pm.v[key.1 as usize], t));
                uniq.push((t, id));
                out[idx] = id;
            }
        }
        let inherited = m.edge_hard.as_ref().and_then(|h| h.get(&ekey(key.0, key.1).to_string()).copied());
        for fi in 0..m.f.len() {
            let f = m.f[fi].clone();
            let n = f.len();
            let Some(i) = (0..n).find(|&i| epair(f[i], f[(i + 1) % n]) == key) else { continue };
            let forward = f[i] == key.0;
            let mut nf = Vec::with_capacity(n + uniq.len());
            nf.extend_from_slice(&f[..=i]);
            if forward {
                for &(_, id) in &uniq {
                    nf.push(id);
                }
            } else {
                for &(_, id) in uniq.iter().rev() {
                    nf.push(id);
                }
            }
            nf.extend_from_slice(&f[i + 1..]);
            m.f[fi] = nf;
            if let Some(all) = &mut m.uv {
                if let Some(Some(u)) = all.get_mut(fi) {
                    if u.len() != n {
                        continue;
                    }
                    let (u0, u1) = (u[i], u[(i + 1) % n]);
                    let mut nu = Vec::with_capacity(u.len() + uniq.len());
                    nu.extend_from_slice(&u[..=i]);
                    let uv_at = |t: f64| -> DVec2 {
                        let w = if forward { t } else { 1.0 - t };
                        u0.lerp(u1, w)
                    };
                    if forward {
                        for &(t, _) in &uniq {
                            nu.push(uv_at(t));
                        }
                    } else {
                        for &(t, _) in uniq.iter().rev() {
                            nu.push(uv_at(t));
                        }
                    }
                    nu.extend_from_slice(&u[i + 1..]);
                    *u = nu;
                }
            }
        }
        if let Some(hard) = inherited {
            let map = m.edge_hard.get_or_insert_with(Default::default);
            map.remove(&ekey(key.0, key.1).to_string());
            let mut prev = key.0;
            for &(_, id) in &uniq {
                map.insert(ekey(prev, id).to_string(), hard);
                prev = id;
            }
            map.insert(ekey(prev, key.1).to_string(), hard);
        }
    }
    out
}

/// Split an existing edge `a-b` into `parts` segments, inserting the new vertices into every
/// face using the edge (with UV interpolation). Returns the resulting edge chain.
fn subdivide_edge(m: &mut PolyMesh, a: u32, b: u32, parts: u32) -> Vec<(u32, u32)> {
    let (lo, hi) = epair(a, b);
    let parts = parts.max(1);
    if lo == hi {
        return vec![];
    }
    if parts == 1 {
        return vec![(lo, hi)];
    }
    let mut new_verts: Vec<(u32, f64)> = Vec::with_capacity(parts as usize - 1);
    for k in 1..parts {
        let t = k as f64 / parts as f64;
        let p = m.v[lo as usize].lerp(m.v[hi as usize], t);
        m.v.push(p);
        new_verts.push(((m.v.len() - 1) as u32, t));
    }
    let key = (lo, hi);
    for fi in 0..m.f.len() {
        let f = m.f[fi].clone();
        let n = f.len();
        let Some(i) = (0..n).find(|&i| epair(f[i], f[(i + 1) % n]) == key) else { continue };
        let forward = f[i] == lo;
        let ordered: Vec<(u32, f64)> = if forward {
            new_verts.clone()
        } else {
            new_verts.iter().rev().map(|&(id, t)| (id, 1.0 - t)).collect()
        };
        let mut nf = Vec::with_capacity(n + ordered.len());
        nf.extend_from_slice(&f[..=i]);
        nf.extend(ordered.iter().map(|&(id, _)| id));
        nf.extend_from_slice(&f[i + 1..]);
        m.f[fi] = nf;
        if let Some(all) = &mut m.uv {
            if let Some(Some(u)) = all.get_mut(fi) {
                if u.len() == n {
                    let (u0, u1) = (u[i], u[(i + 1) % n]);
                    let mut nu = Vec::with_capacity(u.len() + ordered.len());
                    nu.extend_from_slice(&u[..=i]);
                    for &(_, w) in &ordered {
                        nu.push(u0.lerp(u1, w));
                    }
                    nu.extend_from_slice(&u[i + 1..]);
                    *u = nu;
                }
            }
        }
    }
    let mut chain = Vec::with_capacity(parts as usize);
    let mut prev = lo;
    for &(id, _) in &new_verts {
        chain.push((prev, id));
        prev = id;
    }
    chain.push((prev, hi));
    chain
}

/// Set explicit hard/soft overrides on new edges from Maya's Smoothing Angle option.
fn apply_edge_smoothing(m: &mut PolyMesh, angle: f64, edges: &[(u32, u32)]) {
    if edges.is_empty() {
        return;
    }
    let topo = m.topo();
    let angle = angle.clamp(0.0, 180.0);
    let mut hard: Vec<(String, bool)> = Vec::with_capacity(edges.len());
    for &(a, b) in edges {
        let Some(e) = topo.edge(a, b) else { continue };
        let fs = &topo.edge_faces[e];
        let is_hard = if fs.len() == 2 && fs[0] != fs[1] {
            let na = m.face_normal(fs[0]).normalize_or_zero();
            let nb = m.face_normal(fs[1]).normalize_or_zero();
            // Maya smooths an edge only when its dihedral angle is strictly below the angle.
            na.dot(nb).clamp(-1.0, 1.0).acos().to_degrees() >= angle - 1e-9
        } else {
            true
        };
        hard.push((ekey(a, b).to_string(), is_hard));
    }
    let map = m.edge_hard.get_or_insert_with(Default::default);
    for (key, is_hard) in hard {
        map.insert(key, is_hard);
    }
}

/// Apply Subdivisions and Smoothing Angle to newly inserted cut / loop edges.
/// Maya leaves new edges touching free face points undivided.
fn finish_cut_edges(m: &mut PolyMesh, edges: &[(u32, u32)], opts: &CutOptions, free_pts: &HashSet<u32>) -> Vec<(u32, u32)> {
    let mut chain = vec![];
    let mut seen = HashSet::new();
    for &(a, b) in edges {
        if a == b {
            continue;
        }
        let key = epair(a, b);
        if !seen.insert(key) {
            continue;
        }
        if free_pts.contains(&a) || free_pts.contains(&b) {
            chain.push((a, b));
        } else {
            chain.extend(subdivide_edge(m, a, b, opts.subdivisions));
        }
    }
    apply_edge_smoothing(m, opts.smoothing_angle, &chain);
    chain
}

/// Connect: cut edges at the given points and join consecutive points across their shared faces (JS opSplit).
pub fn op_split(pm: &PolyMesh, points: &[SplitPoint]) -> OpOut {
    op_split_with(pm, points, &CutOptions::default())
}

/// Multi-Cut / Connect with Smoothing Angle and Subdivisions options.
pub fn op_split_with(pm: &PolyMesh, points: &[SplitPoint], opts: &CutOptions) -> OpOut {
    if points.iter().any(|p| matches!(p, SplitPoint::Face(..))) {
        return op_split_faces(pm, points, opts);
    }
    let mut m = pm.clone();
    let edge_pts: Vec<(u32, u32, f64)> = points
        .iter()
        .filter_map(|p| match *p {
            SplitPoint::Edge(a, b, t) => Some((a, b, t)),
            _ => None,
        })
        .collect();
    let edge_ids = insert_edge_points(&mut m, pm, &edge_pts);
    if opts.edge_flow {
        let topo = pm.topo();
        apply_edge_flow_points(pm, &topo, &mut m, &edge_pts, &edge_ids, opts.edge_flow_value);
    }
    let mut edge_of: HashMap<u32, (u32, u32)> = HashMap::new();
    for (&(a, b, _), &id) in edge_pts.iter().zip(&edge_ids) {
        edge_of.insert(id, epair(a, b));
    }
    let mut ids = vec![];
    let mut ei = 0;
    for p in points {
        match *p {
            SplitPoint::Vertex(v) => ids.push(v),
            SplitPoint::Face(..) => unreachable!("face points use op_split_faces"),
            SplitPoint::Edge(..) => {
                ids.push(edge_ids[ei]);
                ei += 1;
            }
        }
    }
    let mut pairs = vec![];
    for w in ids.windows(2) {
        let (u, v) = (w[0], w[1]);
        if u == v {
            continue;
        }
        // Consecutive points on the same original edge are already joined along that edge.
        if matches!((edge_of.get(&u), edge_of.get(&v)), (Some(a), Some(b)) if a == b) {
            continue;
        }
        if let Some(fi) = (0..m.f.len()).find(|&fi| m.f[fi].contains(&u) && m.f[fi].contains(&v)) {
            if split_face(&mut m, fi, u, v) {
                pairs.push(epair(u, v));
            }
        }
    }
    let pairs = finish_cut_edges(&mut m, &pairs, opts, &HashSet::new());
    OpOut { mesh: m, select_edges: Some(pairs), ..Default::default() }
}

/// Split a face along a polyline that passes through interior face points. A run is bounded by
/// two vertices on the face: [A, P1..Pn, B] replaces the face with A..B + Pn..P1 and B..A + P1..Pn.
fn op_split_faces(pm: &PolyMesh, points: &[SplitPoint], opts: &CutOptions) -> OpOut {
    #[derive(Clone, Copy)]
    enum Node {
        Boundary(u32),
        Face(usize, DVec3),
    }
    let mut m = pm.clone();
    let edge_pts: Vec<(u32, u32, f64)> = points
        .iter()
        .filter_map(|p| match *p {
            SplitPoint::Edge(a, b, t) => Some((a, b, t)),
            _ => None,
        })
        .collect();
    let edge_ids = insert_edge_points(&mut m, pm, &edge_pts);
    if opts.edge_flow {
        let topo = pm.topo();
        apply_edge_flow_points(pm, &topo, &mut m, &edge_pts, &edge_ids, opts.edge_flow_value);
    }
    let mut edge_of: HashMap<u32, (u32, u32)> = HashMap::new();
    for (&(a, b, _), &id) in edge_pts.iter().zip(&edge_ids) {
        edge_of.insert(id, epair(a, b));
    }
    let mut nodes = vec![];
    let mut ei = 0;
    for p in points {
        match *p {
            SplitPoint::Vertex(v) => nodes.push(Node::Boundary(v)),
            SplitPoint::Edge(..) => {
                nodes.push(Node::Boundary(edge_ids[ei]));
                ei += 1;
            }
            SplitPoint::Face(fi, q) => nodes.push(Node::Face(fi, q)),
        }
    }
    let mut cut_edges: Vec<(u32, u32)> = vec![];
    let mut free_pts: HashSet<u32> = HashSet::new();
    let mut i = 0;
    while i < nodes.len() {
        match nodes[i] {
            Node::Boundary(a) => {
                // Two boundary points with no interior face point between them: a straight cut
                // across their shared face (the face point runs handle the bent segments).
                if let Some(Node::Boundary(b)) = nodes.get(i + 1).copied() {
                    let same_edge = matches!((edge_of.get(&a), edge_of.get(&b)), (Some(ea), Some(eb)) if ea == eb);
                    if a != b && !same_edge {
                        if let Some(fi) = (0..m.f.len()).find(|&fi| m.f[fi].contains(&a) && m.f[fi].contains(&b)) {
                            if split_face(&mut m, fi, a, b) {
                                cut_edges.push(epair(a, b));
                            }
                        }
                    }
                }
                i += 1;
            }
            Node::Face(fi, _) => {
                let start = i;
                let mut end = i + 1;
                while end < nodes.len() && matches!(nodes[end], Node::Face(f, _) if f == fi) {
                    end += 1;
                }
                let prev = if start > 0 {
                    match nodes[start - 1] {
                        Node::Boundary(v) => Some(v),
                        _ => None,
                    }
                } else {
                    None
                };
                let next = nodes.get(end).and_then(|n| match n {
                    Node::Boundary(v) => Some(*v),
                    _ => None,
                });
                if let (Some(a), Some(b)) = (prev, next) {
                    if fi < m.f.len() && a != b {
                        let face = m.f[fi].clone();
                        if let (Some(ia), Some(ib)) = (face.iter().position(|&v| v == a), face.iter().position(|&v| v == b)) {
                            if ia != ib {
                                let n = face.len();
                                let walk = |s: usize, e: usize| {
                                    let mut out = vec![s];
                                    let mut j = s;
                                    while j != e {
                                        j = (j + 1) % n;
                                        out.push(j);
                                    }
                                    out
                                };
                                let path: Vec<u32> = (start..end)
                                    .map(|k| match nodes[k] {
                                        Node::Face(_, p) => {
                                            m.v.push(p);
                                            let id = (m.v.len() - 1) as u32;
                                            free_pts.insert(id);
                                            id
                                        }
                                        _ => unreachable!(),
                                    })
                                    .collect();
                                let c1 = walk(ia, ib);
                                let c2 = walk(ib, ia);
                                let mut f1: Vec<u32> = c1.iter().map(|&k| face[k]).collect();
                                f1.extend(path.iter().rev().copied());
                                let mut f2: Vec<u32> = c2.iter().map(|&k| face[k]).collect();
                                f2.extend(path.iter().copied());
                                let mat = m.face_mat(fi).cloned();
                                m.f[fi] = f1;
                                if let Some(all) = &mut m.uv {
                                    if fi < all.len() {
                                        all[fi] = None;
                                    }
                                }
                                m.add_face(f2, None, mat);
                                let mut prev = a;
                                for &v in &path {
                                    cut_edges.push(epair(prev, v));
                                    prev = v;
                                }
                                cut_edges.push(epair(prev, b));
                            }
                        }
                    }
                }
                i = end;
            }
        }
    }
    let cut_edges = finish_cut_edges(&mut m, &cut_edges, opts, &free_pts);
    OpOut { mesh: m, select_edges: Some(cut_edges), ..Default::default() }
}

/// How `op_slice_plane_opts` handles the positive side of the slice plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// Split crossed faces and keep both sides.
    Split,
    /// Delete faces on the positive side.
    Delete,
    /// Disconnect and offset the positive-side faces as a separate shell.
    Extract,
}

/// Split every face crossed by the plane through `point` with normal `normal`. Crossing points
/// on edges become shared vertices and the plane intersection becomes shared cut edges.
pub fn op_slice_plane(pm: &PolyMesh, point: DVec3, normal: DVec3) -> OpOut {
    op_slice_plane_opts(pm, point, normal, SliceMode::Split, DVec3::ZERO, None)
}

/// Slice with delete/extract modes. `allowed[fi] == false` leaves that face unsliced and
/// untouched (used by Ignore Backfaces); split edges shared with allowed faces still receive
/// their crossing vertex so the sliced front face stays manifold.
pub fn op_slice_plane_opts(
    pm: &PolyMesh,
    point: DVec3,
    normal: DVec3,
    mode: SliceMode,
    extract_offset: DVec3,
    allowed: Option<&[bool]>,
) -> OpOut {
    let mut m = pm.clone();
    let n = normal.normalize_or_zero();
    if pm.f.is_empty() || pm.v.is_empty() || n.length_squared() < 0.5 {
        return OpOut { mesh: m, ..Default::default() };
    }
    let scale = pm.bbox().size().length().max(1e-9);
    let eps = scale * 1e-9;
    let dist: Vec<f64> = pm
        .v
        .iter()
        .map(|&p| {
            let d = (p - point).dot(n);
            if d.abs() <= eps {
                0.0
            } else {
                d
            }
        })
        .collect();
    if !dist.iter().any(|&d| d > 0.0) || !dist.iter().any(|&d| d < 0.0) {
        return OpOut { mesh: m, ..Default::default() };
    }
    let allowed_face = |fi: usize| allowed.map_or(true, |a| a.get(fi).copied().unwrap_or(false));
    let mut edge_pts: Vec<(u32, u32, f64)> = vec![];
    let mut face_cross: Vec<Vec<Option<(usize, f64)>>> = pm.f.iter().map(|f| vec![None; f.len()]).collect();
    for (fi, f) in pm.f.iter().enumerate() {
        if !allowed_face(fi) {
            continue;
        }
        let nf = f.len();
        for i in 0..nf {
            let (a, b) = (f[i], f[(i + 1) % nf]);
            let (da, db) = (dist[a as usize], dist[b as usize]);
            if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
                let t = (da / (da - db)).clamp(0.0, 1.0);
                face_cross[fi][i] = Some((edge_pts.len(), t));
                edge_pts.push((a, b, t));
            }
        }
    }
    let edge_ids = insert_edge_points(&mut m, pm, &edge_pts);
    let old_n = pm.f.len();
    let mut neg_idx: Vec<Option<usize>> = vec![None; old_n];
    for fi in 0..old_n {
        let f = &pm.f[fi];
        let nf = f.len();
        if !allowed_face(fi) || !f.iter().any(|&v| dist[v as usize] > 0.0) || !f.iter().any(|&v| dist[v as usize] < 0.0) {
            continue;
        }
        let fuv = pm.face_uv(fi);
        let mut ring: Vec<(u32, f64, Option<DVec2>)> = Vec::with_capacity(nf + 1);
        for i in 0..nf {
            let v = f[i];
            ring.push((v, dist[v as usize], fuv.map(|u| u[i])));
            if let Some((idx, t)) = face_cross[fi][i] {
                ring.push((edge_ids[idx], 0.0, fuv.map(|u| u[i].lerp(u[(i + 1) % nf], t))));
            }
        }
        let pos: Vec<_> = ring.iter().filter(|c| c.1 >= 0.0).cloned().collect();
        let neg: Vec<_> = ring.iter().filter(|c| c.1 <= 0.0).cloned().collect();
        if pos.len() < 3 || neg.len() < 3 {
            continue;
        }
        let mat = pm.face_mat(fi).cloned();
        let pos_ids: Vec<u32> = pos.iter().map(|c| c.0).collect();
        let neg_ids: Vec<u32> = neg.iter().map(|c| c.0).collect();
        let pos_uv: Option<Vec<DVec2>> = fuv.map(|_| pos.iter().map(|c| c.2.unwrap_or(DVec2::ZERO)).collect());
        let neg_uv: Option<Vec<DVec2>> = fuv.map(|_| neg.iter().map(|c| c.2.unwrap_or(DVec2::ZERO)).collect());
        m.f[fi] = pos_ids;
        if let Some(all) = &mut m.uv {
            if let Some(slot) = all.get_mut(fi) {
                *slot = pos_uv;
            }
        }
        let add_idx = m.f.len();
        m.add_face(neg_ids, neg_uv, mat);
        neg_idx[fi] = Some(add_idx);
    }
    match mode {
        SliceMode::Split => {}
        SliceMode::Delete => {
            let mut keep = vec![true; m.f.len()];
            for fi in 0..old_n {
                if let Some(ni) = neg_idx[fi] {
                    keep[fi] = false;
                    keep[ni] = true;
                } else if allowed_face(fi) {
                    let has_pos = pm.f[fi].iter().any(|&v| dist[v as usize] > 0.0);
                    let has_neg = pm.f[fi].iter().any(|&v| dist[v as usize] < 0.0);
                    if has_pos && !has_neg {
                        keep[fi] = false;
                    }
                }
            }
            m.retain_faces(&keep);
            m.compact();
        }
        SliceMode::Extract => {
            let mut pos_face = vec![false; m.f.len()];
            for fi in 0..old_n {
                if let Some(ni) = neg_idx[fi] {
                    pos_face[fi] = true;
                    pos_face[ni] = false;
                } else if allowed_face(fi) {
                    let has_pos = pm.f[fi].iter().any(|&v| dist[v as usize] > 0.0);
                    let has_neg = pm.f[fi].iter().any(|&v| dist[v as usize] < 0.0);
                    pos_face[fi] = has_pos && !has_neg;
                }
            }
            let old_v = m.v.len();
            let mut used_pos = vec![false; old_v];
            let mut used_other = vec![false; old_v];
            for (fi, f) in m.f.iter().enumerate() {
                for &v in f {
                    if pos_face[fi] {
                        used_pos[v as usize] = true;
                    } else {
                        used_other[v as usize] = true;
                    }
                }
            }
            let mut dup: Vec<Option<u32>> = vec![None; old_v];
            for i in 0..old_v {
                if used_pos[i] && used_other[i] {
                    let ni = m.v.len() as u32;
                    m.v.push(m.v[i] + extract_offset);
                    dup[i] = Some(ni);
                } else if used_pos[i] {
                    m.v[i] += extract_offset;
                }
            }
            for fi in 0..m.f.len() {
                if !pos_face[fi] {
                    continue;
                }
                for v in &mut m.f[fi] {
                    if let Some(d) = dup[*v as usize] {
                        *v = d;
                    }
                }
            }
        }
    }
    OpOut { mesh: m, ..Default::default() }
}

pub fn op_delete_faces(pm: &PolyMesh, faces: &[usize]) -> PolyMesh {
    let mut m = pm.clone();
    let del: HashSet<usize> = faces.iter().copied().collect();
    let keep: Vec<bool> = (0..m.f.len()).map(|i| !del.contains(&i)).collect();
    m.retain_faces(&keep);
    m.compact();
    m
}

/// Drop vertices from every face, keeping each face's per-corner UVs in step.
fn drop_face_verts(m: &mut PolyMesh, drop: &HashSet<u32>) {
    for fi in 0..m.f.len() {
        if !m.f[fi].iter().any(|v| drop.contains(v)) {
            continue;
        }
        let old_f = std::mem::take(&mut m.f[fi]);
        let old_uv = m.uv.as_mut().and_then(|u| u[fi].take());
        let mut nf = Vec::with_capacity(old_f.len());
        let mut nuv = old_uv.as_ref().map(|_| Vec::with_capacity(old_f.len()));
        for (k, &v) in old_f.iter().enumerate() {
            if drop.contains(&v) {
                continue;
            }
            nf.push(v);
            if let (Some(uv), Some(nuv)) = (old_uv.as_ref(), nuv.as_mut()) {
                if let Some(p) = uv.get(k) {
                    nuv.push(*p);
                }
            }
        }
        m.f[fi] = nf;
        if let (Some(u), Some(nuv)) = (m.uv.as_mut(), nuv) {
            u[fi] = Some(nuv);
        }
    }
}

/// Maya `polyDelVertex`: delete selected winged vertices (connected to exactly two edges) in
/// index order, skipping any whose removal would leave an adjacent face with fewer than three
/// vertices. Other vertices are left alone.
pub fn op_delete_vertices(pm: &PolyMesh, verts: &[u32]) -> PolyMesh {
    let mut m = pm.clone();
    let mut sel: Vec<u32> = verts.to_vec();
    sel.sort_unstable();
    sel.dedup();
    let mut dropped = false;
    for v in sel {
        let topo = m.topo();
        if topo.vert_edges.get(v as usize).map_or(true, |e| e.len() != 2) {
            continue;
        }
        if topo.vert_faces[v as usize].iter().any(|&fi| m.f[fi].len() <= 3) {
            continue;
        }
        let one: HashSet<u32> = std::iter::once(v).collect();
        drop_face_verts(&mut m, &one);
        dropped = true;
    }
    if dropped {
        m.clean_faces();
        m.compact();
    }
    m
}

/// Maya `polyDelEdge`: dissolve interior edges, merging the faces in each region connected through
/// selected edges into one face bounded by its outline. Border edges are ignored. A region with no
/// outline left (every edge of a closed shell selected) is removed. `clean_vertices` then removes
/// winged vertices (two edges) that were endpoints of deleted edges.
pub fn op_delete_edges(pm: &PolyMesh, edges: &[(u32, u32)], clean_vertices: bool) -> PolyMesh {
    let mut m = pm.clone();
    let topo = m.topo();
    let nf = m.f.len();
    let mut parent: Vec<usize> = (0..nf).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut touched: HashSet<u32> = HashSet::new();
    for &(a, b) in edges {
        let Some(e) = topo.edge(a, b) else { continue };
        let ef = &topo.edge_faces[e];
        if ef.len() != 2 {
            continue;
        }
        let (ra, rb) = (find(&mut parent, ef[0]), find(&mut parent, ef[1]));
        if ra != rb {
            parent[ra] = rb;
        }
        touched.insert(a);
        touched.insert(b);
    }
    if touched.is_empty() {
        return m;
    }
    let mut regions: HashMap<usize, Vec<usize>> = HashMap::new();
    for fi in 0..nf {
        let r = find(&mut parent, fi);
        regions.entry(r).or_default().push(fi);
    }
    let mut keep = vec![true; nf];
    let mut merged: Vec<(usize, Vec<u32>)> = vec![];
    for mut faces in regions.into_values() {
        if faces.len() < 2 {
            continue;
        }
        faces.sort_unstable();
        // Region outline: directed face edges with opposite pairs inside the region cancelled.
        let mut counts: BTreeMap<(u32, u32), (usize, usize)> = BTreeMap::new();
        for &fi in &faces {
            let f = &m.f[fi];
            for i in 0..f.len() {
                let (a, b) = epair(f[i], f[(i + 1) % f.len()]);
                let c = counts.entry((a, b)).or_default();
                if (f[i], f[(i + 1) % f.len()]) == (a, b) {
                    c.0 += 1;
                } else {
                    c.1 += 1;
                }
            }
        }
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&(lo, hi), &(fwd, rev)) in &counts {
            let cancel = fwd.min(rev);
            for _ in 0..(fwd - cancel) {
                next.entry(lo).or_default().push(hi);
            }
            for _ in 0..(rev - cancel) {
                next.entry(hi).or_default().push(lo);
            }
        }
        let mut loops: Vec<Vec<u32>> = vec![];
        let mut simple = true;
        loop {
            let Some(s) = next.iter().find(|(_, v)| !v.is_empty()).map(|(&k, _)| k) else { break };
            let mut cyc = vec![s];
            let mut cur = s;
            loop {
                let Some(vs) = next.get_mut(&cur) else { simple = false; break };
                let Some(nx) = vs.pop() else { simple = false; break };
                if nx == s {
                    break;
                }
                if cyc.contains(&nx) {
                    simple = false;
                    break;
                }
                cyc.push(nx);
                cur = nx;
            }
            if !simple || cyc.len() < 3 {
                simple = false;
                break;
            }
            loops.push(cyc);
            if loops.len() > 1 {
                simple = false;
                break;
            }
        }
        if !simple {
            // shortcut: annular edge rings (two boundary loops) stay unmerged; Maya emits a
            // pinched two-loop n-gon there, upgrade if such selections matter.
            continue;
        }
        if loops.is_empty() {
            for &fi in &faces {
                keep[fi] = false;
            }
        } else {
            let face = loops.pop().unwrap();
            merged.push((faces[0], face));
            for &fi in &faces[1..] {
                keep[fi] = false;
            }
        }
    }
    if merged.is_empty() && keep.iter().all(|&k| k) {
        return m;
    }
    for (fi, face) in merged {
        m.f[fi] = face;
        if let Some(uv) = &mut m.uv {
            uv[fi] = None;
        }
    }
    m.retain_faces(&keep);
    m.clean_faces();
    if clean_vertices && !touched.is_empty() {
        let topo = m.topo();
        let winged: HashSet<u32> = touched
            .into_iter()
            .filter(|&v| topo.vert_edges.get(v as usize).is_some_and(|e| e.len() == 2))
            .collect();
        if !winged.is_empty() {
            drop_face_verts(&mut m, &winged);
            m.clean_faces();
        }
    }
    m.compact();
    m
}

/// Weld vertices closer than `threshold` (only among `verts` if given).
pub fn op_merge_vertices(pm: &PolyMesh, verts: Option<&[u32]>, threshold: f64) -> PolyMesh {
    let mut m = pm.clone();
    let cand: Vec<u32> = match verts {
        Some(v) => v.to_vec(),
        None => (0..pm.v.len() as u32).collect(),
    };
    let mut map: Vec<u32> = (0..pm.v.len() as u32).collect();
    let cell = threshold.max(1e-9);
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    for &v in &cand {
        let p = pm.v[v as usize];
        let k = ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
        let mut found = None;
        'o: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(l) = grid.get(&(k.0 + dx, k.1 + dy, k.2 + dz)) {
                        for &w in l {
                            if pm.v[w as usize].distance(p) <= threshold {
                                found = Some(w);
                                break 'o;
                            }
                        }
                    }
                }
            }
        }
        match found {
            Some(w) => map[v as usize] = w,
            None => grid.entry(k).or_default().push(v),
        }
    }
    for f in &mut m.f {
        for i in f.iter_mut() {
            *i = map[*i as usize];
        }
    }
    m.clean_faces();
    m.compact();
    m
}

/// Collapse each group of vertices to its centre.
pub fn op_merge_to_center(pm: &PolyMesh, groups: &[Vec<u32>]) -> PolyMesh {
    let mut m = pm.clone();
    let mut map: Vec<u32> = (0..pm.v.len() as u32).collect();
    for g in groups {
        if g.is_empty() {
            continue;
        }
        let c = g.iter().map(|&v| pm.v[v as usize]).sum::<DVec3>() / g.len() as f64;
        m.v[g[0] as usize] = c;
        for &v in g {
            map[v as usize] = g[0];
        }
    }
    for f in &mut m.f {
        for i in f.iter_mut() {
            *i = map[*i as usize];
        }
    }
    m.clean_faces();
    m.compact();
    m
}

/// Catmull-Clark subdivision (`smooth`), or linear face splitting (`!smooth`, Add Divisions).
pub fn subdivide(pm: &PolyMesh, levels: u32, smooth: bool) -> PolyMesh {
    let mut m = pm.clone();
    for _ in 0..levels {
        m = subdivide_once(&m, smooth);
    }
    m
}

fn subdivide_once(pm: &PolyMesh, smooth: bool) -> PolyMesh {
    let topo = pm.topo();
    let nv = pm.v.len();
    let ne = topo.edges.len();
    let fpts: Vec<DVec3> = (0..pm.f.len()).map(|i| pm.face_center(i)).collect();
    let boundary_e: Vec<bool> = topo.edge_faces.iter().map(|f| f.len() != 2).collect();
    let epts: Vec<DVec3> = (0..ne)
        .map(|e| {
            let (a, b) = topo.edges[e];
            let mid = (pm.v[a as usize] + pm.v[b as usize]) * 0.5;
            if !smooth || boundary_e[e] {
                mid
            } else {
                let fs = &topo.edge_faces[e];
                (pm.v[a as usize] + pm.v[b as usize] + fpts[fs[0]] + fpts[fs[1]]) * 0.25
            }
        })
        .collect();
    let vpts: Vec<DVec3> = (0..nv)
        .map(|v| {
            let p = pm.v[v];
            if !smooth {
                return p;
            }
            let ve = &topo.vert_edges[v];
            let vf = &topo.vert_faces[v];
            if ve.is_empty() {
                return p;
            }
            let bes: Vec<usize> = ve.iter().copied().filter(|&e| boundary_e[e]).collect();
            if !bes.is_empty() {
                if bes.len() == 2 {
                    let o = |e: usize| {
                        let (a, b) = topo.edges[e];
                        pm.v[if a as usize == v { b } else { a } as usize]
                    };
                    return p * 0.75 + (o(bes[0]) + o(bes[1])) * 0.125;
                }
                return p;
            }
            let n = ve.len() as f64;
            let f_avg = vf.iter().map(|&f| fpts[f]).sum::<DVec3>() / vf.len() as f64;
            let e_avg = ve
                .iter()
                .map(|&e| {
                    let (a, b) = topo.edges[e];
                    (pm.v[a as usize] + pm.v[b as usize]) * 0.5
                })
                .sum::<DVec3>()
                / n;
            (f_avg + e_avg * 2.0 + p * (n - 3.0)) / n
        })
        .collect();
    let mut out = PolyMesh { v: vpts, soft_angle: pm.soft_angle, ..Default::default() };
    out.v.extend(epts.iter().copied());
    let fbase = out.v.len();
    out.v.extend(fpts.iter().copied());
    let has_uv = pm.uv.is_some();
    for (fi, face) in pm.f.iter().enumerate() {
        let n = face.len();
        let fc = (fbase + fi) as u32;
        let fuv = pm.face_uv(fi);
        let cuv = fuv.map(|u| u.iter().copied().sum::<DVec2>() / n as f64);
        let mat = pm.face_mat(fi).cloned();
        for i in 0..n {
            let v = face[i];
            let next = face[(i + 1) % n];
            let prev = face[(i + n - 1) % n];
            let e_next = (nv + topo.edge(v, next).unwrap()) as u32;
            let e_prev = (nv + topo.edge(prev, v).unwrap()) as u32;
            let uvs = match (fuv, cuv) {
                (Some(u), Some(c)) => Some(vec![u[i], (u[i] + u[(i + 1) % n]) * 0.5, c, (u[i] + u[(i + n - 1) % n]) * 0.5]),
                _ => None,
            };
            out.add_face(vec![v, e_next, fc, e_prev], if has_uv { uvs } else { None }, mat.clone());
        }
    }
    out
}

pub fn op_triangulate(pm: &PolyMesh, faces: Option<&[usize]>) -> PolyMesh {
    let sel: Option<HashSet<usize>> = faces.map(|f| f.iter().copied().collect());
    let mut out = PolyMesh { v: pm.v.clone(), soft_angle: pm.soft_angle, edge_hard: pm.edge_hard.clone(), ..Default::default() };
    for fi in 0..pm.f.len() {
        let f = &pm.f[fi];
        let uv = pm.face_uv(fi);
        let mat = pm.face_mat(fi).cloned();
        if sel.as_ref().is_some_and(|s| !s.contains(&fi)) || f.len() == 3 {
            out.add_face(f.clone(), uv.cloned(), mat);
            continue;
        }
        for t in pm.triangulate_face(fi) {
            out.add_face(vec![f[t[0]], f[t[1]], f[t[2]]], uv.map(|u| vec![u[t[0]], u[t[1]], u[t[2]]]), mat.clone());
        }
    }
    out
}

/// Merge pairs of adjacent triangles into quads where they are nearly coplanar.
pub fn op_quadrangulate(pm: &PolyMesh, angle: f64) -> PolyMesh {
    let topo = pm.topo();
    let cosl = (angle * crate::math::D2R).cos();
    let mut used = vec![false; pm.f.len()];
    let mut out = PolyMesh { v: pm.v.clone(), soft_angle: pm.soft_angle, ..Default::default() };
    for fi in 0..pm.f.len() {
        if used[fi] {
            continue;
        }
        let f = &pm.f[fi];
        if f.len() == 3 {
            let n1 = pm.face_normal(fi).normalize_or_zero();
            let mut best: Option<(usize, usize, f64)> = None;
            for i in 0..3 {
                let (a, b) = (f[i], f[(i + 1) % 3]);
                let e = topo.edge(a, b).unwrap();
                for &g in &topo.edge_faces[e] {
                    if g == fi || used[g] || pm.f[g].len() != 3 || pm.face_mat(g) != pm.face_mat(fi) {
                        continue;
                    }
                    let d = n1.dot(pm.face_normal(g).normalize_or_zero());
                    if d >= cosl && best.is_none_or(|b| d > b.2) {
                        best = Some((g, i, d));
                    }
                }
            }
            if let Some((g, i, _)) = best {
                let (a, b) = (f[i], f[(i + 1) % 3]);
                let c = f[(i + 2) % 3];
                let d = *pm.f[g].iter().find(|&&x| x != a && x != b).unwrap();
                used[fi] = true;
                used[g] = true;
                out.add_face(vec![a, d, b, c], None, pm.face_mat(fi).cloned());
                continue;
            }
        }
        used[fi] = true;
        out.add_face(f.clone(), pm.face_uv(fi).cloned(), pm.face_mat(fi).cloned());
    }
    out
}

pub fn op_reverse(pm: &PolyMesh, faces: Option<&[usize]>) -> PolyMesh {
    let mut m = pm.clone();
    let sel: Option<HashSet<usize>> = faces.map(|f| f.iter().copied().collect());
    for fi in 0..m.f.len() {
        if sel.as_ref().is_some_and(|s| !s.contains(&fi)) {
            continue;
        }
        m.f[fi].reverse();
        if let Some(Some(u)) = m.uv.as_mut().map(|u| &mut u[fi]) {
            u.reverse();
        }
    }
    m
}

pub fn op_poke(pm: &PolyMesh, faces: &[usize]) -> OpOut {
    let mut m = pm.clone();
    let set: HashSet<usize> = faces.iter().copied().collect();
    let mut keep = vec![true; pm.f.len()];
    let mut sel = vec![];
    for &fi in faces {
        if fi >= pm.f.len() {
            continue;
        }
        let f = pm.f[fi].clone();
        m.v.push(pm.face_center(fi));
        let c = (m.v.len() - 1) as u32;
        let uv = pm.face_uv(fi).cloned();
        let cuv = uv.as_ref().map(|u| u.iter().copied().sum::<DVec2>() / u.len() as f64);
        keep[fi] = false;
        for i in 0..f.len() {
            let j = (i + 1) % f.len();
            let tuv = match (&uv, cuv) {
                (Some(u), Some(c)) => Some(vec![u[i], u[j], c]),
                _ => None,
            };
            sel.push(m.add_face(vec![f[i], f[j], c], tuv, pm.face_mat(fi).cloned()));
        }
    }
    let _ = set;
    keep.resize(m.f.len(), true);
    // remap selection after retain
    let removed_before = |i: usize| keep[..i].iter().filter(|k| !**k).count();
    let sel: Vec<usize> = sel.iter().map(|&i| i - removed_before(i)).collect();
    m.retain_faces(&keep);
    OpOut { mesh: m, select_faces: Some(sel), ..Default::default() }
}

/// Fill boundary holes (all, or those touching `edges`).
pub fn op_fill_hole(pm: &PolyMesh, edges: Option<&[(u32, u32)]>) -> PolyMesh {
    let mut m = pm.clone();
    let want: Option<HashSet<(u32, u32)>> = edges.map(|e| e.iter().map(|&(a, b)| epair(a, b)).collect());
    for l in pm.boundary_loops() {
        if let Some(w) = &want {
            let n = l.len();
            if !(0..n).any(|i| w.contains(&epair(l[i], l[(i + 1) % n]))) {
                continue;
            }
        }
        m.add_face(l, None, None);
    }
    m
}

/// Mirror across a plane perpendicular to `axis` at `position`, optionally welding the seam.
pub fn op_mirror(pm: &PolyMesh, axis: usize, position: f64, merge: bool, threshold: f64) -> PolyMesh {
    let mut m = pm.clone();
    let base = pm.v.len() as u32;
    for p in &pm.v {
        let mut q = *p;
        q[axis] = 2.0 * position - q[axis];
        m.v.push(q);
    }
    for fi in 0..pm.f.len() {
        let mut f: Vec<u32> = pm.f[fi].iter().map(|&i| i + base).collect();
        f.reverse();
        let uv = pm.face_uv(fi).map(|u| {
            let mut u = u.clone();
            u.reverse();
            u
        });
        m.add_face(f, uv, pm.face_mat(fi).cloned());
    }
    if merge {
        let seam: Vec<u32> = (0..m.v.len() as u32).filter(|&i| (m.v[i as usize][axis] - position).abs() <= threshold.max(1e-6)).collect();
        m = op_merge_vertices(&m, Some(&seam), threshold.max(1e-6));
    }
    m
}

const BRIDGE_EDGE_ERR: &str = "Invalid selection : polyBridgeEdge requires equal number of border edges to be selected for source and target selection.";
const BRIDGE_JOINED_ERR: &str = "Invalid selection : the selected border edges are already joined by faces.";
const BRIDGE_FACE_ERR: &str = "Invalid selection : polyBridgeEdge requires two separate faces with the same number of vertices.";

/// Maya `polyBridgeEdge` options. Defaults match the command/node defaults.
#[derive(Clone, Debug)]
pub struct BridgeOpts {
    pub divisions: u32,
    pub bridge_offset: i32,
    pub start_vert1: i32,
    pub start_vert2: i32,
    pub smoothing_angle: f64,
    pub twist: f64,
    pub taper: f64,
    pub curve_type: u32,
    pub direction: u32,
    pub source_direction: u32,
    pub target_direction: u32,
    pub reverse: bool,
    pub input_curve: Option<Curve>,
    /// Taper ramp keys `(position 0..1, scale, interp)`; empty means constant 1.
    pub taper_curve: Vec<(f64, f64, u32)>,
}

impl Default for BridgeOpts {
    fn default() -> Self {
        BridgeOpts {
            divisions: 1,
            bridge_offset: 0,
            start_vert1: -1,
            start_vert2: -1,
            smoothing_angle: 30.0,
            twist: 0.0,
            taper: 1.0,
            curve_type: 0,
            direction: 0,
            source_direction: 0,
            target_direction: 0,
            reverse: false,
            input_curve: None,
            taper_curve: vec![],
        }
    }
}

struct BridgeEdgePlan {
    a: Vec<u32>,
    a_pos: Vec<usize>,
    b: Vec<u32>,
    b_pos: Vec<usize>,
}

/// Start a partial selected chain at the gap so cyclic loop indices follow the chain order.
fn order_loop_positions(loop_len: usize, mut pos: Vec<usize>) -> Vec<usize> {
    pos.sort_unstable();
    pos.dedup();
    let k = pos.len();
    if k == 0 || k == loop_len {
        return pos;
    }
    let (mut best_gap, mut start) = (0, 0);
    for i in 0..k {
        let cur = pos[i];
        let next = pos[(i + 1) % k];
        let gap = if next > cur { next - cur } else { loop_len - cur + next };
        if gap > best_gap {
            best_gap = gap;
            start = (i + 1) % k;
        }
    }
    (0..k).map(|j| pos[(start + j) % k]).collect()
}

/// Split the selected positions of one border loop into its runs of consecutive edges,
/// each in loop order. A run may wrap past the loop's first vertex.
fn split_loop_runs(loop_len: usize, pos: &[usize]) -> Vec<Vec<usize>> {
    let on: HashSet<usize> = pos.iter().copied().collect();
    pos.iter()
        .filter(|&&i| !on.contains(&((i + loop_len - 1) % loop_len)))
        .map(|&start| (0..loop_len).map(|k| (start + k) % loop_len).take_while(|i| on.contains(i)).collect())
        .collect()
}

fn bridge_edge_plan(pm: &PolyMesh, edges: &[(u32, u32)]) -> Result<BridgeEdgePlan, String> {
    if edges.is_empty() {
        return Err(BRIDGE_EDGE_ERR.into());
    }
    let topo = pm.topo();
    let sel: HashSet<(u32, u32)> = edges.iter().map(|&(a, b)| epair(a, b)).collect();
    for &(a, b) in &sel {
        let Some(e) = topo.edge(a, b) else { return Err(BRIDGE_EDGE_ERR.into()) };
        if topo.edge_faces[e].len() != 1 {
            return Err(BRIDGE_EDGE_ERR.into());
        }
    }
    let loops = pm.boundary_loops();
    let mut hits: Vec<(&Vec<u32>, Vec<usize>)> = loops
        .iter()
        .filter_map(|l| {
            let n = l.len();
            let p: Vec<usize> = (0..n).filter(|&i| sel.contains(&epair(l[i], l[(i + 1) % n]))).collect();
            (!p.is_empty()).then_some((l, p))
        })
        .collect();
    // `boundary_loops` can miss edges where borders touch at a vertex: never bridge only part of a selection.
    if hits.iter().map(|(_, p)| p.len()).sum::<usize>() != sel.len() {
        return Err(BRIDGE_EDGE_ERR.into());
    }
    // Two separate chains on the same border, e.g. the opposite sides of a gap or a hole.
    if let [(l, pos)] = hits.as_slice() {
        let mut runs = split_loop_runs(l.len(), pos);
        if runs.len() != 2 || runs[0].len() != runs[1].len() {
            return Err(BRIDGE_EDGE_ERR.into());
        }
        let mut b_pos = runs.remove(1);
        b_pos.reverse();
        let a_pos = runs.remove(0);
        // Chains the surface already joins (the two long sides of a strip) would only get its faces again.
        let at = |i: usize| l[i % l.len()];
        let faces_of = |a: u32, b: u32| topo.edge(a, b).map_or(&[][..], |e| &topo.edge_faces[e][..]);
        let joined = a_pos.iter().zip(&b_pos).any(|(&i, &j)| {
            faces_of(at(i), at(i + 1)) == faces_of(at(j), at(j + 1))
                || faces_of(at(i), at(j + 1)).len() > 1
                || faces_of(at(i + 1), at(j)).len() > 1
        });
        if joined {
            return Err(BRIDGE_JOINED_ERR.into());
        }
        return Ok(BridgeEdgePlan { a: l.to_vec(), a_pos, b: l.to_vec(), b_pos });
    }
    if hits.len() != 2 || hits[0].1.len() != hits[1].1.len() {
        return Err(BRIDGE_EDGE_ERR.into());
    }
    let (a, a_raw) = hits.remove(0);
    let (b, b_raw) = hits.remove(0);
    let a_pos = order_loop_positions(a.len(), a_raw);
    let mut b_pos = order_loop_positions(b.len(), b_raw);
    // Pair the target loop in reverse order so adjacent bridges share their connector edges.
    b_pos.reverse();
    Ok(BridgeEdgePlan { a: a.clone(), a_pos, b: b.clone(), b_pos })
}

/// Check a `polyBridgeEdge` edge selection without changing the mesh.
pub fn validate_bridge_edges(pm: &PolyMesh, edges: &[(u32, u32)]) -> Result<(), String> {
    bridge_edge_plan(pm, edges).map(|_| ())
}

/// Check a two-face `polyBridgeEdge` selection without changing the mesh.
pub fn validate_bridge_faces(pm: &PolyMesh, faces: &[usize]) -> Result<(), String> {
    match faces {
        &[a, b] if a < pm.f.len() && b < pm.f.len() && pm.f[a].len() == pm.f[b].len() && !pm.f[a].iter().any(|v| pm.f[b].contains(v)) => Ok(()),
        _ => Err(BRIDGE_FACE_ERR.into()),
    }
}

/// Source/target centers and forward normals for the implicit guide curve.
pub struct BridgeGuide {
    pub cs: DVec3,
    pub ct: DVec3,
    pub ns: DVec3,
    pub nt: DVec3,
}

/// Maya's whole-loop centre: per axis, the mean of the two smallest and two largest coordinates.
fn maya_loop_center(m: &PolyMesh, l: &[u32]) -> DVec3 {
    if l.is_empty() {
        return DVec3::ZERO;
    }
    let mut c = DVec3::ZERO;
    for axis in 0..3 {
        let mut v: Vec<f64> = l.iter().map(|&i| m.v[i as usize][axis]).collect();
        v.sort_by(f64::total_cmp);
        let n = v.len();
        c[axis] = (v[0] + v[1] + v[n - 2] + v[n - 1]) * 0.25;
    }
    c
}

/// Selected edge-midpoint average for partial chains, Maya's loop centre for a whole loop.
fn selected_center(m: &PolyMesh, loops: &[u32], pos: &[usize]) -> DVec3 {
    let n = loops.len();
    if pos.len() == n {
        return maya_loop_center(m, loops);
    }
    if pos.is_empty() {
        return loop_centroid(m, loops);
    }
    let mut acc = DVec3::ZERO;
    for &p in pos {
        acc += m.v[loops[p] as usize] + m.v[loops[(p + 1) % n] as usize];
    }
    acc / (2 * pos.len()) as f64
}

/// Average of each selected border edge's in-surface direction away from its adjacent face.
/// Zero for a whole closed loop, where the caller falls back to the loop area normal.
fn chain_outward_dir(m: &PolyMesh, loops: &[u32], pos: &[usize]) -> DVec3 {
    let topo = m.topo();
    let n = loops.len();
    let mut acc = DVec3::ZERO;
    for &p in pos {
        let a = loops[p];
        let b = loops[(p + 1) % n];
        let Some(ei) = topo.edge(a, b) else { continue };
        let Some(&fi) = topo.edge_faces[ei].first() else { continue };
        let f = &m.f[fi];
        if f.is_empty() {
            continue;
        }
        let fc = f.iter().fold(DVec3::ZERO, |s, &v| s + m.v[v as usize]) / f.len() as f64;
        let t = (m.v[b as usize] - m.v[a as usize]).normalize_or_zero();
        let mut w = (m.v[a as usize] + m.v[b as usize]) * 0.5 - fc;
        w -= t * w.dot(t);
        acc += w.normalize_or_zero();
    }
    acc
}

/// Oriented control normal for one side of the implicit Blend path: whole loops use the loop area normal,
/// partial chains leave the surface across their selected edges (Maya's implied-curve direction).
fn bridge_side_normal(m: &PolyMesh, loops: &[u32], pos: &[usize], chord: DVec3, fallback: DVec3, target: bool) -> DVec3 {
    let full = pos.len() == loops.len();
    let d = if full { DVec3::ZERO } else { chain_outward_dir(m, loops, pos) };
    let mut n = if d.length_squared() > 1e-18 { d } else { loop_area_vec(m, loops, loop_centroid(m, loops)) };
    n = n.normalize_or_zero();
    if n.length_squared() < 0.5 {
        n = fallback.normalize_or_zero();
    }
    if n.length_squared() < 0.5 {
        n = DVec3::X;
    }
    if !target || full {
        if chord.length_squared() > 1e-12 {
            if n.dot(chord) < 0.0 {
                n = -n;
            }
        } else if n.dot(fallback) < 0.0 {
            n = -n;
        }
    } else {
        // Partial target: extend toward the source, keeping the outward direction on a tie.
        let tol = 1e-9 * chord.length().max(1e-12);
        if n.dot(-chord) < -tol {
            n = -n;
        }
        n = -n;
    }
    n
}

/// Centres and oriented control normals for edge-chained bridges (guide curve and partial bridges share this).
fn bridge_edge_frames(m: &PolyMesh, a: &[u32], a_pos: &[usize], b: &[u32], b_pos: &[usize]) -> (DVec3, DVec3, DVec3, DVec3) {
    let cs = selected_center(m, a, a_pos);
    let ct = selected_center(m, b, b_pos);
    let chord = ct - cs;
    let ns = bridge_side_normal(m, a, a_pos, chord, DVec3::X, false);
    let nt = bridge_side_normal(m, b, b_pos, chord, ns, true);
    (cs, ct, ns, nt)
}

/// Centers and forward normals of the chosen source/target loops.
pub fn bridge_guide(pm: &PolyMesh, faces: Option<&[usize]>, edges: Option<&[(u32, u32)]>) -> Option<BridgeGuide> {
    if let Some(fs) = faces.filter(|f| f.len() == 2) {
        let center = |fi: usize| {
            let f = &pm.f[fi];
            if f.is_empty() {
                DVec3::ZERO
            } else {
                f.iter().fold(DVec3::ZERO, |acc, &v| acc + pm.v[v as usize]) / f.len() as f64
            }
        };
        let (cs, ct) = (center(fs[0]), center(fs[1]));
        let chord = ct - cs;
        let ns = loop_normal_from_vec(pm.face_normal(fs[0]), chord, DVec3::X);
        let nt = loop_normal_from_vec(pm.face_normal(fs[1]), chord, ns);
        return Some(BridgeGuide { cs, ct, ns, nt });
    }
    let plan = bridge_edge_plan(pm, edges?).ok()?;
    let (cs, ct, ns, nt) = bridge_edge_frames(pm, &plan.a, &plan.a_pos, &plan.b, &plan.b_pos);
    Some(BridgeGuide { cs, ct, ns, nt })
}

/// Maya's implicit degree-5 Bezier guide curve for Smooth (+ Curve) bridges.
/// The control polygon leaves each loop along its forward normal at quarter-chord steps.
pub fn bridge_implicit_curve(cs: DVec3, ct: DVec3, ns: DVec3, nt: DVec3) -> Curve {
    let c = bridge_controls(cs, ct, ns, nt);
    Curve::new(c.to_vec(), 5, "open", "cv")
}

/// Round twist steps to the nearest loop step, resolving exact halves to even like Maya.
fn bridge_round_steps(x: f64) -> i32 {
    let r = x.round();
    if (x - r).abs() == 0.5 {
        (2.0 * (x / 2.0).round()) as i32
    } else {
        r as i32
    }
}

fn loop_centroid(m: &PolyMesh, l: &[u32]) -> DVec3 {
    if l.is_empty() {
        return DVec3::ZERO;
    }
    l.iter().fold(DVec3::ZERO, |acc, &v| acc + m.v[v as usize]) / l.len() as f64
}

fn loop_area_vec(m: &PolyMesh, l: &[u32], center: DVec3) -> DVec3 {
    if l.is_empty() {
        return DVec3::ZERO;
    }
    (0..l.len()).fold(DVec3::ZERO, |acc, i| {
        let p0 = m.v[l[i] as usize] - center;
        let p1 = m.v[l[(i + 1) % l.len()] as usize] - center;
        acc + p0.cross(p1)
    })
}

/// Axis for twist/offset: source-to-target centroid line, or loop normal when loops are concentric/coplanar.
fn bridge_axis(m: &PolyMesh, a: &[u32], ca: DVec3, cb: DVec3) -> DVec3 {
    let axis = (cb - ca).normalize_or_zero();
    if axis.length_squared() > 0.5 {
        axis
    } else {
        loop_area_vec(m, a, ca).normalize_or_zero()
    }
}

fn rotate_about_axis(v: DVec3, axis: DVec3, angle: f64) -> DVec3 {
    if axis.length_squared() < 1e-12 || angle == 0.0 {
        return v;
    }
    let (sin, cos) = angle.sin_cos();
    v * cos + axis.cross(v) * sin + axis * axis.dot(v) * (1.0 - cos)
}

fn loop_normal_from_vec(n: DVec3, chord: DVec3, fallback: DVec3) -> DVec3 {
    let mut n = n.normalize_or_zero();
    if n.length_squared() < 0.5 {
        n = fallback.normalize_or_zero();
    }
    if n.length_squared() < 0.5 {
        n = DVec3::X;
    }
    if chord.length_squared() > 1e-12 {
        if n.dot(chord) < 0.0 {
            n = -n;
        }
    } else if n.dot(fallback) < 0.0 {
        n = -n;
    }
    n
}

fn bezier5(controls: &[DVec3; 6], u: f64) -> DVec3 {
    let v = 1.0 - u;
    let b = [v.powi(5), 5.0 * u * v.powi(4), 10.0 * u * u * v.powi(3), 10.0 * u.powi(3) * v * v, 5.0 * u.powi(4) * v, u.powi(5)];
    controls.iter().zip(b).fold(DVec3::ZERO, |acc, (p, w)| acc + *p * w)
}

fn bridge_controls(cs: DVec3, ct: DVec3, n_start: DVec3, n_end: DVec3) -> [DVec3; 6] {
    let d = cs.distance(ct);
    [cs, cs + n_start * (d * 0.25), cs + n_start * (d * 0.5), ct - n_end * (d * 0.5), ct - n_end * (d * 0.25), ct]
}

fn bridge_ramp_value(keys: &[(f64, f64, u32)], t: f64) -> f64 {
    let mut ks: Vec<(f64, f64, u32)> = keys.iter().copied().filter(|k| k.0.is_finite() && k.1.is_finite()).collect();
    if ks.is_empty() {
        return 1.0;
    }
    ks.sort_by(|a, b| a.0.total_cmp(&b.0));
    if ks.len() == 1 || t <= ks[0].0 {
        return ks[0].1;
    }
    if t >= ks[ks.len() - 1].0 {
        return ks[ks.len() - 1].1;
    }
    for i in 0..ks.len() - 1 {
        let (p0, v0, interp) = ks[i];
        let (p1, v1, _) = ks[i + 1];
        if t >= p0 && t <= p1 {
            let f = ((t - p0) / (p1 - p0).max(1e-12)).clamp(0.0, 1.0);
            return match interp {
                0 => v0,
                2 => {
                    let s = f * f * (3.0 - 2.0 * f);
                    v0 + (v1 - v0) * s
                }
                3 => {
                    let prev = if i > 0 { ks[i - 1].1 } else { v0 };
                    let next = if i + 2 < ks.len() { ks[i + 2].1 } else { v1 };
                    let (m0, m1) = (0.5 * (v1 - prev), 0.5 * (next - v0));
                    let f2 = f * f;
                    let f3 = f2 * f;
                    (2.0 * f3 - 3.0 * f2 + 1.0) * v0 + (f3 - 2.0 * f2 + f) * m0 + (-2.0 * f3 + 3.0 * f2) * v1 + (f3 - f2) * m1
                }
                _ => v0 + (v1 - v0) * f,
            };
        }
    }
    ks[ks.len() - 1].1
}

/// Maya 2020 taper scales the source and target copies separately: `(sa, sb)` for row `i` of `k = divisions + 1`.
fn bridge_taper_sides(k: usize, i: usize, t: f64) -> (f64, f64) {
    let m = k / 2;
    if m == 0 {
        return (1.0, 1.0);
    }
    let (j, swap) = if i > m { (k - i, true) } else { (i, false) };
    let sa = (m as f64 - j as f64 + j as f64 * t) / m as f64;
    let den = (m - j + 1) as f64 + (j - 1) as f64 * t;
    let sb = if k % 2 == 0 {
        t * (1.0 + (m as f64 - 1.0) * t) / den
    } else {
        m as f64 * t * t / den
    };
    if swap { (sb, sa) } else { (sa, sb) }
}

/// Shared path and shape for one bridge (linear, Blend or explicit curve).
struct BridgeGeom {
    cs: DVec3,
    ct: DVec3,
    ns: DVec3,
    nt: DVec3,
    axis: DVec3,
    curve: Option<Curve>,
    controls: Option<[DVec3; 6]>,
}

impl BridgeGeom {
    /// `ns` / `nt` are already oriented into the gap (see `bridge_edge_frames` / `loop_normal_from_vec`).
    fn new(cs: DVec3, ct: DVec3, ns: DVec3, nt: DVec3, opts: &BridgeOpts) -> Self {
        let chord = ct - cs;
        let axis = if chord.length_squared() > 1e-12 { chord.normalize() } else { ns };
        let curve = (opts.curve_type == 2).then(|| opts.input_curve.clone()).flatten();
        let controls = if opts.curve_type != 0 && curve.is_none() { Some(bridge_controls(cs, ct, ns, nt)) } else { None };
        BridgeGeom { cs, ct, ns, nt, axis, curve, controls }
    }

    /// Row centre at path parameter `u`: the implicit Blend Bezier or the input curve itself.
    fn center_at(&self, u: f64) -> DVec3 {
        if let Some(c) = &self.curve {
            c.point_tangent(u).0
        } else if let Some(c) = &self.controls {
            bezier5(c, u)
        } else {
            self.cs.lerp(self.ct, u)
        }
    }

    fn point(&self, s: DVec3, t: DVec3, i: usize, steps: usize, opts: &BridgeOpts) -> DVec3 {
        let u = i as f64 / steps as f64;
        if opts.curve_type == 0 {
            return s.lerp(t, u);
        }
        let taper = opts.taper.max(0.0);
        let ramp = bridge_ramp_value(&opts.taper_curve, u);
        let bent = opts.direction == 1 && (opts.source_direction == 1 || opts.target_direction == 1);
        let spin = if opts.reverse { -1.0 } else { 1.0 };
        if bent {
            let dir_s = if opts.source_direction == 1 { -1.0 } else { 1.0 };
            let dir_t = if opts.target_direction == 1 { -1.0 } else { 1.0 };
            let half = spin * opts.twist.to_radians() * 0.5;
            let u2 = u * u;
            let h01 = 3.0 * u2 - 2.0 * u2 * u;
            let prof = h01 + 1.4 * u * (1.0 - u) * ((1.0 - u) * dir_s - u * dir_t);
            let center = self.cs.lerp(self.ct, prof);
            let rs = rotate_about_axis(s - self.cs, self.axis, half);
            let rt = rotate_about_axis(t - self.ct, self.axis, -half);
            return center + (rs * (1.0 - h01) + rt * h01) * (taper * ramp);
        }
        // Maya Blend / Curve path: rotate the source and target copies onto the neighbouring row tangents,
        // twist each about its tangent, then blend; taper scales the two copies separately.
        let step = 1.0 / steps as f64;
        let center = self.center_at(u);
        let prev = self.center_at((u - step).max(0.0));
        let next = self.center_at((u + step).min(1.0));
        let fallback = if self.axis.length_squared() > 0.5 { self.axis } else { self.ns };
        let inc = (center - prev).normalize_or(fallback);
        let out = (next - center).normalize_or(fallback);
        let ra = DQuat::from_rotation_arc(self.ns, inc);
        let rb = DQuat::from_rotation_arc(self.nt, out);
        let twist = spin * opts.twist.to_radians();
        let c0 = self.center_at(0.0);
        let c1 = self.center_at(1.0);
        let a = rotate_about_axis(ra * (s - c0), inc, twist * u);
        let b = rotate_about_axis(rb * (t - c1), out, -twist * (1.0 - u));
        let (sa, sb) = bridge_taper_sides(steps, i, taper);
        center + (a * ((1.0 - u) * sa) + b * (u * sb)) * ramp
    }
}

/// Pick the closest cyclic alignment of the two loops (either winding), then apply startVert/twist/offset.
fn bridge_pair_loop(m: &PolyMesh, la: &[u32], lb: &[u32], opts: &BridgeOpts) -> (Vec<u32>, Vec<u32>) {
    let n = la.len();
    if n == 0 {
        return (la.to_vec(), lb.to_vec());
    }
    // The target runs against the source, so the new faces wind like their neighbours on both sides.
    // Only loops that look the same way along the bridge (one side's normals are flipped) may run
    // alongside instead, where reversing would cross the tube.
    let (ca, cb) = (loop_centroid(m, la), loop_centroid(m, lb));
    let along = (cb - ca).normalize_or_zero();
    let facing = |l: &[u32], c: DVec3| loop_area_vec(m, l, c).normalize_or_zero().dot(along);
    let (fa, fb) = (facing(la, ca), facing(lb, cb));
    let same_way = fa * fb > 0.0 && fa.abs().min(fb.abs()) > 0.5;
    let mut best = (f64::INFINITY, 0usize, true);
    for &rev in if same_way { &[true, false][..] } else { &[true][..] } {
        let base: Vec<u32> = if rev { lb.iter().rev().copied().collect() } else { lb.to_vec() };
        for s in 0..n {
            let d: f64 = (0..n)
                .map(|i| m.v[la[i] as usize].distance(m.v[base[(i + s) % n] as usize]))
                .sum();
            if d < best.0 {
                best = (d, s, rev);
            }
        }
    }
    let base: Vec<u32> = if best.2 { lb.iter().rev().copied().collect() } else { lb.to_vec() };
    let mut a = la.to_vec();
    let mut b: Vec<u32> = (0..n).map(|i| base[(i + best.1) % n]).collect();
    if opts.start_vert1 >= 0 && opts.start_vert2 >= 0 {
        let ia = a.iter().position(|&v| v as i32 == opts.start_vert1);
        let ib = b.iter().position(|&v| v as i32 == opts.start_vert2);
        if let (Some(ia), Some(ib)) = (ia, ib) {
            a.rotate_left(ia);
            b.rotate_left(ib);
        }
    }
    if n > 1 {
        let twist_steps = bridge_round_steps(opts.twist * n as f64 * opts.divisions as f64 / 360.0);
        let mut signed_ccw = twist_steps + opts.bridge_offset;
        if opts.reverse {
            signed_ccw = -signed_ccw;
        }
        if signed_ccw != 0 {
            let ca = loop_centroid(m, &a);
            let cb = loop_centroid(m, &b);
            let axis = bridge_axis(m, &a, ca, cb);
            if axis.length_squared() > 0.5 {
                let area = loop_area_vec(m, &b, cb);
                let delta = if area.dot(axis) >= 0.0 { signed_ccw } else { -signed_ccw };
                let n_i32 = n as i32;
                b = (0..n).map(|i| b[(i as i32 + delta).rem_euclid(n_i32) as usize]).collect();
            }
        }
    }
    (a, b)
}

fn bridge_new_edges(m: &PolyMesh, old_edges: &HashSet<u64>) -> Vec<(u32, u32)> {
    m.topo().edges.into_iter().filter(|e| !old_edges.contains(&ekey(e.0, e.1))).collect()
}

fn bridge_loop_faces(m: &mut PolyMesh, a: &[u32], b: &[u32], opts: &BridgeOpts) {
    let n = a.len();
    let steps = opts.divisions as usize + 1;
    let cs = maya_loop_center(m, a);
    let ct = maya_loop_center(m, b);
    let chord = ct - cs;
    let ns = loop_normal_from_vec(loop_area_vec(m, a, cs), chord, DVec3::X);
    let nt = loop_normal_from_vec(loop_area_vec(m, b, ct), chord, ns);
    let geom = BridgeGeom::new(cs, ct, ns, nt, opts);
    let mut rows: Vec<Vec<u32>> = vec![a.to_vec()];
    for d in 1..steps {
        let mut row = Vec::with_capacity(n);
        for i in 0..n {
            let p = geom.point(m.v[a[i] as usize], m.v[b[i] as usize], d, steps, opts);
            m.v.push(p);
            row.push((m.v.len() - 1) as u32);
        }
        rows.push(row);
    }
    rows.push(b.to_vec());
    for r in 0..rows.len() - 1 {
        for i in 0..n {
            let j = (i + 1) % n;
            // `a` runs like the face that would close it (a removed face, or the cap of a border loop),
            // so side faces follow it to wind like the faces around them.
            m.add_face(vec![rows[r][i], rows[r][j], rows[r + 1][j], rows[r + 1][i]], None, None);
        }
    }
}

fn bridge_full(m: &mut PolyMesh, la: &[u32], lb: &[u32], opts: &BridgeOpts) {
    if la.len() != lb.len() || la.is_empty() {
        return;
    }
    let old_edges: HashSet<u64> = m.topo().edges.iter().map(|&(x, y)| ekey(x, y)).collect();
    let (a, b) = bridge_pair_loop(m, la, lb, opts);
    bridge_loop_faces(m, &a, &b, opts);
    let new_edges = bridge_new_edges(m, &old_edges);
    apply_edge_smoothing(m, opts.smoothing_angle, &new_edges);
}

fn bridge_layer_vert(
    m: &mut PolyMesh,
    cache: &mut HashMap<(u32, u32, usize), u32>,
    geom: &BridgeGeom,
    a: u32,
    b: u32,
    layer: usize,
    steps: usize,
    opts: &BridgeOpts,
) -> u32 {
    if layer == 0 {
        return a;
    }
    if layer == steps {
        return b;
    }
    if let Some(&v) = cache.get(&(a, b, layer)) {
        return v;
    }
    let p = geom.point(m.v[a as usize], m.v[b as usize], layer, steps, opts);
    m.v.push(p);
    let v = (m.v.len() - 1) as u32;
    cache.insert((a, b, layer), v);
    v
}

/// Bridge two partial chains of selected border edges with quads.
fn bridge_partial(m: &mut PolyMesh, plan: &BridgeEdgePlan, opts: &BridgeOpts) {
    let (na, nb) = (plan.a.len(), plan.b.len());
    if na == 0 || nb == 0 || plan.a_pos.len() != plan.b_pos.len() {
        return;
    }
    let old_edges: HashSet<u64> = m.topo().edges.iter().map(|&(x, y)| ekey(x, y)).collect();
    let (cs, ct, ns, nt) = bridge_edge_frames(m, &plan.a, &plan.a_pos, &plan.b, &plan.b_pos);
    let mut b_pos = plan.b_pos.clone();
    let mlen = b_pos.len();
    if mlen > 1 {
        let twist_steps = bridge_round_steps(opts.twist * mlen as f64 * opts.divisions as f64 / 360.0);
        let mut shift = twist_steps + opts.bridge_offset;
        if opts.reverse {
            shift = -shift;
        }
        if shift != 0 {
            let old = b_pos.clone();
            let d = shift.rem_euclid(mlen as i32) as usize;
            for (i, slot) in b_pos.iter_mut().enumerate() {
                *slot = old[(i + d) % mlen];
            }
        }
    }
    let geom = BridgeGeom::new(cs, ct, ns, nt, opts);
    let steps = opts.divisions as usize + 1;
    let mut cache: HashMap<(u32, u32, usize), u32> = HashMap::new();
    for t in 0..plan.a_pos.len() {
        let pa = plan.a_pos[t];
        let pb = b_pos[t];
        let (a0, a1) = (plan.a[pa], plan.a[(pa + 1) % na]);
        let (b0, b1) = (plan.b[(pb + 1) % nb], plan.b[pb]);
        for l in 0..steps {
            let v0l = bridge_layer_vert(m, &mut cache, &geom, a0, b0, l, steps, opts);
            let v1l = bridge_layer_vert(m, &mut cache, &geom, a1, b1, l, steps, opts);
            let v0n = bridge_layer_vert(m, &mut cache, &geom, a0, b0, l + 1, steps, opts);
            let v1n = bridge_layer_vert(m, &mut cache, &geom, a1, b1, l + 1, steps, opts);
            m.add_face(vec![v0l, v1l, v1n, v0n], None, None);
        }
    }
    let new_edges = bridge_new_edges(m, &old_edges);
    apply_edge_smoothing(m, opts.smoothing_angle, &new_edges);
}

/// Bridge two border edge chains (or two faces) with quads using Maya-compatible options.
pub fn op_bridge_opts(pm: &PolyMesh, faces: Option<&[usize]>, edges: Option<&[(u32, u32)]>, opts: &BridgeOpts) -> PolyMesh {
    let mut m = pm.clone();
    if let Some(fs) = faces.filter(|f| f.len() == 2) {
        // Checked before the faces are removed, so a re-evaluated bridge can't leave holes.
        if validate_bridge_faces(pm, fs).is_err() {
            return m;
        }
        let a = pm.f[fs[0]].clone();
        let b = pm.f[fs[1]].clone();
        m = op_delete_faces_keep_verts(&m, fs);
        bridge_full(&mut m, &a, &b, opts);
        return m;
    }
    let Some(es) = edges else { return m };
    let Ok(plan) = bridge_edge_plan(pm, es) else { return m };
    if plan.a_pos.len() == plan.a.len() && plan.b_pos.len() == plan.b.len() {
        bridge_full(&mut m, &plan.a, &plan.b, opts);
    } else {
        bridge_partial(&mut m, &plan, opts);
    }
    m
}

/// Bridge two border edge chains (or two faces) with quads.
pub fn op_bridge(pm: &PolyMesh, faces: Option<&[usize]>, edges: Option<&[(u32, u32)]>, divisions: u32) -> PolyMesh {
    let opts = BridgeOpts { divisions, ..BridgeOpts::default() };
    op_bridge_opts(pm, faces, edges, &opts)
}

fn op_delete_faces_keep_verts(pm: &PolyMesh, faces: &[usize]) -> PolyMesh {
    let mut m = pm.clone();
    let del: HashSet<usize> = faces.iter().copied().collect();
    let keep: Vec<bool> = (0..m.f.len()).map(|i| !del.contains(&i)).collect();
    m.retain_faces(&keep);
    m
}

/// Soften/harden edges: set explicit hardness from an angle threshold.
pub fn op_soft_edge(pm: &PolyMesh, angle: f64, edges: Option<&[(u32, u32)]>) -> PolyMesh {
    let mut m = pm.clone();
    match edges {
        None => {
            m.soft_angle = angle;
            m.edge_hard = None;
        }
        Some(es) => {
            let topo = pm.topo();
            let cosl = (angle * crate::math::D2R).cos();
            let eh = m.edge_hard.get_or_insert_with(BTreeMap::new);
            for &(a, b) in es {
                let Some(e) = topo.edge(a, b) else { continue };
                let fs = &topo.edge_faces[e];
                let hard = if fs.len() == 2 {
                    pm.face_normal(fs[0]).normalize_or_zero().dot(pm.face_normal(fs[1]).normalize_or_zero()) < cosl
                } else {
                    true
                };
                eh.insert(ekey(a, b).to_string(), hard);
            }
        }
    }
    m
}

pub fn op_extract_faces(pm: &PolyMesh, faces: &[usize]) -> (PolyMesh, PolyMesh) {
    let set: HashSet<usize> = faces.iter().copied().collect();
    let keep: Vec<bool> = (0..pm.f.len()).map(|i| !set.contains(&i)).collect();
    let take: Vec<bool> = keep.iter().map(|k| !k).collect();
    let mut a = pm.clone();
    a.retain_faces(&keep);
    a.compact();
    let mut b = pm.clone();
    b.retain_faces(&take);
    b.compact();
    (a, b)
}

/// Combine meshes (already transformed into a common space).
pub fn combine_meshes(list: &[(PolyMesh, Option<String>)]) -> PolyMesh {
    let mut out = PolyMesh { soft_angle: list.first().map(|l| l.0.soft_angle).unwrap_or(60.0), ..Default::default() };
    let any_uv = list.iter().any(|l| l.0.uv.is_some());
    let mats: HashSet<Option<String>> = list.iter().map(|l| l.1.clone()).collect();
    let per_face_mat = mats.len() > 1 || list.iter().any(|l| l.0.fm.is_some());
    for (pm, mat) in list {
        let base = out.v.len() as u32;
        out.v.extend(pm.v.iter().copied());
        for fi in 0..pm.f.len() {
            let f = pm.f[fi].iter().map(|&i| i + base).collect();
            let uv = if any_uv { pm.face_uv(fi).cloned() } else { None };
            let m = if per_face_mat { pm.face_mat(fi).cloned().or(mat.clone()) } else { None };
            out.add_face(f, uv, m);
        }
    }
    out
}

/// UV projection: "planar" | "cylindrical" | "spherical" | "automatic".
pub fn op_project_uv(pm: &PolyMesh, mode: &str, axis: usize, faces: Option<&[usize]>) -> PolyMesh {
    let mut m = pm.clone();
    let bb = pm.bbox();
    let c = bb.center();
    let size = bb.size().max(DVec3::splat(1e-9));
    let sel: Option<HashSet<usize>> = faces.map(|f| f.iter().copied().collect());
    let n = m.f.len();
    let uv = m.uv.get_or_insert_with(|| vec![None; n]);
    uv.resize(n, None);
    let (ua, va) = match axis {
        0 => (2, 1),
        2 => (0, 1),
        _ => (0, 2),
    };
    for fi in 0..n {
        if sel.as_ref().is_some_and(|s| !s.contains(&fi)) {
            continue;
        }
        let fnrm = pm.face_normal(fi).normalize_or_zero();
        let corner: Vec<DVec2> = pm.f[fi]
            .iter()
            .map(|&vi| {
                let p = pm.v[vi as usize] - c;
                match mode {
                    "cylindrical" => {
                        let a = p.x.atan2(p.z);
                        DVec2::new(a / std::f64::consts::TAU + 0.5, p.y / size.y + 0.5)
                    }
                    "spherical" => {
                        let d = p.normalize_or_zero();
                        DVec2::new(d.x.atan2(d.z) / std::f64::consts::TAU + 0.5, d.y.clamp(-1.0, 1.0).asin() / std::f64::consts::PI + 0.5)
                    }
                    "automatic" => {
                        let ax = fnrm.abs();
                        let (a, b) = if ax.x >= ax.y && ax.x >= ax.z {
                            (2, 1)
                        } else if ax.y >= ax.z {
                            (0, 2)
                        } else {
                            (0, 1)
                        };
                        DVec2::new(p[a] / size.max_element() + 0.5, p[b] / size.max_element() + 0.5)
                    }
                    _ => DVec2::new(p[ua] / size[ua] + 0.5, p[va] / size[va] + 0.5),
                }
            })
            .collect();
        uv[fi] = Some(corner);
    }
    m
}

/// Planar polygon from points (Create Polygon tool).
pub fn polygon_from_points(pts: &[DVec3]) -> PolyMesh {
    let mut m = PolyMesh::new(pts.to_vec(), vec![(0..pts.len() as u32).collect()]);
    if m.face_normal(0).y < 0.0 {
        m.f[0].reverse();
    }
    m
}

#[cfg(test)]
mod chamfer_split_tests {
    use super::*;
    use crate::primitives;

    fn cube() -> PolyMesh {
        primitives::generate("polyCube", &crate::params::Params::new()).unwrap()
    }

    #[test]
    fn chamfer_corner_makes_a_triangle() {
        let pm = cube();
        let r = op_chamfer_vertex(&pm, &[0], 0.25);
        // a corner of three quads: 3 new verts replace 1, one triangle added
        assert_eq!(r.mesh.v.len(), pm.v.len() + 2);
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1);
        let tri = r.select_faces.unwrap()[0];
        assert_eq!(r.mesh.f[tri].len(), 3);
        assert!(r.mesh.boundary_loops().is_empty(), "still closed");
    }

    #[test]
    fn connect_two_edge_midpoints_splits_a_quad() {
        let pm = cube();
        let f = pm.f[0].clone();
        let r = op_split(&pm, &[SplitPoint::Edge(f[0], f[1], 0.5), SplitPoint::Edge(f[2], f[3], 0.5)]);
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1);
        assert_eq!(r.mesh.v.len(), pm.v.len() + 2);
        assert_eq!(r.select_edges.unwrap().len(), 1);
        assert!(r.mesh.boundary_loops().is_empty());
    }

    #[test]
    fn face_point_between_two_vertices_splits_a_face() {
        let pm = cube();
        let f = pm.f[0].clone();
        let p = (pm.v[f[0] as usize] + pm.v[f[2] as usize]) * 0.5;
        let r = op_split(&pm, &[SplitPoint::Vertex(f[0]), SplitPoint::Face(0, p), SplitPoint::Vertex(f[2])]);
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1, "one face becomes two");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 1, "the interior point is a new vertex");
        let newv = (r.mesh.v.len() - 1) as u32;
        assert!(r.mesh.f[0].contains(&newv));
        assert!(r.mesh.boundary_loops().is_empty(), "the mesh stays closed");
    }

    #[test]
    fn face_point_run_and_boundary_run_both_split() {
        let pm = cube();
        let f = pm.f[0].clone();
        let p = f.iter().map(|&v| pm.v[v as usize]).sum::<DVec3>() * 0.25;
        let r = op_split(
            &pm,
            &[
                SplitPoint::Vertex(f[0]),
                SplitPoint::Face(0, p),
                SplitPoint::Edge(f[1], f[2], 0.5),
                SplitPoint::Edge(f[2], f[3], 0.5),
            ],
        );
        assert_eq!(r.mesh.f.len(), pm.f.len() + 2, "the face-point run and the edge-to-edge run must both split");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 3, "one interior point and two edge points");
        assert!(r.mesh.boundary_loops().is_empty(), "the mesh stays closed");
        let topo = r.mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "the mesh stays manifold");
    }

    #[test]
    fn multiple_cuts_on_one_edge_keep_both_split_vertices() {
        let pm = cube();
        let f = pm.f[0].clone();
        let (a, b) = (f[0], f[1]);
        let r = op_split(
            &pm,
            &[
                SplitPoint::Edge(a, b, 0.25),
                SplitPoint::Vertex(f[2]),
                SplitPoint::Edge(a, b, 0.75),
            ],
        );
        assert_eq!(r.mesh.f.len(), pm.f.len() + 2, "both cuts from the shared edge must split faces");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 2, "an edge cut at .25 and .75 adds two vertices");
        for t in [0.25, 0.75] {
            let want = pm.v[a as usize].lerp(pm.v[b as usize], t);
            assert!(r.mesh.v[pm.v.len()..].iter().any(|v| v.distance(want) < 1e-12), "missing split vertex at {t}");
        }
        assert!(r.mesh.topo().edge(a, b).is_none(), "the original edge must now be split into segments");
        assert!(r.mesh.boundary_loops().is_empty(), "the mesh stays closed");
        let topo = r.mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "the mesh stays manifold");
        assert_eq!(r.mesh.v.len() as i64 - topo.edges.len() as i64 + r.mesh.f.len() as i64, 2);
    }

    #[test]
    fn multiple_edge_points_with_a_face_point_split_a_sliver() {
        let pm = cube();
        let f = pm.f[0].clone();
        let p = f.iter().map(|&v| pm.v[v as usize]).sum::<DVec3>() * 0.25;
        let r = op_split(
            &pm,
            &[
                SplitPoint::Edge(f[0], f[1], 0.25),
                SplitPoint::Face(0, p),
                SplitPoint::Edge(f[0], f[1], 0.75),
            ],
        );
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1, "the interior point cuts a sliver between the two edge points");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 3, "two edge points and one interior point");
        for t in [0.25, 0.75] {
            let want = pm.v[f[0] as usize].lerp(pm.v[f[1] as usize], t);
            assert!(r.mesh.v[pm.v.len()..].iter().any(|v| v.distance(want) < 1e-12), "missing split vertex at {t}");
        }
        assert!(r.mesh.boundary_loops().is_empty(), "the mesh stays closed");
        let topo = r.mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "the mesh stays manifold");
    }

    #[test]
    fn multiple_edge_cuts_interpolate_face_uvs_in_order() {
        let mut pm = PolyMesh::new(
            vec![DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0), DVec3::new(1.0, 1.0, 0.0), DVec3::new(0.0, 1.0, 0.0)],
            vec![vec![0, 1, 2, 3]],
        );
        pm.uv = Some(vec![Some(vec![DVec2::new(0.0, 0.0), DVec2::new(1.0, 0.0), DVec2::new(1.0, 1.0), DVec2::new(0.0, 1.0)])]);
        let r = op_split(&pm, &[SplitPoint::Edge(0, 1, 0.25), SplitPoint::Vertex(2), SplitPoint::Edge(0, 1, 0.75)]);
        assert_eq!(r.mesh.v.len(), 6);
        assert_eq!(r.mesh.f.len(), 3);
        let mut seen = [false; 2];
        for (fi, f) in r.mesh.f.iter().enumerate() {
            let uv = r.mesh.face_uv(fi).expect("UVs kept through the split");
            assert_eq!(uv.len(), f.len());
            for (i, &v) in f.iter().enumerate() {
                for (k, t) in [0.25, 0.75].into_iter().enumerate() {
                    if v == 4 + k as u32 {
                        assert!(uv[i].distance(DVec2::new(t, 0.0)) < 1e-12, "UV at vertex {v} is {:?}", uv[i]);
                        seen[k] = true;
                    }
                }
            }
        }
        assert_eq!(seen, [true, true], "both split vertices must appear with their interpolated UVs");
    }

    #[test]
    fn cut_subdivisions_split_new_cut_edge_with_uvs() {
        let pm = cube();
        let f = pm.f[0].clone();
        let opts = CutOptions { smoothing_angle: 180.0, subdivisions: 3, ..CutOptions::default() };
        let r = op_split_with(&pm, &[SplitPoint::Edge(f[0], f[1], 0.5), SplitPoint::Edge(f[2], f[3], 0.5)], &opts);
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1, "subdivisions do not add faces");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 4, "two edge points + two interior cut-edge vertices");
        assert_eq!(r.select_edges.as_ref().unwrap().len(), 3, "the cut edge is split into 3 segments");
        let p0 = pm.v[f[0] as usize].lerp(pm.v[f[1] as usize], 0.5);
        let p1 = pm.v[f[2] as usize].lerp(pm.v[f[3] as usize], 0.5);
        for k in [1, 2] {
            let want = p0.lerp(p1, k as f64 / 3.0);
            assert!(r.mesh.v.iter().any(|v| v.distance(want) < 1e-9), "missing subdivision vertex at {k}/3");
        }
        for fi in 0..r.mesh.f.len() {
            assert_eq!(r.mesh.face_uv(fi).expect("cube UVs survive").len(), r.mesh.f[fi].len());
        }
        assert!(r.mesh.boundary_loops().is_empty());
        let topo = r.mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2));
        assert_eq!(r.mesh.v.len() as i64 - topo.edges.len() as i64 + r.mesh.f.len() as i64, 2);
    }

    #[test]
    fn subdivisions_skip_cut_edges_touching_face_points() {
        let pm = cube();
        let f = pm.f[0].clone();
        let p = f.iter().map(|&v| pm.v[v as usize]).sum::<DVec3>() * 0.25;
        let opts = CutOptions { smoothing_angle: 0.0, subdivisions: 3, ..CutOptions::default() };
        let r = op_split_with(
            &pm,
            &[SplitPoint::Vertex(f[0]), SplitPoint::Face(0, p), SplitPoint::Edge(f[1], f[2], 0.5)],
            &opts,
        );
        assert_eq!(r.mesh.v.len(), pm.v.len() + 2, "free face point + edge point, no subdivision along free-point edges");
        let edges = r.select_edges.as_ref().unwrap();
        assert_eq!(edges.len(), 2, "cut edges touching the face point stay single segments");
        let eh = r.mesh.edge_hard.as_ref().expect("smoothingAngle still applies");
        assert!(edges.iter().all(|&(a, b)| eh.get(&ekey(a, b).to_string()) == Some(&true)));
    }

    #[test]
    fn smoothing_angle_sets_hard_soft_on_new_cut_edges() {
        let pm = cube();
        let f = pm.f[0].clone();
        for (angle, expected_hard) in [(180.0, false), (90.0, false), (0.0, true)] {
            let opts = CutOptions { smoothing_angle: angle, subdivisions: 1, ..CutOptions::default() };
            let r = op_split_with(&pm, &[SplitPoint::Edge(f[0], f[1], 0.5), SplitPoint::Edge(f[2], f[3], 0.5)], &opts);
            let eh = r.mesh.edge_hard.as_ref().expect("new edge smoothing override");
            for &(a, b) in r.select_edges.as_ref().unwrap() {
                assert_eq!(eh.get(&ekey(a, b).to_string()), Some(&expected_hard), "angle {angle} edge {a}-{b}");
            }
        }
    }

    #[test]
    fn edge_loop_subdivisions_and_smoothing() {
        let pm = cube();
        let f0 = pm.f[0].clone();
        let base = op_insert_edge_loop(&pm, f0[0], f0[1], 0.5, 1);
        let base_edges = base.select_edges.as_ref().unwrap().len();
        let opts = CutOptions { smoothing_angle: 0.0, subdivisions: 2, ..CutOptions::default() };
        let r = op_insert_edge_loop_with(&pm, f0[0], f0[1], 0.5, 1, &opts);
        assert_eq!(r.mesh.f.len(), base.mesh.f.len(), "subdivisions do not add faces");
        assert_eq!(r.mesh.v.len(), base.mesh.v.len() + base_edges, "one subdivision vertex per new loop edge");
        assert_eq!(r.select_edges.as_ref().unwrap().len(), base_edges * 2);
        let eh = r.mesh.edge_hard.as_ref().expect("loop smoothing override");
        for &(a, b) in r.select_edges.as_ref().unwrap() {
            assert_eq!(eh.get(&ekey(a, b).to_string()), Some(&true), "0° smoothing should make new loop edges hard");
        }
        assert!(r.mesh.boundary_loops().is_empty());
        let topo = r.mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2));
        let soft = op_insert_edge_loop_with(&pm, f0[0], f0[1], 0.5, 1, &CutOptions { smoothing_angle: 180.0, subdivisions: 1, ..CutOptions::default() });
        let eh = soft.mesh.edge_hard.as_ref().expect("loop smoothing override");
        for &(a, b) in soft.select_edges.as_ref().unwrap() {
            assert_eq!(eh.get(&ekey(a, b).to_string()), Some(&false));
        }
    }

    fn assert_closed_manifold(m: &PolyMesh, what: &str) {
        assert!(m.boundary_loops().is_empty(), "{what}: closed");
        let topo = m.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "{what}: manifold");
        assert_eq!(m.v.len() as i64 - topo.edges.len() as i64 + m.f.len() as i64, 2, "{what}: Euler characteristic");
    }

    #[test]
    fn plane_slice_splits_crossed_cube_faces() {
        let pm = cube();
        let r = op_slice_plane(&pm, DVec3::ZERO, DVec3::X);
        assert_eq!(r.mesh.f.len(), pm.f.len() + 4, "the four side faces split");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 4, "four edges get a crossing vertex");
        assert!(r.mesh.v[pm.v.len()..].iter().all(|v| v.x.abs() < 1e-12), "new vertices lie on the cutting plane");
        assert_closed_manifold(&r.mesh, "mid-plane cube");
        for fi in 0..r.mesh.f.len() {
            let uv = r.mesh.face_uv(fi).expect("cube UVs survive the slice");
            assert_eq!(uv.len(), r.mesh.f[fi].len(), "UV count matches the face corners");
            assert!(uv.iter().all(|u| u.is_finite()));
        }
    }

    #[test]
    fn plane_slice_missing_the_mesh_is_unchanged() {
        let pm = cube();
        let r = op_slice_plane(&pm, DVec3::new(2.0, 0.0, 0.0), DVec3::X);
        assert_eq!(r.mesh.v, pm.v);
        assert_eq!(r.mesh.f, pm.f);
    }

    #[test]
    fn plane_slice_through_existing_vertices_splits_without_new_vertices() {
        let pm = cube();
        let r = op_slice_plane(&pm, DVec3::ZERO, DVec3::new(1.0, 1.0, 0.0));
        assert_eq!(r.mesh.v.len(), pm.v.len(), "the plane goes through existing corners");
        assert_eq!(r.mesh.f.len(), pm.f.len() + 2, "the two crossed faces split on their diagonal");
        assert_closed_manifold(&r.mesh, "vertex-diagonal cube");
    }

    #[test]
    fn plane_slice_multiple_crossings_splits_all_six_cube_faces() {
        let pm = cube();
        let r = op_slice_plane(&pm, DVec3::ZERO, DVec3::new(1.0, 1.0, 1.0));
        assert_eq!(r.mesh.f.len(), pm.f.len() + 6, "all six cube faces split");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 6, "six edges get crossing vertices");
        assert_closed_manifold(&r.mesh, "diagonal cube");
    }

    #[test]
    fn plane_slice_interpolates_face_uvs_at_new_vertices() {
        let mut pm = cube();
        pm.uv = Some(
            pm.f
                .iter()
                .map(|f| {
                    Some(
                        f.iter()
                            .map(|&v| {
                                let p = pm.v[v as usize];
                                DVec2::new(p.x, p.y)
                            })
                            .collect(),
                    )
                })
                .collect(),
        );
        let r = op_slice_plane(&pm, DVec3::ZERO, DVec3::X);
        for (fi, f) in r.mesh.f.iter().enumerate() {
            let uv = r.mesh.face_uv(fi).expect("UVs kept through the slice");
            assert_eq!(uv.len(), f.len());
            for (i, &v) in f.iter().enumerate() {
                let p = r.mesh.v[v as usize];
                assert!(uv[i].distance(DVec2::new(p.x, p.y)) < 1e-9, "UV at vertex {v} of face {fi}");
            }
        }
    }

    #[test]
    fn plane_slice_delete_removes_positive_side() {
        let pm = cube();
        let r = op_slice_plane_opts(&pm, DVec3::ZERO, DVec3::X, SliceMode::Delete, DVec3::ZERO, None);
        assert_eq!(r.mesh.f.len(), 5, "four negative side halves and the negative cap");
        assert_eq!(r.mesh.v.len(), 8, "positive-only vertices are compacted away");
        assert!(r.mesh.v.iter().all(|v| v.x <= 1e-9), "no vertex remains on the positive side");
        assert!(r.mesh.v.iter().any(|v| v.x.abs() < 1e-9), "cut boundary vertices remain");
        assert!(!r.mesh.boundary_loops().is_empty(), "deleting a side opens the mesh");
        for fi in 0..r.mesh.f.len() {
            assert_eq!(r.mesh.face_uv(fi).expect("UVs survive delete").len(), r.mesh.f[fi].len());
        }
    }

    #[test]
    fn plane_slice_extract_disconnects_and_offsets_positive_side() {
        let pm = cube();
        let offset = DVec3::new(0.5, 0.0, 0.0);
        let r = op_slice_plane_opts(&pm, DVec3::ZERO, DVec3::X, SliceMode::Extract, offset, None);
        assert_eq!(r.mesh.f.len(), 10, "all crossed faces split, both sides kept");
        assert_eq!(r.mesh.v.len(), 16, "the four shared cut vertices are duplicated");
        assert_eq!(r.mesh.boundary_loops().len(), 2, "extract leaves two disconnected shells");
        let mut pos = HashSet::new();
        let mut neg = HashSet::new();
        for (fi, f) in r.mesh.f.iter().enumerate() {
            let center = r.mesh.face_center(fi);
            let set = if center.x > 0.0 { &mut pos } else { &mut neg };
            set.extend(f.iter().copied());
        }
        assert!(pos.is_disjoint(&neg), "extracted shell shares no vertex with the remaining mesh");
        assert!(pos.iter().all(|&v| r.mesh.v[v as usize].x >= 0.5 - 1e-9), "cut vertices of the positive shell moved by the offset");
        assert!(neg.iter().all(|&v| r.mesh.v[v as usize].x <= 1e-9), "negative shell stayed in place");
        let max_x = pm.v.iter().map(|v| v.x).fold(f64::NEG_INFINITY, f64::max);
        assert!(r.mesh.v.iter().any(|v| (v.x - (max_x + 0.5)).abs() < 1e-9), "positive-only vertices moved by the offset");
        for fi in 0..r.mesh.f.len() {
            assert_eq!(r.mesh.face_uv(fi).expect("UVs survive extract").len(), r.mesh.f[fi].len());
        }
        let zero = op_slice_plane_opts(&pm, DVec3::ZERO, DVec3::X, SliceMode::Extract, DVec3::ZERO, None);
        assert_eq!(zero.mesh.v.len(), 16, "zero offset still disconnects the shells");
        assert_eq!(zero.mesh.boundary_loops().len(), 2);
    }

    fn profile_tube(radii: &[f64], ys: &[f64], sides: usize) -> PolyMesh {
        let mut v = Vec::new();
        for (&r, &y) in radii.iter().zip(ys) {
            for k in 0..sides {
                let a = k as f64 / sides as f64 * std::f64::consts::TAU;
                v.push(DVec3::new(r * a.cos(), y, r * a.sin()));
            }
        }
        let mut f = Vec::new();
        for i in 0..ys.len() - 1 {
            for k in 0..sides {
                let k1 = (k + 1) % sides;
                f.push(vec![
                    (i * sides + k) as u32,
                    (i * sides + k1) as u32,
                    ((i + 1) * sides + k1) as u32,
                    ((i + 1) * sides + k) as u32,
                ]);
            }
        }
        PolyMesh::new(v, f)
    }

    #[test]
    fn edge_flow_moves_inserted_loop_to_surface_curvature() {
        let pm = profile_tube(&[1.0, 1.2, 1.4, 1.2, 1.0], &[-2.0, -1.0, 0.0, 1.0, 2.0], 4);
        let a = (2 * 4) as u32;
        let b = (3 * 4) as u32;
        let lin = op_insert_edge_loop_with(&pm, a, b, 0.5, 1, &CutOptions::default());
        let find = |m: &PolyMesh| {
            m.v[pm.v.len()..].iter().copied().find(|p| p.z.abs() < 1e-9 && p.x > 0.0).expect("angle-0 loop vertex")
        };
        let lp = find(&lin.mesh);
        assert!((lp.x - 1.3).abs() < 1e-9 && (lp.y - 0.5).abs() < 1e-9, "linear midpoint {lp:?}");
        let flow = op_insert_edge_loop_with(&pm, a, b, 0.5, 1, &CutOptions { edge_flow: true, edge_flow_value: 1.0, ..CutOptions::default() });
        let fp = find(&flow.mesh);
        assert!((fp.x - 1.335).abs() < 1e-9 && (fp.y - 0.5).abs() < 1e-9, "edge flow position {fp:?}");
        let flow2 = op_insert_edge_loop_with(&pm, a, b, 0.5, 1, &CutOptions { edge_flow: true, edge_flow_value: 2.0, ..CutOptions::default() });
        let f2 = find(&flow2.mesh);
        assert!((f2.x - 1.37).abs() < 1e-9, "adjustEdgeFlow scales linearly {f2:?}");
        let multi = op_insert_edge_loop_with(&pm, a, b, 0.5, 2, &CutOptions { edge_flow: true, edge_flow_value: 1.0, ..CutOptions::default() });
        let multi_lin = op_insert_edge_loop_with(&pm, a, b, 0.5, 2, &CutOptions::default());
        assert_eq!(multi.mesh.v, multi_lin.mesh.v, "Maya disables Edge Flow for multiple edge loops");
    }

    #[test]
    fn edge_flow_moves_split_edge_points_off_the_cut_edges() {
        let pm = profile_tube(&[1.0, 1.2, 1.4, 1.2, 1.0], &[-2.0, -1.0, 0.0, 1.0, 2.0], 4);
        let pts = [SplitPoint::Edge(8, 12, 0.5), SplitPoint::Edge(9, 13, 0.5)];
        let lin = op_split_with(&pm, &pts, &CutOptions::default());
        let flow = op_split_with(&pm, &pts, &CutOptions { edge_flow: true, edge_flow_value: 1.0, ..CutOptions::default() });
        assert_eq!(lin.mesh.f.len(), flow.mesh.f.len());
        assert_eq!(lin.mesh.v.len(), flow.mesh.v.len());
        let a0 = |m: &PolyMesh| m.v[pm.v.len()..].iter().copied().min_by(|a, b| a.z.total_cmp(&b.z)).unwrap();
        let l0 = a0(&lin.mesh);
        let f0 = a0(&flow.mesh);
        assert!((l0.x - 1.3).abs() < 1e-9 && (l0.y - 0.5).abs() < 1e-9, "linear cut point {l0:?}");
        assert!((f0.x - 1.335).abs() < 1e-9 && (f0.y - 0.5).abs() < 1e-9, "edge-flow cut point {f0:?}");
        assert_eq!(flow.mesh.f.len(), pm.f.len() + 1, "the face still splits across the flow-adjusted edge points");
    }

    #[test]
    fn plane_slice_ignore_backfaces_slices_only_allowed_faces() {
        let pm = cube();
        let fi = (0..pm.f.len()).find(|&i| pm.face_normal(i).z > 0.5).expect("front face");
        let mut allow = vec![false; pm.f.len()];
        allow[fi] = true;
        let r = op_slice_plane_opts(&pm, DVec3::ZERO, DVec3::X, SliceMode::Split, DVec3::ZERO, Some(&allow));
        assert_eq!(r.mesh.f.len(), pm.f.len() + 1, "only the allowed face splits");
        assert_eq!(r.mesh.v.len(), pm.v.len() + 2, "the cut meets the allowed face's two crossed edges");
        assert!(r.mesh.boundary_loops().is_empty(), "unsplit neighbours keep the mesh closed");
        assert!(r.mesh.topo().edge_faces.iter().all(|fs| fs.len() == 2), "splitting one face keeps manifold edges");
        let full = op_slice_plane(&pm, DVec3::ZERO, DVec3::X);
        assert!(r.mesh.f.len() < full.mesh.f.len(), "other crossed faces stay unsplit");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives;

    fn cube() -> PolyMesh {
        primitives::generate("polyCube", &serde_json::Map::new()).unwrap()
    }

    fn is_closed(m: &PolyMesh) -> bool {
        m.topo().edge_faces.iter().all(|f| f.len() == 2)
    }

    /// The Soft/Hard Edges display (`hard_edges`) and shading (`corner_normals`) agree: the two
    /// faces of a soft edge share their corner normals along it. (A hard edge's faces may still
    /// share them when a lone hard edge sits in an otherwise soft fan, as shading walks around
    /// the vertex the other way; where every edge at its ends is hard they must differ.)
    fn assert_hard_edges_match_shading(m: &PolyMesh, what: &str) {
        let topo = m.topo();
        let hard = m.hard_edges(&topo);
        let normals = m.corner_normals();
        let corner = |f: usize, v: u32| normals[f][m.f[f].iter().position(|&x| x == v).unwrap()];
        for (e, &(a, b)) in topo.edges.iter().enumerate() {
            let [f, g] = topo.edge_faces[e][..] else {
                assert!(hard[e], "{what}: border edge {a}-{b} should be hard");
                continue;
            };
            let shared = corner(f, a).distance(corner(g, a)) < 1e-9 && corner(f, b).distance(corner(g, b)) < 1e-9;
            if !hard[e] {
                assert!(shared, "{what}: edge {a}-{b} is soft but shading breaks along it");
            } else if [a, b].iter().all(|&v| topo.vert_edges[v as usize].iter().all(|&k| hard[k])) {
                assert!(!shared, "{what}: edge {a}-{b} is hard but shading is smooth along it");
            }
        }
    }

    #[test]
    fn hard_edges_follow_the_soft_angle_and_overrides() {
        let mut c = cube();
        let topo = c.topo();
        // 90 degree corners are hard at the default 60 degrees, soft at 180
        assert!(c.hard_edges(&topo).iter().all(|&h| h));
        assert_hard_edges_match_shading(&c, "cube");
        c.soft_angle = 180.0;
        assert!(c.hard_edges(&topo).iter().all(|&h| !h));
        assert_hard_edges_match_shading(&c, "soft cube");
        // an explicit override wins over the angle
        let (a, b) = topo.edges[3];
        c.edge_hard = Some(BTreeMap::from([(ekey(a, b).to_string(), true)]));
        let hard = c.hard_edges(&topo);
        assert_eq!(hard.iter().filter(|&&h| h).count(), 1);
        assert!(hard[3]);
        assert_hard_edges_match_shading(&c, "cube with one hard edge");
        // a sphere is soft everywhere; a cylinder has soft sides and hard caps
        let sphere = primitives::generate("polySphere", &serde_json::Map::new()).unwrap();
        assert!(sphere.hard_edges(&sphere.topo()).iter().all(|&h| !h));
        assert_hard_edges_match_shading(&sphere, "sphere");
        let cyl = primitives::generate("polyCylinder", &serde_json::Map::new()).unwrap();
        let ct = cyl.topo();
        let ch = cyl.hard_edges(&ct);
        assert!(ch.iter().any(|&h| h) && ch.iter().any(|&h| !h), "cylinder should have both");
        assert_hard_edges_match_shading(&cyl, "cylinder");
        // an open mesh: border edges are hard
        let plane = primitives::generate("polyPlane", &serde_json::Map::new()).unwrap();
        assert_hard_edges_match_shading(&plane, "plane");
    }

    #[test]
    fn cube_topology() {
        let c = cube();
        assert_eq!(c.v.len(), 8);
        assert_eq!(c.f.len(), 6);
        assert_eq!(c.edge_count(), 12);
        assert!(is_closed(&c));
        assert!((c.signed_volume() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn bvh_matches_brute_force_raycast() {
        let mut p = serde_json::Map::new();
        p.insert("subdivisionsAxis".into(), serde_json::json!(12));
        p.insert("subdivisionsHeight".into(), serde_json::json!(8));
        let m = primitives::generate("polySphere", &p).unwrap();
        let b = m.tri_bvh();
        assert_eq!(b.tri_count(), m.tri_count());
        let mut hits = 0;
        for i in 0..64 {
            let a = i as f64 * 0.37;
            let d = DVec3::new(a.cos(), (a * 1.7).sin(), (a * 0.9).cos()).normalize();
            let r = Ray { origin: d * 3.0, dir: -d };
            for cull in [false, true] {
                let brute = m.raycast(&r, cull);
                let fast = b.raycast(&m, &r, cull);
                let (bt, bf) = brute.unwrap();
                let (ft, ff) = fast.unwrap();
                assert_eq!(bf, ff);
                assert!((bt - ft).abs() < 1e-9);
            }
            hits += 1;
        }
        assert_eq!(hits, 64);
        // a ray that misses the mesh entirely
        let r = Ray { origin: DVec3::new(0.0, 0.0, 5.0), dir: DVec3::new(1.0, 0.0, 0.0) };
        assert_eq!(b.raycast(&m, &r, false), None);
        assert_eq!(m.raycast(&r, false), None);
        // an empty mesh builds an empty tree
        assert_eq!(PolyMesh::default().tri_bvh().raycast(&m, &r, false), None);
    }

    #[test]
    fn extrude_keeps_closed() {
        let c = cube();
        let r = op_extrude_faces(&c, &[0], &ExtrudeParams { local_translate_z: 1.0, ..Default::default() });
        assert_eq!(r.mesh.f.len(), 10);
        assert!(is_closed(&r.mesh));
        assert!((r.mesh.signed_volume() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn extrude_local_scale_and_rotation() {
        let c = cube();
        let base = op_extrude_faces(&c, &[0], &ExtrudeParams { local_translate_z: 1.0, ..Default::default() });
        let scaled = op_extrude_faces(&c, &[0], &ExtrudeParams { local_translate_z: 1.0, local_scale: DVec3::new(2.0, 2.0, 1.0), ..Default::default() });
        assert_eq!(scaled.mesh.f.len(), base.mesh.f.len());
        assert!(is_closed(&scaled.mesh));
        assert_ne!(scaled.mesh.v, base.mesh.v, "local scale moves the extruded cap");
        let rotated = op_extrude_faces(&c, &[0], &ExtrudeParams { local_translate_z: 1.0, local_rotate: DVec3::new(0.0, 0.0, std::f64::consts::FRAC_PI_4), ..Default::default() });
        assert!(is_closed(&rotated.mesh));
        assert_ne!(rotated.mesh.v, base.mesh.v, "local rotation turns the extruded cap");
    }

    #[test]
    fn smooth_cube() {
        let s = subdivide(&cube(), 1, true);
        assert_eq!(s.f.len(), 24);
        assert!(is_closed(&s));
        assert!(s.signed_volume() < 1.0 && s.signed_volume() > 0.3);
    }

    #[test]
    fn edge_ring_reports_its_faces() {
        let c = cube();
        let topo = c.topo();
        let (a, b) = topo.edges[0];
        let (ring, faces) = edge_ring_faces(&c, &topo, a, b);
        assert_eq!(ring, edge_ring(&c, &topo, a, b));
        // a cube edge ring crosses the four quads around it (the JS `edgeRing().faces`)
        let mut fs = faces.clone();
        fs.sort_unstable();
        fs.dedup();
        assert_eq!(fs.len(), 4);
        for f in fs {
            assert_eq!(c.f[f].len(), 4);
        }
    }

    #[test]
    fn edge_loop_insert() {
        let c = cube();
        let f0 = &c.f[0];
        let r = op_insert_edge_loop(&c, f0[0], f0[1], 0.5, 1);
        assert_eq!(r.mesh.f.len(), 10);
        assert!(is_closed(&r.mesh));
        assert!((r.mesh.signed_volume() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn partial_edge_ring_between_two_edges() {
        let c = cube();
        let topo = c.topo();
        let (a, b) = topo.edges[0];
        let ring = edge_ring(&c, &topo, a, b);
        let start = epair(a, b);
        let end = epair(ring.last().unwrap().0, ring.last().unwrap().1);
        let path = edge_ring_path(&c, &topo, start, end).unwrap();
        assert_eq!(path.first(), Some(&start));
        assert_eq!(path.last(), Some(&end));
        assert!(path.len() >= 2);
        // the shorter arc between neighbouring ring edges is just the two of them
        let si = ring.iter().position(|e| epair(e.0, e.1) == start).unwrap();
        let next = ring[(si + 1) % ring.len()];
        let short = edge_ring_path(&c, &topo, start, epair(next.0, next.1)).unwrap();
        assert_eq!(short.len(), 2);
    }

    #[test]
    fn delete_and_fill() {
        let c = cube();
        let d = op_delete_faces(&c, &[0]);
        assert_eq!(d.boundary_loops().len(), 1);
        let f = op_fill_hole(&d, None);
        assert!(is_closed(&f));
        assert!((f.signed_volume() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn merge_and_mirror() {
        let c = cube();
        let m = op_mirror(&c, 0, 0.5, true, 0.001);
        assert_eq!(m.v.len(), 12);
        let t = op_triangulate(&c, None);
        assert_eq!(t.f.len(), 12);
        let q = op_quadrangulate(&t, 30.0);
        assert_eq!(q.f.len(), 6);
    }

    #[test]
    fn bevel_offset_as_fraction_matches_absolute_offset() {
        let c = cube();
        let topo = c.topo();
        let edge = [topo.edges[0]];
        let frac = BevelParams { fraction: 0.25, offset_as_fraction: true, ..Default::default() };
        let abs = BevelParams { fraction: 0.5, offset_as_fraction: false, offset: 0.25, ..Default::default() };
        let a = op_bevel_params(&c, &edge, &frac);
        let b = op_bevel_params(&c, &edge, &abs);
        assert_eq!(a.mesh.v.len(), b.mesh.v.len());
        for p in &a.mesh.v {
            assert!(b.mesh.v.iter().any(|q| (*q - *p).length() < 1e-6), "absolute offset differs at {p:?}");
        }
    }

    #[test]
    fn bevel_edges_stays_closed() {
        let c = cube();
        let topo = c.topo();
        // one edge
        let r = op_bevel(&c, &[topo.edges[0]], 0.5);
        assert!(is_closed(&r.mesh));
        assert_eq!(r.mesh.f.len(), 7);
        assert!(r.mesh.signed_volume() < 0.88 && r.mesh.signed_volume() > 0.87);
        // all edges: 6 faces + 12 bevels + 8 corner triangles
        let all: Vec<(u32, u32)> = topo.edges.clone();
        let r = op_bevel(&c, &all, 0.5);
        assert!(is_closed(&r.mesh), "not closed");
        assert_eq!(r.mesh.f.len(), 26);
        assert!(r.mesh.signed_volume() > 0.0);
    }

    #[test]
    fn bevel_profile_options_stay_closed() {
        let c = cube();
        let topo = c.topo();
        let one = [topo.edges[0]];
        for s in 1..=4 {
            let p = BevelParams { segments: s, ..Default::default() };
            let r = op_bevel_params(&c, &one, &p);
            assert!(is_closed(&r.mesh), "single edge, {s} segments");
            assert_eq!(r.mesh.f.len(), 6 + s, "single edge, {s} segments");
        }
        for chamfer in [true, false] {
            for depth in [0.0, 1.0, 2.0] {
                let p = BevelParams { segments: 3, depth, chamfer, ..Default::default() };
                let r = op_bevel_params(&c, &one, &p);
                assert!(is_closed(&r.mesh), "chamfer {chamfer}, depth {depth}");
                assert_eq!(r.mesh.f.len(), if chamfer { 9 } else { 10 }, "chamfer {chamfer}, depth {depth}");
            }
        }
        for (s, f) in [(1, 8), (2, 8), (3, 10), (4, 10), (5, 12), (6, 12), (7, 14), (8, 14)] {
            let p = BevelParams { segments: s, chamfer: false, ..Default::default() };
            let r = op_bevel_params(&c, &one, &p);
            assert!(is_closed(&r.mesh), "chamfer off, {s} segments");
            assert_eq!(r.mesh.f.len(), f, "chamfer off, {s} segments");
        }
        for mi in 0..5 {
            let p = BevelParams { segments: 2, mitering: BevelMitering::from_index(mi), ..Default::default() };
            let r = op_bevel_params(&c, &topo.edges, &p);
            assert!(is_closed(&r.mesh), "all edges, mitering {mi}");
        }
        let ve = &topo.vert_edges[0];
        assert!(ve.len() >= 2);
        let two = [topo.edges[ve[0]], topo.edges[ve[1]]];
        for ma in 0..4 {
            let p = BevelParams { segments: 2, miter_along: BevelMiterAlong::from_index(ma), ..Default::default() };
            let r = op_bevel_params(&c, &two, &p);
            assert!(is_closed(&r.mesh), "two adjacent edges, miter along {ma}");
        }
        for mi in 0..5 {
            let p = BevelParams { segments: 2, mitering: BevelMitering::from_index(mi), ..Default::default() };
            let r = op_bevel_params(&c, &two, &p);
            assert!(is_closed(&r.mesh), "two adjacent edges, mitering {mi}");
        }
    }

    #[test]
    fn bevel_distorted_edge_miter_stays_clean() {
        let mut c = primitives::cube(2.0, 2.0, 2.0, 1, 1, 1);
        c.v[0] = DVec3::new(-1.6, -0.7, 1.5);
        let topo = c.topo();
        let ve = &topo.vert_edges[0];
        let two = [topo.edges[ve[0]], topo.edges[ve[1]]];
        let edge = BevelParams { fraction: 0.5, segments: 3, mitering: BevelMitering::Uniform, miter_along: BevelMiterAlong::Edge, ..Default::default() };
        let b = op_bevel_params(&c, &two, &edge);
        assert!(is_closed(&b.mesh), "folded Edge miter is not closed");
        assert!(!has_coincident_new(&b.mesh, c.v.len(), 1e-9), "Edge miter left coincident sheets");
    }

    #[test]
    fn bevel_subdivide_ngons_matches_maya_counts() {
        let c = primitives::cube(2.0, 2.0, 2.0, 1, 1, 1);
        let topo = c.topo();
        let edges: Vec<(u32, u32)> = topo.vert_edges[0].iter().map(|&e| topo.edges[e]).collect();
        // Maya 2020 Marking Menu: polyBevel3 ... -subdivideNgons 1, three edges at one corner.
        for (segments, v, f) in [(1, 13, 10), (2, 20, 15), (3, 28, 22), (4, 38, 30), (5, 49, 40)] {
            let p = BevelParams { fraction: 0.5, segments, mitering: BevelMitering::Uniform, miter_along: BevelMiterAlong::Center, chamfer: true, subdivide_ngons: true, ..Default::default() };
            let r = op_bevel_params(&c, &edges, &p);
            assert!(is_closed(&r.mesh), "subdivideNgons {segments} segments");
            assert_eq!((r.mesh.v.len(), r.mesh.f.len()), (v, f), "subdivideNgons {segments} segments");
        }
    }

    #[test]
    fn bevel_faces_get_uvs() {
        let c = cube();
        let topo = c.topo();
        let corner = (0..c.v.len()).find(|&i| c.v[i].x > 0.49 && c.v[i].y > 0.49 && c.v[i].z > 0.49).unwrap() as u32;
        let corner_edges: Vec<(u32, u32)> = topo.vert_edges[corner as usize].iter().map(|&e| topo.edges[e]).collect();
        for edges in [corner_edges, topo.edges.clone()] {
            for segments in 2..=6 {
                for chamfer in [true, false] {
                    let p = BevelParams { fraction: 0.25, segments, chamfer, subdivide_ngons: true, ..Default::default() };
                    let r = op_bevel_params(&c, &edges, &p);
                    for (fi, f) in r.mesh.f.iter().enumerate() {
                        let uv = r.mesh.face_uv(fi).unwrap_or_else(|| panic!("face {fi} has no UVs, s{segments} chamfer {chamfer}"));
                        assert_eq!(uv.len(), f.len(), "face {fi} UV count, s{segments} chamfer {chamfer}");
                        assert!(uv.iter().all(|u| u.is_finite()), "face {fi} non-finite UV, s{segments} chamfer {chamfer}");
                    }
                }
            }
        }
    }

    #[test]
    fn bevel_subdivide_ngons_matches_maya_s2_positions() {
        // Maya 2020 Marking Menu on a 1x1x1 cube, fraction 0.5, three edges at one corner,
        // segments 2, subdivideNgons 1. The corner patch is three quads around a center vertex
        // on the bevel sphere; all six boundary vertices and the center come straight from Maya.
        let c = primitives::cube(1.0, 1.0, 1.0, 1, 1, 1);
        let topo = c.topo();
        let corner = (0..c.v.len()).find(|&i| c.v[i].x > 0.49 && c.v[i].y > 0.49 && c.v[i].z > 0.49).unwrap() as u32;
        let edges: Vec<(u32, u32)> = topo.vert_edges[corner as usize].iter().map(|&e| topo.edges[e]).collect();
        let p = BevelParams { fraction: 0.5, segments: 2, chamfer: true, subdivide_ngons: true, ..Default::default() };
        let r = op_bevel_params(&c, &edges, &p);
        let q = 0.5 / 2.0_f64.sqrt();
        let center = 0.5 / 3.0_f64.sqrt();
        for e in [
            (0.5, 0.0, 0.0), (0.0, 0.5, 0.0), (0.0, 0.0, 0.5),
            (q, q, 0.0), (q, 0.0, q), (0.0, q, q),
            (center, center, center),
        ] {
            assert!(
                r.mesh.v.iter().any(|v| (v.x - e.0).abs() < 1e-4 && (v.y - e.1).abs() < 1e-4 && (v.z - e.2).abs() < 1e-4),
                "missing Maya bevel vertex {e:?}"
            );
        }
    }

    #[test]
    fn bevel_chamfer_off_keeps_sharp_corner() {
        // Maya 2020 Chamfer Off: the original sharp surface survives; only the topology is
        // split. S1/S2 are 20 verts / 15 faces, S3/S4 are 38/30.
        let c = primitives::cube(1.0, 1.0, 1.0, 1, 1, 1);
        let topo = c.topo();
        let corner = (0..c.v.len()).find(|&i| c.v[i].x > 0.49 && c.v[i].y > 0.49 && c.v[i].z > 0.49).unwrap() as u32;
        let edges: Vec<(u32, u32)> = topo.vert_edges[corner as usize].iter().map(|&e| topo.edges[e]).collect();
        for (segments, v, f) in [(1, 20, 15), (2, 20, 15), (3, 38, 30), (4, 38, 30)] {
            let p = BevelParams { fraction: 0.5, segments, chamfer: false, subdivide_ngons: true, ..Default::default() };
            let r = op_bevel_params(&c, &edges, &p);
            assert!(is_closed(&r.mesh), "chamfer off s{segments} not closed");
            assert_eq!((r.mesh.v.len(), r.mesh.f.len()), (v, f), "chamfer off s{segments}");
            assert!(
                r.mesh.v.iter().any(|q| (*q - DVec3::splat(0.5)).length() < 1e-6),
                "chamfer off s{segments} lost the original corner"
            );
            assert!((r.mesh.signed_volume() - 1.0).abs() < 1e-6, "chamfer off s{segments} changed the surface");
        }
    }

    #[test]
    fn bevel_profile_matches_maya_depth() {
        // Maya 2020 Marking Menu reference: 2x2x2 cube, one edge, offsetAsFraction 1,
        // fraction 0.2 (offset 0.4), two segments.
        let c = primitives::cube(2.0, 2.0, 2.0, 1, 1, 1);
        let topo = c.topo();
        for (depth, yz) in [(0.0, 0.800_02), (1.0, 0.882_854), (2.0, 0.965_689)] {
            let p = BevelParams { fraction: 0.2, segments: 2, depth, ..Default::default() };
            let r = op_bevel_params(&c, &[topo.edges[0]], &p);
            assert!(
                r.mesh.v.iter().any(|q| (q.x + 1.0).abs() < 1e-4 && (q.y + yz).abs() < 1e-4 && (q.z - yz).abs() < 1e-4),
                "depth {depth}: expected the Maya profile point (-1, -{yz}, {yz}), got {:?}",
                r.mesh.v
            );
        }
    }

    #[test]
    fn delete_edge_merges_faces() {
        let p = primitives::generate("polyPlane", &serde_json::from_str::<serde_json::Map<_, _>>(r#"{"subdivisionsWidth":2,"subdivisionsHeight":1}"#).unwrap()).unwrap();
        assert_eq!(p.f.len(), 2);
        let topo = p.topo();
        let inner = topo.edges.iter().enumerate().find(|(e, _)| topo.edge_faces[*e].len() == 2).unwrap().1;
        let r = op_delete_edges(&p, &[*inner], false);
        assert_eq!(r.f.len(), 1);
    }

    fn two_quads() -> PolyMesh {
        let mut p = primitives::generate("polyPlane", &serde_json::from_str::<serde_json::Map<_, _>>(r#"{"subdivisionsWidth":1,"subdivisionsHeight":1}"#).unwrap()).unwrap();
        let mut q = primitives::generate("polyPlane", &serde_json::from_str::<serde_json::Map<_, _>>(r#"{"subdivisionsWidth":1,"subdivisionsHeight":1}"#).unwrap()).unwrap();
        let base = p.v.len() as u32;
        for v in q.v.drain(..) {
            p.v.push(DVec3::new(v.x + 4.0, v.y, v.z));
        }
        for f in q.f.drain(..) {
            p.f.push(f.into_iter().map(|i| i + base).collect());
        }
        p
    }

    fn facing_rings(ry: f64, rz: f64) -> PolyMesh {
        PolyMesh::new(
            vec![
                DVec3::new(-2.0, -ry, rz),
                DVec3::new(-2.0, -ry, -rz),
                DVec3::new(-2.0, ry, -rz),
                DVec3::new(-2.0, ry, rz),
                DVec3::new(2.0, -ry, rz),
                DVec3::new(2.0, ry, rz),
                DVec3::new(2.0, ry, -rz),
                DVec3::new(2.0, -ry, -rz),
            ],
            vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        )
    }

    fn border_edges(p: &PolyMesh) -> Vec<(u32, u32)> {
        let topo = p.topo();
        topo.edges.iter().enumerate().filter(|(e, _)| topo.edge_faces[*e].len() == 1).map(|(_, &e)| e).collect()
    }

    fn point_set(p: &PolyMesh, from: usize) -> Vec<(i32, i32, i32)> {
        let mut v: Vec<_> = p.v[from..].iter().map(|q| ((q.x * 1000.0).round() as i32, (q.y * 1000.0).round() as i32, (q.z * 1000.0).round() as i32)).collect();
        v.sort_unstable();
        v
    }

    /// Directed edges must be unique: a repeat means two faces wind against each other.
    fn assert_consistent_winding(p: &PolyMesh) {
        let mut seen = HashSet::new();
        for f in &p.f {
            for i in 0..f.len() {
                assert!(seen.insert((f[i], f[(i + 1) % f.len()])), "edge {}-{} is wound twice the same way", f[i], f[(i + 1) % f.len()]);
            }
        }
    }

    /// A `w` x `h` grid of unit quads in the XZ plane without the faces in `skip` (x, z).
    fn grid_without(w: u32, h: u32, skip: &[(u32, u32)]) -> PolyMesh {
        let v = (0..=h).flat_map(|z| (0..=w).map(move |x| DVec3::new(x as f64, 0.0, z as f64))).collect();
        let id = |x: u32, z: u32| z * (w + 1) + x;
        let f = (0..h)
            .flat_map(|z| (0..w).map(move |x| (x, z)))
            .filter(|c| !skip.contains(c))
            .map(|(x, z)| vec![id(x, z), id(x, z + 1), id(x + 1, z + 1), id(x + 1, z)])
            .collect();
        PolyMesh::new(v, f)
    }

    #[test]
    fn bridge_joins_two_chains_of_the_same_border() {
        let linear = BridgeOpts { divisions: 0, ..Default::default() };
        // The mouth of a U: the gap closes with one quad and no new vertices.
        let u = grid_without(3, 2, &[(1, 1)]);
        assert_eq!(u.boundary_loops().len(), 1);
        let mouth = [(5, 9), (6, 10)];
        let r = op_bridge_opts(&u, None, Some(&mouth), &linear);
        assert_eq!((r.v.len(), r.f.len()), (u.v.len(), u.f.len() + 1));
        assert_consistent_winding(&r);
        assert!(r.face_normal(r.f.len() - 1).dot(u.face_normal(0)) > 0.999, "the new quad faces the same way as the surface");
        assert_eq!(r.boundary_loops()[0].len(), 10, "only the outline is left open");

        // Opposite sides of a 1x3 hole, three edges each, at every rotation of the vertex order,
        // so that one of the chains also wraps past the loop's first vertex.
        let hole = grid_without(3, 5, &[(1, 1), (1, 2), (1, 3)]);
        let n = hole.v.len() as u32;
        for shift in 0..n {
            let mv = |v: u32| (v + shift) % n;
            let mut pts = hole.v.clone();
            for (i, p) in hole.v.iter().enumerate() {
                pts[mv(i as u32) as usize] = *p;
            }
            let p = PolyMesh::new(pts, hole.f.iter().map(|f| f.iter().map(|&v| mv(v)).collect()).collect());
            let sides: Vec<(u32, u32)> = [(5, 9), (9, 13), (13, 17), (6, 10), (10, 14), (14, 18)].iter().map(|&(a, b)| (mv(a), mv(b))).collect();
            let r = op_bridge_opts(&p, None, Some(&sides), &linear);
            assert_eq!((r.v.len(), r.f.len()), (15 + 9, 15), "shift {shift}: the hole is filled by three quads");
            assert_consistent_winding(&r);
            assert_eq!(r.boundary_loops().len(), 1, "shift {shift}: no hole left");
        }

        // Smooth bridges share the partial-chain path: points stay finite and inside the gap.
        for divisions in [1, 3] {
            let r = op_bridge_opts(&u, None, Some(&mouth), &BridgeOpts { divisions, curve_type: 1, ..Default::default() });
            assert_eq!(r.f.len(), u.f.len() + divisions as usize + 1);
            for q in &r.v[u.v.len()..] {
                assert!(q.is_finite() && q.x > 1.0 && q.x < 2.0 && q.y.abs() < 1e-9 && q.z > 1.0 - 1e-9 && q.z < 2.0 + 1e-9, "stray point {q}");
            }
        }
    }

    #[test]
    fn bridge_rejects_selections_it_cannot_pair() {
        let u = grid_without(3, 2, &[(1, 1)]);
        let unchanged = |p: &PolyMesh, es: &[(u32, u32)], why: &str| {
            assert!(validate_bridge_edges(p, es).is_err(), "{why}");
            let r = op_bridge_opts(p, None, Some(es), &BridgeOpts::default());
            assert_eq!((&r.v, &r.f), (&p.v, &p.f), "{why}: mesh must not change");
        };
        unchanged(&u, &[(0, 1), (1, 2)], "one connected chain");
        unchanged(&u, &[(0, 1), (1, 2), (8, 9)], "chains of different length");
        unchanged(&u, &[(0, 1), (2, 3), (8, 9), (10, 11)], "more than two chains");
        let strip = grid_without(3, 1, &[]);
        unchanged(&strip, &[(0, 1), (1, 2), (2, 3), (4, 5), (5, 6), (6, 7)], "the long sides of a strip");
        unchanged(&grid_without(1, 1, &[]), &[(0, 1), (2, 3)], "two edges of one quad");
        assert!(validate_bridge_edges(&strip, &[(0, 4), (3, 7)]).is_ok(), "the ends of a strip can close into a ring");
        assert!(validate_bridge_faces(&strip, &[0, 1]).is_err(), "faces that share an edge");
        // Two holes that touch at a vertex.
        let pinched = grid_without(4, 4, &[(1, 1), (2, 2)]);
        let border = border_edges(&pinched);
        let covered: usize = pinched.boundary_loops().iter().map(|l| l.len()).sum();
        assert!(covered < border.len(), "the border walk misses edges here");
        unchanged(&pinched, &border, "edges the border walk cannot reach");
        // Leaving out only the missed edge would bridge a pair the user did not select.
        let loops = pinched.boundary_loops();
        let walked = |l: &Vec<u32>| (0..l.len()).map(|i| epair(l[i], l[(i + 1) % l.len()])).collect::<Vec<_>>();
        let reached: HashSet<(u32, u32)> = loops.iter().flat_map(walked).collect();
        let missed = *border.iter().find(|&&(a, b)| !reached.contains(&epair(a, b))).unwrap();
        let ends: Vec<(u32, u32)> = loops.iter().take(2).filter_map(|l| walked(l).into_iter().find(|&(a, b)| border.iter().any(|&(x, y)| epair(x, y) == epair(a, b)))).collect();
        assert!(validate_bridge_edges(&pinched, &ends).is_ok());
        unchanged(&pinched, &[ends[0], ends[1], missed], "one edge the border walk misses");
        // Faces with different vertex counts used to be deleted without a bridge.
        let mixed = PolyMesh::new(
            vec![DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z, DVec3::Z + DVec3::X, DVec3::Z + DVec3::X + DVec3::Y, DVec3::Z + DVec3::Y],
            vec![vec![0, 1, 2], vec![3, 4, 5, 6]],
        );
        assert!(validate_bridge_faces(&mixed, &[0, 1]).is_err());
        assert_eq!(op_bridge_opts(&mixed, Some(&[0, 1]), None, &BridgeOpts::default()).f, mixed.f);
    }

    #[test]
    fn bridge_twist_taper_offset_smoothing_and_start_vertices() {
        let p = facing_rings(1.0, 1.0);
        let es = border_edges(&p);
        let run = |o: BridgeOpts| op_bridge_opts(&p, None, Some(&es), &o);

        let base = run(BridgeOpts { divisions: 1, ..Default::default() });
        assert_eq!(point_set(&base, 8), vec![(0, -1000, -1000), (0, -1000, 1000), (0, 1000, -1000), (0, 1000, 1000)]);
        let hard = base.edge_hard.as_ref().expect("smoothingAngle writes new edge hardness");
        assert!(hard.values().any(|&h| h) && hard.values().any(|&h| !h), "30 degrees keeps soft ring edges soft and hard corners hard");

        let sharp = run(BridgeOpts { divisions: 1, smoothing_angle: 0.0, ..Default::default() });
        assert!(sharp.edge_hard.as_ref().unwrap().values().all(|&h| h), "0 smoothing angle hardens every new edge");
        let smooth = run(BridgeOpts { divisions: 1, smoothing_angle: 180.0, ..Default::default() });
        assert!(smooth.edge_hard.as_ref().unwrap().values().all(|&h| !h), "180 smoothing angle keeps new edges soft");

        let offset = run(BridgeOpts { divisions: 1, bridge_offset: 1, ..Default::default() });
        assert_eq!(point_set(&offset, 8), vec![(0, -1000, 0), (0, 0, -1000), (0, 0, 1000), (0, 1000, 0)]);

        let blend_taper = run(BridgeOpts { divisions: 1, curve_type: 1, taper: 0.5, ..Default::default() });
        assert_eq!(
            point_set(&blend_taper, 8),
            vec![(0, -500, -500), (0, -500, 500), (0, 500, -500), (0, 500, 500)]
        );

        let blend_twist = run(BridgeOpts { divisions: 1, curve_type: 1, twist: 90.0, taper: 0.5, ..Default::default() });
        assert_eq!(
            point_set(&blend_twist, 8),
            vec![(0, -707, 0), (0, 0, -707), (0, 0, 707), (0, 707, 0)],
            "twist +90 pairs the next corner and rotates smooth offsets 45 degrees"
        );

        let linear_twist = run(BridgeOpts { divisions: 1, twist: 90.0, ..Default::default() });
        assert_eq!(point_set(&linear_twist, 8), vec![(0, -1000, 0), (0, 0, -1000), (0, 0, 1000), (0, 1000, 0)]);

        let smooth_dv2 = run(BridgeOpts { divisions: 2, curve_type: 1, ..Default::default() });
        let xs: Vec<f64> = smooth_dv2.v[8..].iter().map(|q| q.x).collect();
        assert!(xs.iter().any(|x| *x < -0.53 && *x > -0.57) && xs.iter().any(|x| *x > 0.53 && *x < 0.57), "smooth rows ease along the path: {xs:?}");
        let linear_dv2 = run(BridgeOpts { divisions: 2, ..Default::default() });
        assert!(linear_dv2.v[8..].iter().all(|q| (q.x.abs() - 2.0 / 3.0).abs() < 1e-9));

        let started = run(BridgeOpts { divisions: 1, start_vert1: 0, start_vert2: 6, ..Default::default() });
        assert!(point_set(&started, 8).contains(&(0, 0, 0)), "opposite start vertices pair opposite corners");
    }

    #[test]
    fn bridge_between_stacked_planes_that_face_the_same_way_is_not_crossed() {
        let square = [DVec3::ZERO, DVec3::Z, DVec3::Z + DVec3::X, DVec3::X];
        let v = square.iter().copied().chain(square.iter().map(|&p| p + DVec3::Y * 3.0)).collect();
        let p = PolyMesh::new(v, vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
        let r = op_bridge_opts(&p, None, Some(&border_edges(&p)), &BridgeOpts { divisions: 0, ..Default::default() });
        assert_eq!(r.f.len(), 6);
        for (a, b) in r.topo().edges.into_iter().filter(|&(a, b)| (a < 4) != (b < 4)) {
            assert!((r.v[a as usize].distance(r.v[b as usize]) - 3.0).abs() < 1e-9, "connector {a}-{b} crosses the tube");
        }
    }

    #[test]
    fn bridge_smooth_twist_uses_axis_rotation_direction() {
        let p = facing_rings(2.0, 1.0);
        let es = border_edges(&p);
        // Twist +90 on a 4-corner loop pairs each corner with the next corner around the axis.
        let r = op_bridge_opts(&p, None, Some(&es), &BridgeOpts { divisions: 1, curve_type: 1, twist: 90.0, ..Default::default() });
        assert_eq!(
            point_set(&r, 8),
            vec![(0, -2121, 0), (0, 0, -2121), (0, 0, 2121), (0, 2121, 0)],
        );
    }

    #[test]
    fn bridge_curve_mode_follows_curve_and_taper_ramp() {
        let p = facing_rings(1.0, 1.0);
        let es = border_edges(&p);
        let curve = Curve::new(vec![DVec3::new(-2.0, 0.0, 0.0), DVec3::new(0.0, 0.0, 2.0), DVec3::new(2.0, 0.0, 0.0)], 2, "open", "cv");
        let r = op_bridge_opts(&p, None, Some(&es), &BridgeOpts { divisions: 2, curve_type: 2, input_curve: Some(curve.clone()), ..Default::default() });
        assert_eq!(r.v.len(), 16);
        for (row, t) in [(0usize, 1.0 / 3.0), (1, 2.0 / 3.0)] {
            let pts = &r.v[8 + row * 4..8 + (row + 1) * 4];
            let c = pts.iter().copied().sum::<DVec3>() / 4.0;
            let (want, _) = curve.point_tangent(t);
            assert!((c - want).length() < 1e-4, "curve row {row} center {c:?} should lie on the input curve {want:?}");
        }
        // Maya 2020 curve mode rows for this arch (input curve connected to inputProfile): the section tilts with the tangent.
        let maya: [(f64, f64, f64); 8] = [
            (-0.2969, -1.0, 0.0009), (-1.0365, -1.0, 1.7769), (-1.0365, 1.0, 1.7769), (-0.2969, 1.0, 0.0009),
            (0.2969, -1.0, 0.0009), (1.0365, -1.0, 1.7769), (1.0365, 1.0, 1.7769), (0.2969, 1.0, 0.0009),
        ];
        let got: Vec<(i64, i64, i64)> = {
            let mut v: Vec<_> = r.v[8..].iter().map(|q| ((q.x * 1e2).round() as i64, (q.y * 1e2).round() as i64, (q.z * 1e2).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let want: Vec<(i64, i64, i64)> = {
            let mut v: Vec<_> = maya.iter().map(|&(x, y, z)| ((x * 1e2).round() as i64, (y * 1e2).round() as i64, (z * 1e2).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(got, want, "curve-mode rows match Maya");
        let ramp = op_bridge_opts(
            &p,
            None,
            Some(&es),
            &BridgeOpts { divisions: 3, curve_type: 1, taper: 1.0, taper_curve: vec![(0.0, 0.5, 1), (1.0, 2.0, 1)], ..Default::default() },
        );
        let base = op_bridge_opts(&p, None, Some(&es), &BridgeOpts { divisions: 3, curve_type: 1, taper: 1.0, ..Default::default() });
        for (row, factor) in [0.875, 1.25, 1.625].iter().enumerate() {
            let pts = &ramp.v[8 + row * 4..8 + (row + 1) * 4];
            let base_pts = &base.v[8 + row * 4..8 + (row + 1) * 4];
            let c = pts.iter().copied().sum::<DVec3>() / 4.0;
            for (q, b) in pts.iter().zip(base_pts) {
                assert!((( *q - c) - (*b - c) * factor).length() < 1e-9, "taper ramp row {row} scales the Blend offsets by {factor}");
            }
        }
    }

    #[test]
    fn bridge_blend_uses_maya_degree5_profile() {
        // Maya 2020 Smooth path reference: dv=2 rows sit at x = -0.5432 / +0.5432 on a 4-unit chord.
        let p = facing_rings(1.0, 1.0);
        let es = border_edges(&p);
        let r = op_bridge_opts(&p, None, Some(&es), &BridgeOpts { divisions: 2, curve_type: 1, ..Default::default() });
        let row_x = |row: usize| r.v[8 + row * 4].x;
        assert!((row_x(0) + 0.5432).abs() < 1e-3, "row 1 x = {}", row_x(0));
        assert!((row_x(1) - 0.5432).abs() < 1e-3, "row 2 x = {}", row_x(1));
    }

    #[test]
    fn bridge_blend_matches_maya_twist_and_taper_cases() {
        // Maya 2020 polyBridgeEdge references (probes: maya_bridge_cases_probe.py / maya_bridge_twist_probe.py).
        let p = facing_rings(1.0, 1.0);
        let es = border_edges(&p);
        let rounded = |m: &PolyMesh| -> Vec<(i64, i64, i64)> {
            let mut v: Vec<_> = m.v[8..].iter().map(|q| ((q.x * 1e4).round() as i64, (q.y * 1e4).round() as i64, (q.z * 1e4).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let want = |rows: &[&[(f64, f64, f64)]]| -> Vec<(i64, i64, i64)> {
            let mut v: Vec<_> = rows.iter().flat_map(|r| r.iter()).map(|&(x, y, z)| ((x * 1e4).round() as i64, (y * 1e4).round() as i64, (z * 1e4).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let run = |o: BridgeOpts| rounded(&op_bridge_opts(&p, None, Some(&es), &o));

        let dv2 = run(BridgeOpts { divisions: 2, curve_type: 1, ..Default::default() });
        assert_eq!(dv2, want(&[&[
            (-0.54321, -1.0, -1.0), (-0.54321, -1.0, 1.0), (-0.54321, 1.0, 1.0), (-0.54321, 1.0, -1.0),
            (0.54321, -1.0, -1.0), (0.54321, -1.0, 1.0), (0.54321, 1.0, 1.0), (0.54321, 1.0, -1.0),
        ]]));
        let tw30 = run(BridgeOpts { divisions: 2, curve_type: 1, twist: 30.0, ..Default::default() });
        assert_eq!(tw30, want(&[
            &[(-0.54321, -0.341549, -1.199541), (-0.54321, -1.199541, 0.341549), (-0.54321, 0.341549, 1.199541), (-0.54321, 1.199541, -0.341549)],
            &[(0.54321, 0.341549, -1.199541), (0.54321, -1.199541, -0.341549), (0.54321, -0.341549, 1.199541), (0.54321, 1.199541, 0.341549)],
        ]));
        let tp05 = run(BridgeOpts { divisions: 4, curve_type: 1, taper: 0.5, ..Default::default() });
        assert_eq!(tp05, want(&[
            &[(-1.05792, -0.65, -0.65), (-1.05792, -0.65, 0.65), (-1.05792, 0.65, 0.65), (-1.05792, 0.65, -0.65)],
            &[(-0.31744, -0.433333, -0.433333), (-0.31744, -0.433333, 0.433333), (-0.31744, 0.433333, 0.433333), (-0.31744, 0.433333, -0.433333)],
            &[(0.31744, -0.433333, -0.433333), (0.31744, -0.433333, 0.433333), (0.31744, 0.433333, 0.433333), (0.31744, 0.433333, -0.433333)],
            &[(1.05792, -0.65, -0.65), (1.05792, -0.65, 0.65), (1.05792, 0.65, 0.65), (1.05792, 0.65, -0.65)],
        ]));
        let tw60_tp2 = run(BridgeOpts { divisions: 3, curve_type: 1, twist: 60.0, taper: 2.0, ..Default::default() });
        assert_eq!(tw60_tp2, want(&[
            &[(-0.853516, 0.265165, -1.377838), (-0.853516, -1.377838, -0.265165), (-0.853516, -0.265165, 1.377838), (-0.853516, 1.377838, 0.265165)],
            &[(0.0, 1.0, -1.0), (0.0, -1.0, -1.0), (0.0, -1.0, 1.0), (0.0, 1.0, 1.0)],
            &[(0.853516, 1.377838, -0.265165), (0.853516, -0.265165, -1.377838), (0.853516, -1.377838, 0.265165), (0.853516, 0.265165, 1.377838)],
        ]));
        let dv5_tw90 = run(BridgeOpts { divisions: 5, curve_type: 1, twist: 90.0, ..Default::default() });
        assert_eq!(dv5_tw90, want(&[
            &[(-1.20216, -0.707107, -1.224745), (-1.20216, -1.224745, 0.707107), (-1.20216, 0.707107, 1.224745), (-1.20216, 1.224745, -0.707107)],
            &[(-0.54321, -0.366025, -1.366025), (-0.54321, -1.366025, 0.366025), (-0.54321, 0.366025, 1.366025), (-0.54321, 1.366025, -0.366025)],
            &[(0.0, 0.0, -1.414213), (0.0, -1.414213, 0.0), (0.0, 0.0, 1.414213), (0.0, 1.414213, 0.0)],
            &[(0.54321, 0.366025, -1.366025), (0.54321, -1.366025, -0.366025), (0.54321, -0.366025, 1.366025), (0.54321, 1.366025, 0.366025)],
            &[(1.20216, 0.707107, -1.224745), (1.20216, -1.224745, -0.707107), (1.20216, -0.707107, 1.224745), (1.20216, 1.224745, 0.707107)],
        ]));
    }

    #[test]
    fn bridge_reverse_offset_and_ngon_center_match_maya() {
        // Maya 2020 probes: maya_bridge_rev_probe.py (facing rings) and maya_bridge_poly_probe2.py (pentagon loop).
        let p = facing_rings(1.0, 1.0);
        let es = border_edges(&p);
        let rounded = |m: &PolyMesh, scale: f64| -> Vec<(i64, i64, i64)> {
            let mut v: Vec<_> = m.v[8..].iter().map(|q| ((q.x * scale).round() as i64, (q.y * scale).round() as i64, (q.z * scale).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let want = |rows: &[&[(f64, f64, f64)]], scale: f64| -> Vec<(i64, i64, i64)> {
            let mut v: Vec<_> = rows.iter().flat_map(|r| r.iter()).map(|&(x, y, z)| ((x * scale).round() as i64, (y * scale).round() as i64, (z * scale).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let run = |o: BridgeOpts| rounded(&op_bridge_opts(&p, None, Some(&es), &o), 1e3);

        let bo_rev0 = run(BridgeOpts { divisions: 2, curve_type: 1, bridge_offset: 1, ..Default::default() });
        assert_eq!(bo_rev0, want(&[
            &[(-0.543, -0.333, -1.0), (-0.543, -1.0, 0.333), (-0.543, 0.333, 1.0), (-0.543, 1.0, -0.333)],
            &[(0.543, 0.333, -1.0), (0.543, -1.0, -0.333), (0.543, -0.333, 1.0), (0.543, 1.0, 0.333)],
        ], 1e3));
        let bo_rev1 = run(BridgeOpts { divisions: 2, curve_type: 1, bridge_offset: 1, reverse: true, ..Default::default() });
        assert_eq!(bo_rev1, want(&[
            &[(-0.543, -1.0, -0.333), (-0.543, -0.333, 1.0), (-0.543, 1.0, 0.333), (-0.543, 0.333, -1.0)],
            &[(0.543, -1.0, 0.333), (0.543, 0.333, 1.0), (0.543, 1.0, -0.333), (0.543, -0.333, -1.0)],
        ], 1e3));
        let tw_rev1 = run(BridgeOpts { divisions: 2, curve_type: 1, twist: 30.0, reverse: true, ..Default::default() });
        assert_eq!(tw_rev1, want(&[
            &[(-0.543, -1.2, -0.342), (-0.543, -0.342, 1.2), (-0.543, 1.2, 0.342), (-0.543, 0.342, -1.2)],
            &[(0.543, -1.2, 0.342), (0.543, 0.342, 1.2), (0.543, 1.2, -0.342), (0.543, -0.342, -1.2)],
        ], 1e3));
        let tw_bo_rev1 = run(BridgeOpts { divisions: 2, curve_type: 1, twist: 30.0, bridge_offset: 1, reverse: true, ..Default::default() });
        assert_eq!(tw_bo_rev1, want(&[
            &[(-0.543, -0.573, -0.114), (-0.543, -0.114, 0.573), (-0.543, 0.573, 0.114), (-0.543, 0.114, -0.573)],
            &[(0.543, 0.114, 0.573), (0.543, 0.573, -0.114), (0.543, -0.114, -0.573), (0.543, -0.573, 0.114)],
        ], 1e3));

        // Regular pentagon loops: Maya's loop centre is the per-axis mean of the two smallest + two largest coordinates.
        let ring = |cx: f64| -> Vec<DVec3> {
            (0..5).map(|i| {
                let a = 0.3 + std::f64::consts::TAU * i as f64 / 5.0;
                DVec3::new(cx, a.cos(), a.sin())
            }).collect()
        };
        let mut verts = ring(-2.0);
        let mut target = ring(2.0);
        target.reverse();
        verts.extend(target);
        let pent = PolyMesh::new(verts, vec![vec![0, 1, 2, 3, 4], vec![5, 6, 7, 8, 9]]);
        let pes = border_edges(&pent);
        assert_eq!(pes.len(), 10);
        let r = op_bridge_opts(&pent, None, Some(&pes), &BridgeOpts { divisions: 1, curve_type: 1, twist: 30.0, ..Default::default() });
        let got: Vec<(i64, i64, i64)> = {
            let mut v: Vec<_> = r.v[10..].iter().map(|q| ((q.x * 1e3).round() as i64, (q.y * 1e3).round() as i64, (q.z * 1e3).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(got, want(&[&[
            (0.0, 0.01356, 0.96331), (0.0, 0.92266, 0.28293), (0.0, 0.55651, -0.79193), (0.0, -0.57888, -0.77585), (0.0, -0.91445, 0.30895),
        ]], 1e3));
    }

    #[test]
    fn bridge_partial_chain_follows_maya_implied_curve() {
        // Maya 2020 probes (maya_bridge_chain_probe.py / maya_bridge_chain_probe2.py).
        let ctrl_err = |p: &PolyMesh, es: &[(u32, u32)], want: [(f64, f64, f64); 6]| {
            let g = bridge_guide(p, None, Some(es)).expect("bridge guide");
            let c = bridge_controls(g.cs, g.ct, g.ns, g.nt);
            for (got, w) in c.iter().zip(want) {
                assert!(got.distance(DVec3::new(w.0, w.1, w.2)) < 1e-3, "control {got:?} vs {w:?}");
            }
        };
        // Two horizontal quads with one facing border edge each: the curve leaves in-plane, not along the loop normal.
        let horiz = PolyMesh::new(
            vec![
                DVec3::new(-3.0, 0.0, 1.0), DVec3::new(-1.0, 0.0, 1.0), DVec3::new(-1.0, 0.0, -1.0), DVec3::new(-3.0, 0.0, -1.0),
                DVec3::new(1.0, 1.5, 1.0), DVec3::new(3.0, 1.5, 1.0), DVec3::new(3.0, 1.5, -1.0), DVec3::new(1.0, 1.5, -1.0),
            ],
            vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        );
        let es = [(1u32, 2u32), (7u32, 4u32)];
        ctrl_err(&horiz, &es, [(-1.0, 0.0, 0.0), (-0.375, 0.0, 0.0), (0.25, 0.0, 0.0), (-0.25, 1.5, 0.0), (0.375, 1.5, 0.0), (1.0, 1.5, 0.0)]);
        let r = op_bridge_opts(&horiz, None, Some(&es), &BridgeOpts { divisions: 4, curve_type: 1, ..Default::default() });
        let got: Vec<(i64, i64, i64)> = {
            let mut v: Vec<_> = r.v[8..].iter().map(|q| ((q.x * 1e4).round() as i64, (q.y * 1e4).round() as i64, (q.z * 1e4).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let want: [(f64, f64, f64); 8] = [
            (-0.44016, 0.08688, 1.0), (-0.44016, 0.08688, -1.0), (-0.10712, 0.47616, 1.0), (-0.10712, 0.47616, -1.0),
            (0.10712, 1.02384, 1.0), (0.10712, 1.02384, -1.0), (0.44016, 1.41312, 1.0), (0.44016, 1.41312, -1.0),
        ];
        let mut want_v: Vec<_> = want.iter().map(|&(x, y, z)| ((x * 1e4).round() as i64, (y * 1e4).round() as i64, (z * 1e4).round() as i64)).collect();
        want_v.sort_unstable();
        assert_eq!(got, want_v, "dv=4 Blend rows match Maya");
        // Two-edge corner chains: the guide direction averages the selected edges' outward directions.
        let corner = [(0u32, 1u32), (1, 2), (6, 7), (7, 4)];
        ctrl_err(&horiz, &corner, [(-1.5, 0.0, 0.5), (-0.8813, 0.0, 1.1187), (-0.2626, 0.0, 1.7374), (0.2626, 1.5, -1.7374), (0.8813, 1.5, -1.1187), (1.5, 1.5, -0.5)]);

        // Two vertical quads with horizontal border edges: source leaves downward, target upward (toward the other chain).
        let vert = PolyMesh::new(
            vec![
                DVec3::new(-2.0, -1.0, 1.0), DVec3::new(-2.0, -1.0, -1.0), DVec3::new(-2.0, 1.0, -1.0), DVec3::new(-2.0, 1.0, 1.0),
                DVec3::new(2.0, 0.5, 1.0), DVec3::new(2.0, 0.5, -1.0), DVec3::new(2.0, 2.5, -1.0), DVec3::new(2.0, 2.5, 1.0),
            ],
            vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]],
        );
        let es = [(2u32, 3u32), (4u32, 5u32)];
        ctrl_err(&vert, &es, [(-2.0, 1.0, 0.0), (-2.0, -0.0078, 0.0), (-2.0, -1.0156, 0.0), (2.0, 2.5156, 0.0), (2.0, 1.5078, 0.0), (2.0, 0.5, 0.0)]);
    }

    #[test]
    fn bridge_edges_all_and_partial_chains() {
        let p = two_quads();
        let topo = p.topo();
        let border: Vec<(u32, u32)> = topo.edges.iter().enumerate().filter(|(e, _)| topo.edge_faces[*e].len() == 1).map(|(_, &e)| e).collect();
        assert_eq!(border.len(), 8);
        // all border edges: two full loops, 4 bridge quads
        let r = op_bridge(&p, None, Some(&border), 0);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (8, 12, 6));
        // two chains of contiguous edges on opposite loops: 2 quads sharing a connector
        let left_loop = p.boundary_loops().into_iter().find(|l| l.iter().all(|&v| p.v[v as usize].x < 2.0)).unwrap();
        let right_loop = p.boundary_loops().into_iter().find(|l| l.iter().all(|&v| p.v[v as usize].x > 2.0)).unwrap();
        let chain = |l: &[u32]| -> Vec<(u32, u32)> { (0..2).map(|i| (l[i], l[(i + 1) % l.len()])).collect() };
        let mut sel = chain(&left_loop);
        sel.extend(chain(&right_loop));
        let r = op_bridge(&p, None, Some(&sel), 0);
        assert_eq!(r.f.len(), 4, "two partial chains bridge with two quads");
        assert_eq!(r.v.len(), 8);
        assert_eq!(r.topo().edges.len(), 11, "adjacent bridge quads share the connector edge");
        // one edge from each loop: one quad using the existing four vertices
        let pair = [(left_loop[0], left_loop[1]), (right_loop[3], right_loop[0])];
        let r = op_bridge(&p, None, Some(&pair), 0);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (8, 10, 3));
        // one intermediate row, like Maya's default polyBridgeEdge
        let r = op_bridge(&p, None, Some(&pair), 1);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (10, 13, 4));
        // invalid selections: interior edges, one loop only, unequal counts
        let cube = primitives::cube(1.0, 1.0, 1.0, 1, 1, 1);
        let ct = cube.topo();
        assert!(validate_bridge_edges(&cube, &[ct.edges[0]]).is_err());
        assert!(validate_bridge_edges(&p, &chain(&left_loop)).is_err());
        assert!(validate_bridge_edges(&p, &[(left_loop[0], left_loop[1])]).is_err());
    }

    #[test]
    fn delete_edge_cleans_winged_vertices_only_when_requested() {
        let cube = primitives::cube(1.0, 1.0, 1.0, 1, 1, 1);
        let topo = cube.topo();
        let e = topo.edges[0];
        let r = op_delete_edges(&cube, &[e], false);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (8, 11, 5));
        let r = op_delete_edges(&cube, &[e], true);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (6, 9, 5));
        // border edges are never deleted by polyDelEdge
        let plane = primitives::plane(1.0, 1.0, 1, 1);
        let topo = plane.topo();
        let border = topo.edges[0];
        let r = op_delete_edges(&plane, &[border], true);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (4, 4, 1));
    }

    #[test]
    fn delete_vertex_only_removes_winged_vertices() {
        // quad corner is winged: the quad becomes a triangle
        let quad = primitives::plane(1.0, 1.0, 1, 1);
        let r = op_delete_vertices(&quad, &[0]);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (3, 3, 1));
        // cube corners have three edges: polyDelVertex leaves them alone
        let cube = primitives::cube(1.0, 1.0, 1.0, 1, 1, 1);
        let r = op_delete_vertices(&cube, &[0]);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (8, 12, 6));
        // interior grid vertex has four edges: unchanged; corner is winged
        let grid = primitives::plane(1.0, 1.0, 2, 2);
        let center = (0..grid.v.len()).find(|&i| grid.v[i].length() < 1e-9).unwrap() as u32;
        let r = op_delete_vertices(&grid, &[center]);
        assert_eq!(r.v.len(), 9);
        let corner = (0..grid.v.len()).find(|&i| grid.v[i].x < -0.49 && grid.v[i].z < -0.49).unwrap() as u32;
        let r = op_delete_vertices(&grid, &[corner]);
        assert_eq!((r.v.len(), r.topo().edges.len(), r.f.len()), (8, 11, 4));
    }
}

#[cfg(test)]
mod border_loop_tests {
    use super::*;

    #[test]
    fn border_edge_selects_the_whole_rim() {
        // issue #27: an open cylinder's rim
        let mut pm = crate::primitives::generate("polyCylinder", &Default::default()).unwrap();
        let top = (0..pm.f.len()).find(|&f| pm.f[f].len() > 4 && pm.face_normal(f).y > 0.5).unwrap();
        pm.f.remove(top);
        let topo = pm.topo();
        let e = (0..topo.edges.len()).find(|&e| topo.edge_faces[e].len() == 1).unwrap();
        let (a, b) = topo.edges[e];
        let l = edge_loop(&pm, &topo, a, b);
        assert_eq!(l.len(), 20, "the full 20-edge rim");
        assert!(l.iter().all(|&(x, y)| topo.edge(x, y).is_some_and(|e| topo.edge_faces[e].len() == 1)));
        let path = edge_loop_path(&topo, l[0], l[10]).unwrap();
        assert_eq!(path.first(), Some(&l[0]));
        assert_eq!(path.last(), Some(&l[10]));
        assert_eq!(path.len(), 11);
        // a closed loop takes the shorter arc, not the long way around
        assert_eq!(edge_loop_path(&topo, l[0], l[2]).unwrap().len(), 3);
    }
}

#[cfg(test)]
mod bevel_uv_tests {
    use super::*;

    fn face_area3(m: &PolyMesh, fi: usize) -> f64 {
        let f = &m.f[fi];
        let n = m.face_normal(fi);
        let mut s = DVec3::ZERO;
        for i in 0..f.len() {
            s += m.v[f[i] as usize].cross(m.v[f[(i + 1) % f.len()] as usize]);
        }
        (s.dot(n) * 0.5).abs()
    }

    fn uv_area(m: &PolyMesh, fi: usize) -> Option<f64> {
        let u = m.face_uv(fi)?;
        if u.len() != m.f[fi].len() {
            return None;
        }
        let mut a = 0.0;
        for i in 0..u.len() {
            let p = u[i];
            let q = u[(i + 1) % u.len()];
            a += p.x * q.y - q.x * p.y;
        }
        Some(a * 0.5)
    }

    fn assert_no_bad_uvs(o: &OpOut, label: &str) {
        for fi in 0..o.mesh.f.len() {
            if face_area3(&o.mesh, fi) <= 1e-9 {
                continue;
            }
            match uv_area(&o.mesh, fi) {
                None => panic!("{label}: face {fi} has no UVs"),
                Some(a) if a.abs() <= 1e-9 => panic!("{label}: face {fi} collapsed in UV"),
                Some(a) if a < 0.0 => panic!("{label}: face {fi} flipped in UV"),
                _ => {}
            }
        }
    }

    fn corner_edges(pm: &PolyMesh, c: DVec3) -> Vec<(u32, u32)> {
        let topo = pm.topo();
        let vi = pm
            .v
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.distance_squared(c).total_cmp(&b.1.distance_squared(c)))
            .unwrap()
            .0;
        topo.vert_edges[vi].iter().map(|&e| topo.edges[e]).collect()
    }

    #[test]
    fn bevel_corner_patch_uvs_never_collapse_or_flip() {
        let pm = crate::primitives::generate("polyCube", &Default::default()).unwrap();
        for s in [1usize, 4, 9, 12] {
            for &x in &[-0.5f64, 0.5] {
                for &y in &[-0.5f64, 0.5] {
                    for &z in &[-0.5f64, 0.5] {
                        let e = corner_edges(&pm, DVec3::new(x, y, z));
                        let o = op_bevel_params(&pm, &e, &BevelParams { segments: s, ..Default::default() });
                        assert_no_bad_uvs(&o, &format!("3-edge S{s} corner ({x},{y},{z})"));
                    }
                }
            }
        }
        let all: Vec<(u32, u32)> = pm.topo().edges.clone();
        for s in [1usize, 2, 4, 9] {
            let o = op_bevel_params(&pm, &all, &BevelParams { segments: s, fraction: 0.15, ..Default::default() });
            assert_no_bad_uvs(&o, &format!("all-edge S{s}"));
        }
        for s in [1usize, 6, 10] {
            let o = op_bevel_params(&pm, &all, &BevelParams { segments: s, fraction: 0.5, ..Default::default() });
            assert_no_bad_uvs(&o, &format!("all-edge S{s} F0.5"));
        }
        let box_mesh = crate::primitives::cube(2.0, 1.0, 0.6, 1, 1, 1);
        let box_edges: Vec<(u32, u32)> = box_mesh.topo().edges.clone();
        let o = op_bevel_params(&box_mesh, &box_edges, &BevelParams { segments: 4, fraction: 0.2, ..Default::default() });
        assert_no_bad_uvs(&o, "box all-edge S4");
        let cyl = crate::primitives::generate("polyCylinder", &Default::default()).unwrap();
        let topo = cyl.topo();
        let mut rim = Vec::new();
        for ei in 0..topo.edges.len() {
            let fs = &topo.edge_faces[ei];
            if fs.len() == 2 && cyl.face_normal(fs[0]).dot(cyl.face_normal(fs[1])) < 0.5 {
                rim.push(topo.edges[ei]);
            }
        }
        if !rim.is_empty() {
            let o = op_bevel_params(&cyl, &rim, &BevelParams { segments: 4, fraction: 0.2, ..Default::default() });
            assert_no_bad_uvs(&o, "cylinder rim S4");
        }
    }

    #[test]
    fn sharp_all_edge_cube_uses_inset_chamfer_corner_topology() {
        let pm = crate::primitives::generate("polyCube", &Default::default()).unwrap();
        let all: Vec<(u32, u32)> = pm.topo().edges.clone();
        let p = BevelParams { fraction: 0.2, segments: 1, chamfer: false, ..Default::default() };
        let o = op_bevel_params(&pm, &all, &p);
        // 6 inset faces + 12 edges x 2 chart halves + 8 corners x 3 chart triangles.
        assert_eq!(o.mesh.f.len(), 54);
        for fi in 0..o.mesh.f.len() {
            assert!(face_area3(&o.mesh, fi) > 1e-9, "sharp face {fi} collapsed in 3D");
            let a = uv_area(&o.mesh, fi).unwrap_or_else(|| panic!("sharp face {fi} has no UVs"));
            assert!(a > 1e-9, "sharp face {fi} collapsed in UV");
        }
        for (seg, faces, verts) in [(1usize, 54usize, 56usize), (2, 54, 56), (3, 150, 152), (4, 150, 152)] {
            let o = op_bevel_params(
                &pm,
                &all,
                &BevelParams { fraction: 0.5, segments: seg, chamfer: false, ..Default::default() },
            );
            assert_eq!(o.mesh.f.len(), faces, "sharp all-edge S{seg} face count");
            assert_eq!(o.mesh.v.len(), verts, "sharp all-edge S{seg} vert count");
            assert_no_bad_uvs(&o, &format!("sharp all-edge S{seg} F0.5"));
        }
        let bm = crate::primitives::cube(2.0, 1.0, 0.6, 1, 1, 1);
        let be: Vec<(u32, u32)> = bm.topo().edges.clone();
        let o = op_bevel_params(&bm, &be, &BevelParams { fraction: 0.2, segments: 1, chamfer: false, ..Default::default() });
        assert_eq!(o.mesh.f.len(), 54);
        assert_no_bad_uvs(&o, "box sharp all-edge");
        let ce = corner_edges(&pm, DVec3::new(0.5, 0.5, 0.5));
        let o = op_bevel_params(&pm, &ce, &BevelParams { fraction: 0.2, segments: 1, chamfer: false, ..Default::default() });
        assert_no_bad_uvs(&o, "3-edge sharp corner");
    }
}

#[cfg(test)]
mod bevel_shape_tests {
    use super::*;

    fn prim(ty: &str, json: &str) -> PolyMesh {
        crate::primitives::generate(ty, &serde_json::from_str::<serde_json::Map<_, _>>(json).unwrap()).unwrap()
    }

    fn meshes() -> Vec<(&'static str, PolyMesh)> {
        vec![
            ("cube", prim("polyCube", "{}")),
            ("sphere", prim("polySphere", r#"{"subdivisionsAxis":8,"subdivisionsHeight":6}"#)),
            ("cylinder", prim("polyCylinder", r#"{"subdivisionsAxis":8}"#)),
            ("capped cylinder", prim("polyCylinder", r#"{"subdivisionsAxis":6,"subdivisionsCaps":1}"#)),
            ("ringed cylinder", prim("polyCylinder", r#"{"subdivisionsAxis":4,"subdivisionsCaps":2}"#)),
            ("prism", prim("polyPrism", "{}")),
            ("square cone", prim("polyCone", r#"{"subdivisionsAxis":4}"#)),
            ("cone", prim("polyCone", r#"{"subdivisionsAxis":8}"#)),
            ("torus", prim("polyTorus", r#"{"subdivisionsAxis":8,"subdivisionsHeight":6}"#)),
            ("icosahedron", prim("polyPlatonic", r#"{"primitive":2}"#)),
            ("grid", prim("polyPlane", r#"{"subdivisionsWidth":3,"subdivisionsHeight":3}"#)),
        ]
    }

    /// One edge, a face's border, the edges at one vertex, and the whole object.
    fn selections(m: &PolyMesh) -> Vec<(&'static str, Vec<(u32, u32)>)> {
        let t = m.topo();
        let inner: Vec<(u32, u32)> = (0..t.edges.len()).filter(|&e| t.edge_faces[e].len() == 2).map(|e| t.edges[e]).collect();
        let f = &m.f[0];
        let v = inner[0].0;
        vec![
            ("one edge", vec![inner[0]]),
            ("face border", (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])).collect()),
            ("one vertex", inner.iter().copied().filter(|&(a, b)| a == v || b == v).collect()),
            ("object", t.edges.clone()),
        ]
    }

    /// Manifold, as open as the input, and with no collapsed, duplicated or folded part.
    fn check(out: &PolyMesh, src: &PolyMesh) -> Result<(), String> {
        let mut dir: HashSet<(u32, u32)> = HashSet::new();
        for f in &out.f {
            if (0..f.len()).any(|i| !dir.insert((f[i], f[(i + 1) % f.len()]))) {
                return Err(format!("{f:?} reuses an edge"));
            }
        }
        if out.boundary_loops().len() != src.boundary_loops().len() {
            return Err("holes".into());
        }
        if !bevel_is_sound(out, src) {
            return Err("collapsed or folded faces".into());
        }
        match (0..out.f.len()).find(|&f| out.face_uv(f).is_none_or(|u| u.len() != out.f[f].len())) {
            Some(f) => Err(format!("face {f} has no UVs")),
            None => Ok(()),
        }
    }

    /// The menu's bevel on shapes other than a cube: selections whose insets would pass each
    /// other, corners sharper than a cube's or with more edges, and Chamfer Off.
    #[test]
    fn bevel_stays_clean_on_every_shape_and_width() {
        let mut bad = vec![];
        for (name, m) in meshes() {
            for (set, edges) in selections(&m) {
                for fraction in [0.1, 0.5, 0.8, 1.0] {
                    for segments in [1, 2, 3, 6] {
                        for depth in [1.0, 0.0] {
                            for chamfer in [true, false] {
                                for merge_vertices in [true, false] {
                                    let p = BevelParams { fraction, segments, depth, chamfer, merge_vertices, merge_vertex_tolerance: 1e-4, ..Default::default() };
                                    if let Err(e) = check(&op_bevel_params(&m, &edges, &p).mesh, &m) {
                                        bad.push(format!("{name}, {set}: f{fraction} sg{segments} d{depth} chamfer {chamfer} merge {merge_vertices}: {e}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
    }

    /// An equilateral triangle's insets meet at a third of its side, not at half.
    #[test]
    fn bevel_width_stops_before_a_face_turns_inside_out() {
        let m = prim("polyPlatonic", r#"{"primitive":2}"#);
        let f = m.f[0].clone();
        let border: Vec<(u32, u32)> = (0..3).map(|i| (f[i], f[(i + 1) % 3])).collect();
        let side = m.v[f[0] as usize].distance(m.v[f[1] as usize]);
        for (fraction, want) in [(0.2, 0.2), (0.5, 0.33), (1.0, 0.33)] {
            let (w, _) = bevel_widths(&m, &border, &BevelParams { fraction, ..Default::default() });
            for v in &f {
                assert!((w[v] / side - want).abs() < 1e-6, "fraction {fraction}: {} of the side, want {want}", w[v] / side);
            }
            // face 0 shrinks but keeps facing out
            let out = op_bevel_params(&m, &border, &BevelParams { fraction, ..Default::default() }).mesh;
            assert!(out.face_normal(0).normalize().dot(m.face_normal(0).normalize()) > 0.999, "fraction {fraction}");
        }
        // an absolute offset is taken as given
        let abs = BevelParams { offset_as_fraction: false, offset: 0.7, ..Default::default() };
        assert!(bevel_widths(&m, &border, &abs).0.values().all(|&w| w == 0.7));
    }

    /// Chamfer Off only splits faces: a solid with flat faces keeps its volume and corners, and
    /// every new face lies in an old one, with the UVs that face has there.
    #[test]
    fn chamfer_off_keeps_the_surface_and_its_uvs() {
        for (name, m) in meshes().into_iter().filter(|(n, _)| !["sphere", "torus", "grid"].contains(n)) {
            for (set, edges) in selections(&m) {
                for segments in [1, 3, 4] {
                    let what = format!("{name}, {set}, {segments} segments");
                    let p = BevelParams { fraction: 0.3, segments, chamfer: false, ..Default::default() };
                    let out = op_bevel_params(&m, &edges, &p).mesh;
                    assert!((out.signed_volume() - m.signed_volume()).abs() < 1e-9, "{what}: volume");
                    assert!(m.v.iter().all(|v| out.v.iter().any(|q| q.distance(*v) < 1e-9)), "{what}: lost a corner");
                    for (fi, f) in out.f.iter().enumerate() {
                        let on = |s: usize| {
                            let n = m.face_normal(s).normalize();
                            n.dot(face_normal_area2(&out.v, f).0) > 1.0 - 1e-9 && f.iter().all(|&v| n.dot(out.v[v as usize] - m.v[m.f[s][0] as usize]).abs() < 1e-9)
                        };
                        let uv = out.face_uv(fi).unwrap();
                        // coplanar faces (a cylinder's cap rings) may each hold it
                        let ok = (0..m.f.len()).filter(|&s| on(s)).any(|s| {
                            f.iter().zip(uv).all(|(&v, u)| face_project_uv(&m, s, out.v[v as usize]).unwrap().distance(*u) < 1e-6)
                        });
                        assert!(ok, "{what}: face {fi} {f:?} left the surface or its UVs");
                    }
                }
            }
        }
    }

    /// The same bevel gives the same mesh every time.
    #[test]
    fn bevel_does_not_depend_on_hash_order() {
        let m = prim("polyCube", "{}");
        let border = &selections(&m)[1].1;
        let p = BevelParams { fraction: 0.2, segments: 3, ..Default::default() };
        let first = op_bevel_params(&m, border, &p).mesh;
        for _ in 0..20 {
            let again = op_bevel_params(&m, border, &p).mesh;
            assert_eq!((&again.v, &again.f, &again.uv), (&first.v, &first.f, &first.uv));
        }
        // the strips' UVs too, where no corner patch is in play
        let m = prim("polyPlatonic", r#"{"primitive":3}"#);
        let e = [m.topo().edges[0]];
        let first = op_bevel_params(&m, &e, &p).mesh;
        for _ in 0..20 {
            assert_eq!(op_bevel_params(&m, &e, &p).mesh.uv, first.uv);
        }
    }

    fn grid(w: usize, h: usize) -> PolyMesh {
        prim("polyPlane", &format!(r#"{{"width":{w},"height":{h},"subdivisionsWidth":{w},"subdivisionsHeight":{h}}}"#))
    }

    fn at(m: &PolyMesh, x: f64, y: f64, z: f64) -> u32 {
        m.v.iter().position(|p| p.distance(DVec3::new(x, y, z)) < 1e-9).unwrap() as u32
    }

    /// Later history nodes store vertex numbers, so a Chamfer Off bevel that was fine before
    /// keeps its numbering: moved points first, the shared corner after them.
    #[test]
    fn chamfer_off_keeps_the_vertex_order_of_a_plain_edge() {
        let c = prim("polyCube", "{}");
        let out = op_bevel_params(&c, &[(0, 1)], &BevelParams { chamfer: false, ..Default::default() }).mesh;
        assert_eq!(out.v.len(), 12);
        assert_eq!(out.v[..6], c.v[2..]);
        assert!(out.v[6..10].iter().all(|p| !c.v.contains(p)));
        assert!(out.v[10..].iter().all(|p| *p == c.v[0] || *p == c.v[1]));
    }

    /// What is wrong elsewhere in the mesh doesn't change a bevel.
    #[test]
    fn bevel_ignores_defects_it_did_not_make() {
        let c = prim("polyCube", "{}");
        let mut two = c.clone();
        two.v.extend(c.v.iter().map(|p| *p + DVec3::X));
        two.f.extend(c.f.iter().map(|f| f.iter().map(|v| v + 8).collect::<Vec<_>>()));
        two.uv = None;
        let top: Vec<(u32, u32)> = c.topo().edges.into_iter().filter(|&(a, b)| c.v[a as usize].y > 0.4 && c.v[b as usize].y > 0.4).collect();
        let p = BevelParams { merge_vertices: true, merge_vertex_tolerance: 1e-4, ..Default::default() };
        assert_eq!(op_bevel_params(&c, &top, &p).mesh.v.len(), 9, "a pyramid");
        assert_eq!(op_bevel_params(&two, &top, &p).mesh.v.len(), 9 + 8);
    }

    /// Two corners held back by their neighbours also hold back the corner between them.
    #[test]
    fn narrowed_corners_narrow_the_one_between() {
        let m = grid(6, 6);
        let v = |x: i32, y: i32| at(&m, x as f64 - 3.0, 0.0, y as f64 - 3.0);
        let edges = [(v(1, 1), v(1, 2)), (v(1, 1), v(2, 1)), (v(1, 3), v(1, 4)), (v(3, 1), v(4, 1))];
        for fraction in [0.8, 0.95] {
            let out = op_bevel_params(&m, &edges, &BevelParams { fraction, ..Default::default() }).mesh;
            for f in &out.f {
                for i in 0..f.len() {
                    let [a, b, c] = [0, 1, 2].map(|k| out.v[f[(i + k) % f.len()] as usize]);
                    assert!((b - a).cross(c - b).y > -1e-9, "fraction {fraction}: {f:?} turns back at {b}");
                }
            }
        }
    }

    /// Chamfer Off on open meshes: nothing is cut away at the border, and holes stay holes.
    #[test]
    fn chamfer_off_keeps_borders_and_holes() {
        let area = |m: &PolyMesh| m.f.iter().map(|f| face_normal_area2(&m.v, f).1 * 0.5).sum::<f64>();
        let m = op_triangulate(&grid(2, 1), None);
        let edge = (at(&m, 0.0, 0.0, -0.5), at(&m, 0.0, 0.0, 0.5));
        let mut open = prim("polyCube", "{}");
        open.f.remove(1);
        if let Some(uv) = &mut open.uv {
            uv.remove(1);
        }
        let rest = { let t = open.topo(); (0..t.edges.len()).filter(|&e| t.edge_faces[e].len() == 2).map(|e| t.edges[e]).collect::<Vec<_>>() };
        for segments in [1, 4] {
            let p = BevelParams { fraction: 0.3, segments, chamfer: false, ..Default::default() };
            assert!((area(&op_bevel_params(&m, &[edge], &p).mesh) - 2.0).abs() < 1e-9);
            let out = op_bevel_params(&open, &rest, &p).mesh;
            assert_eq!(out.boundary_loops().len(), 1);
            assert!((area(&out) - 5.0).abs() < 1e-9);
        }
        let on = op_bevel_params(&open, &rest, &BevelParams { fraction: 0.3, ..Default::default() }).mesh;
        assert_eq!(on.boundary_loops().len(), 1, "Chamfer On keeps the hole too");
    }

    /// Two faces that share two edges: each strip takes the UVs of its own edge.
    #[test]
    fn chamfer_off_strip_uvs_follow_the_bevelled_half() {
        let v = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 0.0, 1.0), (0.0, 0.0, 1.0), (0.0, 0.0, -1.0), (1.0, 0.0, -1.0), (0.4, 0.0, 0.0)];
        let mut m = PolyMesh::new(v.iter().map(|&(x, y, z)| DVec3::new(x, y, z)).collect(), vec![vec![6, 0, 3, 2, 1], vec![0, 6, 1, 5, 4]]);
        m.uv = Some(m.f.iter().map(|f| Some(f.iter().map(|&i| DVec2::new(m.v[i as usize].x, -m.v[i as usize].z)).collect())).collect());
        for edge in [(0, 6), (1, 6)] {
            let out = op_bevel_params(&m, &[edge], &BevelParams { fraction: 0.3, segments: 4, chamfer: false, ..Default::default() }).mesh;
            for (fi, f) in out.f.iter().enumerate() {
                for (&i, u) in f.iter().zip(out.face_uv(fi).unwrap()) {
                    let p = out.v[i as usize];
                    assert!(u.distance(DVec2::new(p.x, -p.z)) < 1e-9, "edge {edge:?}, face {fi}: {p} has {u}");
                }
            }
        }
    }
}
