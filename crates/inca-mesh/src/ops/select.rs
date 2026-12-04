//! Selection queries: edge loops and rings, face loops, grow/shrink, border, component conversion.
//! Ports of `inca_core::mesh::{edge_loop, edge_ring}` and `inca_core::selection`, walking the one-ring
//! and half-edge cycles instead of `Topo` adjacency lists.

use super::face_ok;
use crate::{BitSet, EdgeId, FaceId, HalfEdgeId, Mesh, Selection, VertId};

fn vert_ok(m: &Mesh, v: VertId) -> bool {
    v.idx() < m.vert_capacity() && !m.is_vert_dead(v)
}
fn edge_ok(m: &Mesh, e: EdgeId) -> bool {
    e.idx() < m.edge_capacity() && !m.is_edge_dead(e)
}

/// Edges at `v` in `EdgeId` order with a self-loop listed twice: the order and multiplicity of
/// `Topo::vert_edges[v]` when `EdgeId` is the `topo()` edge index (as right after `to_kernel`).
fn vert_edges(m: &Mesh, v: VertId) -> Vec<EdgeId> {
    let mut es: Vec<EdgeId> = m.outgoing_all(v).into_iter().map(|h| m.edge(h)).collect();
    es.sort_unstable();
    es.dedup();
    let loops: Vec<EdgeId> = es.iter().copied().filter(|&e| m.edge_verts(e).0 == m.edge_verts(e).1).collect();
    if !loops.is_empty() {
        es.extend(loops);
        es.sort_unstable();
    }
    es
}

/// The end of `e` that is not `c` (`c` itself for a self-loop), as `Topo` code computes it from the
/// ordered pair.
fn other(m: &Mesh, e: EdgeId, c: VertId) -> VertId {
    let (x, y) = m.edge_pair(e);
    if x == c {
        y
    } else {
        x
    }
}

fn sized(b: &BitSet, len: usize) -> BitSet {
    let mut o = b.clone();
    o.resize(len);
    o
}

/// Edge loop through the edge `a`-`b`: walks on through vertices with four edges, taking the edge that
/// shares no face with the current one, first from `b` onwards, then from `a`. Starting on a border edge
/// (one face) it follows the border instead and stops where it branches. Port of
/// `inca_core::mesh::edge_loop`, same order. Empty if `a`-`b` is not an edge (the old function returns
/// the pair itself then).
pub fn edge_loop(m: &Mesh, a: VertId, b: VertId) -> Vec<EdgeId> {
    let e0 = m.find_edge(a, b);
    if !e0.is_valid() {
        return vec![];
    }
    let mut out = vec![e0];
    let mut seen = BitSet::new(m.edge_capacity());
    seen.insert(e0.idx());
    if m.edge_face_count(e0) == 1 {
        for (from, to) in [(a, b), (b, a)] {
            let (mut p, mut c) = (from, to);
            loop {
                let mut borders = vert_edges(m, c).into_iter().filter(|&e| m.edge_face_count(e) == 1).map(|e| (e, other(m, e, c))).filter(|&(_, n)| n != p);
                // stop where the border branches (two openings touching) or ends
                let (Some((e, n)), None) = (borders.next(), borders.next()) else { break };
                if seen.get(e.idx()) {
                    break;
                }
                seen.insert(e.idx());
                out.push(e);
                p = c;
                c = n;
            }
        }
        return out;
    }
    // walk from `b` (coming from `a`), then from `a`; the current edge is the last one taken
    for start in [b, a] {
        let (mut c, mut ce) = (start, e0);
        loop {
            let ve = vert_edges(m, c);
            if ve.len() != 4 {
                break;
            }
            let cf: Vec<FaceId> = m.edge_faces(ce).collect();
            // the next edge shares no face with the current one; the last such edge wins
            let mut nxt = None;
            for &e in &ve {
                if e != ce && m.edge_faces(e).all(|f| !cf.contains(&f)) {
                    nxt = Some(e);
                }
            }
            let Some(e) = nxt else { break };
            if seen.get(e.idx()) {
                break;
            }
            seen.insert(e.idx());
            out.push(e);
            c = other(m, e, c);
            ce = e;
        }
    }
    out
}

