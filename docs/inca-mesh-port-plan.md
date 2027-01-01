# inca-mesh port plan: PolyMesh consumer inventory

Status: inventory written for the kernel port (2026-11-01). Line numbers are from the working tree at that date and drift as files change; re-grep before relying on one.
Wave 3 (2026-11-03): read-only selection queries and the `.e[N]` lookups in `commands.rs` run on the Scene's cached kernel view (`Scene::kernel_mesh`). See section 7 and "Scene integration" in `docs/inca-mesh.md`.
Facts below come from grepping `crates/inca-core/src` and `crates/inca/src`; nothing is guessed. "Hot path" means run per frame, per pointer event, or per history re-evaluation.

## 0. Legend

Topology queries (what the code needs from the mesh):

- `T` = `topo()`: `edges` (first-seen order), `edge_map`/`edge()`, `edge_faces`, `vert_faces`, `vert_edges` (`mesh.rs:100`, built at `mesh.rs:230`).
- `FL` = face loops (`pm.f[fi]` corner walk, `(i+1)%n`).
- `B` = boundary (edge with 1 face, or boundary loops).
- `R1` = one-ring (vertex neighbours / faces around a vertex).
- `N` = normals (face normal via Newell, or corner normals).
- `TRI` = triangulation (`triangulate_face`/`triangulate_all`).
- `none` = positions or attributes only.

Effect: `topo` = changes connectivity (v count, f, or face order); `pos` = positions only; `attr` = uv/fm/edge_hard/display_edges only.

Hot: `H` = hot path, `W` = warm (once per user action or per history step), `C` = cold (IO, rare).

`.e[N]` edge order = the index into `Topo.edges`, which is the first-seen order while walking faces in order and corners in order (`mesh.rs:232-256`), keyed by `epair(a,b)`. This order is what MEL `.e[N]` names, `component_names`, `parse_component`, the HUD/status line and the Maya `.ed` array expose.

## 1. inca-core: mesh.rs (the type itself)

| Item | file:line | What it does | Topology queries | Effect | Hot |
|---|---|---|---|---|---|
| `PolyMesh` struct, serde | mesh.rs:35 | `v, f, uv: Option<Vec<Option<Vec<DVec2>>>>, fm: Option<Vec<Option<String>>>, soft_angle (default 60), edge_hard: Option<BTreeMap<String,bool>>, display_edges: Option<Vec<[u32;2]>>`; `cache` is `serde(skip)` | - | - | - |
| `ekey`, `epair`, `KM` | mesh.rs:18-29 | JS-compatible edge key `a*2^21+b` (a<b); `epair` orders a pair | - | - | W |
| `PolyMesh::new`, `add_face`, `face_uv`, `face_mat`, `is_empty` | mesh.rs:166-197 | construction and per-face attribute access. `add_face` lazily creates `uv`/`fm` vectors padded with `None` | none | topo (appends a face) | W |
| `topo()` / `build_topo()` / `topo_key()` | mesh.rs:200-259 | memoized adjacency, key = hash of `v.len()` and all `f` (hashes every face on every call) | defines T | - | H (called per pick, per frame by overlays) |
| `face_normal`, `face_center` | mesh.rs:261-267 | Newell normal (allocates a Vec per call), vertex average | N | pos-derived | H (viewport visibility `Vis::new`, sculpt) |
| `bbox`, `tri_count`, `edge_count` | mesh.rs:268-281 | stats; `edge_count` builds topo | T (edge_count) | - | H (HUD, stats) |
| `triangulate_face`, `triangulate_all` | mesh.rs:283-296 | per-face ear clipping via `triangulate` (mesh.rs:602); parallel above 4096 faces | TRI | - | H (mesh upload, raycast, IO) |
| `edge_hard_table` | mesh.rs:300 | maps `edge_hard` string keys to edge indices; two code paths (`v.len() <= KM` parses keys; otherwise recomputes `ekey` per edge) | T | - | H (inside `corner_normals`) |
| `corner_normals` | mesh.rs:329 | per-corner normals with smoothing from `soft_angle` and `edge_hard`; walks faces around each corner via `edge_faces`; parallel above 4096 faces | T, FL, R1, N | - | H (every mesh upload, export, render) |
| `raycast` | mesh.rs:391 | brute force over all faces' triangles (returns nearest hit face) | TRI | - | H (picking, sculpt, mesh tools) |
| `transformed` | mesh.rs:409 | clone, transform points, `op_reverse` if determinant < 0 | none (reverse) | pos (+ topo via reverse) | W |
| `compact` | mesh.rs:421 | drop unused vertices, remap faces and `display_edges`; sets `edge_hard = None` (loses overrides) | FL | topo (vertex renumber) | W |
| `retain_faces` | mesh.rs:452 | keep faces by mask; keeps `uv`/`fm` aligned | none | topo | W |
| `clean_faces` | mesh.rs:475 | remove consecutive duplicate vertices (and matching UVs), drop faces with < 3 corners | FL | topo | W |
| `boundary_loops` | mesh.rs:502 | directed boundary edges -> ordered loops (len >= 3); uses `HashMap` + sorted start keys; `unwrap()` on `position` | T, B, FL | none | W |
| `components_connected` | mesh.rs:544 | face groups connected through shared vertices (not edges) | T (`vert_faces`), R1 | none | W |
| `signed_volume` | mesh.rs:572 | volume from triangulation | TRI | none | C |
| `newell`, `triangulate` | mesh.rs:588, 602 | free polygon helpers | N, TRI | none | H |
| `Seen` | mesh.rs:117 | scratch set for `corner_normals` | - | - | H |
| `OpOut` | mesh.rs:152 | op result: mesh + `select_faces`/`select_edges` (vertex pairs)/`select_verts` | - | - | W |

