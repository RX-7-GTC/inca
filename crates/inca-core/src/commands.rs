//! Maya-style commands (polyCube, move, select, setAttr, setKeyframe, ...). MEL calls these by
//! name; the GUI runs its menu actions through them too so every action echoes a command.

use crate::curves::{self, Curve};
use crate::math::*;
use crate::mel::{glob_match, Val};
use crate::params::Params;
use crate::primitives;
use crate::scene::*;
use serde_json::json;
use std::collections::BTreeSet;

/// UI-side commands (tools, viewports, windows) are delegated to the host application.
pub trait Host {
    /// Return Some to claim the command.
    fn ui(&mut self, _s: &mut Scene, _cmd: &str, _args: &[Val]) -> Option<Result<Val, String>> {
        None
    }
    /// Run Python source for MEL's `python` command, on this interpreter and scene, so the
    /// Python can call back into the same MEL. Hosts without Python return None.
    fn python(&mut self, _i: &mut crate::mel::Interp, _s: &mut Scene, _src: &str) -> Option<Result<Val, String>> {
        None
    }
}
pub struct NoHost;
impl Host for NoHost {}

/// Parsed command arguments: positional values and `-flag value...` pairs.
pub struct Args {
    pub pos: Vec<Val>,
    pub flags: Vec<(String, Vec<Val>)>,
}

impl Args {
    pub fn parse(raw: &[Val], arity: &[(&str, usize)]) -> Args {
        let is_flag = |v: &Val| matches!(v, Val::Str(s) if s.len() > 1 && s.starts_with('-') && s[1..].starts_with(|c: char| c.is_ascii_alphabetic()));
        let mut pos = vec![];
        let mut flags: Vec<(String, Vec<Val>)> = vec![];
        let mut i = 0;
        while i < raw.len() {
            if is_flag(&raw[i]) {
                let f = raw[i].str()[1..].to_string();
                let n = arity.iter().find(|(k, _)| k.split('|').any(|x| x == f)).map(|x| x.1);
                // In query mode a flag names the value to return and takes none, as in Maya:
                // `xform -q -t -ws` must not read `-ws` as the first value of `-t`.
                let query = flags.iter().any(|(k, _)| k == "q" || k == "query");
                let n = match n {
                    Some(_) if query && raw.get(i + 1).is_none_or(is_flag) => Some(0),
                    n => n,
                };
                let n = n.unwrap_or_else(|| {
                    // unknown flag: take one value unless the next item is another flag
                    match raw.get(i + 1) {
                        Some(v) if is_flag(v) => 0,
                        None => 0,
                        _ => 1,
                    }
                });
                let vals: Vec<Val> = raw[i + 1..(i + 1 + n).min(raw.len())].to_vec();
                i += 1 + n;
                flags.push((f, vals));
            } else {
                match &raw[i] {
                    Val::Array(a) => pos.extend(a.iter().cloned()),
                    v => pos.push(v.clone()),
                }
                i += 1;
            }
        }
        Args { pos, flags }
    }
    pub fn has(&self, names: &[&str]) -> bool {
        self.flags.iter().any(|(f, _)| names.contains(&f.as_str()))
    }
    /// Flag value(s); a boolean flag without a value counts as on.
    pub fn get(&self, names: &[&str]) -> Option<&Vec<Val>> {
        self.flags.iter().rev().find(|(f, _)| names.contains(&f.as_str())).map(|(_, v)| v)
    }
    pub fn f(&self, names: &[&str]) -> Option<f64> {
        self.get(names).and_then(|v| v.first()).map(|v| v.num())
    }
    pub fn s(&self, names: &[&str]) -> Option<String> {
        self.get(names).and_then(|v| v.first()).map(|v| v.str())
    }
    pub fn b(&self, names: &[&str], def: bool) -> bool {
        match self.get(names) {
            None => def,
            Some(v) if v.is_empty() => true,
            Some(v) => v[0].truthy() || matches!(&v[0], Val::Str(s) if s == "true" || s == "on"),
        }
    }
    pub fn v3(&self, names: &[&str]) -> Option<[f64; 3]> {
        let v = self.get(names)?;
        if let Some(Val::Vec3(a)) = v.first() {
            return Some(*a);
        }
        if v.len() >= 3 {
            return Some([v[0].num(), v[1].num(), v[2].num()]);
        }
        None
    }
    pub fn strings(&self) -> Vec<String> {
        self.pos.iter().filter(|v| matches!(v, Val::Str(_))).map(|v| v.str()).collect()
    }
    pub fn nums(&self) -> Vec<f64> {
        self.pos.iter().filter(|v| matches!(v, Val::Int(_) | Val::Float(_))).map(|v| v.num()).collect()
    }
}

fn strs(v: Vec<String>) -> Val {
    Val::Array(v.into_iter().map(Val::Str).collect())
}

pub const CORE_COMMANDS: &[&str] = &[
    "sphere", "cylinder", "cone", "torus", "circle", "nurbsSquare", "curve", "spaceLocator", "group", "camera", "imagePlane", "ambientLight", "directionalLight", "pointLight", "spotLight",
    "areaLight", "skyDomeLight", "shadingNode", "createNode", "container", "move", "rotate", "scale", "xform", "makeIdentity", "CenterPivot", "centerPivot", "setAttr", "getAttr", "select", "ls",
    "objExists", "nodeType", "listRelatives", "listHistory", "rename", "parent", "delete", "duplicate", "hide", "showHidden", "currentTime", "playbackOptions", "setKeyframe",
    "cutKey", "keyframe", "hyperShade", "sets", "polyEvaluate", "polyExtrudeFacet", "polyExtrudeFace", "polyExtrudeEdge", "polySmooth", "polySubdivideFacet", "polyTriangulate",
    "polyQuad", "polyNormal", "polyPoke", "polyCloseBorder", "polyMirrorFace", "polyMergeVertex", "polyDelFacet", "polyDelEdge", "polyDelVertex", "polyUnite", "polySeparate",
    "polyCBoolOp", "polyBoolOp", "polyBridgeEdge", "polySoftEdge", "polyProjection", "polySplitRing", "polyChipOff", "polyDuplicateAndConnect", "revolve", "loft", "extrude", "planarSrf",
    "rebuildCurve", "reverseCurve", "file", "undo", "redo", "connectAttr", "disconnectAttr", "listConnections", "isConnected", "warning", "error", "about", "selectMode", "selectType",
    "polyCreateFacet", "polyBevel", "polyBevel3", "nonLinear", "emitter", "fireEffect", "smokeEffect", "gravity", "drag", "turbulence", "radial", "vortex", "air", "rigidBody", "joint", "skinCluster", "parentConstraint", "pointConstraint", "orientConstraint", "scaleConstraint", "aimConstraint", "assignMaterial", "nurbsToPoly", "displaySmoothness", "toggle", "layerEditor", "createDisplayLayer", "editDisplayLayerMembers", "help", "whatIs",
    "matchTransform", "addAttr", "deleteAttr", "polyChamferVtx", "polyConnectComponents", "polyCollapseEdge", "polyCollapseFacet", "polyToCurve", "polyCleanup", "closeCurve", "openCurve",
    "distanceDimension", "instance", "connectionInfo", "python", "echo", "particle", "connectDynamic", "deleteRigidBody", "ikHandle", "insertJoint", "mirrorJoint", "cluster", "softMod", "lattice", "blendShape", "poleVectorConstraint", "setDrivenKeyframe", "pathAnimation", "removeConstraints", "deleteDeformers",
    "hikCreateSkeleton", "hikCreateCharacter", "hikCreateControlRig", "hikDeleteControlRig", "hikDeleteCharacter", "hikSetSource", "hikSetSlot", "hikBake", "hikListCharacters",
"ConvertSelectionToVertices", "ConvertSelectionToEdges", "ConvertSelectionToFaces",
];

pub fn exists(name: &str) -> bool {
    CORE_COMMANDS.contains(&name) || primitives::gen_info(name).is_some()
}

/// Objects named in the args, or the selection.
fn parse_plug(s: &Scene, t: &str) -> Result<(NodeRef, String), String> {
    let (o, at) = t.split_once('.').ok_or(format!("{t}: expected node.attribute"))?;
    let r = s.resolve(o).ok_or(format!("No object matches name: {o}"))?;
    Ok((r, alias(at).to_string()))
}

fn valid_published_name(n: &str) -> bool {
    !n.is_empty() && n != "note" && !n.contains('.')
}

fn targets(s: &Scene, a: &Args) -> Vec<Id> {
    let named: Vec<Id> = a.strings().iter().filter_map(|n| s.find(n.split('.').next().unwrap_or(n))).collect();
    if named.is_empty() {
        s.sel.clone()
    } else {
        let mut out = vec![];
        for n in named {
            if !out.contains(&n) {
                out.push(n);
            }
        }
        out
    }
}

/// Parse a component string: `pCube1.f[0:3]`, `pCube1.vtx[2]`, `pCube1.e[4]`.
pub fn parse_component(s: &Scene, txt: &str) -> Option<(Id, CompMode, Vec<usize>)> {
    let (obj, rest) = txt.split_once('.')?;
    let (kind, range) = rest.split_once('[')?;
    let range = range.trim_end_matches(']');
    let mode = match kind {
        // curve CVs use `.cv[...]` in the JS MEL parser, meshes `.vtx[...]`
        "vtx" | "v" | "cv" => CompMode::Vertex,
        "e" => CompMode::Edge,
        "f" => CompMode::Face,
        _ => return None,
    };
    let id = s.find(obj)?;
    let n = s.node(&id)?;
    let count = match n.curve() {
        // curve CVs are vertices (the JS `Sel.vertsOf`)
        Some(c) => match mode {
            CompMode::Vertex => c.cvs.len(),
            _ => return None,
        },
        None => {
            let m = n.mesh()?;
            match mode {
                CompMode::Vertex => m.mesh.v.len(),
                CompMode::Edge => s.edge_names(&id)?.count(),
                CompMode::Face => m.mesh.f.len(),
            }
        }
    };
    let idx: Vec<usize> = if range == "*" {
        (0..count).collect()
    } else if let Some((a, b)) = range.split_once(':') {
        (a.parse().ok()?..=b.parse::<usize>().ok()?.min(count.saturating_sub(1))).collect()
    } else {
        vec![range.parse().ok()?]
    };
    Some((id, mode, idx.into_iter().filter(|&i| i < count).collect()))
}

/// Parse a component argument for `select`, which looks edge indices up in the topology and
/// ignores out-of-range ones. Avoids building the topology just to bound-check a single
/// `.e[i]`: a marquee emits one argument per selected edge.
fn parse_select_component(s: &Scene, txt: &str) -> Option<(Id, CompMode, Vec<usize>)> {
    let (obj, rest) = txt.split_once('.')?;
    let (kind, range) = rest.split_once('[')?;
    let range = range.trim_end_matches(']');
    if kind != "e" || range == "*" || range.contains(':') {
        return parse_component(s, txt);
    }
    let id = s.find(obj)?;
    s.node(&id)?.mesh()?;
    Some((id, CompMode::Edge, vec![range.parse().ok()?]))
}

/// Component selection as strings (for `ls -sl`).
pub fn component_names(s: &Scene, id: &str) -> Vec<String> {
    let Some(n) = s.node(id) else { return vec![] };
    let c = s.comp_sel(id);
    let mut out = vec![];
    let ranges = |v: Vec<usize>| -> Vec<String> {
        let mut r = vec![];
        let mut i = 0;
        while i < v.len() {
            let st = v[i];
            while i + 1 < v.len() && v[i + 1] == v[i] + 1 {
                i += 1;
            }
            r.push(if v[i] == st { st.to_string() } else { format!("{st}:{}", v[i]) });
            i += 1;
        }
        r
    };
    if n.curve().is_some() {
        for r in ranges(c.v.iter().map(|&x| x as usize).collect()) {
            out.push(format!("{}.cv[{r}]", n.name));
        }
        return out;
    }
    if n.mesh().is_none() {
        return vec![];
    }
    match s.comp_mode {
        Some(CompMode::Vertex) => {
            for r in ranges(c.v.iter().map(|&x| x as usize).collect()) {
                out.push(format!("{}.vtx[{r}]", n.name));
            }
        }
        Some(CompMode::Edge) => {
            if let Some(names) = s.edge_names(id).filter(|_| !c.e.is_empty()) {
                let mut es: Vec<usize> = c.e.iter().filter_map(|&(a, b)| names.index(a, b)).collect();
                es.sort();
                for r in ranges(es) {
                    out.push(format!("{}.e[{r}]", n.name));
                }
            }
        }
        Some(CompMode::Face) => {
            for r in ranges(c.f.iter().copied().collect()) {
                out.push(format!("{}.f[{r}]", n.name));
            }
        }
        None => {}
    }
    out
}

/// Faces to operate on for an object: component args, the face selection, or all faces.
fn op_faces(s: &Scene, a: &Args, id: &str, all_if_none: bool) -> Vec<usize> {
    let mut v: Vec<usize> = vec![];
    for t in a.strings() {
        if let Some((cid, CompMode::Face, idx)) = parse_component(s, &t) {
            if cid == id {
                v.extend(idx);
            }
        }
    }
    if v.is_empty() && s.comp_editing() && s.comp_mode == Some(CompMode::Face) {
        v = s.comp_sel(id).f.iter().copied().collect();
    }
    if v.is_empty() && all_if_none {
        v = (0..s.node(id).and_then(|n| n.mesh()).map(|m| m.mesh.f.len()).unwrap_or(0)).collect();
    }
    v
}
fn op_edges(s: &Scene, a: &Args, id: &str) -> Vec<(u32, u32)> {
    let mut v = vec![];
    let names = s.edge_names(id);
    for t in a.strings() {
        if let (Some((cid, CompMode::Edge, idx)), Some(names)) = (parse_component(s, &t), &names) {
            if cid == id {
                v.extend(idx.iter().filter_map(|&i| names.at(i)));
            }
        }
    }
    if v.is_empty() && s.comp_editing() && s.comp_mode == Some(CompMode::Edge) {
        v = s.comp_sel(id).e.iter().copied().collect();
    }
    v
}
fn op_verts(s: &Scene, a: &Args, id: &str) -> Vec<u32> {
    let mut v = vec![];
    for t in a.strings() {
        if let Some((cid, CompMode::Vertex, idx)) = parse_component(s, &t) {
            if cid == id {
                v.extend(idx.iter().map(|&i| i as u32));
            }
        }
    }
    if v.is_empty() && s.comp_editing() {
        v = s.comp_verts(id);
    }
    v
}

/// Meshes an op applies to: objects owning named components, else selected meshes.
fn mesh_targets(s: &Scene, a: &Args) -> Vec<Id> {
    let mut out: Vec<Id> = vec![];
    for t in a.strings() {
        // mesh ops skip curves (the JS `kind !== 'mesh'` guards)
        if let Some((id, _, _)) = parse_component(s, &t) {
            if s.node(&id).is_some_and(|n| n.mesh().is_some()) && !out.contains(&id) {
                out.push(id);
            }
        } else if let Some(id) = s.find(&t) {
            if s.node(&id).is_some_and(|n| n.mesh().is_some()) && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    if out.is_empty() {
        out = s.sel.iter().filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).cloned().collect();
    }
    out
}

fn history_on(a: &Args) -> bool {
    a.b(&["ch", "constructionHistory"], true)
}

fn result_names(s: &Scene, id: &Id) -> Val {
    let n = s.node(id).unwrap();
    let mut v = vec![Val::Str(n.name.clone())];
    if let Some(h) = s.history_view(id).last() {
        if !h.name.contains('#') {
            v.push(Val::Str(h.name.clone()));
        }
    }
    Val::Array(v)
}

fn place_new(s: &mut Scene, id: &Id, a: &Args) {
    if let Some(n) = a.s(&["n", "name"]) {
        rename(s, id, &n);
    }
    if let Some(ax) = a.v3(&["ax", "axis"]) {
        let d = DVec3::from_array(ax).normalize_or(DVec3::Y);
        if (d - DVec3::Y).length() > 1e-9 {
            let q = DQuat::from_rotation_arc(DVec3::Y, d);
            let e = euler_deg_from_quat(q, "xyz");
            if let Some(n) = s.nodes.get_mut(id) {
                n.xf.r = e.map(|x| round_to(x, 6));
            }
        }
    }
    s.select(std::slice::from_ref(id), SelMode::Replace);
}

pub fn rename(s: &mut Scene, id: &str, want: &str) -> String {
    let Some(old) = s.node(id).map(|n| n.name.clone()) else { return String::new() };
    if old == want {
        return old;
    }
    s.release_name(&old);
    let nn = s.unique_name(want);
    let shape_old = s.node(id).and_then(|n| n.shape_name.clone());
    if let Some(so) = shape_old {
        s.release_name(&so);
        let sn = s.unique_name(&shape_name_for(&nn));
        s.nodes.get_mut(id).unwrap().shape_name = Some(sn);
    }
    s.nodes.get_mut(id).unwrap().name = nn.clone();
    s.touch();
    s.name_changes.push((old, nn.clone()));
    s.ensure_anim_layer_nodes();
    nn
}

fn shape_name_for(n: &str) -> String {
    let digits = n.len() - n.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        format!("{}Shape{}", &n[..n.len() - digits], &n[n.len() - digits..])
    } else {
        format!("{n}Shape")
    }
}

/// Create a primitive with MEL flags (`-w 2 -sx 4 -n name`).
fn create_primitive(s: &mut Scene, ty: &str, a: &Args) -> Val {
    let g = primitives::gen_info(ty).unwrap();
    let mut p = Params::new();
    if let Some(t) = a.s(&["t", "text"]) {
        p.insert("text".into(), json!(t));
    }
    for (f, v) in &a.flags {
        let key = g.short.iter().find(|(k, _)| k == f).map(|x| x.1).or_else(|| g.params.iter().find(|(k, _)| k == f).map(|x| x.0));
        if let (Some(k), Some(v)) = (key, v.first()) {
            p.insert(k.into(), json!(v.num()));
        }
    }
    let id = s.create_mesh(ty, &p, None);
    if !history_on(a) {
        s.delete_history(&id);
    }
    place_new(s, &id, a);
    result_names(s, &id)
}

/// Move / rotate / scale objects or components.
fn transform_cmd(s: &mut Scene, name: &str, a: &Args) -> Result<Val, String> {
    let vals = a.nums();
    let relative = a.has(&["r", "relative", "by"]);
    let ws = !a.has(&["os", "objectSpace", "ls", "localSpace"]);
    let mut v = [0.0, 0.0, 0.0];
    let mut mask = [true; 3];
    if vals.len() >= 3 {
        v = [vals[0], vals[1], vals[2]];
    } else if vals.len() == 1 {
        let axis = if a.has(&["x"]) {
            0
        } else if a.has(&["y"]) {
            1
        } else if a.has(&["z"]) {
            2
        } else {
            v = [vals[0]; 3];
            3
        };
        if axis < 3 {
            mask = [false; 3];
            mask[axis] = true;
            v[axis] = vals[0];
        }
    } else {
        return Err(format!("{name}: expected 3 values"));
    }
    // components
    let comps: Vec<(Id, CompMode, Vec<usize>)> = a.strings().iter().filter_map(|t| parse_component(s, t)).collect();
    let comp_targets: Vec<(Id, Vec<u32>)> = if !comps.is_empty() {
        comps
            .iter()
            .filter_map(|(id, m, idx)| {
                let n = s.node(id)?;
                // a curve has CVs only; `.cv[...]` parses as vertex mode
                if let Some(c) = n.curve() {
                    if *m != CompMode::Vertex {
                        return None;
                    }
                    let verts: BTreeSet<u32> = idx.iter().filter(|&&i| i < c.cvs.len()).map(|&i| i as u32).collect();
                    return Some((id.clone(), verts.into_iter().collect()));
                }
                let pm = &n.mesh()?.mesh;
                let verts: BTreeSet<u32> = match m {
                    CompMode::Vertex => idx.iter().map(|&i| i as u32).collect(),
                    CompMode::Face => idx.iter().flat_map(|&f| pm.f.get(f).into_iter().flatten().copied()).collect(),
                    CompMode::Edge => {
                        let Some(names) = s.edge_names(id) else { return Some((id.clone(), vec![])) };
                        idx.iter().filter_map(|&e| names.at(e)).flat_map(|(a, b)| [a, b]).collect()
                    }
                };
                Some((id.clone(), verts.into_iter().collect()))
            })
            .collect()
    } else if s.comp_editing() && a.strings().is_empty() {
        s.hilite().iter().map(|id| (id.clone(), s.comp_verts(id))).filter(|(_, v)| !v.is_empty()).collect()
    } else {
        vec![]
    };
    if !comp_targets.is_empty() {
        for (id, verts) in comp_targets {
            let wm = s.world_matrix(&id);
            let inv = wm.inverse();
            let Some(node) = s.node(&id) else { continue };
            let pts: Vec<DVec3> = match node.curve() {
                Some(c) => verts.iter().filter_map(|&i| c.cvs.get(i as usize).map(|p| wm.transform_point3(*p))).collect(),
                None => {
                    let Some(pm) = node.mesh().map(|m| &m.mesh) else { continue };
                    verts.iter().filter_map(|&i| pm.v.get(i as usize).map(|p| wm.transform_point3(*p))).collect()
                }
            };
            if pts.len() != verts.len() {
                continue;
            }
            let c = pts.iter().copied().sum::<DVec3>() / pts.len().max(1) as f64;
            let deltas: Vec<DVec3> = pts
                .iter()
                .map(|&p| {
                    let np = match name {
                        "move" => {
                            if relative {
                                p + DVec3::from_array(v)
                            } else {
                                DVec3::new(if mask[0] { v[0] } else { p.x }, if mask[1] { v[1] } else { p.y }, if mask[2] { v[2] } else { p.z })
                            }
                        }
                        "rotate" => c + quat_from_euler_deg(v, "xyz") * (p - c),
                        _ => c + (p - c) * DVec3::from_array(v),
                    };
                    inv.transform_point3(np) - inv.transform_point3(p)
                })
                .collect();
            // a curve stores its shape as CVs; there is no polyTweak history to feed
            if s.node(&id).is_some_and(|n| n.curve().is_some()) {
                if let Some(curve) = s.nodes.get_mut(&id).and_then(|n| n.curve_mut()) {
                    for (&i, d) in verts.iter().zip(&deltas) {
                        if let Some(p) = curve.cvs.get_mut(i as usize) {
                            *p += *d;
                        }
                    }
                }
                if let Some(n) = s.nodes.get_mut(&id) {
                    n.rev += 1;
                }
                s.refresh_dependents(&id);
                continue;
            }
            let mut p = Params::new();
            p.insert("verts".into(), json!(verts));
            p.insert("deltas".into(), json!(deltas.iter().map(|d| [d.x, d.y, d.z]).collect::<Vec<_>>()));
            s.apply_op(&id, "polyTweak", p, true);
        }
        return Ok(Val::None);
    }
    for id in targets(s, a) {
        let Some(n) = s.node(&id) else { continue };
        let cur = match name {
            "move" => n.xf.t,
            "rotate" => n.xf.r,
            _ => n.xf.s,
        };
        let mut nv = cur;
        if name == "move" && ws && relative {
            // world-space relative move: convert the delta into parent space
            let pinv = s.parent_world(&id).inverse();
            let d = pinv.transform_vector3(DVec3::from_array(v));
            for i in 0..3 {
                if mask[i] {
                    nv[i] = cur[i] + d[i];
                }
            }
        } else {
            for i in 0..3 {
                if !mask[i] {
                    continue;
                }
                nv[i] = if relative {
                    if name == "scale" {
                        cur[i] * v[i]
                    } else {
                        cur[i] + v[i]
                    }
                } else {
                    v[i]
                };
            }
        }
        let attr = match name {
            "move" => "translate",
            "rotate" => "rotate",
            _ => "scale",
        };
        for (i, ax) in ["X", "Y", "Z"].iter().enumerate() {
            if mask[i] {
                s.set_attr(&NodeRef::Dag(id.clone()), &format!("{attr}{ax}"), json!(round_to(nv[i], 6)));
            }
        }
    }
    Ok(Val::None)
}

