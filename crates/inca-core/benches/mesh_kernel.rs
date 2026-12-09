//! Mesh-kernel benchmarks (ROADMAP Phase 0): selection, extrude, normals and undo, each on a
//! ~100k-face and a ~1M-face mesh.
//!
//! Run everything:      cargo bench -p inca-core --bench mesh_kernel
//! Filter by size/op:   cargo bench -p inca-core --bench mesh_kernel -- 100k
//!                      cargo bench -p inca-core --bench mesh_kernel -- select/loop/100k
//!                      cargo bench -p inca-core --bench mesh_kernel -- undo
//! (Fixtures are built lazily, so a filter that skips a size never builds that mesh.)
//!
//! Cost: the full suite takes ~18 min and the 1m cases peak at ~10 GB RSS (undo/checkpoint_undo/1m
//! alone is ~23 s per iteration). For a quick pass, filter to `100k`.
//!
//! Fixture: a closed, all-quad torus (primitives::torus), 316x316 = 99,856 faces ("100k") and
//! 1000x1000 = 1,000,000 faces ("1m"), as a history-less mesh object in component mode.
//! Face index = i * N + j, edge (i,j)-(i,j+1) runs around the minor circle.
//!
//! Also benched: select/all_invert (select all/invert in component mode), topo/build (one
//! `PolyMesh::topo()`; warm after the first call, so this is the cache-key hash),
//! topo/build_cold (`invalidate_topo_cache` + `topo()`: the full adjacency build), topo/repeat
//! (10 back-to-back `topo()` calls on the unchanged mesh: the topology cache's gain),
//! undo/xform_checkpoint_undo (checkpoint, change the node's translate, undo; asserted to restore
//! the translate), deform/bend (`deformers::apply("bend")` on all torus points), tris/all
//! (`PolyMesh::triangulate_all`) and tris/per_face (`triangulate_face` for every face, serially).
//!
//! The select/* cases run on the scene's mesh, whose topology cache is warm after the sanity
//! call, so they measure the selection logic plus one cache-key hash per call.
//!
//! Seeds (so every op does real work):
//!   select/loop, select/ring  one edge mid-mesh; the loop is a minor circle (N edges), the ring
//!                             a major circle (N edges). Asserted to grow the selection.
//!   select/grow               a contiguous ~1% face patch (31x31 / 100x100), grown by one ring.
//!   extrude/faces             the same ~1% patch, extruded as one region (the usual interactive
//!                             case); extrude/face is one single face.
//! Scene is not Clone and a 1M-face scene is large, so mutating ops run on one persistent scene
//! and are reset to the seed outside the timed section (`BatchSize::PerIteration`).

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};
use inca_core::math::DMat4;
use inca_core::deformers;
use inca_core::mesh::{epair, op_extrude_faces, ExtrudeParams, PolyMesh};
use inca_core::primitives::torus;
use inca_core::scene::{CompMode, CompSel, Scene, SelMode};
use inca_core::selection;
use std::cell::{LazyCell, RefCell};
use std::time::Duration;

struct Fixture {
    scene: Scene,
    id: String,
    pm: PolyMesh,
    n: usize,
    patch: Vec<usize>,
}

impl Fixture {
    fn new(n: usize, patch_side: usize) -> Self {
        let pm = torus(3.0, 1.0, 0.0, n, n);
        assert_eq!(pm.f.len(), n * n);
        let mut scene = Scene::new();
        let id = scene.create_mesh_from(pm.clone(), "bench", None, None);
        scene.select(std::slice::from_ref(&id), SelMode::Replace);
        scene.set_comp_mode(Some(CompMode::Edge));
        let (i0, j0) = (n / 2, n / 2);
        let patch = (0..patch_side).flat_map(|di| (0..patch_side).map(move |dj| (i0 + di) * n + j0 + dj)).collect();
        Fixture { scene, id, pm, n, patch }
    }
    fn seed_edge(&self) -> CompSel {
        let v = |i: usize, j: usize| ((i % self.n) * self.n + j % self.n) as u32;
        let (i, j) = (self.n / 2, self.n / 2);
        CompSel { e: [epair(v(i, j), v(i, j + 1))].into_iter().collect(), ..Default::default() }
    }
    fn seed_patch(&self) -> CompSel {
        CompSel { f: self.patch.iter().copied().collect(), ..Default::default() }
    }
    fn set(&mut self, mode: CompMode, sel: CompSel) {
        self.scene.comp_mode = Some(mode);
        self.scene.comp.insert(self.id.clone(), sel);
    }
}

