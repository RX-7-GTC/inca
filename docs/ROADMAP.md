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

### Phase 1 — Quick wins in current code (no new kernel)

- [ ] Undo: `scene.rs` ~1606–1627 serializes the whole scene to a serde_json `Value` on every checkpoint, and undo/redo reloads it. Replace with per-mesh `Arc`-shared arrays and copy-on-write (`Arc::make_mut`), so undo steps share unchanged data (Blender's "implicit sharing" idea).
- [ ] Undo: use `VecDeque` instead of `Vec::remove(0)` (`scene.rs` ~1610).
- [ ] Cache `PolyMesh::topo()` (`mesh.rs` ~117–146) on the mesh with a dirty/version flag. Today it rebuilds HashMap adjacency on every call (`selection.rs` ~12, 52, 122, 137, 157, and inside `corner_normals`).
- [ ] Stop cloning whole meshes just to read them in selection ops (`selection.rs` ~10, 51, 121, 136, 156, 169: `.map(|m| m.mesh.clone())`). Borrow `&PolyMesh` instead.
- [ ] `edge_hard`: it is a `BTreeMap<String, bool>` and `ekey(a, b).to_string()` runs on every lookup (`mesh.rs` ~182). Replace it with a per-edge bitset. Keep string keys only at load/save for JS-format compatibility.
- [ ] `corner_normals`: reuse one scratch buffer instead of creating a new `HashSet` per corner walk (`mesh.rs` ~194).
- [ ] Selection (CompSel `BTreeSet` v/f/e, `selection.rs` ~5): switch to bitsets.
- [ ] Per-face material: change from `String` to a `u16` index into a material palette.
- [ ] Use rayon (already a dependency, unused in mesh code) for normals, triangulation, and deformers.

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
