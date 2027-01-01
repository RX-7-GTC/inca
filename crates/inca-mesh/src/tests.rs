//! Invariant, deletion and gc tests over a set of clean and non-manifold inputs.

use crate::*;
use std::collections::{BTreeMap, HashMap};

fn pts(n: usize) -> Vec<DVec3> {
    (0..n).map(|i| DVec3::new(i as f64, (i * i % 7) as f64, (i % 3) as f64)).collect()
}

fn grid(w: u32, h: u32, skip: &[(u32, u32)]) -> (usize, Vec<Vec<u32>>) {
    let mut f = vec![];
    for j in 0..h {
        for i in 0..w {
            if skip.contains(&(i, j)) {
                continue;
            }
            let a = j * (w + 1) + i;
            f.push(vec![a, a + 1, a + w + 2, a + w + 1]);
        }
    }
    (((w + 1) * (h + 1)) as usize, f)
}

const CUBE: [[u32; 4]; 6] = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [2, 3, 7, 6], [1, 2, 6, 5], [0, 4, 7, 3]];
const TETRA: [[u32; 3]; 4] = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];

/// (name, vertex count, faces)
fn cases() -> Vec<(&'static str, usize, Vec<Vec<u32>>)> {
    let tet = |o: u32| TETRA.iter().map(|f| f.iter().map(|&i| if i == 0 { 0 } else { i + o }).collect()).collect::<Vec<Vec<u32>>>();
    let mut two_tets = tet(0);
    two_tets.extend(tet(3));
    let mut tet_tri = tet(0);
    tet_tri.push(vec![0, 4, 5]);
    let (gv, gf) = grid(3, 2, &[]);
    let (hv, hf) = grid(3, 3, &[(1, 1)]);
    vec![
        ("empty", 0, vec![]),
        ("verts_only", 3, vec![]),
        ("tri", 3, vec![vec![0, 1, 2]]),
        ("quad_isolated", 6, vec![vec![1, 2, 4, 5]]),
        ("cube", 9, CUBE.iter().map(|f| f.to_vec()).collect()),
        ("tetra", 4, TETRA.iter().map(|f| f.to_vec()).collect()),
        ("grid", gv, gf),
        ("grid_hole", hv, hf),
        ("ngons", 8, vec![vec![0, 1, 2, 3, 4, 5, 6, 7], vec![0, 7, 6, 5, 4, 3, 2, 1]]),
        ("fin", 5, vec![vec![0, 1, 2], vec![1, 0, 3], vec![0, 1, 4]]),
        ("fin4", 6, vec![vec![0, 1, 2], vec![1, 0, 3], vec![0, 1, 4], vec![1, 0, 5]]),
        ("bowtie", 7, vec![vec![0, 1, 2], vec![0, 3, 4], vec![0, 4, 5], vec![0, 5, 6]]),
        ("bowtie_quads", 7, vec![vec![0, 1, 2, 3], vec![0, 4, 5, 6]]),
        ("two_tets_at_vertex", 7, two_tets),
        ("tet_and_tri_at_vertex", 6, tet_tri),
        ("winding", 6, vec![vec![0, 1, 2, 3], vec![0, 1, 4, 5]]),
        ("repeat_vertex", 4, vec![vec![0, 1, 2, 1, 3]]),
        ("repeat_consecutive", 3, vec![vec![0, 0, 1, 2]]),
        ("duplicate", 4, vec![vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![3, 2, 1, 0]]),
        ("degenerate", 3, vec![vec![0], vec![], vec![0, 1, 2]]),
        ("two_gon", 3, vec![vec![0, 1], vec![0, 1, 2]]),
        ("two_one_gons", 2, vec![vec![1], vec![1], vec![0, 1]]),
        ("closed_two_gon", 2, vec![vec![0, 1], vec![1, 0]]),
    ]
}

/// `PolyMesh::topo()` edge order: unordered pairs by first use, faces then corners.
fn ref_edges(f: &[Vec<u32>]) -> Vec<(u32, u32)> {
    let mut seen = HashMap::new();
    let mut out = vec![];
    for face in f {
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            let k = (a.min(b), a.max(b));
            seen.entry(k).or_insert_with(|| {
                out.push(k);
                out.len()
            });
        }
    }
    out
}

