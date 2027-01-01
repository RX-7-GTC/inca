//! Old PolyMesh code vs the `inca-mesh` half-edge kernel, 100k faces only (ROADMAP Phase 2).
//!
//! Run: cargo bench -p inca-core --bench kernel_vs_old
//!
//! Same fixture and inputs as `mesh_kernel.rs`: a closed all-quad 316x316 torus (99,856 faces), the
//! mid-mesh seed edge for loop/ring, a 31x31 face patch (~1%) for grow and extrude, one face for the
//! single extrude. Case names are `<group>/<case>/<old|kernel|kernel+convert>`.
//!   old             the PolyMesh code, exactly as mesh_kernel.rs calls it
//!   kernel          the inca_mesh call on a pre-built kernel mesh
//!   kernel+convert  `to_kernel` plus the op (convert on demand); for extrude, op plus `from_kernel`
//!                   on a fresh clone (`roundtrip` also adds `to_kernel`)
//! Extrude mutates, so the kernel runs on a clone made outside the timed section (`clone` reports the
//! clone cost on its own). Memory footprints are printed to stderr at setup.

use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkGroup, Criterion};
use inca_core::kernel::{from_kernel, to_kernel};
use inca_core::mesh::{epair, op_extrude_faces, ExtrudeParams, PolyMesh};
use inca_core::primitives::torus;
use inca_core::scene::{CompMode, CompSel, Scene, SelMode};
use inca_core::selection;
use inca_mesh::{ops, BitSet, CornerNormals, DerivedCache, FaceId, FaceNormals, Mesh, Triangulation, VertId};
use std::cell::RefCell;
use std::time::Duration;

const N: usize = 316;
const PATCH_SIDE: usize = 31;

struct Fx {
    scene: RefCell<Scene>,
    id: String,
    pm: PolyMesh,
    km: Mesh,
    patch: Vec<usize>,
}

fn vid(i: usize, j: usize) -> u32 {
    ((i % N) * N + j % N) as u32
}

fn seed_edge() -> (u32, u32) {
    let (i, j) = (N / 2, N / 2);
    (vid(i, j), vid(i, j + 1))
}

fn old_set(scene: &mut Scene, id: &str, mode: CompMode, sel: CompSel) {
    scene.comp_mode = Some(mode);
    scene.comp.insert(id.to_string(), sel);
}

fn old_seed_edge() -> CompSel {
    let (a, b) = seed_edge();
    CompSel { e: [epair(a, b)].into_iter().collect(), ..Default::default() }
}

fn old_seed_patch(patch: &[usize]) -> CompSel {
    CompSel { f: patch.iter().copied().collect(), ..Default::default() }
}

fn kernel_edge_seed(m: &Mesh) -> BitSet {
    let (a, b) = seed_edge();
    let mut s = BitSet::new(m.edge_capacity());
    s.insert(m.find_edge(VertId(a), VertId(b)).idx());
    s
}

fn kernel_patch_seed(m: &Mesh, patch: &[usize]) -> BitSet {
    let mut s = BitSet::new(m.face_capacity());
    patch.iter().for_each(|&f| s.insert(f));
    s
}

fn mb(b: usize) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

/// Heap bytes by Vec capacities x element sizes (allocator overhead ignored, 16 B/alloc added for the
/// PolyMesh per-face Vecs).
fn report_memory(pm: &PolyMesh, km: &Mesh) {
    let p_v = pm.v.capacity() * 24;
    let p_f = pm.f.capacity() * 24 + pm.f.iter().map(|f| f.capacity() * 4 + 16).sum::<usize>();
    let (nv, nh, ne, nf) = (km.vert_capacity(), km.half_edge_capacity(), km.edge_capacity(), km.face_capacity());
    // 7 u32 per half-edge (next prev twin radial vert face edge), 1 per vert/edge/face, f64 x3 positions
    let k_he = nh * 7 * 4;
    let k_ents = (nv + ne + nf) * 4;
    let k_pos = nv * 24;
    let k_bits = (nv + nh + ne + nf + ne + nv).div_ceil(64) * 8; // dead_* + edge_nm + vert_complex
    let k = k_he + k_ents + k_pos + k_bits;
    let p = p_v + p_f;
    eprintln!(
        "MEMORY (100k torus): PolyMesh {:.1} MB (v {:.1}, f {:.1}); kernel {:.1} MB (half-edges {:.1}, v/e/f heads {:.1}, pos {:.1}, bitsets {:.2}); kernel/PolyMesh = {:.2}x; counts v={nv} h={nh} e={ne} f={nf}",
        mb(p), mb(p_v), mb(p_f), mb(k), mb(k_he), mb(k_ents), mb(k_pos), mb(k_bits), k as f64 / p as f64
    );
    // PolyMesh with a warm topology cache, for context
    let t = pm.topo();
    let t_b = t.edges.capacity() * 8 + t.edge_faces.iter().map(|x| 24 + x.capacity() * 8).sum::<usize>() + t.vert_faces.iter().map(|x| 24 + x.capacity() * 8).sum::<usize>();
    eprintln!("MEMORY: PolyMesh topo cache (edges, edge_faces, vert_faces) about {:.1} MB extra when warm", mb(t_b));
}