fn bench_size(c: &mut Criterion, label: &str, n: usize, patch_side: usize, samples: usize, secs: u64) {
    let fx = LazyCell::new(|| RefCell::new(Fixture::new(n, patch_side)));
    let tune = |g: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>| {
        g.sample_size(samples).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(secs));
    };

    let mut g = c.benchmark_group("select");
    tune(&mut g);
    for (name, ring) in [("loop", false), ("ring", true)] {
        g.bench_function(format!("{name}/{label}"), |b| {
            {
                // sanity: the op must grow the selection
                let mut f = fx.borrow_mut();
                let seed = f.seed_edge();
                f.set(CompMode::Edge, seed);
                selection::loops(&mut f.scene, ring);
                assert!(f.scene.comp_sel(&f.id).e.len() >= n, "{name} did not extend the seed edge");
            }
            b.iter_batched(
                || {
                    let mut f = fx.borrow_mut();
                    let seed = f.seed_edge();
                    f.set(CompMode::Edge, seed);
                },
                |()| selection::loops(&mut fx.borrow_mut().scene, black_box(ring)),
                BatchSize::PerIteration,
            )
        });
    }
    g.bench_function(format!("all_invert/{label}"), |b| {
        {
            let mut f = fx.borrow_mut();
            f.set(CompMode::Face, CompSel::default());
            selection::all_components(&mut f.scene, true);
            assert_eq!(f.scene.comp_sel(&f.id).f.len(), n * n, "all_invert did not select every face");
        }
        b.iter_batched(
            || fx.borrow_mut().set(CompMode::Face, CompSel::default()),
            |()| selection::all_components(&mut fx.borrow_mut().scene, black_box(true)),
            BatchSize::PerIteration,
        )
    });
    g.bench_function(format!("grow/{label}"), |b| {
        {
            let mut f = fx.borrow_mut();
            let seed = f.seed_patch();
            f.set(CompMode::Face, seed);
            selection::grow(&mut f.scene, false);
            assert!(f.scene.comp_sel(&f.id).f.len() > f.patch.len(), "grow did not grow");
        }
        b.iter_batched(
            || {
                let mut f = fx.borrow_mut();
                let seed = f.seed_patch();
                f.set(CompMode::Face, seed);
            },
            |()| selection::grow(&mut fx.borrow_mut().scene, black_box(false)),
            BatchSize::PerIteration,
        )
    });
    g.finish();

    let mut g = c.benchmark_group("extrude");
    tune(&mut g);
    let p = ExtrudeParams { local_translate_z: 0.1, ..Default::default() };
    g.bench_function(format!("faces/{label}"), |b| {
        let f = fx.borrow();
        let out = op_extrude_faces(&f.pm, &f.patch, &p);
        assert!(out.mesh.f.len() > f.pm.f.len());
        b.iter(|| op_extrude_faces(black_box(&f.pm), black_box(&f.patch), &p))
    });
    g.bench_function(format!("face/{label}"), |b| {
        let f = fx.borrow();
        let one = [f.patch[0]];
        b.iter(|| op_extrude_faces(black_box(&f.pm), black_box(&one), &p))
    });
    g.finish();

    let mut g = c.benchmark_group("normals");
    tune(&mut g);
    g.bench_function(format!("corner/{label}"), |b| {
        let f = fx.borrow();
        assert_eq!(f.pm.corner_normals().len(), f.pm.f.len());
        b.iter(|| black_box(&f.pm).corner_normals())
    });
    g.finish();

    let mut g = c.benchmark_group("undo");
    tune(&mut g);
    // The stacks are emptied before every iteration, so the timed `checkpoint` never hits the
    // `undo_limit` cap. In a long session the stack is full and each checkpoint also runs
    // `undo_stack.pop_front()`, dropping the evicted snapshot inside the call. Snapshots share
    // meshes through `Arc`, so that drop only frees what no other state still uses.
    let clear = || {
        let mut f = fx.borrow_mut();
        f.scene.undo_stack.clear();
        f.scene.redo_stack.clear();
    };
    g.bench_function(format!("checkpoint/{label}"), |b| {
        b.iter_batched(clear, |()| fx.borrow_mut().scene.checkpoint("bench"), BatchSize::PerIteration)
    });
    g.bench_function(format!("checkpoint_undo/{label}"), |b| {
        {
            let mut f = fx.borrow_mut();
            f.scene.checkpoint("sanity");
            assert_eq!(f.scene.undo().as_deref(), Some("sanity"));
            // the restore must bring back the full mesh under the same node id
            assert_eq!(f.scene.node(&f.id).and_then(|nd| nd.mesh()).map(|m| m.mesh.f.len()), Some(n * n), "undo did not restore the mesh");
        }
        b.iter_batched(
            clear,
            |()| {
                let mut f = fx.borrow_mut();
                f.scene.checkpoint("bench");
                f.scene.undo()
            },
            BatchSize::PerIteration,
        )
    });
    g.bench_function(format!("xform_checkpoint_undo/{label}"), |b| {
        let setup = || {
            clear();
            let mut f = fx.borrow_mut();
            let id = f.id.clone();
            f.scene.node_mut(&id).unwrap().xf.t = [0.0; 3];
        };
        let run = || {
            let mut f = fx.borrow_mut();
            let id = f.id.clone();
            f.scene.checkpoint("bench");
            f.scene.node_mut(&id).unwrap().xf.t = [1.0, 2.0, 3.0];
            f.scene.undo()
        };
        setup();
        assert_eq!(run().as_deref(), Some("bench"), "undo returned nothing");
        {
            let f = fx.borrow();
            let nd = f.scene.node(&f.id).unwrap();
            assert_eq!(nd.xf.t, [0.0; 3], "undo did not restore the translate");
            assert_eq!(nd.mesh().map(|m| m.mesh.f.len()), Some(n * n));
        }
        b.iter_batched(setup, |()| run(), BatchSize::PerIteration)
    });
    g.finish();

    let mut g = c.benchmark_group("topo");
    tune(&mut g);
    g.bench_function(format!("build/{label}"), |b| {
        let f = fx.borrow();
        assert!(!f.pm.topo().edges.is_empty());
        b.iter(|| black_box(&f.pm).topo())
    });
    g.bench_function(format!("build_cold/{label}"), |b| {
        let f = fx.borrow();
        b.iter(|| {
            let pm = black_box(&f.pm);
            pm.invalidate_topo_cache();
            pm.topo()
        })
    });
    g.bench_function(format!("repeat/{label}"), |b| {
        let f = fx.borrow();
        assert!(!f.pm.topo().edges.is_empty());
        b.iter(|| {
            for _ in 0..10 {
                black_box(black_box(&f.pm).topo());
            }
        })
    });
    g.finish();

    let mut g = c.benchmark_group("deform");
    tune(&mut g);
    g.bench_function(format!("bend/{label}"), |b| {
        let f = fx.borrow();
        let mut a = deformers::defaults("bend");
        a.insert("curvature".into(), serde_json::json!(0.3));
        let mut chk = f.pm.v.clone();
        deformers::apply("bend", &mut chk, DMat4::IDENTITY, DMat4::IDENTITY, &a);
        assert!(chk.iter().zip(&f.pm.v).any(|(x, y)| x != y), "bend did not move any point");
        b.iter_batched(
            || f.pm.v.clone(),
            |mut pts| {
                deformers::apply("bend", &mut pts, DMat4::IDENTITY, DMat4::IDENTITY, black_box(&a));
                pts
            },
            BatchSize::PerIteration,
        )
    });
    g.finish();

    let mut g = c.benchmark_group("tris");
    tune(&mut g);
    let per_face = |pm: &PolyMesh| (0..pm.f.len()).map(|fi| pm.triangulate_face(fi)).collect::<Vec<_>>();
    g.bench_function(format!("all/{label}"), |b| {
        let f = fx.borrow();
        assert_eq!(f.pm.triangulate_all(), per_face(&f.pm));
        b.iter(|| black_box(&f.pm).triangulate_all())
    });
    g.bench_function(format!("per_face/{label}"), |b| {
        let f = fx.borrow();
        b.iter(|| per_face(black_box(&f.pm)))
    });
    g.finish();
}

fn bench_100k(c: &mut Criterion) {
    bench_size(c, "100k", 316, 31, 20, 5);
}

fn bench_1m(c: &mut Criterion) {
    bench_size(c, "1m", 1000, 100, 10, 10);
}

criterion_group!(benches, bench_100k, bench_1m);
criterion_main!(benches);
