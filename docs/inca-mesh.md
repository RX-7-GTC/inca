# inca-mesh kernel design

Status: the crate (`crates/inca-mesh`) and the conversion (`crates/inca-core/src/kernel.rs`) exist, with equivalence tests against the PolyMesh ops. `inca-core` uses them through `Scene::kernel_mesh` (selection, `.e[N]` lookups, and corner normals and triangulation in `render.rs`). Extrusion, the read-only helpers (`boundary_loops`, `components_connected`, `signed_volume`, `bbox`, `raycast`) and the app crate do not use them; see the switch status in `docs/inca-mesh-port-plan.md`.

## Scope and layering

- `inca-mesh` is a standalone crate. Its only dependency is `glam`, and it does not know about `PolyMesh`.
- `inca-core` depends on it. `kernel.rs` holds `try_to_kernel`, `to_kernel`, `from_kernel` and `topo_edge_order`.
- `PolyMesh` stays the file format, so `.inca` JSON does not change.
- Derived caches (normals, triangulation) are keyed on the version counters.

## Handles and data layout

- `VertId`, `HalfEdgeId`, `EdgeId` and `FaceId` are `u32` newtypes. `INVALID` (`u32::MAX`) is the "none" value.
- Connectivity is stored as a struct of arrays, like OpenMesh and PMP:
  - per half-edge: `he_next`, `he_prev`, `he_twin`, `he_radial`, `he_vert`, `he_face`, `he_edge`;
  - per element: `vert_he`, `edge_he`, `face_he`;
  - positions: `pos: Vec<DVec3>` (f64).
- `he_vert` is the **tail** vertex. A face half-edge is a face corner: its vertex is the corner's vertex, and it runs to the next corner. Per-corner data (UVs) therefore lives on the half-edge domain with no index shift.
- A half-edge with `he_face == INVALID` is a boundary half-edge. Boundary half-edges link (`next`/`prev`) into boundary loops.
- `he_prev` is stored so that local edits and fan walks do not have to circle whole n-gons.
- `he_edge` and `he_radial` exist because of the non-manifold policy below. An edge can own more than two half-edges, so the OpenMesh trick `edge = he / 2` does not work.
- Faces are n-gons of any length. A face may have 0 corners (`face_he == INVALID`), 1 corner (a self-loop half-edge) or 2 corners.

## Invariants (`Mesh::check()` verifies all of them)

For every live half-edge `h`:

- `prev(next(h)) == h`, and `twin(twin(h)) == h` with `twin(h) != h`.
- `tail(next(h)) == tail(twin(h))`. This defines `head(h)`.
- `face(next(h)) == face(h)`.
- `h` and `twin(h)` are never both boundary half-edges.
- `edge(twin(h)) == edge(radial(h)) == edge(h)`.
- Everything `h` references is live.

Per element:

- **Edges.** The radial cycle from `edge_he[e]` covers exactly the half-edges of `e`. `edge_he` is a face half-edge.
- **One edge per pair.** There is exactly one edge per unordered vertex pair. Ops must keep this, which is what makes `.e[N]` mapping possible.
- **Faces.** The `next` cycle from `face_he[f]` covers exactly the half-edges of `f`.
- **Vertices.** `vert_he[v]` leaves `v`. It is a boundary half-edge whenever `v` has one, so `is_boundary_vert` is O(1). It is `INVALID` only for isolated vertices.
- **Flags.** `edge_nm` (non-manifold edge) and `vert_complex` match the definitions below. Every attribute layer has its domain's capacity.

## Non-manifold policy

Every input that `PolyMesh::topo()` accepts converts losslessly, except out-of-range vertex indices (see Conversion). The policy is **edges split, vertices never split**.

- **Pairing.** Faces and corners are stored exactly as given, separately from twin links. Each edge collects its face half-edges in corner order. The two are twins only when the edge has exactly one face half-edge, or exactly two in opposite directions. Otherwise the edge is non-manifold, and each face half-edge gets its own new boundary twin. This covers:
  - three or more faces on one edge (fins, duplicate faces);
  - two faces using the edge in the same direction (inconsistent winding).

  All of these half-edges keep the one `EdgeId` and form one radial cycle, so the edge's faces are always listed: `edge_faces(e)` gives the same list, in the same order, as `topo().edge_faces`.
