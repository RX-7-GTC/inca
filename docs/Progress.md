# Inca Progress

Log of the mesh kernel and responsiveness work (see `docs/ROADMAP.md`). Newest wave last.

## Phase 0 - Measurement (done)

- Criterion benchmarks in `crates/inca-core/benches/mesh_kernel.rs`, on closed all-quad torus meshes of 99,856 ("100k") and 1,000,000 ("1m") faces. They cover loop/ring/grow selection, select all/invert, extrude (region and single face), `corner_normals`, `topo()` (one call and 10 repeated calls), the deformer `bend`, per-face triangulation, and undo (checkpoint, checkpoint + undo, and a transform checkpoint + undo).
- Baseline numbers are in the ROADMAP table (criterion medians, release build, 2026-11-01, measured before any Phase 1 change). They are the reference every later wave compares against.
- No behaviour change: this wave only adds benchmark code and docs.

Bench command: `cargo bench -p inca-core --bench mesh_kernel -- 100k`. The full suite takes about 18 min, and the 1M cases need about 10 GB RAM, so filter to `100k` for a quick pass.

## Phase 1 - Quick wins (planned)

Not started. The items are listed in the ROADMAP. Each wave appends its status, tests and before/after numbers here.
