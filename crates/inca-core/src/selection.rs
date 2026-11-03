//! Component selection helpers: grow/shrink, conversion, edge loops/rings, borders.
//!
//! The queries run on the node's cached kernel view ([`Scene::kernel_mesh`]) with `inca_mesh::ops`,
//! whose ids are the PolyMesh indices and `.e[N]`. Results are the same `CompSel` the PolyMesh code
//! gives. The PolyMesh/`Topo` code in [`old`] still runs where the kernel has no equivalent or
//! cannot represent the input one to one:
//!
//! * a mesh with faces that use out-of-range vertices (the kernel drops those faces), or a selection
//!   that names components the kernel has no id for (indices past the end, vertex pairs that are not
//!   edges or not in `(low, high)` order);
//! * the parts of 3.0's Convert Selection the kernel ports do not have: nothing converts when the
//!   active mode is the target, and a vertex set with no complete edge or face selects the incident
//!   edges or faces;
//! * `add_face_loop` / `remove_face_loop` when no selected face borders the target face (they fall
//!   back to the straight `face_path` between two faces on the same loop);
//! * curve CVs;
//! * `border` and `all_components`: the kernel versions measured no faster than the cached `topo()`,
//!   and the first call after an edit paid for a view build;
//! * `convert` other than Vertex to Edge when no view is cached yet: the old code needs no topology,
//!   so building a view first would cost far more than the conversion.
//!
//! `tests/kernel_ops.rs` checks that both paths agree.

use crate::mesh::{edge_loop, edge_ring, epair, PolyMesh, Topo};
use crate::scene::{CompMode, CompSel, Scene};
use inca_mesh::{ops, BitSet, EdgeId, FaceId, Mesh, Selection, VertId};
use std::collections::BTreeSet;
use std::sync::Arc;

// ---------------------------------------------------------------- kernel helpers

/// The kernel edge for the pair `(a, b)` as `CompSel` stores it (`a <= b`), if it is an edge.
fn edge_id(m: &Mesh, a: u32, b: u32) -> Option<EdgeId> {
    if a > b {
        return None;
    }
    let e = m.find_edge(VertId(a), VertId(b));
    e.is_valid().then_some(e)
}

/// `.e[N]` of kernel edge `N` as a `CompSel` pair.
fn pair(m: &Mesh, e: EdgeId) -> (u32, u32) {
    let (a, b) = m.edge_pair(e);
    (a.0, b.0)
}

fn verts_of(b: &BitSet) -> BTreeSet<u32> {
    b.ones().map(|i| i as u32).collect()
}
fn edges_of(m: &Mesh, b: &BitSet) -> BTreeSet<(u32, u32)> {
    b.ones().map(|e| pair(m, EdgeId::new(e))).collect()
}
fn faces_of(b: &BitSet) -> BTreeSet<usize> {
    b.ones().collect()
}

/// The parts of `c` named by `domains` (vertex, edge, face) as a kernel selection; `None` if one of
/// them names something the kernel has no id for.
fn to_sel(m: &Mesh, c: &CompSel, [v, e, f]: [bool; 3]) -> Option<Selection> {
    let mut s = Selection::for_mesh(m);
    if v {
        for &i in &c.v {
            ((i as usize) < m.vert_capacity()).then_some(())?;
            s.select_vert(VertId(i), true);
        }
    }
    if e {
        for &(a, b) in &c.e {
            s.select_edge(edge_id(m, a, b)?, true);
        }
    }
    if f {
        for &i in &c.f {
            (i < m.face_capacity()).then_some(())?;
            s.select_face(FaceId::new(i), true);
        }
    }
    Some(s)
}

/// The domains of the selection a mode owns (vertex, edge, face).
fn domains(mode: CompMode) -> [bool; 3] {
    [mode == CompMode::Vertex, mode == CompMode::Edge, mode == CompMode::Face]
}

/// Convert the `from` set of `id` to `to`, leaving the other sets alone, as [`old::convert_one`]
/// does. `None` = use the old path (no exact view, a component the kernel has no id for, nothing to
/// convert, or a vertex set the old path's incident-edge / incident-face fallback applies to).
fn convert_kernel(s: &Scene, id: &str, from: Option<CompMode>, to: CompMode) -> Option<CompSel> {
    let from = from.filter(|&f| f != to)?;
    // The old code needs no topology except for Vertex to Edge, so only that one builds the view; the
    // rest use it when an earlier op left it cached (a cold build costs far more than they do).
    let m = if (from, to) == (CompMode::Vertex, CompMode::Edge) { s.kernel_mesh_exact(id)? } else { s.kernel_mesh_exact_if_cached(id)? };
    let c = s.comp_sel(id);
    let ks = to_sel(&m, &c, domains(from))?;
    let mut out = c;
    match (from, to) {
        (_, CompMode::Vertex) => out.v = verts_of(&ops::to_verts(&m, &ks)),
        (CompMode::Face, CompMode::Edge) => out.e = edges_of(&m, &ops::to_edges(&m, &ks)),
        (CompMode::Vertex, CompMode::Edge) => {
            out.e = edges_of(&m, &ops::to_edges(&m, &ks));
            if out.e.is_empty() {
                return None;
            }
        }
        (CompMode::Vertex, CompMode::Face) => {
            out.f = faces_of(&ops::to_faces(&m, &ks));
            if out.f.is_empty() {
                return None;
            }
        }
        // faces touching a selected edge
        (CompMode::Edge, CompMode::Face) => out.f = ks.edges.ones().flat_map(|e| m.edge_faces(EdgeId::new(e))).map(|f| f.idx()).collect(),
        (CompMode::Edge, CompMode::Edge) | (CompMode::Face, CompMode::Face) => unreachable!("from != to"),
    }
    Some(out)
}