- **Degenerate faces.** A repeated vertex in a face, a 2-gon and a self-loop (1-gon, or a repeated consecutive vertex) all go through the same rule. The edge `(a,a)` exists, as in `topo()`.
- **Vertex fans.** Boundary `next` links are built per vertex. Each incoming boundary half-edge is matched with the outgoing boundary half-edge at the far end of its fan. With several open fans (a bowtie), fan *i* is chained into fan *i+1*, so the rotation `h -> next(twin(h))` from `vert_he` visits **every** fan. This is OpenMesh's behaviour for complex vertices.
  - **Bowtie fixtures.** `components_connected` joins faces that share only a vertex. The kernel's one-ring at a bowtie sees both fans in one rotation, but they are still separate fans: no edge joins them. A port that walks across faces by edges will see two pieces there.
- **Complex vertices.** A closed fan has no boundary half-edge to chain through, for example two tetrahedra touching at a tip. When a vertex has a closed fan plus any other fan, it gets the `vert_complex` flag.
  - `outgoing(v)` then covers only one orbit.
  - `outgoing_all(v)`, `vert_faces`, `valence` and deletion fall back to a full scan for those vertices. They are rare, and the scan is correct.
- **Isolated vertices.** They are kept, with `vert_he == INVALID`.

## Deletion, gc and remap

- `delete_face` tombstones the face, its corners and the boundary half-edges of its edges. Edges left without faces die.
- The remaining face half-edges of each touched edge are re-paired by the rule above, so a fin that loses a face can become manifold again. Then the boundary loops around each touched vertex are relinked. Vertices stay, possibly isolated.
- `delete_edge` and `delete_vertex` delete the incident faces. `delete_vertex` then also tombstones the vertex.
- `gc()` compacts all four domains and keeps the relative order of survivors. It returns a `Remap` with one `IdMap` per domain (old index to new index, `INVALID` if removed). It remaps connectivity, flags and attribute layers. Callers apply the `Remap` to selections and any ids they keep.
- `gc()` with no garbage returns identity maps and bumps nothing.
- Tests check every case after each single deletion and after gc against a rebuild from the surviving faces. A randomized face-soup test does the same.

## Face edits (wave 2)

- `add_vertex(p)` appends an isolated vertex.
- `add_face(&[VertId]) -> Result<FaceId, BuildError>` appends a face. It accepts everything `from_faces` accepts: any length, repeats, 0-, 1- and 2-gons, faces that make an edge non-manifold. A dead or out-of-range vertex is `VertexOutOfRange`, and the mesh is left unchanged.
  - Each edge the face uses is re-paired by the non-manifold policy (so a third face on an edge splits it), and the boundary loops around the face's vertices are relinked.
  - Ids: the face gets the next `FaceId`, and its corners get consecutive new half-edges. New edges get the next `EdgeId`s in corner order, which is numbering by first use. A mesh from `to_kernel` that only grows by `add_vertex`/`add_face` therefore keeps `edges()` equal to `topo()` order.
- `set_face_verts(f, &[VertId]) -> Result<(), EditError>` moves a face's corners onto other vertices in place. The face id, the corner half-edges (and so their UVs), `face_he` and the material stay.
  - Edges left without faces die, together with their `sharp`/`display` values.
  - A pair the face now uses that had no edge gets a new `EdgeId`, appended. So after this edit `EdgeId` order is no longer `.e[N]` order; use `topo_edge_order`.
  - Vertices that lose their last face stay as isolated vertices.
  - Errors are `DeadFace`, `CornerCount` and `DeadVertex`. Unchanged vertices are a no-op that bumps nothing.
- **Radial order.** Both edits keep each edge's face half-edges sorted by half-edge id. Corners are only ever appended, and gc keeps order, so id order is (face id, corner index) order. `edge_faces(e)` is therefore always in `topo().edge_faces` order, also after `set_face_verts` moved a face onto an edge, and after deletes. The `kernel_ops` tests check this after every extrusion.
- Both bump the topology version. Tests compare them with a rebuild from the resulting face list (faces, per-vertex outgoing counts, edge face lists in order, manifold, complex and boundary flags, valence, `vert_faces`): every prefix of every test case extended face by face, every face moved onto rotated, reversed, existing and fresh vertices and back (then gc), and 300 random soups of mixed add/rewire/delete/gc steps.

## Ops (`inca_mesh::ops`, wave 2)