fn pair_of(m: &Mesh, e: EdgeId) -> (u32, u32) {
    let (a, b) = m.edge_pair(e);
    (a.0, b.0)
}

fn faces_of(m: &Mesh) -> Vec<Vec<u32>> {
    m.faces().map(|f| m.face_verts(f).map(|v| v.0).collect()).collect()
}

/// Per vertex: total outgoing half-edges (by scan) and per edge pair: face half-edge count.
fn signature(m: &Mesh) -> (BTreeMap<u32, usize>, BTreeMap<(u32, u32), usize>) {
    let mut out = BTreeMap::new();
    for h in m.half_edges() {
        *out.entry(m.tail(h).0).or_insert(0) += 1;
    }
    let edges = m.edges().map(|e| (pair_of(m, e), m.edge_face_count(e))).collect();
    (out, edges)
}

fn build(nv: usize, f: &[Vec<u32>]) -> Mesh {
    let m = Mesh::from_faces(pts(nv), f).unwrap();
    m.check().unwrap_or_else(|e| panic!("check: {e}"));
    m
}

#[test]
fn build_invariants_faces_and_edge_order() {
    for (name, nv, f) in cases() {
        let m = Mesh::from_faces(pts(nv), &f).unwrap();
        m.check().unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(faces_of(&m), f, "{name}");
        let pairs: Vec<_> = m.edges().map(|e| pair_of(&m, e)).collect();
        assert_eq!(pairs, ref_edges(&f), "{name}: edge order");
        assert_eq!(m.n_verts(), nv);
        // every face half-edge is a corner, in the documented contiguous layout
        let mut c = 0;
        for (fi, face) in f.iter().enumerate() {
            let hs: Vec<_> = m.face_corners(FaceId::new(fi)).collect();
            assert_eq!(hs, (c..c + face.len()).map(HalfEdgeId::new).collect::<Vec<_>>(), "{name}");
            c += face.len();
        }
        // outgoing_all sees exactly the scanned half-edges of each vertex
        for v in m.verts() {
            let mut a = m.outgoing_all(v);
            a.sort();
            let b: Vec<_> = m.half_edges().filter(|&h| m.tail(h) == v).collect();
            assert_eq!(a, b, "{name} {v:?}");
        }
    }
}

#[test]
fn specific_shapes() {
    let get = |n: &str| cases().into_iter().find(|c| c.0 == n).unwrap();
    let (_, nv, f) = get("cube");
    let m = build(nv, &f);
    assert!(m.edges().all(|e| m.is_manifold_edge(e) && !m.is_boundary_edge(e)));
    assert_eq!(m.n_half_edges(), 24);
    assert!(m.verts().take(8).all(|v| m.valence(v) == 3 && !m.is_boundary_vert(v)));
    assert!(m.is_isolated(VertId(8)) && m.valence(VertId(8)) == 0);

    let (_, nv, f) = get("grid_hole");
    let m = build(nv, &f);
    // boundary loops: outer 12 + inner 4 half-edges in two cycles
    let bnd: Vec<_> = m.half_edges().filter(|&h| m.is_boundary_he(h)).collect();
    assert_eq!(bnd.len(), 16);
    let mut loops = vec![];
    let mut seen = std::collections::HashSet::new();
    for &b in &bnd {
        if seen.insert(b) {
            let mut n = 1;
            let mut x = m.next(b);
            while x != b {
                seen.insert(x);
                n += 1;
                x = m.next(x);
            }
            loops.push(n);
        }
    }
    loops.sort();
    assert_eq!(loops, vec![4, 12]);

    let (_, nv, f) = get("fin");
    let m = build(nv, &f);
    let e = m.find_edge(VertId(0), VertId(1));
    assert!(!m.is_manifold_edge(e) && m.is_boundary_edge(e));
    assert_eq!(m.edge_faces(e).collect::<Vec<_>>(), vec![FaceId(0), FaceId(1), FaceId(2)]);
    assert_eq!(m.edge_half_edges(e).count(), 6);
    assert_eq!(m.valence(VertId(0)), 4);

    let (_, nv, f) = get("bowtie");
    let m = build(nv, &f);
    assert!(!m.is_complex_vert(VertId(0)), "open fans are chained");
    // 4 corners + one outgoing boundary half-edge per fan
    assert_eq!(m.outgoing(VertId(0)).count(), 6);
    assert_eq!(m.valence(VertId(0)), 6);
    assert!(m.is_boundary_vert(VertId(0)));

    for n in ["two_tets_at_vertex", "tet_and_tri_at_vertex"] {
        let (_, nv, f) = get(n);
        let m = build(nv, &f);
        assert!(m.is_complex_vert(VertId(0)), "{n}");
        assert!(!m.is_complex_vert(VertId(1)), "{n}");
        assert_eq!(m.vert_faces(VertId(0)).len(), if n.starts_with("two") { 6 } else { 4 });
    }

    let (_, nv, f) = get("winding");
    let m = build(nv, &f);
    assert!(!m.is_manifold_edge(m.find_edge(VertId(1), VertId(0))));

    let (_, nv, f) = get("degenerate");
    let m = build(nv, &f);
    assert_eq!(m.face_len(FaceId(1)), 0);
    assert_eq!(m.face_len(FaceId(0)), 1);
    let e = m.find_edge(VertId(0), VertId(0));
    assert!(e.is_valid() && m.edge_verts(e) == (VertId(0), VertId(0)));
}

