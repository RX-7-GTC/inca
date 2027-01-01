//! Component selection: one bitset per domain, sized to the mesh capacities and carried through `gc()`.

use crate::{BitSet, EdgeId, FaceId, Mesh, Remap, VertId};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub verts: BitSet,
    pub edges: BitSet,
    pub faces: BitSet,
}

impl Selection {
    /// Empty selection sized for `m`.
    pub fn for_mesh(m: &Mesh) -> Self {
        Selection { verts: BitSet::new(m.vert_capacity()), edges: BitSet::new(m.edge_capacity()), faces: BitSet::new(m.face_capacity()) }
    }

    pub fn is_empty(&self) -> bool {
        !self.verts.any() && !self.edges.any() && !self.faces.any()
    }

    /// Grow to the mesh's current capacities (new elements unselected).
    pub fn fit(&mut self, m: &Mesh) {
        self.verts.resize(m.vert_capacity());
        self.edges.resize(m.edge_capacity());
        self.faces.resize(m.face_capacity());
    }

    /// Drop selected elements that are deleted in `m`.
    pub fn drop_dead(&mut self, m: &Mesh) {
        self.fit(m);
        let dv: Vec<usize> = self.verts.ones().filter(|&i| m.is_vert_dead(VertId::new(i))).collect();
        let de: Vec<usize> = self.edges.ones().filter(|&i| m.is_edge_dead(EdgeId::new(i))).collect();
        let df: Vec<usize> = self.faces.ones().filter(|&i| m.is_face_dead(FaceId::new(i))).collect();
        dv.into_iter().for_each(|i| self.verts.remove(i));
        de.into_iter().for_each(|i| self.edges.remove(i));
        df.into_iter().for_each(|i| self.faces.remove(i));
    }

    /// Carry the selection through the tables returned by `Mesh::gc()`.
    pub fn remap(&mut self, r: &Remap) {
        self.verts.resize(r.verts.old_len());
        self.edges.resize(r.edges.old_len());
        self.faces.resize(r.faces.old_len());
        self.verts = self.verts.remapped(&r.verts);
        self.edges = self.edges.remapped(&r.edges);
        self.faces = self.faces.remapped(&r.faces);
    }

    pub fn select_vert(&mut self, v: VertId, on: bool) {
        self.verts.set(v.idx(), on);
    }
    pub fn select_edge(&mut self, e: EdgeId, on: bool) {
        self.edges.set(e.idx(), on);
    }
    pub fn select_face(&mut self, f: FaceId, on: bool) {
        self.faces.set(f.idx(), on);
    }
    pub fn vert(&self, v: VertId) -> bool {
        self.verts.get(v.idx())
    }
    pub fn edge(&self, e: EdgeId) -> bool {
        self.edges.get(e.idx())
    }
    pub fn face(&self, f: FaceId) -> bool {
        self.faces.get(f.idx())
    }
}
