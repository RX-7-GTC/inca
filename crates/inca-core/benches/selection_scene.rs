//! Scene-level selection cost at 100k faces: the public `selection::*` functions as the app calls
//! them, with a warm cache and as the first call after an edit.
//!
//! Run: cargo bench -p inca-core --bench selection_scene
//!
//! Same fixture as `kernel_vs_old.rs`: a closed all-quad 316x316 torus (99,856 faces), a mid-mesh seed
//! edge for loop and ring, a 31x31 face patch (about 1%) for grow, shrink and convert. Case names are
//! `<op>/<warm|after_edit>` for `selection::<op>` and `<op>/old_<warm|after_edit>` for the PolyMesh
//! code `selection::old::<op>` (kernel cache bypassed).
//!   warm        the selection is reset, everything cached (topology cache, kernel view)
//!   after_edit  as warm, but the node's `rev` is bumped and the `PolyMesh` topology cache dropped
//!               first, which is what an edit leaves behind: a new mesh under a new rev, nothing
//!               cached. The case includes everything the first selection op after an edit builds.

use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkGroup, Criterion};
use inca_core::mesh::epair;
use inca_core::primitives::torus;
use inca_core::scene::{CompMode, CompSel, Scene, SelMode};
use inca_core::selection;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::time::Duration;

const N: usize = 316;
const PATCH_SIDE: usize = 31;

fn vid(i: usize, j: usize) -> u32 {
    ((i % N) * N + j % N) as u32
}

fn tune(g: &mut BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    g.sample_size(20).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(5));
}

struct Fx {
    scene: Scene,
    id: String,
}

impl Fx {
    /// Component mode and selection for one case.
    fn set(&mut self, mode: CompMode, sel: &CompSel) {
        self.scene.comp_mode = Some(mode);
        self.scene.comp.insert(self.id.clone(), sel.clone());
    }
    /// What an edit leaves behind: a new rev, no cached topology.
    fn edit(&mut self) {
        let n = self.scene.nodes.get_mut(&self.id).unwrap();
        n.rev += 1;
        n.mesh().unwrap().mesh.invalidate_topo_cache();
    }
}

