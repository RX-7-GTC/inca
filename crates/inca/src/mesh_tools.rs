//! Interactive Mesh Tools: Insert Edge Loop, Multi-Cut, Target Weld,
//! Sculpt brushes, Quad Draw and Make Live.

use crate::app::{IncaApp, Tool};
use crate::viewport::{self, CamView};
use egui::{vec2, Align2, Color32, FontId, Pos2, Rect, Stroke};
use glam::{DMat4, DQuat, DVec3};
use inca_core::mesh::{edge_ring, edge_ring_faces, PolyMesh, SplitPoint, Topo};
use inca_core::params::Params;
use inca_core::scene::{NodeRef, Scene, SelMode};
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;

/// Sculpt brushes, as the JS Tool Settings list them.
pub const BRUSHES: &[&str] = &["sculpt", "smooth", "relax", "grab", "pinch", "flatten", "inflate"];

fn default_cut_snap_step() -> u32 {
    10
}

fn default_cut_smoothing_angle() -> f64 {
    180.0
}

fn default_cut_subdivisions() -> u32 {
    1
}

fn default_cut_extract_offset() -> [f64; 3] {
    [0.5, 0.5, 0.5]
}

fn default_cut_edge_flow_value() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_live_wire_color() -> [f32; 3] {
    [0.0, 0.0, 0.0]
}

fn default_live_mesh_color() -> [f32; 3] {
    [0.0, 0.33, 1.0]
}

fn default_live_mesh_alpha() -> f64 {
    0.75
}

/// Maya Color Settings defaults from mtk_initToolOptions.mel.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CutColors {
    pub line: [f32; 3],
    pub edge: [f32; 3],
    pub vertex: [f32; 3],
    pub face: [f32; 3],
}