fn grow_kernel(s: &Scene, id: &str, mode: CompMode, shrink: bool) -> Option<CompSel> {
    let m = s.kernel_mesh_exact(id)?;
    let c = s.comp_sel(id);
    let ks = to_sel(&m, &c, domains(mode))?;
    let mut out = c;
    match (mode, shrink) {
        (CompMode::Vertex, false) => out.v = verts_of(&ops::grow_verts(&m, &ks.verts)),
        (CompMode::Vertex, true) => out.v = verts_of(&ops::shrink_verts(&m, &ks.verts)),
        (CompMode::Edge, false) => out.e = edges_of(&m, &ops::grow_edges(&m, &ks.edges)),
        (CompMode::Edge, true) => out.e = edges_of(&m, &ops::shrink_edges(&m, &ks.edges)),
        (CompMode::Face, false) => out.f = faces_of(&ops::grow_faces(&m, &ks.faces)),
        (CompMode::Face, true) => out.f = faces_of(&ops::shrink_faces(&m, &ks.faces)),
    }
    Some(out)
}

/// The face loop through `face` and the lowest selected face that borders it (what the first step
/// of `selected_loop` finds). `None` = use the old path, which also tries `face_path`.
fn face_loop_kernel(s: &Scene, id: &str, sel: &CompSel, face: usize) -> Option<Vec<usize>> {
    let m = s.kernel_mesh_exact(id)?;
    let ks = to_sel(&m, sel, [false, false, true])?;
    if face >= m.face_capacity() {
        return None;
    }
    ops::add_face_loop(&m, &ks.faces, FaceId::new(face)).map(|l| l.into_iter().map(|f| f.idx()).collect())
}

fn loops_kernel(s: &Scene, id: &str, ring: bool) -> Option<CompSel> {
    let m = s.kernel_mesh_exact(id)?;
    let c = s.comp_sel(id);
    to_sel(&m, &c, [false, true, false])?;
    let mut out = c.clone();
    for &(a, b) in &c.e {
        if ring {
            // every pair of the ring, as the old code adds it (a step across a quad that repeats a
            // vertex can name a pair that is not an edge)
            out.e.extend(ops::edge_ring(&m, VertId(a), VertId(b)).into_iter().map(|(x, y)| epair(x.0, y.0)));
        } else {
            out.e.extend(ops::edge_loop(&m, VertId(a), VertId(b)).into_iter().map(|e| pair(&m, e)));
        }
    }
    Some(out)
}

// ---------------------------------------------------------------- scene entry points

/// Explicit Maya Convert Selection: convert the active mode's selection to `to` on every
/// hilited mesh. The other modes' stored selections are left untouched.
pub fn convert(s: &mut Scene, to: CompMode) {
    let from = s.comp_mode;
    for id in s.hilite() {
        if let Some(out) = convert_kernel(s, &id, from, to).or_else(|| old::convert_one(s, &id, from, to)) {
            s.comp.insert(id, out);
        }
    }
    s.comp_mode = Some(to);
    s.rev += 1;
}

/// Grow (or shrink) the selection by one ring of neighbours.
pub fn grow(s: &mut Scene, shrink: bool) {
    let Some(mode) = s.comp_mode else { return };
    for id in s.hilite() {
        if let Some(out) = grow_kernel(s, &id, mode, shrink).or_else(|| old::grow_one(s, &id, mode, shrink)) {
            s.comp.insert(id, out);
        }
    }
    s.rev += 1;
}

/// The face loop through two neighbouring faces: the quads strung along the edge ring that
/// crosses their shared edge. None when the faces don't share an edge.
pub fn face_loop(pm: &PolyMesh, topo: &Topo, fa: usize, fb: usize) -> Option<Vec<usize>> {
    let (a, b) = pm.f.get(fa)?.iter().enumerate().map(|(i, &v)| (v, pm.f[fa][(i + 1) % pm.f[fa].len()])).find(|&(x, y)| topo.edge(x, y).is_some_and(|e| topo.edge_faces[e].contains(&fb)))?;
    let ring: BTreeSet<(u32, u32)> = edge_ring(pm, topo, a, b).into_iter().map(|(x, y)| epair(x, y)).collect();
    let mut faces: BTreeSet<usize> = [fa, fb].into_iter().collect();
    for e in &ring {
        let Some(ei) = topo.edge(e.0, e.1) else { continue };
        for &f in &topo.edge_faces[ei] {
            let face = &pm.f[f];
            let n = (0..face.len()).filter(|&i| ring.contains(&epair(face[i], face[(i + 1) % face.len()]))).count();
            if face.len() == 4 && n >= 2 {
                faces.insert(f);
            }
        }
    }
    Some(faces.into_iter().collect())
}

