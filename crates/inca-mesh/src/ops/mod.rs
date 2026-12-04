//! Modeling queries and ops ported from `inca-core` (`mesh.rs`, `selection.rs`). See the "Ops" section
//! of `docs/inca-mesh.md`.
//!
//! Each port reproduces the old function's result exactly on a mesh fresh from `to_kernel`, including
//! order and tie-breaks: where the old code followed `Topo` list order (`vert_edges` ascending by edge
//! index, `edge_faces` in corner order), the port follows `EdgeId` order and the radial cycle, which are
//! the same right after conversion. `crates/inca-core/tests/kernel_ops.rs` checks the equivalence.

mod extrude;
mod select;

pub use extrude::{extrude_edges, extrude_faces, ExtrudeParams};
pub use select::{
    add_face_loop, border_edges, edge_loop, edge_ring, face_loop, grow_edges, grow_faces, grow_verts, loops, shrink_edges, shrink_faces, shrink_verts, to_edges, to_faces,
    to_verts,
};

use crate::{FaceId, Mesh};
use glam::DVec3;

/// Newell normal of a face (not normalized), with the same arithmetic as `inca_core::mesh::newell`.
pub(crate) fn newell(m: &Mesh, f: FaceId) -> DVec3 {
    let mut n = DVec3::ZERO;
    for h in m.face_corners(f) {
        let a = m.pos(m.tail(h));
        let b = m.pos(m.tail(m.next(h)));
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n * 0.5
}

/// `f` is a live face of `m` (false past the end, unlike `is_face_dead`).
pub(crate) fn face_ok(m: &Mesh, f: FaceId) -> bool {
    f.idx() < m.face_capacity() && !m.is_face_dead(f)
}