/// Edge ring through `a`-`b`: across quads to the opposite edge, on both sides (the first two faces of
/// the edge). Directed pairs, all oriented like `(a, b)`, in ring order. Port of
/// `inca_core::mesh::edge_ring`, same result, including the quirks for quads that repeat a vertex
/// (corner positions are first occurrences, so a step can name a vertex pair that is not an edge).
/// `[(a, b)]` if `a`-`b` is not an edge.
pub fn edge_ring(m: &Mesh, a: VertId, b: VertId) -> Vec<(VertId, VertId)> {
    let e0 = m.find_edge(a, b);
    if !e0.is_valid() {
        return vec![(a, b)];
    }
    let key = |x: VertId, y: VertId| if x <= y { (x, y) } else { (y, x) };
    let mut seen_e = BitSet::new(m.edge_capacity());
    seen_e.insert(e0.idx());
    // pairs that are not edges (only from quads that repeat a vertex)
    let mut seen_other: Vec<(VertId, VertId)> = vec![];
    let starts: Vec<FaceId> = m.edge_faces(e0).take(2).collect();
    let mut sides: Vec<Vec<(VertId, VertId)>> = vec![];
    for start in starts {
        let mut cur = (a, b);
        let mut f = start;
        let mut side = vec![];
        loop {
            let mut hs = [HalfEdgeId::INVALID; 4];
            let mut k = 0;
            for h in m.face_corners(f) {
                if k == 4 {
                    k = 5;
                    break;
                }
                hs[k] = h;
                k += 1;
            }
            if k != 4 {
                break;
            }
            let q = hs.map(|h| m.tail(h));
            let (Some(i), Some(j)) = (q.iter().position(|&x| x == cur.0), q.iter().position(|&x| x == cur.1)) else { break };
            let along = (i + 1) % 4 == j;
            let (oa, ob) = if along { (q[(i + 3) % 4], q[(j + 1) % 4]) } else { (q[(i + 1) % 4], q[(j + 3) % 4]) };
            let distinct = q[0] != q[1] && q[0] != q[2] && q[0] != q[3] && q[1] != q[2] && q[1] != q[3] && q[2] != q[3];
            // with four distinct corners the opposite pair is the corner two steps on
            let oe = if distinct { m.edge(hs[if along { (i + 2) % 4 } else { (i + 1) % 4 }]) } else { m.find_edge(oa, ob) };
            if oe.is_valid() {
                if seen_e.get(oe.idx()) {
                    break;
                }
                seen_e.insert(oe.idx());
            } else {
                if seen_other.contains(&key(oa, ob)) {
                    break;
                }
                seen_other.push(key(oa, ob));
            }
            side.push((oa, ob));
            if !oe.is_valid() {
                break;
            }
            match m.edge_faces(oe).find(|&g| g != f) {
                Some(g) => {
                    f = g;
                    cur = (oa, ob);
                }
                None => break,
            }
        }
        sides.push(side);
    }
    let mut ring = vec![];
    if let Some(s) = sides.get(1) {
        ring.extend(s.iter().rev().copied());
    }
    ring.push((a, b));
    if let Some(s) = sides.first() {
        ring.extend(s.iter().copied());
    }
    ring
}