#[test]
fn delete_each_face_matches_rebuild() {
    for (name, nv, f) in cases() {
        for del in 0..f.len() {
            let mut m = build(nv, &f);
            assert!(m.delete_face(FaceId::new(del)));
            assert!(!m.delete_face(FaceId::new(del)));
            m.check().unwrap_or_else(|e| panic!("{name} -{del}: {e}"));
            let rest: Vec<Vec<u32>> = f.iter().enumerate().filter(|&(i, _)| i != del).map(|(_, x)| x.clone()).collect();
            assert_eq!(faces_of(&m), rest, "{name} -{del}");
            let r = build(nv, &rest);
            assert_eq!(signature(&m), signature(&r), "{name} -{del}");
            for v in m.verts() {
                assert_eq!(m.is_complex_vert(v), r.is_complex_vert(v), "{name} -{del} {v:?}");
                assert_eq!(m.is_boundary_vert(v), r.is_boundary_vert(v), "{name} -{del} {v:?}");
            }
            m.gc();
            m.check().unwrap_or_else(|e| panic!("{name} -{del} gc: {e}"));
            assert_eq!(faces_of(&m), rest);
            assert_eq!(signature(&m), signature(&r));
        }
    }
}

#[test]
fn delete_all_faces_in_varied_orders() {
    for (name, nv, f) in cases() {
        for rev in [false, true] {
            let mut m = build(nv, &f);
            let mut order: Vec<usize> = (0..f.len()).collect();
            if rev {
                order.reverse();
            }
            for fi in order {
                m.delete_face(FaceId::new(fi));
                m.check().unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            assert_eq!((m.n_faces(), m.n_edges(), m.n_half_edges()), (0, 0, 0), "{name}");
            assert!(m.verts().all(|v| m.is_isolated(v)));
            let r = m.gc();
            assert_eq!(r.verts.new_len(), nv);
            m.check().unwrap();
            assert!(!m.has_garbage());
        }
    }
}

#[test]
fn delete_vertex_and_edge() {
    for (name, nv, f) in cases() {
        for v in 0..nv {
            let mut m = build(nv, &f);
            m.delete_vertex(VertId::new(v));
            m.check().unwrap_or_else(|e| panic!("{name} -v{v}: {e}"));
            let rest: Vec<Vec<u32>> = f.iter().filter(|x| !x.contains(&(v as u32))).cloned().collect();
            assert_eq!(faces_of(&m), rest, "{name} -v{v}");
            assert_eq!(m.n_verts(), nv - 1);
            let r = m.gc();
            m.check().unwrap();
            assert_eq!(r.vert(VertId::new(v)), VertId::INVALID);
            let mapped: Vec<Vec<u32>> = rest.iter().map(|x| x.iter().map(|&i| r.vert(VertId(i)).0).collect()).collect();
            assert_eq!(faces_of(&m), mapped);
        }
        let m0 = build(nv, &f);
        for e in m0.edges() {
            let mut m = m0.clone();
            let (a, b) = pair_of(&m, e);
            m.delete_edge(e);
            m.check().unwrap_or_else(|x| panic!("{name} -{e:?}: {x}"));
            assert!(m.is_edge_dead(e));
            let uses = |x: &Vec<u32>| (0..x.len()).any(|i| {
                let (p, q) = (x[i], x[(i + 1) % x.len()]);
                (p.min(q), p.max(q)) == (a, b)
            });
            let rest: Vec<Vec<u32>> = f.iter().filter(|x| !uses(x)).cloned().collect();
            assert_eq!(faces_of(&m), rest, "{name} -{e:?}");
        }
    }
}

#[test]
fn gc_remaps_attributes_and_selection() {
    let (nv, f) = grid(4, 4, &[]);
    let mut m = build(nv, &f);
    {
        let uv = m.enable_uv();
        for h in 0..uv.corner.len() {
            uv.corner.set(h, DVec2::splat(h as f64));
        }
        for fi in (0..f.len()).step_by(2) {
            uv.has_face.insert(fi);
        }
    }
    {
        let mat = m.enable_materials();
        let red = mat.intern("red").unwrap();
        for fi in 0..f.len() {
            mat.face.set(fi, if fi % 3 == 0 { red } else { MatId::NONE });
        }
    }
    m.enable_sharp().set(5, Sharp::Hard);
    let corner_uv = |m: &Mesh, fi: FaceId| -> Vec<DVec2> { m.face_corners(fi).map(|h| *m.attrs().uv.as_ref().unwrap().corner.get(h.idx())).collect() };
    let before: Vec<(Vec<u32>, Vec<DVec2>, bool, MatId)> = m
        .faces()
        .map(|fi| (m.face_verts(fi).map(|v| v.0).collect(), corner_uv(&m, fi), m.attrs().uv.as_ref().unwrap().has_face.get(fi.idx()), *m.attrs().material.as_ref().unwrap().face.get(fi.idx())))
        .collect();
    let mut sel = Selection::for_mesh(&m);
    for fi in [3, 7, 8, 15] {
        sel.select_face(FaceId(fi), true);
    }
    sel.select_vert(VertId(24), true);
    let hard_pair = pair_of(&m, EdgeId(5));
    sel.select_edge(EdgeId(5), true);
    let gone = [0usize, 7, 9];
    for &fi in &gone {
        m.delete_face(FaceId::new(fi));
    }
    m.delete_vertex(VertId(0));
    sel.drop_dead(&m);
    assert!(!sel.face(FaceId(7)));
    let r = m.gc();
    m.check().unwrap();
    sel.remap(&r);
    assert_eq!(sel.faces.len(), m.face_capacity());
    let kept: Vec<_> = before.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, x)| x).collect();
    for (nf, b) in m.faces().zip(&kept) {
        let verts: Vec<u32> = b.0.iter().map(|&i| r.vert(VertId(i)).0).collect();
        assert_eq!(m.face_verts(nf).map(|v| v.0).collect::<Vec<_>>(), verts);
        assert_eq!(corner_uv(&m, nf), b.1);
        assert_eq!(m.attrs().uv.as_ref().unwrap().has_face.get(nf.idx()), b.2);
        assert_eq!(*m.attrs().material.as_ref().unwrap().face.get(nf.idx()), b.3);
    }
    let sel_faces: Vec<u32> = sel.faces.ones().map(|i| i as u32).collect();
    assert_eq!(sel_faces, [3u32, 8, 15].iter().map(|&o| r.face(FaceId(o)).0).collect::<Vec<_>>());
    assert!(sel.vert(r.vert(VertId(24))));
    let ne = r.edge(EdgeId(5));
    assert!(ne.is_valid() && sel.edge(ne));
    assert_eq!(pair_of(&m, ne), (r.vert(VertId(hard_pair.0)).0, r.vert(VertId(hard_pair.1)).0));
    assert_eq!(*m.attrs().sharp.as_ref().unwrap().get(ne.idx()), Sharp::Hard);
    assert_eq!(m.attrs().sharp.as_ref().unwrap().as_slice().iter().filter(|s| **s != Sharp::Auto).count(), 1);
}

