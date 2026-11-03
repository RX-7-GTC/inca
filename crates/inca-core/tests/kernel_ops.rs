//! Equivalence of the kernel ports in `inca_mesh::ops` with the PolyMesh originals: edge loops and
//! rings, face loops, grow/shrink, border, component conversion, `loops`, `add_face_loop`, and face and
//! edge extrusion. The PolyMesh originals of the scene-level selection functions live on as
//! `selection::old`; `scene_selection_matches_old` runs the public ones (cached kernel view plus
//! fallback) against them. Inputs go through `to_kernel`; kernel ids are mapped back through the
//! handles (vertex and face ids are PolyMesh indices) and `topo_edge_order` (`.e[N]`).
//!
//! Cases: every fixture in `src/testdata/meshes/` (except `face_out_of_range_vertex`: the PolyMesh code
//! indexes `v` out of range and panics, and the lenient conversion drops the bad face, so the inputs
//! differ), every primitive in `GEN_INFO`, and a 100x100 torus and 100x100 grid. Calls where the old
//! function panics are skipped and counted.

use inca_core::kernel::{from_kernel, to_kernel, topo_edge_order, try_to_kernel};
use inca_core::math::{DVec2, DVec3};
use inca_core::mesh::{self, ekey, epair, ExtrudeParams, PolyMesh, Topo};
use inca_core::params::Params;
use inca_core::primitives;
use inca_core::scene::{CompMode, CompSel, Scene, SelMode};
use inca_core::selection;
use inca_mesh::{ops, BitSet, EdgeId, FaceId, Mesh, Selection, VertId};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Once;

// ---------------------------------------------------------------- harness

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Run an old implementation; `None` if it panics (its panic message is suppressed).
fn old<T>(f: impl FnOnce() -> T) -> Option<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(|q| q.get()) {
                prev(info)
            }
        }));
    });
    QUIET.with(|q| q.set(true));
    let r = catch_unwind(AssertUnwindSafe(f));
    QUIET.with(|q| q.set(false));
    r.ok()
}

struct Case {
    name: String,
    p: PolyMesh,
    /// large meshes are sampled instead of exhausted
    big: bool,
}

fn corpus() -> Vec<Case> {
    let mut out = vec![];
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/meshes");
    let mut paths: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    paths.sort();
    let mut skipped = vec![];
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let p: PolyMesh = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        if try_to_kernel(&p).is_err() {
            skipped.push(name);
            continue;
        }
        out.push(Case { name, p, big: false });
    }
    assert_eq!(skipped, vec!["face_out_of_range_vertex.json".to_string()], "only the out-of-range fixture is skipped");
    assert!(out.len() >= 30, "fixtures: {}", out.len());
    for g in primitives::GEN_INFO {
        let p = primitives::generate(g.ty, &Params::new()).unwrap();
        out.push(Case { name: g.ty.to_string(), p, big: false });
    }
    out.push(Case { name: "torus100".into(), p: primitives::torus(1.0, 0.25, 0.0, 100, 100), big: true });
    let mut pp = Params::new();
    pp.insert("subdivisionsWidth".into(), serde_json::json!(100));
    pp.insert("subdivisionsHeight".into(), serde_json::json!(100));
    out.push(Case { name: "grid100".into(), p: primitives::generate("polyPlane", &pp).unwrap(), big: true });
    out
}

/// Kernel mesh for `p` plus the `.e[N]` <-> `EdgeId` maps.
struct K {
    m: Mesh,
    topo: std::sync::Arc<Topo>,
    /// `.e[N]` -> kernel edge
    order: Vec<EdgeId>,
    /// kernel edge -> `.e[N]`
    rank: HashMap<EdgeId, usize>,
}

impl K {
    fn new(p: &PolyMesh) -> K {
        let m = to_kernel(p);
        m.check().unwrap();
        let order = topo_edge_order(&m);
        let rank = order.iter().enumerate().map(|(i, &e)| (e, i)).collect();
        K { m, topo: p.topo(), order, rank }
    }
    fn eid(&self, a: u32, b: u32) -> EdgeId {
        self.order[self.topo.edge(a, b).expect("edge")]
    }
    fn pair(&self, e: EdgeId) -> (u32, u32) {
        self.topo.edges[self.rank[&e]]
    }
}

