//! Inca mesh kernel: an index-based half-edge mesh (OpenMesh/PMP style) with n-gons.
//!
//! Conventions (full design in `docs/inca-mesh.md`):
//! - `u32` handles (`VertId`, `HalfEdgeId`, `EdgeId`, `FaceId`), `INVALID` = `u32::MAX`.
//! - Struct-of-arrays connectivity: `he_next`, `he_prev`, `he_twin`, `he_radial`, `he_vert` (tail),
//!   `he_face`, `he_edge`, plus `vert_he`, `edge_he`, `face_he`.
//! - Face half-edges are the corners: `tail(h)` is the corner's vertex and `h` runs to the next corner.
//!   A half-edge without a face is a boundary half-edge; boundary half-edges are linked into loops.
//! - Exactly one edge per unordered vertex pair. A non-manifold edge (three or more face half-edges, or
//!   two in the same direction) gives each face half-edge its own boundary twin; all of them share the
//!   edge and its radial cycle. Vertices are never split.
//! - Deletion tombstones elements; `gc()` compacts and returns per-domain remap tables.
//! - f64 positions, typed optional attribute layers, version counters for derived caches.

mod attr;
mod bitset;
pub mod derived;
mod handles;
mod mesh;
pub mod ops;
mod remap;
mod select;

pub use attr::{AttrVec, Attributes, DisplayEdge, MatId, MaterialLayer, Sharp, UvLayer};
pub use bitset::BitSet;
pub use derived::{CornerNormals, DerivedCache, DerivedStats, FaceNormals, Triangulation};
pub use glam::{DVec2, DVec3};
pub use handles::{EdgeId, FaceId, HalfEdgeId, VertId};
pub use mesh::{BuildError, EditError, Mesh, Versions};
pub use remap::{IdMap, Remap};
pub use select::Selection;

#[cfg(test)]
mod tests;