impl Default for CutColors {
    fn default() -> Self {
        CutColors {
            line: [1.0, 0.5, 0.0],
            edge: [0.0, 0.0, 1.0],
            vertex: [1.0, 1.0, 0.0],
            face: [1.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeshToolOpts {
    pub edge_loops: u32,
    /// Maya's Multi-Cut "Snap Step %" (default 10 in Maya 2020's mtk_initToolOptions.mel).
    #[serde(default = "default_cut_snap_step")]
    pub cut_snap_step: u32,
    /// Cut / Insert Edge Loop Tool: Smoothing Angle (default 180, 0 = hard).
    #[serde(default = "default_cut_smoothing_angle")]
    pub cut_smoothing_angle: f64,
    /// Cut / Insert Edge Loop Tool: Subdivisions along each new edge (default 1).
    #[serde(default = "default_cut_subdivisions")]
    pub cut_subdivisions: u32,
    /// Cut / Insert Edge Loop Tool: Edge Flow checkbox.
    #[serde(default)]
    pub cut_edge_flow: bool,
    /// Cut / Insert Edge Loop Tool: Adjust Edge Flow weight (default 1.0).
    #[serde(default = "default_cut_edge_flow_value")]
    pub cut_edge_flow_value: f64,
    #[serde(default)]
    pub cut_ignore_backfaces: bool,
    #[serde(default)]
    pub cut_delete_faces: bool,
    #[serde(default)]
    pub cut_extract_faces: bool,
    #[serde(default = "default_cut_extract_offset")]
    pub cut_extract_offset: [f64; 3],
    #[serde(default = "default_true")]
    pub live_wire_overlay: bool,
    #[serde(default = "default_live_wire_color")]
    pub live_wire_color: [f32; 3],
    #[serde(default = "default_true")]
    pub live_mesh_color_on: bool,
    #[serde(default = "default_live_mesh_color")]
    pub live_mesh_color: [f32; 3],
    #[serde(default = "default_true")]
    pub live_mesh_alpha_on: bool,
    #[serde(default = "default_live_mesh_alpha")]
    pub live_mesh_alpha: f64,
    #[serde(default)]
    pub live_surface_offset_on: bool,
    #[serde(default)]
    pub live_surface_offset: f64,
    #[serde(default)]
    pub live_snap_backfaces: bool,
    #[serde(default)]
    pub cut_colors: CutColors,
    pub brush: usize,
    pub size: f64,
    pub strength: f64,
    pub mirror: bool,
}

impl Default for MeshToolOpts {
    fn default() -> Self {
        MeshToolOpts {
            edge_loops: 1,
            cut_snap_step: default_cut_snap_step(),
            cut_smoothing_angle: default_cut_smoothing_angle(),
            cut_subdivisions: default_cut_subdivisions(),
            cut_edge_flow: false,
            cut_edge_flow_value: default_cut_edge_flow_value(),
            cut_ignore_backfaces: false,
            cut_delete_faces: false,
            cut_extract_faces: false,
            cut_extract_offset: default_cut_extract_offset(),
            live_wire_overlay: true,
            live_wire_color: default_live_wire_color(),
            live_mesh_color_on: true,
            live_mesh_color: default_live_mesh_color(),
            live_mesh_alpha_on: true,
            live_mesh_alpha: default_live_mesh_alpha(),
            live_surface_offset_on: false,
            live_surface_offset: 0.0,
            live_snap_backfaces: false,
            cut_colors: CutColors::default(),
            brush: 0,
            size: 1.0,
            strength: 0.3,
            mirror: false,
        }
    }
}

fn cut_color(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0].clamp(0.0, 1.0) * 255.0).round() as u8, (c[1].clamp(0.0, 1.0) * 255.0).round() as u8, (c[2].clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// A Multi-Cut point: a vertex, or a parameter along an edge (with its world position for drawing).
#[derive(Clone, Debug)]
pub struct CutPt {
    vertex: Option<u32>,
    edge: Option<(u32, u32, f64)>,
    /// A point inside a face: face index and object-space position.
    face: Option<(usize, DVec3)>,
    /// Nearest face vertex for a face point (the start of its preview edge).
    anchor: Option<u32>,
    w: DVec3,
}

pub struct SculptStroke {
    id: String,
    /// the mesh before the stroke (shared until the first dab copies the live one)
    orig: Arc<PolyMesh>,
    touched: HashSet<u32>,
    brush: usize,
    sign: f64,
    grab: Option<(DVec3, Vec<(u32, f64)>)>,
}

#[derive(Clone)]
struct CutDrag {
    vp: usize,
    id: String,
    a: u32,
    b: u32,
    t: f64,
    start: Pos2,
}

/// A slice plane draft defined by a screen-space line in one view. Both Shift+LMB drag and
/// MMB drag leave the line editable; drag either end or the body, then Enter/RMB commits it.
#[derive(Clone, Copy)]
struct SliceDraft {
    vp: usize,
    start: Pos2,
    cur: Pos2,
    cam: CamView,
    rect: Rect,
    /// Button that is still dragging the line out: 0 = LMB (Shift drag), 1 = MMB.
    creating: Option<u8>,
    /// MMB drag quick-slices as soon as the button is released instead of staying editable.
    quick: bool,
    /// 0 = start end, 1 = far end, 2 = whole line.
    grab: Option<u8>,
    grab_mmb: bool,
    grab_cursor: Pos2,
    grab_start: Pos2,
    grab_cur: Pos2,
}

#[derive(Default)]
pub struct MeshToolState {
    pub cut: Vec<CutPt>,
    pub cut_obj: Option<String>,
    /// Viewport the cut points were placed in; its camera expands the cut across edges.
    pub cut_vp: Option<usize>,
    /// Camera at the last placed point, so committing after orbiting keeps the cut path stable.
    pub cut_cam: Option<CamView>,
    /// Camera when each cut point was placed; a segment uses the camera of its second point.
    pub cut_cams: Vec<CamView>,
    /// Point being slid along an edge before the LMB is released.
    cut_drag: Option<CutDrag>,
    /// Placed point under the cursor, and the one being dragged (viewport, index).
    pub hover_point: Option<usize>,
    pub move_drag: Option<(usize, usize)>,
    /// MMB midpoint cut sampled while the button is down: (viewport, mesh, point).
    mid_cut: Option<(usize, String, CutPt)>,
    /// Multi-Cut Slice Tool plane preview / drag.
    slice: Option<SliceDraft>,
    /// First MMB click of a two-click slice line: (viewport, screen point).
    slice_click: Option<(usize, Pos2)>,
    /// Pointer is over (or dragging) a slice line end/body: show the move-point cursor.
    pub slice_move_cursor: bool,
    /// Insert Edge Loop drag: mesh, history index, screen ends of the clicked edge
    loop_drag: Option<(String, usize, Pos2, Pos2)>,
    /// the ring of edges (world ends) the dragged loop slides along, and whether it closes
    loop_ring: Option<(Vec<(DVec3, DVec3)>, bool)>,
    /// Target Weld drag: mesh, source vertex
    weld: Option<(String, u32)>,
    sculpt: Option<SculptStroke>,
    /// Quad Draw dots (world) and the mesh faces go into
    pub dots: Vec<DVec3>,
    pub quad_target: Option<String>,
    quad_drag: Option<QuadPick>,
}

impl MeshToolState {
    /// Drop a Multi-Cut session: placed points, the mesh they belong to, and any live drags.
    pub fn clear_cut(&mut self) {
        self.cut.clear();
        self.cut_obj = None;
        self.cut_vp = None;
        self.cut_cam = None;
        self.cut_cams.clear();
        self.mid_cut = None;
        self.slice = None;
        self.slice_click = None;
        self.slice_move_cursor = false;
        self.cut_drag = None;
        self.hover_point = None;
        self.move_drag = None;
    }

    /// True while a Multi-Cut point list or slice plane preview is active (RMB commits it).
    pub fn has_cut_session(&self) -> bool {
        !self.cut.is_empty() || self.slice.is_some() || self.slice_click.is_some()
    }

    pub fn slice_active(&self) -> bool {
        self.slice.is_some() || self.slice_click.is_some()
    }
}

pub fn is_mesh_tool(t: Tool) -> bool {
    matches!(t, Tool::EdgeLoop | Tool::MultiCut | Tool::TargetWeld | Tool::Sculpt | Tool::QuadDraw)
}

fn meshes(app: &IncaApp) -> Vec<String> {
    // hilite now includes curves (component mode), but these tools only edit meshes
    let hil: Vec<String> = app.s.hilite().into_iter().filter(|i| app.s.node(i).is_some_and(|n| n.mesh().is_some())).collect();
    if !hil.is_empty() {
        return hil;
    }
    let sel: Vec<String> = app.s.sel.iter().filter(|i| app.s.node(i).is_some_and(|n| n.mesh().is_some())).cloned().collect();
    if !sel.is_empty() {
        return sel;
    }
    app.s.all_dag(false).into_iter().filter(|i| app.s.is_visible(i) && app.s.node(i).is_some_and(|n| n.mesh().is_some())).collect()
}

fn world_verts(app: &IncaApp, id: &str) -> Vec<DVec3> {
    world_verts_of(&app.s, id)
}

fn world_verts_of(s: &Scene, id: &str) -> Vec<DVec3> {
    let wm = s.world_matrix(id);
    s.node(id).and_then(|n| n.mesh()).map(|m| m.mesh.v.iter().map(|p| wm.transform_point3(*p)).collect()).unwrap_or_default()
}

struct EdgeHit {
    id: String,
    a: u32,
    b: u32,
    t: f64,
    w: Vec<DVec3>,
    d: f32,
}

/// Nearest visible edge within 8 px; `t` runs from `a` to `b`.
fn pick_edge(app: &mut IncaApp, idx: usize, cv: &CamView, rect: Rect, p: Pos2, objs: &[String]) -> Option<EdgeHit> {
    let pick = viewport::MeshPick::new(&app.s, &app.vps[idx], &mut app.mesh_cache);
    let mut best: Option<EdgeHit> = None;
    for id in objs {
        let w = world_verts_of(&app.s, id);
        let scr: Vec<Option<Pos2>> = w.iter().map(|q| cv.project(*q, rect)).collect();
        let Some(topo) = app.mesh_cache.topo(&app.s, id) else { continue };
        for &(a, b) in &topo.edges {
            let (Some(sa), Some(sb)) = (scr[a as usize], scr[b as usize]) else { continue };
            let ab = sb - sa;
            let t = ((p - sa).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
            let d = (sa + ab * t).distance(p);
            if d < 8.0 && best.as_ref().is_none_or(|x| d < x.d) && pick.edge(&app.s, cv, id, a, b, t as f64, &mut app.mesh_cache) {
                best = Some(EdgeHit { id: id.clone(), a, b, t: t as f64, w: w.clone(), d });
            }
        }
    }
    best
}

/// A point inside a face, with the face's nearest vertex in screen space.
struct FaceHit {
    id: String,
    face: usize,
    local: DVec3,
    w: DVec3,
    anchor: u32,
}

fn pick_face(app: &IncaApp, idx: usize, cv: &CamView, rect: Rect, p: Pos2, objs: &[String]) -> Option<FaceHit> {
    let ray = cv.ray(p, rect);
    let mut best: Option<(f64, FaceHit)> = None;
    for id in objs {
        let Some(pm) = app.s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { continue };
        let wm = app.s.world_matrix(id);
        let lr = ray.transformed(&wm.inverse());
        let Some((t, fi)) = pm.raycast(&lr, app.vps[idx].backface) else { continue };
        let local = lr.at(t);
        let w = wm.transform_point3(local);
        let d = (w - ray.origin).length();
        let mut anchor = None;
        let mut best_px = f32::MAX;
        for &v in &pm.f[fi] {
            if let Some(q) = cv.project(wm.transform_point3(pm.v[v as usize]), rect) {
                let px = q.distance(p);
                if px < best_px {
                    best_px = px;
                    anchor = Some(v);
                }
            }
        }
        let Some(anchor) = anchor else { continue };
        if best.as_ref().is_none_or(|b| d < b.0) {
            best = Some((d, FaceHit { id: id.clone(), face: fi, local, w, anchor }));
        }
    }
    best.map(|b| b.1)
}

/// Nearest visible vertex within `r` px: (mesh, index, world position, distance).
fn pick_vertex(app: &mut IncaApp, idx: usize, cv: &CamView, rect: Rect, p: Pos2, objs: &[String], r: f32) -> Option<(String, u32, DVec3, f32)> {
    let pick = viewport::MeshPick::new(&app.s, &app.vps[idx], &mut app.mesh_cache);
    let mut best: Option<(String, u32, DVec3, f32)> = None;
    for id in objs {
        for (i, w) in world_verts_of(&app.s, id).into_iter().enumerate() {
            if let Some(s) = cv.project(w, rect) {
                let d = s.distance(p);
                if d < r && best.as_ref().is_none_or(|b| d < b.3) && pick.vertex(&app.s, cv, id, i as u32, &mut app.mesh_cache) {
                    best = Some((id.clone(), i as u32, w, d));
                }
            }
        }
    }
    best
}

/// Ray hit on meshes: (mesh, world point, world face normal).
fn hit_mesh(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2, objs: &[String]) -> Option<(String, DVec3, DVec3)> {
    hit_mesh_on(app, cv, rect, p, objs, false)
}

/// `hit_mesh`, optionally against the surface that is drawn: with Smooth Mesh Preview on that is
/// the subdivided mesh the viewport caches, not the cage.
fn hit_mesh_on(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2, objs: &[String], displayed: bool) -> Option<(String, DVec3, DVec3)> {
    let ray = cv.ray(p, rect);
    let mut best: Option<(f64, String, DVec3, DVec3)> = None;
    for id in objs {
        let Some(m) = app.s.node(id).and_then(|n| n.mesh()) else { continue };
        let pm = match app.smooth_cache.get(id) {
            Some((_, smooth)) if displayed && m.smooth_level > 0 => smooth,
            _ => &m.mesh,
        };
        let wm = app.s.world_matrix(id);
        let lr = ray.transformed(&wm.inverse());
        if let Some((t, f)) = pm.raycast(&lr, false) {
            let w = wm.transform_point3(lr.at(t));
            let d = (w - ray.origin).length();
            if best.as_ref().is_none_or(|b| d < b.0) {
                let n = wm.inverse().transpose().transform_vector3(pm.face_normal(f)).normalize_or_zero();
                best = Some((d, id.clone(), w, n));
            }
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

fn line(p: &egui::Painter, cv: &CamView, rect: Rect, pts: &[DVec3], closed: bool, c: Color32) {
    let mut s: Vec<Pos2> = pts.iter().filter_map(|q| cv.project(*q, rect)).collect();
    if closed && s.len() > 2 {
        s.push(s[0]);
    }
    p.add(egui::Shape::line(s, Stroke::new(1.5, c)));
}

fn dot(p: &egui::Painter, cv: &CamView, rect: Rect, w: DVec3, size: f32, c: Color32) {
    if let Some(q) = cv.project(w, rect) {
        p.rect_filled(Rect::from_center_size(q, vec2(size, size)), 1.0, c);
    }
}

/// Maya's Multi-Cut snap marks: small black squares.
fn snap_mark(p: &egui::Painter, cv: &CamView, rect: Rect, w: DVec3, size: f32) {
    if let Some(q) = cv.project(w, rect) {
        p.rect_filled(Rect::from_center_size(q, vec2(size, size)), 0.0, Color32::BLACK);
    }
}

/// Black preview marks at Subdivisions along each newly inserted cut / loop edge.
fn subdivision_marks(p: &egui::Painter, cv: &CamView, rect: Rect, pts: &[DVec3], free: &[bool], closed: bool, parts: u32) {
    if parts <= 1 || pts.len() < 2 {
        return;
    }
    let segs = if closed { pts.len() } else { pts.len() - 1 };
    for i in 0..segs {
        let j = (i + 1) % pts.len();
        if free.get(i).copied().unwrap_or(false) || free.get(j).copied().unwrap_or(false) {
            continue;
        }
        let (a, b) = (pts[i], pts[j]);
        for k in 1..parts {
            snap_mark(p, cv, rect, a.lerp(b, k as f64 / parts as f64), 4.0);
        }
    }
}

const GREEN: Color32 = Color32::from_rgb(92, 255, 92);
const YELLOW: Color32 = Color32::from_rgb(255, 225, 74);
const BLUE: Color32 = Color32::from_rgb(63, 169, 255);
const RED: Color32 = Color32::from_rgb(255, 64, 64);

/// Viewport input for the active mesh tool.
pub fn interact(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, painter: &egui::Painter) {
    let rect = app.vps[idx].rect;
    match app.tool {
        Tool::EdgeLoop => edge_loop(app, idx, resp, cv, rect, painter),
        Tool::MultiCut => multi_cut(app, idx, resp, cv, rect, painter),
        Tool::TargetWeld => target_weld(app, idx, resp, cv, rect, painter),
        Tool::Sculpt => sculpt(app, resp, cv, rect, painter),
        Tool::QuadDraw => quad_draw(app, resp, cv, rect, painter),
        _ => {}
    }
}

// ---------------------------------------------------------------- insert edge loop

fn loop_ts(n: u32, t: f64) -> Vec<f64> {
    if n <= 1 {
        vec![t]
    } else {
        (0..n).map(|i| (i + 1) as f64 / (n + 1) as f64).collect()
    }
}

/// The edge ring a loop through the hit edge crosses, as world-space edge ends in a consistent
/// direction (so one t lines up across the loop), and whether the ring closes.
fn ring_of(app: &IncaApp, h: &EdgeHit) -> (Vec<(DVec3, DVec3)>, bool) {
    let pm = &app.s.node(&h.id).unwrap().mesh().unwrap().mesh;
    let topo = pm.topo();
    let ring = edge_ring(pm, &topo, h.a, h.b);
    let closed = ring.len() > 2 && {
        let (f0, f1) = (ring[0], ring[ring.len() - 1]);
        let fa = topo.edge(f0.0, f0.1).map(|e| topo.edge_faces[e].clone()).unwrap_or_default();
        let fb = topo.edge(f1.0, f1.1).map(|e| topo.edge_faces[e].clone()).unwrap_or_default();
        fa.iter().any(|f| fb.contains(f))
    };
    (ring.iter().map(|&(a, b)| (h.w[a as usize], h.w[b as usize])).collect(), closed)
}

fn draw_loops(painter: &egui::Painter, cv: &CamView, rect: Rect, ring: &(Vec<(DVec3, DVec3)>, bool), ts: &[f64], sub: u32) {
    for &t in ts {
        let pts: Vec<DVec3> = ring.0.iter().map(|(a, b)| a.lerp(*b, t)).collect();
        line(painter, cv, rect, &pts, ring.1, GREEN);
        subdivision_marks(painter, cv, rect, &pts, &[], ring.1, sub);
    }
}

fn edge_loop(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    let n = app.mesh_opts.edge_loops.max(1);
    if let Some((id, hi, sa, sb)) = app.mesh_tool.loop_drag.clone() {
        // drag slides a single new loop along the edge; the loop stays highlighted while it moves
        if n == 1 {
            if let Some(q) = resp.interact_pointer_pos() {
                let ab = sb - sa;
                let t = ((q - sa).dot(ab) / ab.length_sq().max(1.0)).clamp(0.01, 0.99) as f64;
                app.s.set_attr(&NodeRef::History(id.clone(), hi), "t", json!(t));
            }
        }
        if let Some(ring) = &app.mesh_tool.loop_ring {
            let t = app.s.history_node(&id, hi).and_then(|h| h.params.get("t").and_then(|v| v.as_f64())).unwrap_or(0.5);
            draw_loops(painter, cv, rect, ring, &loop_ts(n, t), app.mesh_opts.cut_subdivisions);
        }
        if resp.drag_stopped() || resp.clicked() || !resp.is_pointer_button_down_on() {
            let t = app.s.history_node(&id, hi).and_then(|h| h.params.get("t").and_then(|v| v.as_f64())).unwrap_or(0.5);
            let sma = app.mesh_opts.cut_smoothing_angle;
            let sub = app.mesh_opts.cut_subdivisions;
            let flow = app.mesh_opts.cut_edge_flow && n == 1;
            let eflow = app.mesh_opts.cut_edge_flow_value;
            app.echo(format!("polySplitRing -ch on -splitType 1 -weight {t:.4} -smoothingAngle {sma:.0} -subdivision {sub} -fixQuads 1 -insertWithEdgeFlow {} -adjustEdgeFlow {eflow:.4};", if flow { 1 } else { 0 }));
            app.mesh_tool.loop_drag = None;
            app.mesh_tool.loop_ring = None;
        }
        return;
    }
    let objs = meshes(app);
    let hover = resp.hover_pos().and_then(|p| pick_edge(app, idx, cv, rect, p, &objs));
    if let Some(h) = &hover {
        draw_loops(painter, cv, rect, &ring_of(app, h), &loop_ts(n, h.t), app.mesh_opts.cut_subdivisions);
    }
    let press = resp.drag_started_by(egui::PointerButton::Primary) || resp.clicked_by(egui::PointerButton::Primary);
    // the edge under the press, not where the drag has already moved to
    let at_press = resp.interact_pointer_pos().map(|p| if resp.drag_started() { p - resp.drag_delta() } else { p }).and_then(|p| pick_edge(app, idx, cv, rect, p, &objs));
    if let (true, Some(h)) = (press, at_press) {
        app.s.checkpoint("insert edge loop");
        app.mesh_tool.loop_ring = Some(ring_of(app, &h));
        if !app.s.comp_editing() && !app.s.sel.contains(&h.id) {
            app.select_names(std::slice::from_ref(&h.id), SelMode::Replace);
        }
        let sma = app.mesh_opts.cut_smoothing_angle;
        let sub = app.mesh_opts.cut_subdivisions;
        let flow = app.mesh_opts.cut_edge_flow && n == 1;
        let eflow = app.mesh_opts.cut_edge_flow_value;
        let mut p = Params::new();
        p.insert("edge".into(), json!([h.a, h.b]));
        p.insert("t".into(), json!(h.t.clamp(0.01, 0.99)));
        p.insert("multiple".into(), json!(n));
        p.insert("smoothingAngle".into(), json!(sma));
        p.insert("subdivision".into(), json!(sub));
        p.insert("insertWithEdgeFlow".into(), json!(flow));
        p.insert("adjustEdgeFlow".into(), json!(eflow));
        app.s.apply_op(&h.id, "polySplitRing", p, app.history_on);
        let hi = app.s.node(&h.id).and_then(|n| n.mesh()).map(|m| m.history.len().saturating_sub(1)).unwrap_or(0);
        let (sa, sb) = (cv.project(h.w[h.a as usize], rect), cv.project(h.w[h.b as usize], rect));
        if let (Some(sa), Some(sb), true) = (sa, sb, app.history_on) {
            app.mesh_tool.loop_drag = Some((h.id.clone(), hi, sa, sb));
        }
        if resp.clicked() || !app.history_on {
            app.echo(format!("polySplitRing -ch on -splitType 1 -weight {:.4} -smoothingAngle {:.0} -subdivision {sub} -fixQuads 1 -insertWithEdgeFlow {} -adjustEdgeFlow {eflow:.4};", h.t, sma, if flow { 1 } else { 0 }));
            app.mesh_tool.loop_drag = None;
            app.mesh_tool.loop_ring = None;
        }
    }
}

// ---------------------------------------------------------------- multi-cut

/// Interior snap positions for Maya's Snap Step % (e.g. 10% -> 0.1, 0.2, ... 0.9).
fn snap_fractions(step: u32) -> impl Iterator<Item = f64> {
    let step = step.clamp(1, 90);
    let last = (99 / step).max(1);
    (1..=last).map(move |k| k as f64 * step as f64 / 100.0)
}

/// Snap an edge parameter to the nearest Snap Step % increment, excluding the endpoints.
fn snap_fraction(t: f64, step: u32) -> f64 {
    let step = step.clamp(1, 90);
    let last = (99 / step).max(1) as i64;
    let k = ((t * 100.0 / step as f64).round() as i64).clamp(1, last);
    (k as f64 * step as f64 / 100.0).clamp(0.001, 0.999)
}

/// The edge-ring loop-cut path through the last cut point's edge at its parameter t: the
/// same line Insert Edge Loop would insert, used by Maya's Ctrl+Shift Multi-Cut guide.
struct CutLoop {
    id: String,
    edges: Vec<(u32, u32)>,
    /// World points where the loop cut crosses each ring edge, in ring order.
    pts: Vec<DVec3>,
    /// Face crossed between ring edge i and the next ring edge.
    seg_faces: Vec<Option<usize>>,
    /// Current point on the path as a fractional ring-edge index: an integer on an edge,
    /// fractional inside the face crossed between two ring edges.
    at: f64,
    /// World position of the current point (the face point itself when clicked inside a face).
    at_w: DVec3,
    t: f64,
    closed: bool,
}

struct LoopHit {
    id: String,
    pt: CutPt,
    /// Path position as a fractional ring-edge index (integer on an edge, fractional inside
    /// the face crossed between two ring edges).
    pos_idx: f64,
    /// Cursor-closest point on the path in screen space.
    pos: Pos2,
}

fn cut_loop(app: &mut IncaApp, last: &CutPt) -> Option<CutLoop> {
    let id = app.mesh_tool.cut_obj.clone()?;
    // The path comes from the most recent edge point. A face point placed while Ctrl+Shift is
    // held lies on that same path, so the guide keeps working through it.
    let (a, b, t_in) = if let Some(edge) = last.edge {
        edge
    } else {
        last.face?;
        app.mesh_tool.cut.iter().rev().find_map(|c| c.edge)?
    };
    let wm = app.s.world_matrix(&id);
    let w: Vec<DVec3> = app.s.node(&id)?.mesh()?.mesh.v.iter().map(|p| wm.transform_point3(*p)).collect();
    let topo = app.mesh_cache.topo(&app.s, &id)?;
    let ring = edge_ring_faces(&app.s.node(&id)?.mesh()?.mesh, &topo, a, b).0;
    let n = ring.len();
    if n < 2 {
        return None;
    }
    let closed = n > 2 && {
        let f0 = topo.edge(ring[0].0, ring[0].1).map(|e| topo.edge_faces[e].clone()).unwrap_or_default();
        let f1 = topo.edge(ring[n - 1].0, ring[n - 1].1).map(|e| topo.edge_faces[e].clone()).unwrap_or_default();
        f0.iter().any(|f| f1.contains(f))
    };
    let seed = ring.iter().position(|&e| e == (a, b)).or_else(|| ring.iter().position(|&e| e == (b, a)))?;
    let t = if ring[seed] == (a, b) { t_in } else { 1.0 - t_in };
    let pts: Vec<DVec3> = ring.iter().map(|&(ea, eb)| w[ea as usize].lerp(w[eb as usize], t)).collect();
    let seg_count = if closed { n } else { n - 1 };
    let mut seg_faces = Vec::with_capacity(seg_count);
    for i in 0..seg_count {
        let (a1, b1) = ring[i];
        let (a2, b2) = ring[(i + 1) % n];
        let face = match (topo.edge(a1, b1), topo.edge(a2, b2)) {
            (Some(e1), Some(e2)) => topo.edge_faces[e1].iter().copied().find(|f| topo.edge_faces[e2].contains(f)),
            _ => None,
        };
        seg_faces.push(face);
    }
    let (at, at_w) = if last.edge.is_some() {
        (seed as f64, pts[seed])
    } else {
        // Locate an interior face point on the straight spans crossing each face.
        let mut best: Option<(f64, f64)> = None;
        for i in 0..seg_count {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % n];
            let v = p1 - p0;
            let len2 = v.dot(v);
            let s = if len2 > 1e-18 { ((last.w - p0).dot(v) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = (last.w - (p0 + v * s)).length();
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, i as f64 + s));
            }
        }
        let (d, pos) = best?;
        let scale = pts.iter().map(|p| (*p - pts[0]).length()).fold(0.0f64, f64::max).max(1e-9);
        if d > scale * 1e-5 {
            return None;
        }
        (pos, last.w)
    };
    Some(CutLoop { id, edges: ring, pts, seg_faces, at, at_w, t, closed })
}

fn loop_hit(app: &mut IncaApp, cv: &CamView, rect: Rect, cursor: Pos2, lp: &CutLoop) -> Option<LoopHit> {
    let n = lp.pts.len();
    if lp.seg_faces.is_empty() {
        return None;
    }
    // Closest point on the projected loop-cut path (continuous across the crossed faces).
    let mut best: Option<(usize, f64, f32, Pos2, DVec3)> = None;
    for i in 0..lp.seg_faces.len() {
        let j = (i + 1) % n;
        let (Some(sa), Some(sb)) = (cv.project(lp.pts[i], rect), cv.project(lp.pts[j], rect)) else { continue };
        let ab = sb - sa;
        let len2 = ab.length_sq();
        let s = if len2 < 1e-6 { 0.0 } else { (((cursor - sa).dot(ab)) / len2).clamp(0.0, 1.0) as f64 };
        let q = sa + ab * s as f32;
        let d = q.distance(cursor);
        if best.is_none_or(|b| d < b.2) {
            best = Some((i, s, d, q, lp.pts[i].lerp(lp.pts[j], s)));
        }
    }
    let (seg, s, dist, q, world) = best?;
    if dist > 30.0 {
        return None;
    }
    // Near a ring edge crossing, place the point on that edge at the loop parameter.
    let mut edge_best: Option<(usize, f32, Pos2)> = None;
    for (k, &p) in lp.pts.iter().enumerate() {
        let Some(sp) = cv.project(p, rect) else { continue };
        let d = sp.distance(cursor);
        if edge_best.is_none_or(|b| d < b.1) {
            edge_best = Some((k, d, sp));
        }
    }
    if let Some((k, d, sp)) = edge_best {
        let at_start = k == seg && s <= 0.15;
        let at_end = k == (seg + 1) % n && s >= 0.85;
        if d <= 10.0 || at_start || at_end {
            let (ea, eb) = lp.edges[k];
            let pos_idx = if k == 0 && seg == n - 1 && lp.closed { n as f64 } else { k as f64 };
            return Some(LoopHit {
                id: lp.id.clone(),
                pt: CutPt { vertex: None, edge: Some((ea, eb, lp.t)), w: lp.pts[k], face: None, anchor: None },
                pos_idx,
                pos: sp,
            });
        }
    }
    // Otherwise the target is inside the face crossed by this path segment.
    let face = lp.seg_faces[seg]?;
    let wm = app.s.world_matrix(&lp.id);
    let local = wm.inverse().transform_point3(world);
    let anchor = {
        let pm = &app.s.node(&lp.id)?.mesh()?.mesh;
        let mut best = None;
        let mut best_d = f32::MAX;
        for &v in &pm.f[face] {
            if let Some(sp) = cv.project(wm.transform_point3(pm.v[v as usize]), rect) {
                let d = sp.distance(cursor);
                if d < best_d {
                    best_d = d;
                    best = Some(v);
                }
            }
        }
        best
    };
    Some(LoopHit {
        id: lp.id.clone(),
        pt: CutPt { vertex: None, edge: None, face: Some((face, local)), anchor, w: world },
        pos_idx: seg as f64 + s,
        pos: q,
    })
}

/// World polyline from the last cut point to a loop-path target, for the green preview.
fn loop_arc(lp: &CutLoop, hit: &LoopHit) -> Vec<DVec3> {
    let n = lp.pts.len();
    let nf = n as f64;
    let mut out = vec![lp.at_w];
    let mut delta = hit.pos_idx - lp.at;
    if lp.closed {
        if delta > nf / 2.0 {
            delta -= nf;
        } else if delta < -nf / 2.0 {
            delta += nf;
        }
    }
    let target = lp.at + delta;
    if delta > 0.0 {
        let last_int = target.floor() as i64;
        let mut k = lp.at.floor() as i64 + 1;
        while k <= last_int {
            out.push(lp.pts[k.rem_euclid(n as i64) as usize]);
            k += 1;
        }
    } else if delta < 0.0 {
        let first_int = target.ceil() as i64;
        let mut k = lp.at.ceil() as i64 - 1;
        while k >= first_int {
            out.push(lp.pts[k.rem_euclid(n as i64) as usize]);
            k -= 1;
        }
    }
    if out.last().is_none_or(|p| p.distance(hit.pt.w) > 1e-7) {
        out.push(hit.pt.w);
    }
    out
}

/// The cut point under `p`. Shift snaps the edge position to Snap Step % increments. `mid` (the
/// middle mouse button, as in Maya) puts the point exactly halfway along the edge under the
/// cursor, even next to one of its vertices.
fn cut_pick(app: &mut IncaApp, idx: usize, cv: &CamView, rect: Rect, p: Pos2, shift: bool, mid: bool) -> Option<(String, CutPt)> {
    let objs = match &app.mesh_tool.cut_obj {
        Some(o) => vec![o.clone()],
        None => meshes(app),
    };
    if mid {
        if let Some(e) = pick_edge(app, idx, cv, rect, p, &objs) {
            return Some((e.id, CutPt { vertex: None, edge: Some((e.a, e.b, 0.5)), w: e.w[e.a as usize].lerp(e.w[e.b as usize], 0.5) , face: None, anchor: None }));
        }
    }
    let r = if app.snap_point { 40.0 } else { 8.0 };
    // the cut's own points snap like vertices (click the first one again to close a loop)
    let own = app.mesh_tool.cut.iter().filter(|c| c.vertex.is_none()).filter_map(|c| cv.project(c.w, rect).map(|s| (c.clone(), s.distance(p)))).filter(|x| x.1 < r).min_by(|a, b| a.1.total_cmp(&b.1));
    let v = pick_vertex(app, idx, cv, rect, p, &objs, r);
    if let Some((c, d)) = own {
        if v.as_ref().is_none_or(|v| d <= v.3) {
            return Some((app.mesh_tool.cut_obj.clone()?, c));
        }
    }
    if let Some((id, i, w, _)) = v {
        return Some((id, CutPt { vertex: Some(i), edge: None, w , face: None, anchor: None }));
    }
    if let Some(e) = pick_edge(app, idx, cv, rect, p, &objs) {
        let mut t = e.t;
        if shift {
            t = snap_fraction(t, app.mesh_opts.cut_snap_step);
        }
        let t = t.clamp(0.001, 0.999);
        return Some((e.id, CutPt { vertex: None, edge: Some((e.a, e.b, t)), w: e.w[e.a as usize].lerp(e.w[e.b as usize], t) , face: None, anchor: None }));
    }
    // Middle-click is edge-only; a normal click can start on a face.
    if !mid {
        if let Some(f) = pick_face(app, idx, cv, rect, p, &objs) {
            return Some((f.id, CutPt { vertex: None, edge: None, face: Some((f.face, f.local)), anchor: Some(f.anchor), w: f.w }));
        }
    }
    None
}

/// Nearest placed cut point after the first, for repositioning.
fn nearest_cut_point(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<usize> {
    app.mesh_tool
        .cut
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(i, c)| cv.project(c.w, rect).map(|q| (i, q.distance(p))))
        .filter(|&(_, d)| d < 9.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Pick where a repositioned cut point should go: vertex, edge, or face (face points keep their
/// nearest vertex as the preview anchor).
fn cut_target(app: &mut IncaApp, idx: usize, cv: &CamView, rect: Rect, p: Pos2, shift: bool) -> Option<(String, CutPt)> {
    let objs = match &app.mesh_tool.cut_obj {
        Some(o) => vec![o.clone()],
        None => meshes(app),
    };
    let r = if app.snap_point { 40.0 } else { 8.0 };
    if let Some((id, i, w, _)) = pick_vertex(app, idx, cv, rect, p, &objs, r) {
        return Some((id, CutPt { vertex: Some(i), edge: None, w, face: None, anchor: None }));
    }
    if let Some(e) = pick_edge(app, idx, cv, rect, p, &objs) {
        let mut t = e.t;
        if shift {
            t = snap_fraction(t, app.mesh_opts.cut_snap_step);
        }
        let t = t.clamp(0.001, 0.999);
        return Some((e.id, CutPt { vertex: None, edge: Some((e.a, e.b, t)), w: e.w[e.a as usize].lerp(e.w[e.b as usize], t), face: None, anchor: None }));
    }
    if let Some(f) = pick_face(app, idx, cv, rect, p, &objs) {
        return Some((f.id, CutPt { vertex: None, edge: None, face: Some((f.face, f.local)), anchor: Some(f.anchor), w: f.w }));
    }
    None
}

fn split_point(c: &CutPt) -> Option<SplitPoint> {
    if let Some(v) = c.vertex {
        Some(SplitPoint::Vertex(v))
    } else if let Some((fi, p)) = c.face {
        Some(SplitPoint::Face(fi, p))
    } else {
        c.edge.map(|(a, b, t)| SplitPoint::Edge(a, b, t))
    }
}

/// Parameters along two 2D segments where they cross; the caller checks both ranges.
fn segment_cross(a: Pos2, b: Pos2, c: Pos2, d: Pos2) -> Option<(f32, f32)> {
    let r = b - a;
    let s = d - c;
    let den = r.x * s.y - r.y * s.x;
    if den.abs() < 1e-6 {
        return None;
    }
    let q = c - a;
    let t = (q.x * s.y - q.y * s.x) / den;
    let u = (q.x * r.y - q.y * r.x) / den;
    (t.is_finite() && u.is_finite()).then_some((t, u))
}

/// Parameter along the 3D segment `a -> b` closest to the camera ray.
fn ray_edge_t(origin: DVec3, dir: DVec3, a: DVec3, b: DVec3) -> f64 {
    let u = dir.normalize_or_zero();
    let v = b - a;
    let w0 = origin - a;
    let (aa, bb, cc) = (u.dot(u), u.dot(v), v.dot(v));
    let (dd, ee) = (u.dot(w0), v.dot(w0));
    let den = aa * cc - bb * bb;
    if den.abs() < 1e-12 {
        0.5
    } else {
        ((aa * ee - bb * dd) / den).clamp(0.0, 1.0)
    }
}

fn push_cut(out: &mut Vec<SplitPoint>, p: SplitPoint) {
    let same = out.last().is_some_and(|last| match (last, &p) {
        (SplitPoint::Vertex(a), SplitPoint::Vertex(b)) => a == b,
        (SplitPoint::Edge(a, b, t), SplitPoint::Edge(c, d, u)) => (*a).min(*b) == (*c).min(*d) && (*a).max(*b) == (*c).max(*d) && (*t - *u).abs() < 1e-4,
        _ => false,
    });
    if !same {
        out.push(p);
    }
}

/// Is `q` inside the projected polygon of face `f`?
fn face_contains_2d(cv: &CamView, rect: Rect, wm: DMat4, pm: &PolyMesh, f: usize, q: Pos2) -> bool {
    let pts: Vec<Pos2> = pm.f[f].iter().filter_map(|&v| cv.project(wm.transform_point3(pm.v[v as usize]), rect)).collect();
    if pts.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (pi, pj) = (pts[i], pts[j]);
        if (pi.y > q.y) != (pj.y > q.y) && q.x < (pj.x - pi.x) * (q.y - pi.y) / (pj.y - pi.y) + pi.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// How much face `f` points at the camera; larger is more front-facing.
fn face_front(cv: &CamView, wm: DMat4, pm: &PolyMesh, f: usize) -> f64 {
    let n = wm.inverse().transpose().transform_vector3(pm.face_normal(f)).normalize_or_zero();
    let c = wm.transform_point3(pm.face_center(f));
    let view = if cv.ortho { -cv.fwd } else { (cv.eye - c).normalize_or_zero() };
    n.dot(view)
}

/// The face the cut enters from a start vertex/edge, using the first bit of the screen line.
fn cut_start_face(pm: &PolyMesh, topo: &Topo, wm: DMat4, cv: &CamView, rect: Rect, start: &CutPt, q0: Pos2, q1: Pos2) -> Option<usize> {
    let sample = q0 + (q1 - q0) * 0.01;
    let mut cands: Vec<usize> = match (start.vertex, start.edge) {
        (Some(v), _) => topo.vert_faces.get(v as usize).cloned().unwrap_or_default(),
        (_, Some((a, b, _))) => topo.edge(a, b).map(|e| topo.edge_faces[e].clone()).unwrap_or_default(),
        _ => return None,
    };
    cands.retain(|&f| f < pm.f.len() && face_contains_2d(cv, rect, wm, pm, f, sample));
    if cands.is_empty() {
        return None;
    }
    cands.sort_by(|&a, &b| face_front(cv, wm, pm, b).total_cmp(&face_front(cv, wm, pm, a)));
    cands.first().copied()
}

/// Walk the connected faces under the screen line and return the intermediate edge points. This
/// follows shared edges, so the cut stays on the surface instead of splitting back faces that
/// merely project across the front.
fn surface_mids(pm: &PolyMesh, topo: &Topo, wm: DMat4, cv: &CamView, rect: Rect, start: &CutPt, end: &CutPt) -> Option<Vec<SplitPoint>> {
    let q0 = cv.project(start.w, rect)?;
    let q1 = cv.project(end.w, rect)?;
    let dir = q1 - q0;
    if dir.length() < 1.0 {
        return Some(vec![]);
    }
    let end_face = end.face.map(|(f, _)| f);
    let mut f = match start.face {
        Some((fi, _)) if fi < pm.f.len() => fi,
        _ => cut_start_face(pm, topo, wm, cv, rect, start, q0, q1)?,
    };
    if Some(f) == end_face {
        return Some(vec![]);
    }
    let end_edge = end.edge.map(|(a, b, _)| (a.min(b), a.max(b)));
    let end_vertex = end.vertex;
    let mut mids = vec![];
    let mut entry = 0.0f32;
    for _ in 0..128 {
        let face = &pm.f[f];
        let mut best: Option<(f32, u32, u32)> = None;
        for i in 0..face.len() {
            let (a, b) = (face[i], face[(i + 1) % face.len()]);
            let (Some(sa), Some(sb)) = (
                cv.project(wm.transform_point3(pm.v[a as usize]), rect),
                cv.project(wm.transform_point3(pm.v[b as usize]), rect),
            ) else {
                continue;
            };
            let Some((t, u)) = segment_cross(q0, q1, sa, sb) else { continue };
            if t <= entry + 1e-4 || t > 1.0 + 1e-4 {
                continue;
            }
            if u <= 0.001 || u >= 0.999 {
                // The line passes through a boundary vertex of this face.
                let v = if u <= 0.001 { a } else { b };
                if end_vertex == Some(v) {
                    return Some(mids);
                }
                if best.is_none_or(|b| t < b.0) {
                    best = Some((t, v, v));
                }
                continue;
            }
            if best.is_none_or(|b| t < b.0) {
                best = Some((t, a, b));
            }
        }
        let Some((t, a, b)) = best else { break };
        if end_edge == Some((a.min(b), a.max(b))) {
            break;
        }
        if a == b {
            // vertex crossing: step into the adjacent face without inserting an edge point
            let Some(next) = topo.vert_faces.get(a as usize).and_then(|fs| {
                fs.iter().copied().find(|&nf| Some(nf) == end_face).or_else(|| fs.iter().copied().find(|&nf| nf != f))
            }) else {
                break;
            };
            f = next;
            entry = t;
            if Some(f) == end_face {
                break;
            }
            continue;
        }
        let ray = cv.ray(q0 + dir * t, rect);
        let tt = ray_edge_t(ray.origin, ray.dir, wm.transform_point3(pm.v[a as usize]), wm.transform_point3(pm.v[b as usize]));
        if !(0.001..0.999).contains(&tt) {
            break;
        }
        mids.push(SplitPoint::Edge(a, b, tt));
        let Some(e) = topo.edge(a, b) else { break };
        let Some(&next) = topo.edge_faces[e].iter().find(|&&nf| nf != f) else { break };
        f = next;
        entry = t;
        if Some(f) == end_face {
            break;
        }
    }
    Some(mids)
}

/// Maya creates the intermediate points where the cut line crosses other edges. Walk the surface
/// between every pair of clicked points and insert the edges it crosses, following connected
/// faces rather than cutting through the mesh.
fn expanded_cut(app: &mut IncaApp, id: &str, pts: &[CutPt], cams: &[CamView], cv: &CamView, vp: &viewport::Viewport) -> Vec<SplitPoint> {
    let Some(pm) = app.s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return vec![] };
    // A stale point (for example after undo restored an older topology) must never index the mesh.
    let vlen = pm.v.len();
    let flen = pm.f.len();
    let pts: Vec<CutPt> = pts
        .iter()
        .filter(|c| match (c.vertex, c.edge, c.face) {
            (Some(v), _, _) => (v as usize) < vlen,
            (_, Some((a, b, t)), _) => (a as usize) < vlen && (b as usize) < vlen && a != b && t.is_finite(),
            (_, _, Some((fi, p))) => fi < flen && p.is_finite(),
            _ => false,
        })
        .cloned()
        .collect();
    if pts.len() < 2 {
        return pts.iter().filter_map(split_point).collect();
    }
    let wm = app.s.world_matrix(id);
    let Some(topo) = app.mesh_cache.topo(&app.s, id) else { return pts.iter().filter_map(split_point).collect() };
    let mut out = vec![];
    if let Some(p) = pts.first().and_then(split_point) {
        push_cut(&mut out, p);
    }
    for (i, pair) in pts.windows(2).enumerate() {
        let pair_cv = cams.get(i + 1).unwrap_or(cv);
        if let Some(mids) = surface_mids(pm, &topo, wm, pair_cv, vp.rect, &pair[0], &pair[1]) {
            for p in mids {
                push_cut(&mut out, p);
            }
        }
        if let Some(p) = split_point(&pair[1]) {
            push_cut(&mut out, p);
        }
    }
    out
}

/// Convert an expanded cut path into world points plus a flag for free face points.
fn cut_path_world(app: &IncaApp, id: &str, pts: &[SplitPoint]) -> Vec<(DVec3, bool)> {
    let w = world_verts(app, id);
    let wm = app.s.world_matrix(id);
    pts.iter()
        .filter_map(|p| match *p {
            SplitPoint::Vertex(v) => w.get(v as usize).map(|&q| (q, false)),
            SplitPoint::Edge(a, b, t) => {
                let (wa, wb) = (*w.get(a as usize)?, *w.get(b as usize)?);
                Some((wa.lerp(wb, t), false))
            }
            SplitPoint::Face(_, p) => Some((wm.transform_point3(p), true)),
        })
        .collect()
}

/// Fixed screen-space angle increment for Shift-snapping MMB slice lines (10°: 9 steps to 90°).
const SLICE_SNAP_STEP_DEG: f32 = 10.0;

/// Snap `cur` around `start` to the nearest angle increment, keeping its distance from `start`.
fn snap_slice_end(start: Pos2, cur: Pos2, snap: bool) -> Pos2 {
    if !snap {
        return cur;
    }
    let v = cur - start;
    let len = v.length();
    if len < 1e-3 {
        return cur;
    }
    let step = SLICE_SNAP_STEP_DEG.to_radians();
    let ang = (v.y.atan2(v.x) / step).round() * step;
    start + vec2(ang.cos(), ang.sin()) * len
}

/// View-aligned slice plane through the screen line from `a` to `b`. In perspective the plane
/// contains the camera eye and both cursor rays; in ortho it contains the view direction.
fn slice_plane(cv: &CamView, rect: Rect, a: Pos2, b: Pos2) -> Option<(DVec3, DVec3)> {
    if a.distance(b) < 4.0 {
        return None;
    }
    let ra = cv.ray(a, rect);
    let rb = cv.ray(b, rect);
    if cv.ortho {
        let n = cv.fwd.cross(rb.origin - ra.origin).normalize_or_zero();
        (n.length_squared() > 0.5).then_some((ra.origin, n))
    } else {
        let n = ra.dir.cross(rb.dir).normalize_or_zero();
        (n.length_squared() > 0.5).then_some((cv.eye, n))
    }
}

/// Orient the slice plane normal toward the left side of the screen drag (y-down screen
/// coordinates). That is Maya's dotted-line side: the side Delete/Extract acts on.
fn orient_slice_normal(cv: &CamView, a: Pos2, b: Pos2, n: DVec3) -> DVec3 {
    let d = b - a;
    let left_screen = egui::vec2(d.y, -d.x);
    let on_screen = egui::vec2(n.dot(cv.right) as f32, -n.dot(cv.up) as f32);
    if on_screen.dot(left_screen) < 0.0 {
        -n
    } else {
        n
    }
}

/// Screen-space direction of Maya's dotted perpendicular Delete/Extract indicator.
fn slice_side_dir(start: Pos2, cur: Pos2) -> Option<egui::Vec2> {
    let d = cur - start;
    let len = d.length();
    (len > 1e-3).then(|| egui::vec2(d.y / len, -d.x / len))
}

fn draw_slice_side(painter: &egui::Painter, start: Pos2, cur: Pos2, color: Color32) {
    if let Some(dir) = slice_side_dir(start, cur) {
        let mid = start + (cur - start) * 0.5;
        painter.add(egui::Shape::dashed_line(&[mid, mid + dir * 48.0], Stroke::new(1.5, color), 2.0, 4.0));
    }
}

/// Maya's Extract Faces offset: the dotted-side normal component along each world axis is
/// scaled by that axis' offset field (so default 0.5,0.5,0.5 moves 0.5 units along the normal).
fn extract_displacement(normal: DVec3, offset: [f64; 3]) -> DVec3 {
    let n = normal.normalize_or_zero();
    DVec3::new(n.x * offset[0], n.y * offset[1], n.z * offset[2])
}

fn active_slice_cam(app: &IncaApp) -> Option<CamView> {
    let vp = app.vps.get(app.active_vp).or_else(|| app.vps.first())?;
    Some(viewport::cam_view(&app.s, &vp.camera, [vp.rect.width(), vp.rect.height()]))
}

/// Rotation of Maya's polyCut plane frame: the shortest rotation taking the frame's +Z onto
/// the kept-side normal `k`. For the axis planes this is exactly what Maya's Slice Along Plane
/// writes: YZ (0,90,0), ZX (-90,0,0), XY (0,0,0).
fn plane_frame_for_kept_normal(k: DVec3) -> DQuat {
    let k = k.normalize_or_zero();
    if k.length_squared() < 0.5 {
        return DQuat::IDENTITY;
    }
    let c = DVec3::Z.dot(k).clamp(-1.0, 1.0);
    if c > 1.0 - 1e-9 {
        return DQuat::IDENTITY;
    }
    if c < -1.0 + 1e-9 {
        return DQuat::from_rotation_y(std::f64::consts::PI);
    }
    DQuat::from_axis_angle(DVec3::Z.cross(k).normalize(), c.acos())
}

/// Maya polyCut node params for a plane through `point` with internal normal `normal` (the
/// delete/extract side). Maya's cutPlaneRotate +Z faces the kept side, so the node frame's Z is
/// -normal; its local X/Y are the cut-plane rectangle width/height axes.
fn polycut_params(
    pm: &PolyMesh,
    wm: DMat4,
    inv: DMat4,
    point: DVec3,
    normal: DVec3,
    mode: inca_core::mesh::SliceMode,
    fields: [f64; 3],
    allow: Option<&[bool]>,
) -> Params {
    let lp = inv.transform_point3(point);
    let ln = wm.transpose().transform_vector3(normal).normalize_or_zero();
    let rot_q = plane_frame_for_kept_normal(-ln);
    let x = rot_q * DVec3::X;
    let y = rot_q * DVec3::Y;
    let euler = inca_core::math::euler_deg_from_quat(rot_q, "xyz");
    // The Tool Settings extract offset is in world-space fields along the plane normal; polyCut
    // evaluates component-wise along its local normal, so store local-space field values.
    let disp_world = extract_displacement(normal, fields);
    let disp_local = inv.transform_vector3(disp_world);
    let field_local = |i: usize, ln_i: f64| {
        if ln_i.abs() > 1e-9 {
            let v = match i { 0 => disp_local.x, 1 => disp_local.y, _ => disp_local.z };
            v / ln_i
        } else {
            fields[i]
        }
    };
    let fields_node = [field_local(0, ln.x), field_local(1, ln.y), field_local(2, ln.z)];
    let (mut hw, mut hh) = (0.05f64, 0.05f64);
    for &p in &pm.v {
        let d = p - lp;
        hw = hw.max(d.dot(x).abs());
        hh = hh.max(d.dot(y).abs());
    }
    let mut p = Params::new();
    p.insert("cutPlaneCenterX".into(), json!(lp.x));
    p.insert("cutPlaneCenterY".into(), json!(lp.y));
    p.insert("cutPlaneCenterZ".into(), json!(lp.z));
    p.insert("cutPlaneRotateX".into(), json!(euler[0]));
    p.insert("cutPlaneRotateY".into(), json!(euler[1]));
    p.insert("cutPlaneRotateZ".into(), json!(euler[2]));
    p.insert("cutPlaneWidth".into(), json!(hw * 2.0));
    p.insert("cutPlaneHeight".into(), json!(hh * 2.0));
    p.insert("deleteFaces".into(), json!(mode == inca_core::mesh::SliceMode::Delete));
    p.insert("extractFaces".into(), json!(mode == inca_core::mesh::SliceMode::Extract));
    p.insert("extractOffsetX".into(), json!(fields_node[0]));
    p.insert("extractOffsetY".into(), json!(fields_node[1]));
    p.insert("extractOffsetZ".into(), json!(fields_node[2]));
    if let Some(allow) = allow {
        p.insert("ignoreBackfaces".into(), json!(true));
        let visible: Vec<usize> = allow.iter().enumerate().filter_map(|(i, &ok)| ok.then_some(i)).collect();
        p.insert("visibleFaces".into(), json!(visible));
    }
    p
}

/// Apply one Slice Tool operation to a mesh using the current Tool Settings options.
fn apply_slice_to_mesh(
    app: &mut IncaApp,
    id: &str,
    point: DVec3,
    normal: DVec3,
    cam: Option<&CamView>,
    checkpointed: &mut bool,
) -> bool {
    let Some(pm) = app.s.node(id).and_then(|n| n.mesh()).map(|m| m.mesh.clone()) else { return false };
    let wm = app.s.world_matrix(id);
    let inv = wm.inverse();
    let mode = if app.mesh_opts.cut_delete_faces {
        inca_core::mesh::SliceMode::Delete
    } else if app.mesh_opts.cut_extract_faces {
        inca_core::mesh::SliceMode::Extract
    } else {
        inca_core::mesh::SliceMode::Split
    };
    let allow: Option<Vec<bool>> = app.mesh_opts.cut_ignore_backfaces.then(|| match cam {
        Some(c) => (0..pm.f.len()).map(|fi| face_front(c, wm, &pm, fi) > 0.0).collect(),
        None => vec![true; pm.f.len()],
    });
    let params = polycut_params(&pm, wm, inv, point, normal, mode, app.mesh_opts.cut_extract_offset, allow.as_deref());
    let out = match inca_core::ops::apply("polyCut", &pm, &params, &inca_core::ops::NoCtx) {
        Ok(out) => out,
        Err(_) => return false,
    };
    if out.mesh == *pm {
        return false;
    }
    if !*checkpointed {
        app.s.checkpoint("slice plane");
        *checkpointed = true;
    }
    app.s.apply_op(id, "polyCut", params, app.history_on);
    true
}

fn commit_slice(app: &mut IncaApp, draft: &SliceDraft) -> bool {
    let Some((point, normal)) = slice_plane(&draft.cam, draft.rect, draft.start, draft.cur) else {
        app.warn("Drag a longer line to define the slice plane.");
        return false;
    };
    let normal = orient_slice_normal(&draft.cam, draft.start, draft.cur, normal);
    let mut checkpointed = false;
    for id in meshes(app) {
        apply_slice_to_mesh(app, &id, point, normal, Some(&draft.cam), &mut checkpointed);
    }
    if checkpointed {
        app.echo("polyCut;");
    }
    checkpointed
}

fn hist_f(h: &inca_core::scene::HistoryNode, key: &str, default: f64) -> f64 {
    h.params.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
}

fn finite_rot(m: DMat4) -> DQuat {
    let (_, r, _) = m.to_scale_rotation_translation();
    if r.to_array().iter().all(|v| v.is_finite()) { r.normalize() } else { DQuat::IDENTITY }
}

/// The active polyCut Show Manipulator node: shown only while Show Manipulator is active, the
/// node is still a polyCut, and either its mesh or the node itself (Outliner) is selected.
fn polycut_active(app: &IncaApp) -> Option<(String, usize)> {
    if !app.show_manips_tool {
        return None;
    }
    let (mesh, idx) = app.polycut_manip.clone()?;
    let h = app.s.history_node(&mesh, idx)?;
    if h.ty != "polyCut" {
        return None;
    }
    let hid = app.s.history_id(&mesh, idx)?;
    let selected = app.s.hilite().iter().any(|m| m == &mesh)
        || app.s.lead().is_some_and(|m| m == &mesh)
        || app.dep_sel.as_deref() == Some(hid.as_str());
    selected.then_some((mesh, idx))
}

struct PolyCutPose {
    mesh: String,
    idx: usize,
    h: inca_core::scene::HistoryNode,
    c_local: DVec3,
    r_local: DQuat,
    width: f64,
    height: f64,
    wm: DMat4,
}

fn polycut_pose(app: &IncaApp) -> Option<PolyCutPose> {
    let (mesh, idx) = polycut_active(app)?;
    let h = app.s.history_node(&mesh, idx)?;
    let c_local = DVec3::new(hist_f(&h, "cutPlaneCenterX", 0.0), hist_f(&h, "cutPlaneCenterY", 0.0), hist_f(&h, "cutPlaneCenterZ", 0.0));
    let rot = [hist_f(&h, "cutPlaneRotateX", 0.0), hist_f(&h, "cutPlaneRotateY", 0.0), hist_f(&h, "cutPlaneRotateZ", 0.0)];
    let r_local = inca_core::math::quat_from_euler_deg(rot, "xyz").normalize();
    let width = hist_f(&h, "cutPlaneWidth", 1.0).abs().max(1e-4);
    let height = hist_f(&h, "cutPlaneHeight", 1.0).abs().max(1e-4);
    let wm = app.s.world_matrix(&mesh);
    Some(PolyCutPose { mesh, idx, h, c_local, r_local, width, height, wm })
}

/// World pose of the plane manipulator: its axes are the polyCut plane frame (cutPlaneRotate),
/// exactly like Maya's Show Manipulator for polyCut (red = width, green = height, blue = normal).
fn polycut_world_pose(p: &PolyCutPose) -> (DVec3, DQuat) {
    (p.wm.transform_point3(p.c_local), (finite_rot(p.wm) * p.r_local).normalize())
}

/// Slice selected meshes through the center of each mesh's world bounding box along a world
/// axis plane: 0 = YZ (X normal), 1 = ZX (Y normal), 2 = XY (Z normal). Like Maya's polyCut
/// -cd X/Y/Z the positive axis side is kept and delete/extract act on the negative side. Each
/// slice creates a polyCut history node; the first one is armed in Show Manipulator like Maya.
fn slice_along_axis(app: &mut IncaApp, axis: usize) -> bool {
    // Maya's polyCut -cd X/Y/Z keeps the positive axis side and deletes/extracts the negative
    // one, with cutPlaneRotate +Z pointing at the kept side.
    let normal = match axis {
        0 => -DVec3::X,
        1 => -DVec3::Y,
        _ => -DVec3::Z,
    };
    let cam = active_slice_cam(app);
    let mut work: Vec<(String, DVec3)> = vec![];
    for id in meshes(app) {
        let Some(pm) = app.s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.clone()) else { continue };
        let wm = app.s.world_matrix(&id);
        let mut pts = pm.v.iter().map(|&p| wm.transform_point3(p));
        let Some(first) = pts.next() else { continue };
        let (mut lo, mut hi) = (first, first);
        for p in pts {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        work.push((id, (lo + hi) * 0.5));
    }
    if work.is_empty() {
        return false;
    }
    // Leave the Multi-Cut knife session behind: the plane manipulator owns the viewport alone.
    app.mesh_tool.clear_cut();
    let mut checkpointed = false;
    let mut targets: Vec<(String, usize)> = vec![];
    for (id, center) in &work {
        let before = app.s.node(id).and_then(|n| n.mesh()).map(|m| m.history.len()).unwrap_or(0);
        if apply_slice_to_mesh(app, id, *center, normal, cam.as_ref(), &mut checkpointed) && app.history_on {
            let len = app.s.node(id).and_then(|n| n.mesh()).map(|m| m.history.len()).unwrap_or(0);
            if len > before {
                let hidx = len - 1;
                if app.s.history_node(id, hidx).is_some_and(|h| h.ty == "polyCut") {
                    targets.push((id.clone(), hidx));
                }
            }
        }
    }
    if checkpointed {
        app.echo("polyCut;");
    }
    if let Some((id, hidx)) = targets.first().cloned() {
        // Drop Multi-Cut and hand the viewport to the Show Manipulator tool showing the new
        // polyCut node, exactly like Maya's Slice Along Plane / Extrude hand-off.
        app.set_tool(Tool::Select);
        app.show_manips_tool = true;
        app.panels.cb_armed = false;
        app.extrude_manip = None;
        app.extrude_forced = false;
        app.polycut_manip = Some((id.clone(), hidx));
        app.manip_node = Some((id.clone(), hidx));
        app.inview = Some((id.clone(), hidx));
        if let Some(name) = app.s.history_meta(&id, hidx).map(|h| h.name) {
            app.panels.expanded.insert(format!("{id}:{name}"));
        }
    }
    checkpointed
}

pub fn slice_manip_pose(app: &IncaApp) -> Option<(DVec3, DQuat)> {
    let p = polycut_pose(app)?;
    Some(polycut_world_pose(&p))
}

/// (normal gizmo axis index, half width, half height) in world units. The Show Manipulator is
/// aligned to the plane frame: width is local X (red), height local Y (green), normal local Z.
pub fn slice_manip_extents(app: &IncaApp) -> Option<(usize, f64, f64)> {
    let p = polycut_pose(app)?;
    let sx = p.wm.transform_vector3(p.r_local * DVec3::X).length().max(1e-9);
    let sy = p.wm.transform_vector3(p.r_local * DVec3::Y).length().max(1e-9);
    Some((2, p.width * 0.5 * sx, p.height * 0.5 * sy))
}

/// Apply a world pose from the shared transform gizmo to the polyCut history node.
pub fn slice_manip_set_pose(app: &mut IncaApp, center: DVec3, rot: DQuat, half_u: f64, half_v: f64) {
    let Some(p) = polycut_pose(app) else { return };
    let inv = p.wm.inverse();
    let lp = inv.transform_point3(center);
    let world_q = finite_rot(p.wm);
    let r_local = (world_q.inverse() * rot.normalize()).normalize();
    let prev = [hist_f(&p.h, "cutPlaneRotateX", 0.0), hist_f(&p.h, "cutPlaneRotateY", 0.0), hist_f(&p.h, "cutPlaneRotateZ", 0.0)];
    let euler = inca_core::math::euler_deg_from_quat_near(r_local, "xyz", prev);
    let sx = p.wm.transform_vector3(r_local * DVec3::X).length().max(1e-9);
    let sy = p.wm.transform_vector3(r_local * DVec3::Y).length().max(1e-9);
    let width = (half_u.abs() * 2.0 / sx).clamp(0.05, 1e6);
    let height = (half_v.abs() * 2.0 / sy).clamp(0.05, 1e6);
    app.s.set_history_params(
        &p.mesh,
        p.idx,
        &[
            ("cutPlaneCenterX".into(), json!(lp.x)),
            ("cutPlaneCenterY".into(), json!(lp.y)),
            ("cutPlaneCenterZ".into(), json!(lp.z)),
            ("cutPlaneRotateX".into(), json!(euler[0])),
            ("cutPlaneRotateY".into(), json!(euler[1])),
            ("cutPlaneRotateZ".into(), json!(euler[2])),
            ("cutPlaneWidth".into(), json!(width)),
            ("cutPlaneHeight".into(), json!(height)),
        ],
    );
}

/// Draw the current cut-plane rectangle and its centre cross in the viewport.
pub fn draw_slice_manip_plane(app: &IncaApp, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    let Some(p) = polycut_pose(app) else { return };
    let x = p.r_local * DVec3::X;
    let y = p.r_local * DVec3::Y;
    let hw = p.width * 0.5;
    let hh = p.height * 0.5;
    let wp = |u: f64, v: f64| p.wm.transform_point3(p.c_local + x * u + y * v);
    let corners = [wp(-hw, -hh), wp(hw, -hh), wp(hw, hh), wp(-hw, hh)];
    let pts: Vec<Pos2> = corners.iter().filter_map(|q| cv.project(*q, rect)).collect();
    let col = Color32::from_rgba_unmultiplied(220, 228, 234, 190);
    if pts.len() == 4 {
        for i in 0..4 {
            painter.line_segment([pts[i], pts[(i + 1) % 4]], Stroke::new(1.0, col));
        }
    }
    if let (Some(a), Some(b)) = (cv.project(wp(-hw, 0.0), rect), cv.project(wp(hw, 0.0), rect)) {
        painter.line_segment([a, b], Stroke::new(1.0, col));
    }
    if let (Some(a), Some(b)) = (cv.project(wp(0.0, -hh), rect), cv.project(wp(0.0, hh), rect)) {
        painter.line_segment([a, b], Stroke::new(1.0, col));
    }
}

pub fn multi_cut_complete(app: &mut IncaApp) {
    app.mesh_tool.slice_click = None;
    if let Some(draft) = app.mesh_tool.slice.take() {
        commit_slice(app, &draft);
        return;
    }
    if app.mesh_tool.cut.last().is_some_and(|c| c.face.is_some()) {
        app.error("You must end your cut line on a vertex or an edge.");
        return;
    }
    app.mesh_tool.mid_cut = None;
    app.mesh_tool.cut_drag = None;
    let pts = std::mem::take(&mut app.mesh_tool.cut);
    let obj = app.mesh_tool.cut_obj.take();
    let vp = app.mesh_tool.cut_vp.take();
    let cam = app.mesh_tool.cut_cam.take();
    let cams = std::mem::take(&mut app.mesh_tool.cut_cams);
    let Some(id) = obj.filter(|_| !pts.is_empty()) else { return };
    app.s.checkpoint("multi-cut");
    let points = match vp.filter(|i| *i < app.vps.len()) {
        Some(i) => {
            let vpv = app.vps[i].clone();
            let cv = cam.unwrap_or_else(|| viewport::cam_view(&app.s, &vpv.camera, [vpv.rect.width(), vpv.rect.height()]));
            expanded_cut(app, &id, &pts, &cams, &cv, &vpv)
        }
        None => pts.iter().filter_map(split_point).collect(),
    };
    let vlen = app.s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.v.len()).unwrap_or(0);
    let flen = app.s.node(&id).and_then(|n| n.mesh()).map(|m| m.mesh.f.len()).unwrap_or(0);
    let points: Vec<SplitPoint> = points
        .into_iter()
        .filter(|p| match *p {
            SplitPoint::Vertex(v) => (v as usize) < vlen,
            SplitPoint::Edge(a, b, t) => (a as usize) < vlen && (b as usize) < vlen && a != b && t.is_finite(),
            SplitPoint::Face(fi, p) => fi < flen && p.is_finite(),
        })
        .collect();
    if points.is_empty() {
        return;
    }
    let list: Vec<serde_json::Value> = points
        .iter()
        .map(|p| match *p {
            SplitPoint::Vertex(v) => json!({ "vertex": v }),
            SplitPoint::Edge(a, b, t) => json!({ "edge": [a, b], "t": t }),
            SplitPoint::Face(fi, p) => json!({ "face": fi, "point": [p.x, p.y, p.z] }),
        })
        .collect();
    let sma = app.mesh_opts.cut_smoothing_angle;
    let sub = app.mesh_opts.cut_subdivisions;
    let flow = app.mesh_opts.cut_edge_flow;
    let eflow = app.mesh_opts.cut_edge_flow_value;
    let mut p = Params::new();
    p.insert("points".into(), serde_json::Value::Array(list));
    p.insert("smoothingAngle".into(), json!(sma));
    p.insert("subdivision".into(), json!(sub));
    p.insert("insertWithEdgeFlow".into(), json!(flow));
    p.insert("adjustEdgeFlow".into(), json!(eflow));
    app.s.apply_op(&id, "polySplit", p, app.history_on);
    app.s.comp.remove(&id);
    app.echo(format!("polySplit -ch 1 -sma {sma:.0} -subdivision {sub} -insertWithEdgeFlow {} -adjustEdgeFlow {eflow:.4} -ep ...;", if flow { 1 } else { 0 }));
}

fn multi_cut(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    // a deleted mesh must not leave its cut preview floating
    if app.mesh_tool.cut_obj.as_ref().is_some_and(|id| app.s.node(id).is_none_or(|n| n.mesh().is_none())) {
        app.mesh_tool.clear_cut();
    }
    let mods = resp.ctx.input(|i| i.modifiers);
    let ctrl = mods.ctrl || mods.command;
    let snap_step = app.mesh_opts.cut_snap_step;
    let colors = app.mesh_opts.cut_colors;
    let (line_color, edge_color, vertex_color, face_color) =
        (cut_color(colors.line), cut_color(colors.edge), cut_color(colors.vertex), cut_color(colors.face));
    // Maya: Ctrl+Shift inserts a snapped loop before any cut points exist; once a cut is in
    // progress it constrains the next point to the loop-cut path through the last point.
    let loop_mode = ctrl && mods.shift && !app.mesh_tool.cut.is_empty();
    let last_cut = app.mesh_tool.cut.last().cloned();
    let loop_path = if loop_mode { last_cut.as_ref().and_then(|p| cut_loop(app, p)) } else { None };
    let loop_at_cursor = loop_path.as_ref().and_then(|lp| resp.hover_pos().and_then(|p| loop_hit(app, cv, rect, p, lp)));
    let pointer = resp.ctx.input(|i| i.pointer.clone());
    let lmb_down = pointer.button_down(egui::PointerButton::Primary);
    let lmb_pressed = pointer.button_pressed(egui::PointerButton::Primary);
    let lmb_released = pointer.button_released(egui::PointerButton::Primary);
    let mid_down = pointer.button_down(egui::PointerButton::Middle);
    let mid_pressed = pointer.button_pressed(egui::PointerButton::Middle);
    let mid_released = pointer.button_released(egui::PointerButton::Middle);
    if !mid_down && !mid_pressed && !mid_released {
        app.mesh_tool.mid_cut = None;
    }
    if !lmb_down && !lmb_released {
        if app.mesh_tool.cut_drag.as_ref().is_some_and(|d| d.vp == idx) {
            app.mesh_tool.cut_drag = None;
        }
        if app.mesh_tool.move_drag.is_some_and(|(v, _)| v == idx) {
            app.mesh_tool.move_drag = None;
        }
    }
    let cursor = resp.hover_pos().or_else(|| pointer.interact_pos());
    if app.mesh_tool.slice.as_ref().is_none_or(|s| s.vp == idx) {
        app.mesh_tool.slice_move_cursor = false;
    }
    // Slice tool: Shift+LMB drag keeps an editable line; MMB drag quick-slices on release.
    if app.mesh_tool.slice.is_none()
        && app.mesh_tool.slice_click.is_none()
        && app.mesh_tool.cut.is_empty()
        && app.mesh_tool.cut_drag.is_none()
        && app.mesh_tool.move_drag.is_none()
    {
        let shift_only = mods.shift && !ctrl;
        let start = if shift_only && (lmb_down || lmb_released) && !mid_down {
            Some(false)
        } else if !ctrl && (mid_down || mid_released) && !lmb_down {
            Some(true)
        } else {
            None
        };
        if let (Some(from_mmb), Some(origin), Some(cur)) = (start, pointer.press_origin(), cursor) {
            if origin.distance(cur) >= 4.0 {
                // Shift-drag starting on an edge/vertex stays an edge cut-point gesture.
                let blocked = !from_mmb && cut_pick(app, idx, cv, rect, origin, false, false).is_some_and(|(_, c)| c.edge.is_some() || c.vertex.is_some());
                if !blocked {
                    let cur = snap_slice_end(origin, cur, from_mmb && mods.shift);
                    app.mesh_tool.slice = Some(SliceDraft {
                        vp: idx,
                        start: origin,
                        cur,
                        cam: *cv,
                        rect,
                        creating: Some(if from_mmb { 1 } else { 0 }),
                        quick: from_mmb,
                        grab: None,
                        grab_mmb: false,
                        grab_cursor: origin,
                        grab_start: origin,
                        grab_cur: cur,
                    });
                    app.mesh_tool.mid_cut = None;
                    app.mesh_tool.slice_click = None;
                    app.mesh_tool.hover_point = None;
                }
            }
        }
    }
    if let Some(mut draft) = app.mesh_tool.slice.filter(|s| s.vp == idx) {
        if draft.quick {
            // MMB drag previews the full line while held and cuts as soon as it is released.
            if draft.creating.is_some() {
                if let Some(cur) = cursor {
                    draft.cur = snap_slice_end(draft.start, cur, mods.shift);
                }
                if !mid_down {
                    draft.creating = None;
                    app.mesh_tool.slice = None;
                    commit_slice(app, &draft);
                    return;
                }
            }
        } else {
            // Shift-drag keeps extending the line while its button is held.
            if draft.creating == Some(0) {
                if lmb_down {
                    if let Some(cur) = cursor {
                        draft.cur = cur;
                    }
                } else {
                    draft.creating = None;
                }
            }
            let near_line = |p: Pos2| -> Option<u8> {
                if p.distance(draft.start) <= 10.0 {
                    Some(0)
                } else if p.distance(draft.cur) <= 10.0 {
                    Some(1)
                } else {
                    let ab = draft.cur - draft.start;
                    let len2 = ab.length_sq().max(1e-6);
                    let t = ((p - draft.start).dot(ab) / len2).clamp(0.0, 1.0);
                    ((draft.start + ab * t).distance(p) <= 6.0).then_some(2)
                }
            };
            // Holding MMB moves the whole placed line.
            if draft.creating.is_none() && draft.grab.is_none() && mid_pressed && resp.hovered() {
                let p = pointer.press_origin().or(cursor).unwrap_or(draft.start);
                draft.grab = Some(2);
                draft.grab_mmb = true;
                draft.grab_cursor = p;
                draft.grab_start = draft.start;
                draft.grab_cur = draft.cur;
            }
            // Drag either end handle or the line body with LMB to reposition the plane.
            if draft.creating.is_none() && draft.grab.is_none() && lmb_pressed && resp.hovered() {
                if let Some(p) = resp.hover_pos() {
                    if let Some(g) = near_line(p) {
                        draft.grab = Some(g);
                        draft.grab_mmb = false;
                        if g == 2 {
                            draft.grab_cursor = p;
                            draft.grab_start = draft.start;
                            draft.grab_cur = draft.cur;
                        }
                    }
                }
            }
            if draft.grab.is_none() && draft.creating.is_none() && resp.hovered() {
                if let Some(p) = resp.hover_pos() {
                    app.mesh_tool.slice_move_cursor = near_line(p).is_some();
                }
            }
            if draft.grab.is_some() {
                app.mesh_tool.slice_move_cursor = true;
                let held = if draft.grab_mmb { mid_down } else { lmb_down };
                if held {
                    if let (Some(g), Some(cur)) = (draft.grab, cursor) {
                        if g == 2 {
                            let d = cur - draft.grab_cursor;
                            draft.start = draft.grab_start + d;
                            draft.cur = draft.grab_cur + d;
                        } else if g == 0 {
                            draft.start = snap_slice_end(draft.cur, cur, mods.shift);
                        } else {
                            draft.cur = snap_slice_end(draft.start, cur, mods.shift);
                        }
                    }
                } else {
                    draft.grab = None;
                    draft.grab_mmb = false;
                }
            }
        }
        app.mesh_tool.slice = Some(draft);
        painter.line_segment([draft.start, draft.cur], Stroke::new(1.5, line_color));
        if app.mesh_opts.cut_delete_faces || app.mesh_opts.cut_extract_faces {
            draw_slice_side(painter, draft.start, draft.cur, line_color);
        }
        for p in [draft.start, draft.cur] {
            painter.rect_filled(Rect::from_center_size(p, vec2(7.0, 7.0)), 0.0, line_color);
        }
        if !draft.quick && resp.clicked_by(egui::PointerButton::Secondary) {
            app.mesh_tool.slice = None;
            commit_slice(app, &draft);
        }
        return;
    }
    // Two plain MMB clicks define an editable slice line. After the first click the tool is
    // in slice-point mode: only the second MMB click is accepted (no cut points get added).
    if let Some((v, start)) = app.mesh_tool.slice_click {
        if v == idx {
            painter.rect_filled(Rect::from_center_size(start, vec2(7.0, 7.0)), 0.0, line_color);
            if let Some(cur) = cursor {
                let ghost = snap_slice_end(start, cur, mods.shift);
                painter.line_segment([start, ghost], Stroke::new(1.0, line_color));
            }
            if resp.clicked_by(egui::PointerButton::Secondary) {
                multi_cut_complete(app);
                return;
            }
            if mid_released && !ctrl {
                if let Some(pos) = pointer.press_origin().or(cursor) {
                    if start.distance(pos) >= 4.0 {
                        let end = snap_slice_end(start, pos, mods.shift);
                        app.mesh_tool.slice = Some(SliceDraft {
                            vp: idx,
                            start,
                            cur: end,
                            cam: *cv,
                            rect,
                            creating: None,
                            quick: false,
                            grab: None,
                            grab_mmb: false,
                            grab_cursor: start,
                            grab_start: start,
                            grab_cur: end,
                        });
                        app.mesh_tool.slice_click = None;
                        app.mesh_tool.mid_cut = None;
                    }
                }
            }
            return;
        }
    }
    if mid_released && !ctrl && app.mesh_tool.cut.is_empty() && app.mesh_tool.slice_click.is_none() {
        if let Some(pos) = pointer.press_origin().or(cursor) {
            app.mesh_tool.mid_cut = None;
            app.mesh_tool.slice_click = Some((idx, pos));
            return;
        }
    }
    if app.active_vp == idx {
        app.mesh_tool.hover_point = resp.hover_pos().and_then(|p| nearest_cut_point(app, cv, rect, p));
    }
    // LMB press on a placed point (after the first) starts moving it; otherwise an edge starts
    // sliding a new point. Release places it. Shift starts at the midpoint and snaps to 10%.
    if lmb_pressed && resp.hovered() && !ctrl {
        if let Some(i) = app.mesh_tool.hover_point {
            app.mesh_tool.move_drag = Some((idx, i));
            app.mesh_tool.cut_drag = None;
        } else if let Some(p) = resp.hover_pos() {
            if let Some((id, c)) = cut_pick(app, idx, cv, rect, p, false, false) {
                if let Some((a, b, t)) = c.edge {
                    if !app.mesh_tool.cut_obj.as_ref().is_some_and(|o| *o != id) {
                        app.mesh_tool.cut_drag = Some(CutDrag { vp: idx, id, a, b, t: if mods.shift { 0.5 } else { t }, start: p });
                    }
                }
            }
        }
    }
    if lmb_down {
        if let Some((v, i)) = app.mesh_tool.move_drag {
            if v == idx {
                if let Some(p) = resp.hover_pos() {
                    if let Some((id, c)) = cut_target(app, idx, cv, rect, p, mods.shift) {
                        if !app.mesh_tool.cut_obj.as_ref().is_some_and(|o| *o != id) {
                            if let Some(slot) = app.mesh_tool.cut.get_mut(i) {
                                *slot = c;
                            }
                        }
                    }
                }
            }
        }
        if let Some(d) = app.mesh_tool.cut_drag.as_mut() {
            if d.vp == idx {
                let w = world_verts_of(&app.s, &d.id);
                if let (Some(q), Some(sa), Some(sb)) = (resp.hover_pos(), cv.project(w[d.a as usize], rect), cv.project(w[d.b as usize], rect)) {
                    if q.distance(d.start) >= 2.0 {
                        let ab = sb - sa;
                        let t = (((q - sa).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0)) as f64;
                        d.t = if mods.shift { snap_fraction(t, snap_step) } else { t.clamp(0.001, 0.999) };
                    }
                }
            }
        }
    }
    // MMB samples the edge midpoint under the cursor. Re-sample while the button is held, so the
    // cut follows the edge under the cursor, and commit on release even if the pointer moved
    // (a plain egui click is lost as soon as the MMB turns into a drag).
    if mid_pressed && resp.hovered() {
        app.mesh_tool.mid_cut = None;
    }
    if mid_down && resp.hovered() {
        if let Some((id, c)) = resp.hover_pos().and_then(|p| cut_pick(app, idx, cv, rect, p, false, true)) {
            app.mesh_tool.mid_cut = Some((idx, id, c));
        }
    }
    let drag = app.mesh_tool.cut_drag.as_ref().filter(|d| d.vp == idx).cloned();
    let drag_pt = drag.as_ref().and_then(|d| {
        let w = world_verts_of(&app.s, &d.id);
        let (a, b) = (d.a as usize, d.b as usize);
        (a < w.len() && b < w.len()).then(|| (d.id.clone(), CutPt { vertex: None, edge: Some((d.a, d.b, d.t)), w: w[a].lerp(w[b], d.t) , face: None, anchor: None }))
    });
    // while the middle button is down, preview the midpoint (or the last sampled one off the mesh)
    let point_hover = app
        .mesh_tool
        .move_drag
        .map(|(_, i)| i)
        .or(app.mesh_tool.hover_point)
        .and_then(|i| app.mesh_tool.cut_obj.clone().and_then(|id| app.mesh_tool.cut.get(i).cloned().map(|c| (id, c))));
    let mut hover = if point_hover.is_some() {
        None
    } else if let Some(d) = drag_pt.clone() {
        Some(d)
    } else if loop_mode {
        if let Some(hit) = &loop_at_cursor {
            Some((hit.id.clone(), hit.pt.clone()))
        } else {
            resp.hover_pos().and_then(|p| cut_pick(app, idx, cv, rect, p, false, mid_down)).or_else(|| {
                mid_down.then(|| app.mesh_tool.mid_cut.as_ref().filter(|(v, _, _)| *v == idx).map(|(_, id, c)| (id.clone(), c.clone()))).flatten()
            })
        }
    } else {
        resp.hover_pos().and_then(|p| cut_pick(app, idx, cv, rect, p, mods.shift, mid_down)).or_else(|| {
            mid_down.then(|| app.mesh_tool.mid_cut.as_ref().filter(|(v, _, _)| *v == idx).map(|(_, id, c)| (id.clone(), c.clone()))).flatten()
        })
    };
    // Shift without dragging previews the edge midpoint; Shift-dragging shows the snap marks.
    // Ctrl+Shift is Maya's snapped edge-loop preview, not a midpoint cut point.
    if mods.shift && !ctrl && drag.is_none() && point_hover.is_none() {
        if let Some((id, c)) = &hover {
            if let Some((a, b, _)) = c.edge {
                let w = world_verts_of(&app.s, id);
                hover = Some((id.clone(), CutPt { vertex: None, edge: Some((a, b, 0.5)), w: w[a as usize].lerp(w[b as usize], 0.5) , face: None, anchor: None }));
            }
        }
    }
    // Multi-Cut's red preselection follows its own pick, so the highlighted component is always
    // the one a click would cut (vertex snap included), independent of the component mode.
    if point_hover.is_none() {
        if let Some((id, c)) = &hover {
            if let Some(anchor) = c.anchor {
                // Only the start of a cut gets the anchored closest vertex (Maya adds it so a cut
                // can begin on a face); later face points are single interior points.
                if app.mesh_tool.cut.is_empty() {
                    let w = world_verts_of(&app.s, id);
                    if let Some(a) = w.get(anchor as usize).copied() {
                        if let Some(q) = cv.project(a, rect) {
                            painter.rect_filled(Rect::from_center_size(q, vec2(7.0, 7.0)), 0.0, vertex_color);
                        }
                    }
                }
                // Maya's face ghost point uses the Face Point color from Color Settings.
                if let Some(q) = cv.project(c.w, rect) {
                    painter.rect_filled(Rect::from_center_size(q, vec2(6.0, 6.0)), 0.0, face_color);
                }
            } else {
                let comp = match (c.vertex, c.edge) {
                    (Some(v), _) => Some(viewport::Comp::V(v)),
                    (_, Some((a, b, _))) => Some(viewport::Comp::E(a, b)),
                    _ => None,
                };
                if let Some(comp) = comp {
                    viewport::draw_component_overlay(&app.s, &app.vps[idx], cv, painter, Some((id.as_str(), &comp, false)));
                }
            }
        }
    }
    // Ctrl: the edge loop a click would insert (Ctrl+middle-click: through the edge's midpoint)
    if ctrl && !loop_mode {
        let objs = meshes(app);
        let sampled = app.mesh_tool.mid_cut.as_ref().filter(|(v, _, _)| *v == idx).and_then(|(_, id, c)| c.edge.map(|(a, b, t)| (id.clone(), a, b, t)));
        let hovered = resp.hover_pos().and_then(|p| pick_edge(app, idx, cv, rect, p, &objs));
        // Between edges the hover is empty, but the release still cuts the last sampled edge:
        // keep previewing that edge's loop so the preview matches what MMB will do.
        let h = hovered.or_else(|| sampled.map(|(id, a, b, t)| EdgeHit { id: id.clone(), a, b, t, w: world_verts_of(&app.s, &id), d: 0.0 }));
        if let Some(h) = h {
            let mut t = if mid_down { 0.5 } else { h.t.clamp(0.001, 0.999) };
            if mods.shift {
                t = snap_fraction(t, snap_step);
            }
            draw_loops(painter, cv, rect, &ring_of(app, &h), &[t], app.mesh_opts.cut_subdivisions);
        }
    }
    if let Some(lp) = &loop_path {
        let mut sc: Vec<Pos2> = lp.pts.iter().filter_map(|p| cv.project(*p, rect)).collect();
        if lp.closed && sc.len() > 2 {
            sc.push(sc[0]);
        }
        if sc.len() >= 2 {
            painter.add(egui::Shape::dashed_line(&sc, Stroke::new(1.0, Color32::from_gray(225)), 4.0, 3.0));
        }
    }
    // Shift snap presentation: the midpoint dot before dragging, the full step marks while
    // dragging the point along the edge. Maya shows no snap marks for Ctrl+Shift loop previews.
    if mods.shift && !ctrl && drag.is_none() {
        if let Some((id, c)) = &hover {
            if let Some((a, b, _)) = c.edge {
                let w = world_verts_of(&app.s, id);
                snap_mark(painter, cv, rect, w[a as usize].lerp(w[b as usize], 0.5), 6.0);
            }
        }
    }
    if let Some(d) = &drag {
        let w = world_verts_of(&app.s, &d.id);
        if mods.shift {
            for f in snap_fractions(snap_step) {
                snap_mark(painter, cv, rect, w[d.a as usize].lerp(w[d.b as usize], f), 4.0);
            }
        }
    }
    // Maya shows no rubber-band line while picking the next point; only placed cut points
    // preview the real surface path (with intermediate edge points and per-edge subdivisions).
    let cut_preview: Vec<(DVec3, bool)> = if app.mesh_tool.cut.len() >= 2 {
        if let Some(id) = app.mesh_tool.cut_obj.clone() {
            let cut_pts = app.mesh_tool.cut.clone();
            let cams = app.mesh_tool.cut_cams.clone();
            let vp = app.vps[idx].clone();
            let path = expanded_cut(app, &id, &cut_pts, &cams, cv, &vp);
            cut_path_world(app, &id, &path)
        } else {
            vec![]
        }
    } else {
        vec![]
    };
    if cut_preview.len() >= 2 {
        let pts: Vec<DVec3> = cut_preview.iter().map(|p| p.0).collect();
        let free: Vec<bool> = cut_preview.iter().map(|p| p.1).collect();
        line(painter, cv, rect, &pts, false, line_color);
        subdivision_marks(painter, cv, rect, &pts, &free, false, app.mesh_opts.cut_subdivisions);
    }
    if let (Some(lp), Some(hit)) = (&loop_path, &loop_at_cursor) {
        if point_hover.is_none() {
            let arc_w = loop_arc(lp, hit);
            let arc: Vec<Pos2> = arc_w.iter().filter_map(|p| cv.project(*p, rect)).collect();
            if arc.len() >= 2 {
                painter.add(egui::Shape::dashed_line(&arc, Stroke::new(1.5, GREEN), 5.0, 3.0));
                let mut arc_free = vec![false; arc_w.len()];
                if let Some(last) = arc_free.last_mut() {
                    *last = hit.pt.face.is_some();
                }
                subdivision_marks(painter, cv, rect, &arc_w, &arc_free, false, app.mesh_opts.cut_subdivisions);
            }
            painter.rect_filled(Rect::from_center_size(hit.pos, vec2(8.0, 8.0)), 0.0, GREEN);
        }
    }
    for c in &app.mesh_tool.cut {
        let color = if c.vertex.is_some() {
            vertex_color
        } else if c.edge.is_some() {
            edge_color
        } else {
            face_color
        };
        dot(painter, cv, rect, c.w, 6.0, color);
    }
    if let Some((_, c)) = &point_hover {
        if let Some(q) = cv.project(c.w, rect) {
            painter.rect_filled(Rect::from_center_size(q, vec2(8.0, 8.0)), 0.0, RED);
        }
    }
    if let Some((_, c)) = &drag_pt {
        dot(painter, cv, rect, c.w, 7.0, edge_color);
        if let (Some((_, _, t)), Some(q)) = (c.edge, cv.project(c.w, rect)) {
            let txt = format!("{:.0}%", t * 100.0);
            let pos = q + vec2(8.0, -8.0);
            painter.text(pos + vec2(1.0, 1.0), Align2::LEFT_BOTTOM, &txt, FontId::monospace(11.0), Color32::BLACK);
            painter.text(pos, Align2::LEFT_BOTTOM, &txt, FontId::monospace(11.0), YELLOW);
        }
    }
    if resp.clicked_by(egui::PointerButton::Secondary) {
        multi_cut_complete(app);
        return;
    }
    // MMB commit on release, at the last edge sampled while it was held
    if mid_released && app.mesh_tool.mid_cut.as_ref().is_some_and(|(v, _, _)| *v == idx) {
        if let Some((_, id, c)) = app.mesh_tool.mid_cut.take() {
            if ctrl && !loop_mode {
                if let Some((a, b, _)) = c.edge {
                    app.s.checkpoint("insert edge loop");
                    let mut p = Params::new();
                    p.insert("edge".into(), json!([a, b]));
                    p.insert("t".into(), json!(0.5));
                    p.insert("multiple".into(), json!(1));
                    p.insert("smoothingAngle".into(), json!(app.mesh_opts.cut_smoothing_angle));
                    p.insert("subdivision".into(), json!(app.mesh_opts.cut_subdivisions));
                    p.insert("insertWithEdgeFlow".into(), json!(app.mesh_opts.cut_edge_flow));
                    p.insert("adjustEdgeFlow".into(), json!(app.mesh_opts.cut_edge_flow_value));
                    app.s.apply_op(&id, "polySplitRing", p, app.history_on);
                }
            } else if !app.mesh_tool.cut_obj.as_ref().is_some_and(|o| *o != id) {
                if app.mesh_tool.cut.is_empty() {
                    app.mesh_tool.cut_vp = Some(idx);
                }
                app.mesh_tool.cut_obj = Some(id);
                app.mesh_tool.cut_cam = Some(*cv);
                app.mesh_tool.cut_cams.push(*cv);
                app.mesh_tool.cut.push(c);
            }
            return;
        }
    }
    // LMB release finishes moving an existing point.
    if lmb_released && app.mesh_tool.move_drag.is_some_and(|(v, _)| v == idx) {
        if let Some((_, i)) = app.mesh_tool.move_drag.take() {
            if let Some(c) = app.mesh_tool.cut_cams.get_mut(i) {
                *c = *cv;
            }
        }
        app.mesh_tool.hover_point = None;
        app.mesh_tool.cut_cam = Some(*cv);
        return;
    }
    // LMB release places the point that was being slid along the edge.
    if lmb_released && app.mesh_tool.cut_drag.as_ref().is_some_and(|d| d.vp == idx) {
        if let Some(d) = app.mesh_tool.cut_drag.take() {
            let w = world_verts_of(&app.s, &d.id);
            if let (Some(wa), Some(wb)) = (w.get(d.a as usize), w.get(d.b as usize)) {
                let c = CutPt { vertex: None, edge: Some((d.a, d.b, d.t)), w: wa.lerp(*wb, d.t) , face: None, anchor: None };
                if !app.mesh_tool.cut_obj.as_ref().is_some_and(|o| *o != d.id) {
                    if app.mesh_tool.cut.is_empty() {
                        app.mesh_tool.cut_vp = Some(idx);
                    }
                    app.mesh_tool.cut_obj = Some(d.id);
                    app.mesh_tool.cut_cam = Some(*cv);
                    app.mesh_tool.cut_cams.push(*cv);
                    app.mesh_tool.cut.push(c);
                }
            }
            return;
        }
    }
    if !resp.clicked_by(egui::PointerButton::Primary) {
        return;
    }
    let Some((id, c)) = hover else {
        // a click off the mesh completes the cut
        multi_cut_complete(app);
        return;
    };
    if ctrl && !loop_mode {
        // Ctrl+click on an edge inserts an edge loop (Ctrl+Shift snaps it to Snap Step %)
        if let Some((a, b, t)) = c.edge {
            app.s.checkpoint("insert edge loop");
            let mut p = Params::new();
            p.insert("edge".into(), json!([a, b]));
            p.insert("t".into(), json!(t));
            p.insert("multiple".into(), json!(1));
            p.insert("smoothingAngle".into(), json!(app.mesh_opts.cut_smoothing_angle));
            p.insert("subdivision".into(), json!(app.mesh_opts.cut_subdivisions));
            p.insert("insertWithEdgeFlow".into(), json!(app.mesh_opts.cut_edge_flow));
            p.insert("adjustEdgeFlow".into(), json!(app.mesh_opts.cut_edge_flow_value));
            app.s.apply_op(&id, "polySplitRing", p, app.history_on);
        }
        return;
    }
    if app.mesh_tool.cut_obj.as_ref().is_some_and(|o| *o != id) {
        return;
    }
    if app.mesh_tool.cut.is_empty() {
        app.mesh_tool.cut_vp = Some(idx);
    }
    app.mesh_tool.cut_obj = Some(id.clone());
    app.mesh_tool.cut_cam = Some(*cv);
    // Maya: a cut must start on a vertex/edge, so starting on a face also selects its closest
    // vertex as the first cut point. Face clicks later in the cut add just the interior point.
    if c.face.is_some() && app.mesh_tool.cut.is_empty() {
        if let Some(anchor) = c.anchor {
            let w = world_verts_of(&app.s, &id);
            if let Some(a) = w.get(anchor as usize).copied() {
                app.mesh_tool.cut.push(CutPt { vertex: Some(anchor), edge: None, w: a, face: None, anchor: None });
                app.mesh_tool.cut_cams.push(*cv);
            }
        }
    }
    app.mesh_tool.cut.push(c);
    app.mesh_tool.cut_cams.push(*cv);
}

// ---------------------------------------------------------------- target weld

fn target_weld(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    let objs = meshes(app);
    if let Some((id, src)) = app.mesh_tool.weld.clone() {
        let ws = world_verts(app, &id);
        let q = resp.interact_pointer_pos().or(resp.hover_pos());
        let tgt = q.and_then(|q| pick_vertex(app, idx, cv, rect, q, std::slice::from_ref(&id), 10.0)).filter(|t| t.1 != src);
        let end = tgt.as_ref().map(|t| t.2).unwrap_or(ws[src as usize]);
        line(painter, cv, rect, &[ws[src as usize], end], false, YELLOW);
        dot(painter, cv, rect, ws[src as usize], 7.0, BLUE);
        if let Some(t) = &tgt {
            dot(painter, cv, rect, t.2, 9.0, RED);
        }
        if resp.drag_stopped() || !resp.is_pointer_button_down_on() {
            app.mesh_tool.weld = None;
            if let Some((_, ti, _, _)) = tgt {
                let pm = app.s.node(&id).unwrap().mesh().unwrap().mesh.clone();
                let d = pm.v[ti as usize] - pm.v[src as usize];
                app.s.checkpoint("target weld");
                let mut p = Params::new();
                p.insert("verts".into(), json!([src]));
                p.insert("deltas".into(), json!([d.to_array()]));
                app.s.apply_op(&id, "polyTweak", p, app.history_on);
                let mut p = Params::new();
                p.insert("verts".into(), json!([src, ti]));
                p.insert("threshold".into(), json!(1e-4));
                app.s.apply_op(&id, "polyMergeVert", p, app.history_on);
                app.s.comp.remove(&id);
                let n = app.s.name_of(&id);
                app.echo(format!("polyMergeVertex -d 0.0001 -am 1 -ch 1 {n}.vtx[{src}] {n}.vtx[{ti}];"));
            }
        }
        return;
    }
    let hover = resp.hover_pos().and_then(|p| pick_vertex(app, idx, cv, rect, p, &objs, 10.0));
    if let Some(h) = &hover {
        dot(painter, cv, rect, h.2, 9.0, RED);
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            if let Some((id, i, _, _)) = pick_vertex(app, idx, cv, rect, p - resp.drag_delta(), &objs, 10.0) {
                app.mesh_tool.weld = Some((id, i));
            }
        }
    }
}

// ---------------------------------------------------------------- sculpt

fn ring(painter: &egui::Painter, cv: &CamView, rect: Rect, c: DVec3, n: DVec3, r: f64) {
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let pts: Vec<DVec3> = (0..=32).map(|i| {
        let a = std::f64::consts::TAU * i as f64 / 32.0;
        c + (u * a.cos() + v * a.sin()) * r
    }).collect();
    line(painter, cv, rect, &pts, false, RED);
}

fn sculpt_targets(app: &IncaApp) -> Vec<String> {
    app.s.all_dag(false).into_iter().filter(|i| app.s.is_visible(i) && app.s.node(i).is_some_and(|n| n.mesh().is_some())).collect()
}

fn sculpt(app: &mut IncaApp, resp: &egui::Response, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    let size = app.mesh_opts.size;
    let objs = sculpt_targets(app);
    let q = resp.interact_pointer_pos().or(resp.hover_pos());
    // aim at the surface the user sees, which is the smoothed one when the preview is on
    let hit = q.and_then(|q| hit_mesh_on(app, cv, rect, q, &objs, true));
    if let Some((_, w, n)) = &hit {
        ring(painter, cv, rect, *w, *n, size);
    }
    let mods = resp.ctx.input(|i| i.modifiers);
    if resp.drag_started_by(egui::PointerButton::Primary) || resp.clicked_by(egui::PointerButton::Primary) {
        if let Some((id, w, _)) = &hit {
            // the stroke edits the cage; Smooth Mesh Preview stays on and follows it, since every
            // stroke step bumps the node's rev and the smooth display re-subdivides (#44)
            let orig = Arc::clone(&app.s.node(id).unwrap().mesh().unwrap().mesh);
            let brush = if mods.shift { 1 } else { app.mesh_opts.brush };
            let grab = (BRUSHES[brush] == "grab").then(|| (*w, vec![]));
            app.mesh_tool.sculpt = Some(SculptStroke { id: id.clone(), orig, touched: HashSet::new(), brush, sign: if mods.ctrl || mods.command { -1.0 } else { 1.0 }, grab });
        }
    }
    let Some(st) = app.mesh_tool.sculpt.as_mut() else { return };
    let id = st.id.clone();
    let wm = app.s.world_matrix(&id);
    let inv = wm.inverse();
    if BRUSHES[st.brush] == "grab" {
        if let (Some(q), Some((start, _))) = (q, st.grab.clone()) {
            // drag in the view plane through the grab point
            let ray = cv.ray(q, rect);
            let nrm = if cv.ortho { -cv.fwd } else { (cv.eye - start).normalize() };
            let denom = ray.dir.dot(nrm);
            if denom.abs() > 1e-9 {
                let t = (start - ray.origin).dot(nrm) / denom;
                let delta = ray.at(t) - start;
                stroke(app, &wm, &inv, start, nrm, Some(delta));
            }
        }
    } else if let Some((hid, w, n)) = &hit {
        if *hid == id && (resp.dragged() || resp.drag_started() || resp.clicked()) {
            stroke(app, &wm, &inv, *w, *n, None);
        }
    }
    if resp.drag_stopped() || resp.clicked() || !resp.is_pointer_button_down_on() {
        finish_sculpt(app);
    }
}

fn stroke(app: &mut IncaApp, wm: &DMat4, inv: &DMat4, center: DVec3, normal: DVec3, grab_delta: Option<DVec3>) {
    let (size, k, mirror) = (app.mesh_opts.size, app.mesh_opts.strength, app.mesh_opts.mirror);
    let Some(st) = app.mesh_tool.sculpt.as_mut() else { return };
    let Some(m) = app.s.nodes.get_mut(&st.id).and_then(|n| n.mesh_mut()) else { return };
    let pm = Arc::make_mut(&mut m.mesh);
    let c = inv.transform_point3(center);
    let scale = wm.transform_vector3(DVec3::X).length().max(1e-6);
    let rl = size / scale;
    let nrm = inv.transpose().inverse().transform_vector3(normal).normalize_or_zero();
    let nrm = if nrm == DVec3::ZERO { inv.transform_vector3(normal).normalize_or(DVec3::Y) } else { nrm };
    let fall = |d: f64| {
        let t = (1.0 - d / rl).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let brush = BRUSHES[st.brush];
    let ids: Vec<(u32, f64)> = pm.v.iter().enumerate().filter_map(|(i, p)| {
        let d = (*p - c).length();
        (d < rl).then_some((i as u32, d))
    }).collect();
    if brush == "grab" {
        let Some((_, set)) = st.grab.as_mut() else { return };
        if set.is_empty() {
            let c0 = inv.transform_point3(center);
            *set = st.orig.v.iter().enumerate().filter_map(|(i, p)| {
                let d = (*p - c0).length();
                (d < rl).then(|| (i as u32, fall(d)))
            }).collect();
        }
        let ld = inv.transform_vector3(grab_delta.unwrap_or_default());
        for &(i, w) in set.iter() {
            pm.v[i as usize] = st.orig.v[i as usize] + ld * w;
            st.touched.insert(i);
        }
    } else {
        let topo = pm.topo();
        let nbr = |i: u32| -> Vec<u32> {
            topo.vert_edges[i as usize].iter().map(|&e| {
                let (a, b) = topo.edges[e];
                if a == i { b } else { a }
            }).collect()
        };
        let vnormal = |pm: &PolyMesh, i: u32| -> DVec3 {
            topo.vert_faces[i as usize].iter().map(|&f| pm.face_normal(f)).sum::<DVec3>().normalize_or_zero()
        };
        let plane = if brush == "flatten" && !ids.is_empty() { ids.iter().map(|(i, _)| pm.v[*i as usize]).sum::<DVec3>() / ids.len() as f64 } else { DVec3::ZERO };
        let snapshot = pm.v.clone();
        for &(i, d) in &ids {
            let w = fall(d) * k;
            let v = snapshot[i as usize];
            let nv = match brush {
                "sculpt" => v + nrm * (st.sign * w * rl * 0.15),
                "inflate" => v + vnormal(pm, i) * (st.sign * w * rl * 0.12),
                "smooth" | "relax" => {
                    let ns = nbr(i);
                    if ns.is_empty() {
                        continue;
                    }
                    let mut avg = ns.iter().map(|&j| snapshot[j as usize]).sum::<DVec3>() / ns.len() as f64;
                    if brush == "relax" {
                        let n = vnormal(pm, i);
                        avg -= n * (avg - v).dot(n);
                    }
                    v.lerp(avg, (w * 2.0).min(1.0))
                }
                "pinch" => v.lerp(c, st.sign * w * 0.1),
                "flatten" => v - nrm * ((v - plane).dot(nrm) * w),
                _ => v,
            };
            pm.v[i as usize] = nv;
            st.touched.insert(i);
        }
    }
    if mirror {
        // mirror across local X: the vertex at (-x, y, z) in the original mesh follows
        let touched: Vec<u32> = st.touched.iter().copied().collect();
        for i in touched {
            let o = st.orig.v[i as usize];
            let target = DVec3::new(-o.x, o.y, o.z);
            if let Some((j, _)) = st.orig.v.iter().enumerate().map(|(j, q)| (j, (*q - target).length())).filter(|x| x.1 < 1e-3).min_by(|a, b| a.1.total_cmp(&b.1)) {
                if j as u32 != i {
                    let p = pm.v[i as usize];
                    pm.v[j] = DVec3::new(-p.x, p.y, p.z);
                    st.touched.insert(j as u32);
                }
            }
        }
    }
    if let Some(n) = app.s.nodes.get_mut(&st.id) {
        n.rev += 1;
    }
    app.s.rev += 1;
}

/// Commit the stroke as one polyTweak (one undo step), like a component move.
fn finish_sculpt(app: &mut IncaApp) {
    let Some(st) = app.mesh_tool.sculpt.take() else { return };
    let cur = app.s.node(&st.id).and_then(|n| n.mesh()).map(|m| Arc::clone(&m.mesh)).unwrap_or_default();
    let mut verts: Vec<u32> = st.touched.iter().copied().collect();
    verts.sort();
    let deltas: Vec<[f64; 3]> = verts.iter().map(|&v| (cur.v[v as usize] - st.orig.v[v as usize]).to_array()).collect();
    if let Some(m) = app.s.nodes.get_mut(&st.id).and_then(|n| n.mesh_mut()) {
        m.mesh = Arc::clone(&st.orig);
    }
    if verts.is_empty() {
        return;
    }
    app.s.checkpoint("sculpt");
    let mut p = Params::new();
    p.insert("verts".into(), json!(verts));
    p.insert("deltas".into(), json!(deltas));
    app.s.apply_op(&st.id, "polyTweak", p, true);
    app.echo(format!("// sculpt ({}) {} vertices", BRUSHES[st.brush], verts.len()));
}

// ---------------------------------------------------------------- quad draw

#[derive(Clone, Copy, PartialEq)]
enum QuadPick {
    Dot(usize),
    Vert(u32),
}

fn quad_surfaces(app: &IncaApp) -> Vec<String> {
    if let Some(l) = app.live_surface.as_ref().filter(|l| app.s.node(l).is_some()) {
        return vec![l.clone()];
    }
    let t = app.mesh_tool.quad_target.clone();
    sculpt_targets(app).into_iter().filter(|i| Some(i) != t.as_ref()).collect()
}

/// Ray hit on the live surface with the Snap to Backfaces option applied: by default only a
/// camera-facing face can be snapped to; ignoring normals allows reversed/back faces.
fn live_surface_hit(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<(String, DVec3, DVec3)> {
    let id = app.live_surface.clone().filter(|l| app.s.node(l).is_some())?;
    let hit = hit_mesh(app, cv, rect, p, std::slice::from_ref(&id))?;
    if !app.mesh_opts.live_snap_backfaces {
        let view = if cv.ortho { -cv.fwd } else { (cv.eye - hit.1).normalize_or_zero() };
        if hit.2.dot(view) <= 0.0 {
            return None;
        }
    }
    Some(hit)
}

/// Offset a point off the live surface by the Surface Offset option (or a small fallback to
/// avoid z-fighting). With Snap to Backfaces the offset ignores reversed normals and goes
/// toward the camera side.
fn offset_off_surface(app: &IncaApp, id: &str, w: DVec3, n: DVec3, cv: &CamView, fallback: f64) -> DVec3 {
    let is_live = app.live_surface.as_deref() == Some(id);
    let dist = if is_live && app.mesh_opts.live_surface_offset_on {
        app.mesh_opts.live_surface_offset
    } else {
        fallback
    };
    if dist == 0.0 {
        return w;
    }
    let mut dir = n;
    if is_live && app.mesh_opts.live_snap_backfaces {
        let view = if cv.ortho { -cv.fwd } else { (cv.eye - w).normalize_or_zero() };
        if dir.dot(view) < 0.0 {
            dir = -dir;
        }
    }
    w + dir * dist
}

/// A point on the live surface, nudged off it so new faces don't z-fight.
fn surface_point(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<DVec3> {
    let (id, w, n) = if app.live_surface.as_ref().is_some_and(|l| app.s.node(l).is_some()) {
        live_surface_hit(app, cv, rect, p)?
    } else {
        hit_mesh(app, cv, rect, p, &quad_surfaces(app))?
    };
    let fallback = app.s.world_bbox(&id).size().length() * 0.003;
    Some(offset_off_surface(app, &id, w, n, cv, fallback))
}

fn quad_candidates(app: &IncaApp) -> Vec<(QuadPick, DVec3)> {
    let mut out: Vec<(QuadPick, DVec3)> = app.mesh_tool.dots.iter().enumerate().map(|(i, w)| (QuadPick::Dot(i), *w)).collect();
    if let Some(t) = &app.mesh_tool.quad_target {
        out.extend(world_verts(app, t).into_iter().enumerate().map(|(i, w)| (QuadPick::Vert(i as u32), w)));
    }
    out
}

fn quad_nearest(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<QuadPick> {
    quad_candidates(app).into_iter().filter_map(|(k, w)| cv.project(w, rect).map(|s| (k, s.distance(p)))).filter(|x| x.1 < 10.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

fn cross2(o: Pos2, a: Pos2, b: Pos2) -> f32 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

/// The smallest convex quad (or triangle) of nearby dots / target vertices around the cursor.
fn quad_region(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<Vec<(QuadPick, DVec3)>> {
    let mut cs: Vec<(QuadPick, DVec3, Pos2)> = quad_candidates(app).into_iter().filter_map(|(k, w)| cv.project(w, rect).map(|s| (k, w, s))).collect();
    cs.sort_by(|a, b| a.2.distance(p).total_cmp(&b.2.distance(p)));
    cs.truncate(8);
    if cs.len() < 3 {
        return None;
    }
    let mut best: Option<(f32, Vec<usize>)> = None;
    let mut consider = |set: Vec<usize>| {
        let c = set.iter().fold(vec2(0.0, 0.0), |a, &i| a + cs[i].2.to_vec2()) / set.len() as f32;
        let mut ord = set.clone();
        ord.sort_by(|&a, &b| (cs[a].2.y - c.y).atan2(cs[a].2.x - c.x).total_cmp(&(cs[b].2.y - c.y).atan2(cs[b].2.x - c.x)));
        let poly: Vec<Pos2> = ord.iter().map(|&i| cs[i].2).collect();
        let n = poly.len();
        let mut sgn = 0.0f32;
        for i in 0..n {
            let cr = cross2(poly[i], poly[(i + 1) % n], poly[(i + 2) % n]);
            if cr.abs() < 1e-3 || (sgn != 0.0 && cr.signum() != sgn) {
                return;
            }
            sgn = cr.signum();
        }
        if !viewport::in_polygon(&poly, p) {
            return;
        }
        if (0..cs.len()).any(|i| !set.contains(&i) && viewport::in_polygon(&poly, cs[i].2)) {
            return;
        }
        let area: f32 = (0..n).map(|i| cross2(poly[0], poly[i], poly[(i + 1) % n])).sum::<f32>().abs();
        // prefer quads
        let score = area * if n == 4 { 0.5 } else { 1.0 };
        if best.as_ref().is_none_or(|b| score < b.0) {
            best = Some((score, ord));
        }
    };
    let m = cs.len();
    for a in 0..m {
        for b in a + 1..m {
            for c in b + 1..m {
                consider(vec![a, b, c]);
                for d in c + 1..m {
                    consider(vec![a, b, c, d]);
                }
            }
        }
    }
    best.map(|(_, ord)| ord.into_iter().map(|i| (cs[i].0, cs[i].1)).collect())
}

/// Add a face to the Quad Draw target mesh (created on first use), consuming dots.
fn quad_add_face(app: &mut IncaApp, region: Vec<(QuadPick, DVec3)>, cv: &CamView) {
    app.s.checkpoint("quad draw");
    let tid = match app.mesh_tool.quad_target.clone().filter(|t| app.s.node(t).is_some()) {
        Some(t) => t,
        None => {
            let id = app.s.create_mesh_from(PolyMesh::new(vec![], vec![]), "polySurface1", None, None);
            app.mesh_tool.quad_target = Some(id.clone());
            id
        }
    };
    let inv = app.s.world_matrix(&tid).inverse();
    let mut pm = PolyMesh::clone(&app.s.node(&tid).unwrap().mesh().unwrap().mesh);
    let mut used_dots = vec![];
    let mut face: Vec<u32> = vec![];
    for (k, w) in &region {
        match k {
            QuadPick::Vert(i) => face.push(*i),
            QuadPick::Dot(d) => {
                pm.v.push(inv.transform_point3(*w));
                face.push((pm.v.len() - 1) as u32);
                used_dots.push(*d);
            }
        }
    }
    // face the camera
    let pts: Vec<DVec3> = region.iter().map(|r| r.1).collect();
    let n = inca_core::mesh::newell(&pts);
    let toward = if cv.ortho { -cv.fwd } else { cv.eye - pts[0] };
    if n.dot(toward) < 0.0 {
        face.reverse();
    }
    pm.add_face(face, None, None);
    used_dots.sort();
    for d in used_dots.into_iter().rev() {
        app.mesh_tool.dots.remove(d);
    }
    app.s.bake_mesh(&tid, pm);
}

fn quad_draw(app: &mut IncaApp, resp: &egui::Response, cv: &CamView, rect: Rect, painter: &egui::Painter) {
    let mods = resp.ctx.input(|i| i.modifiers);
    // the live surface defaults to the selected mesh
    if app.live_surface.is_none() {
        if let Some(l) = app.s.lead().cloned().filter(|l| app.s.node(l).is_some_and(|n| n.mesh().is_some_and(|m| !m.mesh.f.is_empty())) && Some(l) != app.mesh_tool.quad_target.as_ref()) {
            app.live_surface = Some(l.clone());
            app.echo(format!("makeLive {};", app.s.name_of(&l)));
        }
    }
    // drawing: dots blue, target vertices yellow, target wire green
    if let Some(t) = &app.mesh_tool.quad_target {
        if let Some(pm) = app.s.node(t).and_then(|n| n.mesh()).map(|m| Arc::clone(&m.mesh)) {
            let w = world_verts(app, t);
            for f in &pm.f {
                let pts: Vec<DVec3> = f.iter().map(|&i| w[i as usize]).collect();
                line(painter, cv, rect, &pts, true, GREEN);
            }
            for p in &w {
                dot(painter, cv, rect, *p, 6.0, YELLOW);
            }
        }
    }
    for d in &app.mesh_tool.dots {
        dot(painter, cv, rect, *d, 8.0, BLUE);
    }
    let hover = resp.hover_pos();
    if let Some(h) = hover.and_then(|p| quad_nearest(app, cv, rect, p)) {
        if let Some((_, w)) = quad_candidates(app).into_iter().find(|c| c.0 == h) {
            dot(painter, cv, rect, w, 11.0, RED);
        }
    }
    let region = (mods.shift && !mods.ctrl).then(|| hover.and_then(|p| quad_region(app, cv, rect, p))).flatten();
    if let Some(r) = &region {
        let pts: Vec<Pos2> = r.iter().filter_map(|x| cv.project(x.1, rect)).collect();
        if pts.len() >= 3 {
            viewport::draw_polygon(painter, &pts, Color32::from_rgba_unmultiplied(92, 255, 92, 70), Some(Stroke::new(1.5, GREEN)));
        }
    }
    // drag a dot / vertex along the surface
    if let Some(k) = app.mesh_tool.quad_drag {
        if let Some(w) = resp.interact_pointer_pos().and_then(|q| surface_point(app, cv, rect, q)) {
            match k {
                QuadPick::Dot(i) => app.mesh_tool.dots[i] = w,
                QuadPick::Vert(i) => {
                    if let Some(t) = app.mesh_tool.quad_target.clone() {
                        let inv = app.s.world_matrix(&t).inverse();
                        if let Some(m) = app.s.nodes.get_mut(&t).and_then(|n| n.mesh_mut()) {
                            Arc::make_mut(&mut m.mesh).v[i as usize] = inv.transform_point3(w);
                        }
                        if let Some(n) = app.s.nodes.get_mut(&t) {
                            n.rev += 1;
                        }
                        app.s.rev += 1;
                    }
                }
            }
        }
        if resp.drag_stopped() || !resp.is_pointer_button_down_on() {
            if let (QuadPick::Vert(_), Some(t)) = (k, app.mesh_tool.quad_target.clone()) {
                let pm = Arc::clone(&app.s.node(&t).unwrap().mesh().unwrap().mesh);
                app.s.bake_mesh(&t, pm);
            }
            app.mesh_tool.quad_drag = None;
        }
        return;
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            if let Some(k) = quad_nearest(app, cv, rect, p - resp.drag_delta()) {
                if let QuadPick::Vert(_) = k {
                    app.s.checkpoint("quad draw: move vertex");
                }
                app.mesh_tool.quad_drag = Some(k);
            }
        }
        return;
    }
    if !resp.clicked_by(egui::PointerButton::Primary) {
        return;
    }
    let Some(p) = resp.interact_pointer_pos() else { return };
    if mods.shift && (mods.ctrl || mods.command) {
        // delete the dot under the cursor
        if let Some(QuadPick::Dot(i)) = quad_nearest(app, cv, rect, p) {
            app.mesh_tool.dots.remove(i);
        }
        return;
    }
    if mods.shift {
        if let Some(r) = region {
            quad_add_face(app, r, cv);
        }
        return;
    }
    if let Some(w) = surface_point(app, cv, rect, p) {
        app.mesh_tool.dots.push(w);
    }
}

/// Enter in Quad Draw: select the result.
pub fn quad_complete(app: &mut IncaApp) {
    app.mesh_tool.dots.clear();
    if let Some(t) = app.mesh_tool.quad_target.take().filter(|t| app.s.node(t).is_some()) {
        app.select_names(&[t], SelMode::Replace);
    }
}

/// Modify > Make Live: toggle the lead mesh as the live surface.
pub fn make_live(app: &mut IncaApp) {
    let lead = app.s.lead().cloned().filter(|l| app.s.node(l).is_some_and(|n| n.mesh().is_some()));
    app.live_surface = if app.live_surface.is_some() && app.live_surface == lead { None } else { lead };
    app.help = match &app.live_surface {
        Some(l) => format!("Live surface: {}", app.s.name_of(l)),
        None => "No live surface".into(),
    };
}

/// Point on the live surface under the cursor (creation tools draw on it).
pub fn live_point(app: &IncaApp, cv: &CamView, rect: Rect, p: Pos2) -> Option<DVec3> {
    let (id, w, n) = live_surface_hit(app, cv, rect, p)?;
    Some(offset_off_surface(app, &id, w, n, cv, 0.0))
}

/// One labeled row inside the narrow Tool Settings dock. The control area gets an explicit
/// width so sliders and buttons do not widen the dock or clip at its right edge.
fn setting_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui, f32)) {
    let row_w = ui.available_width();
    let label_w = (row_w * 0.40).clamp(76.0, 108.0);
    let ctl_w = (row_w - label_w - 10.0).max(60.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(label_w, 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(egui::Label::new(label).selectable(false));
        });
        ui.allocate_ui_with_layout(egui::vec2(ctl_w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_max_width(ctl_w);
            add(ui, ctl_w);
        });
    });
}

fn slider_width(w: f32, reserved: f32) -> f32 {
    (w - reserved).max(36.0)
}

/// Maya's Cut / Insert Edge Loop Tool options shared by Multi-Cut and Insert Edge Loop.
fn cut_tool_options(ui: &mut egui::Ui, o: &mut MeshToolOpts, edge_flow_ok: bool) {
    setting_row(ui, "Smoothing Angle", |ui, w| {
        let vw = 46.0;
        ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.cut_smoothing_angle).range(0.0..=180.0).speed(1.0).max_decimals(0));
        ui.spacing_mut().slider_width = slider_width(w, vw + 6.0);
        ui.add(egui::Slider::new(&mut o.cut_smoothing_angle, 0.0..=180.0).show_value(false));
    });
    setting_row(ui, "Edge Flow", |ui, _| {
        let r = ui.add_enabled_ui(edge_flow_ok, |ui| ui.checkbox(&mut o.cut_edge_flow, "")).response;
        if !edge_flow_ok {
            r.on_disabled_hover_text("Edge Flow is disabled with multiple edge loops");
        }
    });
    setting_row(ui, "", |ui, w| {
        let vw = 52.0;
        ui.add_enabled_ui(edge_flow_ok && o.cut_edge_flow, |ui| {
            ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.cut_edge_flow_value).range(-1000.0..=1000.0).speed(0.01).fixed_decimals(4));
            let mut s = o.cut_edge_flow_value.clamp(0.0, 1.0);
            ui.spacing_mut().slider_width = slider_width(w, vw + 6.0);
            if ui.add(egui::Slider::new(&mut s, 0.0..=1.0).show_value(false)).changed() {
                o.cut_edge_flow_value = s;
            }
        });
    });
    setting_row(ui, "Subdivisions", |ui, w| {
        let vw = 42.0;
        ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.cut_subdivisions).range(1..=100000).speed(1.0));
        let mut s = o.cut_subdivisions.min(10) as i32;
        ui.spacing_mut().slider_width = slider_width(w, vw + 6.0);
        if ui.add(egui::Slider::new(&mut s, 1..=10).show_value(false)).changed() {
            o.cut_subdivisions = s.max(1) as u32;
        }
    });
}

/// Live Constraint Options shared by Multi-Cut and Quad Draw.
fn live_constraint_options(ui: &mut egui::Ui, o: &mut MeshToolOpts) {
    setting_row(ui, "Wireframe Overlay", |ui, _| {
        ui.checkbox(&mut o.live_wire_overlay, "");
        ui.add_enabled_ui(o.live_wire_overlay, |ui| {
            crate::panels::color_edit(ui, egui::Id::new("mc_lc_wire"), &mut o.live_wire_color);
        });
    });
    setting_row(ui, "Mesh Color", |ui, _| {
        ui.checkbox(&mut o.live_mesh_color_on, "");
        ui.add_enabled_ui(o.live_mesh_color_on, |ui| {
            crate::panels::color_edit(ui, egui::Id::new("mc_lc_mesh"), &mut o.live_mesh_color);
        });
    });
    setting_row(ui, "Mesh Alpha", |ui, w| {
        let vw = 52.0;
        ui.checkbox(&mut o.live_mesh_alpha_on, "");
        ui.add_enabled_ui(o.live_mesh_alpha_on, |ui| {
            ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.live_mesh_alpha).range(0.0..=1.0).speed(0.01).fixed_decimals(4));
            ui.spacing_mut().slider_width = slider_width(w, vw + 26.0);
            ui.add(egui::Slider::new(&mut o.live_mesh_alpha, 0.0..=1.0).show_value(false));
        });
    });
    setting_row(ui, "Surface Offset", |ui, w| {
        let vw = 52.0;
        ui.checkbox(&mut o.live_surface_offset_on, "");
        ui.add_enabled_ui(o.live_surface_offset_on, |ui| {
            ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.live_surface_offset).range(-100.0..=100.0).speed(0.01).fixed_decimals(4));
            let mut s = o.live_surface_offset.clamp(0.0, 0.1);
            ui.spacing_mut().slider_width = slider_width(w, vw + 26.0);
            if ui.add(egui::Slider::new(&mut s, 0.0..=0.1).show_value(false)).changed() {
                o.live_surface_offset = s;
            }
        });
    });
    setting_row(ui, "Snap to Backfaces", |ui, _| {
        ui.checkbox(&mut o.live_snap_backfaces, "");
    });
}