/// Up to `n` evenly spread indices below `len` (all of them when `len <= n`).
fn sample(len: usize, n: usize) -> Vec<usize> {
    if len <= n {
        (0..len).collect()
    } else {
        (0..n).map(|i| i * len / n).collect()
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

// ---------------------------------------------------------------- loops, rings, face loops

#[test]
fn edge_loop_and_ring_match() {
    let (mut n, mut skipped) = (0usize, 0usize);
    for c in corpus() {
        let k = K::new(&c.p);
        let (pm, topo) = (&c.p, &k.topo);
        for i in sample(topo.edges.len(), if c.big { 400 } else { usize::MAX }) {
            let (a, b) = topo.edges[i];
            for (x, y) in [(a, b), (b, a)] {
                match old(|| mesh::edge_loop(pm, topo, x, y)) {
                    Some(want) => {
                        let got: Vec<(u32, u32)> = ops::edge_loop(&k.m, VertId(x), VertId(y)).into_iter().map(|e| k.pair(e)).collect();
                        assert_eq!(got, want, "{}: edge_loop({x}, {y})", c.name);
                        n += 1;
                    }
                    None => skipped += 1,
                }
                match old(|| mesh::edge_ring(pm, topo, x, y)) {
                    Some(want) => {
                        let got: Vec<(u32, u32)> = ops::edge_ring(&k.m, VertId(x), VertId(y)).into_iter().map(|(p, q)| (p.0, q.0)).collect();
                        assert_eq!(got, want, "{}: edge_ring({x}, {y})", c.name);
                        n += 1;
                    }
                    None => skipped += 1,
                }
            }
        }
        // a pair that is not an edge: the ring is the pair itself; the kernel loop is empty (documented)
        if pm.v.len() >= 2 {
            let nv = pm.v.len() as u32;
            if let Some((a, b)) = (0..nv).flat_map(|a| (0..nv).map(move |b| (a, b))).find(|&(a, b)| a != b && topo.edge(a, b).is_none()) {
                assert_eq!(mesh::edge_ring(pm, topo, a, b), vec![(a, b)]);
                assert_eq!(ops::edge_ring(&k.m, VertId(a), VertId(b)), vec![(VertId(a), VertId(b))]);
                assert_eq!(mesh::edge_loop(pm, topo, a, b), vec![epair(a, b)]);
                assert!(ops::edge_loop(&k.m, VertId(a), VertId(b)).is_empty());
            }
        }
    }
    eprintln!("edge_loop/edge_ring: {n} calls compared, {skipped} skipped (old panicked)");
    assert!(n > 10_000);
}

#[test]
fn face_loop_matches() {
    let (mut n, mut skipped) = (0usize, 0usize);
    for c in corpus() {
        let k = K::new(&c.p);
        let (pm, topo) = (&c.p, &k.topo);
        let mut pairs: Vec<(usize, usize)> = vec![];
        for i in sample(topo.edges.len(), if c.big { 300 } else { usize::MAX }) {
            let fs = &topo.edge_faces[i];
            for &fa in fs {
                for &fb in fs {
                    pairs.push((fa, fb));
                }
            }
        }
        let nf = pm.f.len();
        for fa in sample(nf, 40) {
            pairs.push((fa, (fa + 7) % nf));
            pairs.push((fa, nf + 3));
        }
        pairs.push((nf + 1, 0));
        for (fa, fb) in pairs {
            match old(|| selection::face_loop(pm, topo, fa, fb)) {
                Some(want) => {
                    let got = ops::face_loop(&k.m, FaceId::new(fa), FaceId::new(fb)).map(|v| v.into_iter().map(|f| f.idx()).collect::<Vec<_>>());
                    assert_eq!(got, want, "{}: face_loop({fa}, {fb})", c.name);
                    n += 1;
                }
                None => skipped += 1,
            }
        }
    }
    eprintln!("face_loop: {n} calls compared, {skipped} skipped (old panicked)");
    assert!(n > 2_000);
}

// ---------------------------------------------------------------- scene-level selection ops

/// A scene with `p` as the one hilited mesh; returns the scene, its id and the mesh as stored.
fn scene_of(p: &PolyMesh) -> (Scene, String, PolyMesh) {
    let mut s = Scene::new();
    let id = s.create_mesh_from(p.clone(), "km", None, None);
    s.select(std::slice::from_ref(&id), SelMode::Replace);
    // 3.0 keeps the component-mode hilite separate from the object selection; grow/convert walk the hilite
    s.set_hilite(std::slice::from_ref(&id));
    let stored = s.node(&id).unwrap().mesh().unwrap().mesh.as_ref().clone();
    assert_eq!((&stored.v, &stored.f), (&p.v, &p.f));
    (s, id, stored)
}

fn to_comp(k: &K, s: &Selection) -> CompSel {
    CompSel {
        v: s.verts.ones().map(|i| i as u32).collect(),
        e: s.edges.ones().map(|i| k.pair(EdgeId::new(i))).collect(),
        f: s.faces.ones().collect(),
    }
}

fn to_sel(k: &K, c: &CompSel) -> Selection {
    let mut s = Selection::for_mesh(&k.m);
    c.v.iter().for_each(|&v| s.select_vert(VertId(v), true));
    c.e.iter().for_each(|&(a, b)| s.select_edge(k.eid(a, b), true));
    c.f.iter().for_each(|&f| s.select_face(FaceId::new(f), true));
    s
}

/// Test selections: empty, single elements, sparse and dense random subsets, everything.
fn selections(k: &K, p: &PolyMesh, rng: &mut Rng) -> Vec<CompSel> {
    let (nv, ne, nf) = (p.v.len(), k.topo.edges.len(), p.f.len());
    let mut out = vec![CompSel::default()];
    let pick = |rng: &mut Rng, n: usize, per: u64| -> Vec<usize> { (0..n).filter(|_| rng.next(100) < per).collect() };
    for per in [8u64, 35, 70] {
        out.push(CompSel { v: pick(rng, nv, per).into_iter().map(|i| i as u32).collect(), ..Default::default() });
        out.push(CompSel { e: pick(rng, ne, per).into_iter().map(|i| k.topo.edges[i]).collect(), ..Default::default() });
        out.push(CompSel { f: pick(rng, nf, per).into_iter().collect(), ..Default::default() });
        // mixed domains (for conversion)
        out.push(CompSel {
            v: pick(rng, nv, per / 2).into_iter().map(|i| i as u32).collect(),
            e: pick(rng, ne, per / 2).into_iter().map(|i| k.topo.edges[i]).collect(),
            f: pick(rng, nf, per / 3).into_iter().collect(),
        });
    }
    if nv > 0 {
        out.push(CompSel { v: [rng.next(nv as u64) as u32].into(), ..Default::default() });
    }
    if ne > 0 {
        out.push(CompSel { e: [k.topo.edges[rng.next(ne as u64) as usize]].into(), ..Default::default() });
    }
    if nf > 0 {
        out.push(CompSel { f: [rng.next(nf as u64) as usize].into(), ..Default::default() });
    }
    out.push(CompSel { v: (0..nv as u32).collect(), e: k.topo.edges.iter().copied().collect(), f: (0..nf).collect() });
    out
}

/// Run a scene-level selection function on `c` (with comp mode `mode`); the resulting selection.
fn run_scene(s: &mut Scene, id: &str, mode: CompMode, c: &CompSel, f: impl FnOnce(&mut Scene)) -> Option<CompSel> {
    s.comp_mode = Some(mode);
    s.comp.insert(id.to_string(), c.clone());
    old(|| f(s)).map(|_| s.comp_sel(id))
}

#[test]
fn grow_shrink_convert_border_loops_match() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let (mut n, mut skipped, mut non_edge_ring_pairs, mut face_path_fallbacks, mut convert_fallbacks) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for c in corpus() {
        let k = K::new(&c.p);
        let (mut s, id, stored) = scene_of(&c.p);
        let sels = selections(&k, &stored, &mut rng);
        for cs in &sels {
            let ks = to_sel(&k, cs);
            assert_eq!(to_comp(&k, &ks), *cs);
            for shrink in [false, true] {
                for mode in [CompMode::Vertex, CompMode::Edge, CompMode::Face] {
                    let Some(want) = run_scene(&mut s, &id, mode, cs, |s| selection::old::grow(s, shrink)) else {
                        skipped += 1;
                        continue;
                    };
                    let mut got = ks.clone();
                    match (mode, shrink) {
                        (CompMode::Vertex, false) => got.verts = ops::grow_verts(&k.m, &ks.verts),
                        (CompMode::Vertex, true) => got.verts = ops::shrink_verts(&k.m, &ks.verts),
                        (CompMode::Edge, false) => got.edges = ops::grow_edges(&k.m, &ks.edges),
                        (CompMode::Edge, true) => got.edges = ops::shrink_edges(&k.m, &ks.edges),
                        (CompMode::Face, false) => got.faces = ops::grow_faces(&k.m, &ks.faces),
                        (CompMode::Face, true) => got.faces = ops::shrink_faces(&k.m, &ks.faces),
                    }
                    assert_eq!(to_comp(&k, &got), want, "{}: grow {mode:?} shrink {shrink}", c.name);
                    n += 1;
                }
            }
            // 3.0's `selection::convert` is Maya's explicit Convert Selection: it reads only the active
            // mode's set (`from`) and leaves the other modes' sets alone, where the kernel ports
            // (`to_verts`/`to_edges`/`to_faces`) take the whole selection as the earlier convert did. So each
            // case feeds a selection holding only the `from` set and compares only the `to` set. Cases where
            // the two definitions differ by design are not compared:
            //   * Edge -> Face: 3.0 picks faces touching a selected edge, the kernel faces whose corners all
            //     lie on selected edges.
            //   * Vertex -> Edge and Vertex -> Face with no complete edge or face: 3.0 falls back to the
            //     incident edges or faces, the kernel returns nothing.
            //   * `from == to`: 3.0 keeps the set, the kernel op is not a conversion.
            for (from, to) in [(CompMode::Edge, CompMode::Vertex), (CompMode::Face, CompMode::Vertex), (CompMode::Face, CompMode::Edge), (CompMode::Vertex, CompMode::Edge), (CompMode::Vertex, CompMode::Face)] {
                let only = match from {
                    CompMode::Vertex => CompSel { v: cs.v.clone(), ..Default::default() },
                    CompMode::Edge => CompSel { e: cs.e.clone(), ..Default::default() },
                    CompMode::Face => CompSel { f: cs.f.clone(), ..Default::default() },
                };
                let Some(want) = run_scene(&mut s, &id, from, &only, |s| selection::old::convert(s, to)) else {
                    skipped += 1;
                    continue;
                };
                let ko = to_sel(&k, &only);
                let mut got = Selection::for_mesh(&k.m);
                match to {
                    CompMode::Vertex => got.verts = ops::to_verts(&k.m, &ko),
                    CompMode::Edge => got.edges = ops::to_edges(&k.m, &ko),
                    CompMode::Face => got.faces = ops::to_faces(&k.m, &ko),
                }
                let got = to_comp(&k, &got);
                let w = match to {
                    CompMode::Vertex => want.v == got.v,
                    CompMode::Edge => want.e == got.e,
                    CompMode::Face => want.f == got.f,
                };
                if !w {
                    let fallback = from == CompMode::Vertex && match to { CompMode::Edge => got.e.is_empty(), _ => got.f.is_empty() };
                    assert!(fallback, "{}: convert {from:?} -> {to:?}: 3.0 {want:?}, kernel {got:?}", c.name);
                    convert_fallbacks += 1;
                    continue;
                }
                n += 1;
            }
            if c.big && cs.e.len() > 64 {
                continue;
            }
            for ring in [false, true] {
                let Some(mut want) = run_scene(&mut s, &id, CompMode::Edge, cs, |s| selection::old::loops(s, ring)) else {
                    skipped += 1;
                    continue;
                };
                // the old ring adds vertex pairs that are not edges on quads repeating a vertex
                let before = want.e.len();
                want.e.retain(|&(a, b)| k.topo.edge(a, b).is_some());
                non_edge_ring_pairs += before - want.e.len();
                let mut got = ks.clone();
                got.edges = ops::loops(&k.m, &ks.edges, ring);
                assert_eq!(to_comp(&k, &got), want, "{}: loops ring {ring}", c.name);
                n += 1;
            }
        }
        let want = run_scene(&mut s, &id, CompMode::Edge, &CompSel::default(), selection::old::border).unwrap();
        let mut got = Selection::for_mesh(&k.m);
        got.edges = ops::border_edges(&k.m);
        assert_eq!(to_comp(&k, &got), want, "{}: border", c.name);
        // add_face_loop from a face selection
        for cs in sels.iter().filter(|x| !x.f.is_empty() && x.f.len() < 200) {
            for face in sample(stored.f.len(), 12) {
                s.comp_mode = Some(CompMode::Face);
                s.comp.insert(id.clone(), cs.clone());
                let Some(ok) = old(|| selection::old::add_face_loop(&mut s, &id, face)) else {
                    skipped += 1;
                    continue;
                };
                let ks = to_sel(&k, cs);
                let got = ops::add_face_loop(&k.m, &ks.faces, FaceId::new(face));
                // 3.0 falls back to `face_path` (the partial loop between two non-adjacent faces on a loop)
                // when no selected face borders `face`; the kernel has no port of it yet, so such calls
                // (old true, kernel None) are counted and skipped.
                if ok && got.is_none() {
                    face_path_fallbacks += 1;
                    continue;
                }
                assert_eq!(got.is_some(), ok, "{}: add_face_loop({face})", c.name);
                let mut all = cs.f.clone();
                all.extend(got.unwrap_or_default().into_iter().map(|f| f.idx()));
                assert_eq!(all, s.comp_sel(&id).f, "{}: add_face_loop({face})", c.name);
                n += 1;
            }
        }
        n += 1;
    }
    eprintln!("selection ops: {n} calls compared, {skipped} skipped (old panicked), {non_edge_ring_pairs} non-edge ring pairs dropped, {face_path_fallbacks} add_face_loop calls that use 3.0's face_path fallback and {convert_fallbacks} vertex-convert calls that use 3.0's fallback not compared");
    assert!(n > 3_000);
}

/// Every public `selection` entry point, run through the Scene (cached kernel view plus fallback),
/// against `selection::old` on an identical scene: the same `CompSel`, comp mode and return value.
/// Also covers selections the kernel cannot hold (stale indices, non-edge and unordered pairs) and
/// the fixture with out-of-range face vertices, which both take the old path.
#[test]
fn scene_selection_matches_old() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut n, mut skipped) = (0usize, 0usize);
    let mut cases: Vec<Case> = corpus();
    let bad = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testdata/meshes/face_out_of_range_vertex.json");
    cases.push(Case { name: "face_out_of_range_vertex".into(), p: serde_json::from_str(&std::fs::read_to_string(bad).unwrap()).unwrap(), big: false });
    for c in cases {
        let (mut s, id, stored) = scene_of(&c.p);
        let (mut t, tid, _) = scene_of(&c.p);
        let kernel_ok = s.kernel_mesh_exact(&id).is_some();
        assert_eq!(kernel_ok, try_to_kernel(&c.p).is_ok(), "{}: exact kernel view", c.name);
        let mut sels = if kernel_ok {
            let k = K::new(&stored);
            selections(&k, &stored, &mut rng)
        } else {
            vec![CompSel::default(), CompSel { v: [0].into(), f: [0].into(), ..Default::default() }]
        };
        if c.big {
            sels.retain(|x| x.v.len() + x.e.len() + x.f.len() < 2_000);
        }
        // components the kernel has no id for
        let (nv, nf) = (stored.v.len() as u32, stored.f.len());
        sels.push(CompSel { v: [nv, nv + 5].into(), e: [(0, nv), (1, 0)].into(), f: [nf, nf + 9].into() });
        if let Some(&(a, b)) = stored.topo().edges.first() {
            sels.push(CompSel { v: [a].into(), e: [(a, b), (b.max(a), a.min(b))].into(), f: [0].into() });
        }
        let modes = [CompMode::Vertex, CompMode::Edge, CompMode::Face];
        let mut check = |what: String, mode: CompMode, cs: &CompSel, f: &dyn Fn(&mut Scene, &str) -> bool, g: &dyn Fn(&mut Scene, &str) -> bool| {
            t.comp_mode = Some(mode);
            t.comp.insert(tid.clone(), cs.clone());
            let Some(want) = old(|| g(&mut t, &tid)) else {
                skipped += 1;
                return;
            };
            s.comp_mode = Some(mode);
            s.comp.insert(id.clone(), cs.clone());
            // a warm view, so the cases that only use a cached one take the kernel path too
            let _ = s.kernel_mesh_exact(&id);
            let got = f(&mut s, &id);
            assert_eq!(got, want, "{}: {what}: return value", c.name);
            assert_eq!(s.comp_sel(&id), t.comp_sel(&tid), "{}: {what}", c.name);
            assert_eq!(s.comp_mode, t.comp_mode, "{}: {what}: mode", c.name);
            n += 1;
        };
        for cs in &sels {
            for mode in modes {
                for b in [false, true] {
                    check(format!("grow {mode:?} shrink {b}"), mode, cs, &|s, _| (selection::grow(s, b), true).1, &|s, _| (selection::old::grow(s, b), true).1);
                    check(format!("all {mode:?} invert {b}"), mode, cs, &|s, _| (selection::all_components(s, b), true).1, &|s, _| (selection::old::all_components(s, b), true).1);
                }
                for from in modes {
                    check(format!("convert {from:?} to {mode:?}"), from, cs, &|s, _| (selection::convert(s, mode), true).1, &|s, _| (selection::old::convert(s, mode), true).1);
                }
            }
            if !(c.big && cs.e.len() > 64) {
                for ring in [false, true] {
                    check(format!("loops ring {ring}"), CompMode::Edge, cs, &|s, _| (selection::loops(s, ring), true).1, &|s, _| (selection::old::loops(s, ring), true).1);
                }
            }
            if cs.f.len() < 200 {
                for face in sample(nf + 2, 8) {
                    check(format!("add_face_loop({face})"), CompMode::Face, cs, &|s, id| selection::add_face_loop(s, id, face), &|s, id| selection::old::add_face_loop(s, id, face));
                    check(format!("remove_face_loop({face})"), CompMode::Face, cs, &|s, id| selection::remove_face_loop(s, id, face), &|s, id| selection::old::remove_face_loop(s, id, face));
                }
            }
        }
        check("border".into(), CompMode::Edge, &CompSel::default(), &|s, _| (selection::border(s), true).1, &|s, _| (selection::old::border(s), true).1);
    }
    eprintln!("scene selection: {n} calls compared, {skipped} skipped (old panicked)");
    assert!(n > 20_000, "{n}");
}