/// The face loop through two neighbouring faces: `fa`, `fb` and the quads along the edge ring that
/// crosses their shared edge (the first edge of `fa`, in corner order, that `fb` uses), ascending.
/// `None` if they share no edge. Port of `inca_core::selection::face_loop`.
pub fn face_loop(m: &Mesh, fa: FaceId, fb: FaceId) -> Option<Vec<FaceId>> {
    if !face_ok(m, fa) {
        return None;
    }
    let h = m.face_corners(fa).find(|&h| m.edge_faces(m.edge(h)).any(|g| g == fb))?;
    let (a, b) = (m.tail(h), m.tail(m.next(h)));
    // ring pairs that are not edges cannot be a face side, so edges are enough
    let mut ring = BitSet::new(m.edge_capacity());
    for (x, y) in edge_ring(m, a, b) {
        let e = m.find_edge(x, y);
        if e.is_valid() {
            ring.insert(e.idx());
        }
    }
    let mut faces = BitSet::new(m.face_capacity());
    faces.insert(fa.idx());
    faces.insert(fb.idx());
    for e in ring.ones() {
        for f in m.edge_faces(EdgeId::new(e)) {
            if m.face_len(f) == 4 && m.face_corners(f).filter(|&c| ring.get(m.edge(c).idx())).count() >= 2 {
                faces.insert(f.idx());
            }
        }
    }
    Some(faces.ones().map(FaceId::new).collect())
}

/// The face loop through `face` and the lowest selected face (other than `face`) that has one, as
/// `inca_core::selection::add_face_loop` finds it. `None` if no selected face borders `face`.
pub fn add_face_loop(m: &Mesh, faces: &BitSet, face: FaceId) -> Option<Vec<FaceId>> {
    faces.ones().map(FaceId::new).filter(|&f| f != face).find_map(|f| face_loop(m, f, face))
}

/// Edges with exactly one face (counted per face half-edge, as `topo().edge_faces`). Port of
/// `inca_core::selection::border`.
pub fn border_edges(m: &Mesh) -> BitSet {
    let mut out = BitSet::new(m.edge_capacity());
    for e in m.edges() {
        if m.edge_face_count(e) == 1 {
            out.insert(e.idx());
        }
    }
    out
}

/// `edges` plus the loop (or with `ring`, the ring) through each of them, walked from its lower vertex.
/// Port of `inca_core::selection::loops`. Ring steps that name a vertex pair which is not an edge (only
/// on quads that repeat a vertex) are dropped; the old code adds the bare pair to the selection.
pub fn loops(m: &Mesh, edges: &BitSet, ring: bool) -> BitSet {
    let mut out = sized(edges, m.edge_capacity());
    for e in edges.ones().map(EdgeId::new).filter(|&e| edge_ok(m, e)) {
        let (a, b) = m.edge_pair(e);
        if ring {
            for (x, y) in edge_ring(m, a, b) {
                let r = m.find_edge(x, y);
                if r.is_valid() {
                    out.insert(r.idx());
                }
            }
        } else {
            for l in edge_loop(m, a, b) {
                out.insert(l.idx());
            }
        }
    }
    out
}

/// Vertices plus every vertex of every face around them.
pub fn grow_verts(m: &Mesh, verts: &BitSet) -> BitSet {
    let mut out = sized(verts, m.vert_capacity());
    for v in verts.ones().map(VertId::new).filter(|&v| vert_ok(m, v)) {
        for f in m.vert_faces(v) {
            for w in m.face_verts(f) {
                out.insert(w.idx());
            }
        }
    }
    out
}

/// Vertices whose neighbours (other ends of all their edges) are all selected.
pub fn shrink_verts(m: &Mesh, verts: &BitSet) -> BitSet {
    let mut out = BitSet::new(m.vert_capacity());
    for v in verts.ones().map(VertId::new).filter(|&v| vert_ok(m, v)) {
        if m.outgoing_all(v).into_iter().all(|h| verts.get(m.head(h).idx())) {
            out.insert(v.idx());
        }
    }
    out
}

