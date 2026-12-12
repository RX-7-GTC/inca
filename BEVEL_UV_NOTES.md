# Bevel UV — implementation ledger

Read this before changing bevel UV code. Do not retry the failed approaches.

## Current stable state

- Branch: `feature/polybevel-options`
- Commit: `1b6eda7` — full suite **327 app + 215 core green**
- Test build: `inca-bevel-s1-corner.exe`
- Nothing pushed.

### All-edge Chamfer On fixed (this session)

- S1: 26 faces / 24 verts, **1 UV shell**, 0 flat, 0 flipped, watertight.
- S6: 294 faces / 296 verts, **1 UV shell**, 0 flat, 0 flipped, watertight.
- Full suite green: **327 app + 215 core**.
- What changed:
  1. Boundary strips attach to the lower-index original face (all-edge only), matching Maya.
  2. S1 corner triangles take each rim vertex's UV from the strip across the boundary,
     preferring the non-seam strip; convex seam vertices use the boundary strip at the apex.
  3. The corner-patch reflow skips bridged (non-seam) strips, so it cannot tear the
     strip back into two chart halves.
- All three changes are gated to all-edge selections; partial selections keep the old
  behavior (the 3-edge S1 quality test stays green).
- Corner patches: harmonic fill landed. Each all-edge corner cap is one local island:
  rim vertices take the strip UVs, seam-only vertices go to the nearest local chart
  (tie -> lower face index), and the interior is relaxed with inverse-distance weights
  into an even grid. S1/S2/S4/S6/S9/S11 all 1 shell, 0 flat, 0 flipped, watertight.
  Maya's S6 reference splits the 6 convex corners across charts; our one-island fill
  keeps them local as thinner bands instead. Visual check pending.
- Also verify next session: polyCylinder, all edges, Chamfer On, Fraction 0.8,
  Segments 3. Current result is **4 UV shells, 0 flipped** (side wall, top/bottom
  caps, bevel rim pieces). Check whether those shells are the expected cap islands
  and whether the bevel rim connects to the side wall; compare with Maya's cylinder
  bevel. Record the shell count and any detached rim piece before changing code.

### What works

- **Chamfer Off, all edges:** planar inset grid per face. Matches Maya topology:
  - Segments 1/2 → 3×3 grid, 54 faces / 56 verts
  - Segments 3/4 → 5×5 grid, 150 / 152
  - Fraction width = `fraction × 0.5 × shortest_edge` (Maya measured: 0.5 → offset 0.25)
  - UVs correct, 1 shell, no flips.
  - Commit `e69f3fe`.
- **Base polyCube:** 1 UV shell.
- **Chamfer On, 3-edge:** 1 UV shell, no flips.
- **Chamfer On, all-edge S1:** 2 UV shells (all six charts + one corner triangle), 0 flips — but the corner triangle arches across charts.
- **Chamfer On, all-edge S6:** 6 UV shells.

### Maya reference (same fresh polyCube, all edges, Chamfer On, F0.5)

- S1: 26 faces / 24 verts, **1 UV shell**
- S6: 294 faces / 296 verts, **1 UV shell**
- Maya reflows the chart layout after the bevel (UV bbox ≈ 0.08..0.92), not the original cross.
- Generated with `maya_chamfer_on_probe.py`; dumps `maya_on_s1.txt`, `maya_on_s6.txt`.

## Known facts

- The bevel mesh is watertight. The split is **UV-only**, not geometry.
- All-edge Chamfer On splits into one UV shell per original chart because the
  strip/corner faces do not share UVs with the original faces across the UV net.
- A strip face can bridge two charts with per-face UVs, but only if its UVs at
  the shared vertices match both charts.
- The original strip's second side landed on the original edge (half a band).
  The corrected miter (offset-line intersection) moves it to the cut line, but
  applying that miter to partial selections breaks 5 Maya parity tests.
  It is safe only for the all-edge case.
- Face-only splitting of strips reaches 1 shell at S1 but leaves T-junctions at
  the strip ends → mesh not closed (38 vs 26 faces). Not shippable.
- UV-only net bridging leaves 26 faces and watertight, but still 6 shells.
- A post-pass chart scale does not fix S6 because the corner patch is filled
  per chart before the reflow.

## Approaches already tried — do not repeat

1. **Maya template tables (S2–S20)** — exact parity, but rejected as sampling.
   Template path disabled.
2. **A: corner patch as regular disk island** at x≈1.05 — fold-free but visible
   circles. Rejected.
3. **B: per-chart wedges + rim anchoring + harmonic** — clean at the shared
   +corner, 6 chart shells; hard corners collapsed.
4. **Affine face-space projection of the corner patch + strip-end reflow** —
   clean at S2+, but islands / 6 shells.
5. **Chart-space post-pass scaling (reflow prototype)** — chart tags + scale;
   S1 2 shells/1 flip, S6 6 shells. Post-pass cannot fix S6.
6. **Net-aware strip bridge using the old seam detection** — 6 shells; strips
   did not share UVs with the original faces.
7. **Split every strip face into chart halves** — S1 1 shell/0 flips, but mesh
   not closed (T-junctions at corner faces). Tests failed.
8. **All-edge miter fix applied globally** — breaks 5 Maya parity tests; only
   safe for all-edge.
9. **UV-level net cut (`charts_adjacent` bbox test)** — 26 faces, watertight,
   still 6 shells.
10. **Harmonic/global fans across charts** — connect the boundary but arch
    across the layout. Rejected visually.

## What actually fixes it (next exact step)

A real **mesh seam cut**, not a UV-only or face-only split:

1. For S1 all-edge, split each strip face at the original edge (midpoints
   `ma`/`mb`).
2. Insert `ma`/`mb` into the **adjacent corner faces** as edge splits. This is
   what keeps the mesh watertight and removes the T-junctions.
3. Fill the split halves per chart. Net-adjacent halves share the original edge
   UV and weld; cut-edge halves stay seams.
4. Update the S1 face-count tests (26 → 38) but `is_closed` must remain true.
5. For S6, fix the split-row UVs to use the actual original-edge UV at the row
   vertices (not interpolated edge endpoints).

## Guardrails

- Run `cargo test -p inca-core -p inca` before every commit.
- Never commit a non-watertight bevel.
- Verify with `uv_shells`:
  - base cube = 1 shell
  - all-edge Chamfer On should be 1 shell
  - no flat/flipped faces
- Build named test exes; do not overwrite the stable one.
- Do not reintroduce Maya tables into the default UV fill.

## Saved experiments

Patches in this folder:

- `split-all-strips.patch`
- `net-aware-uvcut.patch`
- `reflow-prototype.patch`
- `net-aware-bridge.patch`
- `failed-miter-fix.patch`
- `failed-strip-split.patch`