## 2. inca-core: modeling ops in mesh.rs

All take `&PolyMesh` and return a new mesh (clone-and-edit). Dispatched from `ops::apply` (ops.rs:143) by history node type. All are warm: they run on every history re-evaluation (`Scene::evaluate`, scene.rs:1018), so they are per-edit and again per re-eval of downstream nodes.

| Op (history type) | file:line | What it does | Queries | Effect | Notes |
|---|---|---|---|---|---|
| `op_tweak` (polyTweak) | mesh.rs:654 | add deltas to vertices | none | pos | sculpt/move commit; also hot in interactive drags |
| `op_set_positions` | mesh.rs:664 | set vertex positions | none | pos | |
| `op_extrude_faces` (polyExtrudeFace) | mesh.rs:690 | extrude face regions, rings per division; builds border from directed-edge set (no `topo()`), appends side quads, selects new faces | FL, B (via directed edge set), N | topo (adds v and f; keeps old v index order, appends) | relies on face index stability (selection returned as indices); region = all faces or each face |
| `op_extrude_edges` (polyExtrudeEdge) | mesh.rs:766 | extrude edges given as vertex pairs | T (`edge`, `edge_faces`) | topo | takes `(u32,u32)` pairs, not edge indices |
| `op_bevel` (polyBevel) | mesh.rs:809 | bevel manifold edges (`edge_faces.len()==2`), builds corner vertices, ends with `boundary_loops` caps and `compact()` | T, R1, B, FL | topo (renumbers vertices via `compact`) | uses `vert_edges` order; `compact` drops `edge_hard` |
| `edge_ring` | mesh.rs:922 | quad-only ring walk across opposite edges | T, FL | none (query) | used by selection and `mesh_tools` (hot interactive); `unwrap()` on `position` |
| `edge_loop` | mesh.rs:966 | loop through 4-valent vertices; border special-case | T, R1, B | none (query) | uses `vert_edges` order |
| `op_insert_edge_loop` (polySplitRing) | mesh.rs:1029 | split ring faces at `t`, multiple loops, then `retain_faces` | T, FL | topo | uses `edge_ring`; edits `uv` in place |
| `op_chamfer_vertex` (polyChamferVtx) | mesh.rs:1119 | cut corners at selected vertices, cap faces, `compact()` | FL, R1 (face scan) | topo | no `topo()`; O(F) face scan |
| `split_face`, `op_split` (polySplit) | mesh.rs:1206, 1234 | insert vertices on edges (scan all faces for the edge) and connect them | FL | topo | O(F) scan per split point; `SplitPoint::Edge(a,b,t)` is a vertex pair |
| `op_delete_faces`, `op_delete_vertices`, `op_delete_edges` (deleteComponent) | mesh.rs:1289, 1298, 1305 | delete by mask, merge faces over deleted edges, `clean_faces`, `compact` | T (edges), FL | topo (renumbers v and f) | `op_delete_edges` calls `topo()` inside a loop on the mutating clone (`m.topo()` at 1308) |
| `op_merge_vertices` (polyMergeVert) | mesh.rs:1350 | spatial hash weld, `clean_faces`, `compact` | none (grid hash) | topo | threshold semantics |
| `op_merge_to_center` (polyMergeCenter) | mesh.rs:1393 | merge groups into their centroid | none | topo | |
| `subdivide`, `subdivide_once` (polySmoothFace / polySubdFace) | mesh.rs:1417, 1425 | Catmull-Clark (smooth) or midpoint subdivision per level; edge points use `edge_faces`; vertex points use `vert_edges`/`vert_faces` | T, B, R1, FL | topo (new mesh; vertex order = old v, then edge points in `topo.edges` order, then face centers) | also called by the viewport for smooth preview (viewport/mod.rs:404, cached per `rev`); output vertex layout depends on `.e[N]` order |
| `op_triangulate` | mesh.rs:1505 | split faces into triangles, keeps uv/fm per face | TRI | topo | |
| `op_quadrangulate` | mesh.rs:1524 | merge coplanar tri pairs into quads under an angle | T, N | topo | `unwrap()` on `topo.edge` |
| `op_reverse` (polyNormal) | mesh.rs:1566 | flip winding of faces; reverse uv order | FL | topo (face winding only) | |
| `op_poke` | mesh.rs:1581 | add center vertex per face, tri fan, `retain_faces` | FL | topo | returns selection of new faces |
| `op_fill_hole` (polyCloseBorder) | mesh.rs:1615 | cap every (or selected) boundary loop | B (`boundary_loops`) | topo | |
| `op_mirror` | mesh.rs:1631 | mirror across plane, optional weld | FL (+ merge) | topo | |
| `op_bridge` (polyBridgeEdge) | mesh.rs:1657 | connect two faces or two boundary loops | B (`boundary_loops`), FL | topo | `op_delete_faces_keep_verts` (1718) |
| `op_soft_edge` (polySoftEdge) | mesh.rs:1727 | writes `edge_hard` by dihedral angle or per edge | T, N | attr (`edge_hard`) | writes string keys via `ekey` |
| `op_extract_faces` | mesh.rs:1753 | split faces into two meshes (`retain_faces` + `compact`) | FL | topo | used by Scene::separate / extract (scene.rs:1225, 1236) |
| `combine_meshes` | mesh.rs:1767 | concatenate meshes with per-mesh material -> `fm` | FL | topo | scene.rs:1189 |
| `op_project_uv` (polyProj) | mesh.rs:1786 | planar/cylindrical/spherical/automatic UVs | N (automatic) | attr (`uv`) | commands.rs:613 also calls it on a temp polygon |
| `polygon_from_points` | mesh.rs:1839 | build a 1-face mesh | none | - | |