/// Straight path of quads between two faces on the same face loop (the faces between them).
/// Used for Shift+double-click on a non-adjacent face.
pub fn face_path(pm: &PolyMesh, topo: &Topo, fa: usize, fb: usize) -> Option<Vec<usize>> {
    if fa == fb {
        return Some(vec![fa]);
    }
    if pm.f.get(fa).is_none_or(|f| f.len() != 4) {
        return None;
    }
    let shared = |fa: usize, fb: usize| {
        let face = pm.f.get(fa)?;
        (0..face.len()).map(|i| (face[i], face[(i + 1) % face.len()])).find(|&(a, b)| topo.edge(a, b).is_some_and(|e| topo.edge_faces[e].contains(&fb)))
    };
    let mut best: Option<Vec<usize>> = None;
    for i in 0..4 {
        let (a, b) = (pm.f[fa][i], pm.f[fa][(i + 1) % 4]);
        let Some(e) = topo.edge(a, b) else { continue };
        let Some(first) = topo.edge_faces[e].iter().copied().find(|&f| f != fa) else { continue };
        let mut path = vec![fa, first];
        if first == fb {
            if best.as_ref().is_none_or(|p| path.len() < p.len()) {
                best = Some(path);
            }
            continue;
        }
        let mut prev = fa;
        let mut cur = first;
        loop {
            let face = &pm.f[cur];
            if face.len() != 4 {
                break;
            }
            let Some((sa, sb)) = shared(cur, prev) else { break };
            let Some(i) = (0..4).find(|&i| epair(face[i], face[(i + 1) % 4]) == epair(sa, sb)) else { break };
            let Some(next_edge) = topo.edge(face[(i + 2) % 4], face[(i + 3) % 4]) else { break };
            let Some(&next) = topo.edge_faces[next_edge].iter().find(|&&f| f != cur) else { break };
            if path.contains(&next) {
                break;
            }
            path.push(next);
            if next == fb {
                if best.as_ref().is_none_or(|p| path.len() < p.len()) {
                    best = Some(path);
                }
                break;
            }
            prev = cur;
            cur = next;
        }
    }
    best
}

/// The face loop through `face` and a selected face on it. Adjacent pairs use the edge ring;
/// non-adjacent pairs use the straight path between them.
fn selected_loop(pm: &PolyMesh, topo: &Topo, sel: &CompSel, face: usize) -> Option<Vec<usize>> {
    sel.f
        .iter()
        .copied()
        .filter(|&f| f != face)
        .find_map(|f| face_loop(pm, topo, f, face))
        .or_else(|| sel.f.iter().copied().filter(|&f| f != face).filter_map(|f| face_path(pm, topo, f, face)).min_by_key(|p| p.len()))
}

/// The face loop through `face` and a selected face: on the kernel view when a selected face
/// borders `face`, else the PolyMesh code (which also tries the straight path between two faces).
fn loop_through(s: &Scene, id: &str, sel: &CompSel, face: usize) -> Option<Vec<usize>> {
    face_loop_kernel(s, id, sel, face).or_else(|| old::loop_through(s, id, sel, face))
}

/// Add the face loop through `face` and a selected face (Shift+double-click a face next to a
/// selected one; non-adjacent faces select the partial loop between them). Returns false when
/// there is no selected face on the same loop.
pub fn add_face_loop(s: &mut Scene, id: &str, face: usize) -> bool {
    if s.node(id).and_then(|n| n.mesh()).is_none() {
        return false;
    }
    let sel = s.comp_sel(id);
    let Some(lp) = loop_through(s, id, &sel, face) else { return false };
    let mut out = sel;
    out.f.extend(lp);
    s.comp.insert(id.to_string(), out);
    s.comp_mode = Some(CompMode::Face);
    s.rev += 1;
    true
}

/// Remove the face loop through `face` and a selected face (Ctrl+double-click a face next to a
/// selected one; non-adjacent faces remove the partial loop between them). Returns false when
/// there is no selected face on the same loop.
pub fn remove_face_loop(s: &mut Scene, id: &str, face: usize) -> bool {
    if s.node(id).and_then(|n| n.mesh()).is_none() {
        return false;
    }
    let sel = s.comp_sel(id);
    let Some(lp) = loop_through(s, id, &sel, face) else { return false };
    let mut out = sel;
    for f in lp {
        out.f.remove(&f);
    }
    s.comp.insert(id.to_string(), out);
    s.comp_mode = Some(CompMode::Face);
    s.rev += 1;
    true
}

/// Extend selected edges to full loops (`ring` = edge rings).
pub fn loops(s: &mut Scene, ring: bool) {
    for id in s.hilite() {
        if let Some(out) = loops_kernel(s, &id, ring).or_else(|| old::loops_one(s, &id, ring)) {
            s.comp.insert(id, out);
        }
    }
    s.comp_mode = Some(CompMode::Edge);
    s.rev += 1;
}

/// Select border edges of the hilited meshes. PolyMesh code: the kernel scan (`ops::border_edges`)
/// measured no faster than the cached `topo()` and costs a view build after an edit.
pub fn border(s: &mut Scene) {
    for id in s.hilite() {
        if let Some(out) = old::border_one(s, &id) {
            s.comp.insert(id, out);
        }
    }
    s.comp_mode = Some(CompMode::Edge);
    s.rev += 1;
}

/// Select all / invert components of the current mode. PolyMesh code for edges too: copying the cached
/// `topo().edges` beat walking the kernel's edges.
pub fn all_components(s: &mut Scene, invert: bool) {
    let Some(mode) = s.comp_mode else { return };
    for id in s.hilite() {
        let c = s.comp_sel(&id);
        if let Some(len) = s.node(&id).and_then(|n| n.curve()).map(|c| c.cvs.len()) {
            // curves only have CVs; `e[*]` / `f[*]` in the JS would be empty too
            if mode == CompMode::Vertex {
                let mut out = c.clone();
                out.v = (0..len as u32).filter(|v| !invert || !c.v.contains(v)).collect();
                s.comp.insert(id, out);
            }
            continue;
        }
        let Some((nv, nf)) = s.node(&id).and_then(|n| n.mesh()).map(|m| (m.mesh.v.len(), m.mesh.f.len())) else { continue };
        let mut out = c.clone();
        match mode {
            CompMode::Vertex => out.v = (0..nv as u32).filter(|v| !invert || !c.v.contains(v)).collect(),
            CompMode::Face => out.f = (0..nf).filter(|f| !invert || !c.f.contains(f)).collect(),
            CompMode::Edge => out.e = old::all_edges(s, &id, &c, invert),
        }
        s.comp.insert(id, out);
    }
    s.rev += 1;
}

