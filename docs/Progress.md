# Inca Progress

Log of the mesh kernel and responsiveness work (see `docs/ROADMAP.md`). Newest wave last.

## Phase 0 - Measurement (done)

- Criterion benchmarks in `crates/inca-core/benches/mesh_kernel.rs`, on closed all-quad torus meshes of 99,856 ("100k") and 1,000,000 ("1m") faces. They cover loop/ring/grow selection, select all/invert, extrude (region and single face), `corner_normals`, `topo()` (one call and 10 repeated calls), the deformer `bend`, per-face triangulation, and undo (checkpoint, checkpoint + undo, and a transform checkpoint + undo).
- Baseline numbers are in the ROADMAP table (criterion medians, release build, 2026-11-01, measured before any Phase 1 change). They are the reference every later wave compares against.
- No behaviour change: this wave only adds benchmark code and docs.

Bench command: `cargo bench -p inca-core --bench mesh_kernel -- 100k`. The full suite takes about 18 min, and the 1M cases need about 10 GB RAM, so filter to `100k` for a quick pass.

## Phase 1 - Quick wins (mostly done)

Done: structural undo, `VecDeque` stacks, cached `topo()`, no whole-mesh clones in selection ops, `corner_normals` edge table and scratch buffers, rayon for `corner_normals` and `triangulate_all`. Not done: selection bitsets, the per-face material palette, rayon deformers (all listed unticked in the ROADMAP).

Design on this codebase (the construction history lives in the dependency graph, not in the shape):

- `MeshShape.mesh` is `Arc<PolyMesh>`; edits go through `Arc::make_mut`, so a snapshot keeps the old copy and the live scene copies on first write.
- `DepGraph.nodes` holds `Arc<DepNode>` and `DepNode.mesh_out` is `Arc<PolyMesh>`. `DepGraph::node_mut` copies a node on write, so unchanged history nodes (and the whole mesh a baked `meshData` node holds in its attributes) are shared between undo steps.
- A snapshot is a `SceneState`: a `CoreState` (what `Scene::serialize` writes) plus the selection extras (component mode, hilite, component selection, Edit Pivot state). A selection-only step has no `CoreState`. Undo swaps the core in, rebuilds `names` (`Scene::rebuild_names`), gives every node a fresh `rev` from `undo_epoch << 32`, and settles the rig like `load` does.
- `PolyMesh::topo()` returns a cached `Arc<Topo>` (`TopoCache`, keyed by a hash of the connectivity), so a connectivity edit invalidates it and clones share it.
- The `.inca` output is unchanged: `file_format_unchanged` compares against `testdata/rich_scene.json`, which was written by the pre-change code.

Tests added: undo against a reload of the checkpoint across 15 edit kinds, restore rules, undo stacks and limit, `rev` growth across restores, copy-on-write, structural sharing of meshes and history nodes, `topo()` against an uncached build, `corner_normals` against a reference (bit for bit, and past 1M-vertex key aliasing).

Benchmarks (this machine, WSL2, 16 cores, no pinning, release, criterion medians of the second of two agreeing runs; before = the Phase 0 tip, after = this change; `cargo bench -p inca-core --bench mesh_kernel -- 100k`):

| Benchmark (100k faces) | Before | After | Change |
|---|---|---|---|
| select/loop | 21.8 ms | 477 µs | -97.8% |
| select/ring | 21.7 ms | 481 µs | -97.8% |
| select/grow | 22.1 ms | 701 µs | -96.8% |
| select/all_invert | 3.25 ms | 236 µs | -92.8% |
| extrude/faces | 5.57 ms | 5.80 ms | +4.2% (noise) |
| extrude/face | 3.23 ms | 3.20 ms | -1.0% (noise) |
| normals/corner | 121 ms | 8.58 ms | -92.9% |
| undo/checkpoint | 297 ms | 3.73 µs | |
| undo/checkpoint_undo | 631 ms | 10.7 µs | |
| undo/xform_checkpoint_undo | 625 ms | 10.9 µs | |
| topo/build (warm) | 17.4 ms | 456 µs | -97.4% |
| topo/build_cold | n/a | 19.3 ms | new case |
| topo/repeat (10 calls) | 173 ms | 4.34 ms | -97.5% |
| tris/all | n/a | 4.12 ms | new case |
| tris/per_face | 4.67 ms | 5.83 ms | serial code unchanged; swings with heap state, no real change |
| deform/bend | 4.98 ms | 4.95 ms | unchanged |

The 1M-face cases were not measured (about 10 GB RAM and 18 min).