## 3. inca-core: other modules

| Item | file:line | What it does | Queries | Effect | Hot |
|---|---|---|---|---|---|
| `ops::apply` | ops.rs:143 | dispatch history node -> op; `polyBevel` default edge list is `pm.topo().edges.clone()` (ops.rs:172); `meshData` deserializes a `PolyMesh` from JSON (ops.rs:153) | T | - | W |
| `Scene::evaluate` | scene.rs:1018 | replays history over `Arc<PolyMesh>` and caches each step's `out` | - | - | W |
| `MeshShape`, `HistoryNode.out` | scene.rs:93, 114 | store `Arc<PolyMesh>` | - | - | - |
| `Scene::create_mesh_from`, `bake_mesh` | scene.rs:635, 1105 | install a mesh as a `meshData` node | none | topo | W |
| `Scene::mesh_world`, `world_mesh` (OpCtx) | scene.rs:1151, 2068 | mesh transformed to world (via `transformed`) | none | pos | W |
| `Scene::separate`, extract | scene.rs:1214, 1225, 1236 | `components_connected`, `op_extract_faces` | R1, FL | topo | C |
| scene stats | scene.rs:2044-2046 | sums `edge_count` and `tri_count` over meshes | T | - | H (stats HUD) |
| scene (de)serialize | scene.rs:1803 | `serde_json::from_value::<PolyMesh>` of node `mesh` | - | - | C |
| deformers (`deform`, `apply`, `cluster`, `soft_mod`, `ffd`, `blend_shape`) | deformers.rs:59-263 | operate on `&mut [DVec3]` only; no `PolyMesh` reference. Parallel above 4096 points (deformers.rs:12) | none | pos | H (per-frame in animation) |
| `skin::apply` | skin.rs:72 | `pm.clone()` then rewrite `v` from joint matrices | none | pos | H (per frame on animated rigs) |
| `skin::bind_mesh` | skin.rs:59 | picks the history step before `skinCluster` | none | - | W |
| UV math: `CornerIndex`, `corner_uv`, `all_corners`, `coincident`, `uv_groups`, `uv_shells`, `corners_of_faces`, `uv_bounds`, `xform_corners`, `layout_shells`, `relax_uvs`, `uv_op` | uv.rs:10-293 | corner id = `base[face] + index`; works on `pm.uv` and `pm.f`; builds its own `by_vert` map (no `topo()`) | FL (corners) | attr (`uv`) | H in UV editor (`CornerIndex::new` rebuilt many times per frame, see section 4) |
| primitives (`generate`, `cube`, `plane`, `sphere`, `cylinder`, `torus`, `pipe`, `helix`, `disc`, `platonic`, `surface`) | primitives.rs:182-716 | construct meshes with uv and quad/tri/n-gon faces (poles, caps) | none | creates | C |
| curves (`revolve`, `loft`, `extrude_along`, `planar`, `grid_mesh`) | curves.rs:239-333 | build meshes from curves; `revolve` calls `signed_volume` to fix winding | TRI | creates | W |
| `text_mesh` | text.rs:79 | font outline -> mesh (earcut) | none | creates | C |
| `booleans::boolean` / `to_manifold` | booleans.rs:7, 23 | triangulates both inputs, runs boolmesh, rebuilds a `PolyMesh` of triangles (loses uv, fm, edge_hard, n-gons) | TRI | creates | W |
| OBJ/STL/GLB import-export | io.rs:116-165, 354, 404 | OBJ import uses `PolyMesh::new` + `compact` (io.rs:140-151) and `op_quadrangulate` (io.rs:165); STL/GLB export use `triangulate_face` and `corner_normals` (io.rs:354-404) | TRI, N, T | creates / none | C |
| FBX | fbx.rs:494-1100 | import builds `PolyMesh` (fbx.rs:532); export writes `corner_normals` (fbx.rs:1100) | N | creates | C |
| Maya ASCII | maya.rs:311 (read), 900 (write) | `mesh_from_shape` reads faces/uv; `write_mesh` writes `.ed` from `topo.edges` and each face's edge ids with the `-(e+1)` reversed-edge convention (maya.rs:926-944) | T, FL | none | C. Writes `.e[N]` edge order into the file |
| render (path tracer) | render.rs:147-153 | `corner_normals` + `triangulate_face` per mesh | N, TRI | none | W (scene build per render) |
| dynamics | dynamics.rs:261 | `triangulate_face` for collider build | TRI | none | W |
| `selection.rs` | see below | CompSel operations | | | |