#[test]
fn versions_and_sidecar() {
    let (nv, f) = grid(2, 2, &[]);
    let mut m = build(nv, &f);
    let v0 = m.versions();
    m.set_sidecar(42u32);
    assert_eq!(m.sidecar::<u32>(), Some(&42));
    assert_eq!(m.sidecar::<i64>(), None);
    m.set_pos(VertId(0), DVec3::ONE);
    let v1 = m.versions();
    assert!(v1.positions != v0.positions && v1.topology == v0.topology && v1.attributes == v0.attributes);
    assert_eq!(m.sidecar::<u32>(), Some(&42), "positions do not invalidate the sidecar");
    let c = m.clone();
    assert_eq!(c.versions(), m.versions());
    m.enable_uv();
    assert!(m.versions().attributes != v1.attributes);
    assert_eq!(m.sidecar::<u32>(), None);
    m.set_sidecar(1u32);
    m.delete_face(FaceId(0));
    assert!(m.versions().topology != v1.topology);
    assert_eq!(m.sidecar::<u32>(), None);
    let t = m.versions().topology;
    m.gc();
    assert!(m.versions().topology != t);
    let t = m.versions().topology;
    assert!(m.gc().is_identity());
    assert_eq!(m.versions().topology, t, "gc without garbage is a no-op");
    assert!(c.versions() != m.versions());
}