fn tune(g: &mut BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    g.sample_size(20).warm_up_time(Duration::from_secs(1)).measurement_time(Duration::from_secs(5));
}

fn bench_all(c: &mut Criterion) {
    let pm = torus(3.0, 1.0, 0.0, N, N);
    assert_eq!(pm.f.len(), N * N);
    let mut scene = Scene::new();
    let id = scene.create_mesh_from(pm.clone(), "bench", None, None);
    scene.select(std::slice::from_ref(&id), SelMode::Replace);
    scene.set_comp_mode(Some(CompMode::Edge));
    let (i0, j0) = (N / 2, N / 2);
    let patch: Vec<usize> = (0..PATCH_SIDE).flat_map(|di| (0..PATCH_SIDE).map(move |dj| (i0 + di) * N + j0 + dj)).collect();
    let km = to_kernel(&pm);
    km.check().unwrap();
    let fx = Fx { scene: RefCell::new(scene), id, pm, km, patch };
    report_memory(&fx.pm, &fx.km);

    // ---- convert
    let mut g = c.benchmark_group("convert");
    tune(&mut g);
    g.bench_function("to_kernel", |b| b.iter(|| to_kernel(black_box(&fx.pm))));
    g.bench_function("from_kernel", |b| b.iter(|| from_kernel(black_box(&fx.km))));
    g.finish();

    // ---- selection
    let mut g = c.benchmark_group("select");
    tune(&mut g);
    for (name, ring) in [("loop", false), ("ring", true)] {
        old_set(&mut fx.scene.borrow_mut(), &fx.id, CompMode::Edge, old_seed_edge());
        selection::old::loops(&mut fx.scene.borrow_mut(), ring);
        assert!(fx.scene.borrow().comp_sel(&fx.id).e.len() >= N);
        assert!(ops::loops(&fx.km, &kernel_edge_seed(&fx.km), ring).ones().count() >= N);

        g.bench_function(format!("{name}/old"), |b| {
            b.iter_batched(
                || old_set(&mut fx.scene.borrow_mut(), &fx.id, CompMode::Edge, old_seed_edge()),
                |()| selection::old::loops(&mut fx.scene.borrow_mut(), black_box(ring)),
                BatchSize::PerIteration,
            )
        });
        let seed = kernel_edge_seed(&fx.km);
        g.bench_function(format!("{name}/kernel"), |b| b.iter(|| ops::loops(black_box(&fx.km), black_box(&seed), black_box(ring))));
        g.bench_function(format!("{name}/kernel+convert"), |b| {
            b.iter(|| {
                let m = to_kernel(black_box(&fx.pm));
                let s = kernel_edge_seed(&m);
                ops::loops(&m, &s, black_box(ring))
            })
        });
    }
    {
        old_set(&mut fx.scene.borrow_mut(), &fx.id, CompMode::Face, old_seed_patch(&fx.patch));
        selection::old::grow(&mut fx.scene.borrow_mut(), false);
        assert!(fx.scene.borrow().comp_sel(&fx.id).f.len() > fx.patch.len());
        let seed = kernel_patch_seed(&fx.km, &fx.patch);
        assert!(ops::grow_faces(&fx.km, &seed).ones().count() > fx.patch.len());
        g.bench_function("grow/old", |b| {
            b.iter_batched(
                || old_set(&mut fx.scene.borrow_mut(), &fx.id, CompMode::Face, old_seed_patch(&fx.patch)),
                |()| selection::old::grow(&mut fx.scene.borrow_mut(), black_box(false)),
                BatchSize::PerIteration,
            )
        });
        g.bench_function("grow/kernel", |b| b.iter(|| ops::grow_faces(black_box(&fx.km), black_box(&seed))));
        g.bench_function("grow/kernel+convert", |b| {
            b.iter(|| {
                let m = to_kernel(black_box(&fx.pm));
                let s = kernel_patch_seed(&m, &fx.patch);
                ops::grow_faces(&m, &s)
            })
        });
    }
    g.finish();

    // ---- extrude
    let mut g = c.benchmark_group("extrude");
    tune(&mut g);
    let p = ExtrudeParams { local_translate_z: 0.1, ..Default::default() };
    let kp = ops::ExtrudeParams { local_translate_z: p.local_translate_z, translate: p.translate, offset: p.offset, divisions: p.divisions, keep_faces_together: p.keep_faces_together };
    let one = [fx.patch[0]];
    for (name, faces) in [("faces", fx.patch.as_slice()), ("face", one.as_slice())] {
        let kf: Vec<FaceId> = faces.iter().map(|&f| FaceId::new(f)).collect();
        let want = op_extrude_faces(&fx.pm, faces, &p);
        let mut chk = fx.km.clone();
        ops::extrude_faces(&mut chk, &kf, &kp);
        assert_eq!(from_kernel(&chk).f.len(), want.mesh.f.len());
        g.bench_function(format!("{name}/old"), |b| b.iter(|| op_extrude_faces(black_box(&fx.pm), black_box(faces), &p)));
        g.bench_function(format!("{name}/clone"), |b| b.iter(|| black_box(&fx.km).clone()));
        g.bench_function(format!("{name}/kernel"), |b| {
            b.iter_batched(
                || fx.km.clone(),
                |mut m| {
                    ops::extrude_faces(&mut m, black_box(&kf), &kp);
                    m
                },
                BatchSize::PerIteration,
            )
        });
        g.bench_function(format!("{name}/kernel+convert"), |b| {
            b.iter_batched(
                || fx.km.clone(),
                |mut m| {
                    ops::extrude_faces(&mut m, black_box(&kf), &kp);
                    from_kernel(&m)
                },
                BatchSize::PerIteration,
            )
        });
        g.bench_function(format!("{name}/roundtrip"), |b| {
            b.iter(|| {
                let mut m = to_kernel(black_box(&fx.pm));
                ops::extrude_faces(&mut m, black_box(&kf), &kp);
                from_kernel(&m)
            })
        });
    }
    g.finish();

    // ---- normals
    let mut g = c.benchmark_group("normals");
    tune(&mut g);
    assert_eq!(fx.pm.corner_normals().len(), fx.pm.f.len());
    g.bench_function("corner/old", |b| b.iter(|| black_box(&fx.pm).corner_normals()));
    g.bench_function("corner/kernel", |b| b.iter(|| CornerNormals::compute(black_box(&fx.km), &FaceNormals::compute(&fx.km))));
    let mut cache = DerivedCache::new();
    cache.corner_normals(&fx.km);
    g.bench_function("corner/kernel_cached", |b| b.iter(|| cache.corner_normals(black_box(&fx.km))));
    g.finish();

    // ---- triangulation
    let mut g = c.benchmark_group("tris");
    tune(&mut g);
    assert_eq!(fx.pm.triangulate_all().iter().map(Vec::len).sum::<usize>(), Triangulation::compute(&fx.km).len());
    g.bench_function("all/old", |b| b.iter(|| black_box(&fx.pm).triangulate_all()));
    g.bench_function("all/kernel", |b| b.iter(|| Triangulation::compute(black_box(&fx.km))));
    cache.triangulation(&fx.km);
    g.bench_function("all/kernel_cached", |b| b.iter(|| cache.triangulation(black_box(&fx.km))));
    g.finish();

    // ---- read-only helpers (PolyMesh only: no kernel port, see docs/inca-mesh-port-plan.md section 7)
    // `warm` has the topology cache filled, `cold` is the first call after an edit.
    let mut open = fx.pm.clone();
    let mut keep = vec![true; open.f.len()];
    keep[0] = false;
    open.retain_faces(&keep);
    assert_eq!(open.boundary_loops().len(), 1);
    assert_eq!(fx.pm.components_connected().len(), 1);
    let mut g = c.benchmark_group("readonly");
    tune(&mut g);
    g.bench_function("bbox", |b| b.iter(|| black_box(&fx.pm).bbox()));
    g.bench_function("signed_volume", |b| b.iter(|| black_box(&fx.pm).signed_volume()));
    g.bench_function("boundary_loops/warm", |b| b.iter(|| black_box(&open).boundary_loops()));
    g.bench_function("components_connected/warm", |b| b.iter(|| black_box(&fx.pm).components_connected()));
    g.bench_function("boundary_loops/cold", |b| {
        b.iter_batched(|| open.invalidate_topo_cache(), |_| open.boundary_loops(), BatchSize::PerIteration)
    });
    g.bench_function("components_connected/cold", |b| {
        b.iter_batched(|| fx.pm.invalidate_topo_cache(), |_| fx.pm.components_connected(), BatchSize::PerIteration)
    });
    g.finish();
}

criterion_group!(benches, bench_all);
criterion_main!(benches);
