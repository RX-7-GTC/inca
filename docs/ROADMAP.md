# Inca Roadmap

## Mesh kernel & responsiveness roadmap

Goal: faster interactive editing (selection, topology ops, undo, viewport) on 100k–1M face meshes.

Principle: measure first; fix hot paths before rewriting.

### Phase 0 — Measurement

- [x] Add criterion benchmarks for loop/ring/grow selection, extrude, `corner_normals`, and undo checkpoint + undo, on ~100k and ~1M face meshes.

Baseline (2026-11-01, release, criterion median, closed all-quad torus):

| Benchmark | 100k faces | 1M faces |
|---|---|---|
| select/loop | 55 ms | 752 ms |
| select/ring | 52 ms | 871 ms |
| select/grow (1% patch) | 50 ms | 802 ms |
| extrude/faces (1% patch) | 9.4 ms | 173 ms |
| extrude/face (single) | 9.0 ms | 163 ms |
| normals/corner | 167 ms | 2.34 s |
| undo/checkpoint | 370 ms | 6.6 s |
| undo/checkpoint_undo | 1.13 s | 23.5 s |
| undo/xform_checkpoint_undo | 1.14 s | n/a |
| select/all_invert | 6.7 ms | n/a |
| topo/build | 42 ms | n/a |
| topo/repeat (10 calls) | 420 ms | n/a |
| deform/bend | 4.9 ms | n/a |

Selection and extrude cost almost nothing to change with selection size. Whole-mesh clone + `topo()` rebuild dominates. Run: `cargo bench -p inca-core --bench mesh_kernel -- 100k` (the full suite takes ~18 min, and the 1M cases need ~10 GB RAM).

### Phase 1 — Quick wins in current code (no new kernel) (mostly done)

- [x] Undo: snapshots are structural (`SceneState`) instead of serde_json values. `MeshShape.mesh` is an `Arc<PolyMesh>` and the history dependency nodes are `Arc<DepNode>` (copy-on-write through `Arc::make_mut`), so undo steps share unchanged data (Blender's "implicit sharing" idea).
- [x] Undo: `VecDeque` stacks instead of `Vec::remove(0)`.
- [x] Cache `PolyMesh::topo()` on the mesh (`TopoCache`, keyed by a hash of the connectivity). `topo()` returns `Arc<Topo>`.
- [x] Stop cloning whole meshes just to read them in selection ops: they borrow or clone the `Arc`.
- [x] `edge_hard`: `corner_normals` builds a per-edge `Vec<u8>` table once per call instead of formatting `ekey(a, b).to_string()` on every lookup. The map stays string-keyed on disk (JS format).
- [x] `corner_normals`: reuse one scratch buffer instead of a new `HashSet` per corner walk.
- [ ] Selection (CompSel `BTreeSet` v/f/e): switch to bitsets. Not done.
- [ ] Per-face material: change from `String` to a `u16` index into a material palette. Not done.
- [~] Use rayon for normals, triangulation (`triangulate_all`) and deformers. Normals and triangulation are done (parallel from 4096 faces); deformers are not.

After Phase 1 (this machine, 2026-12-04, release, criterion median, `mesh_kernel -- 100k`; before = the Phase 0 code, same command). These numbers are from a different machine than the Phase 0 table above (WSL2 vs the original Windows box), so compare the before and after columns here, not against that table:

| Benchmark (100k faces) | Before | After | Change |
|---|---|---|---|
| select/loop | 21.8 ms | 477 µs | -97.8% |
| select/ring | 21.7 ms | 481 µs | -97.8% |
| select/grow (1% patch) | 22.1 ms | 701 µs | -96.8% |
| select/all_invert | 3.25 ms | 236 µs | -92.8% |
| extrude/faces (1% patch) | 5.57 ms | 5.80 ms | +4.2% (noise) |
| extrude/face (single) | 3.23 ms | 3.20 ms | -1.0% (noise) |
| normals/corner | 121 ms | 8.58 ms | -92.9% |
| undo/checkpoint | 297 ms | 3.73 µs | structural snapshot |
| undo/checkpoint_undo | 631 ms | 10.7 µs | structural snapshot |
| undo/xform_checkpoint_undo | 625 ms | 10.9 µs | structural snapshot |
| topo/build (warm: the cache-key hash) | 17.4 ms | 456 µs | -97.4% |
| topo/build_cold (new case) | n/a (`topo/build` was always cold) | 19.3 ms | |
| topo/repeat (10 calls) | 173 ms | 4.34 ms | -97.5% |
| tris/all (new case, parallel) | n/a | 4.12 ms | |
| tris/per_face (serial, unchanged code) | 4.67 ms | 5.83 ms | swings with process heap state (6.8 ms vs 4.7 ms before/after in isolated runs): no real change |
| deform/bend | 4.98 ms | 4.95 ms | unchanged (deformers not parallelised yet) |

Extrude is unchanged: it clones the mesh and rebuilds geometry, which this phase did not touch. A cold `topo()` build is about as slow as before (19.3 ms), the gain is that it is not repeated.

### Phase 2 — New `inca-mesh` kernel crate

- [ ] Index-based half-edge structure with n-gon support, `u32` handles, and struct-of-arrays layout: `he_next`, `he_twin`, `he_vert`, `he_face`, `vert_he`, `face_he` (OpenMesh/PMP design).
- [ ] Typed attribute arrays per domain (vertex, edge, face, corner). UVs per corner.
- [ ] Derived caches (normals, triangulation, edge list, BVH) with version counters. Recompute only dirty data.
- [ ] Deletion via tombstones, plus an explicit garbage-collect/compact step. Remap selection after topology changes.
- [ ] f64 positions in the kernel; f32 relative to object origin for the GPU.
- [ ] Keep `PolyMesh` as the file/serialization format, with lossless conversion both ways.
- [ ] Port ops one by one, and test each against the old implementation's output.

### Phase 3 — Viewport / GPU

- [ ] Keep wgpu buffers persistent. `upload_mesh` (`crates/inca/src/viewport/gpu.rs` ~240) currently creates buffers with `create_buffer_init` per mesh key (buffer helper at ~233).
- [ ] Fast path for position-only edits (move, sculpt, deform): `queue.write_buffer` on the position buffer. Rebuild the index buffer only on topology change.
- [ ] Subdivision preview: refine topology once, re-evaluate positions per frame (OpenSubdiv pattern).

### Use, don't build

- [ ] Booleans: `boolmesh` (already a dependency), or Manifold via `manifold-csg` (needs a C++/cmake build).
- [ ] BVH / picking: `parry3d` (already pulled in by rapier3d).
- [ ] Simplification: `meshopt` crate.
- Not recommended: Fornjot (project shut down); plexus and tri-mesh (stalled). Use truck only if true NURBS/B-rep is wanted.

### Open questions

- [ ] Trace exactly when `upload_mesh` is called after an edit (not yet traced).
- [ ] Check availability of Rust OpenSubdiv bindings (unchecked).
- No independent Rust-vs-C++ mesh kernel benchmarks found. Validate with our own benchmarks.

### References

- https://developer.blender.org/T95965 (Blender mesh struct-of-arrays refactor)
- https://projects.blender.org/blender/blender/pulls/106903 (Blender undo implicit sharing)
- https://graphics.pixar.com/opensubdiv/overview.html
- https://github.com/dimforge/parry
- https://docs.rs/manifold-csg
- https://github.com/gwihlidal/meshopt-rs
