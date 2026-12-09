//! Typed attribute layers. Each layer is a dense array indexed by one domain's handle and has
//! exactly that domain's capacity (dead slots included); the mesh grows and compacts them.

use crate::{BitSet, IdMap};
use glam::DVec2;

/// A dense per-element array with a fill value for new elements. The length is owned by the mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct AttrVec<T> {
    data: Vec<T>,
    fill: T,
}

impl<T: Clone> AttrVec<T> {
    pub(crate) fn new(len: usize, fill: T) -> Self {
        AttrVec { data: vec![fill.clone(); len], fill }
    }
    #[inline]
    pub fn get(&self, i: usize) -> &T {
        &self.data[i]
    }
    #[inline]
    pub fn set(&mut self, i: usize, v: T) {
        self.data[i] = v;
    }
    pub fn as_slice(&self) -> &[T] {
        &self.data
    }
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.data
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    pub(crate) fn push_fill(&mut self) {
        self.data.push(self.fill.clone());
    }
    pub(crate) fn compact(&mut self, map: &IdMap) {
        self.data = map.compact(&self.data);
    }
}

/// Per-corner UVs (half-edge domain) plus which faces carry UVs (face domain).
/// A face without UVs is PolyMesh's `uv[f] == None`; its corner slots are ignored.
#[derive(Clone, Debug, PartialEq)]
pub struct UvLayer {
    pub corner: AttrVec<DVec2>,
    pub has_face: BitSet,
}

/// Index into `MaterialLayer::palette`; `MatId::NONE` means the object material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MatId(pub u16);

impl MatId {
    pub const NONE: MatId = MatId(u16::MAX);
    pub fn is_some(self) -> bool {
        self != Self::NONE
    }
}

/// Per-face material as a `u16` index into a palette of names.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialLayer {
    /// Material names; at most `u16::MAX` entries (`MatId::NONE` is reserved).
    pub palette: Vec<String>,
    pub face: AttrVec<MatId>,
}

impl MaterialLayer {
    /// Palette index for `name`, appending it if new. `None` if the palette is full.
    pub fn intern(&mut self, name: &str) -> Option<MatId> {
        if let Some(i) = self.palette.iter().position(|p| p == name) {
            return Some(MatId(i as u16));
        }
        if self.palette.len() >= u16::MAX as usize {
            return None;
        }
        self.palette.push(name.to_owned());
        Some(MatId((self.palette.len() - 1) as u16))
    }
    pub fn name(&self, m: MatId) -> Option<&str> {
        m.is_some().then(|| self.palette.get(m.0 as usize).map(String::as_str)).flatten()
    }
}

/// Per-edge hard/soft override (PolyMesh `edgeHard`). `Auto` = decided by the soft angle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Sharp {
    #[default]
    Auto = 0,
    Soft = 1,
    Hard = 2,
}

/// Membership in PolyMesh `displayEdges` (wireframe subset, e.g. NURBS isoparms).
/// `rank` orders the exported list; `flip` exports the pair as (higher vertex, lower vertex).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DisplayEdge {
    pub rank: u32,
    pub flip: bool,
}

/// All optional layers. `None` = layer absent (PolyMesh field `None`), which differs from a present layer
/// whose entries are all empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes {
    /// corner domain (+ face flags)
    pub uv: Option<UvLayer>,
    /// face domain
    pub material: Option<MaterialLayer>,
    /// edge domain
    pub sharp: Option<AttrVec<Sharp>>,
    /// edge domain
    pub display: Option<AttrVec<Option<DisplayEdge>>>,
}

impl Attributes {
    pub(crate) fn push_vert(&mut self) {}
    pub(crate) fn push_he(&mut self) {
        if let Some(u) = &mut self.uv {
            u.corner.push_fill();
        }
    }
    pub(crate) fn push_edge(&mut self) {
        if let Some(s) = &mut self.sharp {
            s.push_fill();
        }
        if let Some(d) = &mut self.display {
            d.push_fill();
        }
    }
    pub(crate) fn push_face(&mut self) {
        if let Some(u) = &mut self.uv {
            u.has_face.push(false);
        }
        if let Some(m) = &mut self.material {
            m.face.push_fill();
        }
    }
    pub(crate) fn compact(&mut self, r: &crate::Remap) {
        if let Some(u) = &mut self.uv {
            u.corner.compact(&r.half_edges);
            u.has_face = u.has_face.remapped(&r.faces);
        }
        if let Some(m) = &mut self.material {
            m.face.compact(&r.faces);
        }
        if let Some(s) = &mut self.sharp {
            s.compact(&r.edges);
        }
        if let Some(d) = &mut self.display {
            d.compact(&r.edges);
        }
    }
    /// Layer lengths match the given domain capacities.
    pub(crate) fn check(&self, nv: usize, nh: usize, ne: usize, nf: usize) -> Result<(), String> {
        let _ = nv;
        let bad = |what: &str, got: usize, want: usize| if got == want { Ok(()) } else { Err(format!("{what} layer len {got} != {want}")) };
        if let Some(u) = &self.uv {
            bad("uv corner", u.corner.len(), nh)?;
            bad("uv face", u.has_face.len(), nf)?;
        }
        if let Some(m) = &self.material {
            bad("material", m.face.len(), nf)?;
            if m.palette.len() > u16::MAX as usize {
                return Err("material palette overflow".into());
            }
        }
        if let Some(s) = &self.sharp {
            bad("sharp", s.len(), ne)?;
        }
        if let Some(d) = &self.display {
            bad("display", d.len(), ne)?;
        }
        Ok(())
    }
}