### selection.rs (components are `BTreeSet`: verts `u32`, faces `usize`, edges `(u32,u32)`)

| Function | file:line | What it does | Queries | Hot |
|---|---|---|---|---|
| `convert` | selection.rs:9 | convert selection between V/E/F modes | T (`edges`, `vert_faces`) | W |
| `grow` (and shrink) | selection.rs:49 | grow/shrink per mode through `vert_edges`, `vert_faces` | T, R1 | W |
| `face_loop` | selection.rs:102 | faces between two faces via `edge_ring` | T, FL | W (called from `add_face_loop`, which loops over the face selection) |
| `add_face_loop` | selection.rs:121 | add a face loop from the current face selection | T | W |
| `loops` (loop/ring) | selection.rs:135 | `edge_loop` / `edge_ring` from each selected edge | T | W |
| `border` | selection.rs:155 | select edges with 1 face | T, B | W |
| `all_components` | selection.rs:167 | select all / invert; edge mode lists `topo().edges` | T | W |

Selection stores vertex indices, face indices and edge vertex pairs. It never stores edge indices, but MEL strings and the status line convert to `.e[N]` through `topo.edge()`.

### commands.rs (MEL layer, `crates/inca-core/src/commands.rs`)

| Function | file:line | Use of topology | Edge-order dependent |
|---|---|---|---|
| `parse_component` | commands.rs:137 (edge count at 151) | `.e[N]` range bound = `topo().edges.len()` | yes |
| `component_names` | commands.rs:165 (187) | maps selected edge pairs -> `.e[idx]`, sorted | yes |
| `op_edges` | commands.rs:218 (220) | `.e[N]` -> `(u32,u32)` via `topo.edges[N]` | yes |
| `transform_cmd` component move | commands.rs:349 (387) | `.e[N]` -> vertex set | yes |
| `run`: polyBevel border edges | commands.rs:478 (1140) | edges with exactly one selected face (`edge_faces`) | no (returns pairs) |
| `run`: multi-cut / polySplit edge ordering | commands.rs:478 (1882) | orders edges so each shares a face with the next | no |
| `select` | commands.rs:2364 (2407) | `.e[N]` -> selection in add/remove/replace | yes |
| attribute queries | commands.rs:1008-1012 | `edge_count`, `tri_count`, `bbox` for `polyEvaluate` | no |