Ports of inca-core functions. Each one gives the old result on a mesh fresh from `to_kernel`: the same set, and the same order where the old one returns a list. Where the old code broke ties by `Topo` list order, the port uses the equivalent kernel order:
- `vert_edges` (ascending edge index, a self-loop listed twice) becomes the one-ring edges sorted by `EdgeId`, with self-loops doubled;
- `edge_faces` becomes the radial cycle.

| Kernel (`ops::`) | Old (inca-core) | Notes |
|---|---|---|
| `edge_loop(m, a, b) -> Vec<EdgeId>` | `mesh::edge_loop` | One-ring walk. If `a`-`b` is not an edge, it returns an empty list; the old one returns `[epair(a, b)]`. |
| `edge_ring(m, a, b) -> Vec<(VertId, VertId)>` | `mesh::edge_ring` | Directed pairs, in the same order. Quads with four distinct corners step through the opposite corner's edge. Quads that repeat a vertex keep the old first-occurrence quirk, which can produce a pair that is not an edge. |
| `face_loop`, `add_face_loop` | `selection::face_loop`, `add_face_loop` | Sorted `Vec<FaceId>`. `add_face_loop` has no port of 3.0's `face_path` fallback (partial loop between non-adjacent faces). |
| `grow_*`, `shrink_*` (verts/edges/faces) | `selection::grow` | `BitSet` in, `BitSet` out, sized to capacity. |
| `border_edges` | `selection::border` | Edges with exactly one face half-edge. |
| `to_verts`, `to_edges`, `to_faces` | `Scene::comp_verts`, `selection::convert` | Take a `Selection`. They port the earlier whole-selection convert, not 3.0's Maya-style `convert` (see below). |
| `loops(m, edges, ring)` | `selection::loops` | Ring steps that are not edges are dropped; the old code put the bare pair into the selection. |
| `extrude_faces(m, faces, params) -> Vec<FaceId>` | `mesh::op_extrude_faces` | In place: ring vertices and side faces are appended, then the region faces are moved with `set_face_verts`. Returns the old `select_faces`. |
| `extrude_edges(m, pairs, offset, translate) -> Vec<(VertId, VertId)>` | `mesh::op_extrude_edges` | Appends vertices and quads. Returns the old `select_edges`. |

Extrusion reproduces the old arithmetic in the same order (the Newell normal, per-vertex normal sums in face then corner order, the centroid in ascending vertex order). Positions are therefore bit-identical, and the vertex, face and corner order are the same.

### Accepted differences

- **3.0 selection semantics the ports do not follow.** `selection::convert` on 3.0 is Maya's explicit Convert Selection: it reads only the active mode's set and leaves the other modes' sets alone, and has fallbacks for a vertex set with no complete edge or face. `to_verts`/`to_edges`/`to_faces` take the whole selection. The kernel-level equivalence test therefore feeds a selection holding only the source mode and compares only the target set, for Edge to Vertex, Face to Vertex, Face to Edge, Vertex to Edge and Vertex to Face (the last two only where 3.0 does not use its fallback; those calls are counted and skipped). Edge to Face and same-mode conversion are not compared there: the definitions differ. `add_face_loop` is compared when the kernel finds a loop; calls where 3.0 only succeeds through `face_path` are counted and skipped. The scene-level `selection::convert` and `add_face_loop` / `remove_face_loop` take the kernel only where the port is equivalent: the active mode as the target, vertex sets with no complete edge or face, and the `face_path` fallback stay on the PolyMesh code (`selection::old`), and Edge to Face is computed from `edge_faces` on the view. `scene_selection_matches_old` checks the scene-level functions against `selection::old` for every source and target mode.