// ---------------------------------------------------------------- extrusion

/// The parts of a PolyMesh an edit cannot carry over exactly (see "Ops" in `docs/inca-mesh.md`),
/// reduced the same way on both sides: `uv`/`fm` lists padded or cut to the face count, a face UV list
/// with the wrong corner count read as `None`, and `edgeHard`/`displayEdges` entries kept only when they
/// name an edge both before (`input`) and after the op (first entry per edge for `displayEdges`).
fn normalize(out: &PolyMesh, input: &PolyMesh) -> PolyMesh {
    let mut q = out.clone();
    let nf = q.f.len();
    if let Some(uv) = q.uv.as_mut() {
        uv.resize(nf, None);
        for (u, f) in uv.iter_mut().zip(&out.f) {
            if u.as_ref().is_some_and(|u| u.len() != f.len()) {
                *u = None;
            }
        }
    }
    if let Some(fm) = q.fm.as_mut() {
        fm.resize(nf, None);
    }
    let (ti, to) = (input.build_topo(), out.build_topo());
    let both = |a: u32, b: u32| ti.edge(a, b).is_some() && to.edge(a, b).is_some();
    if let Some(h) = q.edge_hard.as_mut() {
        let live: HashSet<String> = to.edges.iter().filter(|&&(a, b)| both(a, b)).map(|&(a, b)| ekey(a, b).to_string()).collect();
        h.retain(|k, _| live.contains(k));
    }
    if let Some(d) = q.display_edges.as_mut() {
        let mut seen = HashSet::new();
        d.retain(|&[a, b]| both(a, b) && seen.insert(epair(a, b)));
    }
    q
}