/// The flag table of a command: `"short|long|alias"` names and how many values each flag takes.
///
/// MEL's argument parser and Python's `maya.cmds` both read it, so `-w 2`, `-width 2` and
/// `cmds.polyCube(width=2)` agree. Flags missing from a command's table take one value unless
/// the next word is another flag. Primitive creators (`polyCube`, `nurbsSphere`, ...) list their
/// flags in [`primitives::GenInfo`]; see [`flag_arity`].
pub fn flag_table(name: &str) -> &'static [(&'static str, usize)] {
    match name {
        "move" | "rotate" | "scale" => &[("r|relative|by", 0), ("a|absolute", 0), ("ws|worldSpace", 0), ("os|objectSpace", 0), ("ls|localSpace", 0), ("x", 0), ("y", 0), ("z", 0), ("p|pivot", 3), ("cs", 0)],
        "xform" => &[("q|query", 0), ("ws|worldSpace", 0), ("os|objectSpace", 0), ("r|relative", 0), ("a|absolute", 0), ("t|translation", 3), ("ro|rotation", 3), ("s|scale", 3), ("piv|pivots", 3), ("rp|rotatePivot", 3), ("sp|scalePivot", 3), ("cp|centerPivots", 0), ("bb|boundingBox", 0), ("m|matrix", 16)],
        "select" => &[("r|replace", 0), ("add", 0), ("af|addFirst", 0), ("tgl|toggle", 0), ("d|deselect", 0), ("cl|clear", 0), ("all", 0), ("hi|hierarchy", 0), ("ne|noExpand", 0)],
        "ls" => &[("sl|selection", 0), ("dag", 0), ("tr|transforms", 0), ("s|shapes", 0), ("l|long", 0), ("fl|flatten", 0), ("mat|materials", 0), ("lt|lights", 0), ("ca|cameras", 0), ("v|visible", 0), ("type", 1), ("typ", 1), ("geometry", 0), ("hl|hilite", 0)],
        "listRelatives" => &[("c|children", 0), ("p|parent", 0), ("ad|allDescendents", 0), ("s|shapes", 0), ("f|fullPath", 0)],
        "parent" => &[("w|world", 0), ("r|relative", 0), ("a|absolute", 0), ("add", 0), ("s|shape", 0)],
        "delete" => &[("ch|constructionHistory", 0), ("all", 0), ("c|channels", 0)],
        "duplicate" => &[("rr|returnRootsOnly", 0), ("un|upstreamNodes", 0), ("ic|inputConnections", 0), ("n|name", 1), ("st|smartTransform", 0)],
        "currentTime" => &[("q|query", 0), ("e|edit", 0), ("u|update", 1)],
        "playbackOptions" => &[("q|query", 0), ("e|edit", 0), ("min|minTime", 1), ("max|maxTime", 1), ("ast|animationStartTime", 1), ("aet|animationEndTime", 1), ("l|loop", 1), ("fps", 1), ("by", 1)],
        "setKeyframe" => &[("at|attribute", 1), ("t|time", 1), ("v|value", 1), ("itt|inTangentType", 1), ("ott|outTangentType", 1), ("bd|breakdown", 0)],
        "keyframe" | "cutKey" => &[("q|query", 0), ("e|edit", 0), ("at|attribute", 1), ("t|time", 1), ("tc|timeChange", 1), ("vc|valueChange", 1), ("kc|keyframeCount", 0), ("r|relative", 0), ("cl|clear", 0), ("sl|selectedKey", 0), ("o|option", 1)],
        "polyEvaluate" => &[("v|vertex", 0), ("e|edge", 0), ("f|face", 0), ("t|triangle", 0), ("b|boundingBox", 0), ("a|area", 0)],
        "file" => &[("new|newFile", 0), ("f|force", 0), ("o|open", 0), ("s|save", 0), ("i|import", 0), ("ea|exportAll", 0), ("es|exportSelected", 0), ("rn|rename", 1), ("q|query", 0), ("sn|sceneName", 0), ("type", 1), ("typ", 1), ("pr|preserveReferences", 0), ("op|options", 1)],
        "hide" | "showHidden" => &[("all", 0), ("a|above", 0), ("b|below", 0)],
        "matchTransform" => &[("pos|position", 0), ("rot|rotation", 0), ("scl|scale", 0)],
        "polyChamferVtx" => &[("w|width", 1), ("ch|constructionHistory", 1)],
        "polyDelEdge" => &[("cv|cleanVertices", 1), ("ch|constructionHistory", 1), ("n|name", 1)],
        "polyConnectComponents" | "polyCollapseEdge" | "polyCollapseFacet" | "polyCleanup" => &[("ch|constructionHistory", 1)],
        "polyToCurve" => &[("form", 1), ("degree", 1), ("n|name", 1)],
        "closeCurve" | "openCurve" => &[("ps|preserveShape", 1), ("ch|constructionHistory", 1), ("rpo|replaceOriginal", 1)],
        "addAttr" => &[("ln|longName", 1), ("sn|shortName", 1), ("at|attributeType", 1), ("dt|dataType", 1), ("dv|defaultValue", 1), ("min|minValue", 1), ("max|maxValue", 1), ("k|keyable", 1)],
        "deleteAttr" => &[("at|attribute", 1)],
        "group" => &[("em|empty", 0), ("w|world", 0), ("n|name", 1), ("p|parent", 1), ("a|absolute", 0), ("r|relative", 0)],
        "container" => &[
            ("q|query", 0), ("e|edit", 0), ("n|name", 1), ("p|parent", 1),
            ("ba|bindAttr", 3), ("pn|publishName", 0), ("publishAttr", 1),
            ("unpublishName", 1), ("unbindAndUnpublish", 2), ("fc|findContainer", 1),
            ("addNode|an", 1),
        ],
        "shadingNode" => &[("asShader", 0), ("asTexture", 0), ("asUtility", 0), ("n|name", 1)],
        "hyperShade" => &[("assign", 1), ("objects", 1)],
        "sets" => &[("e|edit", 0), ("fe|forceElement", 1), ("n|name", 1), ("r|renderable", 1), ("nss|noSurfaceShader", 1), ("em|empty", 0)],
        "makeIdentity" => &[("a|apply", 1), ("t|translate", 1), ("r|rotate", 1), ("s|scale", 1), ("n|normal", 1), ("pn|preserveNormals", 1)],
        "connectAttr" | "disconnectAttr" | "isConnected" => &[("f|force", 0), ("l|lock", 1), ("na|nextAvailable", 0)],
        "listConnections" => &[("s|source", 1), ("d|destination", 1), ("p|plugs", 1), ("c|connections", 1)],
        "spaceLocator" => &[("p|position", 3), ("n|name", 1), ("a|absolute", 0)],
        "camera" => &[("n|name", 1), ("fl|focalLength", 1), ("o|orthographic", 1), ("ow|orthographicWidth", 1)],
        "imagePlane" => &[("c|camera", 1), ("fn|fileName", 1), ("w|width", 1), ("h|height", 1), ("mr|maintainRatio", 1), ("n|name", 1)],
        "about" => &[("v|version", 0)],
        "createDisplayLayer" => &[("e|empty", 0), ("n|name", 1)],
        "curve" => &[("d|degree", 1), ("p|point", 3), ("ep|editPoint", 3), ("per|periodic", 1), ("k|knot", 1), ("n|name", 1), ("bez|bezier", 0), ("arc", 0)],
        "polyCreateFacet" => &[("p|point", 3), ("n|name", 1), ("ch", 1)],
        "circle" => &[("r|radius", 1), ("s|sections", 1), ("nr|normal", 3), ("c|center", 3), ("n|name", 1), ("ch|constructionHistory", 1), ("d|degree", 1)],
        "selectMode" => &[("o|object", 0), ("co|component", 0), ("q|query", 0)],
        "selectType" => &[("v|vertex", 1), ("pv|polymeshVertex", 1), ("e|edge", 1), ("pe|polymeshEdge", 1), ("f|facet", 1), ("pf|polymeshFace", 1)],
        "rename" => &[("is|ignoreShape", 0)],
        "polyExtrudeFacet" | "polyExtrudeFace" => &[("ltz|localTranslateZ", 1), ("ltx", 1), ("lty", 1), ("t|translate", 3), ("tx", 1), ("ty", 1), ("tz", 1), ("off|offset", 1), ("kft|keepFacesTogether", 1), ("d|divisions", 1), ("ch|constructionHistory", 1), ("thk|thickness", 1)],
        "polyProjection" => &[("t|type", 1), ("md|mapDirection", 1), ("ch", 1)],
        "polyBridgeEdge" => &[("dv|divisions", 1), ("bo|bridgeOffset", 1), ("sv1|startVert1", 1), ("sv2|startVert2", 1), ("sma|smoothingAngle", 1), ("twt|twist", 1), ("tp|taper", 1), ("ctp|curveType", 1), ("inc|inputCurve", 1), ("cp|taperCurve_Position", 1), ("cfv|taperCurve_FloatValue", 1), ("ci|taperCurve_Interp", 1), ("d|direction", 1), ("sd|sourceDirection", 1), ("td|targetDirection", 1), ("rev|reverse", 1), ("ws|worldSpace", 1), ("ch|constructionHistory", 1)],
        "emitter" | "fireEffect" | "smokeEffect" => &[("pos|position", 3), ("type", 1), ("r|rate", 1), ("spd|speed", 1), ("sp|spread", 1), ("lsp|lifespan", 1), ("dx", 1), ("dy", 1), ("dz", 1), ("n|name", 1)],
        "gravity" | "drag" | "turbulence" | "radial" | "vortex" | "air" => &[("pos|position", 3), ("m|magnitude", 1), ("dx", 1), ("dy", 1), ("dz", 1), ("mxd|maxDistance", 1), ("att|attenuation", 1), ("f|frequency", 1)],
        "distanceDimension" => &[("sp|startPoint", 3), ("ep|endPoint", 3)],
        "instance" => &[("n|name", 1), ("lf|leaf", 0), ("st|smartTransform", 0)],
        "connectionInfo" => &[("sfd|sourceFromDestination", 0), ("dfs|destinationFromSource", 0), ("id|isDestination", 0), ("is|isSource", 0), ("ied|isExactDestination", 0), ("ies|isExactSource", 0)],
        "particle" => &[("ll|lowerLeft", 3), ("ur|upperRight", 3), ("grs|gridSpacing", 1), ("c|conserve", 1), ("p|position", 3), ("n|name", 1)],
        "connectDynamic" => &[("f|fields", 1), ("d|delete", 0)],
        "rigidBody" => &[("active", 0), ("passive", 0), ("pas", 0), ("m|mass", 1), ("b|bounciness", 1), ("sf|staticFriction", 1)],
        "joint" => &[("p|position", 3), ("n|name", 1), ("rad|radius", 1), ("a|absolute", 0), ("e|edit", 0), ("oj|orientJoint", 1), ("sao|secondaryAxisOrient", 1), ("ch|children", 0), ("zso|zeroScaleOrient", 0)],
        "ikHandle" => &[("sj|startJoint", 1), ("ee|endEffector", 1), ("sol|solver", 1), ("n|name", 1)],
        "mirrorJoint" => &[("myz|mirrorYZ", 0), ("mxz|mirrorXZ", 0), ("mxy|mirrorXY", 0), ("mb|mirrorBehavior", 0), ("sr|searchReplace", 2)],
        "cluster" | "softMod" => &[("n|name", 1), ("fr|falloffRadius", 1), ("rel|relative", 0)],
        "lattice" => &[("dv|divisions", 3), ("oc|objectCentered", 1), ("n|name", 1)],
        "blendShape" => &[("n|name", 1)],
        "poleVectorConstraint" => &[("w|weight", 1)],
        "hikCreateSkeleton" => &[("n|name", 1), ("h|height", 1), ("sp|spines", 1), ("f|fingers", 1)],
        "hikCreateCharacter" => &[("n|name", 1)],
        "hikSetSource" => &[("s|source", 1)],
        "hikBake" => &[("st|startTime", 1), ("et|endTime", 1)],
        "setDrivenKeyframe" => &[("cd|currentDriver", 1), ("at|attribute", 1), ("dv|driverValue", 1), ("v|value", 1)],
        "pathAnimation" => &[("c|curve", 1), ("f|follow", 1), ("fa|followAxis", 1), ("ua|upAxis", 1), ("fm|fractionMode", 1), ("stu|startTimeU", 1), ("etu|endTimeU", 1), ("wut|worldUpType", 1)],
        "parentConstraint" | "pointConstraint" | "orientConstraint" | "scaleConstraint" | "aimConstraint" => &[("mo|maintainOffset", 0), ("w|weight", 1), ("aim|aimVector", 3), ("u|upVector", 3)],
        "skinCluster" => &[("tsb|toSelectedBones", 0), ("mi|maximumInfluences", 1), ("dr|dropoffRate", 1), ("e|edit", 0), ("ub|unbind", 0), ("bm|bindMethod", 1), ("sm|skinMethod", 1), ("nw|normalizeWeights", 1), ("wd|weightDistribution", 1)],
        "nurbsToPoly" => &[("f|format", 1), ("pt|polygonType", 1), ("ch", 1)],
        _ => &[("ch|constructionHistory", 1), ("n|name", 1)],
    }
}

/// How many values `flag` (short or long name, without the dash) takes for `cmd`, or None when
/// the command's flag table does not list it.
pub fn flag_arity(cmd: &str, flag: &str) -> Option<usize> {
    if let Some(n) = flag_table(cmd).iter().find(|(k, _)| k.split('|').any(|x| x == flag)).map(|x| x.1) {
        return Some(n);
    }
    let g = primitives::gen_info(cmd)?;
    let known = g.short.iter().any(|(k, l)| *k == flag || *l == flag) || g.params.iter().any(|(k, _)| *k == flag) || (cmd == "polyType" && matches!(flag, "t" | "text"));
    known.then_some(1)
}