/// The PolyMesh/`Topo` implementations the kernel path replaced: the fallback for inputs the kernel
/// cannot represent one to one (see the module docs), and the reference for the equivalence tests.
/// The scene-level functions here behave exactly like the ones above did before the switch.
#[doc(hidden)]
pub mod old {
    use super::*;

    fn mesh_of(s: &Scene, id: &str) -> Option<Arc<PolyMesh>> {
        s.node(id).and_then(|n| n.mesh()).map(|m| Arc::clone(&m.mesh))
    }

    pub(super) fn convert_one(s: &Scene, id: &str, from: Option<CompMode>, to: CompMode) -> Option<CompSel> {
        let pm = mesh_of(s, id)?;
        let c = s.comp_sel(id);
        let mut out = c.clone();
        match to {
            CompMode::Vertex => {
                out.v = match from {
                    Some(CompMode::Edge) => c.e.iter().flat_map(|&(a, b)| [a, b]).collect(),
                    Some(CompMode::Face) => c.f.iter().flat_map(|&f| pm.f.get(f).into_iter().flatten().copied()).collect(),
                    _ => c.v.clone(),
                };
            }
            CompMode::Edge => {
                out.e = match from {
                    Some(CompMode::Face) => {
                        let mut e = BTreeSet::new();
                        for &f in &c.f {
                            let Some(face) = pm.f.get(f) else { continue };
                            for i in 0..face.len() {
                                e.insert(epair(face[i], face[(i + 1) % face.len()]));
                            }
                        }
                        e
                    }
                    Some(CompMode::Vertex) => {
                        let topo = pm.topo();
                        let mut e = BTreeSet::new();
                        for &(a, b) in &topo.edges {
                            if c.v.contains(&a) && c.v.contains(&b) {
                                e.insert((a, b));
                            }
                        }
                        // JS `convertComp`: vertices with no complete edge select their incident edges
                        if e.is_empty() {
                            for &(a, b) in &topo.edges {
                                if c.v.contains(&a) || c.v.contains(&b) {
                                    e.insert((a, b));
                                }
                            }
                        }
                        e
                    }
                    _ => c.e.clone(),
                };
            }
            CompMode::Face => {
                out.f = match from {
                    Some(CompMode::Edge) => {
                        let mut f = BTreeSet::new();
                        for (fi, face) in pm.f.iter().enumerate() {
                            if (0..face.len()).any(|i| c.e.contains(&epair(face[i], face[(i + 1) % face.len()]))) {
                                f.insert(fi);
                            }
                        }
                        f
                    }
                    Some(CompMode::Vertex) => {
                        let mut f = BTreeSet::new();
                        for (fi, face) in pm.f.iter().enumerate() {
                            if face.iter().all(|v| c.v.contains(v)) {
                                f.insert(fi);
                            }
                        }
                        // JS fallback: a lone vertex selects the faces it belongs to
                        if f.is_empty() {
                            for (fi, face) in pm.f.iter().enumerate() {
                                if face.iter().any(|v| c.v.contains(v)) {
                                    f.insert(fi);
                                }
                            }
                        }
                        f
                    }
                    _ => c.f.clone(),
                };
            }
        }
        Some(out)
    }

    pub(super) fn grow_one(s: &Scene, id: &str, mode: CompMode, shrink: bool) -> Option<CompSel> {
        let pm = mesh_of(s, id)?;
        let topo = pm.topo();
        let c = s.comp_sel(id);
        let mut out = c.clone();
        match mode {
            CompMode::Vertex => {
                if shrink {
                    // keep vertices whose neighbours are all selected
                    out.v = c.v.iter().copied().filter(|&v| topo.vert_edges[v as usize].iter().all(|&e| {
                        let (a, b) = topo.edges[e];
                        c.v.contains(&a) && c.v.contains(&b)
                    })).collect();
                } else {
                    for &v in &c.v {
                        for &f in &topo.vert_faces[v as usize] {
                            out.v.extend(pm.f[f].iter().copied());
                        }
                    }
                }
            }
            CompMode::Face => {
                if shrink {
                    out.f = c.f.iter().copied().filter(|&f| pm.f[f].iter().all(|v| topo.vert_faces[*v as usize].iter().all(|g| c.f.contains(g)))).collect();
                } else {
                    for &f in &c.f {
                        for v in &pm.f[f] {
                            out.f.extend(topo.vert_faces[*v as usize].iter().copied());
                        }
                    }
                }
            }
            CompMode::Edge => {
                if shrink {
                    out.e = c.e.iter().copied().filter(|&(a, b)| [a, b].iter().all(|v| topo.vert_edges[*v as usize].iter().all(|e| c.e.contains(&topo.edges[*e])))).collect();
                } else {
                    for &(a, b) in &c.e {
                        for v in [a, b] {
                            out.e.extend(topo.vert_edges[v as usize].iter().map(|&e| topo.edges[e]));
                        }
                    }
                }
            }
        }
        Some(out)
    }

