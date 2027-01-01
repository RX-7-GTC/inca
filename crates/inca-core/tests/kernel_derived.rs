//! Equivalence of the kernel's derived data (`inca_mesh::derived`) with the PolyMesh implementations:
//! face normals, `corner_normals()` and `triangulate_all()` must match bit for bit, and the
//! `DerivedCache` must recompute exactly what an edit invalidates.
//!
//! Cases: every fixture in `src/testdata/meshes/`, every primitive, edited meshes (deleted faces with and
//! without `gc`), meshes with `edgeHard` overrides and odd soft angles, and a ~100k-face torus.
//! The fixture `face_out_of_range_vertex` is skipped for the original (the PolyMesh code indexes `v` out of
//! range and panics); its lenient kernel conversion drops the bad face and is checked against the
//! equally filtered PolyMesh instead.

use inca_core::kernel::{from_kernel, to_kernel, try_to_kernel};
use inca_core::math::{DVec2, DVec3};
use inca_core::mesh::{ekey, PolyMesh};
use inca_core::params::Params;
use inca_core::primitives;
use inca_mesh::{DerivedCache, DerivedStats, FaceId, Mesh, Sharp, VertId};
use std::collections::BTreeMap;
use std::sync::Arc;

fn bits(v: DVec3) -> [u64; 3] {
    [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()]
}

/// Assert the kernel results for `m` equal the PolyMesh results of `p`, where face `i` of `p` is the
/// `i`-th live face of `m` and corner `c` is the `c`-th corner of that face.
fn compare(name: &str, p: &PolyMesh, m: &Mesh, cache: &mut DerivedCache) {
    let fn_k = cache.face_normals(m);
    let cn_k = cache.corner_normals(m);
    let tr_k = cache.triangulation(m);
    let cn_p = p.corner_normals();
    let tr_p = p.triangulate_all();
    let faces: Vec<FaceId> = m.faces().collect();
    assert_eq!(faces.len(), p.f.len(), "{name}: face count");
    assert_eq!(cn_p.len(), faces.len(), "{name}");
    assert_eq!(tr_p.len(), faces.len(), "{name}");
    for (i, &f) in faces.iter().enumerate() {
        assert_eq!(bits(fn_k.raw(f)), bits(p.face_normal(i)), "{name}: face {i} newell");
        assert_eq!(bits(fn_k.unit(f)), bits(p.face_normal(i).normalize_or_zero()), "{name}: face {i} unit normal");
        let corners: Vec<_> = m.face_corners(f).collect();
        assert_eq!(corners.len(), p.f[i].len(), "{name}: face {i} corners");
        assert_eq!(cn_p[i].len(), corners.len(), "{name}");
        for (c, &h) in corners.iter().enumerate() {
            assert_eq!(bits(cn_k.get(h)), bits(cn_p[i][c]), "{name}: face {i} corner {c} normal");
        }
        let got: Vec<[usize; 3]> = tr_k.face(f).iter().map(|t| [t[0] as usize, t[1] as usize, t[2] as usize]).collect();
        assert_eq!(got, tr_p[i], "{name}: face {i} triangles");
    }
    assert_eq!(tr_k.len(), tr_p.iter().map(Vec::len).sum::<usize>(), "{name}: triangle total");
    // dead / boundary slots are zero
    for h in 0..m.half_edge_capacity() {
        let h = inca_mesh::HalfEdgeId::new(h);
        if m.is_he_dead(h) || !m.face(h).is_valid() {
            assert_eq!(bits(cn_k.get(h)), [0; 3], "{name}: non-corner slot {h:?}");
        }
    }
    // a second run through the cache is a pure hit
    let before = cache.stats();
    assert!(Arc::ptr_eq(&cn_k, &cache.corner_normals(m)));
    assert_eq!(before, cache.stats(), "{name}");
}