/// Run a core command (after giving the host a chance to claim it).
pub fn run(s: &mut Scene, h: &mut dyn Host, name: &str, raw: &[Val]) -> Result<Val, String> {
    if let Some(r) = h.ui(s, name, raw) {
        return r;
    }
    let a = Args::parse(raw, flag_table(name));
    if primitives::gen_info(name).is_some() {
        return Ok(create_primitive(s, name, &a));
    }
    let nurbs_alias = match name {
        "sphere" => Some("nurbsSphere"),
        "cylinder" => Some("nurbsCylinder"),
        "cone" => Some("nurbsCone"),
        "torus" => Some("nurbsTorus"),
        _ => None,
    };
    if let Some(ty) = nurbs_alias {
        return Ok(create_primitive(s, ty, &a));
    }
    match name {
        "circle" => {
            let nr = a.v3(&["nr", "normal"]).map(DVec3::from_array).unwrap_or(DVec3::Y);
            let c = curves::nurbs_circle(a.f(&["r", "radius"]).unwrap_or(1.0), a.f(&["s", "sections"]).unwrap_or(8.0) as usize, nr);
            let id = s.create_curve(c, "nurbsCircle1");
            if let Some(cn) = a.v3(&["c", "center"]) {
                s.nodes.get_mut(&id).unwrap().xf.t = cn;
            }
            place_new(s, &id, &a);
            Ok(result_names(s, &id))
        }
        "nurbsSquare" => {
            let c = curves::nurbs_square(a.f(&["sl1", "sideLength1"]).unwrap_or(1.0), DVec3::Y);
            let id = s.create_curve(c, "nurbsSquare1");
            place_new(s, &id, &a);
            Ok(result_names(s, &id))
        }
        "curve" => {
            let pts: Vec<DVec3> = a
                .flags
                .iter()
                .filter(|(f, _)| f == "p" || f == "point" || f == "ep" || f == "editPoint")
                .filter_map(|(_, v)| (v.len() >= 3).then(|| DVec3::new(v[0].num(), v[1].num(), v[2].num())))
                .collect();
            if pts.len() < 2 {
                return Err("curve: needs at least two -p points".into());
            }
            let arc = a.has(&["arc"]);
            if arc && pts.len() != 3 {
                return Err("curve -arc: needs start, through and end points".into());
            }
            let kind = if arc {
                "arc"
            } else if a.has(&["ep", "editPoint"]) {
                "ep"
            } else {
                "cv"
            };
            let per = a.b(&["per", "periodic"], false);
            let c = Curve::new(pts, if arc { 2 } else { a.f(&["d", "degree"]).unwrap_or(3.0) as usize }, if per { "periodic" } else { "open" }, kind);
            let id = s.create_curve(c, "curve1");
            place_new(s, &id, &a);
            Ok(Val::Str(s.name_of(&id)))
        }
        "polyCreateFacet" => {
            let pts: Vec<DVec3> = a.flags.iter().filter(|(f, _)| f == "p" || f == "point").filter_map(|(_, v)| (v.len() >= 3).then(|| DVec3::new(v[0].num(), v[1].num(), v[2].num()))).collect();
            if pts.len() < 3 {
                return Err("polyCreateFacet: needs at least three -p points".into());
            }
            let c = pts.iter().copied().sum::<DVec3>() / pts.len() as f64;
            let local: Vec<DVec3> = pts.iter().map(|p| *p - c).collect();
            let pm = crate::mesh::op_project_uv(&crate::mesh::polygon_from_points(&local), "automatic", 1, None);
            let id = s.create_mesh_from(pm, "polySurface1", None, None);
            s.nodes.get_mut(&id).unwrap().xf.t = c.to_array();
            place_new(s, &id, &a);
            Ok(Val::Array(vec![Val::Str(s.name_of(&id))]))
        }
        "spaceLocator" => {
            let id = s.create_locator("locator1");
            if let Some(p) = a.v3(&["p", "position"]) {
                s.nodes.get_mut(&id).unwrap().xf.t = p;
            }
            place_new(s, &id, &a);
            Ok(Val::Array(vec![Val::Str(s.name_of(&id))]))
        }
        "group" => {
            let objs = if a.has(&["em", "empty"]) { vec![] } else { targets(s, &a) };
            let nm = a.s(&["n", "name"]).unwrap_or("group1".into());
            let g = if objs.is_empty() { s.create_group(&nm, None) } else { s.group(&objs, &nm) };
            if !objs.is_empty() {
                s.center_pivot(&g);
                let _ = s.world_pivot(&g);
                // Maya groups pivot at the origin
                s.set_pivot_world(&g, DVec3::ZERO);
            }
            s.select(std::slice::from_ref(&g), SelMode::Replace);
            Ok(Val::Str(s.name_of(&g)))
        }
        "container" => {
            if a.has(&["q", "query"]) {
                if let Some(node) = a.s(&["fc", "findContainer"]) {
                    let r = s.resolve(&node).ok_or(format!("No object matches name: {node}"))?;
                    let c = s.container_of(&s.ref_id(&r)).ok_or(format!("{node} is not in a container"))?;
                    return Ok(strs(vec![s.name_of(&c)]));
                }
                let container = a
                    .strings()
                    .last()
                    .cloned()
                    .or_else(|| a.get(&["ba", "bindAttr"]).and_then(|v| v.last()).map(|v| v.str()))
                    .ok_or("container: no container name")?;
                let cid = s.find(&container).ok_or(format!("No object matches name: {container}"))?;
                let c = s.node(&cid).ok_or(format!("No object matches name: {container}"))?;
                if c.kind != "container" {
                    return Err(format!("'{container}' is not a container"));
                }
                if a.has(&["ba", "bindAttr"]) {
                    let mut out = vec![];
                    for p in c.published.values() {
                        if let Some(r) = s.published_ref(p) {
                            out.push(format!("{}.{}", s.ref_name(&r), p.attr));
                        }
                    }
                    return Ok(strs(out));
                }
                if let Some(plug) = a.s(&["publishAttr"]) {
                    let (r, at) = parse_plug(s, &plug)?;
                    let mut out = vec![];
                    for (name, p) in &c.published {
                        if p.attr == at && s.published_ref(p).as_ref() == Some(&r) {
                            out.push(name.clone());
                        }
                    }
                    return Ok(strs(out));
                }
                return Ok(strs(c.published.keys().cloned().collect()));
            }
            if a.has(&["e", "edit"]) {
                let container = a
                    .strings()
                    .last()
                    .cloned()
                    .or_else(|| a.get(&["ba", "bindAttr", "unbindAndUnpublish"]).and_then(|v| v.last()).map(|v| v.str()))
                    .ok_or("container: no container name")?;
                let cid = s.find(&container).ok_or(format!("No object matches name: {container}"))?;
                if s.node(&cid).is_none_or(|n| n.kind != "container") {
                    return Err(format!("'{container}' is not a container"));
                }
                if let Some(vals) = a.get(&["ba", "bindAttr"]) {
                    let plug = vals.first().map(|v| v.str()).ok_or("container -ba: missing plug")?;
                    let name = vals.get(1).map(|v| v.str()).ok_or("container -ba: missing published name")?;
                    if !valid_published_name(&name) {
                        return Err(format!("'{name}' is not a valid published attribute name"));
                    }
                    let (r, at) = parse_plug(s, &plug)?;
                    let exists = if matches!(&r, NodeRef::Texture(_)) {
                        at == "outColor" || at == "outAlpha" || s.get_attr(&r, &at).is_some()
                    } else {
                        s.get_attr(&r, &at).is_some()
                    };
                    if !exists {
                        return Err(format!("No attribute matches name: {plug}"));
                    }
                    let (kind, node) = match &r {
                        NodeRef::Dag(id) => ("dag", id.clone()),
                        NodeRef::Material(id) => ("material", id.clone()),
                        NodeRef::Texture(id) => ("texture", id.clone()),
                        NodeRef::History(..) => return Err("container: publishing history attributes is not supported".into()),
                        NodeRef::Place2D(..) => return Err("container: publishing place2dTexture attributes is not supported".into()),
                        NodeRef::Dependency(..) => return Err("container: publishing dependency-node attributes is not supported".into()),
                    };
                    if node == cid {
                        return Err("container: cannot publish a container's own attribute".into());
                    }
                    if matches!(&r, NodeRef::Dag(id) if s.node(id).is_some_and(|n| n.kind == "container")) {
                        return Err("container: cannot publish another container's interface".into());
                    }
                    let p = crate::scene::PublishedAttr { kind: kind.into(), node, index: 0, attr: at };
                    s.node_mut(&cid).unwrap().published.insert(name.clone(), p);
                    return Ok(Val::Str(name));
                }
                if a.has(&["pn", "publishName"]) {
                    let strings = a.strings();
                    let name = strings.first().cloned().ok_or("container -publishName: missing name")?;
                    if !valid_published_name(&name) {
                        return Err(format!("'{name}' is not a valid published attribute name"));
                    }
                    s.node_mut(&cid).unwrap().published.entry(name.clone()).or_insert(crate::scene::PublishedAttr {
                        kind: "unbound".into(),
                        node: String::new(),
                        index: 0,
                        attr: String::new(),
                    });
                    return Ok(Val::Str(name));
                }
                if let Some(vals) = a.get(&["unpublishName"]) {
                    let name = vals.first().map(|v| v.str()).ok_or("container -unpublishName: missing name")?;
                    s.node_mut(&cid).unwrap().published.shift_remove(&name);
                    return Ok(Val::Str(name));
                }
                if let Some(vals) = a.get(&["unbindAndUnpublish"]) {
                    let plug = vals.first().map(|v| v.str()).ok_or("container -unbindAndUnpublish: missing plug")?;
                    let (r, at) = parse_plug(s, &plug)?;
                    let names: Vec<String> = s
                        .node(&cid)
                        .unwrap()
                        .published
                        .iter()
                        .filter(|(_, p)| p.attr == at && s.published_ref(p).as_ref() == Some(&r))
                        .map(|(n, _)| n.clone())
                        .collect();
                    for n in &names {
                        s.node_mut(&cid).unwrap().published.shift_remove(n);
                    }
                    return Ok(strs(names));
                }
                return Err("container: no edit operation given".into());
            }
            let name = a.s(&["n", "name"]).unwrap_or("container1".into());
            let parent = a.s(&["p", "parent"]);
            let selected = s.sel.clone();
            let cid = s.create_container(&name, parent.as_deref());
            let mut members = selected;
            if let Some(v) = a.get(&["addNode", "an"]) {
                members = v.iter().map(|x| x.str()).collect();
            }
            for m in members {
                if m != cid {
                    let id = s.nodes.contains_key(&m).then(|| m.clone()).or_else(|| s.find(&m));
                    if let Some(id) = id {
                        s.reparent(&id, Some(&cid), None);
                    }
                }
            }
            s.select(std::slice::from_ref(&cid), SelMode::Replace);
            Ok(Val::Str(s.name_of(&cid)))
        }
        "camera" => {
            let cam = CamShape { focal_length: a.f(&["fl", "focalLength"]).unwrap_or(35.0), ortho: a.b(&["o", "orthographic"], false), ortho_width: a.f(&["ow"]).unwrap_or(30.0), ..Default::default() };
            let id = s.create_camera("camera1", cam, false);
            // JS `createCamera` drops a new camera at (0, 2, 10) looking down -Z
            if let Some(n) = s.nodes.get_mut(&id) {
                n.xf.t = [0.0, 2.0, 10.0];
            }
            place_new(s, &id, &a);
            let n = s.node(&id).unwrap();
            Ok(Val::Array(vec![Val::Str(n.name.clone()), Val::Str(n.shape_name.clone().unwrap_or_default())]))
        }
        "imagePlane" => {
            let cam_name = a.s(&["c", "camera"]).unwrap_or_else(|| "persp".into());
            let Some(cam_id) = s.find(&cam_name).filter(|id| matches!(s.node(id).map(|n| &n.shape), Some(Shape::Camera(_)))) else {
                return Err(format!("imagePlane: camera '{cam_name}' not found"));
            };
            let mut plane = ImagePlaneShape::default();
            if let Some(f) = a.s(&["fn", "fileName"]) {
                plane.image_name = f;
            }
            if let Some(w) = a.f(&["w", "width"]) {
                plane.width = w;
                plane.size_x = w;
            }
            if let Some(h) = a.f(&["h", "height"]) {
                plane.height = h;
                plane.size_y = h;
            }
            plane.maintain_ratio = a.b(&["mr", "maintainRatio"], plane.maintain_ratio);
            let nm = a.s(&["n", "name"]).unwrap_or_else(|| "imagePlane1".into());
            let id = s.create_image_plane(&cam_id, &nm, plane);
            s.select(std::slice::from_ref(&id), SelMode::Replace);
            Ok(Val::Str(s.name_of(&id)))
        }
        "ambientLight" | "directionalLight" | "pointLight" | "spotLight" | "areaLight" | "skyDomeLight" => {
            let id = s.create_light(name);
            if let Some(i) = a.f(&["i", "intensity"]) {
                s.set_attr(&NodeRef::Dag(id.clone()), "intensity", json!(i));
            }
            if let Some(c) = a.v3(&["rgb"]) {
                s.set_attr(&NodeRef::Dag(id.clone()), "color", json!(c));
            }
            place_new(s, &id, &a);
            Ok(Val::Str(s.node(&id).unwrap().shape_name.clone().unwrap_or_default()))
        }
        "shadingNode" | "createNode" => {
            let ty = a.strings().first().cloned().ok_or("shadingNode: missing type")?;
            let nm = a.s(&["n", "name"]);
            if ty == "place2dTexture" {
                let id = s.create_place(nm.as_deref());
                return Ok(Val::Str(s.place(&id).map(|p| p.name).unwrap_or_default()));
            }
            if crate::materials::is_material_kind(&ty) {
                let id = s.create_material(&ty, nm.as_deref());
                return Ok(Val::Str(s.material(&id).map(|m| m.name).unwrap_or_default()));
            }
            if crate::materials::tex_type(&ty).is_some() {
                let id = s.create_texture(&ty, nm.as_deref());
                return Ok(Val::Str(s.texture(&id).map(|t| t.name).unwrap_or_default()));
            }
            match ty.as_str() {
                "transform" => {
                    let id = s.create_group(nm.as_deref().unwrap_or("transform1"), None);
                    Ok(Val::Str(s.name_of(&id)))
                }
                "locator" => {
                    let id = s.create_locator(nm.as_deref().unwrap_or("locator1"));
                    Ok(Val::Str(s.name_of(&id)))
                }
                t => Err(format!("Unknown node type: {t}")),
            }
        }
        "hyperShade" | "assignMaterial" => {
            let m = a.s(&["assign"]).or_else(|| a.strings().first().cloned()).ok_or("hyperShade: -assign material")?;
            let m = m.trim_end_matches("SG").to_string();
            let mid = s.material_named(&m).ok_or(format!("No material named {m}"))?;
            assign_to_selection(s, &mid);
            Ok(Val::None)
        }
        "sets" => {
            if let Some(m) = a.s(&["fe", "forceElement"]) {
                let m = m.trim_end_matches("SG").to_string();
                let mid = s.material_named(&m).ok_or(format!("No material named {m}"))?;
                let objs = a.strings();
                if !objs.is_empty() {
                    let save = s.sel.clone();
                    let ids: Vec<Id> = objs.iter().filter_map(|o| s.find(o.split('.').next().unwrap())).collect();
                    s.select(&ids, SelMode::Replace);
                    assign_to_selection(s, &mid);
                    s.sel = save;
                } else {
                    assign_to_selection(s, &mid);
                }
                return Ok(Val::None);
            }
            Ok(Val::Str(a.s(&["n", "name"]).unwrap_or("set1".into())))
        }
        "move" | "rotate" | "scale" => transform_cmd(s, name, &a),
        "xform" => xform(s, &a),
        "makeIdentity" => {
            for id in targets(s, &a) {
                if a.b(&["a", "apply"], false) {
                    s.freeze(&id);
                } else {
                    s.reset_transforms(&id);
                }
            }
            Ok(Val::None)
        }
        "CenterPivot" | "centerPivot" => {
            for id in targets(s, &a) {
                s.center_pivot(&id);
            }
            Ok(Val::None)
        }
        "setAttr" => {
            let target = a.strings().first().cloned().ok_or("setAttr: no attribute")?;
            let (obj, attr) = target.split_once('.').ok_or("setAttr: expected node.attribute")?;
            let vals: Vec<&Val> = a.pos.iter().skip(1).collect();
            if matches!(obj, "defaultResolution" | "defaultRenderGlobals") {
                // render settings (Render Settings window); vector attributes such as
                // `background 0.1 0.2 0.3` arrive as several positional values
                let v = if a.has(&["type"]) && a.s(&["type"]).as_deref() == Some("string") {
                    json!(vals.first().map(|v| v.str()).unwrap_or_default())
                } else if vals.len() >= 3 {
                    json!([vals[0].num(), vals[1].num(), vals[2].num()])
                } else {
                    match vals.first() {
                        Some(Val::Str(st)) if st.parse::<f64>().is_err() => json!(st),
                        Some(v) => v.to_json(),
                        None => return Err("setAttr: no value".into()),
                    }
                };
                // MEL booleans arrive as 1/0; the Render Settings UI and `from_scene`
                // expect real booleans for the checkbox attributes
                let v = if matches!(attr, "transparentBg" | "hwAllShadows" | "caustics" | "animation" | "keepRatio" | "autoResize") {
                    match v.as_f64() {
                        Some(n) => json!(n != 0.0),
                        None => v,
                    }
                } else {
                    v
                };
                s.render.insert(attr.to_string(), v);
                return Ok(Val::None);
            }
            let r = s.resolve(obj).ok_or(format!("No object matches name: {obj}"))?;
            let v = if a.has(&["type"]) && a.s(&["type"]).as_deref() == Some("string") {
                json!(vals.first().map(|v| v.str()).unwrap_or_default())
            } else if vals.len() >= 3 {
                json!([vals[0].num(), vals[1].num(), vals[2].num()])
            } else {
                match vals.first() {
                    Some(Val::Str(st)) if st.parse::<f64>().is_err() => json!(st),
                    Some(v) => v.to_json(),
                    None => return Err("setAttr: no value".into()),
                }
            };
            if !s.set_attr(&r, attr, v) {
                return Err(format!("setAttr: '{target}' is locked or does not exist"));
            }
            Ok(Val::None)
        }
        "getAttr" => {
            let target = a.strings().first().cloned().ok_or("getAttr: no attribute")?;
            let (obj, attr) = target.split_once('.').ok_or("getAttr: expected node.attribute")?;
            if matches!(obj, "defaultResolution" | "defaultRenderGlobals") {
                return s.render.get(attr).map(Val::from_json).ok_or(format!("No attribute '{attr}' on {obj}"));
            }
            let r = s.resolve(obj).ok_or(format!("No object matches name: {obj}"))?;
            let v = s.get_attr(&r, attr).ok_or(format!("No attribute '{attr}' on {obj}"))?;
            Ok(Val::from_json(&v))
        }
        "select" => select(s, &a),
        "ls" => ls(s, &a),
        "objExists" => Ok(Val::Int(a.strings().first().is_some_and(|n| s.resolve(n).is_some()) as i64)),
        "nodeType" => {
            let n = a.strings().first().cloned().unwrap_or_default();
            Ok(Val::Str(match s.resolve(&n) {
                Some(NodeRef::Dag(id)) => {
                    let node = s.node(&id).unwrap();
                    if node.shape_name.as_deref() == Some(n.as_str()) {
                        match &node.shape {
                            Shape::Light(l) => l.ty.clone(),
                            Shape::Curve(_) => "nurbsCurve".into(),
                            _ => node.kind.clone(),
                        }
                    } else if node.kind == "joint" {
                        "joint".into()
                    } else {
                        "transform".into()
                    }
                }
                Some(NodeRef::History(id, i)) => s.history_node(&id, i).map(|h| h.ty).unwrap_or_default(),
                Some(NodeRef::Material(id)) | Some(NodeRef::Texture(id)) => s.deps.node(&id).map(|n| n.kind.clone()).unwrap_or_default(),
                Some(NodeRef::Place2D(_)) => "place2dTexture".into(),
                Some(NodeRef::Dependency(id)) => s.deps.node(&id).map(|n| n.kind.clone()).unwrap_or_default(),
                None => return Err(format!("No object matches name: {n}")),
            }))
        }
        "listRelatives" => {
            let mut out = vec![];
            for id in targets(s, &a) {
                if a.has(&["p", "parent"]) {
                    if let Some(p) = s.node(&id).and_then(|n| n.parent.clone()) {
                        out.push(s.name_of(&p));
                    }
                } else if a.has(&["s", "shapes"]) {
                    if let Some(sn) = s.node(&id).and_then(|n| n.shape_name.clone()) {
                        out.push(sn);
                    }
                } else if a.has(&["ad", "allDescendents"]) {
                    out.extend(s.subtree(&id).iter().skip(1).map(|i| s.name_of(i)));
                } else {
                    out.extend(s.children(Some(&id)).iter().map(|i| s.name_of(i)));
                }
            }
            Ok(strs(out))
        }
        "listHistory" => {
            let mut out = vec![];
            for id in targets(s, &a) {
                out.extend(s.history_metas(&id).iter().rev().filter(|h| !h.name.contains('#')).map(|h| h.name.clone()));
            }
            Ok(strs(out))
        }
        "rename" => {
            let st = a.strings();
            if st.len() >= 2 {
                if let Some(id) = s.find(&st[0]) {
                    return Ok(Val::Str(rename(s, &id, &st[1])));
                }
                if let Some(n) = s.deps.find(&st[0]).map(|n| n.id.clone()) {
                    return Ok(Val::Str(s.rename_shading_node(&n, &st[1]).unwrap_or_default()));
                }
                return Err(format!("No object matches name: {}", st[0]));
            }
            let obj = s.lead().cloned().ok_or("rename: nothing selected")?;
            let new = st.first().ok_or("rename: new name required")?;
            Ok(Val::Str(rename(s, &obj, new)))
        }
        "parent" => {
            let mut objs = targets(s, &a);
            if a.has(&["w", "world"]) {
                for o in &objs {
                    s.reparent(o, None, None);
                }
                return Ok(strs(objs.iter().map(|o| s.name_of(o)).collect()));
            }
            if objs.len() < 2 {
                return Err("parent: select children then the parent".into());
            }
            let p = objs.pop().unwrap();
            for o in &objs {
                if !s.reparent(o, Some(&p), None) {
                    s.warn(format!("Cannot parent {} under {}", s.name_of(o), s.name_of(&p)));
                }
            }
            Ok(strs(objs.iter().map(|o| s.name_of(o)).collect()))
        }
        "delete" => {
            if a.has(&["ch", "constructionHistory"]) {
                let ts = if a.has(&["all"]) { s.all_dag(false) } else { targets(s, &a) };
                for id in ts {
                    s.delete_history(&id);
                }
                return Ok(Val::None);
            }
            if a.has(&["c", "channels"]) {
                for id in targets(s, &a) {
                    s.remove_anim_node(&id);
                }
                return Ok(Val::None);
            }
            // component deletion
            let comps: Vec<(Id, CompMode, Vec<usize>)> = a.strings().iter().filter_map(|t| parse_component(s, t)).collect();
            if !comps.is_empty() || (s.comp_editing() && a.strings().is_empty()) {
                delete_components(s, &a);
                return Ok(Val::None);
            }
            let ts = if a.has(&["all"]) { s.all_dag(false).into_iter().filter(|i| s.node(i).is_some_and(|n| n.parent.is_none())).collect() } else { targets(s, &a) };
            for id in ts {
                if s.node(&id).is_some_and(|n| !n.startup()) {
                    s.delete_node(&id);
                }
            }
            Ok(Val::None)
        }
        "duplicate" => {
            let ts = targets(s, &a);
            let ups = a.has(&["un", "upstreamNodes", "ic", "inputConnections"]);
            let d = s.duplicate(&ts, ups);
            if let (Some(n), Some(first)) = (a.s(&["n", "name"]), d.first()) {
                rename(s, first, &n);
            }
            s.select(&d, SelMode::Replace);
            Ok(strs(d.iter().map(|i| s.name_of(i)).collect()))
        }
        "hide" | "showHidden" => {
            let vis = name == "showHidden";
            let ts = if a.has(&["all"]) { s.all_dag(false) } else { targets(s, &a) };
            for id in ts {
                s.set_attr(&NodeRef::Dag(id), "visibility", json!(vis as i32));
            }
            Ok(Val::None)
        }
        "toggle" => {
            for id in targets(s, &a) {
                let v = s.node(&id).map(|n| n.visible).unwrap_or(true);
                s.set_attr(&NodeRef::Dag(id), "visibility", json!(!v as i32));
            }
            Ok(Val::None)
        }
        "currentTime" => {
            if a.has(&["q", "query"]) {
                return Ok(Val::Float(s.time.current));
            }
            let t = a.nums().first().copied().ok_or("currentTime: time required")?;
            s.set_time(t);
            Ok(Val::Float(t))
        }
        "playbackOptions" => {
            if a.has(&["q", "query"]) {
                let t = &s.time;
                let v = if a.has(&["min", "minTime"]) {
                    t.start
                } else if a.has(&["max", "maxTime"]) {
                    t.end
                } else if a.has(&["ast", "animationStartTime"]) {
                    t.anim_start
                } else if a.has(&["aet", "animationEndTime"]) {
                    t.anim_end
                } else {
                    t.fps
                };
                return Ok(Val::Float(v));
            }
            if let Some(v) = a.f(&["min", "minTime"]) {
                s.time.start = v;
            }
            if let Some(v) = a.f(&["max", "maxTime"]) {
                s.time.end = v;
            }
            if let Some(v) = a.f(&["ast", "animationStartTime"]) {
                s.time.anim_start = v;
            }
            if let Some(v) = a.f(&["aet", "animationEndTime"]) {
                s.time.anim_end = v;
            }
            if let Some(v) = a.f(&["fps"]) {
                s.time.fps = v;
            }
            s.rev += 1;
            Ok(Val::None)
        }
        "setKeyframe" => {
            let t = a.f(&["t", "time"]);
            let v = a.f(&["v", "value"]);
            let bd = a.flags.iter().any(|(f, _)| f == "bd" || f == "breakdown");
            let attrs: Vec<String> = a.flags.iter().filter(|(f, _)| f == "at" || f == "attribute").filter_map(|(_, v)| v.first().map(|x| x.str())).collect();
            let mut n = 0;
            let mut attempted = false;
            for tgt in a.strings() {
                if let Some((obj, attr)) = tgt.split_once('.') {
                    if let Some(id) = s.find(obj) {
                        attempted = true;
                        if s.set_key_ex(&id, attr, t, v, bd) {
                            n += 1;
                        }
                    }
                }
            }
            if n == 0 {
                let ts: Vec<Id> = if a.strings().is_empty() { s.sel.clone() } else { a.strings().iter().filter_map(|x| s.find(x)).collect() };
                for id in ts {
                    attempted = true;
                    let list = if attrs.is_empty() { s.keyable_attrs(&id) } else { attrs.clone() };
                    for at in list {
                        if s.set_key_ex(&id, &at, t, v, bd) {
                            n += 1;
                        }
                    }
                }
            }
            if n == 0 && attempted && s.anim_layer_current.is_some() {
                s.warn("No keys were set: the layer is locked or the attributes are not on it.");
            }
            if n > 0 {
                // Layered values (scale especially) can differ from the raw pose just keyed.
                s.apply_anim();
            }
            Ok(Val::Int(n))
        }
        "cutKey" => {
            let attrs: Vec<String> = a.flags.iter().filter(|(f, _)| f == "at" || f == "attribute").filter_map(|(_, v)| v.first().map(|x| alias(&x.str()).to_string())).collect();
            let t = a.s(&["t", "time"]).and_then(|x| x.split(':').next().and_then(|v| v.parse::<f64>().ok()));
            let mut n = 0;
            for id in targets(s, &a) {
                let keys: Vec<String> = s.anim_curves().iter().filter(|(_, c)| c.node == id && (attrs.is_empty() || attrs.contains(&c.attr))).map(|(k, _)| k.clone()).collect();
                for k in keys {
                    match t {
                        Some(t) => {
                            if s.anim_curve_mut_key(&k).is_some_and(|c| c.remove_at(t)) {
                                n += 1;
                            }
                        }
                        None => {
                            n += s.remove_anim_curve(&k).map(|c| c.keys.len()).unwrap_or(0);
                        }
                    }
                }
            }
            s.touch();
            Ok(Val::Int(n as i64))
        }
        "keyframe" => {
            let attrs: Vec<String> = a.flags.iter().filter(|(f, _)| f == "at" || f == "attribute").filter_map(|(_, v)| v.first().map(|x| alias(&x.str()).to_string())).collect();
            let ts = targets(s, &a);
            let curves: Vec<crate::anim::AnimCurve> = s.anim_curves().values().filter(|c| ts.contains(&c.node) && (attrs.is_empty() || attrs.contains(&c.attr))).cloned().collect();
            if a.has(&["kc", "keyframeCount"]) {
                return Ok(Val::Int(curves.iter().map(|c| c.keys.len()).sum::<usize>() as i64));
            }
            if a.has(&["q", "query"]) {
                let vc = a.has(&["vc", "valueChange"]);
                return Ok(Val::Array(curves.iter().flat_map(|c| c.keys.iter().map(move |k| Val::Float(if vc { k.v } else { k.t }))).collect()));
            }
            Ok(Val::Int(0))
        }
        "polyEvaluate" => {
            let id = mesh_targets(s, &a).first().cloned().ok_or("polyEvaluate: select a polygon object")?;
            let m = &s.node(&id).unwrap().mesh().unwrap().mesh;
            Ok(if a.has(&["v", "vertex"]) {
                Val::Int(m.v.len() as i64)
            } else if a.has(&["e", "edge"]) {
                Val::Int(m.edge_count() as i64)
            } else if a.has(&["t", "triangle"]) {
                Val::Int(m.tri_count() as i64)
            } else if a.has(&["b", "boundingBox"]) {
                let b = m.bbox();
                Val::Array(vec![Val::Float(b.min.x), Val::Float(b.max.x), Val::Float(b.min.y), Val::Float(b.max.y), Val::Float(b.min.z), Val::Float(b.max.z)])
            } else {
                Val::Int(m.f.len() as i64)
            })
        }
        "polyExtrudeFacet" | "polyExtrudeFace" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let faces = op_faces(s, &a, &id, false);
                if faces.is_empty() {
                    continue;
                }
                let mut p = Params::new();
                p.insert("faces".into(), json!(faces));
                p.insert("thickness".into(), json!(a.f(&["thickness", "th", "thk"]).unwrap_or(0.0)));
                p.insert("localTranslateZ".into(), json!(a.f(&["ltz", "localTranslateZ"]).unwrap_or(0.0)));
                let t = a.v3(&["t", "translate"]).unwrap_or([a.f(&["tx"]).unwrap_or(0.0), a.f(&["ty"]).unwrap_or(0.0), a.f(&["tz"]).unwrap_or(0.0)]);
                p.insert("translateX".into(), json!(t[0]));
                p.insert("translateY".into(), json!(t[1]));
                p.insert("translateZ".into(), json!(t[2]));
                p.insert("offset".into(), json!(a.f(&["off", "offset"]).unwrap_or(0.0)));
                p.insert("divisions".into(), json!(a.f(&["d", "divisions"]).unwrap_or(1.0)));
                p.insert("keepFacesTogether".into(), json!(a.b(&["kft", "keepFacesTogether"], true)));
                let r = s.apply_op(&id, "polyExtrudeFace", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polyExtrudeEdge" => simple_edge_op(s, &a, "polyExtrudeEdge", |a, p| {
            p.insert("offset".into(), json!(a.f(&["off", "offset"]).unwrap_or(0.5)));
        }),
        "polySmooth" => simple_obj_op(s, &a, "polySmoothFace", |a, p| {
            p.insert("divisions".into(), json!(a.f(&["dv", "divisions"]).unwrap_or(1.0)));
        }),
        "polySubdivideFacet" => simple_obj_op(s, &a, "polySubdFace", |a, p| {
            p.insert("divisions".into(), json!(a.f(&["dv", "divisions"]).unwrap_or(1.0)));
        }),
        "polyTriangulate" => simple_face_op(s, &a, "polyTriangulate", true),
        "polyQuad" => simple_obj_op(s, &a, "polyQuad", |a, p| {
            p.insert("angle".into(), json!(a.f(&["a", "angle"]).unwrap_or(30.0)));
        }),
        "polyNormal" => simple_face_op(s, &a, "polyNormal", true),
        "polyPoke" => simple_face_op(s, &a, "polyPoke", true),
        "polyCloseBorder" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let mut p = Params::new();
                let e = op_edges(s, &a, &id);
                if !e.is_empty() {
                    p.insert("edges".into(), crate::params::edges_value(&e));
                }
                s.apply_op(&id, "polyCloseBorder", p, history_on(&a));
                s.comp.remove(&id);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err("Select a polygon object.".into());
            }
            Ok(strs(out))
        }
        "polyMirrorFace" => simple_obj_op(s, &a, "polyMirror", |a, p| {
            p.insert("axis".into(), json!(a.f(&["ma", "mirrorAxis", "axis"]).unwrap_or(0.0)));
            p.insert("position".into(), json!(a.f(&["p", "pivot"]).unwrap_or(0.0)));
            p.insert("merge".into(), json!(a.b(&["mm", "mergeMode"], true)));
            p.insert("threshold".into(), json!(a.f(&["mt", "mergeThreshold"]).unwrap_or(0.001)));
        }),
        "polyMergeVertex" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let v = op_verts(s, &a, &id);
                let mut p = Params::new();
                if !v.is_empty() {
                    p.insert("verts".into(), json!(v));
                }
                p.insert("threshold".into(), json!(a.f(&["d", "distance"]).unwrap_or(0.01)));
                s.apply_op(&id, "polyMergeVert", p, history_on(&a));
                s.comp.remove(&id);
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polyDelFacet" => {
            delete_components_for(s, &a, Some(CompMode::Face), false);
            Ok(Val::None)
        }
        "polyDelEdge" => {
            let clean = a.b(&["cv", "cleanVertices"], false);
            delete_components_for(s, &a, Some(CompMode::Edge), clean);
            Ok(Val::None)
        }
        "polyDelVertex" => {
            delete_components_for(s, &a, Some(CompMode::Vertex), false);
            Ok(Val::None)
        }
        "polyUnite" => {
            let ts = mesh_targets(s, &a);
            let o = s.combine(&ts).ok_or("polyUnite: select two or more polygon objects")?;
            if let Some(n) = a.s(&["n", "name"]) {
                rename(s, &o, &n);
            }
            s.select(std::slice::from_ref(&o), SelMode::Replace);
            Ok(Val::Array(vec![Val::Str(s.name_of(&o))]))
        }
        "polySeparate" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                out.extend(s.separate(&id));
            }
            s.select(&out, SelMode::Replace);
            Ok(strs(out.iter().map(|i| s.name_of(i)).collect()))
        }
        "polyCBoolOp" | "polyBoolOp" => {
            let ts = mesh_targets(s, &a);
            if ts.len() < 2 {
                return Err("Select two polygon objects (first = A, second = B).".into());
            }
            let op = a.f(&["op", "operation"]).unwrap_or(1.0) as i64 - 1;
            let (am, bm) = (ts[0].clone(), ts[1].clone());
            let mat = s.node(&am).unwrap().mesh().unwrap().material.clone();
            let o = s.create_mesh_from(Default::default(), "polySurface1", Some(&mat), None);
            s.clear_history(&o);
            let mut p = Params::new();
            p.insert("a".into(), json!(am));
            p.insert("b".into(), json!(bm));
            p.insert("operation".into(), json!(op.clamp(0, 2)));
            s.add_history(&o, "polyCBoolOp", p);
            if let Some(e) = s.history_node(&o, 0).and_then(|h| h.error) {
                s.delete_node(&o);
                return Err(e);
            }
            s.center_pivot(&o);
            for x in [&am, &bm] {
                s.set_attr(&NodeRef::Dag(x.clone()), "visibility", json!(0));
            }
            if let Some(n) = a.s(&["n", "name"]) {
                rename(s, &o, &n);
            }
            s.select(std::slice::from_ref(&o), SelMode::Replace);
            Ok(result_names(s, &o))
        }
        "polyBevel" | "polyBevel3" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let mut e = op_edges(s, &a, &id);
                if e.is_empty() {
                    // faces bevel their border edges; an object bevels every edge
                    let f = op_faces(s, &a, &id, false);
                    if !f.is_empty() {
                        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
                        let set: std::collections::HashSet<usize> = f.iter().copied().collect();
                        let topo = pm.topo();
                        e = topo.edges.iter().enumerate().filter(|(i, _)| topo.edge_faces[*i].iter().filter(|x| set.contains(x)).count() == 1).map(|(_, e)| *e).collect();
                    }
                }
                let mut p = Params::new();
                if !e.is_empty() {
                    p.insert("edges".into(), crate::params::edges_value(&e));
                }
                p.insert("fraction".into(), json!(a.f(&["f", "fraction"]).unwrap_or(0.5)));
                p.insert("segments".into(), json!(a.f(&["segments", "s"]).unwrap_or(1.0).round().clamp(1.0, 50.0) as i64));
                p.insert("depth".into(), json!(a.f(&["depth", "d"]).unwrap_or(1.0)));
                p.insert("mitering".into(), json!(a.f(&["mitering", "mi"]).unwrap_or(0.0).round().clamp(0.0, 1.0) as i64));
                p.insert("miterAlong".into(), json!(a.f(&["miterAlong", "miter_along", "ma"]).unwrap_or(0.0).round().clamp(0.0, 1.0) as i64));
                p.insert("chamfer".into(), json!(a.b(&["chamfer"], true)));
                p.insert("subdivideNgons".into(), json!(a.b(&["subdivideNgons", "sn"], true)));
                p.insert("offsetAsFraction".into(), json!(a.b(&["offsetAsFraction", "oaf"], true)));
                p.insert("offset".into(), json!(a.f(&["offset", "o"]).unwrap_or(0.2)));
                p.insert("forceParallel".into(), json!(a.b(&["forceParallel", "fp"], false)));
                p.insert("angleTolerance".into(), json!(a.f(&["angleTolerance", "at"]).unwrap_or(180.0)));
                p.insert("mergeVertices".into(), json!(a.b(&["mergeVertices", "mv"], false)));
                p.insert("mergeVertexTolerance".into(), json!(a.f(&["mergeVertexTolerance", "mvt"]).unwrap_or(0.0)));
                p.insert("smoothingAngle".into(), json!(a.f(&["smoothingAngle", "sa"]).unwrap_or(30.0)));
                // Maya's polyBevel3 -worldSpace: bevel in world space using the object's world
                // matrix at creation, then store the result back in local space.
                let ws = a.b(&["ws", "worldSpace"], false);
                p.insert("worldSpace".into(), json!(ws));
                if ws {
                    p.insert("inputMatrix".into(), json!(s.world_matrix(&id).to_cols_array()));
                }
                let r = s.apply_op(&id, "polyBevel", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err("Select edges, faces or a polygon object.".into());
            }
            Ok(strs(out))
        }
        "joint" if a.has(&["e", "edit"]) => {
            // joint -e -oj xyz: orient the joints (and their children)
            let js: Vec<Id> = targets(s, &a).into_iter().filter(|i| s.node(i).is_some_and(|n| n.kind == "joint")).collect();
            if js.is_empty() {
                return Err("joint -e: select joints".into());
            }
            s.orient_hierarchy(&js);
            Ok(Val::None)
        }
        "ikHandle" => {
            let ts = targets(s, &a);
            let sj = a.s(&["sj", "startJoint"]).and_then(|n| s.find(&n)).or_else(|| ts.first().cloned()).ok_or("ikHandle: no start joint")?;
            let ee = a.s(&["ee", "endEffector"]).and_then(|n| s.find(&n)).or_else(|| ts.last().cloned()).ok_or("ikHandle: no end joint")?;
            let sol = a.s(&["sol", "solver"]).unwrap_or("ikRPsolver".into());
            let h = s.create_ik_handle(&sj, &ee, &sol)?;
            if let Some(n) = a.s(&["n", "name"]) {
                rename(s, &h, &n);
            }
            s.select(std::slice::from_ref(&h), SelMode::Replace);
            Ok(Val::Array(vec![Val::Str(s.name_of(&h))]))
        }
        "insertJoint" => {
            let j = targets(s, &a).into_iter().find(|i| s.node(i).is_some_and(|n| n.kind == "joint")).ok_or("insertJoint: select a joint")?;
            let n = s.insert_joint(&j)?;
            s.select(std::slice::from_ref(&n), SelMode::Replace);
            Ok(Val::Str(s.name_of(&n)))
        }
        "mirrorJoint" => {
            let j = targets(s, &a).into_iter().find(|i| s.node(i).is_some_and(|n| n.kind == "joint")).ok_or("mirrorJoint: select the root joint")?;
            let axis = if a.has(&["mxz", "mirrorXZ"]) { 1 } else if a.has(&["mxy", "mirrorXY"]) { 2 } else { 0 };
            let sr: Vec<String> = a.flags.iter().find(|(k, _)| k == "sr" || k == "searchReplace").map(|(_, v)| v.iter().map(|x| x.str()).collect()).unwrap_or_default();
            let n = s.mirror_joints(&j, axis, sr.first().map(|x| x.as_str()).unwrap_or(""), sr.get(1).map(|x| x.as_str()).unwrap_or(""));
            s.select(std::slice::from_ref(&n), SelMode::Replace);
            Ok(Val::Str(s.name_of(&n)))
        }
        "cluster" | "softMod" => {
            // components (or whole meshes) get a cluster / soft mod handle at their centre
            let meshes = mesh_targets(s, &a);
            if meshes.is_empty() {
                return Err(format!("{name}: select vertices or meshes"));
            }
            let mut entries = vec![];
            let mut c = DVec3::ZERO;
            let mut n = 0.0f64;
            for m in &meshes {
                let comps = s.comp_editing() || a.strings().iter().any(|t| t.contains('['));
                let vs: Vec<u32> = if comps { op_verts(s, &a, m) } else { (0..s.node(m).unwrap().mesh().unwrap().mesh.v.len() as u32).collect() };
                let wm = s.world_matrix(m);
                let pm = &s.node(m).unwrap().mesh().unwrap().mesh;
                for v in &vs {
                    c += wm.transform_point3(pm.v[*v as usize]);
                    n += 1.0;
                }
                entries.push((m.clone(), vs));
            }
            let c = c / n.max(1.0);
            let kind = "clusterHandle";
            let base = a.s(&["n", "name"]).unwrap_or(format!("{name}1"));
            let h = s.create_handle(kind, &format!("{base}Handle"));
            s.nodes.get_mut(&h).unwrap().xf.t = c.to_array();
            let bind = s.world_matrix(&h).to_cols_array();
            s.set_rig(&h, json!({ "deformer": name, "name": base }));
            let mut out = vec![];
            for (m, vs) in entries {
                let mut p = Params::new();
                p.insert("handle".into(), json!(h));
                p.insert("owner".into(), json!(m));
                p.insert("bind".into(), json!(bind));
                p.insert("envelope".into(), json!(1.0));
                if name == "cluster" {
                    let w: serde_json::Map<String, serde_json::Value> = vs.iter().map(|v| (v.to_string(), json!(1.0))).collect();
                    p.insert("weights".into(), serde_json::Value::Object(w));
                } else {
                    p.insert("center".into(), json!(c.to_array()));
                    p.insert("falloffRadius".into(), json!(a.f(&["fr", "falloffRadius"]).unwrap_or(5.0)));
                }
                s.add_history(&m, name, p);
                s.comp.remove(&m);
                out.push(last_history_name(s, &m));
            }
            s.set_comp_mode(None);
            s.select(std::slice::from_ref(&h), SelMode::Replace);
            out.push(s.name_of(&h));
            Ok(strs(out))
        }
        "lattice" => {
            let meshes: Vec<Id> = targets(s, &a).iter().flat_map(|t| s.subtree(t)).filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if meshes.is_empty() {
                return Err("lattice: select meshes".into());
            }
            let dv = a.v3(&["dv", "divisions"]).unwrap_or([2.0, 5.0, 2.0]).map(|x| x.round().clamp(2.0, 12.0) as usize);
            let mut bb = Aabb::EMPTY;
            for m in &meshes {
                bb.union(&s.world_bbox(m));
            }
            let sz = (bb.size() * 1.02).max(DVec3::splat(0.1));
            let base = a.s(&["n", "name"]).unwrap_or("ffd1".into());
            let h = s.create_handle("lattice", &format!("{base}Lattice"));
            {
                let n = s.nodes.get_mut(&h).unwrap();
                n.xf.t = bb.center().to_array();
                n.xf.s = sz.to_array();
                n.extra = json!({ "envelope": 1.0, "sDivisions": dv[0], "tDivisions": dv[1], "uDivisions": dv[2] });
            }
            let wm = s.world_matrix(&h).to_cols_array();
            s.set_rig(&h, json!({ "deformer": "ffd", "name": base, "base": wm, "pts": crate::deformers::lattice_grid(dv), "sel": [] }));
            let mut out = vec![];
            for m in &meshes {
                let mut p = Params::new();
                p.insert("handle".into(), json!(h));
                p.insert("owner".into(), json!(m));
                p.insert("envelope".into(), json!(1.0));
                s.add_history(m, "ffd", p);
                out.push(last_history_name(s, m));
            }
            s.select(std::slice::from_ref(&h), SelMode::Replace);
            out.push(s.name_of(&h));
            Ok(strs(out))
        }
        "blendShape" => {
            // blendShape target1 target2 ... base: weights become channels on the base mesh
            let ms: Vec<Id> = targets(s, &a).into_iter().filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if ms.len() < 2 {
                return Err("blendShape: select the target shapes, then the base mesh last".into());
            }
            let base = ms.last().unwrap().clone();
            let bv = s.node(&base).unwrap().mesh().unwrap().mesh.v.clone();
            let mut tlist = vec![];
            for t in &ms[..ms.len() - 1] {
                let tv = &s.node(t).unwrap().mesh().unwrap().mesh.v;
                if tv.len() != bv.len() {
                    s.msg(MsgKind::Warning, format!("// Warning: {} has a different number of vertices than {}; skipped.", s.name_of(t), s.name_of(&base)));
                    continue;
                }
                let d: Vec<serde_json::Value> = bv.iter().zip(tv).enumerate().filter(|(_, (b, t))| (**t - **b).abs().max_element() > 1e-7).map(|(i, (b, t))| json!([i, t.x - b.x, t.y - b.y, t.z - b.z])).collect();
                let mut nm = s.name_of(t);
                while s.node(&base).and_then(|n| n.extra.get(&nm)).is_some() {
                    nm.push('_');
                }
                s.set_extra(&base, &nm, json!(0.0));
                tlist.push(json!({ "name": nm, "id": t, "d": d }));
            }
            // add to an existing blend shape node on the base, or make one
            let existing = s.history_find(&base, "blendShape");
            match existing {
                Some(i) => {
                    let mut all = s.get_attr(&NodeRef::History(base.clone(), i), "targets").unwrap_or(json!([]));
                    all.as_array_mut().unwrap().extend(tlist);
                    s.set_history_param(&base, i, "targets", all);
                }
                None => {
                    let mut p = Params::new();
                    p.insert("owner".into(), json!(base));
                    p.insert("targets".into(), serde_json::Value::Array(tlist));
                    p.insert("envelope".into(), json!(1.0));
                    s.add_history(&base, "blendShape", p);
                }
            }
            s.select(std::slice::from_ref(&base), SelMode::Replace);
            Ok(Val::Str(last_history_name(s, &base)))
        }
        "hikCreateSkeleton" => {
            let name = s.hik_create_skeleton(&a.s(&["n", "name"]).unwrap_or("Character1".into()), a.f(&["h", "height"]).unwrap_or(170.0), a.f(&["sp", "spines"]).unwrap_or(3.0) as usize, a.f(&["f", "fingers"]).is_none_or(|f| f != 0.0))?;
            let hips = s.hik_character(&name).and_then(|c| c.joints.get("Hips").cloned());
            if let Some(h) = hips {
                s.select(&[h], SelMode::Replace);
            }
            Ok(Val::Str(name))
        }
        "hikCreateCharacter" => {
            let root = targets(s, &a).into_iter().next().ok_or("hikCreateCharacter: select the skeleton's root joint")?;
            Ok(Val::Str(s.hik_define(&root, a.s(&["n", "name"]).as_deref())?))
        }
        "hikCreateControlRig" | "hikDeleteControlRig" | "hikDeleteCharacter" | "hikBake" | "hikSetSource" | "hikSetSlot" => {
            let args = a.strings();
            let ch = args.first().cloned().or_else(|| s.characters.last().map(|c| c.name.clone())).ok_or(format!("{name}: no character"))?;
            if s.hik_character(&ch).is_none() {
                return Err(format!("{name}: no character named {ch}"));
            }
            match name {
                "hikCreateControlRig" => {
                    let r = s.hik_create_control_rig(&ch)?;
                    Ok(Val::Str(s.name_of(&r)))
                }
                "hikDeleteControlRig" => {
                    s.hik_delete_control_rig(&ch);
                    Ok(Val::None)
                }
                "hikDeleteCharacter" => {
                    s.hik_delete(&ch);
                    Ok(Val::None)
                }
                "hikSetSource" => {
                    s.hik_set_source(&ch, &a.s(&["s", "source"]).unwrap_or_default())?;
                    Ok(Val::None)
                }
                "hikSetSlot" => {
                    // hikSetSlot character slot [joint]
                    let slot = args.get(1).ok_or("hikSetSlot: character slot [joint]")?;
                    if !crate::hik::SLOTS.iter().any(|x| x.0 == slot) {
                        return Err(format!("hikSetSlot: unknown slot {slot}"));
                    }
                    let j = match args.get(2) {
                        Some(n) => Some(s.find(n).ok_or(format!("hikSetSlot: no joint {n}"))?),
                        None => None,
                    };
                    s.hik_set_slot(&ch, slot, j.as_deref());
                    Ok(Val::None)
                }
                _ => {
                    let (st, et) = (a.f(&["st", "startTime"]).unwrap_or(s.time.start), a.f(&["et", "endTime"]).unwrap_or(s.time.end));
                    Ok(Val::Int(s.hik_bake(&ch, st, et)? as i64))
                }
            }
        }
        "hikListCharacters" => Ok(strs(s.characters.iter().map(|c| c.name.clone()).collect())),
        "poleVectorConstraint" => {
            let mut ts = targets(s, &a);
            let driven = ts.pop().ok_or("poleVectorConstraint: select the target, then the IK handle")?;
            if s.node(&driven).map(|n| n.kind.as_str()) != Some("ikHandle") || ts.is_empty() {
                return Err("Pole vector constraint needs a target and an IK handle (rotate plane solver) selected last".into());
            }
            let name = s.add_constraint("poleVector", ts, &driven, false);
            Ok(Val::Str(name))
        }
        "setDrivenKeyframe" => {
            // setDrivenKeyframe -cd driver.attr driven.attr ...
            let cd = a.s(&["cd", "currentDriver"]).ok_or("setDrivenKeyframe: -cd driver.attribute required")?;
            let (dn, da) = cd.split_once('.').ok_or("setDrivenKeyframe: -cd expects node.attribute")?;
            let drv = s.find(dn).ok_or(format!("No object matches name: {dn}"))?;
            let mut n = 0;
            for t in a.strings() {
                let (on, oa) = match t.split_once('.') {
                    Some((o, at)) => (o.to_string(), at.to_string()),
                    None => (t.clone(), a.s(&["at", "attribute"]).ok_or("setDrivenKeyframe: -at attribute required")?),
                };
                let id = s.find(&on).ok_or(format!("No object matches name: {on}"))?;
                s.set_driven_key(&id, &oa, &drv, da);
                n += 1;
            }
            if n == 0 {
                return Err("setDrivenKeyframe: name the driven node.attribute".into());
            }
            Ok(Val::Int(n))
        }
        "pathAnimation" => {
            let c = a.s(&["c", "curve"]).and_then(|n| s.find(&n)).ok_or("pathAnimation: -c curve required")?;
            let follow = a.b(&["f", "follow"], true);
            let fa = a.s(&["fa", "followAxis"]).unwrap_or("x".into());
            let ua = a.s(&["ua", "upAxis"]).unwrap_or("y".into());
            let objs: Vec<Id> = targets(s, &a).into_iter().filter(|i| *i != c).collect();
            if objs.is_empty() {
                return Err("pathAnimation: select the objects to animate".into());
            }
            for o in &objs {
                s.attach_motion_path(o, &c, follow, &fa, &ua);
            }
            Ok(strs(objs.iter().map(|o| s.name_of(o)).collect()))
        }
        "removeConstraints" => {
            let ts = targets(s, &a);
            Ok(Val::Int(s.remove_constraints(&ts) as i64))
        }
        "deleteDeformers" => {
            // deformer history on the selected meshes, and the selected handles
            let ts = targets(s, &a);
            let mut n = 0;
            for t in ts.iter().flat_map(|t| s.subtree(t)).collect::<Vec<_>>() {
                if s.node(&t).is_some_and(|n| n.mesh().is_some()) {
                    let removed = s.remove_history_types(&t, &["cluster", "softMod", "ffd", "blendShape", "skinCluster", "bend", "flare", "sine", "squash", "twist", "wave"]);
                    n += removed;
                    if let Some(x) = s.nodes.get_mut(&t) {
                        if let Some(e) = x.extra.as_object_mut() {
                            e.retain(|_, v| !v.is_number() || removed == 0);
                        }
                    }
                }
            }
            for h in ts.iter().filter(|t| s.node(t).is_some_and(|n| matches!(n.kind.as_str(), "deformer" | "clusterHandle" | "lattice"))).cloned().collect::<Vec<_>>() {
                for m in s.nodes.values().filter(|n| n.mesh().is_some_and(|mesh| mesh.history.iter().any(|hid| s.deps.node(hid).is_some_and(|x| x.attrs.get("handle").and_then(|v| v.as_str()) == Some(h.as_str()))))).map(|n| n.id.clone()).collect::<Vec<_>>() {
                    let dead: Vec<Id> = s.node(&m).and_then(|n| n.mesh()).map(|mesh| mesh.history.iter().filter(|hid| s.deps.node(hid).is_some_and(|x| x.attrs.get("handle").and_then(|v| v.as_str()) == Some(h.as_str()))).cloned().collect()).unwrap_or_default();
                    for hid in dead {
                        s.remove_history_node(&m, &hid);
                    }
                    s.evaluate(&m, 0);
                    n += 1;
                }
            }
            for h in s.orphan_deformer_handles() {
                s.delete_node(&h);
            }
            s.touch();
            Ok(Val::Int(n as i64))
        }
        "joint" => {
            // a selected joint becomes the parent, like Maya's Joint Tool
            let parent = s.lead().filter(|l| s.node(l).is_some_and(|n| n.kind == "joint")).cloned();
            let nm = a.s(&["n", "name"]).unwrap_or("joint1".into());
            let id = s.create_handle("joint", &nm);
            if let Some(r) = a.f(&["rad", "radius"]) {
                s.nodes.get_mut(&id).unwrap().passthrough.insert("rig".into(), json!({ "radius": r }));
            }
            if let Some(p) = &parent {
                s.reparent(&id, Some(p), None);
            }
            if let Some(p) = a.v3(&["p", "position"]) {
                let pw = s.parent_world(&id);
                let local = pw.inverse().transform_point3(DVec3::from_array(p));
                let n = s.nodes.get_mut(&id).unwrap();
                n.xf = Xform { t: local.to_array(), ..Default::default() };
            }
            s.select(std::slice::from_ref(&id), SelMode::Replace);
            Ok(Val::Str(s.name_of(&id)))
        }
        "skinCluster" if a.has(&["ub", "unbind"]) => {
            let mut n = 0;
            for t in targets(s, &a).iter().flat_map(|t| s.subtree(t)).collect::<Vec<_>>() {
                n += s.remove_history_types(&t, &["skinCluster"]);
            }
            Ok(Val::Int(n as i64))
        }
        "skinCluster" => {
            let ts = targets(s, &a);
            let mut joints: Vec<Id> = vec![];
            for t in &ts {
                for i in s.subtree(t) {
                    if s.node(&i).is_some_and(|n| n.kind == "joint") && !joints.contains(&i) {
                        joints.push(i);
                    }
                }
            }
            let meshes: Vec<Id> = ts.iter().flat_map(|t| s.subtree(t)).filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if joints.is_empty() || meshes.is_empty() {
                return Err("skinCluster: select joints and a polygon object".into());
            }
            let mi = a.f(&["mi", "maximumInfluences"]).unwrap_or(3.0) as usize;
            let mut out = vec![];
            for m in &meshes {
                let p = crate::skin::bind(s, m, &joints, mi);
                s.add_history(m, "skinCluster", p);
                out.push(last_history_name(s, m));
            }
            Ok(strs(out))
        }
        "parentConstraint" | "pointConstraint" | "orientConstraint" | "scaleConstraint" | "aimConstraint" => {
            let mut ts = targets(s, &a);
            if ts.len() < 2 {
                return Err(format!("{name}: select target(s) then the object to constrain"));
            }
            let driven = ts.pop().unwrap();
            let kind = name.trim_end_matches("Constraint");
            let mo = a.b(&["mo", "maintainOffset"], false);
            let c = s.add_constraint(kind, ts, &driven, mo);
            if let (Some(aim), Some(c)) = (a.v3(&["aim", "aimVector"]), s.constraints.last_mut()) {
                c.aim = aim;
            }
            Ok(strs(vec![c]))
        }
        "emitter" | "fireEffect" | "smokeEffect" => {
            let ty = a.s(&["type"]).unwrap_or(if name == "emitter" { "omni".into() } else { "directional".into() });
            let sel_mesh = s.sel.iter().find(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).cloned();
            let id = s.create_emitter(&ty, a.s(&["n", "name"]).as_deref().unwrap_or("emitter1"));
            let set = |s: &mut Scene, k: &str, v: serde_json::Value| {
                s.nodes.get_mut(&id).unwrap().extra[k] = v;
            };
            if let Some(src) = &sel_mesh {
                if ty == "surface" {
                    set(s, "source", json!(src));
                }
                let c = s.world_bbox(src).center();
                s.nodes.get_mut(&id).unwrap().xf.t = c.to_array();
            }
            if let Some(p) = a.v3(&["pos", "position"]) {
                s.nodes.get_mut(&id).unwrap().xf.t = p;
            }
            for (flag, key) in [("r", "rate"), ("spd", "speed"), ("sp", "spread"), ("lsp", "lifespan"), ("dx", "directionX"), ("dy", "directionY"), ("dz", "directionZ")] {
                if let Some(v) = a.f(&[flag, key]) {
                    set(s, key, json!(v));
                }
            }
            match name {
                "fireEffect" => {
                    for (k, v) in [("rate", json!(400.0)), ("speed", json!(2.0)), ("spread", json!(0.35)), ("lifespan", json!(0.9)), ("color", json!([1.0, 0.75, 0.2])), ("endColor", json!([0.8, 0.1, 0.0])), ("size", json!(5.0))] {
                        set(s, k, v);
                    }
                    let t = s.create_field("turbulence");
                    s.nodes.get_mut(&t).unwrap().extra["magnitude"] = json!(3.0);
                    s.connect_dynamic(&t, std::slice::from_ref(&id), true);
                }
                "smokeEffect" => {
                    for (k, v) in [("rate", json!(120.0)), ("speed", json!(1.0)), ("spread", json!(0.25)), ("lifespan", json!(4.0)), ("color", json!([0.55, 0.55, 0.55])), ("endColor", json!([0.25, 0.25, 0.25])), ("size", json!(7.0))] {
                        set(s, k, v);
                    }
                    let t = s.create_field("turbulence");
                    s.nodes.get_mut(&t).unwrap().extra["magnitude"] = json!(1.0);
                    s.connect_dynamic(&t, std::slice::from_ref(&id), true);
                }
                _ => {}
            }
            s.select(std::slice::from_ref(&id), SelMode::Replace);
            s.dynamics.frame = None;
            Ok(Val::Str(s.name_of(&id)))
        }
        "distanceDimension" => {
            let p0 = a.v3(&["sp", "startPoint"]).map(DVec3::from_array).unwrap_or(DVec3::ZERO);
            let p1 = a.v3(&["ep", "endPoint"]).map(DVec3::from_array).unwrap_or(DVec3::new(1.0, 0.0, 0.0));
            let (d, _, _) = s.create_distance(p0, p1);
            s.select(std::slice::from_ref(&d), SelMode::Replace);
            Ok(Val::Str(s.node(&d).and_then(|n| n.shape_name.clone()).unwrap_or_else(|| s.name_of(&d))))
        }
        "instance" => {
            let ts: Vec<Id> = targets(s, &a).into_iter().filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if ts.is_empty() {
                return Err("instance: select polygon objects".into());
            }
            let mut out = vec![];
            for t in ts {
                if let Some(d) = s.make_instance(&t) {
                    out.push(d);
                }
            }
            if let (Some(n), Some(first)) = (a.s(&["n", "name"]), out.first()) {
                rename(s, first, &n);
            }
            s.select(&out, SelMode::Replace);
            s.touch();
            Ok(strs(out.iter().map(|i| s.name_of(i)).collect()))
        }
        "connectionInfo" => {
            let t = a.strings().first().cloned().ok_or("connectionInfo: node.attribute required")?;
            let (o, at) = t.split_once('.').ok_or(format!("{t}: expected node.attribute"))?;
            let r = s.resolve(o).ok_or(format!("No object matches name: {o}"))?;
            let (id, at) = s.resolve_plug(&r, at);
            let plug_ref = crate::graph::PlugRef::new(&id, &at);
            let input = s
                .conns
                .iter()
                .find(|c| c.dst == id && c.dst_attr == at)
                .cloned()
                .or_else(|| s.deps.source_of(&plug_ref).map(|p| Conn { src: p.node, src_attr: p.attr, dst: id.clone(), dst_attr: at.clone() }));
            let mut outs: Vec<Conn> = s.conns.iter().filter(|c| c.src == id && c.src_attr == at).cloned().collect();
            outs.extend(s.deps.destinations_of(&plug_ref).into_iter().map(|p| Conn { src: id.clone(), src_attr: at.clone(), dst: p.node, dst_attr: p.attr }));
            let plug = |s: &Scene, node: &str, attr: &str| s.ref_by_id(node).map(|r| format!("{}.{attr}", s.ref_name(&r))).unwrap_or_default();
            if a.has(&["sfd", "sourceFromDestination"]) {
                return Ok(Val::Str(input.map(|c| plug(s, &c.src, &c.src_attr)).unwrap_or_default()));
            }
            if a.has(&["dfs", "destinationFromSource"]) {
                return Ok(strs(outs.iter().map(|c| plug(s, &c.dst, &c.dst_attr)).collect()));
            }
            if a.has(&["id", "isDestination", "ied", "isExactDestination"]) {
                return Ok(Val::Int(input.is_some() as i64));
            }
            if a.has(&["is", "isSource", "ies", "isExactSource"]) {
                return Ok(Val::Int(!outs.is_empty() as i64));
            }
            Ok(Val::Str(String::new()))
        }
        // a host with Python claims `python` in Interp::call before it gets here
        "python" => Err("Python is not available in this build of Inca. Use the Rhai tab of the Script Editor for scripting beyond MEL.".into()),
        "echo" => {
            let m: Vec<String> = a.pos.iter().map(|v| v.str()).collect();
            s.msg(MsgKind::Result, m.join(" "));
            Ok(Val::Str(m.join(" ")))
        }
        "particle" => {
            let sp = a.f(&["grs", "gridSpacing"]).unwrap_or(0.5);
            let lo = a.v3(&["ll", "lowerLeft"]).map(DVec3::from_array).unwrap_or(DVec3::new(-2.25, 5.0, -2.25));
            let hi = a.v3(&["ur", "upperRight"]).map(DVec3::from_array).unwrap_or(DVec3::new(2.25, 5.0, 2.25));
            let id = s.create_particle_grid(lo.min(hi), lo.max(hi), sp);
            if let Some(n) = a.s(&["n", "name"]) {
                rename(s, &id, &n);
            }
            s.select(std::slice::from_ref(&id), SelMode::Replace);
            s.dynamics.frame = None;
            Ok(Val::Str(s.name_of(&id)))
        }
        "connectDynamic" => {
            let f = a.s(&["f", "fields"]).and_then(|n| s.find(&n)).ok_or("connectDynamic: -f field required")?;
            let objs: Vec<Id> = targets(s, &a).into_iter().filter(|i| *i != f).collect();
            if objs.is_empty() {
                return Err("connectDynamic: name the particle objects / rigid bodies".into());
            }
            s.connect_dynamic(&f, &objs, !a.has(&["d", "delete"]));
            Ok(strs(objs.iter().map(|o| s.name_of(o)).collect()))
        }
        "deleteRigidBody" => {
            let mut n = 0;
            for t in targets(s, &a) {
                n += s.remove_rigid(&t) as i64;
            }
            Ok(Val::Int(n))
        }
        "gravity" | "drag" | "turbulence" | "radial" | "vortex" | "air" => {
            // like Maya: selected particle objects / rigid bodies get connected to the new field
            let dynsel: Vec<Id> = s.sel.iter().filter(|i| s.node(i).is_some_and(|n| n.kind == "emitter" || n.extra.get("rigidBody").is_some())).cloned().collect();
            let id = s.create_field(name);
            if !dynsel.is_empty() {
                s.connect_dynamic(&id, &dynsel, true);
            }
            if let Some(m) = a.f(&["m", "magnitude"]) {
                s.nodes.get_mut(&id).unwrap().extra["magnitude"] = json!(m);
            }
            for (flag, key) in [("dx", "directionX"), ("dy", "directionY"), ("dz", "directionZ"), ("mxd", "maxDistance"), ("att", "attenuation"), ("f", "frequency")] {
                if let Some(v) = a.f(&[flag, key]) {
                    s.nodes.get_mut(&id).unwrap().extra[key] = json!(v);
                }
            }
            if let Some(p) = a.v3(&["pos", "position"]) {
                s.nodes.get_mut(&id).unwrap().xf.t = p;
            }
            s.select(std::slice::from_ref(&id), SelMode::Replace);
            s.dynamics.frame = None;
            Ok(Val::Str(s.name_of(&id)))
        }
        "rigidBody" => {
            let active = !a.has(&["passive", "pas"]);
            let ids: Vec<Id> = targets(s, &a).into_iter().filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if ids.is_empty() {
                return Err("rigidBody: select polygon objects".into());
            }
            for id in &ids {
                s.make_rigid(id, active);
                for (flag, key) in [("m", "mass"), ("b", "bounciness"), ("sf", "friction")] {
                    if let Some(v) = a.f(&[flag, key]) {
                        s.nodes.get_mut(id).unwrap().extra[key] = json!(v);
                    }
                }
            }
            Ok(strs(ids.iter().map(|i| format!("rigidBody_{}", s.name_of(i))).collect()))
        }
        "nonLinear" => {
            let kind = a.s(&["type"]).unwrap_or("bend".into());
            if !crate::deformers::KINDS.contains(&kind.as_str()) {
                return Err(format!("nonLinear: unknown type {kind}"));
            }
            let meshes: Vec<Id> = targets(s, &a).iter().flat_map(|t| s.subtree(t)).filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
            if meshes.is_empty() {
                return Err("nonLinear: select a polygon object".into());
            }
            // the handle covers the meshes: bounds -1..1 span their height
            let mut bb = Aabb::EMPTY;
            for m in &meshes {
                bb.union(&s.world_bbox(m));
            }
            let h = s.create_handle("deformer", &format!("{kind}1Handle"));
            let half = (bb.size().y * 0.5).max(0.01);
            {
                let n = s.nodes.get_mut(&h).unwrap();
                n.xf.t = bb.center().to_array();
                n.xf.s = [half; 3];
                n.extra = json!({ "deformer": kind });
            }
            let mut p = crate::deformers::defaults(&kind);
            for (f, v) in &a.flags {
                if p.contains_key(f) {
                    if let Some(x) = v.first() {
                        p.insert(f.clone(), json!(x.num()));
                    }
                }
            }
            p.insert("handle".into(), json!(h));
            let mut hist = String::new();
            for m in &meshes {
                let mut pm = p.clone();
                pm.insert("owner".into(), json!(m));
                s.add_history(m, &kind, pm);
                hist = last_history_name(s, m);
            }
            s.select(std::slice::from_ref(&h), SelMode::Replace);
            Ok(strs(vec![hist, s.name_of(&h)]))
        }
        "polyBridgeEdge" => {
            let targets = mesh_targets(s, &a);
            if targets.len() > 1 {
                return Err("Doesn't work with multiple objects selected.".into());
            }
            let input_curve = match a.s(&["inc", "inputCurve"]) {
                Some(name) => {
                    let cid = s.find(&name).ok_or_else(|| format!("No object matches name: {name}"))?;
                    if !matches!(s.node(&cid).map(|n| &n.shape), Some(Shape::Curve(_))) {
                        return Err(format!("polyBridgeEdge: {name} is not a curve"));
                    }
                    Some(cid)
                }
                None => None,
            };
            let ramp_keys = {
                let collect = |names: &[&str]| -> Vec<f64> {
                    a.flags.iter().filter(|(f, _)| names.contains(&f.as_str())).filter_map(|(_, v)| v.first().map(|x| x.num())).collect()
                };
                let cps = collect(&["cp", "taperCurve_Position"]);
                let cfvs = collect(&["cfv", "taperCurve_FloatValue"]);
                let cis = collect(&["ci", "taperCurve_Interp"]);
                let n = cps.len().max(cfvs.len()).max(cis.len());
                if n == 0 {
                    json!([[0.0, 1.0, 1]])
                } else {
                    let keys: Vec<serde_json::Value> = (0..n)
                        .map(|i| {
                            json!([
                                cps.get(i).copied().unwrap_or(0.0),
                                cfvs.get(i).copied().unwrap_or(1.0),
                                cis.get(i).copied().unwrap_or(1.0).round() as i64
                            ])
                        })
                        .collect();
                    json!(keys)
                }
            };
            let mut out = vec![];
            for id in targets {
                let e = op_edges(s, &a, &id);
                let faces = op_faces(s, &a, &id, false);
                if e.is_empty() && faces.len() != 2 {
                    continue;
                }
                let mut p = Params::new();
                if !e.is_empty() {
                    let mesh = s.node(&id).and_then(|n| n.mesh()).ok_or("Select a polygon mesh.")?;
                    crate::mesh::validate_bridge_edges(&mesh.mesh, &e)?;
                    p.insert("edges".into(), crate::params::edges_value(&e));
                } else {
                    let mesh = s.node(&id).and_then(|n| n.mesh()).ok_or("Select a polygon mesh.")?;
                    crate::mesh::validate_bridge_faces(&mesh.mesh, &faces)?;
                    p.insert("faces".into(), json!(faces));
                }
                p.insert("owner".into(), json!(id));
                let ctp = a.f(&["ctp", "curveType"]).unwrap_or(0.0).round() as i64;
                p.insert("divisions".into(), json!(a.f(&["dv", "divisions"]).unwrap_or(1.0).max(0.0).round() as i64));
                p.insert("twist".into(), json!(a.f(&["twt", "twist"]).unwrap_or(0.0)));
                p.insert("taper".into(), json!(a.f(&["tp", "taper"]).unwrap_or(1.0)));
                p.insert("taperCurve".into(), ramp_keys.clone());
                p.insert("bridgeOffset".into(), json!(a.f(&["bo", "bridgeOffset"]).unwrap_or(0.0).round() as i64));
                p.insert("curveType".into(), json!(ctp));
                p.insert("direction".into(), json!(a.f(&["d", "direction"]).unwrap_or(0.0).round() as i64));
                p.insert("sourceDirection".into(), json!(a.f(&["sd", "sourceDirection"]).unwrap_or(0.0).round() as i64));
                p.insert("targetDirection".into(), json!(a.f(&["td", "targetDirection"]).unwrap_or(0.0).round() as i64));
                p.insert("smoothingAngle".into(), json!(a.f(&["sma", "smoothingAngle"]).unwrap_or(30.0)));
                p.insert("reverse".into(), json!(a.b(&["rev", "reverse"], false)));
                p.insert("worldSpace".into(), json!(a.b(&["ws", "worldSpace"], false)));
                p.insert("startVert1".into(), json!(a.f(&["sv1", "startVert1"]).unwrap_or(-1.0).round() as i64));
                p.insert("startVert2".into(), json!(a.f(&["sv2", "startVert2"]).unwrap_or(-1.0).round() as i64));
                if let Some(cid) = &input_curve {
                    p.insert("inputCurve".into(), json!(cid));
                } else if ctp == 2 {
                    let guide = {
                        let mesh = s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.clone()).ok_or("Select a polygon mesh.")?;
                        if e.is_empty() {
                            crate::mesh::bridge_guide(&mesh, Some(&faces), None)
                        } else {
                            crate::mesh::bridge_guide(&mesh, None, Some(&e))
                        }
                    };
                    if let Some(g) = guide {
                        let wm = s.world_matrix(&id);
                        let mut curve = crate::mesh::bridge_implicit_curve(g.cs, g.ct, g.ns, g.nt);
                        for v in &mut curve.cvs {
                            *v = wm.transform_point3(*v);
                        }
                        let cid = s.create_curve(curve, "curve1");
                        s.reparent(&cid, Some(&id), None);
                        p.insert("inputCurve".into(), json!(cid));
                    }
                }
                let r = s.apply_op(&id, "polyBridgeEdge", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err("Select two sets of border edges or two faces to bridge.".into());
            }
            Ok(strs(out))
        }
        "polySoftEdge" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let e = op_edges(s, &a, &id);
                let mut p = Params::new();
                p.insert("angle".into(), json!(a.f(&["a", "angle"]).unwrap_or(180.0)));
                if !e.is_empty() {
                    p.insert("edges".into(), crate::params::edges_value(&e));
                }
                s.apply_op(&id, "polySoftEdge", p, history_on(&a));
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polyProjection" => {
            let mode = a.s(&["t", "type"]).unwrap_or("planar".into()).to_lowercase();
            let axis = match a.s(&["md", "mapDirection"]).as_deref() {
                Some("x") | Some("X") => 0,
                Some("z") | Some("Z") => 2,
                _ => 1,
            };
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let faces = op_faces(s, &a, &id, false);
                let mut p = Params::new();
                p.insert("mode".into(), json!(mode));
                p.insert("axis".into(), json!(axis));
                if !faces.is_empty() {
                    p.insert("faces".into(), json!(faces));
                }
                s.apply_op(&id, "polyProj", p, history_on(&a));
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polySplitRing" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let e = op_edges(s, &a, &id);
                let Some(&(x, y)) = e.first() else { continue };
                let mut p = Params::new();
                p.insert("edge".into(), json!([x, y]));
                p.insert("t".into(), json!(a.f(&["wt", "weight"]).unwrap_or(0.5)));
                p.insert("multiple".into(), json!(a.f(&["div", "divisions"]).unwrap_or(1.0)));
                let r = s.apply_op(&id, "polySplitRing", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polyChipOff" | "polyDuplicateAndConnect" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let f = op_faces(s, &a, &id, false);
                if f.is_empty() {
                    continue;
                }
                if let Some(n) = s.extract_faces(&id, &f, !a.b(&["dup", "duplicate"], true) || name == "polyDuplicateAndConnect", history_on(&a)) {
                    out.push(s.name_of(&n));
                }
                s.comp.remove(&id);
            }
            Ok(strs(out))
        }
        "revolve" => curve_surface(s, &a, "revolve"),
        "loft" => curve_surface(s, &a, "loft"),
        "extrude" => curve_surface(s, &a, "extrude"),
        "planarSrf" => curve_surface(s, &a, "planarTrim"),
        "closeCurve" | "openCurve" => {
            let form = if name == "closeCurve" { "periodic" } else { "open" };
            let mut out = vec![];
            for id in targets(s, &a) {
                if let Some(Shape::Curve(c)) = s.nodes.get_mut(&id).map(|n| &mut n.shape) {
                    c.form = form.into();
                    out.push(id.clone());
                }
                if let Some(n) = s.nodes.get_mut(&id) {
                    n.rev += 1;
                }
                s.refresh_dependents(&id);
            }
            if out.is_empty() {
                return Err(format!("{name}: select a curve"));
            }
            s.touch();
            Ok(strs(out.iter().map(|i| s.name_of(i)).collect()))
        }
        "rebuildCurve" | "reverseCurve" => {
            for id in targets(s, &a) {
                if let Some(Shape::Curve(c)) = s.node(&id).map(|n| n.shape.clone()) {
                    let nc = if name == "reverseCurve" { c.reversed() } else { c.rebuilt(a.f(&["s", "spans"]).unwrap_or(4.0) as usize, a.f(&["d", "degree"]).unwrap_or(3.0) as usize) };
                    if let Some(n) = s.nodes.get_mut(&id) {
                        n.shape = Shape::Curve(nc);
                        n.rev += 1;
                    }
                    s.refresh_dependents(&id);
                }
            }
            s.touch();
            Ok(Val::None)
        }
        "nurbsToPoly" => {
            let mut out = vec![];
            for id in targets(s, &a) {
                if let Some(m) = s.nodes.get_mut(&id).and_then(|n| n.mesh_mut()) {
                    m.nurbs = false;
                    let pm = std::sync::Arc::make_mut(&mut m.mesh);
                    pm.display_edges = None;
                    pm.soft_angle = 60.0;
                    let pm = std::sync::Arc::clone(&m.mesh);
                    s.bake_mesh(&id, pm);
                    out.push(s.name_of(&id));
                }
            }
            Ok(strs(out))
        }
        "displaySmoothness" => {
            let lvl = a.f(&["po", "polygonObject"]).map(|x| if x >= 3.0 { 2.0 } else { 0.0 }).unwrap_or(0.0);
            for id in targets(s, &a) {
                s.set_attr(&NodeRef::Dag(id), "smoothLevel", json!(lvl));
            }
            Ok(Val::None)
        }
        "file" => file_cmd(s, &a),
        "polyChamferVtx" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let v: Vec<u32> = if (s.comp_editing() && s.comp_mode == Some(CompMode::Vertex)) || a.strings().iter().any(|t| t.contains(".vtx[")) { op_verts(s, &a, &id) } else { vec![] };
                if v.is_empty() {
                    continue;
                }
                // Maya's positional form: polyChamferVtx 1 <width> 0
                let w = a.f(&["w", "width"]).or_else(|| a.pos.get(1).map(|x| x.num()).filter(|x| *x > 0.0)).unwrap_or(0.25);
                let mut p = Params::new();
                p.insert("verts".into(), json!(v));
                p.insert("width".into(), json!(w));
                let r = s.apply_op(&id, "polyChamferVtx", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err("Select vertices to chamfer".into());
            }
            Ok(strs(out))
        }
        "polyConnectComponents" => {
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let pm = s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.clone()).unwrap_or_default();
                let cs = s.comp_sel(&id);
                let pts: Vec<serde_json::Value> = if s.comp_editing() && s.comp_mode == Some(CompMode::Vertex) && cs.v.len() >= 2 {
                    cs.v.iter().map(|v| json!({ "vertex": v })).collect()
                } else {
                    let es = op_edges(s, &a, &id);
                    if es.len() < 2 {
                        continue;
                    }
                    // order the edges so each shares a face with the next
                    let topo = pm.topo();
                    let faces_of = |e: (u32, u32)| topo.edge(e.0, e.1).map(|i| topo.edge_faces[i].clone()).unwrap_or_default();
                    let mut order = vec![es[0]];
                    let mut used = vec![false; es.len()];
                    used[0] = true;
                    while order.len() < es.len() {
                        let last = faces_of(*order.last().unwrap());
                        let Some(i) = (0..es.len()).find(|&i| !used[i] && faces_of(es[i]).iter().any(|f| last.contains(f))) else { break };
                        used[i] = true;
                        order.push(es[i]);
                    }
                    order.iter().map(|e| json!({ "edge": [e.0, e.1], "t": 0.5 })).collect()
                };
                if pts.len() < 2 {
                    continue;
                }
                let mut p = Params::new();
                p.insert("points".into(), serde_json::Value::Array(pts));
                let r = s.apply_op(&id, "polySplit", p, history_on(&a));
                apply_op_selection(s, &id, &r);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err("Select two or more vertices or edges to connect".into());
            }
            Ok(strs(out))
        }
        "polyCollapseEdge" | "polyCollapseFacet" => {
            // every selected edge / face collapses to its centre
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let groups: Vec<Vec<u32>> = if name == "polyCollapseEdge" {
                    op_edges(s, &a, &id).into_iter().map(|(x, y)| vec![x, y]).collect()
                } else {
                    let pm = s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.clone()).unwrap_or_default();
                    op_faces(s, &a, &id, false).into_iter().filter_map(|f| pm.f.get(f).cloned()).collect()
                };
                if groups.is_empty() {
                    continue;
                }
                let mut p = Params::new();
                p.insert("groups".into(), json!(groups));
                s.apply_op(&id, "polyMergeCenter", p, history_on(&a));
                s.comp.remove(&id);
                out.push(last_history_name(s, &id));
            }
            if out.is_empty() {
                return Err(format!("{name}: select {} to collapse", if name == "polyCollapseEdge" { "edges" } else { "faces" }));
            }
            Ok(strs(out))
        }
        "polyCleanup" => {
            // merge coincident vertices (JS Cleanup)
            let mut out = vec![];
            for id in mesh_targets(s, &a) {
                let mut p = Params::new();
                p.insert("threshold".into(), json!(1e-4));
                s.apply_op(&id, "polyMergeVert", p, history_on(&a));
                out.push(last_history_name(s, &id));
            }
            Ok(strs(out))
        }
        "polyToCurve" => {
            // a degree-1 curve along a chain of selected edges (world space)
            let id = mesh_targets(s, &a).into_iter().find(|i| !op_edges(s, &a, i).is_empty()).ok_or("polyToCurve: select a chain of edges")?;
            let es = op_edges(s, &a, &id);
            let mut adj: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
            for &(x, y) in &es {
                adj.entry(x).or_default().push(y);
                adj.entry(y).or_default().push(x);
            }
            let start = adj.iter().find(|(_, n)| n.len() == 1).map(|(k, _)| *k).unwrap_or(es[0].0);
            let mut chain = vec![start];
            let mut used: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
            let mut cur = start;
            while let Some(&nx) = adj.get(&cur).and_then(|n| n.iter().find(|&&v| !used.contains(&crate::mesh::epair(cur, v)))) {
                used.insert(crate::mesh::epair(cur, nx));
                chain.push(nx);
                cur = nx;
                if nx == start {
                    break;
                }
            }
            let closed = chain.len() > 2 && chain.last() == chain.first();
            if closed {
                chain.pop();
            }
            let wm = s.world_matrix(&id);
            let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
            let pts: Vec<glam::DVec3> = chain.iter().map(|&i| wm.transform_point3(pm.v[i as usize])).collect();
            let c = crate::curves::Curve::new(pts, 1, if closed { "periodic" } else { "open" }, "cv");
            let nm = a.s(&["n", "name"]).unwrap_or_else(|| "polyToCurve1".into());
            let cid = s.create_curve(c, &nm);
            s.set_comp_mode(None);
            s.select(std::slice::from_ref(&cid), SelMode::Replace);
            Ok(Val::Array(vec![Val::Str(s.name_of(&cid))]))
        }
        "matchTransform" => {
            // the last object is the target (Modify > Match Transformations)
            let ts = targets(s, &a);
            let Some((tgt, rest)) = ts.split_last().filter(|(_, r)| !r.is_empty()) else {
                return Err("matchTransform: select the objects to move, then the target".into());
            };
            let (pos, rot, scl) = (a.has(&["pos", "position"]), a.has(&["rot", "rotation"]), a.has(&["scl", "scale"]));
            let all = !(pos || rot || scl);
            let tw = s.world_matrix(tgt);
            let (tr, ts_) = s.node(tgt).map(|n| (n.xf.r, n.xf.s)).unwrap_or_default();
            for id in rest {
                if all {
                    s.set_world_matrix(id, tw);
                    continue;
                }
                if pos {
                    let d = s.world_pivot(tgt) - s.world_pivot(id);
                    let pl = s.parent_world(id).inverse();
                    let d = pl.transform_vector3(d);
                    if let Some(n) = s.nodes.get_mut(id) {
                        n.xf.t = [n.xf.t[0] + d.x, n.xf.t[1] + d.y, n.xf.t[2] + d.z];
                    }
                }
                if let Some(n) = s.nodes.get_mut(id) {
                    if rot {
                        n.xf.r = tr;
                    }
                    if scl {
                        n.xf.s = ts_;
                    }
                }
                s.touch();
                s.refresh_dependents(id);
            }
            Ok(Val::None)
        }
        "addAttr" => {
            let ln = a.s(&["ln", "longName"]).ok_or("addAttr: -longName required")?;
            let at = a.s(&["at", "attributeType"]).or_else(|| a.s(&["dt", "dataType"])).unwrap_or_else(|| "double".into());
            let dv = a.f(&["dv", "defaultValue"]).unwrap_or(0.0);
            let v = match at.as_str() {
                "bool" => json!(dv != 0.0),
                "long" | "short" | "byte" | "int" => json!(dv.round() as i64),
                "string" => json!(""),
                "double3" | "float3" => json!([dv, dv, dv]),
                _ => json!(dv),
            };
            let mut out = vec![];
            for id in targets(s, &a) {
                let Some(n) = s.nodes.get_mut(&id) else { continue };
                if !n.extra.is_object() {
                    n.extra = json!({});
                }
                let e = n.extra.as_object_mut().unwrap();
                if e.contains_key(&ln) {
                    return Err(format!("addAttr: {} already has an attribute '{ln}'", n.name));
                }
                e.insert(ln.clone(), v.clone());
                out.push(format!("{}.{ln}", n.name));
            }
            s.touch();
            Ok(strs(out))
        }
        "deleteAttr" => {
            let target = a.strings().first().cloned().ok_or("deleteAttr: no attribute")?;
            let (obj, attr) = match target.split_once('.') {
                Some((o, at)) => (o.to_string(), at.to_string()),
                None => (target.clone(), a.s(&["at", "attribute"]).ok_or("deleteAttr: expected node.attribute")?),
            };
            let id = s.resolve(&obj).and_then(|r| match r {
                NodeRef::Dag(i) => Some(i),
                _ => None,
            });
            let removed = id.and_then(|i| s.nodes.get_mut(&i)).and_then(|n| n.extra.as_object_mut()).is_some_and(|e| e.remove(&attr).is_some());
            if !removed {
                return Err(format!("deleteAttr: no dynamic attribute '{attr}' on {obj}"));
            }
            s.touch();
            Ok(Val::None)
        }
        "undo" => {
            let l = s.undo().ok_or("There are no more commands to undo.")?;
            s.msg(MsgKind::Result, format!("// Undo: {l}"));
            Ok(Val::None)
        }
        "redo" => {
            let l = s.redo().ok_or("There are no more commands to redo.")?;
            s.msg(MsgKind::Result, format!("// Redo: {l}"));
            Ok(Val::None)
        }
        "connectAttr" | "disconnectAttr" | "isConnected" => {
            let st = a.strings();
            if st.len() < 2 {
                return Err(format!("{name}: source and destination required"));
            }
            let parse = |t: &str| -> Result<(Id, String), String> {
                let (o, at) = t.split_once('.').ok_or(format!("{t}: expected node.attribute"))?;
                let r = s.resolve(o).ok_or(format!("No object matches name: {o}"))?;
                Ok(s.resolve_plug(&r, at))
            };
            let (src, sa) = parse(&st[0])?;
            let (dst, da) = parse(&st[1])?;
            let short = |a: &str| match a {
                "oc" => "outColor".to_string(),
                "oa" => "outAlpha".to_string(),
                _ => a.to_string(),
            };
            if s.deps.node(&src).is_some() && s.deps.node(&dst).is_some() {
                let src_plug = crate::graph::PlugRef::new(&src, &short(&sa));
                let dst_plug = crate::graph::PlugRef::new(&dst, &da);
                match name {
                    "connectAttr" => {
                        if s.deps.source_of(&dst_plug).is_some() && !a.has(&["f", "force"]) {
                            return Err(format!("'{}' is already connected.", st[1]));
                        }
                        if !s.deps.connect(src_plug, dst_plug) {
                            return Err(format!("connectAttr: cannot connect '{}' to '{}'", st[0], st[1]));
                        }
                    }
                    "disconnectAttr" => {
                        s.deps.disconnect(&dst_plug);
                    }
                    _ => return Ok(Val::Int((s.deps.source_of(&dst_plug).as_ref() == Some(&src_plug)) as i64)),
                }
                s.touch();
                return Ok(Val::None);
            }
            let c = Conn { src, src_attr: sa, dst, dst_attr: da };
            match name {
                "connectAttr" => {
                    if s.conns.iter().any(|x| x.dst == c.dst && x.dst_attr == c.dst_attr) {
                        if !a.has(&["f", "force"]) {
                            return Err(format!("'{}' is already connected.", st[1]));
                        }
                        s.conns.retain(|x| !(x.dst == c.dst && x.dst_attr == c.dst_attr));
                    }
                    s.conns.push(c);
                    s.apply_anim();
                }
                "disconnectAttr" => s.conns.retain(|x| x != &c),
                _ => return Ok(Val::Int(s.conns.contains(&c) as i64)),
            }
            s.touch();
            Ok(Val::None)
        }
        "listConnections" => {
            let mut out = vec![];
            for t in a.strings() {
                let parsed = match t.split_once('.') {
                    Some((o, at)) => s.resolve(o).map(|r| s.resolve_plug(&r, at)),
                    None => s.resolve(&t).map(|r| (s.ref_id(&r), String::new())),
                };
                let Some((id, at)) = parsed else { continue };
                let at = (!at.is_empty()).then_some(at);
                for c in &s.conns {
                    if c.dst == id && at.as_ref().is_none_or(|x| *x == c.dst_attr) {
                        if let Some(r) = s.ref_by_id(&c.src) {
                            out.push(s.ref_name(&r));
                        }
                    }
                    if c.src == id && at.as_ref().is_none_or(|x| *x == c.src_attr) {
                        if let Some(r) = s.ref_by_id(&c.dst) {
                            out.push(s.ref_name(&r));
                        }
                    }
                }
                for c in &s.deps.connections {
                    if c.destination.node == id && at.as_ref().is_none_or(|x| *x == c.destination.attr) {
                        if let Some(r) = s.ref_by_id(&c.source.node) {
                            out.push(s.ref_name(&r));
                        }
                    }
                    if c.source.node == id && at.as_ref().is_none_or(|x| *x == c.source.attr) {
                        if let Some(r) = s.ref_by_id(&c.destination.node) {
                            out.push(s.ref_name(&r));
                        }
                    }
                }
            }
            Ok(strs(out))
        }
        "warning" => {
            let m: String = a.pos.iter().map(|v| v.str()).collect();
            s.warn(m);
            Ok(Val::None)
        }
        "error" => Err(a.pos.iter().map(|v| v.str()).collect()),
        "about" => Ok(Val::Str(if a.has(&["v", "version"]) { env!("CARGO_PKG_VERSION").to_string() } else { format!("Inca {}", env!("CARGO_PKG_VERSION")) })),
        "selectMode" => {
            if a.has(&["q", "query"]) {
                return Ok(Val::Int(s.comp_mode.is_some() as i64));
            }
            if a.has(&["o", "object"]) {
                s.set_comp_mode(None);
            } else if a.has(&["co", "component"]) && s.comp_mode.is_none() {
                s.set_comp_mode(Some(CompMode::Vertex));
            }
            Ok(Val::None)
        }
        "selectType" => {
            let on = |names: &[&str]| a.get(names).is_some_and(|v| v.first().is_none_or(|x| x.truthy()));
            if on(&["v", "vertex", "pv", "polymeshVertex"]) {
                s.set_comp_mode(Some(CompMode::Vertex));
            } else if on(&["e", "edge", "pe", "polymeshEdge"]) {
                s.set_comp_mode(Some(CompMode::Edge));
            } else if on(&["f", "facet", "pf", "polymeshFace"]) {
                s.set_comp_mode(Some(CompMode::Face));
            }
            Ok(Val::None)
        }
        "ConvertSelectionToVertices" | "ConvertSelectionToEdges" | "ConvertSelectionToFaces" => {
            let to = match name {
                "ConvertSelectionToVertices" => CompMode::Vertex,
                "ConvertSelectionToEdges" => CompMode::Edge,
                _ => CompMode::Face,
            };
            crate::selection::convert(s, to);
            Ok(Val::None)
        }
        "createDisplayLayer" => {
            let nm = a.s(&["n", "name"]).unwrap_or("layer1".into());
            let id = s.new_id("l");
            let nm = s.unique_name(&nm);
            let created = s.id_counter;
            s.layers.push(Layer {
                id: id.clone(),
                name: nm.clone(),
                visible: true,
                mode: "normal".into(),
                color: None,
                playback: true,
                enabled: true,
                shading: true,
                texturing: true,
                lod: "full".into(),
                anim_playback: true,
                created,
                extra: Default::default(),
            });
            s.ensure_display_layer_nodes();
            if !a.has(&["e", "empty"]) {
                for o in targets(s, &a) {
                    if let Some(n) = s.nodes.get_mut(&o) {
                        n.layer = Some(id.clone());
                    }
                }
            }
            s.touch();
            Ok(Val::Str(nm))
        }
        "editDisplayLayerMembers" => {
            let st = a.strings();
            let l = st.first().ok_or("editDisplayLayerMembers: layer name")?;
            let lid = s.layers.iter().find(|x| &x.name == l).map(|x| x.id.clone()).ok_or(format!("No layer {l}"))?;
            for o in st.iter().skip(1).filter_map(|n| s.find(n)).collect::<Vec<_>>() {
                s.nodes.get_mut(&o).unwrap().layer = Some(lid.clone());
            }
            s.touch();
            Ok(Val::None)
        }
        "help" | "whatIs" => {
            let n = a.strings().first().cloned().unwrap_or_default();
            Ok(Val::Str(if exists(&n) { format!("{n} is a command") } else { "Unknown".into() }))
        }
        _ => Err(format!("Cannot find procedure \"{name}\".")),
    }
}