    pub(super) fn loops_one(s: &Scene, id: &str, ring: bool) -> Option<CompSel> {
        let pm = mesh_of(s, id)?;
        let topo = pm.topo();
        let c = s.comp_sel(id);
        let mut out = c.clone();
        for &(a, b) in &c.e {
            if ring {
                out.e.extend(edge_ring(&pm, &topo, a, b).into_iter().map(|(x, y)| epair(x, y)));
            } else {
                out.e.extend(edge_loop(&pm, &topo, a, b));
            }
        }
        Some(out)
    }

    pub(super) fn border_one(s: &Scene, id: &str) -> Option<CompSel> {
        let topo = mesh_of(s, id)?.topo();
        let e: BTreeSet<(u32, u32)> = topo.edges.iter().enumerate().filter(|(i, _)| topo.edge_faces[*i].len() == 1).map(|(_, e)| *e).collect();
        let mut out = s.comp_sel(id);
        out.e = e;
        Some(out)
    }

    pub(super) fn all_edges(s: &Scene, id: &str, c: &CompSel, invert: bool) -> BTreeSet<(u32, u32)> {
        mesh_of(s, id).map(|pm| pm.topo().edges.iter().copied().filter(|e| !invert || !c.e.contains(e)).collect()).unwrap_or_default()
    }

    /// The face loop through `face` and a selected face, PolyMesh code only.
    pub(super) fn loop_through(s: &Scene, id: &str, sel: &CompSel, face: usize) -> Option<Vec<usize>> {
        let pm = mesh_of(s, id)?;
        selected_loop(&pm, &pm.topo(), sel, face)
    }

    /// [`super::convert`] on the PolyMesh path only.
    pub fn convert(s: &mut Scene, to: CompMode) {
        let from = s.comp_mode;
        for id in s.hilite() {
            if let Some(out) = convert_one(s, &id, from, to) {
                s.comp.insert(id, out);
            }
        }
        s.comp_mode = Some(to);
        s.rev += 1;
    }

    /// [`super::grow`] on the PolyMesh path only.
    pub fn grow(s: &mut Scene, shrink: bool) {
        let Some(mode) = s.comp_mode else { return };
        for id in s.hilite() {
            if let Some(out) = grow_one(s, &id, mode, shrink) {
                s.comp.insert(id, out);
            }
        }
        s.rev += 1;
    }

    /// [`super::add_face_loop`] on the PolyMesh path only.
    pub fn add_face_loop(s: &mut Scene, id: &str, face: usize) -> bool {
        let Some(sel) = mesh_of(s, id).map(|_| s.comp_sel(id)) else { return false };
        let Some(lp) = loop_through(s, id, &sel, face) else { return false };
        let mut out = sel;
        out.f.extend(lp);
        s.comp.insert(id.to_string(), out);
        s.comp_mode = Some(CompMode::Face);
        s.rev += 1;
        true
    }

    /// [`super::remove_face_loop`] on the PolyMesh path only.
    pub fn remove_face_loop(s: &mut Scene, id: &str, face: usize) -> bool {
        let Some(sel) = mesh_of(s, id).map(|_| s.comp_sel(id)) else { return false };
        let Some(lp) = loop_through(s, id, &sel, face) else { return false };
        let mut out = sel;
        for f in lp {
            out.f.remove(&f);
        }
        s.comp.insert(id.to_string(), out);
        s.comp_mode = Some(CompMode::Face);
        s.rev += 1;
        true
    }

    /// [`super::loops`] on the PolyMesh path only.
    pub fn loops(s: &mut Scene, ring: bool) {
        for id in s.hilite() {
            if let Some(out) = loops_one(s, &id, ring) {
                s.comp.insert(id, out);
            }
        }
        s.comp_mode = Some(CompMode::Edge);
        s.rev += 1;
    }

    /// [`super::border`] on the PolyMesh path only.
    pub fn border(s: &mut Scene) {
        for id in s.hilite() {
            if let Some(out) = border_one(s, &id) {
                s.comp.insert(id, out);
            }
        }
        s.comp_mode = Some(CompMode::Edge);
        s.rev += 1;
    }