/// Edges plus every edge at either end of them.
pub fn grow_edges(m: &Mesh, edges: &BitSet) -> BitSet {
    let mut out = sized(edges, m.edge_capacity());
    for e in edges.ones().map(EdgeId::new).filter(|&e| edge_ok(m, e)) {
        let (a, b) = m.edge_verts(e);
        for v in [a, b] {
            for h in m.outgoing_all(v) {
                out.insert(m.edge(h).idx());
            }
        }
    }
    out
}

/// Edges whose ends have only selected edges.
pub fn shrink_edges(m: &Mesh, edges: &BitSet) -> BitSet {
    let mut out = BitSet::new(m.edge_capacity());
    for e in edges.ones().map(EdgeId::new).filter(|&e| edge_ok(m, e)) {
        let (a, b) = m.edge_verts(e);
        if [a, b].into_iter().all(|v| m.outgoing_all(v).into_iter().all(|h| edges.get(m.edge(h).idx()))) {
            out.insert(e.idx());
        }
    }
    out
}

/// Faces plus every face sharing a vertex with them (a bowtie vertex joins its fans here).
pub fn grow_faces(m: &Mesh, faces: &BitSet) -> BitSet {
    let mut out = sized(faces, m.face_capacity());
    for f in faces.ones().map(FaceId::new).filter(|&f| face_ok(m, f)) {
        for v in m.face_verts(f) {
            for g in m.vert_faces(v) {
                out.insert(g.idx());
            }
        }
    }
    out
}

/// Faces all of whose vertices have only selected faces.
pub fn shrink_faces(m: &Mesh, faces: &BitSet) -> BitSet {
    let mut out = BitSet::new(m.face_capacity());
    for f in faces.ones().map(FaceId::new).filter(|&f| face_ok(m, f)) {
        if m.face_verts(f).all(|v| m.vert_faces(v).into_iter().all(|g| faces.get(g.idx()))) {
            out.insert(f.idx());
        }
    }
    out
}

/// Every vertex of the selection: selected vertices, ends of selected edges, corners of selected faces
/// (`Scene::comp_verts`, and the vertex target of `inca_core::selection::convert`).
pub fn to_verts(m: &Mesh, s: &Selection) -> BitSet {
    let mut out = BitSet::new(m.vert_capacity());
    for v in s.verts.ones().map(VertId::new).filter(|&v| vert_ok(m, v)) {
        out.insert(v.idx());
    }
    for e in s.edges.ones().map(EdgeId::new).filter(|&e| edge_ok(m, e)) {
        let (a, b) = m.edge_verts(e);
        out.insert(a.idx());
        out.insert(b.idx());
    }
    for f in s.faces.ones().map(FaceId::new).filter(|&f| face_ok(m, f)) {
        for v in m.face_verts(f) {
            out.insert(v.idx());
        }
    }
    out
}

/// Edge target of `convert`: the edges of the selected faces if any face is selected, otherwise the
/// edges with both ends in `to_verts`.
pub fn to_edges(m: &Mesh, s: &Selection) -> BitSet {
    let mut out = BitSet::new(m.edge_capacity());
    let faces: Vec<FaceId> = s.faces.ones().map(FaceId::new).filter(|&f| face_ok(m, f)).collect();
    if !faces.is_empty() {
        for f in faces {
            for h in m.face_corners(f) {
                out.insert(m.edge(h).idx());
            }
        }
    } else {
        let vs = to_verts(m, s);
        for e in m.edges() {
            let (a, b) = m.edge_verts(e);
            if vs.get(a.idx()) && vs.get(b.idx()) {
                out.insert(e.idx());
            }
        }
    }
    out
}

/// Face target of `convert`: faces whose corners are all in `to_verts` (a face with no corners always).
pub fn to_faces(m: &Mesh, s: &Selection) -> BitSet {
    let vs = to_verts(m, s);
    let mut out = BitSet::new(m.face_capacity());
    for f in m.faces() {
        if m.face_verts(f).all(|v| vs.get(v.idx())) {
            out.insert(f.idx());
        }
    }
    out
}