fn last_history_name(s: &Scene, id: &str) -> String {
    s.history_metas(id).last().filter(|h| !h.name.contains('#')).map(|h| h.name.clone()).unwrap_or_else(|| s.name_of(id))
}

fn apply_op_selection(s: &mut Scene, id: &str, r: &crate::mesh::OpOut) {
    let c = s.comp.entry(id.to_string()).or_default();
    if let Some(f) = &r.select_faces {
        *c = CompSel { f: f.iter().copied().collect(), ..Default::default() };
    } else if let Some(e) = &r.select_edges {
        *c = CompSel { e: e.iter().map(|&(a, b)| crate::mesh::epair(a, b)).collect(), ..Default::default() };
    } else if let Some(v) = &r.select_verts {
        *c = CompSel { v: v.iter().copied().collect(), ..Default::default() };
    }
}

fn simple_obj_op(s: &mut Scene, a: &Args, ty: &str, f: impl Fn(&Args, &mut Params)) -> Result<Val, String> {
    let mut out = vec![];
    for id in mesh_targets(s, a) {
        let mut p = Params::new();
        f(a, &mut p);
        s.apply_op(&id, ty, p, history_on(a));
        s.comp.remove(&id);
        out.push(last_history_name(s, &id));
    }
    if out.is_empty() {
        return Err("Select a polygon object.".into());
    }
    Ok(strs(out))
}