## 4. inca (app crate)

| Item | file:line | What it does | Queries | Effect | Hot |
|---|---|---|---|---|---|
| `display_mesh` | viewport/mod.rs:392 (subdivide at 404) | smooth-preview mesh cached by `rev * 4 + smooth_level` | T, B, R1, FL (via `subdivide`) | topo (derived copy) | H (rebuilds per rev change) |
| `build_mesh_buffers` | viewport/mod.rs:409 | corner normals + triangulation -> `MeshVertex`/`LineVertex`; wire = `display_edges` or all `topo().edges` (viewport/mod.rs:432) | N, TRI, T | none | H (every upload after a rev change); the edge wire order is `topo.edges` order |
| `build_draws` (backface-culled wire) | viewport/mod.rs:777 (848-858) | per face `face_normal`/`face_center` facing test, then edges having any facing face | T, N | none | H (per frame when backface culling is on) |
| `build_draws` (face selection overlay) | viewport/mod.rs:867 | `triangulate_face` for each selected face | TRI | none | H (per frame) |
| `pick_object` | viewport/mod.rs:950 (970-974) | bbox then `raycast` | TRI | none | H |
| `Vis` (component visibility) | viewport/mod.rs:1096-1193 | per-face facing array (`face_center`, `face_normal`), `topo` for `vert_faces`/`edge_faces`; exact mode raycasts when <= 2500 faces | T, N, R1 | none | H (pick/marquee) |
| `region_components` | viewport/mod.rs:1186 (1193) | marquee select: edges via `topo().edges` | T | none | H |
| edge pick in `pick_component`-style code | viewport/mod.rs:1160 | nearest edge by screen distance over `topo.edges` | T | none | H |
| mesh tools: `pick_edge`, `ring_of`, `edge_loop`, `multi_cut`, `cut_pick` | mesh_tools.rs:99, 198, 218, 321, 275 | interactive edge pick (all `topo().edges`), `edge_ring` + `edge_faces` for closed-ring test | T, FL | none (commits via MEL ops) | H (per pointer move) |
| `stroke` (sculpt) | mesh_tools.rs:483 (517) | sculpt brush: neighbour smoothing via `vert_edges` and vertex normals via `vert_faces` + `face_normal` | T, R1, N | pos | H (per drag event) |
| `hit_mesh`, `surface_point`, quad draw | mesh_tools.rs:135, 614, 726 | `raycast`, `newell` | TRI, N | creates faces via MEL | H / W |
| `click_select`, `region_select` | vp_ui.rs:693 (710), 801 (810) | map picked `Comp::E(a,b)` -> `.e[N]` text through `topo.edge` | T | none | H, edge-order dependent |
| `hud` | vp_ui.rs:1522 (1554) | v/e/f/tri counts through `topo().edges.len()` | T | none | H (per frame) |
| `mesh_overlays` (border highlight) | vp_ui.rs:1668 (1687) | edges with 1 face drawn orange | T, B | none | H (per frame while overlay is on) |
| actions | actions.rs:441-445, 785-845 | menu actions map to MEL (`polyTriangulate;` etc.) and to `selection::*` (all/invert, grow/shrink, loops/ring, border, convert) | - | topo via MEL | W |
| UV editor | uv_editor.rs:117-765 | `CornerIndex::new(&pm)` is constructed repeatedly (lines 117, 128, 164, 172, 188, 547, 612, 626, 741, 764), `uv_shells`, `uv_op`; edits `pm.uv` on a clone | FL (corners) | attr | H (per frame in editor) |
| panels / component editor / rig tools | panels.rs:1480, component_editor.rs:49, rig_tools.rs:274 | read `mesh.v`, `mesh.f.len()`, `tri_count` only | none | none | W |
| `smooth_cache` | app.rs:186 | `HashMap<String,(u64,Arc<PolyMesh>)>` of `subdivide` results | - | - | - |
| GPU upload | viewport/gpu.rs:233-242 | consumes `build_mesh_buffers` output (f32 vertices); not a `PolyMesh` consumer itself | - | - | H |