/// Compare an old op's output with the kernel's, field by field: `v` and `f` exactly, the attribute
/// fields after `normalize`. Returns the attribute fields that needed the normalization (empty = the
/// two PolyMeshes are equal as they are).
fn same_mesh(what: &str, input: &PolyMesh, old: &PolyMesh, m: &Mesh) -> Vec<&'static str> {
    m.check().unwrap_or_else(|e| panic!("{what}: kernel invariant: {e}"));
    let new = from_kernel(m);
    // .e[N] of the exported mesh is topo_edge_order, and the kernel's edge face order is topo()'s
    let t = new.build_topo();
    let order = topo_edge_order(m);
    let pairs: Vec<(u32, u32)> = order.iter().map(|&e| (m.edge_pair(e).0 .0, m.edge_pair(e).1 .0)).collect();
    assert_eq!(pairs, t.edges, "{what}: topo_edge_order");
    let rank: HashMap<FaceId, usize> = m.faces().enumerate().map(|(i, f)| (f, i)).collect();
    for (i, &e) in order.iter().enumerate() {
        let fs: Vec<usize> = m.edge_faces(e).map(|f| rank[&f]).collect();
        assert_eq!(fs, t.edge_faces[i], "{what}: edge_faces of .e[{i}]");
    }
    // positions bit for bit (`==` on f64), vertex and face order exactly
    assert_eq!(old.v.len(), new.v.len(), "{what}: vertex count");
    for (i, (x, y)) in old.v.iter().zip(&new.v).enumerate() {
        assert_eq!(x, y, "{what}: v[{i}]");
    }
    assert_eq!(old.f, new.f, "{what}: faces");
    assert_eq!(old.soft_angle, new.soft_angle, "{what}: softAngle");
    let mut raw = vec![];
    if old.uv != new.uv {
        raw.push("uv");
    }
    if old.fm != new.fm {
        raw.push("fm");
    }
    if old.edge_hard != new.edge_hard {
        raw.push("edgeHard");
    }
    if old.display_edges != new.display_edges {
        raw.push("displayEdges");
    }
    if raw.is_empty() {
        assert_eq!(old, &new, "{what}");
        return raw;
    }
    let (a, b) = (normalize(old, input), normalize(&new, input));
    assert_eq!(a.uv, b.uv, "{what}: uv");
    assert_eq!(a.fm, b.fm, "{what}: fm");
    assert_eq!(a.edge_hard, b.edge_hard, "{what}: edgeHard");
    assert_eq!(a.display_edges, b.display_edges, "{what}: displayEdges");
    assert_eq!(a, b, "{what}");
    raw
}