fn check_poly(name: &str, p: &PolyMesh) {
    let m = try_to_kernel(p).unwrap_or_else(|e| panic!("{name}: {e}"));
    compare(name, p, &m, &mut DerivedCache::new());
    // serial path of the old code for small meshes, parallel for big: both agree with the kernel
    // (the kernel picks its own path from the live face count)
}

fn load_fixtures() -> Vec<(String, PolyMesh)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/meshes");
    let mut out = vec![];
    for ent in std::fs::read_dir(&dir).unwrap().flatten() {
        let path = ent.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        out.push((name, serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn fixture_corpus_is_bit_identical() {
    let mut skipped = vec![];
    let mut n = 0;
    for (name, p) in load_fixtures() {
        let bad = p.f.iter().any(|f| f.iter().any(|&i| i as usize >= p.v.len()));
        if bad {
            // the PolyMesh code panics on the original; compare the lenient conversion with the filtered mesh
            assert!(std::panic::catch_unwind(|| p.corner_normals()).is_err(), "{name}: expected the old code to panic");
            let m = to_kernel(&p);
            let mut q = p.clone();
            q.retain_faces(&p.f.iter().map(|f| f.iter().all(|&i| (i as usize) < p.v.len())).collect::<Vec<_>>());
            compare(&format!("{name} (filtered)"), &q, &m, &mut DerivedCache::new());
            skipped.push(name);
            continue;
        }
        check_poly(&name, &p);
        n += 1;
    }
    assert!(n >= 25, "only {n} fixtures");
    eprintln!("fixtures compared: {n}; skipped (old code panics, filtered variant compared): {skipped:?}");
    assert_eq!(skipped, vec!["face_out_of_range_vertex".to_string()]);
}

#[test]
fn primitives_are_bit_identical() {
    for g in primitives::GEN_INFO {
        let p = primitives::generate(g.ty, &Params::new()).unwrap();
        check_poly(g.ty, &p);
    }
}

/// A hand-rolled mix of shapes: non-manifold fins, degenerate faces, repeated vertices.
#[test]
fn odd_topology_is_bit_identical() {
    let v = vec![DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z, DVec3::ONE, DVec3::NEG_X, DVec3::new(0.3, 0.2, -1.0), DVec3::new(2.0, 0.1, 0.4)];
    let cases: Vec<Vec<Vec<u32>>> = vec![
        vec![vec![0, 1, 2], vec![1, 0, 3], vec![0, 1, 4], vec![1, 0, 5]],
        vec![vec![0, 1, 2], vec![0, 1, 3]],
        vec![vec![0], vec![], vec![1, 2], vec![2, 1], vec![3, 3, 4], vec![0, 1, 0, 2], vec![0, 1, 2, 1, 3]],
        vec![vec![0, 1, 2], vec![0, 1, 2], vec![2, 1, 0]],
        vec![vec![0, 1, 2, 3, 4, 5, 6, 7], vec![7, 6, 5, 4, 3, 2, 1, 0], vec![0, 2, 4, 6], vec![1, 3, 5, 7, 0]],
        // self-touching fans around vertex 0
        vec![vec![0, 1, 2], vec![0, 2, 3], vec![0, 3, 1], vec![0, 4, 5], vec![0, 5, 6], vec![0, 6, 4]],
    ];
    for (ci, f) in cases.into_iter().enumerate() {
        for soft in [0.0, 30.0, 60.0, 90.0, 180.0] {
            let mut p = PolyMesh::new(v.clone(), f.clone());
            p.soft_angle = soft;
            check_poly(&format!("odd{ci}/soft{soft}"), &p);
            // with explicit hard/soft overrides on some edges
            let t = p.build_topo();
            let map: BTreeMap<String, bool> = t.edges.iter().enumerate().filter(|(i, _)| i % 2 == 0).map(|(i, &(a, b))| (ekey(a, b).to_string(), i % 4 == 0)).collect();
            p.edge_hard = Some(map);
            check_poly(&format!("odd{ci}/soft{soft}/hard"), &p);
        }
    }
}

fn bumpy_grid(w: u32, h: u32) -> PolyMesh {
    let mut v = vec![];
    let mut s = 0x9e3779b97f4a7c15u64;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) as f64 / (1u64 << 53) as f64
    };
    for j in 0..=h {
        for i in 0..=w {
            v.push(DVec3::new(i as f64 + 0.2 * rnd(), j as f64 + 0.2 * rnd(), rnd() * 0.9));
        }
    }
    let mut f = vec![];
    for j in 0..h {
        for i in 0..w {
            let a = j * (w + 1) + i;
            if (i + j) % 7 == 0 {
                f.push(vec![a, a + 1, a + w + 2]);
                f.push(vec![a, a + w + 2, a + w + 1]);
            } else {
                f.push(vec![a, a + 1, a + w + 2, a + w + 1]);
            }
        }
    }
    PolyMesh::new(v, f)
}

#[test]
fn parallel_sized_bumpy_grid_with_overrides() {
    let mut p = bumpy_grid(90, 70); // > 4096 faces: parallel paths
    assert!(p.f.len() >= 4096);
    for soft in [10.0, 45.0, 120.0] {
        p.soft_angle = soft;
        p.edge_hard = None;
        check_poly(&format!("bumpy/soft{soft}"), &p);
        let t = p.build_topo();
        p.edge_hard = Some(t.edges.iter().enumerate().filter(|(i, _)| i % 5 < 2).map(|(i, &(a, b))| (ekey(a, b).to_string(), i % 5 == 0)).collect());
        check_poly(&format!("bumpy/soft{soft}/hard"), &p);
    }
}

#[test]
fn torus_100k_is_bit_identical() {
    let mut p = primitives::torus(3.0, 1.0, 0.0, 316, 316);
    assert_eq!(p.f.len(), 316 * 316);
    check_poly("torus100k", &p);
    // a tight soft angle makes real hard/soft decisions on the curved surface
    p.soft_angle = 0.9;
    check_poly("torus100k/soft0.9", &p);
}

// ------------------------------------------------------------------------------ cache behaviour

fn small_grid_kernel() -> (PolyMesh, Mesh) {
    let mut p = bumpy_grid(12, 9);
    p.uv = Some(p.f.iter().map(|f| Some(f.iter().map(|&k| DVec2::new(k as f64, 0.5)).collect())).collect());
    let m = to_kernel(&p);
    (p, m)
}

fn stats(c: &DerivedCache) -> (u32, u32, u32) {
    let s = c.stats();
    (s.face_normals, s.corner_normals, s.triangulation)
}

#[test]
fn cache_does_not_recompute_without_edit() {
    let (p, m) = small_grid_kernel();
    let mut c = DerivedCache::new();
    compare("grid", &p, &m, &mut c);
    assert_eq!(c.stats(), DerivedStats { face_normals: 1, corner_normals: 1, triangulation: 1 });
    let (a, b, t) = (c.face_normals(&m), c.corner_normals(&m), c.triangulation(&m));
    for _ in 0..5 {
        assert!(Arc::ptr_eq(&a, &c.face_normals(&m)));
        assert!(Arc::ptr_eq(&b, &c.corner_normals(&m)));
        assert!(Arc::ptr_eq(&t, &c.triangulation(&m)));
    }
    // a clone is the same state
    let m2 = m.clone();
    assert!(Arc::ptr_eq(&b, &c.corner_normals(&m2)));
    assert_eq!(stats(&c), (1, 1, 1));
}

#[test]
fn cache_recomputes_after_position_edit() {
    let (_, mut m) = small_grid_kernel();
    let mut c = DerivedCache::new();
    let before = c.corner_normals(&m);
    c.triangulation(&m);
    m.set_pos(VertId(20), m.pos(VertId(20)) + DVec3::new(0.0, 0.0, 0.7));
    let after = c.corner_normals(&m);
    c.triangulation(&m);
    assert_eq!(stats(&c), (2, 2, 2));
    assert!(!Arc::ptr_eq(&before, &after));
    // and the new values are the PolyMesh values of the edited mesh
    let p2 = from_kernel(&m);
    compare("moved", &p2, &m, &mut DerivedCache::new());
    assert_eq!(after.as_slice(), CornerCheck::fresh(&m).as_slice());
    // positions_mut counts as an edit too
    m.positions_mut()[3].x += 0.1;
    c.corner_normals(&m);
    assert_eq!(stats(&c), (3, 3, 2));
}

struct CornerCheck;
impl CornerCheck {
    fn fresh(m: &Mesh) -> inca_mesh::CornerNormals {
        inca_mesh::CornerNormals::compute(m, &inca_mesh::FaceNormals::compute(m))
    }
}

#[test]
fn cache_recomputes_after_topology_edit() {
    let (p, mut m) = small_grid_kernel();
    let mut c = DerivedCache::new();
    c.corner_normals(&m);
    c.triangulation(&m);
    let gone = [3usize, 40, 41];
    for &g in &gone {
        assert!(m.delete_face(FaceId::new(g)));
    }
    c.corner_normals(&m);
    c.triangulation(&m);
    assert_eq!(stats(&c), (2, 2, 2));
    // dead faces are skipped; equals the old code on the same edit done to the PolyMesh
    let mut q = p.clone();
    q.retain_faces(&(0..p.f.len()).map(|i| !gone.contains(&i)).collect::<Vec<_>>());
    compare("deleted", &q, &m, &mut c);
    assert_eq!(stats(&c), (2, 2, 2), "compare on an unchanged mesh must hit");
    // gc renumbers everything: another recompute, still identical
    m.gc();
    compare("deleted+gc", &q, &m, &mut c);
    assert_eq!(stats(&c), (3, 3, 3));
    m.add_vertex(DVec3::new(9.0, 9.0, 9.0));
    c.face_normals(&m);
    assert_eq!(stats(&c), (4, 3, 3));
}

#[test]
fn cache_recomputes_corner_normals_after_edge_hard_change() {
    let (_, mut m) = small_grid_kernel();
    m.set_soft_angle(180.0); // everything smooth, so a hard flag visibly changes the result
    let mut c = DerivedCache::new();
    c.corner_normals(&m);
    c.triangulation(&m);
    assert_eq!(stats(&c), (1, 1, 1));

    // a uv-only edit bumps the attributes counter but not what corner normals read: no recompute
    m.attrs_mut().uv.as_mut().unwrap().corner.set(0, DVec2::new(0.25, 0.75));
    c.corner_normals(&m);
    assert_eq!(stats(&c), (1, 1, 1));

    // an empty sharp layer (all Auto) is the same as none for the normals, but it is a layer change
    m.enable_sharp();
    c.corner_normals(&m);
    assert_eq!(stats(&c), (1, 2, 1));

    // a hard flag on one edge recomputes corner normals only, and changes some of them
    let before = c.corner_normals(&m);
    let e = m.edges().find(|&e| m.edge_face_count(e) == 2).unwrap();
    m.attrs_mut().sharp.as_mut().unwrap().set(e.idx(), Sharp::Hard);
    let after = c.corner_normals(&m);
    assert_eq!(stats(&c), (1, 3, 1));
    assert_ne!(before.as_slice(), after.as_slice());
    // and a soft_angle change does too
    m.set_soft_angle(m.soft_angle() * 0.5);
    c.corner_normals(&m);
    assert_eq!(stats(&c), (1, 4, 1));
    c.triangulation(&m);
    c.face_normals(&m);
    assert_eq!(stats(&c), (1, 4, 1));

    // the result equals the old code fed the same overrides
    let p = from_kernel(&m);
    compare("hard edge", &p, &m, &mut c);
    assert_eq!(stats(&c), (1, 4, 1));
}
