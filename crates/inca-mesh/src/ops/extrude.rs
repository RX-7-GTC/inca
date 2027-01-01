//! Face and edge extrusion as in-place appends. Ports of `inca_core::mesh::{op_extrude_faces,
//! op_extrude_edges}`: the same new vertices, faces, positions (bit for bit), UVs and materials, in the
//! same order. Old vertex and face ids stay valid; new ones are appended.

use super::{face_ok, newell};
use crate::{BitSet, FaceId, HalfEdgeId, MatId, Mesh, VertId};
use glam::{DVec2, DVec3};
use std::collections::HashMap;

/// Parameters of `extrude_faces` (`inca_core::mesh::ExtrudeParams`).
#[derive(Clone, Debug)]
pub struct ExtrudeParams {
    /// distance along the averaged region normal at each vertex
    pub local_translate_z: f64,
    pub translate: DVec3,
    /// pull towards (positive) the region's vertex centroid
    pub offset: f64,
    /// rings of side faces (at least 1)
    pub divisions: u32,
    /// extrude the faces as one region (true) or each on its own
    pub keep_faces_together: bool,
}

impl Default for ExtrudeParams {
    fn default() -> Self {
        ExtrudeParams { local_translate_z: 0.0, translate: DVec3::ZERO, offset: 0.0, divisions: 1, keep_faces_together: true }
    }
}

/// A region border side: corner `a -> b` of region face `f`, plus what its side walls copy from `f`.
struct Side {
    a: VertId,
    b: VertId,
    /// UVs at the first corners of `f` at `a` and at `b` (the old op looks corners up by position)
    uv: Option<[DVec2; 2]>,
    mat: MatId,
}

/// Extrude faces (dead or out-of-range ids are ignored). Per region (all faces, or each face alone
/// unless `keep_faces_together`): one ring of new vertices per division, in ascending order of the
/// region's vertex ids, then one side quad per border corner (a corner whose reverse no region face
/// has), in region face and corner order, copying that face's corner UVs and material. Finally the
/// region faces move onto the last ring in place, keeping their ids, corners and UVs. Inner region
/// vertices are left isolated and inner edges die, as in the old op.
///
/// Returns the faces to select: the valid input ids in input order (the old `select_faces`). A face
/// listed twice is extruded once (the old op panics on that).
pub fn extrude_faces(m: &mut Mesh, faces: &[FaceId], p: &ExtrudeParams) -> Vec<FaceId> {
    let faces: Vec<FaceId> = faces.iter().copied().filter(|&f| face_ok(m, f)).collect();
    if faces.is_empty() {
        return faces;
    }
    let mut once = BitSet::new(m.face_capacity());
    let unique: Vec<FaceId> = faces
        .iter()
        .copied()
        .filter(|f| {
            let new = !once.get(f.idx());
            once.insert(f.idx());
            new
        })
        .collect();
    let regions: Vec<Vec<FaceId>> = if p.keep_faces_together { vec![unique] } else { unique.into_iter().map(|f| vec![f]).collect() };
    let divs = p.divisions.max(1);
    // region vertices are always pre-op vertices, so slots for the current capacity suffice
    let mut slot = vec![u32::MAX; m.vert_capacity()];
    let mut in_region = BitSet::new(m.face_capacity());
    for region in &regions {
        for &f in region {
            in_region.insert(f.idx());
        }
        // summed unit face normals per vertex, in region face then corner order (as the old HashMap sums)
        let mut vn: Vec<(VertId, DVec3)> = vec![];
        for &f in region {
            let n = newell(m, f).normalize_or_zero();
            for v in m.face_verts(f) {
                if slot[v.idx()] == u32::MAX {
                    slot[v.idx()] = vn.len() as u32;
                    vn.push((v, DVec3::ZERO));
                }
                vn[slot[v.idx()] as usize].1 += n;
            }
        }
        vn.sort_unstable_by_key(|x| x.0);
        for (i, &(v, _)) in vn.iter().enumerate() {
            slot[v.idx()] = i as u32;
        }
        let center = vn.iter().map(|&(v, _)| m.pos(v)).sum::<DVec3>() / vn.len().max(1) as f64;
        let uv_layer = m.attrs().uv.as_ref();
        let mat_layer = m.attrs().material.as_ref();
        let mut sides: Vec<Side> = vec![];
        for &f in region {
            let corners: Vec<HalfEdgeId> = m.face_corners(f).collect();
            let first = |x: VertId| corners.iter().position(|&h| m.tail(h) == x).expect("corner vertex");
            for &h in &corners {
                let (a, b) = (m.tail(h), m.tail(m.next(h)));
                let reversed = m.edge_half_edges(m.edge(h)).any(|g| {
                    let gf = m.face(g);
                    gf.is_valid() && in_region.get(gf.idx()) && m.tail(g) == b && m.tail(m.next(g)) == a
                });
                if reversed {
                    continue;
                }
                let uv = uv_layer.filter(|l| l.has_face.get(f.idx())).map(|l| [*l.corner.get(corners[first(a)].idx()), *l.corner.get(corners[first(b)].idx())]);
                let mat = mat_layer.map_or(MatId::NONE, |l| *l.face.get(f.idx()));
                sides.push(Side { a, b, uv, mat });
            }
        }
        let mut prev: Vec<VertId> = vn.iter().map(|x| x.0).collect();
        for d in 1..=divs {
            let t = d as f64 / divs as f64;
            let ring: Vec<VertId> = vn
                .iter()
                .map(|&(v, nsum)| {
                    let base = m.pos(v);
                    let n = nsum.normalize_or_zero();
                    let off = if p.offset != 0.0 { (center - base).normalize_or_zero() * p.offset * t } else { DVec3::ZERO };
                    let np = base + n * p.local_translate_z * t + p.translate * t + off;
                    m.add_vertex(np)
                })
                .collect();
            for s in &sides {
                let (ia, ib) = (slot[s.a.idx()] as usize, slot[s.b.idx()] as usize);
                let nf = m.add_face(&[prev[ia], prev[ib], ring[ib], ring[ia]]).expect("live vertices");
                set_face_attrs(m, nf, s.uv.map(|[ua, ub]| [ua, ub, ub, ua]), s.mat);
            }
            prev = ring;
        }
        for &f in region {
            let nv: Vec<VertId> = m.face_verts(f).map(|v| prev[slot[v.idx()] as usize]).collect();
            m.set_face_verts(f, &nv).expect("live face and vertices");
        }
        for &(v, _) in &vn {
            slot[v.idx()] = u32::MAX;
        }
        for &f in region {
            in_region.remove(f.idx());
        }
    }
    faces
}