/// Tool Settings rows for the mesh tools.
pub fn settings(app: &mut IncaApp, ui: &mut egui::Ui) {
    let mut slice_axis: Option<usize> = None;
    let o = &mut app.mesh_opts;
    match app.tool {
        Tool::EdgeLoop => {
            ui.horizontal(|ui| {
                ui.label("Number of edge loops");
                ui.add(egui::Slider::new(&mut o.edge_loops, 1..=20));
            });
            if crate::theme::fold(ui, "Cut / Insert Edge Loop Tool") {
                let edge_flow_ok = o.edge_loops <= 1;
                cut_tool_options(ui, o, edge_flow_ok);
            }
        }
        Tool::Sculpt => {
            ui.horizontal(|ui| {
                ui.label("Brush");
                egui::ComboBox::from_id_salt("brush").selected_text(cap(BRUSHES[o.brush])).show_ui(ui, |ui| {
                    for (i, b) in BRUSHES.iter().enumerate() {
                        ui.selectable_value(&mut o.brush, i, cap(b));
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Size (world)");
                ui.add(egui::Slider::new(&mut o.size, 0.05..=10.0).logarithmic(true));
            });
            ui.horizontal(|ui| {
                ui.label("Strength");
                ui.add(egui::Slider::new(&mut o.strength, 0.0..=1.0));
            });
            ui.checkbox(&mut o.mirror, "Mirror X");
            ui.label(egui::RichText::new("Ctrl inverts, Shift smooths").color(crate::theme::TEXT_DIM));
        }
        Tool::MultiCut => {
            let mut reset = false;
            let head_w = ui.available_width();
            ui.allocate_ui_with_layout(egui::vec2(head_w, 20.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset Tool").on_hover_text("Reset Multi-Cut settings").clicked() {
                    reset = true;
                }
            });
            if reset {
                o.cut_snap_step = default_cut_snap_step();
                o.cut_smoothing_angle = default_cut_smoothing_angle();
                o.cut_subdivisions = default_cut_subdivisions();
                o.cut_edge_flow = false;
                o.cut_edge_flow_value = default_cut_edge_flow_value();
                o.cut_ignore_backfaces = false;
                o.cut_delete_faces = false;
                o.cut_extract_faces = false;
                o.cut_extract_offset = default_cut_extract_offset();
                o.live_wire_overlay = true;
                o.live_wire_color = default_live_wire_color();
                o.live_mesh_color_on = true;
                o.live_mesh_color = default_live_mesh_color();
                o.live_mesh_alpha_on = true;
                o.live_mesh_alpha = default_live_mesh_alpha();
                o.live_surface_offset_on = false;
                o.live_surface_offset = 0.0;
                o.live_snap_backfaces = false;
                o.cut_colors = CutColors::default();
            }
            setting_row(ui, "Snap Step %", |ui, w| {
                let vw = 42.0;
                ui.add_sized([vw, 18.0], egui::DragValue::new(&mut o.cut_snap_step).range(1..=90).speed(1.0));
                ui.spacing_mut().slider_width = slider_width(w, vw + 6.0);
                ui.add(egui::Slider::new(&mut o.cut_snap_step, 1..=90).show_value(false));
            });
            if crate::theme::fold(ui, "Cut / Insert Edge Loop Tool") {
                cut_tool_options(ui, o, true);
            }
            if crate::theme::fold(ui, "Slice Tool") {
                setting_row(ui, "Ignore Backfaces", |ui, _| {
                    ui.checkbox(&mut o.cut_ignore_backfaces, "");
                });
                setting_row(ui, "Delete Faces", |ui, _| {
                    if ui.checkbox(&mut o.cut_delete_faces, "").changed() && o.cut_delete_faces {
                        o.cut_extract_faces = false;
                    }
                });
                setting_row(ui, "Extract Faces", |ui, _| {
                    if ui.checkbox(&mut o.cut_extract_faces, "").changed() && o.cut_extract_faces {
                        o.cut_delete_faces = false;
                    }
                });
                setting_row(ui, "", |ui, w| {
                    let fw = ((w - 16.0) / 3.0).max(24.0);
                    ui.add_enabled_ui(o.cut_extract_faces, |ui| {
                        for i in 0..3 {
                            ui.add_sized([fw, 18.0], egui::DragValue::new(&mut o.cut_extract_offset[i]).speed(0.01).fixed_decimals(4));
                        }
                    });
                });
                setting_row(ui, "Slice Along Plane", |ui, w| {
                    let bw = ((w - 16.0) / 3.0).max(24.0);
                    for (i, l) in ["YZ", "ZX", "XY"].iter().enumerate() {
                        if ui.add_sized([bw, 18.0], egui::Button::new(*l)).on_hover_text("Slice selected meshes through their center along this world plane").clicked() {
                            slice_axis = Some(i);
                        }
                    }
                });
                ui.add(egui::Label::new(egui::RichText::new("Active: view-aligned slice line; Shift snaps angle to 10° steps.").small().color(crate::theme::TEXT_DIM)).wrap());
            }
            if crate::theme::fold(ui, "Color Settings") {
                setting_row(ui, "Line", |ui, _| {
                    crate::panels::color_edit(ui, egui::Id::new("mc_color_line"), &mut o.cut_colors.line);
                });
                setting_row(ui, "Edge Point", |ui, _| {
                    crate::panels::color_edit(ui, egui::Id::new("mc_color_edge"), &mut o.cut_colors.edge);
                });
                setting_row(ui, "Vertex Point", |ui, _| {
                    crate::panels::color_edit(ui, egui::Id::new("mc_color_vertex"), &mut o.cut_colors.vertex);
                });
                setting_row(ui, "Face Point", |ui, _| {
                    crate::panels::color_edit(ui, egui::Id::new("mc_color_face"), &mut o.cut_colors.face);
                });
            }
            if crate::theme::fold(ui, "Live Constraint Options") {
                live_constraint_options(ui, o);
            }
            if crate::theme::fold(ui, "Keyboard/Mouse Shortcuts") {
                let shortcuts: &[(&str, &str)] = &[
                    ("LMB:", "Click to drop a cut point or drag an existing point"),
                    ("Ctrl + LMB:", "Insert edge loop"),
                    ("Ctrl + MMB:", "Insert centered edge loop"),
                    ("Shift + LMB:", "Click an edge for its midpoint, drag along an edge to snap to Snap Step %"),
                    ("Ctrl + Shift + LMB:", "Snap loop before cuts; constrain to the loop-cut path during a cut"),
                    ("MMB click:", "Place first / second slice point (two clicks define the slice line)"),
                    ("MMB drag:", "Quick slice on release"),
                    ("Shift + MMB:", "Snap MMB slice line angle to 10° steps"),
                    ("Shift + LMB drag:", "Draw an editable slice line"),
                    ("MMB hold:", "Move the whole slice line after two clicks"),
                    ("Backspace / Del:", "Remove last cut point or cancel a pending slice point"),
                    ("Enter / RMB:", "Complete the cut or commit the slice line"),
                    ("Esc:", "Cancel the tool"),
                    ("Ctrl + Shift + RMB:", "Open the Multi-Cut marking menu"),
                ];
                for (key, desc) in shortcuts {
                    ui.add(egui::Label::new(format!("{key}  {desc}")).wrap());
                }
            }
        }
        Tool::QuadDraw => {
            ui.label("Click to place dots on the live surface, Shift+click fills the quad around the cursor, drag a dot or vertex to slide it, Ctrl+Shift+click deletes a dot. Enter selects the result.");
            if ui.button("Clear dots").clicked() {
                app.mesh_tool.dots.clear();
            }
            if crate::theme::fold(ui, "Live Constraint Options") {
                live_constraint_options(ui, o);
            }
        }
        _ => {}
    }
    if let Some(axis) = slice_axis {
        slice_along_axis(app, axis);
    }
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app(ctx: &egui::Context) -> IncaApp {
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        IncaApp::new(&cc)
    }

    /// An app with one cube under the Multi-Cut tool, the persp view and its rect.
    fn cube_scene(ctx: &egui::Context) -> (IncaApp, String, CamView, Rect) {
        let mut app = test_app(ctx);
        let cube = app.s.create_mesh("polyCube", &Params::new(), None);
        for a in ["sx", "sy", "sz"] {
            app.s.set_attr_f(&cube, a, 12.0);
        }
        app.s.select(std::slice::from_ref(&cube), SelMode::Replace);
        app.tool = Tool::MultiCut;
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let persp = app.s.find("persp").unwrap();
        let cv = viewport::cam_view(&app.s, &persp, [rect.width(), rect.height()]);
        (app, cube, cv, rect)
    }

    /// Display > Polygons > Soft/Hard Edges toggles the display on the selected meshes only, and
    /// the menu lists it in place of the Soften/Harden Edge commands (#37).
    #[test]
    fn soft_hard_edges_toggles_on_the_selected_meshes() {
        let ctx = egui::Context::default();
        let (mut app, cube, _, _) = cube_scene(&ctx);
        let other = app.s.create_mesh("polySphere", &Params::new(), None);
        app.s.select(std::slice::from_ref(&cube), SelMode::Replace);
        app.action("toggleSoftHardEdges");
        assert!(app.overlay_softhard.contains(&cube) && !app.overlay_softhard.contains(&other));
        assert!(app.overlay_border.is_empty() && app.overlay_normals.is_empty());
        app.action("toggleSoftHardEdges");
        assert!(app.overlay_softhard.is_empty());
        let polys: Vec<&str> = crate::menus::common("Display")
            .into_iter()
            .find_map(|m| match m {
                crate::menus::M::Sub("Polygons", items) => Some(items.into_iter().filter_map(|i| if let crate::menus::M::A(a) = i { Some(a) } else { None }).collect()),
                _ => None,
            })
            .expect("Display > Polygons");
        assert!(polys.contains(&"toggleSoftHardEdges"), "{polys:?}");
        assert!(!polys.contains(&"softenEdge") && !polys.contains(&"hardenEdge"), "{polys:?}");
    }

    /// #39: the HUD / Mesh Info counts shared UVs like Maya: a cube has 14, not 24.
    #[test]
    fn poly_count_hud_counts_shared_uvs() {
        let ctx = egui::Context::default();
        let (mut app, cube, _, _) = cube_scene(&ctx);
        assert_eq!(app.node_stats(&cube), Some([8, 12, 6, 12, 14]));
    }

    /// A screen point `frac` of the way along the edge `pick_edge` finds there, with that edge.
    fn point_on_edge(app: &mut IncaApp, cube: &str, cv: &CamView, rect: Rect, frac: f32) -> (Pos2, u32, u32) {
        let pm = app.s.node(cube).unwrap().mesh().unwrap().mesh.clone();
        let w = world_verts(app, cube);
        for &(a, b) in &pm.topo().edges {
            let (Some(sa), Some(sb)) = (cv.project(w[a as usize], rect), cv.project(w[b as usize], rect)) else { continue };
            if !rect.contains(sa) || !rect.contains(sb) || sa.distance(sb) < 80.0 {
                continue;
            }
            let p = sa + (sb - sa) * frac;
            // use an edge whose point under the cursor isn't nearer to another edge
            if let Some(e) = pick_edge(app, 0, cv, rect, p, &[cube.to_string()]) {
                if (e.a, e.b) == (a, b) {
                    return (p, a, b);
                }
            }
        }
        panic!("no clearly visible edge");
    }

    fn midpoint(app: &IncaApp, cube: &str, a: u32, b: u32) -> DVec3 {
        let w = world_verts(app, cube);
        (w[a as usize] + w[b as usize]) * 0.5
    }

    /// A screen point on a visible face, and that face.
    fn point_on_face(app: &mut IncaApp, cube: &str, cv: &CamView, rect: Rect) -> (Pos2, usize) {
        let pm = app.s.node(cube).unwrap().mesh().unwrap().mesh.clone();
        let wm = app.s.world_matrix(cube);
        let vp = app.vps[0].clone();
        for f in 0..pm.f.len() {
            let Some(p) = cv.project(wm.transform_point3(pm.face_center(f)), rect) else { continue };
            if !rect.contains(p) {
                continue;
            }
            if let Some((id, crate::viewport::Comp::F(g))) = crate::viewport::pick_best_component(&app.s, &vp, cv, &app.s.hilite(), inca_core::scene::CompMode::Face, p, &mut app.mesh_cache) {
                if id == cube && g == f {
                    return (p, f);
                }
            }
        }
        panic!("no visible face");
    }

    /// Move the OS cursor without clicking, so `ctx.pointer_hover_pos()` sees it.
    fn set_cursor(ctx: &egui::Context, rect: Rect, p: Pos2) {
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(rect);
        raw.events = vec![egui::Event::PointerMoved(p)];
        let mut out = ctx.run_ui(raw, |_| {});
        out.textures_delta.clear();
    }

    /// Two clearly visible edges and a point on each, far enough apart to tell them apart.
    fn two_visible_edges(app: &mut IncaApp, cube: &str, cv: &CamView, rect: Rect) -> ((Pos2, u32, u32), (Pos2, u32, u32)) {
        let pm = app.s.node(cube).unwrap().mesh().unwrap().mesh.clone();
        let w = world_verts(app, cube);
        let mut found: Vec<(Pos2, u32, u32)> = vec![];
        for &(a, b) in &pm.topo().edges {
            let (Some(sa), Some(sb)) = (cv.project(w[a as usize], rect), cv.project(w[b as usize], rect)) else { continue };
            if !rect.contains(sa) || !rect.contains(sb) || sa.distance(sb) < 80.0 {
                continue;
            }
            let p = sa + (sb - sa) * 0.3;
            if let Some(e) = pick_edge(app, 0, cv, rect, p, &[cube.to_string()]) {
                if (e.a, e.b) == (a, b) && found.iter().all(|f| f.0.distance(p) > 30.0) {
                    found.push((p, a, b));
                    if found.len() == 2 {
                        return (found[0], found[1]);
                    }
                }
            }
        }
        panic!("need two clearly visible edges");
    }

    /// A screen point with no edge under it.
    fn empty_spot(app: &mut IncaApp, cube: &str, cv: &CamView, rect: Rect) -> Pos2 {
        for y in (20..580).step_by(20) {
            for x in (20..780).step_by(20) {
                let p = Pos2::new(x as f32, y as f32);
                if pick_edge(app, 0, cv, rect, p, &[cube.to_string()]).is_none() {
                    return p;
                }
            }
        }
        panic!("no empty spot");
    }

    /// Drive an MMB press, a move while held, then release, with real egui frames.
    fn mmb_drag(ctx: &egui::Context, app: &mut IncaApp, cv: &CamView, rect: Rect, from: Pos2, to: Pos2, modifiers: egui::Modifiers, t0: f64) {
        // A real drag arrives as several move events; the line must keep following the pointer.
        let mid = from + (to - from) * 0.2;
        let frames = [
            vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(from)],
            vec![egui::Event::PointerButton { pos: from, button: egui::PointerButton::Middle, pressed: true, modifiers }],
            vec![egui::Event::PointerMoved(mid)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerButton { pos: to, button: egui::PointerButton::Middle, pressed: false, modifiers }],
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        ];
        for (i, events) in frames.into_iter().enumerate() {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t0 + i as f64 * 0.05);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("multi-cut drag test"), egui::Sense::click_and_drag());
                let painter = ui.painter().clone();
                multi_cut(app, 0, &resp, cv, rect, &painter);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn middle_pick_cuts_the_edge_at_its_midpoint() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.2);
        // a plain pick stays where the cursor is
        let (_, c) = cut_pick(&mut app, 0, &cv, rect, p, false, false).unwrap();
        let (_, _, t) = c.edge.unwrap();
        assert!((t - 0.2).abs() < 0.05, "plain pick t = {t}");
        // the middle button puts it exactly halfway, also in world space
        let (id, c) = cut_pick(&mut app, 0, &cv, rect, p, false, true).unwrap();
        assert_eq!(id, cube);
        assert_eq!(c.edge, Some((a, b, 0.5)));
        assert!(c.w.distance(midpoint(&app, &cube, a, b)) < 1e-12);
        // Shift's 10% steps don't move it off the midpoint
        let (_, c) = cut_pick(&mut app, 0, &cv, rect, p, true, true).unwrap();
        assert_eq!(c.edge, Some((a, b, 0.5)));
    }

    #[test]
    fn middle_pick_next_to_a_vertex_still_takes_the_edge_midpoint() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, a, _) = point_on_edge(&mut app, &cube, &cv, rect, 0.5);
        let w = world_verts(&app, &cube);
        let sa = cv.project(w[a as usize], rect).unwrap();
        // 3 px from vertex a, along the edge: a plain pick snaps to the vertex
        let near = sa + (p - sa).normalized() * 3.0;
        let (_, c) = cut_pick(&mut app, 0, &cv, rect, near, false, false).unwrap();
        assert!(c.vertex.is_some(), "plain pick should snap to the vertex");
        let (_, c) = cut_pick(&mut app, 0, &cv, rect, near, false, true).unwrap();
        let (ea, eb, t) = c.edge.expect("middle pick should take the edge");
        assert_eq!(t, 0.5);
        assert!(c.w.distance(midpoint(&app, &cube, ea, eb)) < 1e-12);
    }

    /// Drive the tool with real egui frames: move, then press and release a button.
    fn click(ctx: &egui::Context, app: &mut IncaApp, cv: &CamView, rect: Rect, p: Pos2, button: egui::PointerButton, modifiers: egui::Modifiers, t0: f64) {
        let frames = [
            vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(p)],
            vec![egui::Event::PointerButton { pos: p, button, pressed: true, modifiers }],
            vec![egui::Event::PointerButton { pos: p, button, pressed: false, modifiers }],
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        ];
        for (i, events) in frames.into_iter().enumerate() {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t0 + i as f64 * 0.05);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("multi-cut test"), egui::Sense::click_and_drag());
                let painter = ui.painter().clone();
                multi_cut(app, 0, &resp, cv, rect, &painter);
            });
            out.textures_delta.clear();
        }
    }

    /// After the first MMB slice click only the second MMB click is accepted; LMB clicks and
    /// further MMB clicks must not add cut points.
    #[test]
    fn pending_mmb_slice_click_blocks_cut_points() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, _, _) = point_on_edge(&mut app, &cube, &cv, rect, 0.2);
        let (p2, _, _) = point_on_edge(&mut app, &cube, &cv, rect, 0.7);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Middle, egui::Modifiers::NONE, 0.0);
        assert!(app.mesh_tool.cut.is_empty(), "first MMB click starts a slice point, not a cut point");
        assert!(app.mesh_tool.slice_click.is_some());
        click(&ctx, &mut app, &cv, rect, p2, egui::PointerButton::Primary, egui::Modifiers::NONE, 1.0);
        assert!(app.mesh_tool.cut.is_empty(), "pending slice mode must block left-click cut points");
        assert!(app.mesh_tool.slice.is_none() && app.mesh_tool.slice_click.is_some());
        click(&ctx, &mut app, &cv, rect, p2, egui::PointerButton::Middle, egui::Modifiers::NONE, 2.0);
        assert!(app.mesh_tool.slice_click.is_none());
        let draft = app.mesh_tool.slice.expect("second MMB click shows the slice line");
        assert!(draft.start.distance(p) < 1.0 && draft.cur.distance(p2) < 1.0);
        assert!(app.mesh_tool.cut.is_empty());
    }

    /// Two-click slice points can be placed outside the mesh, like the MMB drag line.
    #[test]
    fn two_mmb_clicks_can_be_outside_the_mesh() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let p1 = Pos2::new(40.0, 60.0);
        let p2 = Pos2::new(760.0, 540.0);
        click(&ctx, &mut app, &cv, rect, p1, egui::PointerButton::Middle, egui::Modifiers::NONE, 0.0);
        click(&ctx, &mut app, &cv, rect, p2, egui::PointerButton::Middle, egui::Modifiers::NONE, 1.0);
        let draft = app.mesh_tool.slice.expect("two clicks outside the mesh define a slice line");
        assert!(draft.start.distance(p1) < 1.0 && draft.cur.distance(p2) < 1.0);
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len(), before.f.len());
    }

    /// Maya's MMB drag quick-slices as soon as the button is released, even from an edge.
    #[test]
    fn mmb_drag_from_an_edge_quick_slices_on_release() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let ((p, _, _), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        let (_, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        mmb_drag(&ctx, &mut app, &cv, rect, p, p2, egui::Modifiers::NONE, 0.0);
        assert!(app.mesh_tool.cut.is_empty(), "MMB drag must not place a midpoint cut point");
        assert!(app.mesh_tool.slice.is_none() && app.mesh_tool.slice_click.is_none(), "MMB drag cuts on release");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > before.f.len() || after.v.len() > before.v.len(), "MMB drag should slice the mesh");
    }

    /// A plain MMB click on an edge now starts the slice-point mode (no cut point added).
    #[test]
    fn mmb_click_on_edge_starts_slice_point() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let ((p, _, _), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Middle, egui::Modifiers::NONE, 0.0);
        assert!(app.mesh_tool.slice.is_none());
        assert!(app.mesh_tool.cut.is_empty());
        assert!(app.mesh_tool.slice_click.is_some());
    }

    /// Shaded mode must not pick an edge hidden behind the front surface (the Ctrl loop preview
    /// used to sample back edges).
    #[test]
    fn back_edge_is_not_picked_in_shaded_mode() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let w = world_verts(&app, &cube);
        let mut far: Option<((u32, u32), f64, Pos2)> = None;
        for &(a, b) in &pm.topo().edges {
            let (Some(sa), Some(sb)) = (cv.project(w[a as usize], rect), cv.project(w[b as usize], rect)) else { continue };
            if !rect.contains(sa) || !rect.contains(sb) {
                continue;
            }
            let mid = (w[a as usize] + w[b as usize]) * 0.5;
            let depth = cv.depth(mid);
            if far.as_ref().is_none_or(|f| depth > f.1) {
                far = Some(((a, b), depth, sa + (sb - sa) * 0.5));
            }
        }
        let ((a, b), depth, p) = far.expect("a back edge");
        if let Some(hit) = pick_edge(&mut app, 0, &cv, rect, p, &[cube.clone()]) {
            assert!(!((hit.a, hit.b) == (a, b) || (hit.a, hit.b) == (b, a)), "picked the hidden back edge");
            let hit_mid = (w[hit.a as usize] + w[hit.b as usize]) * 0.5;
            assert!(cv.depth(hit_mid) < depth - 1.0, "picked a hidden edge");
        }
    }

    /// Shaded mode must not pick a vertex hidden behind the front surface either.
    #[test]
    fn back_vertex_is_not_picked_in_shaded_mode() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let w = world_verts(&app, &cube);
        let (v, depth, p) = w.iter().enumerate().map(|(i, w)| (i as u32, cv.depth(*w), cv.project(*w, rect).unwrap())).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        if let Some(hit) = pick_vertex(&mut app, 0, &cv, rect, p, &[cube], 8.0) {
            assert_ne!(hit.1, v, "picked the hidden back vertex");
            assert!(cv.depth(w[hit.1 as usize]) < depth - 1.0, "picked a hidden vertex");
        }
    }

    /// In a mesh tool, Delete removes the last point like Backspace instead of deleting the mesh.
    #[test]
    fn delete_removes_the_last_cut_point_instead_of_the_mesh() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let none = egui::Modifiers::NONE;
        assert_eq!(crate::actions::hotkey(egui::Key::Delete, none, &app), Some("deleteSel"));
        let ((p, _, _), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, none, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        assert_eq!(crate::actions::hotkey(egui::Key::Backspace, none, &app), Some("toolUndoPoint"));
        assert_eq!(crate::actions::hotkey(egui::Key::Delete, none, &app), Some("toolUndoPoint"));
    }

    /// If the cut mesh disappears, the floating cut preview is dropped.
    #[test]
    fn deleting_the_cut_mesh_clears_the_preview() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let ((p, _, _), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        assert!(app.mesh_tool.cut_obj.is_some());
        app.s.delete_node(&cube);
        // one frame of the active tool drops the stale points
        click(&ctx, &mut app, &cv, rect, Pos2::new(5.0, 5.0), egui::PointerButton::Primary, egui::Modifiers::NONE, 1.0);
        assert!(app.mesh_tool.cut.is_empty());
        assert!(app.mesh_tool.cut_obj.is_none());
    }

    /// Maya's Delete dissolves the highlighted edge even without selecting it.
    #[test]
    fn delete_dissolves_the_highlighted_edge_without_selecting_it() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.s.set_comp_mode(Some(inca_core::scene::CompMode::Edge));
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        let ((p, _, _), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        set_cursor(&ctx, rect, p);
        let faces = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        assert!(crate::vp_ui::delete_hovered_component(&mut app, &ctx));
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(pm.f.len(), faces - 1, "dissolving an edge merges its two faces");
    }

    /// The same for a highlighted face, which leaves a hole.
    #[test]
    fn delete_removes_the_highlighted_face_without_selecting_it() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.s.set_comp_mode(Some(inca_core::scene::CompMode::Face));
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        let (p, _) = point_on_face(&mut app, &cube, &cv, rect);
        set_cursor(&ctx, rect, p);
        let faces = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        assert!(crate::vp_ui::delete_hovered_component(&mut app, &ctx));
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(pm.f.len(), faces - 1);
    }

    /// Maya does not hover-delete vertices, and a component selection wins over the hover.
    #[test]
    fn hover_delete_skips_vertices_and_active_selections() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.s.set_comp_mode(Some(inca_core::scene::CompMode::Vertex));
        set_cursor(&ctx, rect, rect.center());
        assert!(!crate::vp_ui::delete_hovered_component(&mut app, &ctx));
        // an edge selection must be deleted by the normal action, not by the hover
        app.s.set_comp_mode(Some(inca_core::scene::CompMode::Edge));
        let ((p, a, b), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        app.s.comp.entry(cube.clone()).or_default().e.insert((a.min(b), a.max(b)));
        set_cursor(&ctx, rect, p);
        assert!(!crate::vp_ui::delete_hovered_component(&mut app, &ctx));
    }

    /// A cut between two edges inserts points on the visible edges its screen line crosses.
    #[test]
    fn cut_line_adds_points_on_the_edges_it_crosses() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        let w = world_verts(&app, &cube);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let topo = pm.topo();
        let vp = app.vps[0].clone();
        let mut found: Option<[CutPt; 2]> = None;
        'search: for (i, &(a, b)) in topo.edges.iter().enumerate() {
            for &(c, d) in &topo.edges[i + 1..] {
                let pts = [
                    CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5 , face: None, anchor: None },
                    CutPt { vertex: None, edge: Some((c, d, 0.5)), w: (w[c as usize] + w[d as usize]) * 0.5 , face: None, anchor: None },
                ];
                if expanded_cut(&mut app, &cube, &pts, &[], &cv, &vp).len() > 2 {
                    found = Some(pts);
                    break 'search;
                }
            }
        }
        let pts = found.expect("a cut line crossing an intermediate edge");
        let paths = expanded_cut(&mut app, &cube, &pts, &[], &cv, &vp);
        assert!(paths.len() > 2, "no intermediate points");
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        let list: Vec<serde_json::Value> = paths
            .iter()
            .map(|p| match *p {
                SplitPoint::Vertex(v) => json!({ "vertex": v }),
                SplitPoint::Edge(a, b, t) => json!({ "edge": [a, b], "t": t }),
                SplitPoint::Face(fi, p) => json!({ "face": fi, "point": [p.x, p.y, p.z] }),
            })
            .collect();
        let mut p = Params::new();
        p.insert("points".into(), serde_json::Value::Array(list));
        app.s.apply_op(&cube, "polySplit", p, true);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        assert!(after > before, "cut did not split any face");
    }

    /// Enabling Multi-Cut from object mode enters component mode on the selected mesh.
    #[test]
    fn multi_cut_enters_component_mode_from_object_mode() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let cube = app.s.create_mesh("polyCube", &Params::new(), None);
        app.s.select(std::slice::from_ref(&cube), SelMode::Replace);
        assert!(app.s.comp_mode.is_none());
        app.set_tool(Tool::MultiCut);
        assert!(app.s.comp_mode.is_some(), "Multi-Cut should enter component mode");
        assert!(app.s.hilite().contains(&cube), "the selected mesh should be hilited");
    }

    /// Drive an LMB press, a move while held, then release, with real egui frames.
    fn lmb_drag(ctx: &egui::Context, app: &mut IncaApp, cv: &CamView, rect: Rect, from: Pos2, to: Pos2, modifiers: egui::Modifiers, t0: f64) {
        let mid = from + (to - from) * 0.2;
        let frames = [
            vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(from)],
            vec![egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers }],
            vec![egui::Event::PointerMoved(mid)],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers }],
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        ];
        for (i, events) in frames.into_iter().enumerate() {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t0 + i as f64 * 0.05);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("multi-cut lmb drag test"), egui::Sense::click_and_drag());
                let painter = ui.painter().clone();
                multi_cut(app, 0, &resp, cv, rect, &painter);
            });
            out.textures_delta.clear();
        }
    }

    /// A point on the given edge at `frac`, for dragging tests.
    fn point_on(app: &IncaApp, cube: &str, cv: &CamView, rect: Rect, a: u32, b: u32, frac: f32) -> Pos2 {
        let w = world_verts(app, cube);
        let (sa, sb) = (cv.project(w[a as usize], rect).unwrap(), cv.project(w[b as usize], rect).unwrap());
        sa + (sb - sa) * frac
    }

    #[test]
    fn lmb_drag_slides_the_cut_point_along_the_edge() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p0, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.2);
        let p1 = point_on(&app, &cube, &cv, rect, a, b, 0.7);
        lmb_drag(&ctx, &mut app, &cv, rect, p0, p1, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        let (_, _, t) = app.mesh_tool.cut[0].edge.unwrap();
        assert!((t - 0.7).abs() < 0.05, "slid t = {t}");
    }

    #[test]
    fn shift_click_places_the_midpoint_and_shift_drag_snaps_to_steps() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p0, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.2);
        click(&ctx, &mut app, &cv, rect, p0, egui::PointerButton::Primary, egui::Modifiers::SHIFT, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        assert_eq!(app.mesh_tool.cut[0].edge, Some((a, b, 0.5)));
        app.mesh_tool.cut.clear();
        app.mesh_tool.cut_obj = None;
        app.mesh_tool.cut_vp = None;
        let p1 = point_on(&app, &cube, &cv, rect, a, b, 0.33);
        lmb_drag(&ctx, &mut app, &cv, rect, p0, p1, egui::Modifiers::SHIFT, 1.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        assert_eq!(app.mesh_tool.cut[0].edge, Some((a, b, 0.3)));
    }

    #[test]
    fn older_mesh_tool_prefs_default_snap_step() {
        let old = r#"{"edge_loops":1,"brush":0,"size":1.0,"strength":0.3,"mirror":false}"#;
        let o: MeshToolOpts = serde_json::from_str(old).unwrap();
        assert_eq!(o.cut_snap_step, 10);
        assert_eq!(o.cut_smoothing_angle, 180.0);
        assert_eq!(o.cut_subdivisions, 1);
        assert!(!o.cut_edge_flow);
        assert_eq!(o.cut_edge_flow_value, 1.0);
        assert!(!o.cut_ignore_backfaces && !o.cut_delete_faces && !o.cut_extract_faces);
        assert_eq!(o.cut_extract_offset, [0.5, 0.5, 0.5]);
        assert!(o.live_wire_overlay && o.live_wire_color == [0.0, 0.0, 0.0]);
        assert!(o.live_mesh_color_on && o.live_mesh_color == [0.0, 0.33, 1.0]);
        assert!(o.live_mesh_alpha_on && o.live_mesh_alpha == 0.75);
        assert!(!o.live_surface_offset_on && o.live_surface_offset == 0.0);
        assert!(!o.live_snap_backfaces);
        assert_eq!(o.cut_colors, CutColors::default());
    }

    #[test]
    fn snap_step_percent_controls_increments() {
        assert!((snap_fraction(0.33, 10) - 0.3).abs() < 1e-12);
        assert!((snap_fraction(0.06, 10) - 0.1).abs() < 1e-12);
        assert!((snap_fraction(0.95, 10) - 0.9).abs() < 1e-12);
        assert!((snap_fraction(0.36, 25) - 0.25).abs() < 1e-12);
        assert!((snap_fraction(0.9, 25) - 0.75).abs() < 1e-12);
        assert_eq!(snap_fractions(10).count(), 9);
        let q: Vec<f64> = snap_fractions(25).collect();
        assert_eq!(q.len(), 3);
        assert!((q[0] - 0.25).abs() < 1e-12 && (q[1] - 0.5).abs() < 1e-12 && (q[2] - 0.75).abs() < 1e-12);
    }

    /// Maya: Ctrl+Shift-click inserts an edge loop at Snap Step % increments (10% by default),
    /// not at the edge midpoint.
    #[test]
    fn ctrl_shift_click_inserts_loop_at_snap_step() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.33);
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        let faces = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, both, 0.0);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(pm.f.len(), faces + 4, "a loop around the cube splits 4 faces");
        let w = world_verts(&app, &cube);
        let target = w[a as usize].lerp(w[b as usize], 0.3);
        assert!(w.iter().any(|v| v.distance(target) < 1e-6), "no new vertex at the 30% snap point {target}");
        let mid = w[a as usize].lerp(w[b as usize], 0.5);
        assert!(!w.iter().any(|v| v.distance(mid) < 1e-6), "loop should not be inserted at the midpoint");
    }

    #[test]
    fn ctrl_shift_loop_uses_snap_step_option() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.mesh_opts.cut_snap_step = 25;
        let (p, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.36);
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, both, 0.0);
        let w = world_verts(&app, &cube);
        let target = w[a as usize].lerp(w[b as usize], 0.25);
        assert!(w.iter().any(|v| v.distance(target) < 1e-6), "no new vertex at the 25% snap point {target}");
    }

    /// Maya's Ctrl+Shift loop preview snaps without the black midpoint snap square.
    #[test]
    fn ctrl_shift_loop_preview_has_no_snap_marks() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, _, _) = point_on_edge(&mut app, &cube, &cv, rect, 0.33);
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        let frames = [vec![egui::Event::ModifiersChanged(both), egui::Event::PointerMoved(p)], vec![]];
        let mut out = None;
        for (i, events) in frames.into_iter().enumerate() {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(i as f64 * 0.05);
            raw.events = events;
            out = Some(ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("multi-cut ctrl shift hover test"), egui::Sense::click_and_drag());
                let painter = ui.painter().clone();
                multi_cut(&mut app, 0, &resp, &cv, rect, &painter);
            }));
            out.as_mut().unwrap().textures_delta.clear();
        }
        let mut out = out.unwrap();
        assert!(!out.shapes.is_empty(), "preview should be drawn");
        let black_marks = out.shapes.iter().filter(|cs| matches!(&cs.shape, egui::Shape::Rect(r) if r.fill == Color32::BLACK)).count();
        assert_eq!(black_marks, 0, "Ctrl+Shift loop preview should not show black snap marks");
    }

    /// Maya: with a cut in progress, Ctrl+Shift follows the loop-cut (edge-ring) path through
    /// the last point and lets a click place the next point on that path, not insert a loop.
    #[test]
    fn ctrl_shift_with_a_cut_point_follows_the_loop_cut_path() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a, b), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let t = 0.35;
        let cut = CutPt { vertex: None, edge: Some((a, b, t)), w: w[a as usize].lerp(w[b as usize], t), face: None, anchor: None };
        app.mesh_tool.cut = vec![cut];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cams = vec![cv];
        app.mesh_tool.cut_cam = Some(cv);
        let first = app.mesh_tool.cut[0].clone();
        let lp = cut_loop(&mut app, &first).expect("loop path");
        let start_idx = lp.at.round() as usize;
        assert_eq!(lp.edges[start_idx], (a, b));
        assert!(lp.pts.len() >= 4, "cube edge ring has at least four edges");
        let last_screen = cv.project(lp.pts[start_idx], rect).unwrap();
        let (target_idx, target_screen) = (0..lp.pts.len()).filter_map(|k| {
            if k == start_idx {
                return None;
            }
            let sp = cv.project(lp.pts[k], rect)?;
            (rect.contains(sp) && sp.distance(last_screen) > 40.0).then_some((k, sp))
        }).next().expect("another visible ring edge");
        let faces = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        click(&ctx, &mut app, &cv, rect, target_screen, egui::PointerButton::Primary, both, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "Ctrl+Shift should place a point on the loop path");
        let (ea, eb, et) = app.mesh_tool.cut[1].edge.expect("edge point on the ring edge");
        let (ta, tb) = lp.edges[target_idx];
        assert_eq!((ea.min(eb), ea.max(eb)), (ta.min(tb), ta.max(tb)));
        assert!((et - t).abs() < 1e-9, "ring points share the loop parameter: {et} vs {t}");
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len(), faces, "Ctrl+Shift must not insert an edge loop once points exist");
        // Committing the cut must split the faces between the two ring edges, not leave
        // disconnected vertices behind.
        let edges_before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.topo().edges.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > faces, "committing the loop-path cut did not split faces: {} -> {}", faces, after.f.len());
        assert!(after.topo().edges.len() > edges_before, "committing left only vertices without edges");
    }

    #[test]
    fn loop_path_cut_splits_every_crossed_face() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a, b), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let cut = CutPt { vertex: None, edge: Some((a, b, 0.35)), w: w[a as usize].lerp(w[b as usize], 0.35), face: None, anchor: None };
        app.mesh_tool.cut = vec![cut.clone()];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cams = vec![cv];
        app.mesh_tool.cut_cam = Some(cv);
        let lp = cut_loop(&mut app, &cut).expect("loop path");
        let start_idx = lp.at.round() as usize;
        let last_screen = cv.project(lp.pts[start_idx], rect).unwrap();
        let candidates: Vec<(usize, Pos2)> = (0..lp.pts.len()).filter_map(|k| {
            if k == start_idx { return None; }
            let sp = cv.project(lp.pts[k], rect)?;
            (rect.contains(sp) && sp.distance(last_screen) > 40.0).then_some((k, sp))
        }).collect();
        let (_, target_screen) = candidates.last().copied().expect("far ring edge");
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        click(&ctx, &mut app, &cv, rect, target_screen, egui::PointerButton::Primary, both, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2);
        let faces_before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        let edges_before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.topo().edges.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > faces_before, "faces {} -> {}", faces_before, after.f.len());
        assert!(after.topo().edges.len() > edges_before, "edges {} -> {}", edges_before, after.topo().edges.len());
    }

    #[test]
    fn loop_path_face_target_is_inside_the_crossed_face() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a, b), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let cut = CutPt { vertex: None, edge: Some((a, b, 0.4)), w: w[a as usize].lerp(w[b as usize], 0.4), face: None, anchor: None };
        app.mesh_tool.cut = vec![cut];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cams = vec![cv];
        app.mesh_tool.cut_cam = Some(cv);
        let first = app.mesh_tool.cut[0].clone();
        let lp = cut_loop(&mut app, &first).expect("loop path");
        let n = lp.pts.len();
        let seg = (0..lp.seg_faces.len()).find(|&i| {
            lp.seg_faces[i].is_some()
                && cv.project(lp.pts[i], rect).is_some()
                && cv.project(lp.pts[(i + 1) % n], rect).is_some()
        }).expect("a crossed face");
        let sa = cv.project(lp.pts[seg], rect).unwrap();
        let sb = cv.project(lp.pts[(seg + 1) % n], rect).unwrap();
        let hit = loop_hit(&mut app, &cv, rect, sa.lerp(sb, 0.5), &lp).expect("face target along the path");
        assert_eq!(hit.pt.face.map(|(f, _)| f), lp.seg_faces[seg]);
        assert!(hit.pt.anchor.is_some());
        assert!((hit.pos_idx - (seg as f64 + 0.5)).abs() < 1e-6);
    }

    /// Clicking a face point on the Ctrl+Shift loop path must not stop the guide: pressing
    /// Ctrl+Shift again keeps the same path and accepts another point along it.
    #[test]
    fn ctrl_shift_loop_continues_after_a_face_point() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a, b), _) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let t = 0.4;
        let cut = CutPt { vertex: None, edge: Some((a, b, t)), w: w[a as usize].lerp(w[b as usize], t), face: None, anchor: None };
        app.mesh_tool.cut = vec![cut];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cams = vec![cv];
        app.mesh_tool.cut_cam = Some(cv);
        let first = app.mesh_tool.cut[0].clone();
        let lp = cut_loop(&mut app, &first).expect("loop path");
        let n = lp.pts.len();
        let (seg, face_screen) = (0..lp.seg_faces.len()).find_map(|i| {
            let face = lp.seg_faces[i]?;
            let sa = cv.project(lp.pts[i], rect)?;
            let sb = cv.project(lp.pts[(i + 1) % n], rect)?;
            let mid = sa.lerp(sb, 0.5);
            if !rect.contains(mid) || sa.distance(sb) < 40.0 {
                return None;
            }
            let hit = loop_hit(&mut app, &cv, rect, mid, &lp)?;
            (hit.pt.face.is_some_and(|(f, _)| f == face)).then_some((i, mid))
        }).expect("a visible crossed face on the loop path");
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        click(&ctx, &mut app, &cv, rect, face_screen, egui::PointerButton::Primary, both, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "clicking the face target adds one interior point");
        let second = app.mesh_tool.cut[1].clone();
        assert!(second.face.is_some(), "the loop path target inside a face should be a face point");
        let lp2 = cut_loop(&mut app, &second).expect("Ctrl+Shift guide must keep working after a face point");
        assert!((lp2.at - (seg as f64 + 0.5)).abs() < 1e-4, "current path position {} vs {}", lp2.at, seg as f64 + 0.5);
        assert!(lp2.at_w.distance(second.w) < 1e-12, "the guide must continue from the placed face point");
        let (target_idx, target_screen) = (0..lp2.pts.len()).filter_map(|k| {
            let sp = cv.project(lp2.pts[k], rect)?;
            (rect.contains(sp) && sp.distance(face_screen) > 40.0).then_some((k, sp))
        }).next().expect("another visible ring edge");
        let hit = loop_hit(&mut app, &cv, rect, target_screen, &lp2).expect("target on the continued path");
        assert!(hit.pt.edge.is_some(), "a ring edge target should stay an edge point");
        let arc = loop_arc(&lp2, &hit);
        assert!(arc.len() >= 2);
        assert!(arc[0].distance(second.w) < 1e-12, "green preview must start at the face point");
        assert!(arc.last().unwrap().distance(hit.pt.w) < 1e-9);
        click(&ctx, &mut app, &cv, rect, target_screen, egui::PointerButton::Primary, both, 1.0);
        assert_eq!(app.mesh_tool.cut.len(), 3, "the continued guide should place another point");
        let (ea, eb, et) = app.mesh_tool.cut[2].edge.expect("edge point on the ring edge");
        let (ta, tb) = lp2.edges[target_idx];
        assert_eq!((ea.min(eb), ea.max(eb)), (ta.min(tb), ta.max(tb)));
        assert!((et - t).abs() < 1e-9, "continued ring points share the loop parameter: {et} vs {t}");
    }

    /// Undo after a committed cut must restore the mesh and drop the stale cut preview.
    #[test]
    fn undo_after_a_cut_restores_the_mesh_and_clears_the_preview() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        let cut = |a: u32, b: u32| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5 , face: None, anchor: None };
        app.mesh_tool.cut = vec![cut(f[0], f[1]), cut(f[2], f[3])];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        let before = pm.f.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        assert!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len() > before, "the cut did not split the face");
        app.action("undo");
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len(), before, "undo restored the wrong step");
        assert!(app.mesh_tool.cut.is_empty());
        assert!(app.mesh_tool.cut_obj.is_none());
        // Enter with no points left must be harmless rather than indexing a restored mesh.
        crate::mesh_tools::multi_cut_complete(&mut app);
    }

    /// Committing a cut must pass Subdivisions and Smoothing Angle to the history op.
    #[test]
    fn multi_cut_commit_uses_subdivision_setting() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        app.mesh_opts.cut_subdivisions = 3;
        app.mesh_opts.cut_smoothing_angle = 0.0;
        app.mesh_opts.cut_edge_flow = true;
        app.mesh_opts.cut_edge_flow_value = 1.5;
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        let cut = |a: u32, b: u32| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5, face: None, anchor: None };
        app.mesh_tool.cut = vec![cut(f[0], f[1]), cut(f[2], f[3])];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        multi_cut_complete(&mut app);
        let mesh = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(mesh.v.len(), pm.v.len() + 4, "two edge points + two interior subdivision vertices");
        let hard = mesh.edge_hard.as_ref().expect("smoothing override");
        assert_eq!(hard.len(), 3, "the new cut edge should be split into 3 segments");
        assert!(hard.values().all(|&h| h), "smoothing angle 0 makes subdivisions hard");
        let hi = app.s.node(&cube).unwrap().mesh().unwrap().history.len() - 1;
        let hist = app.s.history_node(&cube, hi).expect("polySplit history node");
        assert_eq!(hist.params.get("insertWithEdgeFlow").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(hist.params.get("adjustEdgeFlow").and_then(|v| v.as_f64()), Some(1.5));
    }

    /// Live Constraint Options: Surface Offset controls dot height and Snap to Backfaces
    /// allows snapping to a live surface whose face normal points away from the camera.
    #[test]
    fn live_constraints_offset_and_backface_snapping() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let quad = app.s.create_mesh_from(
            inca_core::mesh::PolyMesh::new(
                vec![DVec3::new(-1.0, -1.0, 0.0), DVec3::new(-1.0, 1.0, 0.0), DVec3::new(1.0, 1.0, 0.0), DVec3::new(1.0, -1.0, 0.0)],
                vec![vec![0, 1, 2, 3]],
            ),
            "backQuad",
            None,
            None,
        );
        app.live_surface = Some(quad);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let persp = app.s.find("persp").unwrap();
        let cv = viewport::cam_view(&app.s, &persp, [rect.width(), rect.height()]);
        let p = cv.project(DVec3::ZERO, rect).unwrap();
        assert!(live_point(&app, &cv, rect, p).is_none(), "back-facing live surface is skipped by default");
        app.mesh_opts.live_snap_backfaces = true;
        let hit = live_point(&app, &cv, rect, p).expect("Snap to Backfaces accepts it");
        assert!(hit.distance(DVec3::ZERO) < 1e-5, "Snap to Backfaces accepts a back-facing hit: {hit:?}");
        app.mesh_opts.live_surface_offset_on = true;
        app.mesh_opts.live_surface_offset = 0.25;
        let hit = live_point(&app, &cv, rect, p).expect("offset live point");
        assert!((hit.length() - 0.25).abs() < 1e-9, "Surface Offset moves dots off the live surface: {hit:?}");
        let view = (cv.eye - DVec3::ZERO).normalize_or_zero();
        assert!(hit.dot(view) > 0.0, "with reversed normals the offset still goes toward the camera side");
    }

    /// Ctrl+Z while points are still being placed removes them one by one, not the tool session.
    #[test]
    fn undo_removes_pending_cut_points_first() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, _rect) = cube_scene(&ctx);
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        let cut = |a: u32, b: u32| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5 , face: None, anchor: None };
        app.mesh_tool.cut = vec![cut(f[0], f[1]), cut(f[2], f[3])];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.action("undo");
        assert_eq!(app.mesh_tool.cut.len(), 1);
        app.action("undo");
        assert!(app.mesh_tool.cut.is_empty());
        assert!(app.mesh_tool.cut_obj.is_none());
    }

    /// One point on an edge is a valid commit: it inserts a vertex on that edge.
    #[test]
    fn a_single_edge_point_creates_a_vertex() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        app.mesh_tool.cut = vec![CutPt { vertex: None, edge: Some((f[0], f[1], 0.5)), w: (w[f[0] as usize] + w[f[1] as usize]) * 0.5 , face: None, anchor: None }];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        crate::mesh_tools::multi_cut_complete(&mut app);
        let mesh = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(mesh.v.len(), pm.v.len() + 1, "single point should split the edge");
        assert_eq!(mesh.f.len(), pm.f.len(), "single point should not split a face");
    }

    /// Hovering/clicking a face adds its nearest vertex and an interior point.
    #[test]
    fn face_click_adds_the_anchor_and_face_point() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let (p, _) = point_on_face(&mut app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "a face click adds the anchor vertex and the face point");
        assert!(app.mesh_tool.cut[1].face.is_some());
        assert_eq!(app.mesh_tool.cut[0].vertex, app.mesh_tool.cut[1].anchor);
    }

    /// Maya refuses to complete a cut whose last point is inside a face.
    #[test]
    fn cut_cannot_end_on_a_face() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let (p, _) = point_on_face(&mut app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Primary, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "starting on a face picks the closest vertex too");
        assert!(app.mesh_tool.cut[1].face.is_some());
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Secondary, egui::Modifiers::NONE, 1.0);
        assert_eq!(app.last_result, "// Error: You must end your cut line on a vertex or an edge.");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(after.v.len(), before.v.len(), "a rejected cut must not add vertices");
        assert_eq!(after.f.len(), before.f.len(), "a rejected cut must not split faces");
        assert_eq!(after.topo().edges.len(), before.topo().edges.len());
        assert_eq!(app.mesh_tool.cut.len(), 2, "the cut stays pending so it can be finished on an edge or vertex");
    }

    /// A horizontal screen line crossing the projected mesh, for slice gesture tests.
    fn screen_line_across_mesh(app: &IncaApp, id: &str, cv: &CamView, rect: Rect) -> (Pos2, Pos2) {
        let mut min = Pos2::new(f32::MAX, f32::MAX);
        let mut max = Pos2::new(f32::MIN, f32::MIN);
        for p in world_verts(app, id) {
            if let Some(q) = cv.project(p, rect) {
                min.x = min.x.min(q.x);
                min.y = min.y.min(q.y);
                max.x = max.x.max(q.x);
                max.y = max.y.max(q.y);
            }
        }
        let cy = min.y + (max.y - min.y) * 0.57;
        (Pos2::new(min.x + (max.x - min.x) * 0.25, cy), Pos2::new(min.x + (max.x - min.x) * 0.75, cy))
    }

    #[test]
    fn slice_plane_from_screen_drag_contains_both_cursor_rays() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        let (point, normal) = slice_plane(&cv, rect, p1, p2).expect("slice plane");
        assert!((normal.length() - 1.0).abs() < 1e-9);
        assert!(((point - cv.eye).dot(normal)).abs() < 1e-9, "perspective slice plane contains the eye");
        for p in [p1, p2] {
            let ray = cv.ray(p, rect);
            assert!(ray.dir.dot(normal).abs() < 1e-9, "screen drag line must lie in the slice plane");
        }
    }

    #[test]
    fn snap_slice_end_snaps_to_angle_steps_and_keeps_length() {
        let start = Pos2::new(100.0, 100.0);
        let raw = start + vec2(200.0 * (37.0f32).to_radians().cos(), 200.0 * (37.0f32).to_radians().sin());
        let snapped = snap_slice_end(start, raw, true);
        let ang = (snapped.y - start.y).atan2(snapped.x - start.x).to_degrees();
        assert!((ang - 40.0).abs() < 1e-3, "37° should snap to 40°, got {ang}");
        assert!((snapped.distance(start) - 200.0).abs() < 1e-3, "snapping preserves length");
        assert_eq!(snap_slice_end(start, raw, false), raw, "without Shift the raw endpoint stays");
    }

    #[test]
    fn shift_snaps_mmb_quick_slice_line() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let center = cv.project(DVec3::ZERO, rect).expect("cube centre on screen");
        let raw_end = center + vec2(150.0 * (37.0f32).to_radians().cos(), 150.0 * (37.0f32).to_radians().sin());
        let snapped = snap_slice_end(center, raw_end, true);
        let (point, normal) = slice_plane(&cv, rect, center, snapped).unwrap();
        mmb_drag(&ctx, &mut app, &cv, rect, center, raw_end, egui::Modifiers::SHIFT, 0.0);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > before.f.len(), "Shift+MMB drag should slice");
        let wm = app.s.world_matrix(&cube);
        for v in &after.v[before.v.len()..] {
            let w = wm.transform_point3(*v);
            assert!((w.dot(normal) - point.dot(normal)).abs() < 1e-6, "Shift+MMB quick slice should use the snapped angle");
        }
    }

    #[test]
    fn shift_snaps_mmb_two_click_slice_line() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let center = cv.project(DVec3::ZERO, rect).expect("cube centre on screen");
        let raw_end = center + vec2(150.0 * (37.0f32).to_radians().cos(), 150.0 * (37.0f32).to_radians().sin());
        let snapped = snap_slice_end(center, raw_end, true);
        click(&ctx, &mut app, &cv, rect, center, egui::PointerButton::Middle, egui::Modifiers::NONE, 0.0);
        click(&ctx, &mut app, &cv, rect, raw_end, egui::PointerButton::Middle, egui::Modifiers::SHIFT, 1.0);
        let draft = app.mesh_tool.slice.expect("Shift+second MMB click shows the slice line");
        assert!(draft.start.distance(center) < 1.0);
        assert!(draft.cur.distance(snapped) < 1.0, "shift should snap the second click to the nearest 10° ray");
    }

    #[test]
    fn shift_drag_slice_preview_commits_on_rmb_and_undo_restores() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        lmb_drag(&ctx, &mut app, &cv, rect, p1, p2, egui::Modifiers::SHIFT, 0.0);
        assert!(app.mesh_tool.slice.is_some(), "Shift+drag should leave a slice preview");
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len(), before.f.len(), "the slice waits for Enter/RMB");
        click(&ctx, &mut app, &cv, rect, p1, egui::PointerButton::Secondary, egui::Modifiers::NONE, 1.0);
        assert!(app.mesh_tool.slice.is_none(), "RMB completes the slice");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > before.f.len(), "slice did not split faces");
        assert!(after.v.len() > before.v.len(), "slice did not add crossing vertices");
        assert!(after.boundary_loops().is_empty(), "sliced mesh stays closed");
        let topo = after.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "sliced mesh stays manifold");
        assert_eq!(after.v.len() as i64 - topo.edges.len() as i64 + after.f.len() as i64, 2);
        app.action("undo");
        let restored = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(restored.f.len(), before.f.len(), "undo must restore the pre-slice mesh");
        assert_eq!(restored.v.len(), before.v.len());
    }

    #[test]
    fn shift_drag_slice_commits_on_enter() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        lmb_drag(&ctx, &mut app, &cv, rect, p1, p2, egui::Modifiers::SHIFT, 0.0);
        app.action("finishTool");
        assert!(app.mesh_tool.slice.is_none());
        assert!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len() > before, "Enter must commit the slice");
    }

    #[test]
    fn middle_drag_quick_slices_full_line_on_release() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        let (point, normal) = slice_plane(&cv, rect, p1, p2).unwrap();
        mmb_drag(&ctx, &mut app, &cv, rect, p1, p2, egui::Modifiers::NONE, 0.0);
        assert!(app.mesh_tool.slice.is_none() && app.mesh_tool.slice_click.is_none(), "MMB drag cuts and clears on release");
        assert!(app.mesh_tool.cut.is_empty(), "MMB drag must not leave a pending cut");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > before.f.len(), "MMB drag did not slice the faces");
        assert!(after.v.len() > before.v.len());
        assert!(after.boundary_loops().is_empty());
        let topo = after.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2));
        assert_eq!(after.v.len() as i64 - topo.edges.len() as i64 + after.f.len() as i64, 2);
        let wm = app.s.world_matrix(&cube);
        for v in &after.v[before.v.len()..] {
            let w = wm.transform_point3(*v);
            let d = w.dot(normal) - point.dot(normal);
            assert!(d.abs() < 1e-6, "quick slice must use the full dragged line: d={d} world={w:?}");
        }
    }

    #[test]
    fn two_mmb_clicks_define_editable_slice_line_and_mmb_moves_it() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        click(&ctx, &mut app, &cv, rect, p1, egui::PointerButton::Middle, egui::Modifiers::NONE, 0.0);
        assert!(app.mesh_tool.slice.is_none(), "one MMB click has no line yet");
        assert!(app.mesh_tool.slice_click.is_some(), "one MMB click stores the first slice point");
        assert!(app.mesh_tool.cut.is_empty(), "MMB click must not drop a cut point");
        click(&ctx, &mut app, &cv, rect, p2, egui::PointerButton::Middle, egui::Modifiers::NONE, 1.0);
        assert!(app.mesh_tool.slice_click.is_none());
        let draft = app.mesh_tool.slice.expect("second MMB click shows the editable slice line");
        assert!(draft.start.distance(p1) < 1.0 && draft.cur.distance(p2) < 1.0);
        assert!(app.mesh_tool.slice_move_cursor, "hovering the end handle should show the move cursor");
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len(), before.f.len(), "the line waits for Enter/RMB");
        // A third MMB click in edit mode must not add cuts or reset the line.
        let keep_start = draft.start;
        let keep_cur = draft.cur;
        click(&ctx, &mut app, &cv, rect, Pos2::new(12.0, 12.0), egui::PointerButton::Middle, egui::Modifiers::NONE, 1.5);
        let still = app.mesh_tool.slice.expect("slice line stays in edit mode");
        assert!(still.start.distance(keep_start) < 0.5 && still.cur.distance(keep_cur) < 0.5);
        assert!(app.mesh_tool.cut.is_empty(), "edit mode must not add cut points");
        // LMB drags both ends before committing.
        let start_new = p1 + vec2(-30.0, 25.0);
        let end_new = p2 + vec2(35.0, -20.0);
        lmb_drag(&ctx, &mut app, &cv, rect, p1, start_new, egui::Modifiers::NONE, 2.0);
        let draft = app.mesh_tool.slice.expect("slice line stays after editing the first end");
        assert!(draft.start.distance(start_new) < 1.0, "first slice end did not move");
        assert!(draft.cur.distance(p2) < 1.0, "moving one end must keep the other");
        lmb_drag(&ctx, &mut app, &cv, rect, p2, end_new, egui::Modifiers::NONE, 3.0);
        let draft = app.mesh_tool.slice.expect("slice line stays after editing both ends");
        assert!(draft.cur.distance(end_new) < 1.0, "second slice end did not move");
        // Holding MMB moves the whole line.
        let mid = draft.start + (draft.cur - draft.start) * 0.5;
        let shift = vec2(24.0, -16.0);
        let mid_new = mid + shift;
        mmb_drag(&ctx, &mut app, &cv, rect, mid, mid_new, egui::Modifiers::NONE, 4.0);
        let moved = app.mesh_tool.slice.expect("slice line stays after the MMB move");
        assert!(moved.start.distance(draft.start + shift) < 1.5, "MMB drag should move the whole line start");
        assert!(moved.cur.distance(draft.cur + shift) < 1.5, "MMB drag should move the whole line end");
        app.action("finishTool");
        assert!(app.mesh_tool.slice.is_none(), "Enter completes the edited slice");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() > before.f.len(), "edited slice did not split faces");
        assert!(after.v.len() > before.v.len());
        assert!(after.boundary_loops().is_empty());
        let topo = after.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2));
        assert_eq!(after.v.len() as i64 - topo.edges.len() as i64 + after.f.len() as i64, 2);
    }

    /// Delete Faces removes the side to the left of the drag (Maya's dotted-line side).
    #[test]
    fn slice_delete_faces_removes_left_of_drag_side() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        app.mesh_opts.cut_delete_faces = true;
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let (p1, p2) = screen_line_across_mesh(&app, &cube, &cv, rect);
        let (point, raw) = slice_plane(&cv, rect, p1, p2).expect("slice plane");
        let normal = orient_slice_normal(&cv, p1, p2, raw);
        mmb_drag(&ctx, &mut app, &cv, rect, p1, p2, egui::Modifiers::NONE, 0.0);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(after.f.len() < before.f.len(), "Delete Faces must remove one side: {} -> {}", before.f.len(), after.f.len());
        assert!(!after.boundary_loops().is_empty(), "deleting one side opens the mesh at the slice");
        let wm = app.s.world_matrix(&cube);
        let eps = 1e-5;
        assert!(
            after.v.iter().all(|&v| (wm.transform_point3(v) - point).dot(normal) <= eps),
            "kept geometry must stay on the negative side of the oriented plane"
        );
        assert!(
            after.v.iter().any(|&v| (wm.transform_point3(v) - point).dot(normal) < -eps),
            "the negative side should remain"
        );
        app.action("undo");
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().mesh.f, before.f, "undo restores the deleted side");
    }

    /// Slice Along Plane drops Multi-Cut, creates a Maya polyCut node and arms its Show
    /// Manipulator; moving/scaling the gizmo edits the node's cutPlane* channels.
    #[test]
    fn slice_along_plane_manipulator_adjusts_slice() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        assert!(slice_along_axis(&mut app, 0), "YZ slice should change the cube");
        assert_eq!(app.tool, Tool::Select, "Multi-Cut is dropped for Show Manipulator");
        assert!(app.show_manips_tool);
        assert_eq!(app.polycut_manip.as_ref().map(|(m, _)| m.as_str()), Some(cube.as_str()));
        let (center, rot) = slice_manip_pose(&app).expect("manipulator pose is visible");
        assert!(center.length() < 1e-9);
        let yz_frame = inca_core::math::quat_from_euler_deg([0.0, 90.0, 0.0], "xyz");
        assert!(rot.dot(yz_frame).abs() > 1.0 - 1e-6, "YZ plane manipulator must use Maya's (0,90,0) plane frame: {rot:?}");
        let hidx = app.s.node(&cube).unwrap().mesh().unwrap().history.len() - 1;
        let h = app.s.history_node(&cube, hidx).expect("polyCut history node");
        assert_eq!(h.ty, "polyCut");
        assert_eq!(h.name, "polyCut1");
        assert!(hist_f(&h, "cutPlaneCenterX", 99.0).abs() < 1e-9);
        assert!(hist_f(&h, "cutPlaneRotateX", 99.0).abs() < 1e-6, "YZ cutPlaneRotate matches Maya -cd X: {:?}", h.params.get("cutPlaneRotateX"));
        assert!((hist_f(&h, "cutPlaneRotateY", 0.0) - 90.0).abs() < 1e-6);
        assert!(hist_f(&h, "cutPlaneRotateZ", 99.0).abs() < 1e-6);
        let (axis, hu, hv) = slice_manip_extents(&app).expect("gizmo extents");
        assert_eq!(axis, 2, "YZ plane normal is gizmo Z (blue arrow), width red X and height green Y");
        assert!((hu - 6.0).abs() < 1e-6 && (hv - 6.0).abs() < 1e-6, "12-unit cube plane rectangle: {hu}, {hv}");

        let expected = 2.0;
        app.s.checkpoint("adjust slice plane");
        slice_manip_set_pose(&mut app, center + DVec3::X * expected, rot, 3.0, 4.0);
        let (axis2, hu2, hv2) = slice_manip_extents(&app).expect("gizmo extents");
        assert_eq!(axis2, 2);
        assert!((hu2 - 3.0).abs() < 1e-6 && (hv2 - 4.0).abs() < 1e-6, "scale channels: {hu2}, {hv2}");
        let (center2, _) = slice_manip_pose(&app).expect("moved pose");
        assert!((center2.x - expected).abs() < 1e-9, "center {:?}", center2);
        let h = app.s.history_node(&cube, hidx).expect("history node survives move");
        let moved_w = app.s.world_matrix(&cube).transform_point3(DVec3::new(
            hist_f(&h, "cutPlaneCenterX", 0.0),
            hist_f(&h, "cutPlaneCenterY", 0.0),
            hist_f(&h, "cutPlaneCenterZ", 0.0),
        ));
        assert!((moved_w.x - expected).abs() < 1e-4, "history plane moved to world x={}", moved_w.x);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let wm = app.s.world_matrix(&cube);
        assert!(
            after.v.iter().any(|&p| (wm.transform_point3(p).x - expected).abs() < 1e-4),
            "the evaluated slice seam follows the manipulator"
        );

        app.action("undo");
        let h = app.s.history_node(&cube, hidx).expect("history node survives undo");
        assert!(hist_f(&h, "cutPlaneCenterX", 99.0).abs() < 1e-9, "undo restores the centered slice");
        let (c_undo, _) = slice_manip_pose(&app).expect("undo keeps the plane manipulator live");
        assert!(c_undo.length() < 1e-9, "the manipulator returns to the restored plane center");
        assert_eq!(app.inview, Some((cube.clone(), hidx)), "undo keeps the In-View Editor open");
        // Undoing the slice itself removes the node, so the show closes; redo restores the node
        // and T brings the manipulator back.
        app.action("undo");
        assert!(app.s.history_node(&cube, hidx).is_none(), "second undo removes the polyCut node");
        assert!(app.polycut_manip.is_none() && slice_manip_pose(&app).is_none(), "the show closes when its node is undone");
        assert!(app.show_manips_tool, "the Show Manipulator tool stays active");
        app.action("redo");
        assert!(app.s.history_node(&cube, hidx).is_some(), "redo restores the polyCut node");
        app.show_manipulator();
        assert!(slice_manip_pose(&app).is_some(), "T recalls the redone polyCut manipulator");
    }

    /// Axis slices write the same polyCut plane frames as Maya's polyCut -cd X/Y/Z, and the
    /// Show Manipulator uses that node frame directly (red = width, green = height, blue = normal).
    #[test]
    fn slice_along_plane_frames_match_maya() {
        let ctx = egui::Context::default();
        for (axis, euler) in [(0, [0.0, 90.0, 0.0]), (1, [-90.0, 0.0, 0.0]), (2, [0.0, 0.0, 0.0])] {
            let (mut app, cube, _cv, rect) = cube_scene(&ctx);
            app.vps[0].rect = rect;
            app.vps[0].camera = "persp".into();
            app.active_vp = 0;
            app.set_tool(Tool::MultiCut);
            assert!(slice_along_axis(&mut app, axis), "axis {axis} slice");
            let hidx = app.s.node(&cube).unwrap().mesh().unwrap().history.len() - 1;
            let h = app.s.history_node(&cube, hidx).unwrap();
            for (k, want) in [("cutPlaneRotateX", euler[0]), ("cutPlaneRotateY", euler[1]), ("cutPlaneRotateZ", euler[2])] {
                assert!((hist_f(&h, k, 999.0) - want).abs() < 1e-6, "axis {axis} {k}: {:?}", h.params.get(k));
            }
            let (_, rot) = slice_manip_pose(&app).unwrap();
            let want = inca_core::math::quat_from_euler_deg(euler, "xyz");
            assert!(rot.dot(want).abs() > 1.0 - 1e-6, "axis {axis} manipulator follows the node frame");
            assert_eq!(slice_manip_extents(&app).unwrap().0, 2, "normal is gizmo Z");
        }
    }

    /// The rotation handle turns the plane and writes cutPlaneRotate on the polyCut node.
    #[test]
    fn slice_along_plane_manipulator_rotates_plane() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        assert!(slice_along_axis(&mut app, 0), "YZ slice leaves normal along X");
        let (center, r0) = slice_manip_pose(&app).expect("manipulator pose");
        let rot = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2) * r0;
        slice_manip_set_pose(&mut app, center, rot, 1.0, 2.0);
        let (c2, r2) = slice_manip_pose(&app).expect("rotated pose");
        assert!((c2 - center).length() < 1e-9, "rotation keeps the plane centre fixed");
        assert!(r2.dot(rot).abs() > 1.0 - 1e-6, "pose rotation follows the gizmo");
        let hidx = app.s.node(&cube).unwrap().mesh().unwrap().history.len() - 1;
        let h = app.s.history_node(&cube, hidx).unwrap();
        let q = inca_core::math::quat_from_euler_deg(
            [hist_f(&h, "cutPlaneRotateX", 0.0), hist_f(&h, "cutPlaneRotateY", 0.0), hist_f(&h, "cutPlaneRotateZ", 0.0)],
            "xyz",
        );
        // polyCut +Z faces the kept side and follows the rotated manipulator.
        let kept_n = (finite_rot(app.s.world_matrix(&cube)) * q * DVec3::Z).normalize();
        assert!(kept_n.y > 0.999, "history plane kept-side normal follows the rotation: {kept_n:?}");
    }

    /// Extract Faces duplicates the cut seam and offsets the positive shell.
    #[test]
    fn slice_extract_faces_separates_and_offsets_shell() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        app.mesh_opts.cut_extract_faces = true;
        app.mesh_opts.cut_extract_offset = [0.5, 0.0, 0.0];
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(slice_along_axis(&mut app, 0), "YZ slice should change the cube");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(after.f.len(), before.f.len() + 4, "four crossed faces split");
        assert_eq!(after.v.len(), before.v.len() + 8, "four cut vertices + four duplicated seam vertices");
        assert_eq!(after.boundary_loops().len(), 2, "extract produces two disconnected shells");
        let wm = app.s.world_matrix(&cube);
        let max_before = before.v.iter().map(|&v| wm.transform_point3(v)).map(|v| v.x).fold(f64::NEG_INFINITY, f64::max);
        let max_after = after.v.iter().map(|&v| wm.transform_point3(v)).map(|v| v.x).fold(f64::NEG_INFINITY, f64::max);
        assert!((max_after - max_before).abs() < 1e-6, "positive shell stayed put: {max_before} -> {max_after}");
        let min_before = before.v.iter().map(|&v| wm.transform_point3(v)).map(|v| v.x).fold(f64::INFINITY, f64::min);
        let min_after = after.v.iter().map(|&v| wm.transform_point3(v)).map(|v| v.x).fold(f64::INFINITY, f64::min);
        assert!((min_after - (min_before - 0.5)).abs() < 1e-6, "negative shell moved by the world X offset: {min_before} -> {min_after}");
        assert!(after.v.iter().any(|&v| (wm.transform_point3(v).x + 0.5).abs() < 1e-6), "duplicated seam vertex moved by the offset");
        assert!(after.v.iter().any(|&v| wm.transform_point3(v).x.abs() < 1e-6), "original seam vertex stayed");
    }

    #[test]
    fn extract_offset_follows_plane_normal_components() {
        let s = 0.5f64.sqrt();
        let n = DVec3::new(s, 0.0, s);
        let d = extract_displacement(n, [0.5, 0.5, 0.5]);
        assert!((d.x - 0.5 * s).abs() < 1e-12 && d.y == 0.0 && (d.z - 0.5 * s).abs() < 1e-12, "{d:?}");
        let dx = extract_displacement(n, [0.5, 0.0, 0.0]);
        assert!((dx.x - 0.5 * s).abs() < 1e-12 && dx.y == 0.0 && dx.z == 0.0, "Maya scales each axis by its offset field: {dx:?}");
    }

    /// Extracted geometry moves toward the dotted side along the plane normal, not along raw XYZ.
    #[test]
    fn slice_extract_moves_along_dotted_normal() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let cube = app.s.create_mesh("polyCube", &Params::new(), None);
        app.mesh_opts.cut_extract_faces = true;
        app.mesh_opts.cut_extract_offset = [0.5, 0.5, 0.5];
        let normal = DVec3::new(1.0, 0.0, 0.5).normalize();
        let mut checkpointed = false;
        assert!(apply_slice_to_mesh(&mut app, &cube, DVec3::ZERO, normal, None, &mut checkpointed));
        let mesh = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let mut pos = HashSet::new();
        let mut neg = HashSet::new();
        for (fi, f) in mesh.f.iter().enumerate() {
            let center = mesh.face_center(fi);
            let set = if center.dot(normal) > 0.0 { &mut pos } else { &mut neg };
            set.extend(f.iter().copied());
        }
        assert!(pos.is_disjoint(&neg), "extracted shell is disconnected");
        let dist = |v: u32| mesh.v[v as usize].dot(normal);
        let min_pos = pos.iter().map(|&v| dist(v)).fold(f64::INFINITY, f64::min);
        let max_neg = neg.iter().map(|&v| dist(v)).fold(f64::NEG_INFINITY, f64::max);
        assert!((min_pos - 0.5).abs() < 1e-9, "positive shell moved 0.5 along the normal: min {min_pos}");
        assert!(max_neg <= 1e-9, "negative shell stayed on its side: max {max_neg}");
        assert!(
            mesh.v.iter().all(|v| (v.y.abs() - 0.5).abs() < 1e-9),
            "a normal with no Y component must not move the piece on Y"
        );
    }

    /// Slice Along Plane deletes the negative world-axis side like Maya's polyCut -cd/-df.
    #[test]
    fn slice_along_plane_delete_removes_negative_axis_side() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        app.mesh_opts.cut_delete_faces = true;
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert!(slice_along_axis(&mut app, 1), "ZX slice should change the cube");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(after.f.len(), 5, "half cube with four side halves and one cap");
        assert_eq!(after.v.len(), 8, "negative-only vertices compacted");
        let wm = app.s.world_matrix(&cube);
        assert!(after.v.iter().all(|&v| wm.transform_point3(v).y >= -1e-9), "negative Y side removed");
        let min_before = before.v.iter().map(|&v| wm.transform_point3(v).y).fold(f64::INFINITY, f64::min);
        assert!(min_before < 0.0 && after.v.iter().any(|&v| wm.transform_point3(v).y > 1e-9));
    }

    /// Ignore Backfaces passes the active camera's front-facing faces to the slice op.
    #[test]
    fn slice_ignore_backfaces_uses_active_camera() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.active_vp = 0;
        app.set_tool(Tool::MultiCut);
        app.mesh_opts.cut_ignore_backfaces = true;
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let wm = app.s.world_matrix(&cube);
        let crossed_visible = (0..pm.f.len())
            .filter(|&fi| {
                let f = &pm.f[fi];
                let has_pos = f.iter().any(|&v| wm.transform_point3(pm.v[v as usize]).x > 1e-9);
                let has_neg = f.iter().any(|&v| wm.transform_point3(pm.v[v as usize]).x < -1e-9);
                has_pos && has_neg && face_front(&cv, wm, &pm, fi) > 0.0
            })
            .count();
        assert!(crossed_visible > 0 && crossed_visible < 4, "perspective camera sees only some of the four crossed faces");
        assert!(slice_along_axis(&mut app, 0), "YZ slice should still cut visible faces");
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(after.f.len(), pm.f.len() + crossed_visible, "only front-facing crossed faces split");
        assert!(after.f.len() < pm.f.len() + 4, "back-facing faces were skipped");
    }

    /// A face point in the middle of a cut (and a cut started on a face) must split every
    /// crossed face and join the points with edges, not leave stray vertices and gaps.
    #[test]
    fn face_points_in_a_cut_connect_all_crossed_faces() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let before = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let ((p1, _, _), (p2, _, _)) = two_visible_edges(&mut app, &cube, &cv, rect);
        let (pf, _) = point_on_face(&mut app, &cube, &cv, rect);

        // Start on an edge, put one point inside a face, finish on another edge.
        click(&ctx, &mut app, &cv, rect, p1, egui::PointerButton::Primary, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 1);
        click(&ctx, &mut app, &cv, rect, pf, egui::PointerButton::Primary, egui::Modifiers::NONE, 1.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "a face point mid-cut adds one point, not an anchor vertex");
        assert!(app.mesh_tool.cut[1].face.is_some() && app.mesh_tool.cut[1].vertex.is_none());
        click(&ctx, &mut app, &cv, rect, p2, egui::PointerButton::Primary, egui::Modifiers::NONE, 2.0);
        assert_eq!(app.mesh_tool.cut.len(), 3);
        click(&ctx, &mut app, &cv, rect, pf, egui::PointerButton::Secondary, egui::Modifiers::NONE, 3.0);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let topo = after.topo();
        assert!(after.f.len() > before.f.len(), "cut did not split faces: {} -> {}", before.f.len(), after.f.len());
        assert!(topo.edges.len() > before.topo().edges.len(), "cut left edges unconnected");
        assert!(after.boundary_loops().is_empty(), "cut left gaps instead of connecting the edges");
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "cut left open/non-manifold edges");
        assert_eq!(after.v.len() as i64 - topo.edges.len() as i64 + after.f.len() as i64, 2, "the cut mesh must stay closed and manifold");

        // Starting on a face selects the closest vertex and still completes on an edge.
        app.action("undo");
        let after_undo = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(after_undo.f.len(), before.f.len(), "undo should restore the pre-cut mesh");
        click(&ctx, &mut app, &cv, rect, pf, egui::PointerButton::Primary, egui::Modifiers::NONE, 4.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "starting on a face adds closest vertex + face point");
        click(&ctx, &mut app, &cv, rect, p1, egui::PointerButton::Primary, egui::Modifiers::NONE, 5.0);
        assert_eq!(app.mesh_tool.cut.len(), 3);
        click(&ctx, &mut app, &cv, rect, pf, egui::PointerButton::Secondary, egui::Modifiers::NONE, 6.0);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let topo = after.topo();
        assert!(after.f.len() > before.f.len(), "face-started cut did not split faces");
        assert!(after.boundary_loops().is_empty(), "face-started cut left gaps");
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "face-started cut left open edges");
        assert_eq!(after.v.len() as i64 - topo.edges.len() as i64 + after.f.len() as i64, 2);
    }

    /// Two cuts leaving the same edge at different parameters keep both edge vertices.
    #[test]
    fn multi_cut_keeps_multiple_points_on_one_edge() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        let edge = |t: f64| CutPt {
            vertex: None,
            edge: Some((f[0], f[1], t)),
            w: w[f[0] as usize].lerp(w[f[1] as usize], t),
            face: None,
            anchor: None,
        };
        app.mesh_tool.cut = vec![
            edge(0.25),
            CutPt { vertex: Some(f[2]), edge: None, w: w[f[2] as usize], face: None, anchor: None },
            edge(0.75),
        ];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cam = Some(cv);
        let before = pm.f.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        let mesh = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(mesh.v.len(), pm.v.len() + 2, "both points on the shared edge must become vertices");
        assert!(mesh.f.len() > before, "the cuts from the shared edge must split faces");
        assert!(mesh.boundary_loops().is_empty(), "the mesh stays closed");
        let topo = mesh.topo();
        assert!(topo.edge_faces.iter().all(|fs| fs.len() == 2), "the mesh stays manifold");
    }

    /// A face point between two face vertices splits that face into two n-gons.
    #[test]
    fn face_point_cut_splits_a_face() {
        let ctx = egui::Context::default();
        let (mut app, cube, _cv, rect) = cube_scene(&ctx);
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let f = pm.f[0].clone();
        let w = world_verts(&app, &cube);
        let p = (pm.v[f[0] as usize] + pm.v[f[2] as usize]) * 0.5;
        let wp = app.s.world_matrix(&cube).transform_point3(p);
        app.mesh_tool.cut = vec![
            CutPt { vertex: Some(f[0]), edge: None, w: w[f[0] as usize], face: None, anchor: None },
            CutPt { vertex: None, edge: None, w: wp, face: Some((0, p)), anchor: Some(f[0]) },
            CutPt { vertex: Some(f[2]), edge: None, w: w[f[2] as usize], face: None, anchor: None },
        ];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        let before = pm.f.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        let mesh = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(mesh.f.len(), before + 1, "the face should split in two");
        assert_eq!(mesh.v.len(), pm.v.len() + 1, "the face point should add one vertex");
    }

    /// Dragging a placed point after the first repositions it, like Maya's Multi-Cut.
    #[test]
    fn dragging_a_placed_point_repositions_it() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a1, b1), (_, a2, b2)) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let mid = |a: u32, b: u32| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5, face: None, anchor: None };
        app.mesh_tool.cut = vec![mid(a1, b1), mid(a2, b2)];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        let start = cv.project(app.mesh_tool.cut[1].w, rect).unwrap();
        let target = point_on(&app, &cube, &cv, rect, a1, b1, 0.7);
        lmb_drag(&ctx, &mut app, &cv, rect, start, target, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2, "moving a point must not add a new one");
        let (a, b, t) = app.mesh_tool.cut[1].edge.unwrap();
        assert_eq!((a.min(b), a.max(b)), (a1.min(b1), a1.max(b1)), "the point should move to the target edge");
        assert!((t - 0.7).abs() < 0.05, "moved t = {t}");
    }

    /// A placed point can be moved from an edge onto a face.
    #[test]
    fn dragging_a_placed_point_onto_a_face_changes_its_type() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let ((_, a1, b1), (_, a2, b2)) = two_visible_edges(&mut app, &cube, &cv, rect);
        let w = world_verts(&app, &cube);
        let mid = |a: u32, b: u32| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5, face: None, anchor: None };
        app.mesh_tool.cut = vec![mid(a1, b1), mid(a2, b2)];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        let start = cv.project(app.mesh_tool.cut[1].w, rect).unwrap();
        let (target, _) = point_on_face(&mut app, &cube, &cv, rect);
        lmb_drag(&ctx, &mut app, &cv, rect, start, target, egui::Modifiers::NONE, 0.0);
        assert_eq!(app.mesh_tool.cut.len(), 2);
        assert!(app.mesh_tool.cut[1].face.is_some(), "the point should become a face point");
        assert!(app.mesh_tool.cut[1].anchor.is_some());
    }

    /// A closed cut around a cube splits all four side faces, including the occluded ones.
    #[test]
    fn closed_cut_around_a_cube_has_no_gaps() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.active_vp = 0;
        app.vps[0].rect = rect;
        app.vps[0].camera = "persp".into();
        app.set_tool(Tool::MultiCut);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        let w = world_verts(&app, &cube);
        let topo = pm.topo();
        let mut sides: Vec<(f64, u32, u32)> = vec![];
        for &(a, b) in &topo.edges {
            let (pa, pb) = (w[a as usize], w[b as usize]);
            if (pa.x - pb.x).abs() < 1e-6 && (pa.z - pb.z).abs() < 1e-6 && (pa.y - pb.y).abs() > 1.0 {
                let mid = (pa + pb) * 0.5;
                sides.push((mid.z.atan2(mid.x), a, b));
            }
        }
        assert_eq!(sides.len(), 4, "cube should have four vertical edges");
        sides.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cut: Vec<CutPt> = sides
            .iter()
            .map(|&(_, a, b)| CutPt { vertex: None, edge: Some((a, b, 0.5)), w: (w[a as usize] + w[b as usize]) * 0.5, face: None, anchor: None })
            .collect();
        cut.push(cut[0].clone());
        app.mesh_tool.cut = cut;
        app.mesh_tool.cut_cams = vec![cv; app.mesh_tool.cut.len()];
        app.mesh_tool.cut_obj = Some(cube.clone());
        app.mesh_tool.cut_vp = Some(0);
        app.mesh_tool.cut_cam = Some(cv);
        let before = pm.f.len();
        crate::mesh_tools::multi_cut_complete(&mut app);
        let after = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        assert!(after >= before + 4, "the four side faces should each split: {before} -> {after}");
    }

    #[test]
    fn ctrl_middle_click_inserts_an_edge_loop_through_the_midpoint() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        let (p, a, b) = point_on_edge(&mut app, &cube, &cv, rect, 0.2);
        let mid = midpoint(&app, &cube, a, b);
        let faces = app.s.node(&cube).unwrap().mesh().unwrap().mesh.f.len();
        click(&ctx, &mut app, &cv, rect, p, egui::PointerButton::Middle, egui::Modifiers::CTRL, 0.0);
        let pm = app.s.node(&cube).unwrap().mesh().unwrap().mesh.clone();
        assert_eq!(pm.f.len(), faces + 4, "a loop around the cube splits 4 faces");
        let w = world_verts(&app, &cube);
        assert!(w.iter().any(|v| v.distance(mid) < 1e-9), "no new vertex at the edge midpoint {mid}");
        assert!(app.mesh_tool.cut.is_empty());
    }

    /// A sculpt stroke on a mesh with Smooth Mesh Preview on keeps the preview (#44): the level
    /// stays the same during and after the stroke, and the stroke still moves the cage.
    #[test]
    fn sculpt_stroke_keeps_smooth_mesh_preview() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let ball = app.s.create_mesh("polySphere", &Params::new(), None);
        for a in ["sx", "sy", "sz"] {
            app.s.set_attr_f(&ball, a, 8.0);
        }
        app.s.nodes.get_mut(&ball).and_then(|n| n.mesh_mut()).unwrap().smooth_level = 2;
        app.tool = Tool::Sculpt;
        let before = app.s.node(&ball).unwrap().mesh().unwrap().mesh.v.clone();
        let shown_before = viewport::display_mesh(&app.s, &ball, &mut app.smooth_cache, 2).unwrap();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let persp = app.s.find("persp").unwrap();
        let cv = viewport::cam_view(&app.s, &persp, [rect.width(), rect.height()]);
        let c = cv.project(app.s.world_matrix(&ball).transform_point3(DVec3::ZERO), rect).unwrap();
        let b = egui::PointerButton::Primary;
        let m = egui::Modifiers::NONE;
        let frames = [
            vec![egui::Event::PointerMoved(c)],
            vec![egui::Event::PointerButton { pos: c, button: b, pressed: true, modifiers: m }],
            vec![egui::Event::PointerMoved(c + vec2(12.0, 4.0))],
            vec![egui::Event::PointerMoved(c + vec2(24.0, 8.0))],
            vec![egui::Event::PointerMoved(c + vec2(36.0, 12.0))],
            vec![egui::Event::PointerButton { pos: c + vec2(36.0, 12.0), button: b, pressed: false, modifiers: m }],
            vec![],
        ];
        let level = |app: &IncaApp| app.s.node(&ball).unwrap().mesh().unwrap().smooth_level;
        for (i, events) in frames.into_iter().enumerate() {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(i as f64 * 0.05);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("sculpt test"), egui::Sense::click_and_drag());
                let painter = ui.painter().clone();
                sculpt(&mut app, &resp, &cv, rect, &painter);
            });
            out.textures_delta.clear();
            assert_eq!(level(&app), 2, "smooth level changed at frame {i}");
        }
        assert!(app.mesh_tool.sculpt.is_none(), "the stroke should have finished");
        let after = &app.s.node(&ball).unwrap().mesh().unwrap().mesh.v;
        assert!(before.iter().zip(after).any(|(a, b)| a.distance(*b) > 1e-6), "the stroke didn't move any vertex");
        // and the smoothed display follows the sculpted cage
        let shown_after = viewport::display_mesh(&app.s, &ball, &mut app.smooth_cache, 2).unwrap();
        assert_eq!(shown_before.v.len(), shown_after.v.len());
        assert!(shown_before.v.iter().zip(&shown_after.v).any(|(a, b)| a.distance(*b) > 1e-6), "the smooth display didn't update");
    }

    /// With Smooth Mesh Preview on, the sculpt brush aims at the smoothed surface that is drawn,
    /// not the cage around it: a cube's corner lies outside its smoothed shape.
    #[test]
    fn sculpt_aims_at_the_smoothed_surface() {
        let ctx = egui::Context::default();
        let (mut app, cube, cv, rect) = cube_scene(&ctx);
        app.s.nodes.get_mut(&cube).and_then(|n| n.mesh_mut()).unwrap().smooth_level = 2;
        viewport::display_mesh(&app.s, &cube, &mut app.smooth_cache, 2).unwrap();
        let objs = [cube.clone()];
        let w = world_verts(&app, &cube);
        let centre = cv.project(app.s.world_matrix(&cube).transform_point3(DVec3::ZERO), rect).unwrap();
        // the nearest visible cage corner, pulled 4% towards the centre so the cage is surely hit
        let corner = w.iter().filter_map(|v| cv.project(*v, rect)).min_by(|a, b| a.distance(centre).total_cmp(&b.distance(centre)).reverse()).unwrap();
        let p = corner + (centre - corner) * 0.04;
        assert!(hit_mesh_on(&app, &cv, rect, p, &objs, false).is_some(), "the cage should be hit near its corner");
        assert!(hit_mesh_on(&app, &cv, rect, p, &objs, true).is_none(), "the smoothed cube doesn't reach its cage corner");
        // in the middle both hit, the smoothed surface no nearer than the cage
        let cage = hit_mesh_on(&app, &cv, rect, centre, &objs, false).unwrap();
        let shown = hit_mesh_on(&app, &cv, rect, centre, &objs, true).unwrap();
        assert!((shown.1 - cv.eye).length() >= (cage.1 - cv.eye).length() - 1e-9);
        // without the preview the brush aims at the cage as before
        app.s.nodes.get_mut(&cube).and_then(|n| n.mesh_mut()).unwrap().smooth_level = 0;
        assert!(hit_mesh_on(&app, &cv, rect, p, &objs, true).is_some());
    }

    /// Slice Along Plane leaves Multi-Cut for the normal Move-tool session: the Multi-Cut knife
    /// cursor, hover highlights, cut points and slice gestures are suspended, while selection,
    /// component-mode switching and the plane manipulator keep working.
    #[test]
    fn plane_cut_manipulator_uses_move_tool_and_keeps_selection() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let cube = app.s.create_mesh("polyCube", &Params::new(), None);
        for a in ["sx", "sy", "sz"] {
            app.s.set_attr_f(&cube, a, 12.0);
        }
        app.s.select(std::slice::from_ref(&cube), SelMode::Replace);
        app.set_tool(Tool::MultiCut);
        app.show_right = true;
        app.right_tab = crate::app::RightTab::ToolSettings;
        let mut frame = eframe::Frame::_new_kittest();
        let mut run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)));
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, &mut frame));
            out.textures_delta.clear();
            out
        };
        let cursor_is = |out: &egui::FullOutput, want: Option<egui::CustomCursorImage>| {
            let cur = out.platform_output.cursor_image.as_ref();
            want.is_some_and(|ic| cur.is_some_and(|c| c.rgba == ic.rgba && c.size == ic.size))
        };
        run(&mut app, vec![], 0.0);
        let out = run(&mut app, vec![], 0.05);
        // Click the Slice Along Plane YZ button in the Multi-Cut Tool Settings.
        let yz = out
            .shapes
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == "YZ" => Some(t.pos + t.galley.rect.center().to_vec2()),
                _ => None,
            })
            .expect("YZ slice button");
        run(&mut app, vec![egui::Event::PointerMoved(yz)], 0.06);
        run(&mut app, vec![egui::Event::PointerButton { pos: yz, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }], 0.07);
        run(&mut app, vec![egui::Event::PointerButton { pos: yz, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }], 0.08);
        assert!(app.polycut_manip.is_some(), "YZ should create and arm the polyCut manipulator");
        assert_eq!(app.tool, Tool::Select, "Multi-Cut is dropped: Show Manipulator takes over");
        assert!(app.show_manips_tool);
        let hidx = app.s.node(&cube).unwrap().mesh().unwrap().history.len() - 1;
        let h = app.s.history_node(&cube, hidx).expect("polyCut history node");
        assert_eq!(h.ty, "polyCut");
        assert_eq!(h.name, "polyCut1");
        let polycut_id = h.id.clone();
        assert!(app.mesh_tool.cut.is_empty() && app.mesh_tool.slice_click.is_none(), "entering plane cut drops the knife session");

        let rect = app.vps[app.active_vp].rect;
        let vp = app.vps[app.active_vp].clone();
        let cv = viewport::cam_view(&app.s, &vp.camera, [rect.width(), rect.height()]);
        let (center, rot) = slice_manip_pose(&app).expect("manipulator pose is visible");
        let center_px = cv.project(center, rect).unwrap();
        let edge_px = point_on_edge(&mut app, &cube, &cv, rect, 0.25).0;

        // The knife is gone: the plane manipulator uses the normal arrow cursor, not the knife.
        let x_px = center_px + (cv.project(center + rot * DVec3::X, rect).unwrap() - center_px).normalized() * 55.0;
        let out = run(&mut app, vec![egui::Event::PointerMoved(x_px)], 0.1);
        assert!(cursor_is(&out, crate::icons::default_cursor()), "plane manipulator must not show the Multi-Cut knife");
        assert!(app.vp_state.gizmos[app.active_vp].is_focused(), "the +X handle should be under the cursor");

        // Enter (Complete Tool) must not end the Show Manipulator session.
        let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        run(&mut app, vec![enter(true)], 0.102);
        run(&mut app, vec![enter(false)], 0.104);
        assert!(slice_manip_pose(&app).is_some(), "Complete Tool hotkey must leave the plane manipulator alive");

        // Component modes can still be switched (F10 -> Edge) and the plane manipulator stays.
        let f10 = |pressed| egui::Event::Key { key: egui::Key::F10, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        run(&mut app, vec![f10(true)], 0.105);
        run(&mut app, vec![f10(false)], 0.108);
        assert_eq!(app.s.comp_mode, Some(inca_core::scene::CompMode::Edge), "F10 must switch component mode during plane cut");
        assert!(slice_manip_pose(&app).is_some(), "the plane manipulator must survive a component mode switch");

        // MMB away from a handle drives the manipulator's active handle, never Multi-Cut's slice.
        run(&mut app, vec![egui::Event::PointerMoved(edge_px)], 0.11);
        run(&mut app, vec![egui::Event::PointerButton { pos: edge_px, button: egui::PointerButton::Middle, pressed: true, modifiers: egui::Modifiers::NONE }], 0.112);
        run(&mut app, vec![egui::Event::PointerMoved(edge_px + vec2(24.0, 0.0))], 0.114);
        assert!(app.mesh_tool.slice_click.is_none() && app.mesh_tool.slice.is_none(), "MMB must not start a Multi-Cut slice line");
        assert!(app.vp_state.mmb.is_some() || app.vp_state.drag.is_some(), "MMB should drive the plane manipulator");
        run(&mut app, vec![egui::Event::PointerButton { pos: edge_px + vec2(24.0, 0.0), button: egui::PointerButton::Middle, pressed: false, modifiers: egui::Modifiers::NONE }], 0.116);
        assert!(slice_manip_pose(&app).is_some());

        // Clicking an edge drops the plane show (tool dropped) and selects the edge normally;
        // no Multi-Cut point is placed.
        let history_before = app.s.node(&cube).unwrap().mesh().unwrap().history.len();
        run(&mut app, vec![egui::Event::PointerMoved(edge_px)], 0.12);
        run(&mut app, vec![egui::Event::PointerButton { pos: edge_px, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }], 0.13);
        run(&mut app, vec![egui::Event::PointerButton { pos: edge_px, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }], 0.14);
        assert!(!app.s.comp_sel(&cube).e.is_empty(), "clicking an edge must select it in plane cut mode");
        assert!(app.mesh_tool.cut.is_empty() && app.mesh_tool.cut_drag.is_none(), "Multi-Cut must not place points during plane cut");
        assert!(app.polycut_manip.is_none() && app.manip_node.is_none(), "a selection click drops the plane manipulator show");
        assert!(slice_manip_pose(&app).is_none());
        assert_eq!(app.s.node(&cube).unwrap().mesh().unwrap().history.len(), history_before);

        // Selecting the mesh and pressing T recalls the polyCut manipulator even though the
        // selection click cleared the remembered node.
        assert!(app.manip_node.is_none(), "the selection click cleared the remembered node");
        app.show_manipulator();
        assert_eq!(app.polycut_manip, Some((cube.clone(), hidx)), "T on the mesh must recall polyCut1's Show Manipulator");
        assert!(slice_manip_pose(&app).is_some(), "the plane manipulator returns for polyCut1");
        // polyCut1 is exposed in the Outliner; selecting the node and pressing T also recalls it.
        let rows = crate::panels::outliner_dep_rows(&app.s);
        assert!(rows.iter().any(|(_, n, k)| k == "polyCut" && n == "polyCut1"), "polyCut1 must be listed in the Outliner: {rows:?}");
        app.disarm_manip();
        app.dep_sel = Some(polycut_id.clone());
        app.manip_node = Some((cube.clone(), hidx));
        app.show_manipulator();
        assert_eq!(app.polycut_manip, Some((cube.clone(), hidx)), "T must recall polyCut1's Show Manipulator");
        assert!(slice_manip_pose(&app).is_some(), "the plane manipulator returns for polyCut1");
    }
}
