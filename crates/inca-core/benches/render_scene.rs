//! `RenderScene::build` at 100k faces (the mesh tessellation it does uses corner normals and
//! triangulation, which run on the cached kernel view when there is one).
//!
//! Run: cargo bench -p inca-core --bench render_scene
//!
//! Same torus as `selection_scene.rs` (316x316, 99,856 faces). `warm` has the kernel view and the
//! topology cache built (what a selection op leaves behind); `after_edit` bumps the node's `rev` and
//! drops the topology cache first, so nothing is cached.

use criterion::{black_box, criterion_group, criterion_main, BatchSize, Criterion};
use inca_core::primitives::torus;
use inca_core::render::{RenderScene, RenderSettings};
use inca_core::scene::Scene;
use std::cell::RefCell;
use std::time::Duration;

fn bench_all(c: &mut Criterion) {
    let mut scene = Scene::new();
    let id = scene.create_mesh_from(torus(3.0, 1.0, 0.0, 316, 316), "bench", None, None);
    let scene = RefCell::new(scene);
    let settings = RenderSettings { width: 8, height: 8, samples: 1, bounces: 1, ..Default::default() };
    let mut g = c.benchmark_group("render_build");
    g.sample_size(20).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(5));
    g.bench_function("warm", |b| {
        scene.borrow().kernel_mesh_exact(&id).unwrap();
        scene.borrow().nodes.get(&id).unwrap().mesh().unwrap().mesh.topo();
        b.iter(|| RenderScene::build(black_box(&scene.borrow()), "persp", settings.clone()))
    });
    g.bench_function("after_edit", |b| {
        b.iter_batched(
            || {
                let mut s = scene.borrow_mut();
                let n = s.nodes.get_mut(&id).unwrap();
                n.rev += 1;
                n.mesh().unwrap().mesh.invalidate_topo_cache();
            },
            |()| RenderScene::build(black_box(&scene.borrow()), "persp", settings.clone()),
            BatchSize::PerIteration,
        )
    });
    g.finish();
}

criterion_group!(benches, bench_all);
criterion_main!(benches);