/// Random face soups over few vertices (dense non-manifold edges, fans, repeats, 0..2-gons):
/// build, then delete faces in random order with occasional gc, checking invariants and comparing
/// with a rebuild from the surviving faces after every step.
#[test]
fn random_soups() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for round in 0..400 {
        let nv = 3 + rnd(6) as usize;
        let nf = rnd(10) as usize;
        let f: Vec<Vec<u32>> = (0..nf).map(|_| (0..rnd(7)).map(|_| rnd(nv as u64) as u32).collect()).collect();
        let mut m = Mesh::from_faces(pts(nv), &f).unwrap();
        m.check().unwrap_or_else(|e| panic!("round {round} {f:?}: {e}"));
        assert_eq!(m.edges().map(|e| pair_of(&m, e)).collect::<Vec<_>>(), ref_edges(&f));
        // (current face id, its vertices), in id order
        let mut live: Vec<(FaceId, Vec<u32>)> = f.iter().cloned().enumerate().map(|(i, x)| (FaceId::new(i), x)).collect();
        while !live.is_empty() {
            let (k, _) = live.remove(rnd(live.len() as u64) as usize);
            assert!(m.delete_face(k));
            m.check().unwrap_or_else(|e| panic!("round {round} {f:?} -{k:?}: {e}"));
            let rest: Vec<Vec<u32>> = live.iter().map(|x| x.1.clone()).collect();
            assert_eq!(faces_of(&m), rest, "round {round}");
            assert_eq!(signature(&m), signature(&build(nv, &rest)), "round {round} {f:?} -{k:?}");
            if rnd(3) == 0 {
                let map = m.gc();
                m.check().unwrap_or_else(|e| panic!("round {round} gc: {e}"));
                for x in live.iter_mut() {
                    x.0 = map.face(x.0);
                }
                assert!(live.iter().enumerate().all(|(i, x)| x.0 == FaceId::new(i)));
                assert_eq!(faces_of(&m), rest);
            }
        }
        assert_eq!(m.n_edges(), 0);
    }
}

#[test]
fn out_of_range_is_an_error() {
    let e = Mesh::from_faces(pts(3), &[vec![0u32, 1, 2], vec![0, 2, 7]]).unwrap_err();
    assert_eq!(e, BuildError::VertexOutOfRange { face: 1, corner: 2, index: 7 });
}

// ---------------------------------------------------------------- add_face / set_face_verts

/// Faces of each edge (by vertex pair, faces by rank among the live faces) in radial order, and the
/// manifold flag.
fn edge_table(m: &Mesh) -> BTreeMap<(u32, u32), (Vec<usize>, bool)> {
    let rank: HashMap<FaceId, usize> = m.faces().enumerate().map(|(i, f)| (f, i)).collect();
    m.edges().map(|e| (pair_of(m, e), (m.edge_faces(e).map(|f| rank[&f]).collect(), m.is_manifold_edge(e)))).collect()
}