    /// [`super::all_components`] on the PolyMesh path only.
    pub fn all_components(s: &mut Scene, invert: bool) {
        let Some(mode) = s.comp_mode else { return };
        for id in s.hilite() {
            let c = s.comp_sel(&id);
            if let Some(len) = s.node(&id).and_then(|n| n.curve()).map(|c| c.cvs.len()) {
                if mode == CompMode::Vertex {
                    let mut out = c.clone();
                    out.v = (0..len as u32).filter(|v| !invert || !c.v.contains(v)).collect();
                    s.comp.insert(id, out);
                }
                continue;
            }
            let Some(pm) = mesh_of(s, &id) else { continue };
            let mut out = c.clone();
            match mode {
                CompMode::Vertex => out.v = (0..pm.v.len() as u32).filter(|v| !invert || !c.v.contains(v)).collect(),
                CompMode::Face => out.f = (0..pm.f.len()).filter(|f| !invert || !c.f.contains(f)).collect(),
                CompMode::Edge => out.e = all_edges(s, &id, &c, invert),
            }
            s.comp.insert(id, out);
        }
        s.rev += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Params;
    use crate::scene::CompSel;

    #[test]
    fn loop_and_convert() {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Edge));
        let e = s.node(&id).unwrap().mesh().unwrap().mesh.topo().edges[0];
        s.comp.insert(id.clone(), CompSel { e: [e].into_iter().collect(), ..Default::default() });
        loops(&mut s, true);
        assert_eq!(s.comp_sel(&id).e.len(), 4);
        convert(&mut s, CompMode::Vertex);
        assert_eq!(s.comp_sel(&id).v.len(), 8);
        convert(&mut s, CompMode::Face);
        assert_eq!(s.comp_sel(&id).f.len(), 6);
        grow(&mut s, true);
        assert_eq!(s.comp_sel(&id).f.len(), 6);
    }

    #[test]
    fn component_modes_keep_separate_selections() {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Face));
        s.comp.insert(id.clone(), CompSel { f: [0].into_iter().collect(), ..Default::default() });
        // switching to edges loads the edge set (empty); the face set stays stored
        s.set_comp_mode(Some(CompMode::Edge));
        assert!(s.comp_sel(&id).e.is_empty());
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![0]);
        assert!(s.comp_verts(&id).is_empty());
        // selecting an edge preserves the face set
        let e = s.node(&id).unwrap().mesh().unwrap().mesh.topo().edges[0];
        let mut st = s.comp_sel(&id);
        st.e.insert(e);
        s.comp.insert(id.clone(), st);
        s.set_comp_mode(Some(CompMode::Face));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![0]);
        assert_eq!(s.comp_sel(&id).e.len(), 1);
        // explicit Convert Selection updates only the target mode
        convert(&mut s, CompMode::Edge);
        assert_eq!(s.comp_mode, Some(CompMode::Edge));
        assert!(!s.comp_sel(&id).e.is_empty());
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![0]);
        // object mode preserves all three sets
        s.set_comp_mode(None);
        assert!(s.comp_mode.is_none());
        assert!(!s.comp_sel(&id).f.is_empty());
        assert!(!s.comp_sel(&id).e.is_empty());
    }

    #[test]
    fn clearing_the_active_mode_keeps_the_other_modes() {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        let e = s.node(&id).unwrap().mesh().unwrap().mesh.topo().edges[0];
        s.comp.insert(id.clone(), CompSel { v: [0, 1].into_iter().collect(), e: [e].into_iter().collect(), f: [0].into_iter().collect() });
        s.set_comp_mode(Some(CompMode::Vertex));
        s.clear_active_comp(&id);
        assert!(s.comp_sel(&id).v.is_empty());
        assert_eq!(s.comp_sel(&id).e.len(), 1);
        assert_eq!(s.comp_sel(&id).f.len(), 1);
    }

    #[test]
    fn select_all_preserves_other_component_modes() {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Face));
        s.comp.insert(id.clone(), CompSel { f: [0].into_iter().collect(), ..Default::default() });
        s.set_comp_mode(Some(CompMode::Edge));
        all_components(&mut s, false);
        let edges = s.node(&id).unwrap().mesh().unwrap().mesh.topo().edges.len();
        assert_eq!(s.comp_sel(&id).e.len(), edges);
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn ctrl_face_loop_removes_the_loop() {
        let mut s = Scene::new();
        let mut p = Params::new();
        p.insert("subdivisionsWidth".into(), serde_json::json!(4));
        p.insert("subdivisionsHeight".into(), serde_json::json!(4));
        let id = s.create_mesh("polyPlane", &p, None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Face));
        // 5 and 9 are on different loops; Ctrl+double-click 6 removes the row 4..8
        s.comp.insert(id.clone(), CompSel { f: [5, 9].into_iter().collect(), ..Default::default() });
        assert!(remove_face_loop(&mut s, &id, 6));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![9]);
        // no selected face on 6's loop: nothing to remove
        s.comp.insert(id.clone(), CompSel { f: [9].into_iter().collect(), ..Default::default() });
        assert!(!remove_face_loop(&mut s, &id, 6));
        // only the clicked face selected is not an anchor either
        s.comp.insert(id.clone(), CompSel { f: [6].into_iter().collect(), ..Default::default() });
        assert!(!remove_face_loop(&mut s, &id, 6));
    }

    #[test]
    fn face_loop_from_two_neighbours() {
        let mut s = Scene::new();
        // a 4x4 plane: a face loop is one row of four faces
        let mut p = Params::new();
        p.insert("subdivisionsWidth".into(), serde_json::json!(4));
        p.insert("subdivisionsHeight".into(), serde_json::json!(4));
        let id = s.create_mesh("polyPlane", &p, None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Face));
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 16);
        s.comp.insert(id.clone(), CompSel { f: [5].into_iter().collect(), ..Default::default() });
        // 6 is beside 5: the row 4..8
        assert!(add_face_loop(&mut s, &id, 6));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![4, 5, 6, 7]);
        // 9 is above 5: adds the column 1, 5, 9, 13
        s.comp.insert(id.clone(), CompSel { f: [5].into_iter().collect(), ..Default::default() });
        assert!(add_face_loop(&mut s, &id, 9));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![1, 5, 9, 13]);
        // non-adjacent faces select the partial loop between them: 4 -> 6 is 4, 5, 6
        s.comp.insert(id.clone(), CompSel { f: [4].into_iter().collect(), ..Default::default() });
        assert!(add_face_loop(&mut s, &id, 6));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![4, 5, 6]);
        // perpendicular partial loop: 1 -> 13 is 1, 5, 9, 13
        s.comp.insert(id.clone(), CompSel { f: [1].into_iter().collect(), ..Default::default() });
        assert!(add_face_loop(&mut s, &id, 13));
        assert_eq!(s.comp_sel(&id).f.iter().copied().collect::<Vec<_>>(), vec![1, 5, 9, 13]);
        // not a neighbour: nothing
        s.comp.insert(id.clone(), CompSel { f: [0].into_iter().collect(), ..Default::default() });
        assert!(!add_face_loop(&mut s, &id, 15));
        // a cube: the four faces around
        let cube = s.create_mesh("polyCube", &Params::new(), None);
        let pm = s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let topo = pm.topo();
        let (f0, f1) = (0..6).flat_map(|a| (0..6).map(move |b| (a, b))).find(|&(a, b)| a != b && face_loop(&pm, &topo, a, b).is_some()).unwrap();
        assert_eq!(face_loop(&pm, &topo, f0, f1).unwrap().len(), 4);
    }

    /// A 4x4 plane (16 faces, 25 vertices) selected as a mesh and hilited.
    fn plane() -> (Scene, String) {
        let mut s = Scene::new();
        let mut p = Params::new();
        p.insert("subdivisionsWidth".into(), serde_json::json!(4));
        p.insert("subdivisionsHeight".into(), serde_json::json!(4));
        let id = s.create_mesh("polyPlane", &p, None);
        s.select(std::slice::from_ref(&id), crate::scene::SelMode::Replace);
        s.set_hilite(std::slice::from_ref(&id));
        (s, id)
    }

    /// With selections the kernel can hold, no entry point builds the PolyMesh `topo()`, and the
    /// kernel view is built once and then served from the cache.
    #[test]
    fn kernel_path_skips_topo() {
        let (mut s, id) = plane();
        let pm = Arc::clone(&s.node(&id).unwrap().mesh().unwrap().mesh);
        let e = s.edge_names(&id).unwrap().at(5).unwrap();
        pm.invalidate_topo_cache();
        let all = CompSel { v: [1, 2].into(), e: [e].into(), f: [5].into() };
        for mode in [CompMode::Vertex, CompMode::Edge, CompMode::Face] {
            for b in [false, true] {
                s.set_comp_mode(Some(mode));
                s.comp.insert(id.clone(), all.clone());
                grow(&mut s, b);
                s.comp.insert(id.clone(), all.clone());
                for to in [CompMode::Vertex, CompMode::Edge, CompMode::Face] {
                    // vertex sets here have an edge / face of their own, so no incident fallback
                    s.comp_mode = Some(mode);
                    s.comp.insert(id.clone(), all.clone());
                    convert(&mut s, to);
                }
                s.comp.insert(id.clone(), all.clone());
                loops(&mut s, b);
                s.comp.insert(id.clone(), CompSel { f: [5].into(), ..Default::default() });
                assert!(add_face_loop(&mut s, &id, 6));
                s.comp.insert(id.clone(), CompSel { f: [5, 6, 7, 4].into(), ..Default::default() });
                assert!(remove_face_loop(&mut s, &id, 6));
            }
        }
        assert!(Arc::ptr_eq(&pm, &s.node(&id).unwrap().mesh().unwrap().mesh));
        assert!(!pm.has_topo_cache(), "a selection query built topo()");
        // border and select-all run on the PolyMesh code
        border(&mut s);
        assert!(!s.comp_sel(&id).e.is_empty());
        all_components(&mut s, true);
        assert!(pm.has_topo_cache());
        let (hits, builds) = s.kernel_stats();
        assert_eq!(builds, 1, "one view for all the calls");
        assert!(hits > 20, "{hits}");
    }

    /// Inputs the kernel cannot hold take the old path and give the old result.
    #[test]
    fn falls_back_on_foreign_components() {
        let (mut s, id) = plane();
        s.set_comp_mode(Some(CompMode::Edge));
        // (0, 6) is a diagonal, (3, 1) is unordered, 99 is past the end
        let c = CompSel { v: [99].into(), e: [(0, 1), (0, 6), (3, 1)].into(), f: [99].into() };
        let m = s.kernel_mesh_exact(&id).unwrap();
        assert!(to_sel(&m, &c, [false, true, false]).is_none());
        assert!(to_sel(&m, &CompSel { v: [99].into(), ..Default::default() }, [true, false, false]).is_none());
        assert!(to_sel(&m, &CompSel { f: [99].into(), ..Default::default() }, [false, false, true]).is_none());
        let (mut t, tid) = plane();
        t.set_comp_mode(Some(CompMode::Edge));
        s.comp.insert(id.clone(), c.clone());
        t.comp.insert(tid.clone(), c);
        let pm = Arc::clone(&s.node(&id).unwrap().mesh().unwrap().mesh);
        pm.invalidate_topo_cache();
        loops(&mut s, false);
        old::loops(&mut t, false);
        assert_eq!(s.comp_sel(&id), t.comp_sel(&tid));
        assert!(pm.has_topo_cache(), "the stale-selection path runs the PolyMesh code");
    }

    /// The parts of 3.0's Convert Selection the kernel ports lack stay on the PolyMesh code: the
    /// active mode converts only itself, the other modes' sets are kept, and a vertex set with no
    /// complete edge or face selects the incident edges or faces.
    #[test]
    fn convert_keeps_the_3_0_behaviour() {
        let (mut s, id) = plane();
        let pm = Arc::clone(&s.node(&id).unwrap().mesh().unwrap().mesh);
        // a lone vertex (12 is the middle of the 5x5 grid): no complete edge or face
        s.set_comp_mode(Some(CompMode::Vertex));
        s.comp.insert(id.clone(), CompSel { v: [12].into(), f: [3].into(), ..Default::default() });
        let (mut t, tid) = plane();
        t.set_comp_mode(Some(CompMode::Vertex));
        t.comp.insert(tid.clone(), s.comp_sel(&id));
        pm.invalidate_topo_cache();
        convert(&mut s, CompMode::Edge);
        old::convert(&mut t, CompMode::Edge);
        assert_eq!(s.comp_sel(&id), t.comp_sel(&tid));
        assert_eq!(s.comp_sel(&id).e.len(), 4, "the four incident edges");
        assert_eq!(s.comp_sel(&id).f, [3].into(), "the face set of another mode is left alone");
        assert!(pm.has_topo_cache(), "the incident-edge fallback runs the PolyMesh code");
        s.set_comp_mode(Some(CompMode::Vertex));
        s.comp.insert(id.clone(), CompSel { v: [12].into(), ..Default::default() });
        convert(&mut s, CompMode::Face);
        assert_eq!(s.comp_sel(&id).f.len(), 4, "the four faces around the vertex");
        // converting to the active mode changes nothing and an unset mode converts nothing
        let before = s.comp_sel(&id);
        convert(&mut s, CompMode::Face);
        assert_eq!(s.comp_sel(&id), before);
        s.comp_mode = None;
        convert(&mut s, CompMode::Vertex);
        assert_eq!(s.comp_sel(&id).v, before.v);
        // with a complete edge the kernel answers and gives the same set as the old code
        let (a, b) = s.edge_names(&id).unwrap().at(0).unwrap();
        for (x, tt) in [(&mut s, &id), (&mut t, &tid)] {
            x.set_comp_mode(Some(CompMode::Vertex));
            x.comp.insert(tt.clone(), CompSel { v: [a, b].into(), ..Default::default() });
        }
        convert(&mut s, CompMode::Edge);
        old::convert(&mut t, CompMode::Edge);
        assert_eq!(s.comp_sel(&id), t.comp_sel(&tid));
        assert_eq!(s.comp_sel(&id).e.len(), 1);
    }

    /// Convert uses the kernel view only when it is cached (or for Vertex to Edge, whose old code
    /// needs the topology anyway): a cold Face to Vertex builds nothing.
    #[test]
    fn convert_does_not_build_a_view_for_cheap_cases() {
        let (mut s, id) = plane();
        s.set_comp_mode(Some(CompMode::Face));
        s.comp.insert(id.clone(), CompSel { f: [5].into(), ..Default::default() });
        convert(&mut s, CompMode::Vertex);
        assert_eq!(s.comp_sel(&id).v.len(), 4);
        s.set_comp_mode(Some(CompMode::Face));
        convert(&mut s, CompMode::Edge);
        s.set_comp_mode(Some(CompMode::Edge));
        convert(&mut s, CompMode::Face);
        assert_eq!(s.kernel_stats(), (0, 0), "cold: PolyMesh code, no view built");
        // Vertex to Edge builds the view (its old code needs topo() anyway), then the others use it
        s.set_comp_mode(Some(CompMode::Vertex));
        convert(&mut s, CompMode::Edge);
        assert_eq!(s.kernel_stats().1, 1);
        s.set_comp_mode(Some(CompMode::Face));
        convert(&mut s, CompMode::Vertex);
        let (hits, builds) = s.kernel_stats();
        assert_eq!(builds, 1);
        assert!(hits >= 1, "warm: the cached view is used");
    }

    /// Curves are not touched by the kernel path: `all_components` still selects their CVs.
    #[test]
    fn all_components_still_handles_curves() {
        let mut s = Scene::new();
        let c = s.create_curve(crate::curves::Curve::new(vec![glam::DVec3::ZERO, glam::DVec3::X, glam::DVec3::new(2.0, 1.0, 0.0), glam::DVec3::new(3.0, 0.0, 0.0)], 3, "open", "cv"), "curve1");
        s.select(std::slice::from_ref(&c), crate::scene::SelMode::Replace);
        s.set_hilite(std::slice::from_ref(&c));
        s.set_comp_mode(Some(CompMode::Vertex));
        all_components(&mut s, false);
        assert_eq!(s.comp_sel(&c).v.len(), 4);
        assert_eq!(s.kernel_stats(), (0, 0));
    }

    /// A selection op after an edit builds one new view; the one after that is warm. After undo
    /// the restored mesh is rebuilt once, and the results always match the PolyMesh code.
    #[test]
    fn kernel_view_follows_edits_and_undo() {
        let (mut s, id) = plane();
        s.set_comp_mode(Some(CompMode::Face));
        let run = |s: &mut Scene| {
            s.comp.insert(id.clone(), CompSel { f: [5].into(), ..Default::default() });
            grow(s, false);
            let got = s.comp_sel(&id);
            s.comp.insert(id.clone(), CompSel { f: [5].into(), ..Default::default() });
            old::grow(s, false);
            assert_eq!(got, s.comp_sel(&id));
            got.f.len()
        };
        assert_eq!(run(&mut s), 9);
        assert_eq!(run(&mut s), 9);
        assert_eq!(s.kernel_stats().1, 1);
        // an edit that changes the mesh: new rev, new view, new answer
        s.checkpoint("edit");
        let r = s.resolve("polyPlane1").unwrap();
        s.set_attr(&r, "subdivisionsWidth", serde_json::json!(2));
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 8);
        assert_eq!(run(&mut s), 6);
        assert_eq!(s.kernel_stats().1, 2);
        assert_eq!(run(&mut s), 6);
        assert_eq!(s.kernel_stats().1, 2);
        // undo restores the 16-face plane under a fresh rev
        s.undo().unwrap();
        s.set_hilite(std::slice::from_ref(&id));
        s.set_comp_mode(Some(CompMode::Face));
        assert_eq!(run(&mut s), 9);
        assert_eq!(s.kernel_stats().1, 3);
        s.redo().unwrap();
        s.set_hilite(std::slice::from_ref(&id));
        s.set_comp_mode(Some(CompMode::Face));
        assert_eq!(run(&mut s), 6);
        assert_eq!(s.kernel_stats().1, 4);
    }
}