/// Field -> cases that needed it normalized.
type Norm = std::collections::BTreeMap<&'static str, BTreeSet<String>>;

fn kparams(p: &ExtrudeParams) -> ops::ExtrudeParams {
    ops::ExtrudeParams { local_translate_z: p.local_translate_z, translate: p.translate, offset: p.offset, divisions: p.divisions, keep_faces_together: p.keep_faces_together }
}

/// Adds UVs, materials and edge flags to a mesh without them, so the attribute paths run everywhere.
fn with_attrs(p: &PolyMesh) -> PolyMesh {
    let mut q = p.clone();
    if q.uv.is_none() {
        q.uv = Some(q.f.iter().enumerate().map(|(i, f)| (i % 3 != 1).then(|| f.iter().enumerate().map(|(c, &v)| DVec2::new(v as f64 * 0.125, c as f64 * 0.25 + i as f64)).collect())).collect());
    }
    if q.fm.is_none() {
        q.fm = Some((0..q.f.len()).map(|i| (i % 4 != 0).then(|| format!("m{}", i % 3))).collect());
    }
    if q.edge_hard.is_none() {
        let t = q.build_topo();
        q.edge_hard = Some(t.edges.iter().enumerate().filter(|(i, _)| i % 5 < 2).map(|(i, &(a, b))| (ekey(a, b).to_string(), i % 2 == 0)).collect());
    }
    if q.display_edges.is_none() {
        let t = q.build_topo();
        q.display_edges = Some(t.edges.iter().enumerate().filter(|(i, _)| i % 3 == 0).map(|(i, &(a, b))| if i % 2 == 0 { [b, a] } else { [a, b] }).collect());
    }
    q
}