/// `m` equals a rebuild of `f` over `nv` vertices up to half-edge numbering, including the order of
/// each edge's faces (face id, then corner order, as `topo().edge_faces`).
fn assert_like_rebuild(what: &str, m: &Mesh, nv: usize, f: &[Vec<u32>]) {
    m.check().unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(faces_of(m), f, "{what}: faces");
    let r = build(nv, f);
    assert_eq!(m.n_verts(), r.n_verts(), "{what}");
    assert_eq!(signature(m), signature(&r), "{what}: signature");
    assert_eq!(edge_table(m), edge_table(&r), "{what}: edge faces / manifold flags");
    let rank: HashMap<FaceId, usize> = m.faces().enumerate().map(|(i, f)| (f, i)).collect();
    for v in m.verts() {
        assert_eq!(m.is_complex_vert(v), r.is_complex_vert(v), "{what} {v:?}: complex");
        assert_eq!(m.is_boundary_vert(v), r.is_boundary_vert(v), "{what} {v:?}: boundary");
        assert_eq!(m.valence(v), r.valence(v), "{what} {v:?}: valence");
        let mut x: Vec<usize> = m.vert_faces(v).into_iter().map(|f| rank[&f]).collect();
        let mut y: Vec<usize> = r.vert_faces(v).into_iter().map(|f| f.idx()).collect();
        x.sort();
        y.sort();
        assert_eq!(x, y, "{what} {v:?}: vert_faces");
    }
}

fn vids(f: &[u32]) -> Vec<VertId> {
    f.iter().map(|&i| VertId(i)).collect()
}

#[test]
fn add_face_matches_rebuild() {
    for (name, nv, f) in cases() {
        for k in 0..=f.len() {
            let mut m = build(nv, &f[..k]);
            for i in k..f.len() {
                let t = m.versions().topology;
                let id = m.add_face(&vids(&f[i])).unwrap();
                assert_eq!(id, FaceId::new(i));
                assert!(m.versions().topology != t, "{name}: add_face bumps topology");
                let what = format!("{name} built {k} + add {i}");
                assert_like_rebuild(&what, &m, nv, &f[..=i]);
                // first-use edge numbering, like from_faces / topo()
                assert_eq!(m.edges().map(|e| pair_of(&m, e)).collect::<Vec<_>>(), ref_edges(&f[..=i]), "{what}: edge order");
            }
            // still consistent for later deletes and gc
            for del in (0..f.len()).step_by(2) {
                m.delete_face(FaceId::new(del));
            }
            m.check().unwrap_or_else(|e| panic!("{name} {k}: delete after add: {e}"));
            m.gc();
            m.check().unwrap();
        }
    }
}

#[test]
fn add_face_rejects_bad_vertices_and_grows_layers() {
    let (nv, f) = grid(2, 1, &[]);
    let mut m = build(nv, &f);
    let before = (m.versions(), m.n_faces(), m.n_edges(), m.n_half_edges());
    assert_eq!(m.add_face(&[VertId(0), VertId(99)]), Err(BuildError::VertexOutOfRange { face: 2, corner: 1, index: 99 }));
    assert_eq!(before, (m.versions(), m.n_faces(), m.n_edges(), m.n_half_edges()), "a refused add changes nothing");
    m.delete_vertex(VertId(5));
    assert!(m.add_face(&[VertId(5), VertId(1)]).is_err());
    m.check().unwrap();
    // layers grow with the new elements, filled with their defaults
    m.enable_uv();
    m.enable_materials();
    m.enable_sharp();
    let v = m.add_vertex(DVec3::ONE);
    let nf = m.add_face(&[VertId(0), VertId(1), v]).unwrap();
    m.check().unwrap();
    let a = m.attrs();
    assert!(!a.uv.as_ref().unwrap().has_face.get(nf.idx()));
    assert_eq!(*a.material.as_ref().unwrap().face.get(nf.idx()), MatId::NONE);
    assert_eq!(a.sharp.as_ref().unwrap().len(), m.edge_capacity());
    // an empty face
    let e = m.add_face(&[]).unwrap();
    assert_eq!(m.face_len(e), 0);
    m.check().unwrap();
}

