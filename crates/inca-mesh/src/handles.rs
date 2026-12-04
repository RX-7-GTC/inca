//! `u32` newtype handles. `INVALID` (`u32::MAX`) is the "none" sentinel.

use std::fmt;

macro_rules! handle {
    ($(#[$m:meta])* $name:ident, $tag:literal) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name(pub u32);

        impl $name {
            pub const INVALID: Self = Self(u32::MAX);
            /// Handle for index `i` (debug-asserts that it fits below the sentinel).
            #[inline]
            pub fn new(i: usize) -> Self {
                debug_assert!(i < u32::MAX as usize, "handle index overflow");
                Self(i as u32)
            }
            #[inline]
            pub const fn idx(self) -> usize {
                self.0 as usize
            }
            #[inline]
            pub const fn is_valid(self) -> bool {
                self.0 != u32::MAX
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::INVALID
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                if self.is_valid() {
                    write!(f, concat!($tag, "{}"), self.0)
                } else {
                    f.write_str(concat!($tag, "-"))
                }
            }
        }
    };
}

handle!(
    /// A vertex. Equal to the PolyMesh vertex index after `to_kernel`.
    VertId,
    "v"
);
handle!(
    /// A half-edge. Face half-edges are the face corners: `vert` is the corner's vertex (the tail).
    HalfEdgeId,
    "h"
);
handle!(
    /// An undirected edge (one per unordered vertex pair). Equal to the `topo()` edge index after `to_kernel`.
    EdgeId,
    "e"
);
handle!(
    /// A face. Equal to the PolyMesh face index after `to_kernel`.
    FaceId,
    "f"
);