## 5. Ranked port order

Rule: port the things that are (a) hot, (b) read-only on topology so a derived cache can replace them, (c) free of the `.e[N]` and index-stability risks first. Each port needs an equivalence test against the old implementation over the fixture corpus in `crates/inca-core/src/testdata/meshes/`.

Wave 2 (as planned):

1. Derived caches with version counters in the kernel: edge list (must reproduce `Topo.edges` order exactly), face normals, corner normals (`corner_normals`, mesh.rs:329), triangulation (`triangulate_all`). Replace `topo_key` hashing (mesh.rs:219) with the topology version counter. These feed `build_mesh_buffers`, `Vis`, HUD, exports and render.
2. Selection queries: `edge_ring`, `edge_loop`, `grow`/shrink, `border`, `convert`, `face_loop`, `loops` (mesh.rs:922-1027, selection.rs). Pure queries; result is selection sets, so equivalence is easy to assert. These are also the interactive hot paths in `mesh_tools.rs`.
3. `op_extrude_faces` and `op_extrude_edges` (mesh.rs:690, 766). Topology-changing but append-only (old vertex and face indices stay stable, new ones appended), so selection return values stay valid.

Wave 3 and later (in order):

4. Read-only helpers: `boundary_loops`, `components_connected`, `raycast`/BVH (Phase 2 caches list), `signed_volume`, `bbox`.
5. `op_soft_edge` and `edge_hard` handling (attribute-only; moves `edge_hard` from string keys to an edge attribute while keeping serialization).
6. Append-style ops: `op_poke`, `op_triangulate`, `op_reverse`, `op_fill_hole`, `op_bridge`, `op_project_uv`, `op_mirror`.
7. Edge-splitting ops: `op_insert_edge_loop`, `op_split`, `op_chamfer_vertex`, `op_bevel`, `op_quadrangulate`.
8. Subdivision: `subdivide`/`subdivide_once` plus the viewport smooth preview (Phase 3 plans a refine-once, re-evaluate-positions design).
9. Deleting and merging ops via tombstones and `gc()`: `op_delete_*`, `op_merge_vertices`, `op_merge_to_center`, `op_extract_faces`, `combine_meshes`, `clean_faces`, `compact`, `retain_faces` (these define the remap tables for selection).
10. UV editor (`uv.rs`, `uv_editor.rs`) moving to corner attributes; materials from `String` to `u16` palette (also affects `fm`, `combine_meshes`, `build_mesh_buffers`).
11. Position-only consumers (`deformers`, `skin::apply`, `op_tweak`, sculpt `stroke`): trivial once positions are a separate array; port with the f32/object-origin GPU path.
12. IO (OBJ/STL/GLB/FBX/Maya) last; they create `PolyMesh` and can keep using the conversion.

## 6. Risky ops and behaviours

Relying on `.e[N]` edge order (first-seen walk of faces/corners; any change in face order, corner start, or a deleted/tombstoned face renumbers edges):