fn simple_face_op(s: &mut Scene, a: &Args, ty: &str, all: bool) -> Result<Val, String> {
    let mut out = vec![];
    for id in mesh_targets(s, a) {
        let faces = op_faces(s, a, &id, false);
        let mut p = Params::new();
        if !faces.is_empty() {
            p.insert("faces".into(), json!(faces));
        } else if !all {
            continue;
        }
        let r = s.apply_op(&id, ty, p, history_on(a));
        apply_op_selection(s, &id, &r);
        out.push(last_history_name(s, &id));
    }
    if out.is_empty() {
        return Err("Select a polygon object or faces.".into());
    }
    Ok(strs(out))
}

fn simple_edge_op(s: &mut Scene, a: &Args, ty: &str, f: impl Fn(&Args, &mut Params)) -> Result<Val, String> {
    let mut out = vec![];
    for id in mesh_targets(s, a) {
        let e = op_edges(s, a, &id);
        let faces = op_faces(s, a, &id, false);
        if e.is_empty() && faces.len() != 2 {
            continue;
        }
        let mut p = Params::new();
        if !e.is_empty() {
            p.insert("edges".into(), crate::params::edges_value(&e));
        } else {
            p.insert("faces".into(), json!(faces));
        }
        f(a, &mut p);
        let r = s.apply_op(&id, ty, p, history_on(a));
        apply_op_selection(s, &id, &r);
        out.push(last_history_name(s, &id));
    }
    if out.is_empty() {
        return Err("Select edges.".into());
    }
    Ok(strs(out))
}

fn delete_components(s: &mut Scene, a: &Args) {
    delete_components_for(s, a, None, false);
}

/// Delete polygon components. `only` restricts the component kind for `polyDel*` commands;
/// `clean_edges` enables `polyDelEdge -cv` winged-vertex cleanup.
fn delete_components_for(s: &mut Scene, a: &Args, only: Option<CompMode>, clean_edges: bool) {
    for id in mesh_targets(s, a) {
        let f = if only.is_none() || only == Some(CompMode::Face) { op_faces(s, a, &id, false) } else { vec![] };
        let e = if only.is_none() || only == Some(CompMode::Edge) { op_edges(s, a, &id) } else { vec![] };
        let v = if only == Some(CompMode::Vertex) || (only.is_none() && f.is_empty() && e.is_empty()) { op_verts(s, a, &id) } else { vec![] };
        let mut p = Params::new();
        if !f.is_empty() {
            p.insert("faces".into(), json!(f));
        } else if !e.is_empty() {
            p.insert("edges".into(), crate::params::edges_value(&e));
            if clean_edges {
                p.insert("cleanVertices".into(), json!(true));
            }
        } else if !v.is_empty() {
            p.insert("verts".into(), json!(v));
        } else {
            continue;
        }
        s.apply_op(&id, "deleteComponent", p, true);
        s.comp.remove(&id);
    }
}

fn assign_to_selection(s: &mut Scene, mid: &str) {
    let ids = s.sel.clone();
    for id in ids {
        if s.comp_editing() && s.comp_mode == Some(CompMode::Face) && !s.comp_sel(&id).f.is_empty() {
            let f: Vec<usize> = s.comp_sel(&id).f.iter().copied().collect();
            s.assign_material(&id, mid, Some(&f));
        } else {
            for i in s.subtree(&id) {
                if s.node(&i).is_some_and(|n| n.mesh().is_some()) {
                    s.assign_material(&i, mid, None);
                }
            }
        }
    }
}

fn curve_surface(s: &mut Scene, a: &Args, ty: &str) -> Result<Val, String> {
    let curves: Vec<Id> = targets(s, a).into_iter().filter(|i| matches!(s.node(i).map(|n| &n.shape), Some(Shape::Curve(_)))).collect();
    let need = match ty {
        "loft" | "extrude" => 2,
        _ => 1,
    };
    if curves.len() < need {
        return Err(format!("{ty}: select {need} curve(s)"));
    }
    let mut p = Params::new();
    let base = match ty {
        "revolve" => {
            p.insert("curve".into(), json!(curves[0]));
            p.insert("axis".into(), json!(a.f(&["ax", "axis"]).unwrap_or(1.0)));
            p.insert("startSweep".into(), json!(a.f(&["ssw", "startSweep"]).unwrap_or(0.0)));
            p.insert("endSweep".into(), json!(a.f(&["esw", "endSweep"]).unwrap_or(360.0)));
            p.insert("sections".into(), json!(a.f(&["s", "sections"]).unwrap_or(8.0)));
            p.insert("segments".into(), json!(8));
            "revolvedSurface1"
        }
        "loft" => {
            p.insert("curves".into(), json!(curves));
            p.insert("segments".into(), json!(8));
            p.insert("close".into(), json!(a.b(&["c", "close"], false)));
            "loftedSurface1"
        }
        "extrude" => {
            p.insert("profile".into(), json!(curves[0]));
            p.insert("path".into(), json!(curves[1]));
            p.insert("segments".into(), json!(8));
            p.insert("scale".into(), json!(a.f(&["sc", "scale"]).unwrap_or(1.0)));
            p.insert("twist".into(), json!(a.f(&["rn", "rotation"]).unwrap_or(0.0)));
            "extrudedSurface1"
        }
        _ => {
            p.insert("curves".into(), json!(curves));
            p.insert("segments".into(), json!(8));
            "planarTrimmedSurface1"
        }
    };
    let id = s.create_mesh_from(Default::default(), base, None, None);
    s.clear_history(&id);
    if let Some(m) = s.nodes.get_mut(&id).and_then(|n| n.mesh_mut()) {
        m.nurbs = true;
    }
    s.add_history(&id, ty, p);
    if !history_on(a) {
        s.delete_history(&id);
    }
    s.select(std::slice::from_ref(&id), SelMode::Replace);
    Ok(result_names(s, &id))
}