#[test]
fn extrude_faces_matches() {
    let params = [
        ExtrudeParams::default(),
        ExtrudeParams { local_translate_z: 0.5, ..Default::default() },
        ExtrudeParams { local_translate_z: 0.25, offset: 0.1, translate: DVec3::new(0.5, -0.25, 0.125), divisions: 3, keep_faces_together: true, ..Default::default() },
        ExtrudeParams { local_translate_z: -0.3, offset: -0.2, translate: DVec3::new(0.0, 0.75, 0.0), divisions: 2, keep_faces_together: false, ..Default::default() },
    ];
    let (mut n, mut exact, mut skipped) = (0usize, 0usize, 0usize);
    let mut normalized = Norm::new();
    for c in corpus() {
        for (variant, p) in [("", c.p.clone()), (" +attrs", with_attrs(&c.p))] {
            if c.big && !variant.is_empty() {
                continue;
            }
            let nf = p.f.len();
            let mut lists: Vec<Vec<usize>> = vec![(0..nf).collect(), (0..nf).step_by(3).collect(), vec![], vec![0, nf + 5]];
            lists.extend(sample(nf, if c.big { 4 } else { 24 }).into_iter().map(|f| vec![f]));
            if c.big {
                // a 10x10 patch of the grid/torus
                lists.push((0..10).flat_map(|j| (0..10).map(move |i| j * 100 + i)).collect());
            }
            for (pi, ep) in params.iter().enumerate() {
                if c.big && pi != 2 {
                    continue;
                }
                for faces in &lists {
                    let what = format!("{}{variant}: extrude_faces {faces:?} params {pi}", c.name);
                    let Some(want) = old(|| mesh::op_extrude_faces(&p, faces, ep)) else {
                        skipped += 1;
                        continue;
                    };
                    let mut m = to_kernel(&p);
                    let v0 = m.versions();
                    let sel = ops::extrude_faces(&mut m, &faces.iter().map(|&f| FaceId::new(f)).collect::<Vec<_>>(), &kparams(ep));
                    assert_eq!(sel.iter().map(|f| f.idx()).collect::<Vec<_>>(), want.select_faces.clone().unwrap_or_default(), "{what}: selection");
                    let changed = want.mesh.f != p.f || want.mesh.v.len() != p.v.len();
                    assert_eq!(m.versions().topology != v0.topology, changed, "{what}: topology version");
                    let raw = same_mesh(&what, &p, &want.mesh, &m);
                    if raw.is_empty() {
                        exact += 1;
                    }
                    for field in raw {
                        normalized.entry(field).or_default().insert(format!("{}{variant}", c.name));
                    }
                    n += 1;
                }
            }
        }
    }
    eprintln!("extrude_faces: {n} compared ({exact} exact), {skipped} skipped (old panicked); normalized: {normalized:#?}");
    assert!(n > 2_000);
}