- `commands.rs:parse_component`, `component_names`, `op_edges`, `transform_cmd`, `select` (lines in section 3), and `vp_ui.rs:793, 810` (`.e[N]` text for picks). Saved MEL/scripts and `.e[N]` text in the UI break if the kernel enumerates edges differently.
- `maya.rs:write_mesh` (maya.rs:926-944): writes the `.ed` array and per-face edge ids in `topo.edges` order.
- `subdivide_once` (mesh.rs:1425): new vertex index = `nv + edge index`, so subdivided meshes depend on edge order (and the smooth preview vertex layout and any selection mapped through it).
- `edge_loop`/`edge_ring` use `vert_edges`/`edge_faces` order (the order edges were first seen, and `edge_faces.first()`), so tie-breaks follow that order; `op_extrude_edges` picks `edge_faces[ei].first()` (mesh.rs:773).
- `build_mesh_buffers` wire order and the backface wire pass follow `topo.edges` (cosmetic, but the GPU buffer content changes).
- `edge_hard` is keyed by `ekey` strings, with an aliasing branch for `v.len() > KM` (mesh.rs:304-322). `compact()` drops `edge_hard` entirely (mesh.rs:445), and `op_triangulate` clones it unchanged.

Non-manifold or degenerate input (the fixtures in `testdata/meshes` cover these; `topo()` does not panic on any of them):

- `edge_faces` may hold 3 or more faces (fin), the same face twice (face repeats an edge), or both directions of a directed edge (inconsistent winding). Code that assumes `len() == 1` (boundary) or `len() == 2` (interior) silently skips or misclassifies them: `border` (selection.rs:159), `boundary_loops` (mesh.rs:502, `.unwrap()` on `position`), `op_bevel` (only `len()==2`, mesh.rs:811), `subdivide_once` (`len() != 2` is treated as boundary, mesh.rs:1430), `mesh_overlays` (vp_ui.rs:1687), `Vis` and the culled wire pass.
- `edge_ring` and `op_quadrangulate` call `unwrap()` on `position`/`topo.edge`; `edge_ring` assumes quads with distinct vertices.
- Bowtie vertices: `corner_normals` walks faces around a vertex through shared edges, so a bowtie splits into separate smoothing fans; `components_connected` treats a bowtie as connected (it joins faces through shared vertices, not edges) while a half-edge kernel would see two fans.
- Faces with < 3 corners or repeating vertices: `topo()` records a self-loop edge `(v,v)` for a 1-corner face and a duplicate edge entry for 2-corner faces; `clean_faces` is the only repair.
- Out-of-range vertex ids: `build_topo` guards its adjacency pushes, but nearly every other consumer indexes `pm.v` directly and would panic. Conversion should reject or sanitize them.
- Unused vertices: `compact()` removes them; ops like `op_chamfer_vertex`/`op_bevel` call `compact()` and so renumber vertices (isolated vertices vanish).

Face and vertex index stability:

- History nodes store selection as raw face/vertex indices and vertex pairs (`OpOut.select_*`, `CompSel`), and `Scene::evaluate` replays ops over those indices, so any op that changes face order (`retain_faces`, `op_delete_*`, `op_poke`, `op_insert_edge_loop`) or vertex numbering (`compact`, `op_bevel`, `op_chamfer_vertex`, merge ops) changes what stored indices mean. A port that keeps tombstones must keep `gc()` output (the remap tables) identical to the old compaction order (surviving vertices and faces in original order).
- `uv` and `fm` are parallel to `f` by face index (`retain_faces`, `add_face`, `clean_faces` keep that invariant by hand); a corner UV is addressed by `(face, corner index)` and the `CornerIndex` in uv.rs depends on face and corner order.
- `PolyMesh == back(to(PolyMesh))` must hold for: `uv: Some(vec of None)` vs `None`, `fm` partial `None`, empty `edge_hard` map, `display_edges` with arbitrary pairs, stale `edge_hard` keys and unusual key spellings, uv corner count different from face length. See the fixtures `attr_*` for each.
- Caches: `TopoCache` is keyed by hash (not by a version), is `serde(skip)`, ignored by `==`, and shared by `Arc` between clones; the kernel's version counters must replace it without making `==` or serialization observe the cache.

## 7. Switch status

Wave 3 (inca-core): read-only consumers use the cached kernel view (`Scene::kernel_mesh_exact`) and `inca_mesh::ops` where a kernel port is equivalent. They fall back to the PolyMesh code (`topo()`) when `to_kernel` dropped faces with out-of-range vertices, when the selection names something the kernel has no id for, and for the 3.0 behaviour the ports do not have (see "Accepted differences" in `docs/inca-mesh.md`). Derived data is used by `render.rs` when the view is already cached. The kernel ports of `op_extrude_faces` / `op_extrude_edges` exist and match, but are not used (measured slower, see the table).

