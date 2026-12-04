//! Old -> new index tables returned by `Mesh::gc()`.

use crate::{EdgeId, FaceId, HalfEdgeId, VertId};

/// Order-preserving old -> new index map of one domain (`u32::MAX` = removed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdMap {
    map: Vec<u32>,
    new_len: usize,
}

impl IdMap {
    /// Map that keeps index `i` iff `keep(i)`, preserving order.
    pub fn from_keep(old_len: usize, keep: impl Fn(usize) -> bool) -> Self {
        let mut map = Vec::with_capacity(old_len);
        let mut n = 0u32;
        for i in 0..old_len {
            if keep(i) {
                map.push(n);
                n += 1;
            } else {
                map.push(u32::MAX);
            }
        }
        IdMap { map, new_len: n as usize }
    }
    pub fn identity(len: usize) -> Self {
        IdMap { map: (0..len as u32).collect(), new_len: len }
    }
    /// New index of old index `i` (`None` if it was removed or out of range).
    #[inline]
    pub fn get(&self, i: usize) -> Option<usize> {
        self.map.get(i).copied().filter(|&n| n != u32::MAX).map(|n| n as usize)
    }
    #[inline]
    pub(crate) fn raw(&self, i: u32) -> u32 {
        if i == u32::MAX {
            u32::MAX
        } else {
            self.map[i as usize]
        }
    }
    pub fn old_len(&self) -> usize {
        self.map.len()
    }
    pub fn new_len(&self) -> usize {
        self.new_len
    }
    pub fn is_identity(&self) -> bool {
        self.new_len == self.map.len()
    }
    /// Keep the entries of `v` (indexed by old ids) that survive, in order.
    pub fn compact<T: Clone>(&self, v: &[T]) -> Vec<T> {
        debug_assert_eq!(v.len(), self.map.len());
        v.iter().zip(&self.map).filter(|(_, &m)| m != u32::MAX).map(|(x, _)| x.clone()).collect()
    }
}

/// Per-domain remap tables from one `gc()`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remap {
    pub verts: IdMap,
    pub half_edges: IdMap,
    pub edges: IdMap,
    pub faces: IdMap,
}

impl Remap {
    pub fn vert(&self, v: VertId) -> VertId {
        VertId(self.verts.raw(v.0))
    }
    pub fn half_edge(&self, h: HalfEdgeId) -> HalfEdgeId {
        HalfEdgeId(self.half_edges.raw(h.0))
    }
    pub fn edge(&self, e: EdgeId) -> EdgeId {
        EdgeId(self.edges.raw(e.0))
    }
    pub fn face(&self, f: FaceId) -> FaceId {
        FaceId(self.faces.raw(f.0))
    }
    pub fn is_identity(&self) -> bool {
        self.verts.is_identity() && self.half_edges.is_identity() && self.edges.is_identity() && self.faces.is_identity()
    }
}