- **Tie-breaks after edits.** `edge_loop` takes the last face-disjoint edge in `EdgeId` order at a vertex with four edges. On a converted mesh that is the old choice. After `set_face_verts`, `EdgeId` order can differ from `.e[N]`, so at a tie (several face-disjoint edges, i.e. border corners, bowties, non-manifold spots) the loop can turn differently. After extrusion, 368 of 37 074 loops differed; all start with the same edge. `edge_ring` and `face_loop` depend only on `edge_faces` order, which stays canonical, and they matched in every case after extrusion. If exact `.e[N]` tie-breaks are ever needed after edits, add an edge renumbering to first-use order (a `Remap` like `gc`).
- **Stale edge data after extrude_faces.** Region-interior edges die in the kernel, so their `edgeHard` and `displayEdges` entries go with them. The old op clones those entries unchanged, and they then name vertex pairs that are no longer edges. A stale `edgeHard` key has no effect on shading. A stale `displayEdges` pair would draw a wire between the old, now isolated vertices, so dropping it is a fix. Border edges keep their entries in both: side faces are added before the region moves, so a border `EdgeId` never dies.
- **Sidecar data.** Any edit drops the conversion sidecar (wave 1 rule). The old ops keep that data verbatim, and `PolyMesh::add_face` pads or cuts `uv`/`fm` lists to the face count. The data in question: uv/fm lists of the wrong length, a face UV list whose length differs from the face, stale or non-canonical `edgeHard` keys, duplicate or non-edge `displayEdges`. Only the fixtures `attr_uv_wrong_corner_count`, `attr_edge_hard_large_and_odd_keys` and `attr_display_edges` have any. In the kernel, a face with a wrong-size UV list has no UVs.
- **Duplicate face ids** in `extrude_faces` are extruded once. The old op panics on them.
- **Bowtie and non-manifold input** gives the old results, because the ports follow the old rules, not manifold assumptions:
  - `grow_faces`/`shrink_faces` join faces through a bowtie vertex, because they go through vertices.
  - `edge_loop` crosses a bowtie vertex that has exactly four edges. Both of the other fan's edges are face-disjoint from the current one, and the higher `EdgeId` wins.
  - A fin edge (three or more faces) is neither a border nor a loop continuation. `edge_ring` uses its first two faces and leaves through the first other face in radial order.
  - Extrusion builds rings per vertex, so a bowtie vertex in a region gets one new vertex that both fans share. The border test is directed: a corner `a->b` is a border unless a region face has `b->a`. A fin or inconsistently wound pair inside a region therefore gets side faces, as before.

### Equivalence tests (`crates/inca-core/tests/kernel_ops.rs`)

Old and new run on the same input (a `Scene` with the mesh hilited, as grow and convert walk `Scene::hilite`), with ids mapped through the handles and `topo_edge_order`. The corpus is:
- the 30 convertible fixtures (`face_out_of_range_vertex` is skipped: the old code panics on it and the lenient conversion drops its bad face);
- every primitive;
- a 100x100 torus and a 100x100 grid (sampled).

Calls where the old function panics are skipped and counted:

| Test | Calls compared | Old panicked |
|---|---|---|
| `edge_loop`/`edge_ring`, every edge in both directions | about 40 000 | 0 |
| `face_loop`, every face pair on an edge, plus non-neighbours and out-of-range ids | about 40 000 | 0 |
| grow/shrink in 3 modes, five source-to-target converts (see above), `loops`, `border`, `add_face_loop`, run through a `Scene` over empty, single, random (8/35/70%), mixed and full selections | about 12 500 | 0 (366 `add_face_loop` and 330 vertex-convert calls hit 3.0 fallbacks the kernel lacks and are not compared) |
| `extrude_faces`, 4 parameter sets × (all faces, every third, singles, empty, out of range), on each mesh and on a copy with UVs, materials, `edgeHard` and `displayEdges` added | about 5 500 | 16 (UV face with the wrong corner count: index out of bounds) |
| `extrude_edges`, all edges, every other one reversed, singles in both directions, duplicates, non-edges, 2 offsets | about 12 000 | 0 |

- Extrusion outputs are compared field by field. `v` (bit for bit) and `f` are compared exactly. The attribute fields are compared exactly, or after the normalization above when they differ; the test prints which cases needed it, and `fm` never did.
- After each extrusion, the test also checks:
  - `topo_edge_order` equals the exported mesh's `topo().edges`;
  - every edge's `edge_faces` equals `topo().edge_faces`;
  - border, grow and `edge_ring` on the edited kernel mesh equal the old queries on the old output.

## Attributes

Typed, optional layers (`Attributes`). Absent (`None`) is not the same as present but empty, which matches PolyMesh's `None` versus `Some(vec![None; n])`.