fn bench_all(c: &mut Criterion) {
    let pm = torus(3.0, 1.0, 0.0, N, N);
    assert_eq!(pm.f.len(), N * N);
    let mut scene = Scene::new();
    let id = scene.create_mesh_from(pm, "bench", None, None);
    scene.select(std::slice::from_ref(&id), SelMode::Replace);
    scene.set_comp_mode(Some(CompMode::Edge));
    let (i0, j0) = (N / 2, N / 2);
    let faces: BTreeSet<usize> = (0..PATCH_SIDE).flat_map(|di| (0..PATCH_SIDE).map(move |dj| (i0 + di) * N + j0 + dj)).collect();
    let verts: BTreeSet<u32> = (0..=PATCH_SIDE).flat_map(|di| (0..=PATCH_SIDE).map(move |dj| vid(i0 + di, j0 + dj))).collect();
    let edge = CompSel { e: [epair(vid(i0, j0), vid(i0, j0 + 1))].into(), ..Default::default() };
    let faces = CompSel { f: faces, ..Default::default() };
    let verts = CompSel { v: verts, ..Default::default() };
    let face = i0 * N + j0 + PATCH_SIDE;
    let fx = RefCell::new(Fx { scene, id });
    // the loop of the seed edge, as the input of Edge to Face
    {
        let mut f = fx.borrow_mut();
        f.set(CompMode::Edge, &edge);
        selection::loops(&mut f.scene, false);
    }
    let looped = CompSel { e: fx.borrow().scene.comp_sel(&fx.borrow().id).e, ..Default::default() };
    assert!(looped.e.len() >= N);

    type Op = fn(&mut Scene);
    type Case<'a> = (&'a str, CompMode, &'a CompSel, Op, Op);
    let cases: Vec<Case> = vec![
        ("loop", CompMode::Edge, &edge, |s| selection::loops(s, false), |s| selection::old::loops(s, false)),
        ("ring", CompMode::Edge, &edge, |s| selection::loops(s, true), |s| selection::old::loops(s, true)),
        ("grow", CompMode::Face, &faces, |s| selection::grow(s, false), |s| selection::old::grow(s, false)),
        ("shrink", CompMode::Face, &faces, |s| selection::grow(s, true), |s| selection::old::grow(s, true)),
        ("convert_f2v", CompMode::Face, &faces, |s| selection::convert(s, CompMode::Vertex), |s| selection::old::convert(s, CompMode::Vertex)),
        ("convert_f2e", CompMode::Face, &faces, |s| selection::convert(s, CompMode::Edge), |s| selection::old::convert(s, CompMode::Edge)),
        ("convert_v2e", CompMode::Vertex, &verts, |s| selection::convert(s, CompMode::Edge), |s| selection::old::convert(s, CompMode::Edge)),
        ("convert_e2f", CompMode::Edge, &looped, |s| selection::convert(s, CompMode::Face), |s| selection::old::convert(s, CompMode::Face)),
        ("border", CompMode::Edge, &edge, |s| selection::border(s), |s| selection::old::border(s)),
        ("all_edges_invert", CompMode::Edge, &edge, |s| selection::all_components(s, true), |s| selection::old::all_components(s, true)),
    ];
    let mut g = c.benchmark_group("scene_select");
    tune(&mut g);
    for (name, mode, sel, new, old) in cases {
        // both paths must agree on this input
        let (a, b) = {
            let mut f = fx.borrow_mut();
            f.set(mode, sel);
            new(&mut f.scene);
            let a = f.scene.comp_sel(&f.id);
            f.set(mode, sel);
            old(&mut f.scene);
            (a, f.scene.comp_sel(&f.id))
        };
        assert_eq!(a, b, "{name}");
        for (tag, op) in [("", new), ("old_", old)] {
            g.bench_function(format!("{name}/{tag}warm"), |b| {
                b.iter_batched(|| fx.borrow_mut().set(mode, sel), |()| op(black_box(&mut fx.borrow_mut().scene)), BatchSize::PerIteration)
            });
            g.bench_function(format!("{name}/{tag}after_edit"), |b| {
                b.iter_batched(
                    || {
                        let mut f = fx.borrow_mut();
                        f.set(mode, sel);
                        f.edit();
                    },
                    |()| op(black_box(&mut fx.borrow_mut().scene)),
                    BatchSize::PerIteration,
                )
            });
        }
    }
    // Shift+double-click a face next to a selected one
    let seed = CompSel { f: [face - 1].into(), ..Default::default() };
    type FaceOp = fn(&mut Scene, &str, usize) -> bool;
    for (tag, op) in [("", selection::add_face_loop as FaceOp), ("old_", selection::old::add_face_loop as FaceOp)] {
        g.bench_function(format!("add_face_loop/{tag}warm"), |b| {
            b.iter_batched(|| fx.borrow_mut().set(CompMode::Face, &seed), |()| {
                let mut f = fx.borrow_mut();
                let id = f.id.clone();
                op(&mut f.scene, &id, black_box(face))
            }, BatchSize::PerIteration)
        });
        g.bench_function(format!("add_face_loop/{tag}after_edit"), |b| {
            b.iter_batched(
                || {
                    let mut f = fx.borrow_mut();
                    f.set(CompMode::Face, &seed);
                    f.edit();
                },
                |()| {
                    let mut f = fx.borrow_mut();
                    let id = f.id.clone();
                    op(&mut f.scene, &id, black_box(face))
                },
                BatchSize::PerIteration,
            )
        });
    }
    g.finish();
}

criterion_group!(benches, bench_all);
criterion_main!(benches);