| Consumer | Status |
|---|---|
| `selection.rs`: `convert` (Edge/Face to Vertex, Face to Edge, Edge to Face, and Vertex to Edge/Face when a complete edge or face exists; only when a view is cached, except Vertex to Edge, which builds it), `grow` (and shrink), `add_face_loop` / `remove_face_loop` (adjacent-face loop), `loops` (loop and ring) | switched; the old code is `selection::old`, used as the fallback and as the test reference |
| `selection.rs`: `border`, `all_components`, `convert` to the active mode, vertex sets with no complete edge or face (incident fallback), `face_path` (non-adjacent faces), curve CVs | not switched: PolyMesh code, same as 3.0 (`border` and `all_components` measured no faster on the kernel, and slower on the first call after an edit) |
| `selection::face_loop(pm, topo, ..)` | kept as the PolyMesh version (public API); the scene functions use `ops::face_loop` |
| `commands.rs`: `parse_component` edge count, `component_names`, `op_edges`, `transform_cmd` component move, `select` | switched via `Scene::edge_names` |
| `commands.rs`: polyBevel border edges, multi-cut edge ordering | not switched (inputs to mutating ops) |
| `maya.rs:write_mesh`, `ops.rs` polyBevel default edges, `primitives.rs` | not switched (cold, or run on meshes that are not scene nodes) |
| `render.rs`: `RenderScene::build` corner normals and triangulation for mesh nodes | switched when `Scene::kernel_mesh_exact_if_cached` has a view (not for smoothed meshes, which are not the node's mesh); the PolyMesh code stays as the cold path and the test reference (`kernel_tris_match_polymesh_over_fixtures`). At 100k faces the build measured 82 to 85 ms (kernel, view warm) against 84 to 88 ms (old), and 92 to 97 ms after an edit against 95 to 98 ms: not slower, but the gain is small because the build is dominated by the rest of the scene build |
| `fbx.rs:geometry_node` corner normals | not switched: it takes a `PolyMesh` (a clone, or the skin bind mesh) and no node id, and the saving is only the 6 ms (9.1 ms against 2.6 ms at 100k faces, `kernel_vs_old` `normals`) when a view is cached, on a one-shot export |
| `mesh.rs`: `boundary_loops`, `components_connected`, `signed_volume`, `bbox` | not ported, no hot call site (`kernel_vs_old` `readonly`, 100k faces, PolyMesh code: `bbox` 40 us, `signed_volume` 4.8 ms, `boundary_loops` 0.48 ms warm and 18 ms after an edit, `components_connected` 8.7 ms warm and 31 ms after an edit). `boundary_loops` is only called by the mutating `op_bevel`, `op_fill_hole` and `op_bridge` on intermediate meshes (no cached view). `components_connected` runs once in `Scene::separate`, which then extracts every piece. `signed_volume` runs once on a freshly built primitive or curve mesh (`primitives.rs`, `curves.rs`). `bbox` is a linear scan of `v` with no topology, so the kernel (`pos` plus liveness) cannot beat it, and `Scene::local_bbox` and `polyEvaluate` already read the node mesh. A kernel one-ring would also have to reproduce the vertex-sharing join of `components_connected` at bowties |
| `mesh.rs`: `raycast` / `tri_bvh` | deferred: the BVH already exists on `PolyMesh` and its only callers are in the app crate (picking, sculpt, mesh tools), which this wave does not touch |
| `op_extrude_faces`, `op_extrude_edges` (`ops.rs:polyExtrudeFace`, `polyExtrudeEdge`) | not switched: `Scene::evaluate` replays history over intermediate meshes that are not node meshes, so there is no cached view and the call needs `to_kernel`, the op and `from_kernel`. At 100k faces `kernel_vs_old` `extrude` measured old 5.8 ms (31x31 patch) and 3.5 ms (one face), against 11.0 and 9.2 ms for the kernel op plus `from_kernel` on an already converted view, and 34 and 31 ms from a `PolyMesh`. Even `apply_op` without history, which has the node mesh, would pay a clone and `from_kernel` on top |
| app (`crates/inca`): viewport buffers, HUD, overlays | not switched (separate change) |
| all mutating ops | unchanged; editing through the kernel is a later wave |