| Layer | Domain | Type | PolyMesh field |
|---|---|---|---|
| `uv` | corner (half-edge) + face bitset `has_face` | `DVec2` | `uv` (a face's `None` is `has_face = false`) |
| `material` | face | `MatId(u16)` into `palette: Vec<String>`, `MatId::NONE` = object material | `fm`. The palette is in first-use order. |
| `sharp` | edge | `Sharp::{Auto, Soft, Hard}` | `edgeHard` |
| `display` | edge | `Option<DisplayEdge { rank, flip }>` | `displayEdges`. `rank` keeps list order; `flip` keeps the (high, low) orientation. |

- `soft_angle` is a mesh-level `f64`.
- Each layer is an `AttrVec<T>` (a dense array with a fill value). The mesh grows the layers when it allocates elements and compacts them in `gc()`. Adding a layer means adding a field plus one line each in `push_*`, `compact` and `check`.

## Selection

`Selection` has one `BitSet` each for vertices, edges and faces. It is sized to the mesh capacities and lives outside the mesh, the way `CompSel` lives in the scene. It provides:

- `drop_dead(&mesh)`;
- `remap(&Remap)`, which applies `gc()` tables;
- `fit(&mesh)`, which grows the bitsets after allocation.

## Versions

- `Versions { topology, positions, attributes }`.
  - Bumped by `delete_*`, `gc`, `add_vertex`, `add_face`, `set_face_verts`, `set_pos`, `positions_mut`, `attrs_mut`, `enable_*` and `set_soft_angle`.
- Values come from one process-wide counter, so a version identifies one state of one mesh. A clone shares versions until either copy changes. Wave 2 caches can key on `(versions.topology, versions.positions)` without a mesh id.

## Conversion and order guarantees

- **Vertices, faces, corners.** `to_kernel` keeps PolyMesh order: vertex *i* is `VertId(i)`, face *i* is `FaceId(i)`, and the corners of face *i* are consecutive half-edges in the original corner order. `from_kernel` emits live vertices, faces and corners in id order, renumbering vertices past dead slots. The result is `from_kernel(&to_kernel(&p)) == p`, including vertex/face/corner order, every `None`/`Some` distinction, `fm`, `softAngle`, `edgeHard` keys and `displayEdges` order and orientation.
- **Edges (`.e[N]`).** Edges are created by scanning faces and then corners, taking first use of each unordered pair, exactly as `build_topo()` does. Right after `to_kernel(p)`, `EdgeId(k)` is therefore `p.topo().edges[k]`. For any edited kernel mesh, `topo_edge_order(&m)[N]` is the edge that `from_kernel(&m).topo()` calls `.e[N]`. This relies on the one-edge-per-pair invariant.
  - **Caveats for later ports.** `subdivide_once` numbers new vertices `nv + edge index`, so its port must use `topo_edge_order`, not raw `EdgeId`s, until `.e[N]` is switched to kernel ids. `PolyMesh::compact()` drops `edgeHard`. The kernel keeps `sharp` through gc, so a port of `compact` should decide on purpose whether to keep that difference.
- **Sidecar for data the typed layers cannot hold.** The conversion stores that data verbatim in a sidecar (an opaque `Arc<dyn Any>` stamped with the topology and attribute versions). `from_kernel` uses the sidecar only while both versions are unchanged. After any kernel edit, the typed layers are authoritative and the leftovers are dropped. The cases:
  - a `uv` or `fm` list whose length differs from the face count, or a face's UV list whose length differs from its corner count;
  - `edgeHard` keys that name no edge: stale, non-canonical (`"007"`), non-numeric, past `u64`, or aliased by `b >= KM` (which uses the same per-edge lookup as `edge_hard_table`);
  - `displayEdges` entries that are duplicates or not edges.
- **Out-of-range vertex indices.** These cannot be a kernel vertex. `try_to_kernel` returns `ConvertError::VertexOutOfRange { face, corner, index }`. `to_kernel` never panics: it drops those faces and their uv/fm entries and converts the rest exactly.
- **Tests.** Round trip, plus edge order against `topo()`, plus per-edge face lists against `topo().edge_faces`. They cover:
  - hand-made cases;
  - every primitive in `GEN_INFO`;
  - the meshes in `rich_scene.json`;
  - all 31 fixtures in `src/testdata/meshes/`, where the out-of-range fixture checks the error and the lenient path;
  - edits (delete plus gc) compared with `PolyMesh::retain_faces`.

## Scene integration (wave 3)

- **Cache.** `Scene::kernel_mesh(id) -> Option<Arc<inca_mesh::Mesh>>` returns a kernel view of a mesh node, built with `to_kernel` from the node's current `PolyMesh` and cached under `(node id, node.rev)` in an interior-mutable `Mutex` map on the `Scene`. The map is not saved and not part of undo snapshots. A miss also drops entries for deleted nodes and for nodes whose rev has moved on, and `clear()` (and so `load`) empties it. Nodes without a mesh get `None`. `inca_core` re-exports `inca_mesh` so the app can name the types.
- **Read-only.** The `PolyMesh` stays the source of truth and the only edit path. Editing through the kernel is wave 4. Because the view is always rebuilt from the `PolyMesh`, kernel ids are PolyMesh indices: `VertId(i)` = `v[i]`, `FaceId(i)` = `f[i]`, `EdgeId(N)` = `.e[N]`. No edge renumbering is needed.
- **Exact view.** `Scene::kernel_mesh_exact` returns the view only when it numbers the mesh one to one (`n_verts() == v.len()` and `n_faces() == f.len()`). That fails only when `to_kernel` had to drop faces with out-of-range vertices. Callers then use the `PolyMesh` path. `Scene::edge_names(id)` maps `.e[N]` to vertex pairs and back (`count`, `at`, `index`) through the exact view, or through `topo()` when there is none.
- **Rev rules.** The cache is only correct if every change to a node's mesh bumps `node.rev`. GPU buffers and the smooth preview already depend on the same rule. Debug builds check the cached vertex and face counts against the `PolyMesh` on every hit and fail a `debug_assert!` on a mismatch. New nodes and restored nodes take `scene::fresh_rev()`, a process-wide epoch in the high 32 bits. A node's rev therefore never goes back, and one `(id, rev)` names one geometry for the whole process, across undo, File > New and File > Open. On undo/redo (`Scene::restore`, which swaps the whole core state in), a mesh node whose restored mesh is the live mesh (`Arc::ptr_eq` on `MeshShape.mesh`, an `Arc<PolyMesh>` shared with the history node's `mesh_out`) keeps its live rev, so its GPU buffers and kernel view survive; a node whose mesh changed gets a fresh rev and one rebuild on its next use. `Scene::kernel_stats()` returns `(hits, builds)` of the cache for tests and benches.
- **Users.** `selection.rs` (convert, grow/shrink, `add_face_loop`, `remove_face_loop`, `loops`) runs `inca_mesh::ops` on the exact view. It falls back to the old `PolyMesh`/`Topo` code (`selection::old`) when there is no exact view, or when the `CompSel` names something the kernel has no id for: indices past the end, pairs that are not edges, or pairs not in `(low, high)` order. Results are identical either way, including the quirk that a ring step across a quad that repeats a vertex adds a pair that is not an edge. In `commands.rs`, `parse_component`, `component_names`, `op_edges`, the component move in `transform_cmd`, and `select` map `.e[N]` through the view. `border` and `all_components` stay on the PolyMesh code (no gain, slower on a cold view), and `convert` uses the view only when it is already cached, except Vertex to Edge, whose old code needs `topo()` anyway (`Scene::kernel_mesh_exact_if_cached`). The first call after an edit pays for `to_kernel` (15 to 20 ms at 100k faces, about the same as a cold `topo()`: the first selection after an edit measured 4 to 12% slower in total) and the kernel view adds about 25 MB of RSS at 100k faces (a warm `topo()` about 31 MB), so a cold call is not faster than the old code; the cache helps the second and later calls on the same rev (loop, ring and add_face_loop about 30 to 60 times faster, grow and shrink about 10 times). The equivalence tests are `scene_selection_matches_old` in `tests/kernel_ops.rs`, plus `kernel_path_skips_topo`, `convert_keeps_the_3_0_behaviour`, `falls_back_on_foreign_components` and `kernel_view_follows_edits_and_undo` in `selection.rs` (the kernel path never builds `topo()`, the 3.0 fallbacks still run the PolyMesh code, the view follows edits and undo), and `kernel_stats_count_hits_builds_and_invalidation` in `scene.rs`. `render.rs` (`RenderScene::build`) computes corner normals and triangulation with `inca_mesh::derived` when the node's exact view is already cached, and with the PolyMesh code otherwise (a cold view costs 30 ms to build, more than the PolyMesh code); `kernel_tris_match_polymesh_over_fixtures` checks the triangles bit for bit over the fixtures. `op_extrude_faces` and `op_extrude_edges` stay on the PolyMesh code, which is faster than the kernel op plus the conversion (see the switch status in the port plan).