fn select(s: &mut Scene, a: &Args) -> Result<Val, String> {
    if a.has(&["cl", "clear"]) {
        // JS `select -cl` clears the object selection but keeps component mode and its selection
        s.select(&[], SelMode::Replace);
        return Ok(Val::None);
    }
    let mode = if a.has(&["add", "af", "addFirst"]) {
        SelMode::Add
    } else if a.has(&["tgl", "toggle"]) {
        SelMode::Toggle
    } else if a.has(&["d", "deselect"]) {
        SelMode::Remove
    } else {
        SelMode::Replace
    };
    if a.has(&["all"]) {
        // JS `selectAll` selects every component of the hilited objects in component mode
        if s.comp_editing() {
            crate::selection::all_components(s, false);
            return Ok(Val::None);
        }
        let all: Vec<Id> = s.roots.iter().filter(|i| !s.node(i).unwrap().startup()).cloned().collect();
        s.select(&all, SelMode::Replace);
        return Ok(Val::None);
    }
    let mut objs = vec![];
    let mut comps: Vec<(Id, CompMode, Vec<usize>)> = vec![];
    for t in a.strings() {
        if let Some(c) = parse_select_component(s, &t) {
            comps.push(c);
            continue;
        }
        if t.contains('*') || t.contains('?') {
            let matches: Vec<Id> = s.all_dag(false).into_iter().filter(|i| glob_match(&t, &s.name_of(i))).collect();
            objs.extend(matches);
            continue;
        }
        match s.find(&t) {
            Some(id) => objs.push(id),
            None => return Err(format!("No object matches name: {t}")),
        }
    }
    if !comps.is_empty() {
        let kind = comps.last().map(|c| c.1).unwrap();
        let owners: Vec<Id> = comps.iter().map(|c| c.0.clone()).collect();
        let old_hilite = s.hilite();
        let same = s.comp_mode == Some(kind);
        if !same {
            // JS mel `select`: a different component type re-hilites the owners
            s.set_hilite(&owners);
            s.set_comp_mode(Some(kind));
        } else {
            s.rev += 1;
        }
        if mode == SelMode::Replace {
            // JS `Sel.selectComponents`: replace clears only the component sets of the objects
            // that were hilited before the new owners were appended
            let clear: &[Id] = if same { &old_hilite } else { &owners };
            for id in clear {
                if let Some(c) = s.comp.get_mut(id) {
                    match kind {
                        CompMode::Vertex => c.v.clear(),
                        CompMode::Edge => c.e.clear(),
                        CompMode::Face => c.f.clear(),
                    }
                }
            }
        }
        // Edge indices need the edge numbering (the kernel view, or the topology), but fetching it
        // once per component turned a marquee over a 400k-vertex mesh into hundreds of thousands of
        // rebuilds (the subdivision hang). Cache it per object, and skip it for vertices/faces.
        let mut names_cache: std::collections::HashMap<Id, Option<crate::scene::EdgeNames>> = std::collections::HashMap::new();
        for (id, m, idx) in comps {
            // JS `Sel.selectComponents` hilites every object whose components are selected
            s.add_hilite(&id);
            // curves have no edges/faces; `parse_component` already restricts them to CVs
            let edges: Vec<Option<(u32, u32)>> = match m {
                CompMode::Edge => match names_cache.entry(id.clone()).or_insert_with(|| s.edge_names(&id)) {
                    Some(names) => idx.iter().map(|&i| names.at(i)).collect(),
                    None => vec![None; idx.len()],
                },
                _ => vec![None; idx.len()],
            };
            let c = s.comp.entry(id.clone()).or_default();
            for (k, i) in idx.into_iter().enumerate() {
                match (m, mode) {
                    (CompMode::Vertex, SelMode::Remove) => {
                        c.v.remove(&(i as u32));
                    }
                    (CompMode::Vertex, _) => {
                        c.v.insert(i as u32);
                    }
                    (CompMode::Face, SelMode::Remove) => {
                        c.f.remove(&i);
                    }
                    (CompMode::Face, _) => {
                        c.f.insert(i);
                    }
                    (CompMode::Edge, SelMode::Remove) => {
                        if let Some(e) = edges[k] {
                            c.e.remove(&e);
                        }
                    }
                    (CompMode::Edge, _) => {
                        if let Some(e) = edges[k] {
                            c.e.insert(e);
                        }
                    }
                }
            }
        }
        for o in owners {
            if !s.sel.contains(&o) {
                s.sel.push(o);
            }
        }
        s.rev += 1;
        return Ok(Val::None);
    }
    let objs = if a.has(&["hi", "hierarchy"]) { objs.iter().flat_map(|o| s.subtree(o)).collect() } else { objs };
    s.select(&objs, mode);
    Ok(Val::None)
}

fn ls(s: &Scene, a: &Args) -> Result<Val, String> {
    let long = a.has(&["l", "long"]);
    let nm = |id: &Id| if long { s.full_path(id) } else { s.name_of(id) };
    if a.has(&["hl", "hilite"]) {
        return Ok(strs(s.hilite().into_iter().map(|id| nm(&id)).collect()));
    }
    if a.has(&["mat", "materials"]) {
        return Ok(strs(s.materials().into_iter().map(|m| m.name).collect()));
    }
    if a.has(&["sl", "selection"]) {
        let mut out = vec![];
        let hilite = s.hilite();
        for id in &s.sel {
            if hilite.contains(id) && !s.comp_sel_active(id).is_empty() {
                out.extend(component_names(s, id));
            } else {
                out.push(nm(id));
            }
        }
        return Ok(strs(out));
    }
    let ty = a.s(&["type", "typ"]);
    let mut out = vec![];
    let filter_names: Vec<String> = a.strings();
    for id in s.all_dag(true) {
        let n = s.node(&id).unwrap();
        let kind_ok = match ty.as_deref() {
            None => true,
            Some("transform") => true,
            Some("mesh") => n.mesh().is_some(),
            Some("light") => matches!(n.shape, Shape::Light(_)),
            Some("camera") => matches!(n.shape, Shape::Camera(_)),
            Some("nurbsCurve") => matches!(n.shape, Shape::Curve(_)),
            Some("joint") => n.kind == "joint",
            Some(t) => matches!(&n.shape, Shape::Light(l) if l.ty == t),
        };
        let kind_ok = kind_ok
            && (!a.has(&["lt", "lights"]) || matches!(n.shape, Shape::Light(_)))
            && (!a.has(&["ca", "cameras"]) || matches!(n.shape, Shape::Camera(_)))
            && (!a.has(&["geometry"]) || n.mesh().is_some() || matches!(n.shape, Shape::Curve(_)))
            && (!a.has(&["v", "visible"]) || s.is_visible(&id));
        let name_ok = filter_names.is_empty() || filter_names.iter().any(|f| glob_match(f, &n.name));
        if kind_ok && name_ok {
            if a.has(&["s", "shapes"]) || ty.as_deref().is_some_and(|t| t != "transform") {
                if let Some(sn) = &n.shape_name {
                    out.push(sn.clone());
                }
            } else {
                out.push(nm(&id));
            }
        }
    }
    if ty.is_none() && !a.has(&["dag", "tr", "transforms", "s", "shapes", "lt", "ca", "geometry", "v"]) && filter_names.is_empty() {
        out.extend(s.materials().into_iter().map(|m| m.name));
    }
    Ok(strs(out))
}

fn xform(s: &mut Scene, a: &Args) -> Result<Val, String> {
    let ts = targets(s, a);
    let ws = a.has(&["ws", "worldSpace"]);
    if a.has(&["q", "query"]) {
        let id = ts.first().ok_or("xform: nothing selected")?;
        let n = s.node(id).unwrap();
        let v3 = |v: [f64; 3]| Val::Array(v.iter().map(|x| Val::Float(*x)).collect());
        return Ok(if a.has(&["t", "translation"]) {
            if ws {
                v3(s.world_matrix(id).transform_point3(DVec3::ZERO).to_array())
            } else {
                v3(n.xf.t)
            }
        } else if a.has(&["ro", "rotation"]) {
            v3(n.xf.r)
        } else if a.has(&["s", "scale"]) {
            v3(n.xf.s)
        } else if a.has(&["piv", "pivots", "rp", "rotatePivot", "sp", "scalePivot"]) {
            if ws {
                v3(s.world_pivot(id).to_array())
            } else {
                v3(n.xf.p)
            }
        } else if a.has(&["bb", "boundingBox"]) {
            let b = s.world_bbox(id);
            Val::Array([b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z].iter().map(|x| Val::Float(*x)).collect())
        } else if a.has(&["m", "matrix"]) {
            let m = if ws { s.world_matrix(id) } else { s.local_matrix(id) };
            Val::Array(m.to_cols_array().iter().map(|x| Val::Float(*x)).collect())
        } else {
            Val::None
        });
    }
    let rel = a.has(&["r", "relative"]);
    for id in ts {
        if a.has(&["cp", "centerPivots"]) {
            s.center_pivot(&id);
        }
        if let Some(t) = a.v3(&["t", "translation"]) {
            if ws && !rel {
                let wm = s.world_matrix(&id);
                let cur = wm.transform_point3(DVec3::ZERO);
                let d = s.parent_world(&id).inverse().transform_vector3(DVec3::from_array(t) - cur);
                let n = s.nodes.get_mut(&id).unwrap();
                n.xf.t = [n.xf.t[0] + d.x, n.xf.t[1] + d.y, n.xf.t[2] + d.z];
            } else {
                let n = s.nodes.get_mut(&id).unwrap();
                n.xf.t = if rel { [n.xf.t[0] + t[0], n.xf.t[1] + t[1], n.xf.t[2] + t[2]] } else { t };
            }
        }
        if let Some(r) = a.v3(&["ro", "rotation"]) {
            let n = s.nodes.get_mut(&id).unwrap();
            n.xf.r = if rel { [n.xf.r[0] + r[0], n.xf.r[1] + r[1], n.xf.r[2] + r[2]] } else { r };
        }
        if let Some(sc) = a.v3(&["s", "scale"]) {
            let n = s.nodes.get_mut(&id).unwrap();
            n.xf.s = if rel { [n.xf.s[0] * sc[0], n.xf.s[1] * sc[1], n.xf.s[2] * sc[2]] } else { sc };
        }
        if let Some(p) = a.v3(&["piv", "pivots", "rp", "rotatePivot", "sp", "scalePivot"]) {
            if ws {
                s.set_pivot_world(&id, DVec3::from_array(p));
            } else {
                s.set_pivot_local(&id, p);
            }
        }
        if let Some(m) = a.get(&["m", "matrix"]) {
            if m.len() == 16 {
                let arr: Vec<f64> = m.iter().map(|x| x.num()).collect();
                let mm = DMat4::from_cols_slice(&arr);
                if ws {
                    s.set_world_matrix(&id, mm);
                } else {
                    s.set_local_matrix(&id, mm);
                }
            }
        }
        s.touch();
    }
    Ok(Val::None)
}