#[test]
fn extrude_edges_matches() {
    let (mut n, mut exact, mut skipped) = (0usize, 0usize, 0usize);
    let mut normalized = Norm::new();
    for c in corpus() {
        for (variant, p) in [("", c.p.clone()), (" +attrs", with_attrs(&c.p))] {
            if c.big && !variant.is_empty() {
                continue;
            }
            let t = p.build_topo();
            let ne = t.edges.len();
            let mut lists: Vec<Vec<(u32, u32)>> = vec![t.edges.clone(), t.edges.iter().step_by(2).map(|&(a, b)| (b, a)).collect(), vec![], vec![(0, 0), (1, 99_999)]];
            for i in sample(ne, if c.big { 4 } else { 40 }) {
                let (a, b) = t.edges[i];
                lists.push(vec![(a, b)]);
                lists.push(vec![(b, a)]);
                lists.push(vec![(a, b), (a, b)]);
            }
            if ne > 1 {
                lists.push(vec![t.edges[0], t.edges[ne - 1], t.edges[ne / 2]]);
            }
            for (offset, translate) in [(0.0, DVec3::ZERO), (0.3, DVec3::new(0.0, 0.1, -0.2))] {
                for edges in &lists {
                    if c.big && edges.len() > 4 && offset == 0.0 {
                        continue;
                    }
                    let what = format!("{}{variant}: extrude_edges {:?}.. offset {offset}", c.name, &edges[..edges.len().min(4)]);
                    let Some(want) = old(|| mesh::op_extrude_edges(&p, edges, offset, translate)) else {
                        skipped += 1;
                        continue;
                    };
                    let mut m = to_kernel(&p);
                    let sel = ops::extrude_edges(&mut m, &edges.iter().map(|&(a, b)| (VertId(a), VertId(b))).collect::<Vec<_>>(), offset, translate);
                    assert_eq!(sel.iter().map(|(a, b)| (a.0, b.0)).collect::<Vec<_>>(), want.select_edges.clone().unwrap_or_default(), "{what}: selection");
                    let raw = same_mesh(&what, &p, &want.mesh, &m);
                    if raw.is_empty() {
                        exact += 1;
                    }
                    for field in raw {
                        normalized.entry(field).or_default().insert(format!("{}{variant}", c.name));
                    }
                    n += 1;
                }
            }
        }
    }
    eprintln!("extrude_edges: {n} compared ({exact} exact), {skipped} skipped (old panicked); normalized: {normalized:#?}");
    assert!(n > 2_000);
}