#[test]
fn set_face_verts_matches_rebuild() {
    for (name, nv, f) in cases() {
        for fi in 0..f.len() {
            let n = f[fi].len();
            // rotate, reverse, move onto existing vertices, move onto fresh ones; then back again
            let mut variants: Vec<Vec<u32>> = vec![];
            if n > 0 {
                let mut r = f[fi].clone();
                r.rotate_left(1);
                variants.push(r);
                variants.push(f[fi].iter().rev().copied().collect());
                variants.push((0..n).map(|i| ((i * 3 + fi) % nv.max(1)) as u32).collect());
            }
            variants.push((0..n as u32).map(|i| nv as u32 + i).collect());
            for (k, new) in variants.into_iter().enumerate() {
                let mut m = build(nv, &f);
                {
                    let uv = m.enable_uv();
                    for h in 0..uv.corner.len() {
                        uv.corner.set(h, DVec2::splat(h as f64));
                    }
                }
                for _ in 0..n {
                    m.add_vertex(DVec3::ZERO);
                }
                let corners: Vec<HalfEdgeId> = m.face_corners(FaceId::new(fi)).collect();
                let t = m.versions().topology;
                m.set_face_verts(FaceId::new(fi), &vids(&new)).unwrap();
                assert_eq!(m.versions().topology != t, new != f[fi], "{name}: version bump iff changed");
                let mut want = f.clone();
                want[fi] = new.clone();
                let what = format!("{name} f{fi} variant {k}");
                assert_like_rebuild(&what, &m, nv + n, &want);
                // the corners (and their UVs) stay
                assert_eq!(m.face_corners(FaceId::new(fi)).collect::<Vec<_>>(), corners, "{what}");
                for &h in &corners {
                    assert_eq!(*m.attrs().uv.as_ref().unwrap().corner.get(h.idx()), DVec2::splat(h.0 as f64));
                }
                m.set_face_verts(FaceId::new(fi), &vids(&f[fi])).unwrap();
                assert_like_rebuild(&format!("{what} back"), &m, nv + n, &f);
                m.gc();
                assert_like_rebuild(&format!("{what} gc"), &m, nv + n, &f);
            }
        }
    }
}

#[test]
fn set_face_verts_errors() {
    let (nv, f) = grid(2, 1, &[]);
    let mut m = build(nv, &f);
    assert_eq!(m.set_face_verts(FaceId(0), &[VertId(0)]), Err(EditError::CornerCount { face: FaceId(0), expected: 4, got: 1 }));
    assert_eq!(m.set_face_verts(FaceId(7), &[]), Err(EditError::DeadFace(FaceId(7))));
    assert_eq!(m.set_face_verts(FaceId(0), &vids(&[0, 1, 4, 77])), Err(EditError::DeadVertex { corner: 3, vert: VertId(77) }));
    let t = m.versions();
    m.set_face_verts(FaceId(0), &vids(&f[0])).unwrap();
    assert_eq!(m.versions(), t, "unchanged corners are a no-op");
    m.delete_face(FaceId(1));
    assert_eq!(m.set_face_verts(FaceId(1), &vids(&f[1])), Err(EditError::DeadFace(FaceId(1))));
    let _ = nv;
}

/// Random face soups edited by random adds, rewires and deletes (with occasional gc), compared with a
/// rebuild from the live face list after every step.
#[test]
fn random_soups_add_set_delete() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for round in 0..300 {
        let nv = 3 + rnd(6) as usize;
        let mut live: Vec<(FaceId, Vec<u32>)> = vec![];
        let mut m = Mesh::from_faces(pts(nv), &Vec::<Vec<u32>>::new()).unwrap();
        for step in 0..30 {
            let op = rnd(4);
            if op <= 1 || live.is_empty() {
                let face: Vec<u32> = (0..rnd(7)).map(|_| rnd(nv as u64) as u32).collect();
                let id = m.add_face(&vids(&face)).unwrap();
                live.push((id, face));
            } else if op == 2 {
                let k = rnd(live.len() as u64) as usize;
                let new: Vec<u32> = live[k].1.clone().into_iter().map(|x| if rnd(2) == 0 { x } else { rnd(nv as u64) as u32 }).collect();
                m.set_face_verts(live[k].0, &vids(&new)).unwrap();
                live[k].1 = new;
            } else {
                let (k, _) = live.remove(rnd(live.len() as u64) as usize);
                assert!(m.delete_face(k));
            }
            let f: Vec<Vec<u32>> = live.iter().map(|x| x.1.clone()).collect();
            assert_like_rebuild(&format!("round {round} step {step} op {op}"), &m, nv, &f);
            if rnd(5) == 0 {
                let map = m.gc();
                for x in live.iter_mut() {
                    x.0 = map.face(x.0);
                }
                m.check().unwrap_or_else(|e| panic!("round {round} gc: {e}"));
            }
        }
    }
}
