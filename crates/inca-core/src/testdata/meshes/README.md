# PolyMesh fixture corpus

Each `*.json` is a `PolyMesh` serialized with `serde_json::to_string_pretty` (camelCase keys; `edgeHard` keys are `ekey` strings, `a * KM + b`, `KM = 2097152`).
Generated from a throwaway program (not in the repo); every file was checked to deserialize back to an equal `PolyMesh` and `topo()` did not panic on any of them.
Vertex coordinates are dyadic (exact in f64 text round trip). Edge counts are `topo().edges.len()` at generation time.

## Clean topology
- `cube_closed_quads.json`: closed 8-vertex cube, 6 quads, 12 edges.
- `tetra_tris.json`: closed tetrahedron, 4 triangles, 6 edges.
- `grid_open_3x2.json`: open 3x2 quad grid, boundary edges, 17 edges.
- `single_quad.json`: one quad, all edges boundary.
- `mixed_ngons_3_to_8_separate.json`: six disconnected faces with 3..8 sides (n-gons).
- `mixed_connected_tri_quad_pent.json`: connected quad, tri, quad, pentagon sharing edges.
- `grid_with_hole.json`: 3x3 grid with the centre face removed (interior boundary loop).
- `two_shells_cube_tetra.json`: two disconnected closed shells in one mesh.

## Unused vertices / empty
- `isolated_vertex_at_end.json`: cube plus an unused last vertex.
- `isolated_vertex_in_middle.json`: quad with an unused vertex at index 2 (face indices skip it).
- `isolated_vertex_at_start.json`: quad with an unused vertex at index 0.
- `vertices_no_faces.json`: 3 vertices, no faces, 0 edges.
- `empty_mesh.json`: no vertices, no faces.

## Non-manifold / degenerate (all accepted by `topo()` without panic)
- `nonmanifold_fin_edge_3_faces.json`: edge (0,1) shared by 3 triangles; `edge_faces` has 3 entries.
- `nonmanifold_bowtie_tris.json`: vertex 0 touched by two separate fans (1 tri + 2 tris sharing an edge).
- `nonmanifold_bowtie_two_quads.json`: two quads touching only at vertex 0, no shared edge.
- `inconsistent_winding.json`: two quads using the directed edge 0->1 in the same direction.
- `face_repeats_vertex.json`: pentagon `[0,1,2,1,3]` repeating vertex 1; edge (1,2) appears twice in one face (`edge_faces` lists the face twice).
- `degenerate_2_vertex_face.json`: face `[0,1]` (two corners, edge (0,1) twice) plus a triangle.
- `degenerate_0_and_1_vertex_faces.json`: faces `[0]` (self-loop edge (0,0)), `[]` (no edges) and a triangle. Odd: `topo()` reports the (0,0) self-loop as an edge.
- `duplicate_faces.json`: the same quad three times (two same winding, one reversed).
- `face_out_of_range_vertex.json`: face references vertex 7 with only 3 vertices. `topo()` does not panic (it skips adjacency for out-of-range ids) but still lists the edges (2,7),(0,7); downstream code that indexes `v` will panic.

## Attributes
- `attr_uv_some_faces_none.json`: `uv` is Some, face 0 has UVs, face 1 is None.
- `attr_uv_all_none.json`: `uv` is Some but every entry None (differs from `uv: null`).
- `attr_uv_wrong_corner_count.json`: face 1 (quad) has only 3 UVs.
- `attr_fm_mixed.json`: `fm` with Some/None/Some names (one with quotes and a non-ASCII char).
- `attr_edge_hard_soft_angle.json`: `edgeHard` true/false entries and `softAngle` 30.5.
- `attr_edge_hard_large_and_odd_keys.json`: stale key from large indices (2000000,2000001), key aliased by `b >= KM`, key for a real edge, non-canonical `"007"`, non-numeric key and `u64::MAX`. The kernel must keep these keys verbatim.
- `attr_edge_hard_empty_map.json`: `edgeHard` is `{}` (Some, empty).
- `attr_display_edges.json`: `displayEdges` with real, reversed-order (8,7), self (3,3) and non-adjacent (0,8) pairs.
- `attr_all_combined_cube.json`: cube with partial uv, partial fm, edgeHard, displayEdges and softAngle 45.

Note: `uv: null`, `fm: null`, `edgeHard: null` and `displayEdges: null` (the `None` cases) are covered by every fixture that does not set them.