/// Queries on an extruded kernel mesh match the old queries on the old extruded mesh, with ids mapped
/// through `topo_edge_order` (the kernel's `EdgeId`s are no longer `.e[N]` after the rewire).
#[test]
fn queries_after_extrude_match() {
    let ep = ExtrudeParams { local_translate_z: 0.4, offset: 0.05, divisions: 2, ..Default::default() };
    let mut cases = 0;
    let (mut ordered_ok, mut ordered_n) = (0usize, 0usize);
    for c in corpus().into_iter().filter(|c| !c.big) {
        let nf = c.p.f.len();
        for faces in [(0..nf).step_by(2).collect::<Vec<_>>(), sample(nf, 1)] {
            let Some(want) = old(|| mesh::op_extrude_faces(&c.p, &faces, &ep)) else { continue };
            let pm = want.mesh;
            let mut m = to_kernel(&c.p);
            ops::extrude_faces(&mut m, &faces.iter().map(|&f| FaceId::new(f)).collect::<Vec<_>>(), &kparams(&ep));
            let topo = pm.topo();
            let order = topo_edge_order(&m);
            let pair = |e: EdgeId| (m.edge_pair(e).0 .0, m.edge_pair(e).1 .0);
            let border: BTreeSet<(u32, u32)> = ops::border_edges(&m).ones().map(|i| pair(EdgeId::new(i))).collect();
            let want_border: BTreeSet<(u32, u32)> = topo.edges.iter().enumerate().filter(|(i, _)| topo.edge_faces[*i].len() == 1).map(|(_, &e)| e).collect();
            assert_eq!(border, want_border, "{}: border after extrude", c.name);
            for (i, &e) in order.iter().enumerate() {
                let (a, b) = topo.edges[i];
                assert_eq!(pair(e), (a, b));
                if let Some(w) = old(|| mesh::edge_ring(&pm, &topo, a, b)) {
                    let got: Vec<(u32, u32)> = ops::edge_ring(&m, VertId(a), VertId(b)).into_iter().map(|(p, q)| (p.0, q.0)).collect();
                    assert_eq!(got, w, "{}: edge_ring after extrude", c.name);
                }
                if let Some(w) = old(|| mesh::edge_loop(&pm, &topo, a, b)) {
                    let got: Vec<(u32, u32)> = ops::edge_loop(&m, VertId(a), VertId(b)).into_iter().map(pair).collect();
                    ordered_n += 1;
                    if got == w {
                        ordered_ok += 1;
                    } else {
                        // Where several edges at a 4-edge vertex share no face with the current one, the
                        // last in EdgeId order wins; after an edit that order differs from .e[N] order.
                        assert_eq!(got[0], w[0], "{}: edge_loop({a}, {b}) after extrude", c.name);
                    }
                }
            }
            let mut vs = BitSet::new(m.vert_capacity());
            (0..m.vert_capacity()).step_by(3).for_each(|i| vs.insert(i));
            let grown: BTreeSet<u32> = ops::grow_verts(&m, &vs).ones().map(|i| i as u32).collect();
            let mut want_grown: BTreeSet<u32> = vs.ones().map(|i| i as u32).collect();
            for v in vs.ones() {
                for &f in &topo.vert_faces[v] {
                    want_grown.extend(pm.f[f].iter().copied());
                }
            }
            assert_eq!(grown, want_grown, "{}: grow after extrude", c.name);
            cases += 1;
        }
    }
    eprintln!("queries after extrude: {cases} meshes, edge_loop identical order {ordered_ok}/{ordered_n}");
    assert!(cases > 40);
}