/// UVs and material of a new face, on the layers that exist (a missing layer stays missing, like the old
/// `PolyMesh::add_face` with `None`).
fn set_face_attrs(m: &mut Mesh, f: FaceId, uv: Option<[DVec2; 4]>, mat: MatId) {
    let corners: Vec<HalfEdgeId> = m.face_corners(f).collect();
    let (has_uv, has_mat) = (m.attrs().uv.is_some(), m.attrs().material.is_some());
    if !(has_uv && uv.is_some()) && !(has_mat && mat.is_some()) {
        return;
    }
    let a = m.attrs_mut();
    if let (Some(l), Some(uv)) = (a.uv.as_mut(), uv) {
        l.has_face.insert(f.idx());
        for (h, u) in corners.into_iter().zip(uv) {
            l.corner.set(h.idx(), u);
        }
    }
    if let Some(l) = a.material.as_mut() {
        l.face.set(f.idx(), mat);
    }
}

/// Extrude edges given as vertex pairs (pairs that are not edges are skipped): per edge one quad
/// `[a, b, b', a']` appended, oriented against the edge's first face, with `a'`/`b'` new vertices pushed
/// outwards in that face's plane by `offset` and moved by `translate`. A vertex shared by several listed
/// edges gets one new vertex, placed by the first edge. All lookups and positions come from the mesh as
/// it was before the op. Returns the new edges `(a', b')` in order (the old `select_edges`).
pub fn extrude_edges(m: &mut Mesh, edges: &[(VertId, VertId)], offset: f64, translate: DVec3) -> Vec<(VertId, VertId)> {
    let plan: Vec<(VertId, VertId, DVec3)> = edges
        .iter()
        .filter_map(|&(a, b)| {
            let e = m.find_edge(a, b);
            if !e.is_valid() {
                return None;
            }
            let fi = m.edge_faces(e).next();
            // orient (a, b) against its face so the new quad has consistent winding
            let (a, b) = match fi {
                Some(f) => {
                    let vs: Vec<VertId> = m.face_verts(f).collect();
                    let p = vs.iter().position(|&x| x == a).expect("edge vertex");
                    if vs[(p + 1) % vs.len()] == b {
                        (b, a)
                    } else {
                        (a, b)
                    }
                }
                None => (a, b),
            };
            let push = fi.map_or(DVec3::Y, |f| {
                let n = newell(m, f).normalize_or_zero();
                (m.pos(b) - m.pos(a)).cross(n).normalize_or_zero()
            });
            Some((a, b, push))
        })
        .collect();
    let mut newv: HashMap<VertId, VertId> = HashMap::new();
    let mut out = Vec::with_capacity(plan.len());
    for (a, b, push) in plan {
        for v in [a, b] {
            newv.entry(v).or_insert_with(|| m.add_vertex(m.pos(v) + push * offset + translate));
        }
        let (na, nb) = (newv[&a], newv[&b]);
        m.add_face(&[a, b, nb, na]).expect("live vertices");
        out.push((na, nb));
    }
    out
}