fn file_cmd(s: &mut Scene, a: &Args) -> Result<Val, String> {
    if a.has(&["q", "query"]) && a.has(&["sn", "sceneName"]) || a.has(&["q", "query"]) {
        return Ok(Val::Str(s.file.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()));
    }
    if a.has(&["new", "newFile"]) {
        if s.modified && !a.has(&["f", "force"]) {
            return Err("Unsaved changes: use file -f -new".into());
        }
        s.reset();
        return Ok(Val::None);
    }
    if let Some(n) = a.s(&["rn", "rename"]) {
        s.file = Some(n.into());
    }
    let path = a.strings().first().cloned().map(std::path::PathBuf::from);
    if a.has(&["o", "open"]) {
        let p = path.ok_or("file -o: path required")?;
        crate::io::open_scene(s, &p)?;
        return Ok(Val::Str(p.to_string_lossy().into()));
    }
    if a.has(&["i", "import"]) {
        let p = path.ok_or("file -i: path required")?;
        if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(crate::layer_io::LAYER_FILE_EXT)) {
            let report = crate::layer_io::import_file(s, &p)?;
            if !report.missing_objects.is_empty() || !report.missing_attrs.is_empty() {
                s.warn(format!("Imported layers skipped {} missing object(s) and {} missing attribute(s)", report.missing_objects.len(), report.missing_attrs.len()));
            }
            return Ok(strs(report.layers));
        }
        let made = crate::io::import(s, &p)?;
        s.select(&made, SelMode::Replace);
        return Ok(strs(made.iter().map(|i| s.name_of(i)).collect()));
    }
    if a.has(&["ea", "exportAll", "es", "exportSelected"]) {
        let p = path.ok_or("file -ea/-es: path required")?;
        crate::io::export(s, &p, a.has(&["es", "exportSelected"]))?;
        return Ok(Val::Str(p.to_string_lossy().into()));
    }
    if a.has(&["s", "save"]) {
        let p = s.file.clone().ok_or("file -s: scene has no name; use file -rename first")?;
        crate::io::save_scene(s, &p)?;
        return Ok(Val::Str(p.to_string_lossy().into()));
    }
    // file -rename on its own just names the scene
    if let Some(p) = &s.file {
        if a.has(&["rn", "rename"]) {
            return Ok(Val::Str(p.to_string_lossy().into()));
        }
    }
    Err("file: nothing to do".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mel::Interp;

    fn mel(s: &mut Scene, src: &str) -> Result<Val, String> {
        Interp::new().run(s, &mut NoHost, src)
    }

    #[test]
    fn creating_a_primitive_in_component_mode_keeps_the_mode_and_clears_hilite() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n base; select -r base; select base.f[0];").unwrap();
        let base = s.find("base").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Face));
        assert_eq!(s.hilite(), vec![base.clone()]);
        assert!(s.comp_editing());
        mel(&mut s, "polyCube -n made;").unwrap();
        let made = s.find("made").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Face), "Maya keeps the Components indicator on");
        assert!(s.hilite().is_empty(), "selecting the new object clears the old component hilite");
        assert_eq!(s.sel, vec![made]);
        assert!(!s.comp_editing());
        assert_eq!(mel(&mut s, "ls -sl;").unwrap().str(), "made");
        assert!(mel(&mut s, "ls -hl;").unwrap().list().is_empty());
    }

    #[test]
    fn extrude_command_defaults_to_zero_movement() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; select -r pCube1.f[1]; polyExtrudeFacet;").unwrap();
        let id = s.find("pCube1").unwrap();
        let h = s.history_node(&id, 1).unwrap();
        assert_eq!(h.params["thickness"], json!(0.0));
        assert_eq!(h.params["localTranslateZ"], json!(0.0));
    }

    #[test]
    fn extrude_thickness_and_local_translate_are_separate_channels() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; select -r pCube1.f[1]; polyExtrudeFacet -thickness 1 -ltz 2;").unwrap();
        let id = s.find("pCube1").unwrap();
        let h = s.history_node(&id, 1).unwrap();
        assert_eq!(h.params["thickness"], json!(1.0));
        assert_eq!(h.params["localTranslateZ"], json!(2.0));
    }

    #[test]
    fn components_extrude_and_ls() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; select -r pCube1.f[1]; polyExtrudeFacet -ltz 2;").unwrap();
        let id = s.find("pCube1").unwrap();
        let m = &s.node(&id).unwrap().mesh().unwrap();
        assert_eq!(m.mesh.f.len(), 10);
        assert_eq!(m.history.len(), 2);
        assert_eq!(s.history_node(&id, 1).unwrap().name, "polyExtrudeFace1");
        let r = mel(&mut s, "ls -sl;").unwrap();
        assert_eq!(r.list().len(), 1);
        assert!(r.str().starts_with("pCube1.f["));
        // the extrude is live: changing ltz moves the cap
        mel(&mut s, "setAttr polyExtrudeFace1.localTranslateZ 4;").unwrap();
        let b = s.world_bbox(&id);
        assert!((b.max.y - 4.5).abs() < 1e-9, "{:?}", b);
    }

    #[test]
    fn selecting_many_components_does_not_rebuild_topology() {
        // A marquee on a subdivided cube used to spend one full `topo()` build per component
        // argument because `select` and `parse_component` computed the edge topology for
        // every name. At 400k vertices that turned a selection into an apparent hang.
        use std::fmt::Write;
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; polySmooth -dv 6 -ch 0; selectMode -component;").unwrap();
        let id = s.find("c").unwrap();
        let (n, edges) = {
            let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
            (pm.v.len(), pm.topo().edges.len())
        };
        let mut src = String::from("select -r ");
        for i in 0..n {
            let _ = write!(src, "c.vtx[{i}] ");
        }
        src.push(';');
        let t = std::time::Instant::now();
        mel(&mut s, &src).unwrap();
        let dt = t.elapsed();
        assert_eq!(s.comp_sel(&id).v.len(), n);
        assert!(dt < std::time::Duration::from_secs(10), "selecting {n} vertices took {dt:?}; topology may be rebuilt per component");

        let mut src = String::from("select -r ");
        for i in 0..edges {
            let _ = write!(src, "c.e[{i}] ");
        }
        src.push(';');
        let t = std::time::Instant::now();
        mel(&mut s, &src).unwrap();
        let dt = t.elapsed();
        assert_eq!(s.comp_sel(&id).e.len(), edges);
        assert!(dt < std::time::Duration::from_secs(10), "selecting {edges} edges took {dt:?}; topology may be rebuilt per component");
    }

    /// `.e[N]` in MEL goes through the cached kernel view (one build), numbers the edges like
    /// `topo().edges`, and round-trips through `ls -sl`.
    #[test]
    fn edge_names_use_the_kernel_view() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; polySmooth -dv 2 -ch 0; selectMode -component;").unwrap();
        let id = s.find("c").unwrap();
        let topo = s.node(&id).unwrap().mesh().unwrap().mesh.topo();
        let n = topo.edges.len();
        assert_eq!(parse_component(&s, "c.e[*]").unwrap().2.len(), n);
        mel(&mut s, "select -r c.e[0] c.e[5] c.e[7:9]").unwrap();
        let want: BTreeSet<(u32, u32)> = [0, 5, 7, 8, 9].iter().map(|&i| topo.edges[i]).collect();
        assert_eq!(s.comp_sel(&id).e, want);
        assert_eq!(component_names(&s, &id), vec!["c.e[0]", "c.e[5]", "c.e[7:9]"]);
        assert_eq!(s.kernel_stats().1, 1, "one kernel build for every lookup");
    }

    #[test]
    fn set_attr_boolean_literals_match_mel() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; setAttr c.visibility false; setAttr c.template true;").unwrap();
        let id = s.find("c").unwrap();
        let n = s.node(&id).unwrap();
        assert!(!n.visible);
        assert!(n.template);
        // light flags must be stored as real booleans for the viewport shadow path
        let l = s.create_light("directionalLight");
        mel(&mut s, "setAttr directionalLight1.shadows true;").unwrap();
        assert_eq!(s.get_attr(&NodeRef::Dag(l), "shadows"), Some(json!(true)));
    }

    #[test]
    fn render_global_set_attr_accepts_vectors() {
        let mut s = Scene::new();
        mel(&mut s, "setAttr defaultRenderGlobals.background 0.1 0.2 0.3;").unwrap();
        assert_eq!(s.render.get("background"), Some(&json!([0.1, 0.2, 0.3])));
        // scalars and booleans keep their type
        mel(&mut s, "setAttr defaultRenderGlobals.width 640; setAttr defaultRenderGlobals.transparentBg true;").unwrap();
        assert_eq!(s.render.get("width"), Some(&json!(640)));
        assert_eq!(s.render.get("transparentBg"), Some(&json!(true)));
    }

    #[test]
    fn camera_command_matches_the_js_default_placement() {
        let mut s = Scene::new();
        mel(&mut s, "select -cl; camera -n camA;").unwrap();
        let id = s.find("camA").unwrap();
        assert_eq!(s.node(&id).unwrap().xf.t, [0.0, 2.0, 10.0]);
        assert_eq!(s.sel, vec![id]);
    }

    #[test]
    fn chamfer_connect_collapse_to_curve() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; selectMode -component; selectType -v 1; select -r c.vtx[0]; polyChamferVtx -w 0.2;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 7);
        mel(&mut s, "polyCube -n d; select -r d.e[0] d.e[2]; polyConnectComponents;").unwrap();
        let d = s.find("d").unwrap();
        let fd = s.node(&d).unwrap().mesh().unwrap().mesh.f.len();
        assert!(fd > 6, "connect split a face ({fd})");
        mel(&mut s, "polyCube -n e; select -r e.e[0]; polyCollapseEdge;").unwrap();
        let e = s.find("e").unwrap();
        assert_eq!(s.node(&e).unwrap().mesh().unwrap().mesh.v.len(), 7);
        let r = mel(&mut s, "polyCube -n g; select -r g.e[0] g.e[1]; polyToCurve -form 2 -degree 1;").unwrap();
        let cv = s.find(&r.str()).unwrap();
        assert!(matches!(&s.node(&cv).unwrap().shape, Shape::Curve(_)));
    }

    #[test]
    fn rig_commands() {
        let mut s = Scene::new();
        mel(&mut s, "select -cl; joint -p 0 0 0 -n a; joint -p 2 0 -0.2 -n b; joint -p 4 0 0 -n c; select -r a; joint -e -oj xyz;").unwrap();
        let r = mel(&mut s, "ikHandle -sj a -ee c;").unwrap();
        let h = s.find(&r.str()).unwrap();
        let hn = s.name_of(&h);
        mel(&mut s, &format!("move 2.5 1.5 0 {hn};")).unwrap();
        s.eval_constraints();
        assert!((s.world_pos(&s.find("c").unwrap()) - DVec3::new(2.5, 1.5, 0.0)).length() < 1e-4);
        // cluster: moving the handle moves the clustered vertex
        mel(&mut s, "polyCube -n box; select -r box.vtx[0]; cluster;").unwrap();
        let bx = s.find("box").unwrap();
        let v0 = s.node(&bx).unwrap().mesh().unwrap().mesh.v[0];
        mel(&mut s, "move -r 0 1 0 cluster1Handle;").unwrap();
        let v1 = s.node(&bx).unwrap().mesh().unwrap().mesh.v[0];
        assert!((v1 - v0 - DVec3::Y).length() < 1e-9, "{v0} {v1}");
        assert_eq!(s.node(&bx).unwrap().mesh().unwrap().mesh.v[1], s.history_out(&bx, 0).unwrap().v[1]);
        // blend shape weight on the base
        mel(&mut s, "polyCube -n tgt; move -r 0 0 0 tgt; polyCube -n base;").unwrap();
        let t = s.find("tgt").unwrap();
        let mut pm = (*s.node(&t).unwrap().mesh().unwrap().mesh).clone();
        pm.v[0].y += 2.0;
        s.bake_mesh(&t, pm);
        mel(&mut s, "select -r tgt base; blendShape; setAttr base.tgt 0.5;").unwrap();
        let b = s.find("base").unwrap();
        let base0 = s.history_out(&b, 0).unwrap().v[0];
        assert!((s.node(&b).unwrap().mesh().unwrap().mesh.v[0].y - base0.y - 1.0).abs() < 1e-9);
        // lattice: identity until points move
        mel(&mut s, "polySphere -n ball; select -r ball; lattice -dv 2 3 2;").unwrap();
        let ball = s.find("ball").unwrap();
        let before = s.history_out(&ball, 0).unwrap().v.clone();
        let after = &s.node(&ball).unwrap().mesh().unwrap().mesh.v;
        assert!(before.iter().zip(after).all(|(a, b)| (*a - *b).length() < 1e-9));
        // delete deformers removes the history and the handle
        mel(&mut s, "select -r box; deleteDeformers;").unwrap();
        assert!(s.find("cluster1Handle").is_none());
    }

    #[test]
    fn open_close_curve() {
        let mut s = Scene::new();
        mel(&mut s, "curve -n c -d 3 -p 0 0 0 -p 1 0 0 -p 1 0 1 -p 0 0 1; closeCurve c;").unwrap();
        let id = s.find("c").unwrap();
        assert!(matches!(&s.node(&id).unwrap().shape, Shape::Curve(c) if c.form == "periodic"));
        mel(&mut s, "openCurve c;").unwrap();
        assert!(matches!(&s.node(&id).unwrap().shape, Shape::Curve(c) if c.form == "open"));
    }

    #[test]
    fn match_transform_and_add_attr() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n a; polyCube -n b; move 3 4 5 b; rotate 0 30 0 b; select -r a b; matchTransform -pos;").unwrap();
        let a = s.find("a").unwrap();
        assert_eq!(s.node(&a).unwrap().xf.t, [3.0, 4.0, 5.0]);
        assert_eq!(s.node(&a).unwrap().xf.r, [0.0, 0.0, 0.0]);
        mel(&mut s, "select -r a b; matchTransform -rot;").unwrap();
        assert_eq!(s.node(&a).unwrap().xf.r, [0.0, 30.0, 0.0]);
        // parented: the world position still matches
        mel(&mut s, "group -n g a; move 1 0 0 g; select -r a b; matchTransform;").unwrap();
        assert!((s.world_pivot(&a) - s.world_pivot(&s.find("b").unwrap())).length() < 1e-9);
        mel(&mut s, "addAttr -ln speed -at double -dv 2.5 b;").unwrap();
        assert_eq!(mel(&mut s, "getAttr b.speed;").unwrap().num(), 2.5);
        mel(&mut s, "setAttr b.speed 4;").unwrap();
        assert_eq!(mel(&mut s, "getAttr b.speed;").unwrap().num(), 4.0);
        mel(&mut s, "deleteAttr b.speed;").unwrap();
        assert!(mel(&mut s, "getAttr b.speed;").is_err());
    }

    #[test]
    fn transform_commands() {
        let mut s = Scene::new();
        mel(&mut s, "polySphere -r 2; move 1 2 3; rotate -r 0 45 0; scale 2 2 2;").unwrap();
        let id = s.find("pSphere1").unwrap();
        assert_eq!(s.node(&id).unwrap().xf.t, [1.0, 2.0, 3.0]);
        assert_eq!(s.node(&id).unwrap().xf.r, [0.0, 45.0, 0.0]);
        let r = mel(&mut s, "xform -q -ws -t pSphere1;").unwrap();
        assert_eq!(r.list().len(), 3);
        mel(&mut s, "group -n grp pSphere1; move -r 10 0 0 grp; parent -w pSphere1;").unwrap();
        let w = s.world_matrix(&id).transform_point3(DVec3::ZERO);
        assert!((w.x - 11.0).abs() < 1e-6);
    }

    #[test]
    fn booleans_and_materials() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -w 2 -h 2 -d 2; polyCube -w 2 -h 2 -d 2; move 1 1 1; select pCube1 pCube2; polyCBoolOp -op 2;").unwrap();
        let o = s.lead().unwrap().clone();
        let v = s.node(&o).unwrap().mesh().unwrap().mesh.signed_volume();
        assert!((v - 7.0).abs() < 1e-6, "{v}");
        // moving an input re-evaluates the boolean
        mel(&mut s, "move 3 0 0 pCube2;").unwrap();
        let v = s.node(&o).unwrap().mesh().unwrap().mesh.signed_volume();
        assert!((v - 8.0).abs() < 1e-6, "{v}");
        mel(&mut s, "string $m = `shadingNode -asShader blinn`; select pCube1; hyperShade -assign $m;").unwrap();
        let c = s.find("pCube1").unwrap();
        assert_eq!(s.material(&s.node(&c).unwrap().mesh().unwrap().material).unwrap().name, "blinn1");
    }

    #[test]
    fn bevel_command_and_history() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; polyBevel -f 0.3;").unwrap();
        let id = s.find("pCube1").unwrap();
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 26);
        mel(&mut s, "setAttr polyBevel1.fraction 0.8;").unwrap();
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 26);
        mel(&mut s, "select -r pCube1.e[0]; polyBevel;").unwrap();
    }

    #[test]
    fn bevel_profile_history() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; select -r pCube1.e[0]; polyBevel -f 0.2 -segments 2 -depth 1 -mitering 1 -miterAlong 1 -chamfer 1 -ch 1;").unwrap();
        let id = s.find("pCube1").unwrap();
        let faces = |s: &Scene| s.node(&id).unwrap().mesh().unwrap().mesh.f.len();
        assert_eq!(faces(&s), 8);
        assert!(s.node(&id).unwrap().mesh().unwrap().mesh.boundary_loops().is_empty());
        mel(&mut s, "setAttr polyBevel1.segments 3;").unwrap();
        assert_eq!(faces(&s), 9);
        mel(&mut s, "setAttr polyBevel1.segments 1;").unwrap();
        assert_eq!(faces(&s), 7);
        mel(&mut s, "setAttr polyBevel1.segments 2; setAttr polyBevel1.chamfer 0;").unwrap();
        assert_eq!(faces(&s), 8);
        mel(&mut s, "polyCube -n b2; polyBevel -segments 2 -mitering 1;").unwrap();
        let b = s.find("b2").unwrap();
        assert!(s.node(&b).unwrap().mesh().unwrap().mesh.boundary_loops().is_empty());
    }

    /// Maya 2020: polyBevel3 -worldSpace 1 on a scaled cube bevels in world space, so an
    /// existing object scale doesn't stretch the bevel. The node keeps the world matrix from
    /// creation time for later history edits (fraction, upstream params).
    #[test]
    fn bevel_world_space_ignores_object_scale_like_maya() {
        let world_sets = |s: &Scene, id: &str| -> (Vec<i64>, Vec<i64>, Vec<i64>) {
            let wm = s.world_matrix(id);
            let m = &s.node(id).unwrap().mesh().unwrap().mesh;
            let ps: Vec<DVec3> = m.v.iter().map(|p| wm.transform_point3(*p)).collect();
            let axis = |f: fn(&DVec3) -> f64| -> Vec<i64> {
                let mut v: Vec<i64> = ps.iter().map(|p| (f(p) * 1000.0).round() as i64).collect();
                v.sort_unstable();
                v.dedup();
                v
            };
            (axis(|p| p.x), axis(|p| p.y), axis(|p| p.z))
        };
        let close = |got: &[i64], want: &[i64]| {
            assert_eq!(got.len(), want.len(), "got {got:?} want {want:?}");
            assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() <= 1), "got {got:?} want {want:?}");
        };
        let flags = "-offsetAsFraction 1 -forceParallel 0 -offset 0.2 -f 0.5 -segments 1 -depth 1 -mitering 0 -miterAlong 0 -chamfer 1 -angleTolerance 180 -subdivideNgons 1 -mergeVertices 1 -mergeVertexTolerance 0.0001 -smoothingAngle 30";
        let world_ys = [-500, -250, 250, 500];

        // worldSpace off: local-space bevel stretched by the object's 3x X scale
        let mut s = Scene::new();
        mel(&mut s, &format!("polyCube -n c; scale 3 1 1 c; select -r c; polyBevel {flags};")).unwrap();
        let id = s.find("c").unwrap();
        let (xs, ys, zs) = world_sets(&s, &id);
        close(&xs, &[-1500, -750, 750, 1500]);
        close(&ys, &world_ys);
        close(&zs, &world_ys);

        // worldSpace on: uniform world-space bevel
        let mut s = Scene::new();
        mel(&mut s, &format!("polyCube -n c; scale 3 1 1 c; select -r c; polyBevel {flags} -worldSpace 1;")).unwrap();
        let id = s.find("c").unwrap();
        let (xs, ys, zs) = world_sets(&s, &id);
        close(&xs, &[-1500, -1250, 1250, 1500]);
        close(&ys, &world_ys);
        close(&zs, &world_ys);
        let hist = s.history_metas(&id);
        let idx = hist.iter().position(|h| h.ty == "polyBevel").expect("polyBevel history");
        let p = s.history_node(&id, idx).unwrap().params;
        assert_eq!(p.get("worldSpace").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(p.get("inputMatrix"), Some(&json!([3.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0])));
        // history edits re-use the creation-time matrix, matching Maya
        s.set_history_param(&id, idx, "fraction", json!(0.2));
        let (xs, ys, _) = world_sets(&s, &id);
        close(&xs, &[-1500, -1400, 1400, 1500]);
        close(&ys, &[-500, -400, 400, 500]);
        mel(&mut s, "scale 6 1 1 c;").unwrap();
        let (xs, ys, _) = world_sets(&s, &id);
        close(&xs, &[-3000, -2800, 2800, 3000]);
        close(&ys, &[-500, -400, 400, 500]);
        s.set_history_param(&id, idx, "fraction", json!(0.5));
        let (xs, ys, _) = world_sets(&s, &id);
        close(&xs, &[-3000, -2500, 2500, 3000]);
        close(&ys, &world_ys);

        // a parent group's scale is part of the captured world matrix
        let mut s = Scene::new();
        mel(&mut s, &format!("polyCube -n c; scale 2 1 1 c; group -n g c; scale 2 1 1 g; select -r c; polyBevel {flags} -worldSpace 1;")).unwrap();
        let id = s.find("c").unwrap();
        let (xs, ys, _) = world_sets(&s, &id);
        close(&xs, &[-2000, -1750, 1750, 2000]);
        close(&ys, &world_ys);
    }

    /// Maya 2020 polyBevel3 edge smoothing: edges surviving from the input keep their
    /// hardness, new bevel edges are hard at or above smoothingAngle (measured in the bevel's
    /// space, so a world-space bevel on a scaled object still shades flat and faceted).
    #[test]
    fn bevel_hard_edges_match_maya_around_smoothing_angle() {
        let flags = "-offsetAsFraction 1 -forceParallel 0 -offset 0.2 -f 0.5 -segments 1 -depth 1 -mitering 0 -miterAlong 0 -chamfer 1 -angleTolerance 180 -subdivideNgons 1 -mergeVertices 1 -mergeVertexTolerance 0.0001";
        let counts = |s: &Scene, id: &str| -> (usize, usize) {
            let m = &s.node(id).unwrap().mesh().unwrap().mesh;
            let topo = m.topo();
            let hard = m.hard_edges(&topo);
            (hard.iter().filter(|&&h| !h).count(), hard.iter().filter(|&&h| h).count())
        };
        let run = |setup: &str, sel: &str, extra: &str| -> (Scene, String) {
            let mut s = Scene::new();
            mel(&mut s, &format!("{setup} {sel} polyBevel {flags} {extra} -ch 0;")).unwrap();
            let id = s.find("c").unwrap();
            (s, id)
        };
        // all cube edges: sa30 hard, sa180 soft; two segments soften only the strip edges (Maya 72/36 of 108)
        let (s, id) = run("polyCube -n c;", "select -r c.e[*];", "-smoothingAngle 30");
        assert_eq!(counts(&s, &id), (0, 48));
        let (s, id) = run("polyCube -n c;", "select -r c.e[*];", "-smoothingAngle 180");
        assert_eq!(counts(&s, &id), (48, 0));
        let (s, id) = run("polyCube -n c;", "select -r c.e[*];", "-segments 2 -smoothingAngle 30");
        assert_eq!(counts(&s, &id), (72, 36));
        // world-space bevel on a 3x1x1 scaled cube: all edges hard, every face flat shaded
        let (s, id) = run("polyCube -n c; scale 3 1 1 c;", "select -r c;", "-worldSpace 1 -smoothingAngle 30");
        assert_eq!(counts(&s, &id), (0, 48));
        let (s2, id2) = run("polyCube -n c; scale 3 1 1 c;", "select -r c;", "-segments 2 -worldSpace 1 -smoothingAngle 30");
        assert_eq!(counts(&s2, &id2), (72, 36));
        let mut s3 = Scene::new();
        mel(&mut s3, &format!("polyCube -n c; scale 3 1 1 c; select -r c; polyBevel {flags} -worldSpace 1 -smoothingAngle 30 -ch 1;")).unwrap();
        let id3 = s3.find("c").unwrap();
        assert_eq!(counts(&s3, &id3), (0, 48));
        let m = &s3.node(&id3).unwrap().mesh().unwrap().mesh;
        let normals = m.corner_normals();
        for (fi, f) in m.f.iter().enumerate() {
            let n = m.face_normal(fi).normalize_or_zero();
            assert!(f.iter().enumerate().all(|(ci, _)| normals[fi][ci].dot(n) > 0.9999), "face {fi} should be flat shaded");
        }
        // editing the node's smoothingAngle re-evaluates the stored world-space bevel
        let idx = s3.history_metas(&id3).iter().position(|h| h.ty == "polyBevel").unwrap();
        s3.set_history_param(&id3, idx, "smoothingAngle", json!(180.0));
        assert_eq!(counts(&s3, &id3), (48, 0));
        // one edge: surviving (even trimmed) original edges keep their flags; the 4 new bevel edges follow the angle
        let (s, id) = run("polyCube -n c;", "select -r c.e[0];", "-smoothingAngle 30");
        assert_eq!(counts(&s, &id), (0, 15));
        let (s, id) = run("polyCube -n c;", "select -r c.e[0];", "-smoothingAngle 180");
        assert_eq!(counts(&s, &id), (4, 11));
        let (s, id) = run("polyCube -n c; polySoftEdge -a 180 c.e[*];", "select -r c.e[0];", "-smoothingAngle 30");
        assert_eq!(counts(&s, &id), (11, 4));
    }

    #[test]
    fn nonlinear_deformer_follows_handle() {
        let mut s = Scene::new();
        mel(&mut s, "polyCylinder -h 4 -sh 8; nonLinear -type twist -endAngle 90;").unwrap();
        let c = s.find("pCylinder1").unwrap();
        assert_eq!(s.history_view(&c).last().unwrap().name, "twist1");
        let ti = s.node(&c).unwrap().mesh().unwrap().mesh.v.iter().position(|v| v.y > 1.99).unwrap();
        let top = |s: &Scene| s.node(&c).unwrap().mesh().unwrap().mesh.v[ti];
        let before = top(&s);
        mel(&mut s, "setAttr twist1.endAngle 0;").unwrap();
        let after = top(&s);
        assert!((before - after).length() > 0.1);
        // moving the handle re-evaluates the deformation
        mel(&mut s, "setAttr twist1.endAngle 90; move -r 0 10 0 twist1Handle;").unwrap();
        let moved = top(&s);
        assert!((moved - before).length() > 0.01);
    }

    #[test]
    fn joints_skin_and_constraints() {
        let mut s = Scene::new();
        mel(&mut s, "polyCylinder -h 4 -sh 8; move -r 0 2 0; select -cl; joint -p 0 0 0; joint -p 0 2 0; joint -p 0 4 0;").unwrap();
        let j2 = s.find("joint2").unwrap();
        assert_eq!(s.node(&j2).unwrap().parent.as_deref(), s.find("joint1").as_deref());
        mel(&mut s, "select -r joint1 pCylinder1; skinCluster -mi 2;").unwrap();
        let c = s.find("pCylinder1").unwrap();
        let tip = s.node(&c).unwrap().mesh().unwrap().mesh.v.iter().position(|v| v.y > 1.99).unwrap();
        let before = s.mesh_world(&c).unwrap().v[tip];
        mel(&mut s, "setAttr joint2.rotateZ 90;").unwrap();
        let after = s.mesh_world(&c).unwrap().v[tip];
        assert!(after.x < before.x - 1.0, "{before} -> {after}");
        // a point constraint follows its target and survives save/load
        mel(&mut s, "spaceLocator; move 5 1 0; polySphere -n ball; select -r locator1 ball; pointConstraint;").unwrap();
        let b = s.find("ball").unwrap();
        assert!((s.world_pivot(&b) - DVec3::new(5.0, 1.0, 0.0)).length() < 1e-9);
        mel(&mut s, "move 2 2 2 locator1; currentTime 2;").unwrap();
        assert!((s.world_pivot(&b) - DVec3::new(2.0, 2.0, 2.0)).length() < 1e-9);
        let data = s.serialize();
        let mut s2 = Scene::new();
        s2.load(&data).unwrap();
        assert_eq!(s2.constraints.len(), 1);
    }

    #[test]
    fn maintain_offset_with_several_targets_keeps_the_driven_object_in_place() {
        // the -mo offset must be measured against the blend of all targets that evaluation
        // applies it to, not against the first target only
        let close = |a: DMat4, b: DMat4| (a - b).to_cols_array().iter().all(|x| x.abs() < 1e-6);
        let mut s = Scene::new();
        mel(&mut s, "spaceLocator -n a; rotate 0 90 0; spaceLocator -n b; polyCube -n c; rotate 0 0 30;").unwrap();
        let c = s.find("c").unwrap();
        let before = s.world_matrix(&c);
        mel(&mut s, "select -r a b c; orientConstraint -mo;").unwrap();
        assert!(close(s.world_matrix(&c), before), "orient -mo moved c: {before} -> {}", s.world_matrix(&c));
        // and it still follows: turning both targets by 40 degrees turns c by 40 degrees
        mel(&mut s, "rotate -r 0 40 0 a; rotate -r 0 40 0 b; currentTime 2;").unwrap();
        let want = DMat4::from_quat(DQuat::from_rotation_y(40f64.to_radians())) * before;
        assert!(close(s.world_matrix(&c), want), "orient: {want} != {}", s.world_matrix(&c));

        let mut s = Scene::new();
        mel(&mut s, "spaceLocator -n a; scale 2 2 2; spaceLocator -n b; polyCube -n c; scale 1 3 1;").unwrap();
        let c = s.find("c").unwrap();
        let before = s.world_matrix(&c);
        mel(&mut s, "select -r a b c; scaleConstraint -mo;").unwrap();
        assert!(close(s.world_matrix(&c), before), "scale -mo moved c: {before} -> {}", s.world_matrix(&c));
        // mean target scale 1.5 -> 2.5 scales c by 5/3
        mel(&mut s, "scale 4 4 4 a; currentTime 2;").unwrap();
        let got = s.world_matrix(&c).to_scale_rotation_translation().0;
        assert!((got - DVec3::new(5.0 / 3.0, 5.0, 5.0 / 3.0)).length() < 1e-6, "scale: {got}");
    }

    #[test]
    fn keys_and_time() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube; setKeyframe -at tx -t 1 -v 0; setKeyframe -at tx -t 10 -v 9; currentTime 10;").unwrap();
        let id = s.find("pCube1").unwrap();
        assert!((s.get_attr_f(&id, "tx") - 9.0).abs() < 1e-9);
        let r = mel(&mut s, "keyframe -q -tc -at tx pCube1;").unwrap();
        assert_eq!(r.list().len(), 2);
    }

    #[test]
    fn set_keyframe_obeys_layer_attribute_membership() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n pCube1; select -r pCube1;").unwrap();
        let a = s.find("pCube1").unwrap();
        s.anim_layers.push(crate::anim::AnimLayer {
            id: "al1".into(),
            name: "Layer 1".into(),
            weight_curve: Default::default(),
            members: vec![a.clone()],
            attrs: vec![crate::anim::Anim::key(&a, "translateX")],
            parent: None,
            curves: Default::default(),
        });
        s.anim_layer_current = Some("al1".into());
        assert_eq!(mel(&mut s, "setKeyframe -at translateX;").unwrap().num(), 1.0);
        assert_eq!(mel(&mut s, "setKeyframe -at translateY;").unwrap().num(), 0.0);
        assert!(s.anim_layer_curve("al1", &crate::anim::Anim::key(&a, "translateX")).is_some());
        assert!(s.anim_layer_curve("al1", &crate::anim::Anim::key(&a, "translateY")).is_none());
        assert!(!s.anim.curves.contains_key(&crate::anim::Anim::key(&a, "translateY")));
    }

    #[test]
    fn container_published_attributes() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n pCube1; select -r pCube1; container -n asset1;").unwrap();
        assert_eq!(s.node(&s.find("asset1").unwrap()).unwrap().kind, "container");
        assert_eq!(s.node(&s.find("pCube1").unwrap()).unwrap().parent.as_deref(), Some(s.find("asset1").unwrap().as_str()));
        mel(&mut s, "select -r pCube1; container -e -publishName pubTx asset1; container -e -ba pCube1.translateX pubTx asset1;").unwrap();
        assert_eq!(mel(&mut s, "container -q -publishName -publishAttr pCube1.translateX asset1;").unwrap().list(), vec![Val::Str("pubTx".into())]);
        assert_eq!(mel(&mut s, "container -q -ba asset1;").unwrap().list(), vec![Val::Str("pCube1.translateX".into())]);
        assert_eq!(mel(&mut s, "container -q -fc pCube1;").unwrap().list(), vec![Val::Str("asset1".into())]);

        let cube1 = s.find("pCube1").unwrap();
        mel(&mut s, "setAttr asset1.pubTx 2.5;").unwrap();
        assert!((s.get_attr_f(&cube1, "tx") - 2.5).abs() < 1e-9);
        assert!((mel(&mut s, "getAttr asset1.pubTx;").unwrap().num() - 2.5).abs() < 1e-9);

        mel(&mut s, "polyCube -n pCube2; connectAttr asset1.pubTx pCube2.translateY;").unwrap();
        assert_eq!(mel(&mut s, "isConnected asset1.pubTx pCube2.translateY;").unwrap().num(), 1.0);
        mel(&mut s, "setAttr asset1.pubTx 4;").unwrap();
        s.apply_anim();
        let cube2 = s.find("pCube2").unwrap();
        assert!((s.get_attr_f(&cube2, "ty") - 4.0).abs() < 1e-9);

        let data = s.serialize();
        let mut s2 = Scene::new();
        s2.load(&data).unwrap();
        let a = s2.find("asset1").unwrap();
        assert!(s2.node(&a).unwrap().published.contains_key("pubTx"));

        mel(&mut s, "container -e -unpublishName pubTx asset1;").unwrap();
        assert!(mel(&mut s, "getAttr asset1.pubTx;").is_err());
    }

    #[test]
    fn selecting_an_edge_keeps_the_face_selection() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.f[0];").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Face));
        assert_eq!(s.comp_sel(&id).f.len(), 1);
        // switching to an edge keeps the face set stored
        mel(&mut s, "select -r c.e[0];").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Edge));
        assert_eq!(s.comp_sel(&id).e.len(), 1);
        assert_eq!(s.comp_sel(&id).f.len(), 1);
        s.set_comp_mode(Some(CompMode::Face));
        assert_eq!(component_names(&s, &id), vec!["c.f[0]".to_string()]);
        // explicit conversion replaces the edge set, not the face set
        mel(&mut s, "ConvertSelectionToEdges;").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Edge));
        assert_eq!(s.comp_sel(&id).f.len(), 1);
        assert!(!s.comp_sel(&id).e.is_empty());
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    use crate::mel::Interp;

    #[test]
    fn curve_points_are_not_a_position() {
        let mut s = Scene::new();
        Interp::new().run(&mut s, &mut NoHost, "curve -d 1 -p 0 0 0 -p 5 0 0; curve -arc -p -2 0 3 -p 0 1.5 3 -p 2 0 3; polyCreateFacet -p 0 0 0 -p 1 0 0 -p 1 0 1;").unwrap();
        let c = s.find("curve1").unwrap();
        assert_eq!(s.node(&c).unwrap().xf.t, [0.0; 3]);
        let a = s.find("curve2").unwrap();
        let b = s.world_bbox(&a);
        assert!(b.max.y > 1.4 && b.max.y <= 1.5 + 1e-9 && (b.min.x + 2.0).abs() < 1e-6, "{b:?}");
        let f = s.find("polySurface1").unwrap();
        let fb = s.world_bbox(&f);
        assert!((fb.min.x).abs() < 1e-9 && (fb.max.x - 1.0).abs() < 1e-9);
        assert!(s.node(&f).unwrap().mesh().unwrap().mesh.face_normal(0).y > 0.0);
    }

    #[test]
    fn create_then_move_selection() {
        let mut s = Scene::new();
        Interp::new().run(&mut s, &mut NoHost, "camera; move -r 6 3 6; spotLight; move -r 1 2 3;").unwrap();
        let c = s.find("camera1").unwrap();
        // JS `createCamera` starts at (0, 2, 10)
        assert_eq!(s.node(&c).unwrap().xf.t, [6.0, 5.0, 16.0]);
        let l = s.find("spotLight1").unwrap();
        assert_eq!(s.node(&l).unwrap().xf.t, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn curve_cvs_select_and_move() {
        let mut s = Scene::new();
        let mut i = Interp::new();
        i.run(&mut s, &mut NoHost, "curve -d 3 -p 0 0 0 -p 1 2 0 -p 2 0 0 -p 3 2 0 -n c1;").unwrap();
        i.run(&mut s, &mut NoHost, "select -r c1.cv[1];").unwrap();
        let c = s.find("c1").unwrap();
        assert_eq!(s.comp_mode, Some(CompMode::Vertex));
        assert_eq!(s.comp_verts(&c), vec![1]);
        assert_eq!(component_names(&s, &c), vec!["c1.cv[1]".to_string()]);
        let before = s.node(&c).unwrap().curve().unwrap().cvs[1];
        i.run(&mut s, &mut NoHost, "move -r 0 1 0;").unwrap();
        let after = s.node(&c).unwrap().curve().unwrap().cvs[1];
        assert!((after - before - DVec3::new(0.0, 1.0, 0.0)).length() < 1e-9, "{before:?} {after:?}");
        // `cv[*]` / ranges select CVs, and all/invert understand a curve's vertex count
        i.run(&mut s, &mut NoHost, "select -r c1.cv[0:1];").unwrap();
        assert_eq!(s.comp_verts(&c), vec![0, 1]);
        crate::selection::all_components(&mut s, false);
        assert_eq!(s.comp_verts(&c), vec![0, 1, 2, 3]);
        crate::selection::all_components(&mut s, true);
        assert!(s.comp_verts(&c).is_empty());
    }
}

#[cfg(test)]
mod b20_tests {
    use super::*;
    use crate::mel::Interp;

    fn mel(s: &mut Scene, src: &str) -> Result<Val, String> {
        Interp::new().run(s, &mut NoHost, src)
    }

    #[test]
    fn distance_instance_connection_info() {
        let mut s = Scene::new();
        mel(&mut s, "distanceDimension -sp 0 0 0 -ep 3 4 0;").unwrap();
        let d = s.nodes.values().find(|n| n.kind == "distanceDimension").unwrap().id.clone();
        assert!((s.extra_f(&d, "distance", 0.0) - 5.0).abs() < 1e-9);
        mel(&mut s, "move 0 0 0 locator2;").unwrap();
        s.eval_constraints();
        assert!(s.extra_f(&d, "distance", 0.0).abs() < 1e-9);
        // instances follow their source's shape
        mel(&mut s, "polyCube -n src; instance -n inst src; setAttr polyCube1.width 3;").unwrap();
        s.eval_constraints();
        let inst = s.find("inst").unwrap();
        let w = s.world_bbox(&inst).size().x;
        assert!((w - 3.0).abs() < 1e-9, "instance width {w}");
        // connectionInfo
        mel(&mut s, "spaceLocator -n a; spaceLocator -n b; connectAttr a.tx b.ty;").unwrap();
        assert_eq!(mel(&mut s, "connectionInfo -sfd b.ty;").unwrap().str(), "a.translateX");
        assert_eq!(mel(&mut s, "connectionInfo -is a.tx;").unwrap().str(), "1");
        assert!(mel(&mut s, "python \"print 1\";").is_err());
    }
}

#[cfg(test)]
mod issue92_tests {
    use super::*;
    use crate::mel::Interp;

    fn mel(s: &mut Scene, src: &str) -> Result<Val, String> {
        Interp::new().run(s, &mut NoHost, src)
    }

    fn counts(s: &Scene, id: &str) -> (usize, usize, usize) {
        let m = &s.node(id).unwrap().mesh().unwrap().mesh;
        (m.v.len(), m.topo().edges.len(), m.f.len())
    }

    #[test]
    fn poly_bridge_edge_bridges_border_loops_and_validates_interior_edges() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.e[0] c.e[1];").unwrap();
        let err = mel(&mut s, "polyBridgeEdge;").unwrap_err();
        assert!(err.contains("requires equal number of border edges"), "{err}");
        let id = s.find("c").unwrap();
        assert!(
            s.history_metas(&id).iter().all(|h| h.ty != "polyBridgeEdge"),
            "a rejected bridge must not leave a history node"
        );
        assert_eq!(counts(&s, &id), (8, 12, 6));

        let mut s = Scene::new();
        mel(
            &mut s,
            "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n mesh a b; select -r mesh.e[*]; polyBridgeEdge -dv 0;",
        )
        .unwrap();
        let id = s.find("mesh").unwrap();
        assert_eq!(counts(&s, &id), (8, 12, 6), "two full loops bridge with four quads");
        let h = s.history_metas(&id).into_iter().find(|h| h.ty == "polyBridgeEdge").expect("polyBridgeEdge history");
        assert_eq!(h.name, "polyBridgeEdge1");
        let idx = s.history_metas(&id).iter().position(|m| m.id == h.id).unwrap();
        s.set_history_param(&id, idx, "divisions", json!(1));
        assert_eq!(counts(&s, &id), (12, 20, 10), "divisions=1 inserts one intermediate ring");

        // two partial chains: 2 edges from each loop, bridged with 2 quads sharing a connector
        let mut s = Scene::new();
        mel(
            &mut s,
            "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n mesh a b; select -r mesh.e[0:1] mesh.e[4:5]; polyBridgeEdge;",
        )
        .unwrap();
        let id = s.find("mesh").unwrap();
        assert_eq!(counts(&s, &id), (11, 16, 6), "two partial chains with default divisions=1 (matches Maya)");
    }

    #[test]
    fn poly_bridge_edge_joins_one_border_and_reports_what_it_cannot_bridge() {
        // A 3x2 plane without its front middle face: both sides of the gap lie on one border.
        let u = "polyPlane -n p -sx 3 -sy 2 -w 3 -h 2; delete p.f[1];";
        for curve_type in 0..3 {
            let mut s = Scene::new();
            mel(&mut s, &format!("{u} select -r p.e[1] p.e[7]; polyBridgeEdge -dv 0 -ctp {curve_type};")).unwrap();
            let id = s.find("p").unwrap();
            assert_eq!(counts(&s, &id), (12, 17, 6), "curve type {curve_type}: the gap is closed by one quad");
            assert!(s.nodes.values().filter_map(|n| match &n.shape { Shape::Curve(c) => Some(c), _ => None }).all(|c| c.cvs.iter().all(|v| v.is_finite())));
        }

        let mixed = "polyCube -n c; polyCone -n k -sx 4; move 5 0 0 k; polyUnite -n p c k;";
        for (setup, pick, why) in [
            (u, "p.e[0] p.e[1]", "connected edges"),
            (u, "p.e[2] p.e[6]", "interior edges"),
            (u, "p.f[0]", "one face"),
            (u, "p.vtx[0:1]", "vertices"),
            (u, "p", "no components"),
            (mixed, "p.f[0] p.f[7]", "a quad and a triangle"),
            (u, "p.f[2:3]", "faces that share an edge"),
            ("polyPlane -n p -sx 1 -sy 1;", "p.e[0] p.e[3]", "opposite edges of one face"),
        ] {
            let mut s = Scene::new();
            mel(&mut s, &format!("{setup} select -r {pick};")).unwrap();
            let id = s.find("p").unwrap();
            let before = counts(&s, &id);
            let err = mel(&mut s, "polyBridgeEdge;").expect_err(why);
            assert!(!err.is_empty(), "{why}");
            assert_eq!(counts(&s, &id), before, "{why}: the mesh must not change");
            assert!(s.history_metas(&id).iter().all(|h| h.ty != "polyBridgeEdge"), "{why}: no history node");
        }
    }

    #[test]
    fn poly_bridge_edge_partial_chains_wind_like_the_surrounding_faces() {
        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n m a b; select -r m.e[1] m.e[7]; polyBridgeEdge -dv 1;").unwrap();
        let id = s.find("m").unwrap();
        let mut seen = std::collections::HashSet::new();
        for f in &s.node(&id).unwrap().mesh().unwrap().mesh.f {
            for i in 0..f.len() {
                assert!(seen.insert((f[i], f[(i + 1) % f.len()])), "neighbouring faces must run along their shared edge in opposite directions");
            }
        }
    }

    #[test]
    fn poly_bridge_edge_options_become_channels_and_world_space_changes_result() {
        let mut s = Scene::new();
        mel(
            &mut s,
            "polyCreateFacet -n a -p -2 -1 1 -p -2 -1 -1 -p -2 1 -1 -p -2 1 1; polyCreateFacet -n b -p 2 -1 1 -p 2 1 1 -p 2 1 -1 -p 2 -1 -1; polyUnite -n mesh a b; select -r mesh.e[*]; polyBridgeEdge -dv 1 -twt 90 -tp 0.5 -ctp 1 -bo 1 -sv1 0 -sv2 6 -sma 0 -d 1 -sd 1 -td 0 -rev true -ws false;",
        )
        .unwrap();
        let id = s.find("mesh").unwrap();
        assert_eq!(counts(&s, &id), (12, 20, 10));
        let hs = s.history_metas(&id);
        let idx = hs.iter().position(|h| h.ty == "polyBridgeEdge").expect("polyBridgeEdge history");
        let hist = s.history_node(&id, idx).expect("history node");
        let p = &hist.params;
        let int = |k: &str| p.get(k).and_then(|v| v.as_i64());
        let num = |k: &str| p.get(k).and_then(|v| v.as_f64());
        assert_eq!(int("divisions"), Some(1));
        assert_eq!(int("bridgeOffset"), Some(1));
        assert_eq!(int("startVert1"), Some(0));
        assert_eq!(int("startVert2"), Some(6));
        assert_eq!(num("twist"), Some(90.0));
        assert_eq!(num("taper"), Some(0.5));
        assert_eq!(int("curveType"), Some(1));
        assert_eq!(int("direction"), Some(1));
        assert_eq!(int("sourceDirection"), Some(1));
        assert_eq!(int("targetDirection"), Some(0));
        assert_eq!(num("smoothingAngle"), Some(0.0));
        assert_eq!(p.get("reverse").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(p.get("worldSpace").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(p.get("owner").and_then(|v| v.as_str()), Some(id.as_str()));

        let before = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        s.set_history_param(&id, idx, "twist", json!(0.0));
        let after_twist = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        assert!(before.iter().zip(&after_twist).any(|(a, b)| a.distance(*b) > 1e-3), "editing twist re-evaluates the bridge");
        s.set_history_params(&id, idx, &[("curveType".into(), json!(1)), ("twist".into(), json!(90.0)), ("reverse".into(), json!(false))]);
        let blend_a = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        s.set_history_param(&id, idx, "taper", json!(1.0));
        let blend_b = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        assert!(blend_a.iter().zip(&blend_b).any(|(a, b)| a.distance(*b) > 1e-3), "editing taper re-evaluates a smooth bridge");
        s.set_history_param(&id, idx, "curveType", json!(0));
        assert_eq!(counts(&s, &id), (12, 20, 10));

        let bridge_world = |ws: bool| -> Vec<glam::DVec3> {
            let mut s = Scene::new();
            let cmd = format!(
                "polyCreateFacet -n a -p -2 -1 1 -p -2 -1 -1 -p -2 1 -1 -p -2 1 1; polyCreateFacet -n b -p 2 -1 1 -p 2 1 1 -p 2 1 -1 -p 2 -1 -1; polyUnite -n mesh a b; select -r mesh; scale 1 3 1; select -r mesh.e[*]; polyBridgeEdge -dv 1 -ctp 1 -twt 90 -ws {};",
                ws
            );
            mel(&mut s, &cmd).unwrap();
            let id = s.find("mesh").unwrap();
            s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec()
        };
        let local = bridge_world(false);
        let world = bridge_world(true);
        assert_eq!(local.len(), world.len());
        assert!(local.iter().zip(&world).any(|(a, b)| a.distance(*b) > 1e-3), "worldSpace bridges in world coordinates on non-uniformly scaled objects");
    }

    #[test]
    fn poly_close_border_fills_only_the_selected_hole_loop() {
        let mut s = Scene::new();
        mel(
            &mut s,
            "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n mesh a b;",
        )
        .unwrap();
        let id = s.find("mesh").unwrap();
        let mesh = s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let loops = mesh.boundary_loops();
        assert_eq!(loops.len(), 2);
        let n = loops[0].len();
        let edges: Vec<(u32, u32)> = (0..n).map(|i| crate::mesh::epair(loops[0][i], loops[0][(i + 1) % n])).collect();
        s.set_comp_mode(Some(CompMode::Edge));
        s.comp.entry(id.clone()).or_default().e = edges.into_iter().collect();
        s.select(std::slice::from_ref(&id), SelMode::Replace);
        s.set_hilite(std::slice::from_ref(&id));
        mel(&mut s, "polyCloseBorder;").unwrap();
        let out = &s.node(&id).unwrap().mesh().unwrap().mesh;
        assert_eq!(out.f.len(), 3, "only the loop touched by the selected edges is filled");
        assert_eq!(out.boundary_loops().len(), 1, "the other hole stays open");
        assert!(s.history_metas(&id).iter().any(|h| h.ty == "polyCloseBorder"));
        let idx = s.history_metas(&id).len() - 1;
        assert!(s.history_node(&id, idx).unwrap().params.get("edges").is_some());
    }

    const FACING_RINGS: &str = "polyCreateFacet -n a -p -2 -1 1 -p -2 -1 -1 -p -2 1 -1 -p -2 1 1; polyCreateFacet -n b -p 2 -1 1 -p 2 1 1 -p 2 1 -1 -p 2 -1 -1; polyUnite -n mesh a b; select -r mesh.e[*];";

    #[test]
    fn poly_bridge_edge_curve_mode_links_an_editable_curve_and_taper_ramp() {
        let mut s = Scene::new();
        mel(&mut s, &format!("{FACING_RINGS} polyBridgeEdge -dv 2 -ctp 2;")).unwrap();
        let id = s.find("mesh").unwrap();
        let cid = s.find("curve1").expect("Smooth + Curve creates the implicit guide curve");
        assert!(matches!(&s.node(&cid).unwrap().shape, Shape::Curve(c) if c.degree == 5 && c.cvs.len() == 6));
        assert_eq!(s.node(&cid).unwrap().parent.as_deref(), Some(id.as_str()), "guide curve is parented to the mesh");
        let idx = s.history_metas(&id).iter().position(|h| h.ty == "polyBridgeEdge").unwrap();
        let hist = s.history_node(&id, idx).unwrap();
        assert_eq!(hist.params.get("inputCurve").and_then(|v| v.as_str()), Some(cid.as_str()));
        let before = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        // Editing a guide CV updates the bridge through the history dependency.
        mel(&mut s, "select -r curve1.cv[2]; move -r 0 0 1;").unwrap();
        let after = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        assert_eq!(before.len(), after.len());
        assert!(before.iter().zip(&after).any(|(a, b)| a.distance(*b) > 1e-3), "moving the guide curve bends the bridge");

        // An explicit -inc curve is used as-is and no implicit curve is created.
        let mut s = Scene::new();
        mel(&mut s, "curve -n path -d 1 -p -2 0 0 -p 0 0 2 -p 2 0 0;").unwrap();
        mel(&mut s, &format!("{FACING_RINGS} polyBridgeEdge -dv 2 -ctp 2 -inc path;")).unwrap();
        let id = s.find("mesh").unwrap();
        let path = s.find("path").unwrap();
        assert!(s.find("curve1").is_none(), "explicit curve must not create a second guide curve");
        let idx = s.history_metas(&id).iter().position(|h| h.ty == "polyBridgeEdge").unwrap();
        assert_eq!(s.history_node(&id, idx).unwrap().params.get("inputCurve").and_then(|v| v.as_str()), Some(path.as_str()));

        // Taper ramp flags are stored on the history node and drive the geometry.
        let mut s = Scene::new();
        mel(&mut s, &format!("{FACING_RINGS} polyBridgeEdge -dv 2 -ctp 1 -cp 0 -cfv 0.5 -ci 1 -cp 1 -cfv 2.0 -ci 1;")).unwrap();
        let id = s.find("mesh").unwrap();
        let idx = s.history_metas(&id).iter().position(|h| h.ty == "polyBridgeEdge").unwrap();
        let h = s.history_node(&id, idx).unwrap();
        assert_eq!(h.params.get("taperCurve"), Some(&json!([[0.0, 0.5, 1], [1.0, 2.0, 1]])));
        let pts = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        assert_eq!(pts.len(), 8);
        s.set_history_param(&id, idx, "taperCurve", json!([[0.0, 1.5, 1]]));
        let edited = s.node(&id).unwrap().mesh().unwrap().mesh.v[8..].to_vec();
        assert!(pts.iter().zip(&edited).any(|(a, b)| a.distance(*b) > 1e-3), "editing the taper ramp re-evaluates the bridge");
    }

    #[test]
    fn poly_bridge_edge_loops_and_faces_wind_like_their_neighbours() {
        let cubes = "polyCube -n a; polyCube -n b; move 0 3 0 b;";
        for (label, src) in [
            ("two faces", format!("{cubes} polyUnite -n m a b; select -r m.f[1] m.f[9]; polyBridgeEdge -dv 1;")),
            ("two border loops", format!("{cubes} delete a.f[1]; delete b.f[3]; polyUnite -n m a b; select -r m.e[2] m.e[4] m.e[10:12] m.e[20] m.e[22:23]; polyBridgeEdge -dv 1;")),
            ("two faces that look the same way", format!("{cubes} move 3 0 1 b; polyUnite -n m a b; select -r m.f[1] m.f[7]; polyBridgeEdge -dv 1;")),
            ("the outlines of two coplanar planes", "polyPlane -n a -sx 1 -sy 1; polyPlane -n b -sx 1 -sy 1; move 3 0 1 b; polyUnite -n m a b; select -r m.e[*]; polyBridgeEdge -dv 1;".to_string()),
        ] {
            let mut s = Scene::new();
            mel(&mut s, &src).unwrap();
            let id = s.find("m").unwrap();
            let mut seen = std::collections::HashSet::new();
            for f in &s.node(&id).unwrap().mesh().unwrap().mesh.f {
                for i in 0..f.len() {
                    assert!(seen.insert((f[i], f[(i + 1) % f.len()])), "{label}: neighbouring faces must run along their shared edge in opposite directions");
                }
            }
        }
    }

    #[test]
    fn poly_bridge_edge_accepts_loop_edges_selected_as_multiple_ranges() {
        let mut s = Scene::new();
        mel(
            &mut s,
            "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n mesh a b;",
        )
        .unwrap();
        let id = s.find("mesh").unwrap();
        let mesh = s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let topo = mesh.topo();
        let mut picks = vec![];
        for l in mesh.boundary_loops() {
            let n = l.len();
            let edges: Vec<usize> = (0..n).filter_map(|i| topo.edge(l[i], l[(i + 1) % n])).collect();
            // Alternate edges so each loop arrives as several disjoint component ranges.
            for &e in edges.iter().step_by(2) {
                picks.push(format!("mesh.e[{e}]"));
            }
            for &e in edges.iter().skip(1).step_by(2) {
                picks.push(format!("mesh.e[{e}]"));
            }
        }
        mel(&mut s, &format!("select -r {}; polyBridgeEdge -dv 0;", picks.join(" "))).unwrap();
        assert_eq!(counts(&s, &id), (8, 12, 6), "two loops split into multiple range args bridge once");
    }

    #[test]
    fn delete_edge_vertex_and_vertex_match_maya() {
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.e[0]; polyDelEdge;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (8, 11, 5));
        mel(&mut s, "select -r c.e[1]; polyDelEdge -cv true;").unwrap();
        // deleting another edge and cleaning winged vertices removes the edge endpoints
        assert!(counts(&s, &id).0 < 8, "cleanVertices removes winged vertices: {:?}", counts(&s, &id));

        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.e[0]; polyDelEdge -cv true;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (6, 9, 5));

        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 1 -sy 1; select -r p.vtx[0]; polyDelVertex;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (3, 3, 1), "winged plane corner becomes a triangle");

        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.vtx[0]; polyDelVertex;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (8, 12, 6), "non-winged cube corner is left alone");

        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 2 -sy 2; select -r p.vtx[4]; polyDelVertex;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (9, 12, 4), "interior vertex is not winged");
    }

    fn faces_world(s: &Scene, id: &str) -> Vec<Vec<(i64, i64, i64)>> {
        let m = &s.node(id).unwrap().mesh().unwrap().mesh;
        let q = |v: u32| {
            let p = m.v[v as usize];
            ((p.x * 1000.0).round() as i64, (p.y * 1000.0).round() as i64, (p.z * 1000.0).round() as i64)
        };
        let mut out: Vec<Vec<(i64, i64, i64)>> = m.f.iter().map(|f| { let mut v: Vec<_> = f.iter().map(|&v| q(v)).collect(); v.sort(); v }).collect();
        out.sort();
        out
    }

    fn f3(pts: &[(f64, f64, f64)]) -> Vec<(i64, i64, i64)> {
        let mut v: Vec<_> = pts.iter().map(|&(x, y, z)| ((x * 1000.0).round() as i64, (y * 1000.0).round() as i64, (z * 1000.0).round() as i64)).collect();
        v.sort();
        v
    }

    fn assert_faces(s: &Scene, id: &str, want: &[&[(f64, f64, f64)]]) {
        let mut w: Vec<_> = want.iter().map(|f| f3(f)).collect();
        w.sort();
        assert_eq!(faces_world(s, id), w);
    }

    fn select_edges(s: &mut Scene, obj: &str, pred: impl Fn(DVec3, DVec3) -> bool) -> usize {
        let id = s.find(obj).unwrap();
        let m = s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let topo = m.topo();
        let picks: Vec<usize> = topo.edges.iter().enumerate().filter(|(_, &(a, b))| pred(m.v[a as usize], m.v[b as usize])).map(|(i, _)| i).collect();
        let sel: Vec<String> = picks.iter().map(|e| format!("{obj}.e[{e}]")).collect();
        mel(s, &format!("select -r {};", sel.join(" "))).unwrap();
        picks.len()
    }

    fn select_verts(s: &mut Scene, obj: &str, pred: impl Fn(DVec3) -> bool) -> usize {
        let id = s.find(obj).unwrap();
        let m = s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let picks: Vec<usize> = (0..m.v.len()).filter(|&i| pred(m.v[i])).collect();
        let sel: Vec<String> = picks.iter().map(|v| format!("{obj}.vtx[{v}]")).collect();
        mel(s, &format!("select -r {};", sel.join(" "))).unwrap();
        picks.len()
    }

    fn plane2x2(s: &mut Scene) {
        mel(s, "polyPlane -n p -sx 2 -sy 2 -w 4 -h 4;").unwrap();
    }

    fn inner(a: DVec3, b: DVec3) -> bool {
        !((a.x.abs() > 1.9 && b.x.abs() > 1.9) || (a.z.abs() > 1.9 && b.z.abs() > 1.9))
    }

    /// Maya 2020 reference faces (polyDelEdge on a 2x2 plane and a cube, world-space vertex sets).
    #[test]
    fn delete_edge_dissolve_matches_maya_reference() {
        // one inner edge, with and without -cv
        let mut s = Scene::new();
        plane2x2(&mut s);
        assert_eq!(select_edges(&mut s, "p", |a, b| inner(a, b) && a.x.abs() < 1e-6 && b.x.abs() < 1e-6 && a.z + b.z > 1.0), 1);
        mel(&mut s, "polyDelEdge;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (9, 11, 3));
        assert_faces(&s, &id, &[
            &[(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0)],
            &[(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, 0.0), (0.0, 0.0, 2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            &[(0.0, 0.0, -2.0), (0.0, 0.0, 0.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0)],
        ]);
        let mut s = Scene::new();
        plane2x2(&mut s);
        select_edges(&mut s, "p", |a, b| inner(a, b) && a.x.abs() < 1e-6 && b.x.abs() < 1e-6 && a.z + b.z > 1.0);
        mel(&mut s, "polyDelEdge -cv true;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (8, 10, 3));
        assert_faces(&s, &id, &[
            &[(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0)],
            &[(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, 0.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            &[(0.0, 0.0, -2.0), (0.0, 0.0, 0.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0)],
        ]);

        // two inner edges meeting at the centre (L shape)
        for (cv, nv, faces) in [
            (false, 9, vec![
                vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0)],
                vec![(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0), (0.0, 0.0, 2.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            ]),
            (true, 6, vec![
                vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (0.0, 0.0, -2.0)],
                vec![(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, -2.0), (2.0, 0.0, -2.0), (2.0, 0.0, 2.0)],
            ]),
        ] {
            let mut s = Scene::new();
            plane2x2(&mut s);
            let n = select_edges(&mut s, "p", |a, b| {
                inner(a, b) && ((a.x.abs() < 1e-6 && b.x.abs() < 1e-6 && a.z + b.z > 1.0) || (a.z.abs() < 1e-6 && b.z.abs() < 1e-6 && a.x + b.x > 1.0))
            });
            assert_eq!(n, 2);
            mel(&mut s, &format!("polyDelEdge -cv {};", cv)).unwrap();
            let id = s.find("p").unwrap();
            assert_eq!(counts(&s, &id), (nv, nv + 1, 2));
            let want: Vec<&[(f64, f64, f64)]> = faces.iter().map(|f| f.as_slice()).collect();
            assert_faces(&s, &id, &want);
        }

        // all four inner edges: the centre vertex is dropped and the faces merge into one outline
        for (cv, counts_want, face) in [
            (false, (8, 8, 1), vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, -2.0), (0.0, 0.0, 2.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)]),
            (true, (4, 4, 1), vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 2.0), (2.0, 0.0, -2.0), (2.0, 0.0, 2.0)]),
        ] {
            let mut s = Scene::new();
            plane2x2(&mut s);
            assert_eq!(select_edges(&mut s, "p", inner), 4);
            mel(&mut s, &format!("polyDelEdge -cv {};", cv)).unwrap();
            let id = s.find("p").unwrap();
            assert_eq!(counts(&s, &id), counts_want);
            assert_faces(&s, &id, &[&face]);
        }

        // the two vertical inner edges: two separate regions, each merging two quads into a 6-gon
        for (cv, counts_want, faces) in [
            (false, (9, 10, 2), vec![
                vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0)],
                vec![(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, 0.0), (0.0, 0.0, 2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            ]),
            (true, (6, 7, 2), vec![
                vec![(-2.0, 0.0, -2.0), (-2.0, 0.0, 0.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0)],
                vec![(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            ]),
        ] {
            let mut s = Scene::new();
            plane2x2(&mut s);
            assert_eq!(select_edges(&mut s, "p", |a, b| inner(a, b) && a.x.abs() < 1e-6 && b.x.abs() < 1e-6), 2);
            mel(&mut s, &format!("polyDelEdge -cv {};", cv)).unwrap();
            let id = s.find("p").unwrap();
            assert_eq!(counts(&s, &id), counts_want);
            let want: Vec<&[(f64, f64, f64)]> = faces.iter().map(|f| f.as_slice()).collect();
            assert_faces(&s, &id, &want);
        }

        // border edges are never deleted
        let mut s = Scene::new();
        plane2x2(&mut s);
        assert_eq!(select_edges(&mut s, "p", |a, b| !inner(a, b)), 8);
        mel(&mut s, "polyDelEdge -cv true;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (9, 12, 4));

        // cube edge 0 (shared by the front and bottom faces)
        for (cv, counts_want) in [(false, (8, 11, 5)), (true, (6, 9, 5))] {
            let mut s = Scene::new();
            mel(&mut s, &format!("polyCube -n c; select -r c.e[0]; polyDelEdge -cv {};", cv)).unwrap();
            let id = s.find("c").unwrap();
            assert_eq!(counts(&s, &id), counts_want);
        }
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.e[0]; polyDelEdge -cv true;").unwrap();
        let id = s.find("c").unwrap();
        assert_faces(&s, &id, &[
            &[(-0.5, -0.5, -0.5), (-0.5, 0.5, -0.5), (-0.5, 0.5, 0.5)],
            &[(-0.5, -0.5, -0.5), (-0.5, 0.5, -0.5), (0.5, -0.5, -0.5), (0.5, 0.5, -0.5)],
            &[(-0.5, -0.5, -0.5), (-0.5, 0.5, 0.5), (0.5, -0.5, -0.5), (0.5, 0.5, 0.5)],
            &[(-0.5, 0.5, -0.5), (-0.5, 0.5, 0.5), (0.5, 0.5, -0.5), (0.5, 0.5, 0.5)],
            &[(0.5, -0.5, -0.5), (0.5, 0.5, -0.5), (0.5, 0.5, 0.5)],
        ]);

        // every edge of a closed shell: Maya removes the whole shell
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.e[*]; polyDelEdge;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (0, 0, 0));

        // all four edges of the top face: the top joins the four sides, leaving the bottom outline
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c;").unwrap();
        assert_eq!(select_edges(&mut s, "c", |a, b| a.y > 0.49 && b.y > 0.49), 4);
        mel(&mut s, "polyDelEdge;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (4, 4, 2));

        // cylinder middle ring: three rows of quads drop to two rows of 6-gons (cv collapses them to quads)
        let mut s = Scene::new();
        mel(&mut s, "polyCylinder -n cy -sx 6 -sy 2 -h 2;").unwrap();
        assert_eq!(select_edges(&mut s, "cy", |a, b| a.y.abs() < 1e-6 && b.y.abs() < 1e-6), 6);
        mel(&mut s, "polyDelEdge;").unwrap();
        let id = s.find("cy").unwrap();
        assert_eq!(counts(&s, &id), (18, 24, 8));
        assert!(s.node(&id).unwrap().mesh().unwrap().mesh.f.iter().all(|f| f.len() == 6));

        let mut s = Scene::new();
        mel(&mut s, "polyCylinder -n cy -sx 6 -sy 2 -h 2;").unwrap();
        assert_eq!(select_edges(&mut s, "cy", |a, b| a.y.abs() < 1e-6 && b.y.abs() < 1e-6), 6);
        mel(&mut s, "polyDelEdge -cv true;").unwrap();
        let id = s.find("cy").unwrap();
        assert_eq!(counts(&s, &id), (12, 18, 8));
        let mut lens: Vec<usize> = s.node(&id).unwrap().mesh().unwrap().mesh.f.iter().map(|f| f.len()).collect();
        lens.sort_unstable();
        assert_eq!(lens, vec![4, 4, 4, 4, 4, 4, 6, 6]);
    }

    /// Maya 2020 reference for polyDelVertex / delete on vertices: only winged verts go, and a
    /// vertex whose removal would leave a 2-vertex face is skipped.
    #[test]
    fn delete_vertex_face_size_guard_matches_maya() {
        // quad: all four corners are winged, but Maya only turns it into one triangle
        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 1 -sy 1 -w 2 -h 2; select -r p.vtx[*]; delete;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (3, 3, 1));
        assert_faces(&s, &id, &[&[(-1.0, 0.0, -1.0), (1.0, 0.0, -1.0), (1.0, 0.0, 1.0)]]);

        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 1 -sy 1 -w 2 -h 2; select -r p.vtx[0:1]; polyDelVertex;").unwrap();
        assert_eq!(counts(&s, &s.find("p").unwrap()), (3, 3, 1), "two corners of one quad still give a triangle");

        // triangle corners are winged, but no corner can leave 3 vertices
        let mut s = Scene::new();
        mel(&mut s, "polyCreateFacet -n t -p -1 0 -1 -p 1 0 -1 -p 0 0 1;").unwrap();
        let id = s.find("t").unwrap();
        let before = faces_world(&s, &id);
        mel(&mut s, "select -r t.vtx[*]; polyDelVertex;").unwrap();
        assert_eq!(counts(&s, &id), (3, 3, 1));
        assert_eq!(faces_world(&s, &id), before);

        // 2x2 plane with every vertex selected: each quad loses its first corner, leaving four triangles
        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 2 -sy 2 -w 4 -h 4; select -r p.vtx[*]; delete;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (5, 8, 4));
        assert!(s.node(&id).unwrap().mesh().unwrap().mesh.f.iter().all(|f| f.len() == 3));

        // deleting a corner leaves the adjacent border midpoint (valence 3) alone
        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 2 -sy 2 -w 4 -h 4;").unwrap();
        assert_eq!(select_verts(&mut s, "p", |p| {
            ((p.x + 2.0).abs() < 1e-6 && (p.z + 2.0).abs() < 1e-6) || (p.x.abs() < 1e-6 && (p.z + 2.0).abs() < 1e-6)
        }), 2);
        mel(&mut s, "polyDelVertex;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (8, 11, 4));
        assert_faces(&s, &id, &[
            &[(-2.0, 0.0, 0.0), (-2.0, 0.0, 2.0), (0.0, 0.0, 0.0), (0.0, 0.0, 2.0)],
            &[(0.0, 0.0, 0.0), (0.0, 0.0, 2.0), (2.0, 0.0, 0.0), (2.0, 0.0, 2.0)],
            &[(-2.0, 0.0, 0.0), (0.0, 0.0, -2.0), (0.0, 0.0, 0.0)],
            &[(0.0, 0.0, -2.0), (0.0, 0.0, 0.0), (2.0, 0.0, -2.0), (2.0, 0.0, 0.0)],
        ]);
    }

    /// `delete;` and `polyDel*` dispatch to the same component deletes; vertex mode never drops
    /// faces (issue #92: Delete Vertex used to wipe the faces around the vertex).
    #[test]
    fn delete_command_keeps_faces_and_matches_poly_del() {
        // vertex mode: deleting a non-winged cube corner leaves the cube intact
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.vtx[0]; delete;").unwrap();
        let id = s.find("c").unwrap();
        assert_eq!(counts(&s, &id), (8, 12, 6));

        // edge mode: Delete dissolves the edges and leaves winged vertices; polyDelEdge -cv removes them
        let mut s = Scene::new();
        plane2x2(&mut s);
        select_edges(&mut s, "p", |a, b| inner(a, b) && a.x.abs() < 1e-6 && b.x.abs() < 1e-6);
        mel(&mut s, "delete;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (9, 10, 2));

        // face mode: Delete removes only the face
        let mut s = Scene::new();
        mel(&mut s, "polyPlane -n p -sx 2 -sy 2 -w 4 -h 4; select -r p.f[0]; delete;").unwrap();
        let id = s.find("p").unwrap();
        assert_eq!(counts(&s, &id), (8, 10, 3));

        // polyDelEdge only looks at edges, polyDelVertex only at vertices
        let mut s = Scene::new();
        mel(&mut s, "polyCube -n c; select -r c.vtx[0]; polyDelVertex;").unwrap();
        assert_eq!(counts(&s, &s.find("c").unwrap()), (8, 12, 6));
    }
}
