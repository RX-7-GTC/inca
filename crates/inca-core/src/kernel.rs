//! Lossless conversion between `PolyMesh` (the file format) and the `inca_mesh::Mesh` kernel,
//! and the kernel edge order that keeps `.e[N]` component names valid. See `docs/inca-mesh.md`.
//!
//! - Vertex, face and corner order are kept: `VertId(i)`, `FaceId(i)` and face corner order equal the
//!   PolyMesh indices after `to_kernel`; `from_kernel` emits live elements in id order.
//! - Edges: after `to_kernel(p)`, `EdgeId(k)` is `p.topo().edges[k]`. For any kernel mesh,
//!   `topo_edge_order(m)[k]` is the edge that `from_kernel(m).topo()` numbers `k`.
//! - Data the typed layers cannot hold verbatim (uv/fm lists whose shape does not match the faces,
//!   `edgeHard` keys that name no edge, `displayEdges` entries that are duplicates or not edges) goes into
//!   a kernel sidecar. `from_kernel` uses it while the kernel's topology and attributes are unchanged;
//!   after an edit the typed layers are authoritative and those leftovers are dropped.

use crate::math::DVec2;
use crate::mesh::{ekey, PolyMesh, KM};
use inca_mesh::{BuildError, DisplayEdge, EdgeId, FaceId, MatId, Mesh, Sharp, VertId};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Why a `PolyMesh` cannot be converted exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConvertError {
    /// `f[face][corner] == index` but `v.len() <= index`.
    VertexOutOfRange { face: usize, corner: usize, index: u32 },
    /// More distinct material names than a `u16` palette holds.
    TooManyMaterials,
    /// More elements than `u32` handles address.
    TooLarge,
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConvertError::VertexOutOfRange { face, corner, index } => write!(f, "face {face} corner {corner} uses vertex {index}, which does not exist"),
            ConvertError::TooManyMaterials => write!(f, "more than {} distinct face materials", u16::MAX),
            ConvertError::TooLarge => f.write_str("mesh too large for u32 handles"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// Verbatim PolyMesh data that the typed layers cannot represent (kept in the kernel sidecar).
#[derive(Clone, Debug, Default)]
struct PolyExtras {
    uv: Option<Vec<Option<Vec<DVec2>>>>,
    fm: Option<Vec<Option<String>>>,
    edge_hard: BTreeMap<String, bool>,
    display_edges: Option<Vec<[u32; 2]>>,
}

/// Convert exactly, or report why that is impossible.
pub fn try_to_kernel(p: &PolyMesh) -> Result<Mesh, ConvertError> {
    let mut m = Mesh::from_faces(p.v.clone(), &p.f).map_err(|e| match e {
        BuildError::VertexOutOfRange { face, corner, index } => ConvertError::VertexOutOfRange { face, corner, index },
        BuildError::TooLarge => ConvertError::TooLarge,
    })?;
    m.set_soft_angle(p.soft_angle);
    let mut x = PolyExtras::default();
    // corner c of face f is HalfEdgeId(base_f + c) right after from_faces
    let bases: Vec<usize> = p.f.iter().scan(0, |acc, f| {
        let b = *acc;
        *acc += f.len();
        Some(b)
    }).collect();

    if let Some(uv) = &p.uv {
        let layer = m.enable_uv();
        let mut exact = uv.len() == p.f.len();
        for (fi, face) in p.f.iter().enumerate() {
            match uv.get(fi) {
                Some(Some(u)) if u.len() == face.len() => {
                    layer.has_face.insert(fi);
                    for (c, &t) in u.iter().enumerate() {
                        layer.corner.set(bases[fi] + c, t);
                    }
                }
                Some(Some(_)) => exact = false,
                _ => {}
            }
        }
        if !exact {
            x.uv = Some(uv.clone());
        }
    }

    if let Some(fm) = &p.fm {
        let layer = m.enable_materials();
        let mut ids: HashMap<&str, MatId> = HashMap::new();
        for (fi, name) in fm.iter().enumerate().take(p.f.len()) {
            let Some(name) = name else { continue };
            let id = match ids.get(name.as_str()) {
                Some(&id) => id,
                None => {
                    if layer.palette.len() >= u16::MAX as usize {
                        return Err(ConvertError::TooManyMaterials);
                    }
                    layer.palette.push(name.clone());
                    let id = MatId((layer.palette.len() - 1) as u16);
                    ids.insert(name, id);
                    id
                }
            };
            layer.face.set(fi, id);
        }
        if fm.len() != p.f.len() {
            x.fm = Some(fm.clone());
        }
    }

    if let Some(map) = &p.edge_hard {
        let code = |h: bool| if h { Sharp::Hard } else { Sharp::Soft };
        let mut set: Vec<(EdgeId, Sharp)> = vec![];
        if p.v.len() as u64 <= KM {
            // ekey is injective here: a key names an edge iff it is canonical and parses to one
            for (k, &h) in map {
                let canonical = !k.is_empty() && k.bytes().all(|c| c.is_ascii_digit()) && (k.len() == 1 || !k.starts_with('0'));
                let e = k
                    .parse::<u64>()
                    .ok()
                    .filter(|_| canonical)
                    .map(|k| (k / KM, k % KM))
                    .filter(|&(a, b)| a <= b && b < p.v.len() as u64)
                    .map(|(a, b)| m.find_edge(VertId(a as u32), VertId(b as u32)))
                    .filter(|e| e.is_valid());
                match e {
                    Some(e) => set.push((e, code(h))),
                    None => {
                        x.edge_hard.insert(k.clone(), h);
                    }
                }
            }
        } else {
            // ekey aliases indices >= KM: look every edge up by its key, as `edge_hard_table` does
            let mut used: HashSet<&str> = HashSet::new();
            for e in m.edges() {
                let (a, b) = m.edge_pair(e);
                if let Some((k, &h)) = map.get_key_value(&ekey(a.0, b.0).to_string()) {
                    set.push((e, code(h)));
                    used.insert(k);
                }
            }
            x.edge_hard = map.iter().filter(|(k, _)| !used.contains(k.as_str())).map(|(k, &h)| (k.clone(), h)).collect();
        }
        let layer = m.enable_sharp();
        for (e, s) in set {
            layer.set(e.idx(), s);
        }
    }

    if let Some(de) = &p.display_edges {
        let found: Vec<EdgeId> = de.iter().map(|&[a, b]| m.find_edge(VertId(a), VertId(b))).collect();
        let layer = m.enable_display_edges();
        let mut exact = de.len() <= u32::MAX as usize;
        for (i, (&[a, b], e)) in de.iter().zip(found).enumerate() {
            if !e.is_valid() || layer.get(e.idx()).is_some() {
                exact = false;
                continue;
            }
            layer.set(e.idx(), Some(DisplayEdge { rank: i as u32, flip: a > b }));
        }
        if !exact {
            x.display_edges = Some(de.clone());
        }
    }

    if x.uv.is_some() || x.fm.is_some() || !x.edge_hard.is_empty() || x.display_edges.is_some() {
        m.set_sidecar(x);
    }
    Ok(m)
}

/// Convert, never panicking: exact unless `try_to_kernel` fails, in which case faces with out-of-range
/// vertex indices (and their uv/fm entries) are dropped and materials past the palette limit are cleared.
pub fn to_kernel(p: &PolyMesh) -> Mesh {
    match try_to_kernel(p) {
        Ok(m) => m,
        Err(_) => {
            let nv = p.v.len();
            let keep: Vec<bool> = p.f.iter().map(|f| f.iter().all(|&i| (i as usize) < nv)).collect();
            let mut q = p.clone();
            q.retain_faces(&keep);
            match try_to_kernel(&q) {
                Ok(m) => m,
                Err(_) => {
                    q.fm = None;
                    try_to_kernel(&q).unwrap_or_default()
                }
            }
        }
    }
}

/// The PolyMesh of a kernel mesh: live vertices, faces and corners in id order.
pub fn from_kernel(m: &Mesh) -> PolyMesh {
    let x = m.sidecar::<PolyExtras>();
    let mut vmap = vec![u32::MAX; m.vert_capacity()];
    let mut v = Vec::with_capacity(m.n_verts());
    for vi in m.verts() {
        vmap[vi.idx()] = v.len() as u32;
        v.push(m.pos(vi));
    }
    let faces: Vec<FaceId> = m.faces().collect();
    let f: Vec<Vec<u32>> = faces.iter().map(|&fi| m.face_verts(fi).map(|vi| vmap[vi.idx()]).collect()).collect();
    let a = m.attrs();

    let uv = match (x.and_then(|x| x.uv.as_ref()), &a.uv) {
        (Some(verbatim), _) => Some(verbatim.clone()),
        (None, Some(l)) => Some(faces.iter().map(|&fi| l.has_face.get(fi.idx()).then(|| m.face_corners(fi).map(|h| *l.corner.get(h.idx())).collect())).collect()),
        (None, None) => None,
    };
    let fm = match (x.and_then(|x| x.fm.as_ref()), &a.material) {
        (Some(verbatim), _) => Some(verbatim.clone()),
        (None, Some(l)) => Some(faces.iter().map(|&fi| l.name(*l.face.get(fi.idx())).map(str::to_owned)).collect()),
        (None, None) => None,
    };
    let pair = |e: EdgeId| {
        let (a, b) = m.edge_pair(e);
        (vmap[a.idx()], vmap[b.idx()])
    };
    let edge_hard = a.sharp.as_ref().map(|l| {
        let mut map: BTreeMap<String, bool> = x.map(|x| x.edge_hard.clone()).unwrap_or_default();
        for e in m.edges() {
            let s = *l.get(e.idx());
            if s != Sharp::Auto {
                let (a, b) = pair(e);
                map.insert(ekey(a, b).to_string(), s == Sharp::Hard);
            }
        }
        map
    });
    let display_edges = match (x.and_then(|x| x.display_edges.as_ref()), &a.display) {
        (Some(verbatim), _) => Some(verbatim.clone()),
        (None, Some(l)) => {
            let mut de: Vec<(DisplayEdge, EdgeId)> = m.edges().filter_map(|e| l.get(e.idx()).map(|d| (d, e))).collect();
            de.sort();
            Some(
                de.into_iter()
                    .map(|(d, e)| {
                        let (a, b) = pair(e);
                        if d.flip {
                            [b, a]
                        } else {
                            [a, b]
                        }
                    })
                    .collect(),
            )
        }
        (None, None) => None,
    };
    PolyMesh { v, f, uv, fm, soft_angle: m.soft_angle(), edge_hard, display_edges, ..Default::default() }
}

/// Live kernel edges in the order `from_kernel(m).topo()` numbers them (first use, faces then corners),
/// so `.e[N]` of the exported mesh is `topo_edge_order(m)[N]`. Equal to `m.edges()` right after `to_kernel`.
pub fn topo_edge_order(m: &Mesh) -> Vec<EdgeId> {
    let mut seen = vec![false; m.edge_capacity()];
    let mut out = Vec::with_capacity(m.n_edges());
    for f in m.faces() {
        for h in m.face_corners(f) {
            let e = m.edge(h);
            if !seen[e.idx()] {
                seen[e.idx()] = true;
                out.push(e);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::DVec3;

    fn check_roundtrip(name: &str, p: &PolyMesh) {
        let m = try_to_kernel(p).unwrap_or_else(|e| panic!("{name}: {e}"));
        m.check().unwrap_or_else(|e| panic!("{name}: kernel invariant: {e}"));
        let back = from_kernel(&m);
        assert_eq!(&back, p, "{name}: roundtrip");
        // to_kernel numbers edges exactly like topo()
        let topo = p.build_topo();
        let pairs: Vec<(u32, u32)> = m.edges().map(|e| {
            let (a, b) = m.edge_pair(e);
            (a.0, b.0)
        }).collect();
        assert_eq!(pairs, topo.edges, "{name}: edge order");
        assert_eq!(topo_edge_order(&m), m.edges().collect::<Vec<_>>(), "{name}");
        for (k, fs) in topo.edge_faces.iter().enumerate() {
            let got: Vec<usize> = m.edge_faces(EdgeId::new(k)).map(|f| f.idx()).collect();
            assert_eq!(&got, fs, "{name}: edge_faces[{k}]");
        }
        // a second trip is stable too
        assert_eq!(from_kernel(&to_kernel(&back)), *p, "{name}: second roundtrip");
    }

    fn quad_grid(w: u32, h: u32) -> PolyMesh {
        let mut v = vec![];
        for j in 0..=h {
            for i in 0..=w {
                v.push(DVec3::new(i as f64, j as f64, 0.0));
            }
        }
        let mut f = vec![];
        for j in 0..h {
            for i in 0..w {
                let a = j * (w + 1) + i;
                f.push(vec![a, a + 1, a + w + 2, a + w + 1]);
            }
        }
        PolyMesh::new(v, f)
    }

    fn own_cases() -> Vec<(&'static str, PolyMesh)> {
        let p3 = || vec![DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z, DVec3::ONE, DVec3::NEG_X];
        let mut out = vec![
            ("empty", PolyMesh::default()),
            ("grid", quad_grid(3, 2)),
            ("fin", PolyMesh::new(p3(), vec![vec![0, 1, 2], vec![1, 0, 3], vec![0, 1, 4]])),
            ("bowtie", PolyMesh::new(p3(), vec![vec![0, 1, 2], vec![0, 3, 4]])),
            ("winding", PolyMesh::new(p3(), vec![vec![0, 1, 2], vec![0, 1, 3]])),
            ("degenerate", PolyMesh::new(p3(), vec![vec![0], vec![], vec![1, 2], vec![2, 1], vec![3, 3, 4], vec![0, 1, 0, 2]])),
            ("duplicate", PolyMesh::new(p3(), vec![vec![0, 1, 2], vec![0, 1, 2], vec![2, 1, 0]])),
        ];
        // attribute variants on a grid
        let mut g = quad_grid(2, 2);
        g.uv = Some(g.f.iter().enumerate().map(|(i, f)| (i % 2 == 0).then(|| f.iter().map(|&k| DVec2::new(k as f64, 0.5)).collect())).collect());
        g.fm = Some(vec![Some("red".into()), None, Some("blue".into()), Some("red".into())]);
        g.soft_angle = 12.25;
        g.edge_hard = Some([(ekey(0, 1).to_string(), true), (ekey(4, 1).to_string(), false)].into_iter().collect());
        g.display_edges = Some(vec![[4, 1], [0, 1], [8, 7]]);
        out.push(("attrs", g.clone()));
        let mut e = g.clone();
        e.uv = Some(vec![None; 4]);
        e.fm = Some(vec![None; 4]);
        e.edge_hard = Some(BTreeMap::new());
        e.display_edges = Some(vec![]);
        out.push(("attrs_empty_some", e));
        // shapes the typed layers cannot hold: they ride in the sidecar
        let mut odd = g.clone();
        odd.uv.as_mut().unwrap().pop();
        odd.fm.as_mut().unwrap().push(Some("extra".into()));
        odd.edge_hard.as_mut().unwrap().extend([("007".to_string(), true), ("x".to_string(), false), (ekey(0, 8).to_string(), true)]);
        odd.display_edges = Some(vec![[0, 1], [1, 0], [0, 8]]);
        out.push(("attrs_odd", odd));
        let mut short_uv = g;
        short_uv.uv.as_mut().unwrap()[0].as_mut().unwrap().pop();
        out.push(("uv_short_face", short_uv));
        out
    }

    #[test]
    fn roundtrip_own_cases() {
        for (name, p) in own_cases() {
            check_roundtrip(name, &p);
        }
    }

    #[test]
    fn roundtrip_primitives() {
        for g in crate::primitives::GEN_INFO {
            let p = crate::primitives::generate(g.ty, &crate::params::Params::new()).unwrap();
            check_roundtrip(g.ty, &p);
        }
    }

    fn walk_meshes(v: &serde_json::Value, out: &mut Vec<PolyMesh>) {
        match v {
            serde_json::Value::Object(o) => {
                if o.contains_key("v") && o.contains_key("f") {
                    if let Ok(p) = serde_json::from_value::<PolyMesh>(v.clone()) {
                        out.push(p);
                        return;
                    }
                }
                o.values().for_each(|x| walk_meshes(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk_meshes(x, out)),
            _ => {}
        }
    }

    #[test]
    fn roundtrip_rich_scene_meshes() {
        let v: serde_json::Value = serde_json::from_str(include_str!("testdata/rich_scene.json")).unwrap();
        let mut ms = vec![];
        walk_meshes(&v, &mut ms);
        assert!(ms.len() >= 2, "found {} meshes", ms.len());
        for (i, p) in ms.iter().enumerate() {
            check_roundtrip(&format!("rich_scene mesh {i}"), p);
        }
    }

    #[test]
    fn roundtrip_fixture_corpus() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/meshes");
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut n = 0;
        for ent in rd.flatten() {
            let path = ent.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let p: PolyMesh = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
            n += 1;
            let bad = p.f.iter().enumerate().find_map(|(fi, f)| f.iter().position(|&i| i as usize >= p.v.len()).map(|c| (fi, c, f[c])));
            if let Some((face, corner, index)) = bad {
                assert_eq!(try_to_kernel(&p).unwrap_err(), ConvertError::VertexOutOfRange { face, corner, index }, "{name}");
                // the lenient path drops the bad face and keeps the rest exact
                let m = to_kernel(&p);
                m.check().unwrap();
                let mut q = p.clone();
                q.retain_faces(&p.f.iter().map(|f| f.iter().all(|&i| (i as usize) < p.v.len())).collect::<Vec<_>>());
                assert_eq!(from_kernel(&m), q, "{name}");
                continue;
            }
            check_roundtrip(&name, &p);
        }
        eprintln!("fixture corpus: {n} meshes");
    }

    /// After kernel edits (delete + gc), `topo_edge_order` still names the exported mesh's `topo()` edges,
    /// and the export equals the same edit done on the PolyMesh.
    #[test]
    fn edge_order_after_edits() {
        let mut p = quad_grid(4, 3);
        p.uv = Some(p.f.iter().map(|f| Some(f.iter().map(|&k| DVec2::splat(k as f64)).collect())).collect());
        p.fm = Some((0..p.f.len()).map(|i| (i % 3 == 0).then(|| format!("m{i}"))).collect());
        let mut m = to_kernel(&p);
        let gone = [0usize, 5, 6, 11];
        for &fi in &gone {
            m.delete_face(FaceId::new(fi));
        }
        let keep: Vec<bool> = (0..p.f.len()).map(|i| !gone.contains(&i)).collect();
        let mut want = p.clone();
        want.retain_faces(&keep);
        for gc in [false, true] {
            if gc {
                m.gc();
            }
            m.check().unwrap();
            let back = from_kernel(&m);
            assert_eq!(back, want, "gc {gc}");
            let order: Vec<(u32, u32)> = topo_edge_order(&m).into_iter().map(|e| {
                let (a, b) = m.edge_pair(e);
                (a.0, b.0)
            }).collect();
            assert_eq!(order, back.build_topo().edges, "gc {gc}");
        }
    }

    /// A kernel edit drops sidecar leftovers; the typed layers still export.
    #[test]
    fn sidecar_dropped_after_edit() {
        let (_, odd) = own_cases().into_iter().find(|c| c.0 == "attrs_odd").unwrap();
        let mut m = to_kernel(&odd);
        assert_eq!(from_kernel(&m), odd);
        m.set_soft_angle(30.0);
        let back = from_kernel(&m);
        assert_eq!(back.uv.as_ref().unwrap().len(), back.f.len());
        assert_eq!(back.fm.as_ref().unwrap().len(), back.f.len());
        assert!(!back.edge_hard.as_ref().unwrap().contains_key("007"));
        assert_eq!(back.display_edges, Some(vec![[0, 1]]));
    }
}
