//! Viewport panes: layout, panel menus, mouse interaction (navigation, selection, manipulators), HUD.

use crate::app::{IncaApp, Layout, Tool};
use crate::theme;
use crate::viewport::{self, CamView, Comp, LightMode, ShadeMode};
use egui::{pos2, vec2, Color32, Pos2, Rect, RichText, Sense, Stroke};
use glam::{DMat4, DQuat, DVec3};
use inca_core::math::quat_from_euler_deg;
use inca_core::mesh::epair;
use inca_core::scene::{CompMode, CompPivot, NodeRef, SelMode, Shape};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use transform_gizmo_egui::math::Transform;
use transform_gizmo_egui::prelude::*;

/// Base on-screen manipulator size at settings scale 1.0. Maya's default reads a little larger
/// than transform-gizmo's 75 px, while the user-facing size value stays 1.0.
const MANIP_SIZE: f32 = 115.0;
/// Stroke width used for the manipulator's pick distance and non-Move tools.
const MANIP_STROKE: f32 = 3.0;
/// Move cone height in points; matches transform-gizmo's capped `cone_size_px` for a full arrow.
const MOVE_CONE_HEIGHT: f32 = 20.0;
/// Hover colour for manipulator handles: the pale yellow sampled from Maya's pivot square.
const MANIP_HOVER: Color32 = Color32::from_rgb(255, 211, 149);
/// Colour of the remembered / active handle.
const MANIP_SELECTED: Color32 = Color32::from_rgb(255, 255, 0);
/// Maya's manipulator cyan: the same cyan as the wireframe hilite (`viewport::C_HILITE`).
/// Used by the Rotate rings, the Show Manipulator view ring and the selected-axis centre square.
const VIEW_ROTATE_CYAN: Color32 = Color32::from_rgb(135, 199, 255);
/// Manipulator axis colours, Maya's pure red / green / blue for X / Y / Z.
const AXIS_COLORS: [Color32; 3] = [Color32::from_rgb(255, 0, 0), Color32::from_rgb(0, 255, 0), Color32::from_rgb(0, 0, 255)];
/// The Move centre square at rest: Maya's bright yellow.
const MOVE_CENTER_IDLE: Color32 = Color32::from_rgb(255, 255, 0);
/// The Move centre square under the cursor: Maya's pale yellow, distinct from the bright idle one.
const MOVE_CENTER_HOVER: Color32 = Color32::from_rgb(255, 211, 149);

/// Camera navigation mode of an Alt+drag in progress (JS `onDown`).
#[derive(Clone, Copy, PartialEq)]
pub enum NavMode {
    Tumble,
    Track,
    Dolly,
}

#[derive(Clone, Copy, PartialEq)]
enum SelectCursor {
    Neutral,
    Add,
    Remove,
}

/// A Shift+MMB / Shift+LMB drag waiting for enough movement to choose an axis (JS `middleDrag` auto mode).
#[derive(Clone, Copy)]
pub struct AutoDrag {
    pub vp: usize,
    pub button: egui::PointerButton,
    /// press position; the axis is chosen from the drag since this point
    pub origin: Pos2,
    pub tool: Tool,
    pub pivot: DVec3,
    pub rot: DQuat,
}

/// Maya's marquee drag: the box follows the pointer; while Alt is held the shape is frozen and
/// the button moves the box; releasing Alt resumes drawing from the moved start. Releasing the
/// button selects the contents and removes the box.
pub struct Marquee {
    pub vp: usize,
    pub start: Pos2,
    pub end: Pos2,
    /// pointer anchor while Alt freezes the shape; Some = the box is being moved
    pub move_from: Option<Pos2>,
}

pub struct VpState {
    pub gizmos: Vec<Gizmo>,
    pub drag: Option<GizmoDrag>,
    pub marquee: Option<Marquee>,
    /// Lasso outline / paint stroke points of the drag in progress.
    pub stroke: Vec<Pos2>,
    pub nav: Option<(usize, NavMode)>,
    pub snap_step: f64,
    pub snap_angle: f64,
    pub snap_scale: f64,
    /// Discrete move / rotate / scale, as JS `Manip.discrete` (separate from the grid toggle)
    pub discrete: [bool; 3],
    /// points placed by the curve / polygon creation tools
    pub tool_pts: Vec<DVec3>,
    /// the manipulator's active handle per mode (move, rotate, scale), as JS `Manip.activeAxis`;
    /// MMB drags it from anywhere and a click on a handle remembers it
    pub active_handles: [Option<GizmoMode>; 3],
    /// an MMB manipulator drag is in progress in this viewport
    pub mmb: Option<usize>,
    /// a forced handle drag in this viewport (Ctrl+LMB plane / auto axis) and the button driving it
    pub force_handle: Option<(usize, GizmoMode, egui::PointerButton)>,
    /// a Shift+drag waiting to choose the axis nearest the mouse direction
    pub auto_drag: Option<AutoDrag>,
    /// the handle under the cursor when the button went down
    pub press_handle: Option<GizmoMode>,
    /// Three Point Arc editing: point being dragged (0-2, 3 = centre) and the last drag position
    pub arc_drag: Option<usize>,
    pub arc_anchor: Option<DVec3>,
    /// Inputs of the last rendered 3D image per viewport, so UI-only repaints can reuse it.
    pub render_keys: [Option<u64>; 4],
    /// Transform used to draw the manipulator last frame. The viewport image is rendered before
    /// interaction, so during a drag the object on screen is one frame behind the current drag
    /// result; drawing the gizmo from the previous result keeps it attached to the rendered object.
    pub gizmo_draw_tf: [Option<Transform>; 4],
    /// While an MMB / Shift+MMB drag is active, only this handle is drawn.
    pub gizmo_solo: [Option<GizmoMode>; 4],
    /// Tab+drag select in progress: the components it has already toggled, and the last point
    pub tab_drag: Option<(HashSet<String>, Option<Pos2>)>,
    /// Edit Pivot snap target under the cursor: (cursor/view/scene key, when picked, target).
    /// Re-picked only when the key changes, at most every 30 ms while the cursor moves.
    pub pivot_snap: Option<(u64, std::time::Instant, Option<PivotSnapTarget>)>,
}

impl Default for VpState {
    fn default() -> Self {
        VpState {
            pivot_snap: None,
            gizmos: (0..4).map(|_| Gizmo::default()).collect(),
            drag: None,
            marquee: None,
            stroke: vec![],
            nav: None,
            snap_step: 1.0,
            snap_angle: 15.0,
            snap_scale: 1.0,
            discrete: [false; 3],
            tool_pts: vec![],
            active_handles: [None; 3],
            mmb: None,
            force_handle: None,
            auto_drag: None,
            press_handle: None,
            arc_drag: None,
            arc_anchor: None,
            render_keys: [None; 4],
            gizmo_draw_tf: [None; 4],
            gizmo_solo: [None; 4],
            tab_drag: None,
        }
    }
}

/// Manipulator mode slot: move, rotate, scale (the JS `Manip.activeAxis` keys).
pub fn mode_index(tool: Tool) -> usize {
    match tool {
        Tool::Rotate => 1,
        Tool::Scale => 2,
        _ => 0,
    }
}

impl VpState {
    pub fn active_handle(&self, tool: Tool) -> Option<GizmoMode> {
        self.active_handles[mode_index(tool)]
    }
    pub fn reset_active_handle(&mut self, tool: Tool) {
        self.active_handles[mode_index(tool)] = None;
    }
}

/// Geometry snapshot at drag start: components move differently for meshes (polyTweak
/// history) and curves (CVs are the shape).
pub enum DragGeom {
    Mesh(Arc<inca_core::mesh::PolyMesh>),
    Curve(inca_core::curves::Curve),
}

/// Extrude manipulator drag state: the node's translate and local transform at drag start.
#[derive(Clone, Debug)]
pub struct ExtrudeDrag {
    pub id: String,
    pub idx: usize,
    pub t0: DVec3,
    pub ltz0: f64,
    pub normal: DVec3,
    pub scale0: DVec3,
    pub rot0: [f64; 3],
    pub frame_mesh: DQuat,
    pub obj_q: DQuat,
}

pub struct GizmoDrag {
    pub vp: usize,
    pub start: Transform,
    pub cur: Transform,
    pub objects: Vec<(String, DMat4)>,
    /// object local scales at drag start, for signed scale edits without matrix decomposition
    pub local_scales: Vec<DVec3>,
    pub comps: Vec<(String, Vec<u32>, DragGeom)>,
    pub tool: Tool,
    /// Edit Pivot drag: start world pivots of the objects
    pub pivots: Option<Vec<DVec3>>,
    /// Edit Pivot in component mode: start world pivot of the component manipulator
    pub comp_pivot: Option<DVec3>,
    /// undo stack length before this drag's checkpoint (a click with no movement removes it)
    pub undo_len: usize,
    /// per comps entry: soft selection weights (empty = all 1) and symmetry partner map
    pub weights: Vec<Vec<f64>>,
    pub mirror: Vec<Option<Vec<i64>>>,
    /// Extrude manipulator drag: the node's translate and local transform at drag start.
    pub extrude: Option<ExtrudeDrag>,
    /// polyCut Show Manipulator drag: normal gizmo axis and initial world half-extents.
    pub slice: Option<(usize, f64, f64)>,
    /// the handle being dragged
    pub handle: Option<GizmoMode>,
    /// Ctrl+LMB/MMB on a Scale axis: the axis that stays locked while the other two scale.
    /// `None` for a direct plane-handle drag, where the two free axes are highlighted instead.
    pub axis_lock: Option<usize>,
    /// press position of a JS-style drag (MMB / Shift auto-axis), where rotate and scale use
    /// `middleDrag`'s dx maths rather than the TransformControls handle geometry
    pub js_drag: Option<Pos2>,
    /// where the drag was pressed; the JS grid snap slides the start point's screen position by
    /// the mouse delta from here (`_dragPx0`), preserving the grab offset on the centre handle
    pub press_px: Pos2,
    /// Forced-handle (MMB / Shift auto-axis) drags: transform-gizmo clamps the picked axis start
    /// point to the arrow, then measures from the infinite axis line. The first result therefore
    /// contains a jump from the object to the cursor; subtracting this one-shot bias keeps the
    /// object at its real position. Later results are already incremental.
    pub rebase: Option<DVec3>,
}

impl VpState {
    pub fn live_meshes(&self) -> HashSet<String> {
        self.drag.as_ref().map(|d| d.comps.iter().map(|c| c.0.clone()).collect()).unwrap_or_default()
    }
}

fn tf_matrix(t: &Transform) -> DMat4 {
    DMat4::from_scale_rotation_translation(DVec3::from(t.scale), DQuat::from(t.rotation), DVec3::from(t.translation))
}

/// Everything the 3D pass depends on. If it is unchanged, a repaint caused by menus,
/// toolbar hover, panels etc. can reuse the previous viewport texture.
fn vp_render_key(app: &IncaApp, idx: usize, px: [u32; 2], cv: &CamView) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.s.rev.hash(&mut h);
    app.s.time.current.to_bits().hash(&mut h);
    app.s.project.hash(&mut h);
    px.hash(&mut h);
    app.bg_mode.hash(&mut h);
    app.prefs.smooth_divisions.hash(&mut h);
    format!("{:?}", app.s.comp_mode).hash(&mut h);
    app.s.sel.hash(&mut h);
    app.s.hilite().hash(&mut h);
    app.s.lead().hash(&mut h);
    app.viz.ghost_gen.hash(&mut h);
    format!("{:?}", app.vps[idx]).hash(&mut h);
    app.soft.on.hash(&mut h);
    app.soft.radius.to_bits().hash(&mut h);
    app.soft.linear.hash(&mut h);
    let mut live: Vec<String> = app.vp_state.live_meshes().into_iter().collect();
    live.sort();
    live.hash(&mut h);
    format!("{:?}", app.tool).hash(&mut h);
    app.live_surface.hash(&mut h);
    let o = &app.mesh_opts;
    o.live_wire_overlay.hash(&mut h);
    o.live_mesh_color_on.hash(&mut h);
    o.live_mesh_alpha_on.hash(&mut h);
    o.live_mesh_alpha.to_bits().hash(&mut h);
    for c in o.live_wire_color.into_iter().chain(o.live_mesh_color) {
        c.to_bits().hash(&mut h);
    }
    // Display > Polygons > Soft/Hard Edges changes the drawn wire without a scene change
    let mut soft_hard: Vec<&String> = app.overlay_softhard.iter().collect();
    soft_hard.sort();
    soft_hard.hash(&mut h);
    for x in cv.view_proj().to_cols_array() {
        x.to_bits().hash(&mut h);
    }
    h.finish()
}

pub fn viewports(app: &mut IncaApp, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
    let full = ui.available_rect_before_wrap();
    let panes: Vec<(usize, Rect)> = match app.layout {
        Layout::Single => vec![(app.active_vp, full)],
        Layout::Four => {
            let (w, h) = (full.width() / 2.0, full.height() / 2.0);
            let r = |x: f32, y: f32| Rect::from_min_size(pos2(full.min.x + x * w, full.min.y + y * h), vec2(w, h)).shrink(1.0);
            vec![(1, r(0.0, 0.0)), (0, r(1.0, 0.0)), (2, r(0.0, 1.0)), (3, r(1.0, 1.0))]
        }
        Layout::TwoSide => {
            let w = full.width() / 2.0;
            vec![(0, Rect::from_min_size(full.min, vec2(w, full.height())).shrink(1.0)), (1, Rect::from_min_size(pos2(full.min.x + w, full.min.y), vec2(w, full.height())).shrink(1.0))]
        }
        Layout::TwoStack => {
            let h = full.height() / 2.0;
            vec![(0, Rect::from_min_size(full.min, vec2(full.width(), h)).shrink(1.0)), (2, Rect::from_min_size(pos2(full.min.x, full.min.y + h), vec2(full.width(), h)).shrink(1.0))]
        }
        Layout::Three => {
            let (w, h) = (full.width() / 2.0, full.height() / 2.0);
            let r = |x: f32, y: f32, hh: f32| Rect::from_min_size(pos2(full.min.x + x * w, full.min.y + y * h), vec2(w, hh)).shrink(1.0);
            vec![(0, r(0.0, 0.0, full.height())), (1, r(1.0, 0.0, h)), (2, r(1.0, 1.0, h))]
        }
    };
    // Maya's active panel follows the mouse in a multi-pane layout, so Space maximizes the
    // viewport under the cursor instead of the last clicked one.
    if app.layout != Layout::Single && !ui.ctx().input(|i| i.pointer.any_down()) && app.marking.is_none() {
        if let Some(p) = ui.ctx().input(|i| i.pointer.hover_pos()) {
            if let Some(&(idx, _)) = panes.iter().find(|(_, r)| r.contains(p)) {
                app.active_vp = idx;
            }
        }
    }
    ui.allocate_rect(full, Sense::hover());
    for (idx, rect) in panes {
        pane(app, ui, frame, idx, rect);
    }
    // drop GPU buffers of deleted meshes
    if let Some(g) = app.gpu.as_mut() {
        let keep: HashSet<String> = app.s.nodes.values().filter(|n| n.mesh().is_some()).map(|n| n.id.clone()).collect();
        g.retain_meshes(&keep);
    }
    // drop cached mesh statistics of deleted meshes
    let alive: HashSet<&str> = app.s.nodes.keys().map(|k| k.as_str()).collect();
    app.stats_cache.retain(|k, _| alive.contains(k.as_str()));
    app.mesh_cache.retain(&alive);
}

fn pane(app: &mut IncaApp, ui: &mut egui::Ui, frame: &mut eframe::Frame, idx: usize, rect: Rect) {
    let bar = Rect::from_min_size(rect.min, vec2(rect.width(), 20.0));
    let tools = Rect::from_min_size(pos2(rect.min.x, bar.max.y), vec2(rect.width(), 24.0));
    let img_rect = Rect::from_min_max(pos2(rect.min.x, tools.max.y), rect.max);
    // ---- panel menu bar and icon toolbar
    ui.painter().rect_filled(bar.union(tools), 0.0, theme::BG);
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
    panel_menus(app, &mut bar_ui, idx);
    let mut tool_ui = ui.new_child(egui::UiBuilder::new().max_rect(tools.shrink2(vec2(2.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    tool_ui.set_clip_rect(tools);
    panel_toolbar(app, &mut tool_ui, idx);
    app.vps[idx].rect = img_rect;
    let ppp = ui.ctx().pixels_per_point();
    let px = [(img_rect.width() * ppp).round().max(1.0) as u32, (img_rect.height() * ppp).round().max(1.0) as u32];
    let cv = viewport::cam_view(&app.s, &app.vps[idx].camera.clone(), [img_rect.width(), img_rect.height()]);
    let render_key = vp_render_key(app, idx, px, &cv);
    let force_render = crate::anim_extras::ghosts_visible(&app.viz) || !app.viz.trails.is_empty();
    // ---- render
    if let (Some(rs), Some(gpu)) = (frame.wgpu_render_state(), app.gpu.as_mut()) {
        let tex = {
            let mut r = rs.renderer.write();
            gpu.target(&mut r, idx, px)
        };
        if force_render || app.vp_state.render_keys[idx] != Some(render_key) {
            let live = app.vp_state.live_meshes();
            let soft = app.soft.on.then_some((app.soft.radius, app.soft.linear));
            let live_surface = app.live_surface.clone();
            let live_id = live_surface.as_deref().filter(|id| app.s.node(id).is_some());
            let live_style = live_id.filter(|_| matches!(app.tool, Tool::MultiCut | Tool::QuadDraw)).map(|_| {
                let o = &app.mesh_opts;
                viewport::LiveConstraintStyle {
                    wire_overlay: o.live_wire_overlay,
                    wire_color: o.live_wire_color,
                    mesh_color: o.live_mesh_color_on,
                    color: o.live_mesh_color,
                    mesh_alpha: o.live_mesh_alpha_on,
                    alpha: o.live_mesh_alpha as f32,
                }
            });
            let mut draws = viewport::build_draws(&app.s, &app.vps[idx], &cv, gpu, &mut app.smooth_cache, &live, &mut app.mesh_cache, soft, app.prefs.smooth_divisions, &app.overlay_softhard, live_id, live_style);
            draws.extend(crate::anim_extras::draws(&app.viz));
            let mut fu = viewport::frame_uniform(&app.s, &app.vps[idx], &cv, app.bg_mode);
            // screen-space line stipple: the fragment's position is in physical pixels, while
            // `cv.size` is in logical points
            fu.render[2] = ppp;
            let mut sky_warning = None;
            if fu.sky[0] > 1.5 {
                match viewport::sky_texture_file(&app.s, &app.vps[idx]) {
                    Some(file) => match gpu.prepare_sky(app.s.project.as_deref(), &file) {
                        viewport::gpu::SkyLoad::Ready => {}
                        viewport::gpu::SkyLoad::Failed(e) => {
                            fu.sky[0] = 1.0;
                            sky_warning = Some(format!("Sky dome texture could not be loaded: {file} ({e})"));
                        }
                        viewport::gpu::SkyLoad::Unavailable => fu.sky[0] = 1.0,
                    },
                    None => fu.sky[0] = 1.0,
                }
            }
            gpu.render(idx, &fu, &draws);
            if let Some(w) = sky_warning {
                app.warn(w);
            }
            app.vp_state.render_keys[idx] = Some(render_key);
        }
        ui.painter().image(tex, img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        ui.painter().rect_filled(img_rect, 0.0, Color32::from_rgb(60, 64, 70));
        ui.painter().text(img_rect.center(), egui::Align2::CENTER_CENTER, "wgpu renderer unavailable", egui::FontId::proportional(14.0), Color32::WHITE);
    }
    let resp = ui.interact(img_rect, egui::Id::new(("vp", idx)), Sense::click_and_drag());
    let painter = ui.painter_at(img_rect);
    viewport::draw_particles(&app.s, &app.vps[idx], &cv, &painter);
    viewport::draw_annotations(&app.s, &app.vps[idx], &cv, &painter);
    crate::anim_extras::overlay(app, &cv, img_rect, &painter);
    // Alt navigation (and the frames of a tumble/pan/dolly it started) must not preselect:
    // Maya never highlights components while the camera moves. Edit Pivot owns the highlight
    // while it is on: its snap target would otherwise overlap the normal face preselection.
    let navigating = ui.input(|i| i.modifiers.alt) || app.vp_state.nav.is_some();
    let hover = if app.vp_state.drag.is_none() && !navigating && !app.pivot_mode && app.marking.is_none() && app.tool.is_select() && app.prefs.preselect { resp.hover_pos() } else { None };
    let hover_comp = hover.and_then(|h| hover_pick(app, ui.ctx(), idx, &cv, h));
    let hover_selected = hover_comp.as_ref().is_some_and(|(id, c)| comp_is_selected(app, id, c));
    viewport::draw_component_overlay(&app.s, &app.vps[idx], &cv, &painter, hover_comp.as_ref().map(|(id, c)| (id.as_str(), c, hover_selected)));
    viewport::draw_curve_components(&app.s, &app.vps[idx], &cv, &painter);
    viewport::draw_gate(&app.s, &app.vps[idx], &painter);
    mesh_overlays(app, &cv, img_rect, &painter);
    crate::mesh_tools::draw_slice_manip_plane(app, &cv, img_rect, &painter);
    if (resp.hovered() || resp.dragged()) && app.active_vp != idx && (resp.clicked() || resp.drag_started() || ui.input(|i| i.pointer.any_pressed())) {
        app.active_vp = idx;
    }
    let active = app.active_vp == idx;
    if active && app.layout != Layout::Single {
        painter.rect_stroke(img_rect.shrink(0.5), 0.0, Stroke::new(2.0, theme::HI), egui::StrokeKind::Inside);
    }
    interact(app, ui, idx, &resp, &cv, &painter);
    hud(app, idx, &cv, &painter);
    if active {
        manip_size_readout(app, ui, img_rect);
        inview_editor(app, ui, img_rect);
    }
}

/// The camera node used by a viewport.
fn active_camera_id(app: &IncaApp, idx: usize) -> Option<String> {
    viewport::camera_id(&app.s, &app.vps[idx].camera)
}

/// Open the file picker for a camera image plane (still image).
pub(crate) fn import_image_plane(app: &mut IncaApp, idx: usize) {
    if let Some(cam) = active_camera_id(app, idx) {
        import_image_plane_for_camera(app, cam);
    }
}

/// Open the file picker for a camera image plane movie.
pub(crate) fn import_movie_plane(app: &mut IncaApp, idx: usize) {
    if let Some(cam) = active_camera_id(app, idx) {
        import_movie_plane_for_camera(app, cam);
    }
}

/// Detach a locked image plane into a free world plane, preserving its on-screen
/// centre and size, and keep the source camera as the look-through camera.
pub(crate) fn detach_image_plane(app: &mut IncaApp, id: &str) {
    let Some(n) = app.s.node(id) else { return };
    let Shape::ImagePlane(p) = &n.shape else { return };
    let Some(parent_id) = n.parent.clone() else { return };
    let Some(Shape::Camera(cam)) = app.s.node(&parent_id).map(|n| &n.shape) else { return };
    let cam_name = app.s.name_of(&parent_id);
    let locked = p.locked_to_camera;
    let (center, world_w, world_h) = if locked {
        let parent_wm = app.s.world_matrix(&parent_id);
        let m = viewport::locked_plane_metrics(p, cam);
        let squeeze = p.squeeze_correction.clamp(1e-3, 1e3);
        (parent_wm.transform_point3(m.center), m.world_w * squeeze, m.world_h)
    } else {
        (DVec3::ZERO, 0.0, 0.0)
    };
    app.s.checkpoint("detach image plane");
    if let Some(n) = app.s.nodes.get_mut(id) {
        if let Shape::ImagePlane(p) = &mut n.shape {
            if locked {
                p.locked_to_camera = false;
                p.image_center_x = center.x;
                p.image_center_y = center.y;
                p.image_center_z = center.z;
                p.width = world_w;
                p.height = world_h;
            }
            if p.look_through_camera.is_empty() {
                p.look_through_camera = cam_name;
            }
        }
    }
    app.s.reparent(id, None, None);
    app.s.touch();
}

pub(crate) fn import_image_plane_for_camera(app: &mut IncaApp, cam: String) {
    app.windows_state.file_dialog.request_with_options(crate::file_dialog::FileSpec {
        title: "Import Image Plane",
        confirm: "Import",
        mode: crate::file_dialog::FileMode::Open,
        filters: vec![crate::file_dialog::FileFilter { label: "Images", exts: &["png", "jpg", "jpeg", "tga", "bmp", "tif", "tiff"] }],
        start_dir: crate::project::default_dir(app, ""),
        file_name: String::new(),
        on_pick: Box::new(move |app, path| create_image_plane_from_file(app, &cam, &path, false)),
    }, false);
}

pub(crate) fn import_movie_plane_for_camera(app: &mut IncaApp, cam: String) {
    app.windows_state.file_dialog.request_with_options(crate::file_dialog::FileSpec {
        title: "Import Movie Plane",
        confirm: "Import",
        mode: crate::file_dialog::FileMode::Open,
        filters: vec![crate::file_dialog::FileFilter { label: "Movies", exts: inca_core::movie::MOVIE_EXTENSIONS }],
        start_dir: crate::project::default_dir(app, "movies"),
        file_name: String::new(),
        on_pick: Box::new(move |app, path| create_image_plane_from_file(app, &cam, &path, true)),
    }, false);
}

/// Replace the image on an existing imagePlane node (Attribute Editor button).
pub(crate) fn replace_image_plane_image(app: &mut IncaApp, node: String) {
    app.windows_state.file_dialog.request_with_options(crate::file_dialog::FileSpec {
        title: "Replace Image Plane",
        confirm: "Replace",
        mode: crate::file_dialog::FileMode::Open,
        filters: vec![crate::file_dialog::FileFilter { label: "Images", exts: &["png", "jpg", "jpeg", "tga", "bmp", "tif", "tiff"] }],
        start_dir: crate::project::default_dir(app, ""),
        file_name: String::new(),
        on_pick: Box::new(move |app, path| {
            if image::image_dimensions(&path).is_err() {
                app.warn(format!("Could not read image plane image: {}", path.display()));
                return;
            }
            app.s.checkpoint("image plane");
            if let Some(n) = app.s.nodes.get_mut(&node) {
                if let Shape::ImagePlane(p) = &mut n.shape {
                    p.image_name = path.display().to_string();
                    p.ty = 0;
                }
            }
            app.s.touch();
        }),
    }, false);
}

/// Replace the movie on an existing imagePlane node (Attribute Editor button).
pub(crate) fn replace_image_plane_movie(app: &mut IncaApp, node: String) {
    app.windows_state.file_dialog.request_with_options(crate::file_dialog::FileSpec {
        title: "Replace Image Plane Movie",
        confirm: "Replace",
        mode: crate::file_dialog::FileMode::Open,
        filters: vec![crate::file_dialog::FileFilter {
            label: "Movies",
            exts: inca_core::movie::MOVIE_EXTENSIONS,
        }],
        start_dir: crate::project::default_dir(app, "movies"),
        file_name: String::new(),
        on_pick: Box::new(move |app, path| {
            let file = path.display().to_string();
            if let Err(e) = inca_core::movie::movie_size(&file) {
                app.warn(format!("Could not read image plane movie: {} ({e})", path.display()));
                return;
            }
            let (anim_start, current) = (app.s.time.anim_start, app.s.time.current);
            app.s.checkpoint("image plane movie");
            if let Some(n) = app.s.nodes.get_mut(&node) {
                n.expressions.entry("frameExtension".into()).or_insert_with(|| "frame".into());
                if let Shape::ImagePlane(p) = &mut n.shape {
                    p.image_name = file;
                    p.ty = 2;
                    p.use_frame_extension = true;
                    p.sync_movie_timeline(anim_start, current);
                }
            }
            app.s.apply_expressions();
            app.s.touch();
        }),
    }, false);
}

fn create_image_plane_from_file(app: &mut IncaApp, cam: &str, path: &std::path::Path, movie: bool) {
    if movie {
        if let Err(e) = inca_core::movie::movie_size(&path.display().to_string()) {
            app.warn(format!("Could not read image plane movie: {} ({e})", path.display()));
            return;
        }
    } else if image::image_dimensions(path).is_err() {
        app.warn(format!("Could not read image plane image: {}", path.display()));
        return;
    }
    let Some(cam_node) = app.s.node(cam) else { return };
    let Shape::Camera(shape) = &cam_node.shape else { return };
    let (size_x, size_y) = (shape.horizontal_film_aperture, shape.vertical_film_aperture);
    let mut plane = inca_core::scene::ImagePlaneShape::default();
    plane.image_name = path.display().to_string();
    plane.size_x = size_x;
    plane.size_y = size_y;
    if movie {
        plane.ty = 2;
        plane.use_frame_extension = true;
        plane.sync_movie_timeline(app.s.time.anim_start, app.s.time.current);
    }
    app.s.checkpoint(if movie { "image plane movie" } else { "image plane" });
    let id = app.s.create_image_plane(cam, "imagePlane1", plane);
    if movie {
        if let Some(n) = app.s.nodes.get_mut(&id) {
            n.expressions.insert("frameExtension".into(), "frame".into());
        }
        app.s.apply_expressions();
    }
    app.s.select(std::slice::from_ref(&id), SelMode::Replace);
    app.s.touch();
    app.help = format!("{}: {}", if movie { "Movie image plane" } else { "Image plane" }, path.display());
}

fn panel_menus(app: &mut IncaApp, ui: &mut egui::Ui, idx: usize) {
    use crate::menus::{panel_bar, MenuSource};
    ui.spacing_mut().button_padding = vec2(4.0, 0.0);
    let titles = ["View", "Shading", "Lighting", "Show", "Renderer", "Panels"];
    panel_bar(app, ui, MenuSource::Panel(idx), &titles, true, |app, ui, title| panel_menu_body(app, ui, idx, title));
}

/// The active panel's menu items for one title (also used by the hotbox's pane-specific row).
pub(crate) fn panel_menu_body(app: &mut IncaApp, ui: &mut egui::Ui, idx: usize, title: &str) {
    use crate::menus::{menu_check, menu_item, menu_item_ext, menu_radio, menu_selectable, menu_submenu};
    let cam = app.vps[idx].camera.clone();
    match title {
        "View" => {
        if menu_item(app, ui, "Select Camera") {
            select_camera(app, idx);
        }
        if menu_item_ext(app, ui, app.can_undo_view(idx), "Undo View Change", "Alt+Z") {
            app.active_vp = idx;
            app.undo_view(idx);
        }
        if menu_item_ext(app, ui, app.can_redo_view(idx), "Redo View Change", "Alt+Y") {
            app.active_vp = idx;
            app.redo_view(idx);
        }
        if menu_item_ext(app, ui, true, "Default View", "Alt+Home") {
            app.active_vp = idx;
            app.push_view_change(idx);
            viewport::default_view(&mut app.s, &cam);
        }
        if menu_item(app, ui, "Look at Selection") {
            // JS `lookAtSelection` unions the selected objects' bounding boxes, not components
            let b = viewport::selected_objects_bbox(&app.s);
            if !b.is_empty() {
                app.active_vp = idx;
                app.push_view_change(idx);
                viewport::look_at(&mut app.s, &cam, b.center());
            }
        }
        if menu_item_ext(app, ui, true, "Frame All", "A") {
            app.active_vp = idx;
            app.action("frameAll");
        }
        if menu_item_ext(app, ui, true, "Frame Selection", "F") {
            app.active_vp = idx;
            app.action("frameSelected");
        }
        ui.separator();
        menu_submenu(ui, "Image Plane", |ui| {
            if menu_item(app, ui, "Import Image...") {
                import_image_plane(app, idx);
            }
            if menu_item(app, ui, "Import Movie...") {
                import_movie_plane(app, idx);
            }
            // Maya lists the image planes attached to the panel camera here; a free plane
            // detached from the camera still belongs to its look-through camera.
            let plane_list: Vec<(String, String)> = active_camera_id(app, idx)
                .map(|cam| {
                    let cam_name = app.s.name_of(&cam);
                    app.s.nodes.values().filter_map(|n| {
                        let Shape::ImagePlane(p) = &n.shape else { return None };
                        let attached = n.parent.as_deref() == Some(cam.as_str());
                        let free_for_cam = n.parent.is_none() && p.look_through_camera == cam_name;
                        (attached || free_for_cam).then(|| (n.id.clone(), n.name.clone()))
                    }).collect()
                })
                .unwrap_or_default();
            if plane_list.is_empty() {
                crate::menus::menu_disabled(ui, "Image Plane Attributes");
            } else {
                menu_submenu(ui, "Image Plane Attributes", |ui| {
                    for (id, name) in &plane_list {
                        if menu_item(app, ui, name) {
                            app.select_names(std::slice::from_ref(id), SelMode::Replace);
                            app.action("attributeEditor");
                        }
                    }
                });
            }
        });
        ui.separator();
        menu_submenu(ui, "Camera Settings", |ui| {
            if menu_check(app, ui, app.vps[idx].res_gate, "Resolution Gate") {
                app.vps[idx].res_gate = !app.vps[idx].res_gate;
                app.vps[idx].film_gate = false;
            }
            if menu_check(app, ui, app.vps[idx].film_gate, "Film Gate") {
                app.vps[idx].film_gate = !app.vps[idx].film_gate;
                app.vps[idx].res_gate = false;
            }
            if menu_check(app, ui, app.prefs.ortho_tumble, "Orthographic Tumble") {
                app.prefs.ortho_tumble = !app.prefs.ortho_tumble;
            }
        });
        if menu_item(app, ui, "Camera Attribute Editor...") {
            select_camera(app, idx);
            app.action("attributeEditor");
        }
        ui.separator();
        menu_submenu(ui, "Predefined Bookmarks", |ui| {
            for (l, t, r) in BOOKMARKS {
                if menu_item(app, ui, l) {
                    let ortho = viewport::camera_id(&app.s, &cam).and_then(|id| app.s.node(&id)).is_some_and(|n| matches!(&n.shape, Shape::Camera(c) if c.ortho));
                    if !ortho {
                        viewport::set_view(&mut app.s, &cam, *t, *r, Some((t[0] * t[0] + t[1] * t[1] + t[2] * t[2]).sqrt()));
                    }
                }
            }
        });
        }
        "Shading" => {
        let mut backface = app.backface;
        if menu_radio(app, ui, app.vps[idx].shade == ShadeMode::Wire, "Wireframe  4") {
            app.vps[idx].shade = ShadeMode::Wire;
            if app.vps[idx].lights == LightMode::All {
                app.vps[idx].lights = LightMode::Default;
            }
        }
        if menu_radio(app, ui, app.vps[idx].shade == ShadeMode::Shaded, "Smooth Shade All  5") {
            app.vps[idx].shade = ShadeMode::Shaded;
            if app.vps[idx].lights == LightMode::All {
                app.vps[idx].lights = LightMode::Default;
            }
        }
        // JS "Bounding Box" also switches to wireframe in this release
        if menu_selectable(app, ui, false, "Bounding Box") {
            app.vps[idx].shade = ShadeMode::Wire;
            if app.vps[idx].lights == LightMode::All {
                app.vps[idx].lights = LightMode::Default;
            }
        }
        ui.separator();
        if menu_check(app, ui, app.vps[idx].wire_on_shaded, "Wireframe on Shaded") {
            app.vps[idx].wire_on_shaded = !app.vps[idx].wire_on_shaded;
        }
        if menu_check(app, ui, app.vps[idx].xray, "X-Ray  Alt+A") {
            app.vps[idx].xray = !app.vps[idx].xray;
        }
        if menu_check(app, ui, backface, "Backface Culling") {
            backface = !backface;
        }
        ui.separator();
        let tex = app.vps[idx].shade == ShadeMode::Textured;
        if menu_check(app, ui, tex, "Hardware Texturing  6") {
            app.vps[idx].shade = if !tex { ShadeMode::Textured } else { ShadeMode::Shaded };
            if app.vps[idx].lights == LightMode::All {
                app.vps[idx].lights = LightMode::Default;
            }
        }
        if backface != app.backface {
            app.set_backface(backface);
        }
        }
        "Lighting" => {
        if menu_radio(app, ui, app.vps[idx].lights == LightMode::Default, "Use Default Lighting") {
            app.vps[idx].lights = LightMode::Default;
        }
        if menu_radio(app, ui, app.vps[idx].lights == LightMode::All, "Use All Lights  7") {
            app.vps[idx].lights = LightMode::All;
        }
        if menu_radio(app, ui, app.vps[idx].lights == LightMode::Flat, "Use Flat Lighting") {
            app.vps[idx].lights = LightMode::Flat;
        }
        if menu_radio(app, ui, app.vps[idx].lights == LightMode::None, "Use No Lights") {
            app.vps[idx].lights = LightMode::None;
        }
        ui.separator();
        if menu_check(app, ui, app.vps[idx].shadows, "Shadows") {
            app.vps[idx].shadows = !app.vps[idx].shadows;
        }
        if app.vps[idx].shadows && app.vps[idx].lights != LightMode::All {
            crate::menus::menu_note(ui, "Shadows need \"Use All Lights\" (7)");
        }
        }
        "Show" => {
        menu_submenu(ui, "Isolate Select", |ui| {
            if menu_check(app, ui, app.vps[idx].isolate.is_some(), "View Selected") {
                app.active_vp = idx;
                app.action("isolateSelect");
            }
            if menu_item(app, ui, "Add Selected Objects") {
                let sel = app.s.sel.clone();
                let iso = app.vps[idx].isolate.get_or_insert_with(Vec::new);
                for id in sel {
                    if !iso.contains(&id) {
                        iso.push(id);
                    }
                }
            }
            if menu_item(app, ui, "Remove Selected Objects") {
                let sel = app.s.sel.clone();
                if let Some(iso) = app.vps[idx].isolate.as_mut() {
                    iso.retain(|i| !sel.contains(i));
                }
            }
        });
        ui.separator();
        if menu_item(app, ui, "All") {
            let v = &mut app.vps[idx];
            v.show_all(true);
            v.hud = true;
            v.show_manips = true;
        }
        if menu_item(app, ui, "None") {
            app.vps[idx].show_all(false);
        }
        ui.separator();
        if menu_check(app, ui, app.vps[idx].show_curves, "NURBS Curves") {
            app.vps[idx].show_curves = !app.vps[idx].show_curves;
        }
        if menu_check(app, ui, app.vps[idx].show_nurbs, "NURBS Surfaces") {
            app.vps[idx].show_nurbs = !app.vps[idx].show_nurbs;
        }
        if menu_check(app, ui, app.vps[idx].show_meshes, "Polygons") {
            app.vps[idx].show_meshes = !app.vps[idx].show_meshes;
        }
        if menu_check(app, ui, app.vps[idx].show_lights, "Lights") {
            app.vps[idx].show_lights = !app.vps[idx].show_lights;
        }
        if menu_check(app, ui, app.vps[idx].show_cameras, "Cameras") {
            app.vps[idx].show_cameras = !app.vps[idx].show_cameras;
        }
        if menu_check(app, ui, app.vps[idx].show_locators, "Locators") {
            app.vps[idx].show_locators = !app.vps[idx].show_locators;
        }
        ui.separator();
        if menu_check(app, ui, app.vps[idx].grid, "Grid") {
            app.vps[idx].grid = !app.vps[idx].grid;
        }
        if menu_check(app, ui, app.vps[idx].show_manips, "Manipulators") {
            app.vps[idx].show_manips = !app.vps[idx].show_manips;
        }
        if menu_check(app, ui, app.vps[idx].show_sel_highlight, "Selection Highlighting") {
            app.vps[idx].show_sel_highlight = !app.vps[idx].show_sel_highlight;
        }
        if menu_check(app, ui, app.vps[idx].hud, "HUD") {
            app.vps[idx].hud = !app.vps[idx].hud;
        }
        }
        "Renderer" => {
        let _ = menu_radio(app, ui, true, "Viewport 2.0 (Inca wgpu)");
        if menu_item(app, ui, "Inca Path Tracer (Render View)") {
            app.action("renderView");
        }
        }
        "Panels" => {
        let cams: Vec<(String, bool)> = app.s.all_dag(true).into_iter().filter_map(|id| app.s.node(&id)).filter_map(|n| match &n.shape {
            Shape::Camera(c) => Some((n.name.clone(), c.ortho)),
            _ => None,
        }).collect();
        menu_submenu(ui, "Perspective", |ui| {
            for (c, _) in cams.iter().filter(|c| !c.1) {
                if menu_check(app, ui, app.vps[idx].camera == *c, c) {
                    app.push_view_change(idx);
                    app.vps[idx].camera = c.clone();
                }
            }
            ui.separator();
            if menu_item(app, ui, "New") {
                let before: HashSet<String> = app.s.nodes.keys().cloned().collect();
                app.action("createCamera");
                if let Some(name) = app.s.nodes.values().find(|n| !before.contains(&n.id) && matches!(n.shape, Shape::Camera(_))).map(|n| n.name.clone()) {
                    app.push_view_change(idx);
                    app.vps[idx].camera = name;
                }
            }
        });
        menu_submenu(ui, "Orthographic", |ui| {
            for (c, _) in cams.iter().filter(|c| c.1) {
                if menu_check(app, ui, app.vps[idx].camera == *c, c) {
                    app.push_view_change(idx);
                    app.vps[idx].camera = c.clone();
                }
            }
        });
        if menu_item(app, ui, "Look Through Selected") {
            match app.s.sel.iter().find(|i| matches!(app.s.node(i).map(|n| &n.shape), Some(Shape::Camera(_)))).cloned() {
                Some(c) => {
                    app.push_view_change(idx);
                    app.vps[idx].camera = app.s.name_of(&c);
                }
                None => app.last_result = "Warning: Select a camera".into(),
            }
        }
        ui.separator();
        menu_submenu(ui, "Panel", |ui| {
            for (l, a) in [("Outliner", "outlinerWindow"), ("Graph Editor", "graphEditor"), ("Dope Sheet", "dopeSheet"), ("Hypershade", "hypershade"), ("Hypergraph Hierarchy", "hypergraph"), ("Render View", "renderView")] {
                if menu_item(app, ui, l) {
                    app.action(a);
                }
            }
        });
        menu_submenu(ui, "Layouts", |ui| {
            for (l, lay) in [("Single Pane", Layout::Single), ("Two Panes Side by Side", Layout::TwoSide), ("Two Panes Stacked", Layout::TwoStack), ("Three Panes Split Left", Layout::Three), ("Four Panes", Layout::Four)] {
                if menu_check(app, ui, app.layout == lay, l) {
                    app.active_vp = idx;
                    app.layout = lay;
                    if lay != Layout::Single {
                        app.layout_before = lay;
                    }
                }
            }
        });
        }
        _ => {}
    }
}

/// View > Predefined Bookmarks (label, translate, rotate) from the JS panel menu.
const BOOKMARKS: &[(&str, [f64; 3], [f64; 3])] = &[
    ("Perspective", [28.0, 21.0, 28.0], [-27.938, 45.0, 0.0]),
    ("Front", [0.0, 0.0, 40.0], [0.0, 0.0, 0.0]),
    ("Back", [0.0, 0.0, -40.0], [0.0, 180.0, 0.0]),
    ("Left", [-40.0, 0.0, 0.0], [0.0, -90.0, 0.0]),
    ("Right", [40.0, 0.0, 0.0], [0.0, 90.0, 0.0]),
    ("Top", [0.0, 40.0, 0.0], [-90.0, 0.0, 0.0]),
    ("Bottom", [0.0, -40.0, 0.0], [90.0, 0.0, 0.0]),
];

fn select_camera(app: &mut IncaApp, idx: usize) {
    if let Some(id) = viewport::camera_id(&app.s, &app.vps[idx].camera) {
        app.select_names(&[id], SelMode::Replace);
    }
}

/// The panel's icon toolbar row (JS buildToolbar).
fn panel_toolbar(app: &mut IncaApp, ui: &mut egui::Ui, idx: usize) {
    use crate::icons::{self, separator};
    ui.spacing_mut().item_spacing.x = 1.0;
    let ib = |ui: &mut egui::Ui, i: &str, tip: &str, on: bool| icons::button_ex(ui, i, tip, on, 20.0, 16.0, true).clicked();
    if ib(ui, "selectCamera", "Select camera", false) {
        select_camera(app, idx);
    }
    if ib(ui, "camAttrs", "Camera attributes", false) {
        select_camera(app, idx);
        app.action("attributeEditor");
    }
    if ib(ui, "bookmark", "Default view", false) {
        let c = app.vps[idx].camera.clone();
        app.active_vp = idx;
        app.push_view_change(idx);
        viewport::default_view(&mut app.s, &c);
    }
    separator(ui);
    let v = &mut app.vps[idx];
    if ib(ui, "grid", "Grid", v.grid) {
        v.grid = !v.grid;
    }
    if ib(ui, "filmGate", "Film gate", v.film_gate) {
        v.film_gate = !v.film_gate;
        v.res_gate = false;
    }
    if ib(ui, "resGate", "Resolution gate", v.res_gate) {
        v.res_gate = !v.res_gate;
        v.film_gate = false;
    }
    separator(ui);
    if ib(ui, "wireframe", "Wireframe (4)", v.shade == ShadeMode::Wire) {
        v.shade = ShadeMode::Wire;
        if v.lights == LightMode::All {
            v.lights = LightMode::Default;
        }
    }
    if ib(ui, "smoothShade", "Smooth shade all (5)", v.shade != ShadeMode::Wire) {
        v.shade = ShadeMode::Shaded;
        if v.lights == LightMode::All {
            v.lights = LightMode::Default;
        }
    }
    if ib(ui, "wireOnShaded", "Wireframe on shaded", v.wire_on_shaded) {
        v.wire_on_shaded = !v.wire_on_shaded;
    }
    if ib(ui, "textured", "Textured (6)", v.shade == ShadeMode::Textured) {
        v.shade = if v.shade == ShadeMode::Textured { ShadeMode::Shaded } else { ShadeMode::Textured };
        if v.lights == LightMode::All {
            v.lights = LightMode::Default;
        }
    }
    if ib(ui, "useLights", "Use all lights (7)", v.lights == LightMode::All) {
        v.lights = if v.lights == LightMode::All { LightMode::Default } else { LightMode::All };
    }
    if ib(ui, "shadows", "Shadows", v.shadows) {
        v.shadows = !v.shadows;
        // the JS toolbar also switches to Use All Lights, unlike the menu item
        if v.shadows && v.lights != LightMode::All {
            v.lights = LightMode::All;
        }
    }
    separator(ui);
    let iso = v.isolate.is_some();
    if ib(ui, "isolate", "Isolate select", iso) {
        app.active_vp = idx;
        app.action("isolateSelect");
    }
    if ib(ui, "xray", "X-Ray (Alt+A)", app.vps[idx].xray) {
        app.vps[idx].xray = !app.vps[idx].xray;
    }
    if ib(ui, "backface", "Backface culling", app.backface) {
        app.set_backface(!app.backface);
    }
    if ib(ui, "hud", "Poly count HUD", app.hud.poly_count) {
        app.hud.poly_count = !app.hud.poly_count;
    }
    let v = &mut app.vps[idx];
    separator(ui);
    let r = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover()).0;
    icons::paint(ui, r.shrink(1.0), "exposure", Color32::WHITE);
    ui.add(egui::DragValue::new(&mut v.exposure).speed(0.02).fixed_decimals(2).range(-10.0..=10.0)).on_hover_text("Exposure");
    let r = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover()).0;
    icons::paint(ui, r.shrink(1.0), "gamma", Color32::WHITE);
    ui.add(egui::DragValue::new(&mut v.gamma).speed(0.01).fixed_decimals(2).range(0.1..=5.0)).on_hover_text("Gamma (display)");
    ui.add_space(4.0);
    egui::ComboBox::from_id_salt(("viewTransform", idx)).width(100.0).selected_text("sRGB gamma").show_ui(ui, |ui| {
        let _ = ui.selectable_label(true, "sRGB gamma");
    });
}

/// Selection mode from Maya modifiers: Shift toggles, Ctrl removes, Ctrl+Shift adds.
fn sel_mode(m: egui::Modifiers) -> SelMode {
    let ctrl = m.ctrl || m.command;
    match (ctrl, m.shift) {
        (true, true) => SelMode::Add,
        (true, false) => SelMode::Remove,
        (false, true) => SelMode::Toggle,
        _ => SelMode::Replace,
    }
}

/// Service an active marquee drag. Returns true while it owns the pointer and runs before the
/// Alt gate: a drag that has already started is not stolen by navigation, because Maya chooses
/// its alternate context (tumble/track/dolly) at press time. Alt is a latch during the drag:
/// held, the shape freezes and the pointer moves the box; released, the box draws again.
fn marquee_gesture(app: &mut IncaApp, ui: &egui::Ui, idx: usize, cv: &CamView, painter: &egui::Painter) -> bool {
    let Some(mut m) = app.vp_state.marquee.take() else { return false };
    if m.vp != idx || matches!(app.tool, Tool::Lasso | Tool::Paint) {
        app.vp_state.marquee = Some(m);
        return false;
    }
    let (mods, pointer) = ui.input(|i| (i.modifiers, i.pointer.clone()));
    if let Some(cur) = pointer.interact_pos() {
        if mods.alt {
            match m.move_from {
                Some(from) => {
                    // carry the whole box with the pointer; the end stays under the cursor
                    let d = cur - from;
                    m.start += d;
                    m.end += d;
                    m.move_from = Some(cur);
                }
                None => {
                    // freeze the box at its current shape
                    m.end = cur;
                    m.move_from = Some(cur);
                }
            }
        } else {
            // Alt released mid-drag: keep drawing from the start where the move left it
            m.move_from = None;
            m.end = cur;
        }
    }
    theme::marquee(painter, Rect::from_two_pos(m.start, m.end));
    if !pointer.button_down(egui::PointerButton::Primary) {
        let r = Rect::from_two_pos(m.start, m.end);
        if r.width() >= 3.0 || r.height() >= 3.0 {
            region_select(app, idx, cv, &|q| r.contains(q), Some(r.center()), Some(r), sel_mode(mods));
        }
        // A marquee keeps the Extrude show armed but collapses its Channel Box entry and forgets
        // the previously selected manipulator axis.
        app.collapse_extrude_entry();
        app.vp_state.reset_active_handle(Tool::Move);
        app.vp_state.stroke.clear();
        return true;
    }
    app.vp_state.marquee = Some(m);
    true
}

fn interact(app: &mut IncaApp, ui: &mut egui::Ui, idx: usize, resp: &egui::Response, cv: &CamView, painter: &egui::Painter) {
    let (mods, pointer, scroll) = ui.input(|i| (i.modifiers, i.pointer.clone(), i.smooth_scroll_delta.y));
    // Clicks/drags that start on the floating In-View Editor belong to its widgets. Guard only
    // the press (and its release), not hover: the viewport gizmo must keep drawing underneath.
    if app.active_vp == idx {
        let primary_down = pointer.button_down(egui::PointerButton::Primary);
        if app.inview_rect.is_some_and(|r| pointer.button_pressed(egui::PointerButton::Primary) && pointer.press_origin().is_some_and(|p| r.contains(p))) {
            app.inview_press = true;
        }
        if app.inview_press {
            if !primary_down {
                app.inview_press = false;
            }
            // Keep drawing the viewport gizmo while the pointer is on the panel.
            gizmo(app, ui, idx, resp, cv, painter, false);
            return;
        }
        if app.inview_rect.is_none() {
            app.inview_press = false;
        }
    }
    // ---- marking menus: RMB (Shift / Ctrl variants), W / E / R + LMB
    if app.marking.is_some() {
        return;
    }
    let now = ui.input(|i| i.time);
    if resp.hovered() && !mods.alt {
        if let Some(p) = pointer.press_origin().filter(|_| pointer.button_pressed(egui::PointerButton::Secondary)) {
            // Maya's Multi-Cut owns RMB once a cut point exists: RMB commits the cut and the
            // marking menu is suppressed, except Ctrl+Shift+RMB for the Multi-Cut tool menu.
            let cut_menu = app.tool == Tool::MultiCut && mods.shift && (mods.ctrl || mods.command);
            if cut_menu || !(app.tool == Tool::MultiCut && app.mesh_tool.has_cut_session()) {
                crate::marking::open_rmb(app, idx, cv, p, mods, now);
                return;
            }
        }
        if pointer.button_pressed(egui::PointerButton::Primary) {
            let held = ui.input(|i| [(egui::Key::W, Tool::Move), (egui::Key::E, Tool::Rotate), (egui::Key::R, Tool::Scale)].into_iter().find(|(k, _)| i.key_down(*k)).map(|x| x.1));
            if let (Some(t), Some(p)) = (held, pointer.press_origin()) {
                crate::marking::open_tool(app, idx, t, p, now);
                return;
            }
        }
    }
    if marquee_gesture(app, ui, idx, cv, painter) {
        return;
    }
    let cam = app.vps[idx].camera.clone();
    // ---- navigation (Alt + mouse, wheel)
    // A wheel tick during an Alt+MMB pan is part of the same gesture, not a dolly.
    if resp.hovered() && scroll != 0.0 && !pointer.button_down(egui::PointerButton::Middle) {
        // JS wheel: dolly(-deltaY * 0.35); dolly uses exp(-d * 0.006)
        let amount = scroll as f64 * 0.0021;
        app.active_vp = idx;
        app.push_view_change(idx);
        match resp.hover_pos() {
            Some(c) => dolly_at(app, idx, cv, c, amount),
            None => viewport::dolly(&mut app.s, &cam, amount),
        }
    }
    if mods.alt && resp.drag_started() {
        // Alt+LMB tumble, Alt+Ctrl+LMB dolly (the JS "boxzoom" branch), MMB track, RMB dolly
        let mode = if pointer.button_down(egui::PointerButton::Middle) {
            NavMode::Track
        } else if pointer.button_down(egui::PointerButton::Secondary) {
            NavMode::Dolly
        } else if mods.ctrl || mods.command {
            NavMode::Dolly
        } else {
            NavMode::Tumble
        };
        app.active_vp = idx;
        app.push_view_change(idx);
        app.vp_state.nav = Some((idx, mode));
    }
    if let Some((v, mode)) = app.vp_state.nav {
        if v == idx {
            let d = pointer.delta();
            match mode {
                NavMode::Tumble => viewport::tumble(&mut app.s, &cam, d.x, d.y, app.prefs.ortho_tumble),
                NavMode::Track => viewport::track(&mut app.s, cv, &cam, d.x, d.y),
                NavMode::Dolly => viewport::dolly(&mut app.s, &cam, (d.x - d.y) as f64 * 0.0072),
            }
            if !pointer.any_down() {
                app.vp_state.nav = None;
            }
            ui.ctx().request_repaint();
            gizmo(app, ui, idx, resp, cv, painter, false);
            return;
        }
    }
    if mods.alt {
        gizmo(app, ui, idx, resp, cv, painter, false);
        return;
    }
    // ---- B + LMB drag sets the Soft Selection radius (Maya)
    if ui.input(|i| i.key_down(egui::Key::B)) && resp.dragged_by(egui::PointerButton::Primary) {
        app.soft.on = true;
        let k = cv.units_per_px();
        app.soft.radius = (app.soft.radius + resp.drag_delta().x as f64 * k).max(0.01);
        app.help = format!("Soft Select radius: {:.3}", app.soft.radius);
        if let Some(h) = resp.hover_pos() {
            let r = (app.soft.radius / k) as f32;
            painter.circle_stroke(h, r, Stroke::new(1.0, Color32::from_rgb(255, 200, 60)));
        }
        return;
    }
    // ---- mesh tools and creation tools take the clicks
    if crate::mesh_tools::is_mesh_tool(app.tool) {
        crate::mesh_tools::interact(app, idx, resp, cv, painter);
        return;
    }
    if crate::rig_tools::is_rig_tool(app.tool) {
        crate::rig_tools::interact(app, idx, resp, cv, painter);
        return;
    }
    if app.tool.is_creation() {
        creation_tool(app, idx, resp, cv, painter);
        return;
    }
    // ---- Channel Box virtual slider (MMB with channels picked); an LMB click disarms it
    if crate::panels::virtual_slider(app, resp) {
        // The slider owns the MMB gesture, but the manipulator must stay visible while it drags.
        gizmo(app, ui, idx, resp, cv, painter, false);
        return;
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        app.panels.cb_armed = false;
    }
    // Maya's face-loop double-click follows the desktop double-click speed (500 ms on Windows)
    // and tolerates a little hand movement between clicks. egui's defaults (300 ms, 6 px) were
    // too tight: a slower or slightly moved second click became a separate Shift/Ctrl click and
    // only toggled the face.
    const FACE_LOOP_CLICK_MS: f64 = 0.5;
    const FACE_LOOP_CLICK_DIST: f32 = 20.0;
    let ctrl = mods.ctrl || mods.command;
    if resp.drag_started_by(egui::PointerButton::Primary) {
        app.face_loop_click = None;
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        let face = app.s.comp_editing() && app.s.comp_mode == Some(CompMode::Face) && !app.pivot_mode && !app.lock_selection;
        let remove = ctrl && !mods.shift;
        let mut loop_click = false;
        if face && (mods.shift || remove) {
            if let Some(p) = resp.interact_pointer_pos() {
                let now = ui.input(|i| i.time);
                let repeat = app.face_loop_click.is_some_and(|(q, t, r)| {
                    r == remove && now - t <= FACE_LOOP_CLICK_MS && q.distance(p) <= FACE_LOOP_CLICK_DIST
                });
                if repeat {
                    app.face_loop_click = None;
                    // The first click may have started a manipulator press; discard a click
                    // with no movement so it leaves no move in the undo stack.
                    if let Some(d) = app.vp_state.drag.take() {
                        if gizmo_drag_is_click(&d) {
                            finish_drag(app, d);
                        } else {
                            app.vp_state.drag = Some(d);
                        }
                    }
                    if app.vp_state.drag.is_none() && face_loop_double_click(app, idx, cv, p, mods) {
                        return;
                    }
                } else {
                    app.face_loop_click = Some((p, now, remove));
                }
                loop_click = true;
            }
        }
        if !loop_click {
            app.face_loop_click = None;
        }
    }
    // ---- manipulator
    let gizmo_used = gizmo(app, ui, idx, resp, cv, painter, true);
    if gizmo_used {
        return;
    }
    // Tab over a viewport is for drag select, not keyboard focus traversal
    if resp.hovered() && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
        if let Some(f) = ui.memory(|m| m.focused()) {
            ui.memory_mut(|m| m.surrender_focus(f));
        }
    }
    // ---- Tab: a toggle-select tool. Hold Tab and hover/drag; the cursor shows + or - for the
    // item under it, and each item is toggled once without clearing the existing selection.
    let tab_down = ui.input(|i| i.key_down(egui::Key::Tab));
    if tab_down && (resp.hovered() || app.vp_state.tab_drag.is_some()) && !app.lock_selection {
        let mode = pointer
            .interact_pos()
            .filter(|p| app.vps[idx].rect.contains(*p))
            .and_then(|p| pick_name(app, idx, cv, p))
            .map(|n| if item_selected(app, &n) { SelectCursor::Remove } else { SelectCursor::Add })
            .unwrap_or(SelectCursor::Neutral);
        ui.ctx().set_cursor_image(Some(select_cursor(mode)));
    }
    if resp.drag_started_by(egui::PointerButton::Primary) && tab_down && !app.lock_selection {
        app.s.checkpoint_selection("select");
        if app.s.comp_editing() {
            app.disarm_manip();
        }
        app.vp_state.tab_drag = Some((HashSet::new(), resp.interact_pointer_pos().map(|p| p - resp.drag_delta())));
    }
    if let Some((mut seen, last)) = app.vp_state.tab_drag.clone() {
        if let Some(p) = pointer.interact_pos() {
            // everything under the path since the last frame, not just the current point
            let from = last.unwrap_or(p);
            let steps = (from.distance(p) / 4.0).ceil().max(1.0) as usize;
            let (mut add, mut remove) = (vec![], vec![]);
            for k in 0..=steps {
                if let Some(n) = pick_name(app, idx, cv, from.lerp(p, k as f32 / steps as f32)).filter(|n| !seen.contains(n)) {
                    seen.insert(n.clone());
                    if item_selected(app, &n) {
                        remove.push(n);
                    } else {
                        add.push(n);
                    }
                }
            }
            if !add.is_empty() {
                let _ = app.exec_mel(&format!("select -add {};", add.join(" ")), false);
            }
            if !remove.is_empty() {
                let _ = app.exec_mel(&format!("select -d {};", remove.join(" ")), false);
            }
            app.vp_state.tab_drag = Some((seen.clone(), Some(p)));
        }
        if resp.drag_stopped() || !pointer.primary_down() {
            if seen.is_empty() {
                app.s.undo_stack.pop_back();
            }
            app.vp_state.tab_drag = None;
        }
        return;
    }
    if tab_down && resp.clicked_by(egui::PointerButton::Primary) && !app.lock_selection {
        // a Tab click toggles the item under the pointer, keeping the rest of the selection
        if let Some(p) = resp.interact_pointer_pos() {
            if let Some(n) = pick_name(app, idx, cv, p) {
                app.s.checkpoint_selection("select");
                if app.s.comp_editing() {
                    app.disarm_manip();
                }
                let verb = if item_selected(app, &n) { "-d" } else { "-add" };
                let _ = app.exec_mel(&format!("select {verb} {n};"), false);
            }
        }
        return;
    }
    // ---- selection: marquee, lasso or paint stroke (LMB). The active box is serviced by
    // `marquee_gesture` above the Alt gate; this creates it and runs the one-shot strokes.
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            let p0 = p - resp.drag_delta();
            app.vp_state.marquee = Some(Marquee { vp: idx, start: p0, end: p0, move_from: None });
            app.vp_state.stroke = vec![p0];
        }
    }
    if matches!(app.tool, Tool::Lasso | Tool::Paint) && app.vp_state.marquee.as_ref().is_some_and(|m| m.vp == idx) {
        if let Some(cur) = pointer.interact_pos() {
            let tool = app.tool;
            if app.vp_state.stroke.last().is_none_or(|l| l.distance(cur) > 2.0) {
                app.vp_state.stroke.push(cur);
            }
            let stroke = app.vp_state.stroke.clone();
            let white = Stroke::new(1.0, Color32::WHITE);
            match tool {
                Tool::Lasso => {
                    let mut pts = stroke.clone();
                    pts.push(stroke[0]);
                    painter.add(egui::Shape::dashed_line(&pts, white, 4.0, 3.0));
                }
                Tool::Paint => {
                    let r = app.paint_radius;
                    painter.add(egui::Shape::line(stroke.clone(), Stroke::new(r * 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30))));
                    painter.circle_stroke(cur, r, Stroke::new(1.0, Color32::from_rgb(255, 80, 80)));
                }
                _ => {}
            }
            if resp.drag_stopped() || !pointer.primary_down() {
                app.vp_state.marquee = None;
                app.vp_state.stroke.clear();
                let mode = sel_mode(mods);
                match tool {
                    Tool::Lasso if stroke.len() >= 3 => region_select(app, idx, cv, &|q| viewport::in_polygon(&stroke, q), None, None, mode),
                    Tool::Paint => {
                        let r = app.paint_radius;
                        // paint adds; Ctrl paints a deselection
                        let mode = if mods.ctrl { SelMode::Remove } else if mode == SelMode::Replace { SelMode::Add } else { mode };
                        region_select(app, idx, cv, &|q| viewport::on_stroke(&stroke, r, q), None, None, mode)
                    }
                    _ => {}
                }
                app.collapse_extrude_entry();
                app.vp_state.reset_active_handle(Tool::Move);
            }
        }
    }
    if app.tool == Tool::Paint && resp.hovered() && app.vp_state.marquee.is_none() {
        if let Some(h) = resp.hover_pos() {
            painter.circle_stroke(h, app.paint_radius, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 80, 80, 160)));
        }
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        app.panels.ol_active = false;
        if let Some(p) = resp.interact_pointer_pos() {
            click_select(app, idx, cv, p, sel_mode(mods));
        }
    }
    // double-click: edge/face loops in component mode, Tool Settings on an object (JS onDbl).
    // Shift+double-click a face beside a selected one takes the face loop through both and
    // skips the normal edge-ring behaviour.
    if resp.double_clicked() {
        if app.s.comp_editing() {
            app.disarm_manip();
        }
        if let Some(p) = resp.interact_pointer_pos() {
            if !face_loop_double_click(app, idx, cv, p, mods) {
                double_click(app, idx, cv, p, mods.shift);
            }
        }
    }

}

/// Preselection under the cursor, cached: re-picking every frame is what made component
/// mode crawl on heavy meshes (the JS app also picks on pointer events only).
fn hover_pick(app: &mut IncaApp, ctx: &egui::Context, idx: usize, cv: &CamView, h: Pos2) -> Option<(String, Comp)> {
    if !app.s.comp_editing() {
        return None;
    }
    let mode = app.s.comp_mode?;
    if !app.vps[idx].rect.contains(h) {
        return None;
    }
    let ids = app.s.hilite();
    let mut hh = std::collections::hash_map::DefaultHasher::new();
    idx.hash(&mut hh);
    h.x.to_bits().hash(&mut hh);
    h.y.to_bits().hash(&mut hh);
    match mode {
        CompMode::Vertex => 0u8,
        CompMode::Edge => 1,
        CompMode::Face => 2,
    }
    .hash(&mut hh);
    let vp = &app.vps[idx];
    vp.xray.hash(&mut hh);
    vp.backface.hash(&mut hh);
    vp.rect.width().to_bits().hash(&mut hh);
    vp.rect.height().to_bits().hash(&mut hh);
    for x in cv.view_proj().to_cols_array() {
        x.to_bits().hash(&mut hh);
    }
    // picking depends on the hilited meshes (and their geometry), not on unrelated scene edits
    for id in &ids {
        id.hash(&mut hh);
        if let Some(n) = app.s.node(id) {
            n.rev.hash(&mut hh);
        }
    }
    let key = hh.finish();
    if let Some((i, k, c)) = &app.hover_pick {
        if *i == idx && *k == key {
            return c.clone();
        }
    }
    // like the JS `onHover`, re-pick at most every 30 ms while the cursor moves: at 400k
    // faces an edge pick is ~15 ms and would otherwise nearly double the frame time
    if app.hover_pick.as_ref().is_some_and(|(i, _, _)| *i == idx) && app.hover_at.elapsed() < std::time::Duration::from_millis(30) {
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
        return app.hover_pick.as_ref().and_then(|(_, _, c)| c.clone());
    }
    let vp = app.vps[idx].clone();
    // the JS picker compares components across every highlighted mesh
    let found = viewport::pick_best_component(&app.s, &vp, cv, &ids, mode, h, &mut app.mesh_cache);
    app.hover_pick = Some((idx, key, found.clone()));
    app.hover_at = std::time::Instant::now();
    found
}

/// Maya's Delete key deletes the highlighted edge or face when no component is selected.
/// Vertices are not hover-deleted. Returns true when it deleted something.
pub fn delete_hovered_component(app: &mut IncaApp, ctx: &egui::Context) -> bool {
    if !app.s.comp_editing() {
        return false;
    }
    let Some(mode) = app.s.comp_mode else { return false };
    if !matches!(mode, CompMode::Edge | CompMode::Face) {
        return false;
    }
    if app.s.comp.values().any(|c| !c.is_empty()) {
        return false;
    }
    let Some(p) = ctx.pointer_hover_pos() else { return false };
    let Some(idx) = app.vps.iter().position(|v| v.rect.contains(p)) else { return false };
    let vp = app.vps[idx].clone();
    let cv = viewport::cam_view(&app.s, &vp.camera, [vp.rect.width(), vp.rect.height()]);
    let hil = app.s.hilite();
    let Some((id, comp)) = viewport::pick_best_component(&app.s, &vp, &cv, &hil, mode, p, &mut app.mesh_cache) else { return false };
    let mut params = inca_core::params::Params::new();
    match (mode, comp) {
        (CompMode::Face, Comp::F(f)) => {
            params.insert("faces".into(), serde_json::json!([f]));
        }
        (CompMode::Edge, Comp::E(a, b)) => {
            params.insert("edges".into(), inca_core::params::edges_value(&[(a, b)]));
        }
        _ => return false,
    }
    app.s.checkpoint("delete component");
    app.s.apply_op(&id, "deleteComponent", params, true);
    app.s.comp.remove(&id);
    app.echo("delete;");
    true
}

fn click_select(app: &mut IncaApp, idx: usize, cv: &CamView, p: Pos2, mode: SelMode) {
    // In component mode any viewport click drops the Extrude tool: gizmo, panel and Channel Box
    // entry. T cannot recall it afterwards. In Object mode the show stays armed (it is only
    // hidden by the component-only rule), so T/Channel Box can recall it. A polyCut plane show
    // is dropped by any viewport selection click; recall it from polyCut1 (Outliner/Channel Box/T).
    if app.s.comp_editing() || app.polycut_manip.is_some() {
        app.disarm_manip();
    }
    if app.lock_selection {
        return;
    }
    // After creating a primitive in component mode Maya is in the hybrid state: Components on
    // but no component hilite. Clicking an object there switches back to Object mode instead of
    // hiliting that mesh for component editing.
    if app.s.comp_mode.is_some() && !app.s.comp_editing() {
        app.set_comp_mode(None);
    }
    let vp = app.vps[idx].clone();
    if let Some(cm) = app.s.comp_mode {
        let hil = app.s.hilite();
        let best = viewport::pick_best_component(&app.s, &vp, cv, &hil, cm, p, &mut app.mesh_cache);
        match best {
            Some((id, c)) => {
                let name = app.s.name_of(&id);
                let topo = app.mesh_cache.topo(&app.s, &id);
                // curve CVs echo as `.cv[...]` (the JS MEL parser)
                let is_curve = app.s.node(&id).is_some_and(|n| n.curve().is_some());
                let comp = match c {
                    Comp::V(v) => format!("{name}.{}[{v}]", if is_curve { "cv" } else { "vtx" }),
                    Comp::E(a, b) => format!("{name}.e[{}]", topo.as_ref().and_then(|t| t.edge(a, b)).unwrap_or(0)),
                    Comp::F(f) => format!("{name}.f[{f}]"),
                };
                let flag = match mode {
                    SelMode::Replace => "-r",
                    SelMode::Add => "-add",
                    SelMode::Toggle => "-tgl",
                    SelMode::Remove => "-d",
                };
                app.s.checkpoint_selection("select");
                if mode == SelMode::Toggle {
                    // toggle a single component
                    let cs = app.s.comp.entry(id.clone()).or_default();
                    let on = match c {
                        Comp::V(v) => cs.v.contains(&v),
                        Comp::E(a, b) => cs.e.contains(&epair(a, b)),
                        Comp::F(f) => cs.f.contains(&f),
                    };
                    let _ = app.exec_mel(&format!("select {} {comp};", if on { "-d" } else { "-add" }), true);
                } else {
                    let _ = app.exec_mel(&format!("select {flag} {comp};", ), true);
                }
            }
            None => {
                // clicking another object in component mode hilites it (Maya behaviour) and
                // appends it to the selection, but never drops the previous selection
                if let Some(o) = pick_masked(app, &vp, cv, p) {
                    if !hil.contains(&o) {
                        app.s.checkpoint_selection("select");
                        if mode == SelMode::Replace {
                            app.s.set_hilite(std::slice::from_ref(&o));
                        } else {
                            app.s.add_hilite(&o);
                        }
                        if !app.s.sel.contains(&o) {
                            app.s.sel.push(o);
                        }
                        app.s.rev += 1;
                        return;
                    }
                }
                if mode == SelMode::Replace {
                    let any = hil.iter().any(|id| !app.s.comp_sel_active(id).is_empty());
                    if any {
                        app.s.checkpoint_selection("select");
                        for id in hil {
                            app.s.clear_active_comp(&id);
                        }
                        app.s.rev += 1;
                    }
                }
            }
        }
        return;
    }
    let hit = pick_masked(app, &vp, cv, p).and_then(|h| filter_picks(app, vec![h]).pop());
    match hit {
        Some(id) => {
            // Object-mode selection change closes the Extrude Channel Box entry but keeps the
            // show armed so reselecting the object (or T) can bring the gizmo back.
            if app.s.lead() != Some(&id) {
                app.collapse_extrude_entry();
            }
            app.s.checkpoint_selection("select");
            app.select_names(&[id], mode);
        }
        None => {
            if mode == SelMode::Replace && !app.s.sel.is_empty() {
                app.s.checkpoint_selection("select");
                app.select_names(&[], SelMode::Replace);
            }
        }
    }
}

/// Object pick honouring the status-line selection mask, as the JS `visibleNodes`.
/// The live surface is not pickable in the viewport, like Maya; select it in the Outliner.
fn pick_masked(app: &mut IncaApp, vp: &viewport::Viewport, cv: &CamView, p: Pos2) -> Option<String> {
    let s = &app.s;
    let off = &app.sel_mask_off;
    let allow_templates = !off.contains("template");
    let live = app.live_surface.clone();
    viewport::pick_object_if(s, vp, cv, p, &mut app.mesh_cache, &|id| {
        live.as_deref() != Some(id) && (allow_templates || !s.is_template(id)) && crate::toolbar::mask_allows_scene(s, off, id)
    })
}

/// Wheel dolly; in ortho views keep the world point under the cursor fixed (JS `dolly(cursor)`).
fn dolly_at(app: &mut IncaApp, idx: usize, cv: &CamView, cursor: Pos2, amount: f64) {
    let cam = app.vps[idx].camera.clone();
    if !cv.ortho {
        viewport::dolly(&mut app.s, &cam, amount);
        return;
    }
    let rect = app.vps[idx].rect;
    let before = cv.ray(cursor, rect).origin;
    viewport::dolly(&mut app.s, &cam, amount);
    let after = viewport::cam_view(&app.s, &cam, [rect.width(), rect.height()]).ray(cursor, rect).origin;
    if let Some(id) = viewport::camera_id(&app.s, &cam) {
        if let Some(n) = app.s.nodes.get_mut(&id) {
            n.xf.t = (DVec3::from_array(n.xf.t) + before - after).to_array();
        }
        app.s.rev += 1;
    }
}

fn cursor_ring(x: f32, y: f32, cx: f32, cy: f32, r: f32, w: f32) -> bool {
    (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r).abs() <= w * 0.5
}

fn cursor_disc(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn cursor_segment(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, w: f32) -> bool {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let t = (((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    let (px, py) = (x0 + dx * t, y0 + dy * t);
    (x - px).powi(2) + (y - py).powi(2) <= (w * 0.5).powi(2)
}

/// Maya's Tab+drag selection cursor: a bullseye plus a plus (add) or minus (subtract).
fn cursor_shape(x: f32, y: f32, mode: SelectCursor, outline: bool) -> bool {
    let (cx, cy) = (11.0, 16.0);
    let (bx, by) = (25.0, 9.0);
    let (arm, tw) = (3.2, if outline { 3.2 } else { 1.8 });
    let (outer, inner, dot) = if outline { (3.6, 3.0, 2.2) } else { (2.0, 1.6, 1.3) };
    let badge = mode == SelectCursor::Add || mode == SelectCursor::Remove;
    let vertical = mode == SelectCursor::Add;
    cursor_ring(x, y, cx, cy, 7.2, outer)
        || cursor_ring(x, y, cx, cy, 4.0, inner)
        || cursor_disc(x, y, cx, cy, dot)
        || (badge && cursor_segment(x, y, bx - arm, by, bx + arm, by, tw))
        || (vertical && cursor_segment(x, y, bx, by - arm, bx, by + arm, tw))
}

fn build_select_cursor(mode: SelectCursor) -> egui::CustomCursorImage {
    const N: usize = 32;
    const SS: usize = 4;
    let mut rgba = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = x as f32 + (sx as f32 + 0.5) / SS as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SS as f32;
                    let (cr, cg, cb, ca) = if cursor_shape(px, py, mode, false) {
                        (0.96, 0.96, 0.96, 1.0)
                    } else if cursor_shape(px, py, mode, true) {
                        (0.08, 0.08, 0.08, 1.0)
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    };
                    r += cr * ca;
                    g += cg * ca;
                    b += cb * ca;
                    a += ca;
                }
            }
            let i = (y * N + x) * 4;
            if a > 0.0 {
                rgba[i] = (r / a * 255.0) as u8;
                rgba[i + 1] = (g / a * 255.0) as u8;
                rgba[i + 2] = (b / a * 255.0) as u8;
                rgba[i + 3] = (a / (SS * SS) as f32 * 255.0) as u8;
            }
        }
    }
    egui::CustomCursorImage { rgba: rgba.into(), size: [N as u16, N as u16], hotspot: [11, 16] }
}

fn select_cursor(mode: SelectCursor) -> egui::CustomCursorImage {
    static CURSORS: std::sync::OnceLock<[egui::CustomCursorImage; 3]> = std::sync::OnceLock::new();
    let cursors = CURSORS.get_or_init(|| [build_select_cursor(SelectCursor::Neutral), build_select_cursor(SelectCursor::Add), build_select_cursor(SelectCursor::Remove)]);
    cursors[match mode {
        SelectCursor::Neutral => 0,
        SelectCursor::Add => 1,
        SelectCursor::Remove => 2,
    }]
    .clone()
}

/// Face under the cursor, considering hilited and selected meshes (never curves).
fn pick_face(app: &mut IncaApp, idx: usize, cv: &CamView, p: Pos2) -> Option<(String, usize)> {
    let vp = app.vps[idx].clone();
    let mut ids: Vec<String> = app.s.hilite();
    ids.retain(|id| app.s.node(id).is_some_and(|n| n.mesh().is_some()));
    for id in &app.s.sel {
        if !ids.contains(id) && app.s.node(id).is_some_and(|n| n.mesh().is_some()) {
            ids.push(id.clone());
        }
    }
    ids.into_iter().find_map(|id| {
        match viewport::pick_component_hit(&app.s, &vp, cv, &id, CompMode::Face, p, &mut app.mesh_cache).map(|h| h.comp) {
            Some(Comp::F(f)) => Some((id, f)),
            _ => None,
        }
    })
}

/// Shift/Ctrl+double-click a face beside a selected one: add or remove its face loop. This runs
/// before the manipulator: the gizmo's handles sit over neighbouring faces, but a double-click
/// is a selection gesture, not a manipulator drag. Returns true when it owns the click.
fn face_loop_double_click(app: &mut IncaApp, idx: usize, cv: &CamView, p: Pos2, mods: egui::Modifiers) -> bool {
    if app.lock_selection || app.pivot_mode || app.s.comp_mode != Some(CompMode::Face) || !app.s.comp_editing() {
        return false;
    }
    let ctrl = mods.ctrl || mods.command;
    let remove = ctrl && !mods.shift;
    if !mods.shift && !remove {
        return false;
    }
    if app.s.comp_editing() {
        app.disarm_manip();
    }
    let Some((id, f)) = pick_face(app, idx, cv, p) else { return remove };
    app.s.checkpoint_selection("select");
    let changed = if remove {
        inca_core::selection::remove_face_loop(&mut app.s, &id, f)
    } else {
        inca_core::selection::add_face_loop(&mut app.s, &id, f)
    };
    if changed {
        let faces: Vec<String> = app.s.comp_sel(&id).f.iter().map(|f| format!("{}.f[{f}]", app.s.name_of(&id))).collect();
        app.echo(format!("select -r {};", faces.join(" ")));
    } else {
        app.s.undo_stack.pop_back();
    }
    true
}

/// JS `onDbl`: double-clicking an edge selects its loop, double-clicking a face selects all
/// of the object's faces, and an object opens Tool Settings.
fn double_click(app: &mut IncaApp, idx: usize, cv: &CamView, p: Pos2, shift: bool) {
    if app.lock_selection {
        return;
    }
    let vp = app.vps[idx].clone();
    let Some(mode) = app.s.comp_mode.filter(|_| app.s.comp_editing()) else {
        if let Some(id) = pick_masked(app, &vp, cv, p) {
            if app.s.node(&id).is_some_and(|n| n.kind != "camera") {
                app.action("toolSettings");
            }
        }
        return;
    };
    if mode == CompMode::Vertex {
        return;
    }
    if mode == CompMode::Face {
        // Maya: double-clicking a face selects the whole object's faces; face loops are Shift+dbl.
        if let Some((id, _)) = pick_face(app, idx, cv, p) {
            let has_selected_face = !app.s.comp_sel(&id).f.is_empty();
            if !shift || !has_selected_face {
                let name = app.s.name_of(&id);
                app.s.checkpoint_selection("select");
                let _ = app.exec_mel(&format!("select -r {name}.f[*];"), true);
            }
        }
        return;
    }
    let ids = app.s.hilite();
    let Some((id, Comp::E(a, b))) = viewport::pick_best_component(&app.s, &vp, cv, &ids, CompMode::Edge, p, &mut app.mesh_cache) else { return };
    let topo = app.mesh_cache.topo(&app.s, &id);
    let Some(pm) = app.s.node(&id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return };
    let Some(topo) = topo else { return };
    let name = app.s.name_of(&id);
    let clicked = inca_core::mesh::epair(a, b);
    let selected: Vec<(u32, u32)> = app.s.comp_sel(&id).e.iter().copied().filter(|&e| e != clicked).collect();
    let mut path: Vec<(u32, u32)> = vec![];
    if shift {
        // Shift+double-click another edge: the shortest partial loop/ring between the two edges.
        let mut best: Option<Vec<(u32, u32)>> = None;
        for &se in &selected {
            for p in [inca_core::mesh::edge_loop_path(&topo, clicked, se), inca_core::mesh::edge_ring_path(pm, &topo, clicked, se)] {
                if let Some(p) = p {
                    if best.as_ref().is_none_or(|b| p.len() < b.len()) {
                        best = Some(p);
                    }
                }
            }
        }
        if let Some(p) = best {
            path = p;
        }
    }
    if path.is_empty() && !(shift && !selected.is_empty()) {
        path = inca_core::mesh::edge_loop(pm, &topo, a, b).into_iter().map(|(x, y)| inca_core::mesh::epair(x, y)).collect();
    }
    // one argument per component: the MEL parser does not accept `name.e[0,1,2]`
    let parts: Vec<String> = path.iter().filter_map(|&(x, y)| topo.edge(x, y)).map(|i| format!("{name}.e[{i}]")).collect();
    if parts.is_empty() {
        return;
    }
    app.s.checkpoint_selection("select");
    let _ = app.exec_mel(&format!("select {} {};", if shift { "-add" } else { "-r" }, parts.join(" ")), true);
}

/// Status line settings applied to picked objects: masks, hierarchy mode and the lock.
fn filter_picks(app: &IncaApp, ids: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for id in ids {
        if app.live_surface.as_deref() == Some(id.as_str()) {
            continue;
        }
        if !crate::toolbar::mask_allows(app, &id) {
            continue;
        }
        let mut top = id;
        if app.select_hierarchy {
            while let Some(p) = app.s.node(&top).and_then(|n| n.parent.clone()) {
                top = p;
            }
        }
        if !out.contains(&top) {
            out.push(top);
        }
    }
    out
}

/// The component (in component mode) or object under `p`, as a MEL name.
fn pick_name(app: &mut IncaApp, idx: usize, cv: &CamView, p: Pos2) -> Option<String> {
    let vp = app.vps[idx].clone();
    if app.s.comp_editing() {
        let cm = app.s.comp_mode?;
        app.s.hilite().into_iter().find_map(|id| {
            let c = viewport::pick_component_hit(&app.s, &vp, cv, &id, cm, p, &mut app.mesh_cache)?.comp;
            let name = app.s.name_of(&id);
            let is_curve = app.s.node(&id).is_some_and(|n| n.curve().is_some());
            Some(match c {
                Comp::V(v) => format!("{name}.{}[{v}]", if is_curve { "cv" } else { "vtx" }),
                Comp::E(a, b) => format!("{name}.e[{}]", app.s.node(&id)?.mesh()?.mesh.topo().edge(a, b)?),
                Comp::F(f) => format!("{name}.f[{f}]"),
            })
        })
    } else {
        pick_masked(app, &vp, cv, p).and_then(|h| filter_picks(app, vec![h]).pop()).map(|id| app.s.name_of(&id))
    }
}

fn comp_is_selected(app: &IncaApp, id: &str, c: &Comp) -> bool {
    let sel = app.s.comp_sel(id);
    match c {
        Comp::V(v) => sel.v.contains(v),
        Comp::E(a, b) => sel.e.contains(&epair(*a, *b)),
        Comp::F(f) => sel.f.contains(f),
    }
}

/// Is the MEL component/object name currently selected?
fn item_selected(app: &IncaApp, name: &str) -> bool {
    let Some((obj, rest)) = name.split_once('.') else {
        return app.s.find(name).is_some_and(|id| app.s.sel.contains(&id));
    };
    let Some(id) = app.s.find(obj) else { return false };
    let Some((kind, index)) = rest.split_once('[') else { return false };
    let Ok(index) = index.trim_end_matches(']').parse::<usize>() else { return false };
    let sel = app.s.comp_sel(&id);
    match kind {
        "f" => sel.f.contains(&index),
        "vtx" | "cv" => sel.v.contains(&(index as u32)),
        "e" => app
            .s
            .node(&id)
            .and_then(|n| n.mesh())
            .and_then(|m| m.mesh.topo().edges.get(index).copied())
            .is_some_and(|(a, b)| sel.e.contains(&epair(a, b))),
        _ => false,
    }
}

fn region_select(app: &mut IncaApp, idx: usize, cv: &CamView, region: &dyn Fn(Pos2) -> bool, center: Option<Pos2>, rect: Option<Rect>, mode: SelMode) {
    if app.lock_selection {
        return;
    }
    let vp = app.vps[idx].clone();
    if let Some(cm) = app.s.comp_mode.filter(|_| app.s.comp_editing()) {
        let mut parts = vec![];
        for id in app.s.hilite() {
            if !app.s.is_visible(&id) {
                continue;
            }
            let name = app.s.name_of(&id);
            let topo = app.mesh_cache.topo(&app.s, &id);
            let is_curve = app.s.node(&id).is_some_and(|n| n.curve().is_some());
            for c in viewport::region_components(&app.s, &vp, cv, &id, cm, region, rect, &mut app.mesh_cache) {
                parts.push(match c {
                    Comp::V(v) => format!("{name}.{}[{v}]", if is_curve { "cv" } else { "vtx" }),
                    Comp::E(a, b) => format!("{name}.e[{}]", topo.as_ref().and_then(|t| t.edge(a, b)).unwrap_or(0)),
                    Comp::F(f) => format!("{name}.f[{f}]"),
                });
            }
        }
        let flag = match mode {
            SelMode::Replace => "-r",
            SelMode::Remove => "-d",
            _ => "-add",
        };
        if parts.is_empty() {
            if mode == SelMode::Replace && app.s.hilite().iter().any(|id| !app.s.comp_sel_active(id).is_empty()) {
                app.s.checkpoint_selection("select");
                for id in app.s.hilite() {
                    app.s.clear_active_comp(&id);
                }
                app.s.rev += 1;
            }
            return;
        }
        // keep the echo short for big selections
        let mel = format!("select {flag} {};", parts.join(" "));
        app.s.checkpoint_selection("select");
        let _ = app.exec_mel(&mel, parts.len() < 200);
        return;
    }
    let allow_templates = !app.sel_mask_off.contains("template");
    let ids = {
        let s = &app.s;
        viewport::region_objects(s, &vp, cv, region, center, &mut app.mesh_cache, allow_templates)
    };
    let ids = filter_picks(app, ids);
    if !ids.is_empty() || (mode == SelMode::Replace && !app.s.sel.is_empty()) {
        app.s.checkpoint_selection("select");
    }
    app.select_names(&ids, if mode == SelMode::Toggle && ids.is_empty() { SelMode::Add } else { mode });
}


/// Move / rotate / scale manipulator. Returns true while it owns the mouse.
/// Transform channels picked in the Channel Box (all translate, all rotate or all scale): the
/// manipulator shows just those axes, as in Maya.
/// The Channel Box has a history-node channel armed (not an object transform). Selecting one
/// hides that tool's Show Manipulator gizmo/panel until T.
fn channel_manip_is_history(app: &IncaApp) -> bool {
    if app.panels.cb_pick_from_inview {
        return false;
    }
    app.panels.cb_armed
        && !app.panels.cb_pick.is_empty()
        && app.panels.cb_pick.iter().all(|p| p.targets.iter().all(|t| matches!(t, NodeRef::History(..))))
}

fn channel_modes(app: &IncaApp) -> Option<(Tool, EnumSet<GizmoMode>)> {
    if !app.panels.cb_armed || app.panels.cb_manips.unwrap_or(2).min(2) < 2 || app.panels.cb_sel.is_empty() || app.s.comp_editing() {
        return None;
    }
    // Maya draws these single-axis manipulators only for the object's transform channels. A
    // history node's inputs (Extrude's Translate X, etc.) keep their own Show Manipulator; the
    // Channel Box virtual slider still works for them via MMB.
    if app.panels.cb_pick.is_empty()
        || !app.panels.cb_pick.iter().all(|p| p.targets.iter().all(|t| matches!(t, NodeRef::Dag(_))))
    {
        return None;
    }
    let mut kind = None;
    let mut modes = EnumSet::new();
    for c in &app.panels.cb_sel {
        let (k, axis) = c.split_at(c.len().saturating_sub(1));
        let (tool, m) = match (k, axis) {
            ("translate", "X") => (Tool::Move, GizmoMode::TranslateX),
            ("translate", "Y") => (Tool::Move, GizmoMode::TranslateY),
            ("translate", "Z") => (Tool::Move, GizmoMode::TranslateZ),
            ("rotate", "X") => (Tool::Rotate, GizmoMode::RotateX),
            ("rotate", "Y") => (Tool::Rotate, GizmoMode::RotateY),
            ("rotate", "Z") => (Tool::Rotate, GizmoMode::RotateZ),
            ("scale", "X") => (Tool::Scale, GizmoMode::ScaleX),
            ("scale", "Y") => (Tool::Scale, GizmoMode::ScaleY),
            ("scale", "Z") => (Tool::Scale, GizmoMode::ScaleZ),
            _ => return None,
        };
        if kind.is_some_and(|t| t != tool) {
            return None;
        }
        kind = Some(tool);
        modes.insert(m);
    }
    kind.map(|k| (k, modes))
}

/// The manipulator handle under the cursor (probing each handle on its own). The temporary
/// gizmo is updated with the current target transform first: `GizmoConfig` alone carries no
/// translation/rotation, so picking against it directly would test a gizmo at the world origin.
fn handle_at(config: &GizmoConfig, cursor: Pos2, tf: &Transform) -> Option<GizmoMode> {
    // planes / centre last: an axis drawn over a plane wins
    let mut order: Vec<GizmoMode> = config.modes.iter().collect();
    order.sort_by_key(|m| (m.axes().len(), matches!(m, GizmoMode::TranslateView | GizmoMode::RotateView | GizmoMode::ScaleUniform)));
    order.into_iter().find(|m| {
        let mut c = *config;
        // Keep the full mode set so the subgizmo's handle geometry matches the drawn gizmo;
        // forcing the mode still isolates the pick to this handle.
        c.mode_override = Some(*m);
        let mut g = Gizmo::new(c);
        g.update(GizmoInteraction { cursor_pos: (cursor.x, cursor.y), hovered: true, drag_started: false, dragging: false }, std::slice::from_ref(tf));
        g.pick_preview((cursor.x, cursor.y))
    })
}

/// The central handle of a manipulator (JS `XYZ` / `E`).
fn is_center_handle(m: GizmoMode) -> bool {
    matches!(m, GizmoMode::TranslateView | GizmoMode::RotateView | GizmoMode::ScaleUniform | GizmoMode::Arcball)
}

/// Ctrl on an axis locks it: the drag happens in the plane of the other two (JS `PLANE_OF`).
///
/// transform-gizmo's plane modes are named after the corner their handle is drawn at, not after
/// the axes they free: `TranslateXY` sits between +Y and +Z and its plane normal is X, so it
/// keeps X fixed (the YZ plane); `TranslateYZ` keeps Z fixed (the XY plane). `XZ` is symmetric.
/// The scale plane modes follow the same convention.
fn plane_of(m: GizmoMode) -> GizmoMode {
    match m {
        GizmoMode::TranslateX => GizmoMode::TranslateXY,
        GizmoMode::TranslateY => GizmoMode::TranslateXZ,
        GizmoMode::TranslateZ => GizmoMode::TranslateYZ,
        GizmoMode::ScaleX => GizmoMode::ScaleXY,
        GizmoMode::ScaleY => GizmoMode::ScaleXZ,
        GizmoMode::ScaleZ => GizmoMode::ScaleYZ,
        _ => m,
    }
}

/// The X / Y / Z handle for a translate or scale mode (JS auto-axis drag).
fn axis_handle(tool: Tool, i: usize) -> GizmoMode {
    if tool == Tool::Scale {
        [GizmoMode::ScaleX, GizmoMode::ScaleY, GizmoMode::ScaleZ][i]
    } else {
        [GizmoMode::TranslateX, GizmoMode::TranslateY, GizmoMode::TranslateZ][i]
    }
}

/// The X / Y / Z index of a single-axis scale handle.
fn scale_axis_index(m: GizmoMode) -> Option<usize> {
    match m {
        GizmoMode::ScaleX => Some(0),
        GizmoMode::ScaleY => Some(1),
        GizmoMode::ScaleZ => Some(2),
        _ => None,
    }
}

/// The handle whose yellow highlight the custom scale cubes follow. A Ctrl+axis drag runs as the
/// opposite plane but Maya highlights only the locked axis; a direct plane drag highlights the
/// two free axes (the plane handle's own colour rule).
fn scale_color_handle(h: GizmoMode, axis_lock: Option<usize>) -> GizmoMode {
    axis_lock.map_or(h, |a| axis_handle(Tool::Scale, a))
}

/// Which local scale components a scale handle drives. The plane modes are named after the
/// corner they sit at (the axis they keep fixed), while the JS names them after the axes they
/// scale (`XY` scales X and Y), hence the swap.
fn scale_axes(m: GizmoMode) -> [bool; 3] {
    match m {
        GizmoMode::ScaleX => [true, false, false],
        GizmoMode::ScaleY => [false, true, false],
        GizmoMode::ScaleZ => [false, false, true],
        GizmoMode::ScaleXY => [false, true, true],
        GizmoMode::ScaleXZ => [true, false, true],
        GizmoMode::ScaleYZ => [true, true, false],
        _ => [true, true, true],
    }
}

/// JS `middleDrag` rotation: dx * 0.5 degrees about the active axis, applied in world space
/// (`quaternion.copy(st.quat).premultiply(q)`), with the view handle turned the other way.
fn js_rotate(start: DQuat, handle: GizmoMode, dx: f64, snap_deg: Option<f64>, view_fwd: DVec3) -> DQuat {
    let mut deg = dx * 0.5;
    if let Some(s) = snap_deg {
        deg = (deg / s).round() * s;
    }
    let axis = match handle {
        GizmoMode::RotateX => start * DVec3::X,
        GizmoMode::RotateY => start * DVec3::Y,
        GizmoMode::RotateZ => start * DVec3::Z,
        _ => -view_fwd,
    };
    let ang = if handle == GizmoMode::RotateView { -deg } else { deg };
    DQuat::from_axis_angle(axis, ang.to_radians()) * start
}

/// Signed screen movement from `origin` along the screen direction `p -> q`.
fn along_projected(p: Pos2, q: Pos2, origin: Pos2, cursor: Pos2) -> Option<f64> {
    let v = q - p;
    let l = v.length();
    (l > 1e-6).then(|| ((cursor - origin).dot(v) / l) as f64)
}

/// Shift+MMB / auto-axis scale: follow the handle's screen projection instead of horizontal dx.
/// Plane handles use the diagonal of their two free axes.
fn scale_drag_along(handle: GizmoMode, d: &GizmoDrag, cv: &CamView, rect: Rect, cursor: Pos2) -> Option<f64> {
    let mut dir = DVec3::ZERO;
    for i in previous_state_axes(Some(handle)) {
        dir += DQuat::from(d.start.rotation) * [DVec3::X, DVec3::Y, DVec3::Z][i];
    }
    let dir = dir.normalize_or_zero();
    if dir == DVec3::ZERO {
        return None;
    }
    let pivot = DVec3::from(d.start.translation);
    let p = cv.project(pivot, rect)?;
    let q = cv.project(pivot + dir, rect)?;
    along_projected(p, q, d.press_px, cursor)
}

/// JS `middleDrag` scale: exp(drag * 0.01) on the handle's axes (`Math.max(s, snap(f, s))`).
fn js_scale(handle: GizmoMode, drag: f64, snap: Option<f64>) -> DVec3 {
    let mut f = (drag * 0.01).exp();
    if let Some(s) = snap {
        f = ((f / s).round() * s).max(s);
    }
    let ax = scale_axes(handle);
    DVec3::new(if ax[0] { f } else { 1.0 }, if ax[1] { f } else { 1.0 }, if ax[2] { f } else { 1.0 })
}

/// The axis a Move LMB drag isolates: Maya hides the other axes and plane handles while the
/// axis is held, leaving the clicked arrow and the centre. Edit Pivot drags the pivot with the
/// Move manipulator, so it isolates the same way (its centre sphere stays).
fn move_axis_solo(tool: Tool, handle: Option<GizmoMode>, js_drag: bool, extrude: bool) -> Option<GizmoMode> {
    if tool != Tool::Move || js_drag || extrude {
        return None;
    }
    handle.filter(|h| matches!(h, GizmoMode::TranslateX | GizmoMode::TranslateY | GizmoMode::TranslateZ))
}

/// The plane a Move LMB drag isolates: Maya drops the arrowheads, draws the two free axes as
/// yellow lines, leaves the locked axis in its own colour, and keeps the plane handle/centre.
fn move_plane_solo(tool: Tool, handle: Option<GizmoMode>, js_drag: bool, extrude: bool) -> Option<GizmoMode> {
    if tool != Tool::Move || js_drag || extrude {
        return None;
    }
    handle.filter(|h| matches!(h, GizmoMode::TranslateXY | GizmoMode::TranslateXZ | GizmoMode::TranslateYZ))
}

/// Move and Scale use the full manipulator size; Rotate is scaled down so its outer ring fits
/// in roughly the same footprint as the Move arrows.
const ROTATE_SIZE_SCALE: f32 = 0.85;
/// Maya's Edit Pivot orientation rings sit close around the pivot, much smaller than the Rotate
/// tool's rings (roughly half the Move handle radius).
const PIVOT_RING_SCALE: f32 = 0.37;

fn tool_gizmo_scale(tool: Tool) -> f32 {
    if tool == Tool::Rotate {
        ROTATE_SIZE_SCALE
    } else {
        1.0
    }
}

/// The manipulator's look for a tool: Maya's pure axis colours, and for Move its one-pixel,
/// fully opaque shafts.
fn manip_visuals(tool: Tool, manip_size: f32) -> GizmoVisuals {
    let mut visuals = GizmoVisuals {
        gizmo_size: MANIP_SIZE * manip_size * tool_gizmo_scale(tool),
        stroke_width: MANIP_STROKE,
        // The transform cursor's 16 px square is the hit area; its half-diagonal is about
        // 11.3 px, so picking clears the whole square in every direction.
        pick_padding: 9.8,
        ..Default::default()
    };
    // Maya's axis/ring colours are fully opaque at rest; plane fills use their own alpha.
    visuals.inactive_alpha = 1.0;
    if matches!(tool, Tool::Move | Tool::Scale) {
        // drawn 1 px; sizes and the pick distance keep the 3 px stroke
        visuals.shaft_width = Some(1.0);
    }
    if tool == Tool::Rotate {
        // Maya's thin rings; radii and picking still use the 3 px stroke
        visuals.ring_width = Some(1.0);
        // keep every ring visible while dragging the gray Arcball, so the rotation reads
        visuals.draw_all_when_active = true;
    }
    [visuals.x_color, visuals.y_color, visuals.z_color] = AXIS_COLORS;
    visuals.s_color = match tool {
        Tool::Rotate => VIEW_ROTATE_CYAN,
        Tool::Move => MOVE_CENTER_IDLE,
        _ => Color32::from_rgb(220, 220, 220),
    };
    visuals
}

/// World-space length of the normal Move arrow shaft: inside the centre to the cone base.
fn move_arrow_world(scale_factor: f64, gizmo_size: f32) -> (f64, f64) {
    let width = scale_factor * MANIP_STROKE as f64;
    let start = width * 0.5 + scale_factor * gizmo_size as f64 * 0.2;
    let length = scale_factor * gizmo_size as f64 - start - width * 2.0;
    let cone = (MOVE_CONE_HEIGHT as f64).min((length / scale_factor).max(0.0) * 0.4);
    (start, start + length - cone * scale_factor)
}

/// Maya's plane-drag look: no arrowheads, the two free axes are yellow lines, the locked axis
/// stays in its own colour, and the plane handle itself is drawn by the gizmo in yellow. The
/// endpoints are projected from the same 3D arrow shaft, so perspective matches the handle.
fn draw_plane_drag_axes(painter: &egui::Painter, plane: GizmoMode, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, size: f32) {
    let Some(locked) = plane_lock_axis(plane) else { return };
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::ONE, rot, pivot);
        let mvp = cv.view_proj() * model;
        mvp.w_axis.w / cv.proj.x_axis.x / rect.width() as f64 * 2.0
    };
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return;
    }
    let (start, end) = move_arrow_world(scale_factor, size);
    if end <= start {
        return;
    }
    for (i, axis) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
        let direction = rot * axis;
        let (Some(a), Some(b)) = (cv.project(pivot + direction * start, rect), cv.project(pivot + direction * end, rect)) else { continue };
        let color = if i == locked { AXIS_COLORS[i] } else { MANIP_SELECTED };
        painter.line_segment([a, b], Stroke::new(1.0, color));
    }
}

/// Radius of the dark camera-facing ring inside the Rotate tool: the same radius as the
/// grabbable axis rings, completing their hidden halves.
fn rotate_inner_radius(gizmo_size: f32) -> f32 {
    gizmo_size
}

/// Maya's dark, fully visible circle inside the Rotate rings. It is the wireframe of the gray
/// Arcball circle, always facing the camera, and is never picked.
fn draw_rotate_inner_ring(painter: &egui::Painter, pivot: DVec3, cv: &CamView, rect: Rect, gizmo_size: f32) {
    let Some(p) = cv.project(pivot, rect) else { return };
    painter.circle_stroke(p, rotate_inner_radius(gizmo_size), Stroke::new(1.0, Color32::from_rgb(55, 55, 55)));
}

/// Maya's rotate feedback: two grey sticks from the pivot (the fixed start angle and the rotating
/// current angle) with the swept pie filled between them.
fn draw_rotate_pie(painter: &egui::Painter, d: &GizmoDrag, cv: &CamView, rect: Rect, size: f32, point: f32) {
    let Some(handle) = d.handle else { return };
    let axis = match handle {
        GizmoMode::RotateX => DQuat::from(d.start.rotation) * DVec3::X,
        GizmoMode::RotateY => DQuat::from(d.start.rotation) * DVec3::Y,
        GizmoMode::RotateZ => DQuat::from(d.start.rotation) * DVec3::Z,
        GizmoMode::RotateView => cv.fwd,
        _ => return,
    }
    .normalize();
    let pivot = DVec3::from(d.start.translation);
    let Some(p) = cv.project(pivot, rect) else { return };
    let helper = if axis.dot(DVec3::Y).abs() < 0.9 { DVec3::Y } else { DVec3::X };
    let u = axis.cross(helper).normalize();
    let v = axis.cross(u).normalize();
    // Match the vendor ring radius exactly instead of estimating it from the screen direction.
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::from(d.start.scale), DQuat::from(d.start.rotation), pivot);
        let mvp = cv.view_proj() * model;
        (mvp.w_axis.w as f32) / (cv.proj.x_axis.x as f32) / rect.width() * 2.0
    };
    let radius = (scale_factor * (size + if handle == GizmoMode::RotateView { 8.0 } else { 0.0 })) as f64;
    // The grab point fixes the start stick. Intersect the press ray with the ring plane for
    // sub-pixel angle precision at every zoom level (sampling the ring was visibly coarse).
    let start = {
        let ray = cv.ray(d.press_px, rect);
        let denom = ray.dir.dot(axis);
        if denom.abs() < 1e-9 {
            0.0
        } else {
            let t = (pivot - ray.origin).dot(axis) / denom;
            let w = ray.origin + ray.dir * t - pivot;
            w.dot(v).atan2(w.dot(u)) as f32
        }
    };
    let delta = DQuat::from(d.cur.rotation) * DQuat::from(d.start.rotation).inverse();
    let mut sweep = 2.0 * DVec3::new(delta.x, delta.y, delta.z).dot(axis).atan2(delta.w);
    if sweep > std::f64::consts::PI {
        sweep -= std::f64::consts::TAU;
    } else if sweep < -std::f64::consts::PI {
        sweep += std::f64::consts::TAU;
    }
    let sweep = sweep as f32;
    let color = Color32::from_rgba_unmultiplied(190, 190, 190, 170);
    let ring = |a: f32| cv.project(pivot + (u * a.cos() as f64 + v * a.sin() as f64) * radius, rect);
    let (Some(start_pos), Some(end_pos)) = (ring(start), ring(start + sweep)) else { return };
    painter.line_segment([p, start_pos], Stroke::new(1.5, color));
    painter.line_segment([p, end_pos], Stroke::new(1.5, color));
    let r = (point * 0.5).max(1.0);
    painter.rect_filled(Rect::from_center_size(p, vec2(r * 2.0, r * 2.0)), 0.0, color);
    painter.rect_filled(Rect::from_center_size(start_pos, vec2(r * 2.0, r * 2.0)), 0.0, color);
    painter.rect_filled(Rect::from_center_size(end_pos, vec2(r * 2.0, r * 2.0)), 0.0, color);
    if sweep.abs() > 0.02 && start_pos.distance(end_pos) > 1.0 {
        let steps = ((sweep.abs() / 0.08) as usize).clamp(2, 48);
        let mut pts = Vec::with_capacity(steps + 2);
        pts.push(p);
        for i in 0..=steps {
            if let Some(q) = ring(start + sweep * i as f32 / steps as f32) {
                pts.push(q);
            }
        }
        if pts.len() > 2 {
            viewport::draw_polygon(painter, &pts, Color32::from_rgba_unmultiplied(240, 225, 80, 46), None);
        }
    }
}

fn draw_cube_at(painter: &egui::Painter, center: DVec3, rot: DQuat, cv: &CamView, rect: Rect, half_px: f32, color: Color32) {
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::ONE, rot, center);
        let mvp = cv.view_proj() * model;
        (mvp.w_axis.w as f32) / (cv.proj.x_axis.x as f32) / rect.width() * 2.0
    };
    let half = (scale_factor * half_px) as f64;
    let corners = [
        DVec3::new(-1.0, -1.0, -1.0),
        DVec3::new(1.0, -1.0, -1.0),
        DVec3::new(1.0, 1.0, -1.0),
        DVec3::new(-1.0, 1.0, -1.0),
        DVec3::new(-1.0, -1.0, 1.0),
        DVec3::new(1.0, -1.0, 1.0),
        DVec3::new(1.0, 1.0, 1.0),
        DVec3::new(-1.0, 1.0, 1.0),
    ];
    let mut pts = [None; 8];
    for (i, c) in corners.iter().enumerate() {
        pts[i] = cv.project(center + rot * (*c * half), rect);
    }
    if pts.iter().any(Option::is_none) {
        return;
    }
    let mut min = (f32::MAX, f32::MAX);
    let mut max = (f32::MIN, f32::MIN);
    for p in pts.iter().flatten() {
        min = (min.0.min(p.x), min.1.min(p.y));
        max = (max.0.max(p.x), max.1.max(p.y));
    }
    if max.0 - min.0 > 80.0 || max.1 - min.1 > 80.0 {
        return;
    }
    let light = (cv.up + cv.right * 0.25 - cv.fwd * 0.75).normalize();
    let shade = |f: f64| {
        let k = (0.82 + 0.18 * f.max(0.0)) as f32;
        Color32::from_rgb((color.r() as f32 * k) as u8, (color.g() as f32 * k) as u8, (color.b() as f32 * k) as u8)
    };
    let faces = [
        (DVec3::Z, [4, 5, 6, 7]),
        (DVec3::NEG_Z, [1, 0, 3, 2]),
        (DVec3::X, [1, 2, 6, 5]),
        (DVec3::NEG_X, [0, 4, 7, 3]),
        (DVec3::Y, [3, 7, 6, 2]),
        (DVec3::NEG_Y, [0, 1, 5, 4]),
    ];
    for (normal, idx) in faces {
        let n = rot * normal;
        let face_center = center + n * half;
        if n.dot(cv.eye - face_center) <= 0.0 {
            continue;
        }
        let poly: Vec<Pos2> = idx.iter().filter_map(|&i| pts[i]).collect();
        if poly.len() == 4 {
            viewport::draw_polygon(painter, &poly, shade(n.dot(light)), None);
        }
    }
}

fn draw_scale_center_cube(painter: &egui::Painter, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, scale: f32, color: Color32) {
    draw_cube_at(painter, pivot, rot, cv, rect, MANIP_SIZE * 0.045 * scale, color);
}

/// Maya-style scale axes: a coloured shaft ending in a cube.
fn scale_cube_color(active: Option<GizmoMode>, axis: usize) -> Color32 {
    let axis_active = active == Some([GizmoMode::ScaleX, GizmoMode::ScaleY, GizmoMode::ScaleZ][axis]);
    let plane_free = active.and_then(plane_lock_axis).is_some_and(|locked| locked != axis);
    if axis_active || plane_free {
        MANIP_SELECTED
    } else {
        AXIS_COLORS[axis]
    }
}

fn draw_scale_axis_cubes(painter: &egui::Painter, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, size: f32, scale: f32, active: Option<GizmoMode>, axes: [bool; 3], dragged_axes: [bool; 3], factors: [f64; 3]) {
    let Some(p) = cv.project(pivot, rect) else { return };
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::ONE, rot, pivot);
        let mvp = cv.view_proj() * model;
        (mvp.w_axis.w as f32) / (cv.proj.x_axis.x as f32) / rect.width() * 2.0
    };
    let start_len = (scale_factor * (size * 0.2 + 1.5)) as f64;
    let base_len = (scale_factor * (size - 6.0)) as f64;
    let half = MANIP_SIZE * 0.045 * scale;
    for i in 0..3 {
        if !axes[i] {
            continue;
        }
        let world_axis = rot * [DVec3::X, DVec3::Y, DVec3::Z][i];
        let Some(q) = cv.project(pivot + world_axis, rect) else { continue };
        if q.distance(p) < 2.0 {
            continue;
        }
        let factor = factors[i];
        let center = pivot + world_axis * (base_len * factor);
        let Some(e) = cv.project(center, rect) else { continue };
        let color = scale_cube_color(active, i);
        if dragged_axes[i] {
            if factor > 1.0 + 1e-3 {
                // Only the part beyond the old grey handle is shown in yellow.
                if let (Some(a), Some(b)) = (cv.project(pivot + world_axis * base_len, rect), cv.project(center, rect)) {
                    painter.line_segment([a, b], Stroke::new(1.0, color));
                }
            } else if factor < 0.0 {
                if let (Some(a), Some(b)) = (cv.project(pivot + world_axis * (-start_len), rect), cv.project(center, rect)) {
                    painter.line_segment([a, b], Stroke::new(1.0, color));
                }
            }
        } else {
            if let Some(a) = cv.project(pivot + world_axis * (if factor < 0.0 { -start_len } else { start_len }), rect) {
                painter.line_segment([a, e], Stroke::new(1.0, color));
            }
        }
        draw_cube_at(painter, center, rot, cv, rect, half, color);
    }
}

fn scale_center_color(active: Option<GizmoMode>) -> Color32 {
    if active == Some(GizmoMode::ScaleUniform) {
        MANIP_SELECTED
    } else {
        Color32::from_rgb(0, 255, 255)
    }
}

/// Draw the old scale axes as grey sticks with square heads. The sticks start at the pivot, like
/// the Move tool's previous-state feedback, so they converge at the centre instead of stopping at
/// the inner handle circle.
fn draw_scale_old_axes(painter: &egui::Painter, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, size: f32, point: f32, axes: &[usize]) {
    let Some(p) = cv.project(pivot, rect) else { return };
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::ONE, rot, pivot);
        let mvp = cv.view_proj() * model;
        (mvp.w_axis.w as f32) / (cv.proj.x_axis.x as f32) / rect.width() * 2.0
    };
    let base_len = (scale_factor * (size - 6.0)) as f64;
    let gray = Color32::from_rgba_unmultiplied(190, 190, 190, 170);
    let r = (point * 0.5).max(1.0);
    for &i in axes {
        let world_axis = rot * [DVec3::X, DVec3::Y, DVec3::Z][i];
        let Some(q) = cv.project(pivot + world_axis, rect) else { continue };
        if q.distance(p) < 2.0 {
            continue;
        }
        let Some(e) = cv.project(pivot + world_axis * base_len, rect) else { continue };
        painter.line_segment([p, e], Stroke::new(1.5, gray));
        painter.rect_filled(Rect::from_center_size(e, vec2(r * 2.0, r * 2.0)), 0.0, gray);
    }
}

/// The old scale axes while a drag is active.
fn draw_scale_previous(painter: &egui::Painter, d: &GizmoDrag, cv: &CamView, rect: Rect, size: f32, point: f32) {
    let pivot = DVec3::from(d.start.translation);
    let rot = DQuat::from(d.start.rotation);
    draw_scale_old_axes(painter, pivot, rot, cv, rect, size, point, &previous_state_axes(d.handle));
}


/// that axis; plane handles show the two free axes; view/centre handles show all three.
fn previous_state_axes(handle: Option<GizmoMode>) -> Vec<usize> {
    match handle {
        Some(GizmoMode::TranslateX | GizmoMode::ScaleX | GizmoMode::RotateX) => vec![0],
        Some(GizmoMode::TranslateY | GizmoMode::ScaleY | GizmoMode::RotateY) => vec![1],
        Some(GizmoMode::TranslateZ | GizmoMode::ScaleZ | GizmoMode::RotateZ) => vec![2],
        Some(GizmoMode::TranslateXY | GizmoMode::ScaleXY) => vec![1, 2],
        Some(GizmoMode::TranslateXZ | GizmoMode::ScaleXZ) => vec![0, 2],
        Some(GizmoMode::TranslateYZ | GizmoMode::ScaleYZ) => vec![0, 1],
        _ => vec![0, 1, 2],
    }
}

/// Previous-state feedback while dragging an axis/centre: the start transform's axes with square
/// endpoints. Hidden for plane-handle drags, where Maya doesn't show it. The endpoints are
/// projected from the same world-space arrow, so a foreshortened axis gets a shorter ghost
/// instead of a full-length screen-space stick.
fn draw_previous_state(painter: &egui::Painter, d: &GizmoDrag, cv: &CamView, rect: Rect, size: f32, point: f32) {
    if point <= 0.0 {
        return;
    }
    let pivot = DVec3::from(d.start.translation);
    let rot = DQuat::from(d.start.rotation);
    let Some(p) = cv.project(pivot, rect) else { return };
    let scale_factor = {
        let model = DMat4::from_scale_rotation_translation(DVec3::ONE, rot, pivot);
        let mvp = cv.view_proj() * model;
        mvp.w_axis.w / cv.proj.x_axis.x / rect.width() as f64 * 2.0
    };
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return;
    }
    let color = Color32::from_rgba_unmultiplied(190, 190, 190, 170);
    // Maya's previous-state ghost ends where the drawn shaft ends: at the arrow cone's base.
    let len = ((size - MANIP_STROKE * 2.0 - MOVE_CONE_HEIGHT) as f64).max(1.0) * scale_factor;
    let r = (point * 0.5).max(1.0);
    for i in previous_state_axes(d.handle) {
        let Some(e) = cv.project(pivot + rot * [DVec3::X, DVec3::Y, DVec3::Z][i] * len, rect) else { continue };
        if e.distance(p) < 2.0 {
            continue;
        }
        painter.line_segment([p, e], Stroke::new(1.5, color));
        painter.rect_filled(Rect::from_center_size(e, vec2(r * 2.0, r * 2.0)), 0.0, color);
    }
    // the previous pivot itself
    painter.rect_filled(Rect::from_center_size(p, vec2(r * 2.0, r * 2.0)), 0.0, color);
}

/// Maya's Manipulator Visibility preference: hiding applies to the idle manipulator,
/// not to a drag already in progress.
fn manipulator_hidden(prefs: &crate::prefs::Prefs, ctrl: bool, shift: bool, dragging: bool) -> bool {
    !dragging && ((ctrl && prefs.hide_manip_ctrl) || (shift && prefs.hide_manip_shift) || (ctrl && shift && prefs.hide_manip_ctrl_shift))
}

/// The axis locked by a plane handle. `TranslateXY` keeps X fixed (the YZ plane), etc.
fn plane_lock_axis(handle: GizmoMode) -> Option<usize> {
    match handle {
        GizmoMode::TranslateXY | GizmoMode::ScaleXY => Some(0),
        GizmoMode::TranslateXZ | GizmoMode::ScaleXZ => Some(1),
        GizmoMode::TranslateYZ | GizmoMode::ScaleYZ => Some(2),
        _ => None,
    }
}

/// Maya's Move centre handle: a yellow square, or the square lying in the plane left free by a
/// Ctrl+LMB axis lock. Snapping uses the native circle instead. The square is cyan while an axis
/// or plane handle is the selected handle.
fn center_square_color(active: Option<GizmoMode>) -> Color32 {
    if matches!(active, Some(GizmoMode::TranslateX | GizmoMode::TranslateY | GizmoMode::TranslateZ | GizmoMode::TranslateXY | GizmoMode::TranslateXZ | GizmoMode::TranslateYZ)) {
        VIEW_ROTATE_CYAN
    } else {
        MOVE_CENTER_IDLE
    }
}

/// The snapping centre: Maya keeps the centre circle at the size of the yellow square it
/// replaces, not the larger transform-gizmo view circle.
fn draw_center_circle(painter: &egui::Painter, pivot: DVec3, cv: &CamView, rect: Rect, scale: f32, color: Color32) {
    if let Some(p) = cv.project(pivot, rect) {
        let r = MANIP_SIZE * 0.107 * scale;
        painter.circle_stroke(p, r, Stroke::new(1.0, color));
        painter.rect_filled(Rect::from_center_size(p, vec2(1.0, 1.0)), 0.0, color);
    }
}

fn draw_center_square(painter: &egui::Painter, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, scale: f32, locked: Option<usize>, color: Color32) {
    if let Some(axis) = locked {
        let (a, b) = match axis {
            0 => (DVec3::Y, DVec3::Z),
            1 => (DVec3::X, DVec3::Z),
            _ => (DVec3::X, DVec3::Y),
        };
        let upp = if cv.ortho {
            cv.units_per_px()
        } else {
            cv.units_per_px() * (cv.depth(pivot) / cv.coi).max(0.05)
        };
        let half = upp * (MANIP_SIZE as f64 * 0.107) * scale as f64;
        let u = rot * a * half;
        let v = rot * b * half;
        let pts: Vec<Pos2> = [pivot + u + v, pivot - u + v, pivot - u - v, pivot + u - v].into_iter().filter_map(|p| cv.project(p, rect)).collect();
        if pts.len() == 4 {
            viewport::draw_polygon(painter, &pts, Color32::TRANSPARENT, Some(Stroke::new(1.0, color)));
        }
    } else if let Some(p) = cv.project(pivot, rect) {
        // Maya: a thin square with a one-pixel point at the pivot
        let half = MANIP_SIZE * 0.107 * scale;
        painter.rect_stroke(Rect::from_center_size(p, vec2(half * 2.0, half * 2.0)), 0.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
        painter.rect_filled(Rect::from_center_size(p, vec2(1.0, 1.0)), 0.0, color);
    }
}

/// Edit Pivot options from Maya's D-mode marking menu, and the custom pivot orientation.
#[derive(Clone, Debug)]
pub struct PivotEdit {
    /// a component click moves the pivot onto it (Maya default: on)
    pub snap_position: bool,
    /// a component click also orients the pivot to it (Maya default: on)
    pub snap_orientation: bool,
    /// keep the custom pivot orientation when the selection changes
    pub pinned: bool,
    /// show the rotate rings that turn the pivot orientation in Edit Pivot
    pub show_orientation_handle: bool,
    /// write every pivot orientation change into the objects' rotate axis straight away
    pub bake_orientation: bool,
}

impl Default for PivotEdit {
    fn default() -> Self {
        PivotEdit { snap_position: true, snap_orientation: true, pinned: false, show_orientation_handle: true, bake_orientation: false }
    }
}

/// The custom pivot orientation in effect: set on the current selection, or pinned.
pub(crate) fn custom_pivot_orientation(app: &IncaApp) -> Option<DQuat> {
    if app.s.comp_editing() {
        return None;
    }
    let (sel, q) = app.s.pivot_orientation.as_ref()?;
    let q = DQuat::from_array(*q).normalize();
    // the same objects, in any order (component-mode round trips reorder the selection)
    let same = sel.len() == app.s.sel.len() && sel.iter().all(|o| app.s.sel.contains(o));
    (app.pivot_edit.pinned || same).then_some(q)
}

pub(crate) fn has_custom_pivot(app: &IncaApp) -> bool {
    if app.s.comp_editing() {
        app.s.comp_pivot.is_some()
    } else {
        custom_pivot_orientation(app).is_some()
    }
}

/// Turn the custom pivot orientation (live, while the orientation rings are dragged).
fn set_custom_pivot_orientation(app: &mut IncaApp, q: DQuat) {
    app.s.pivot_orientation = Some((app.s.sel.clone(), q.normalize().to_array()));
}

/// A finished pivot orientation change: baked into the selected objects' rotate axis when Bake
/// Pivot Orientation is on, otherwise kept as the custom pivot orientation.
fn commit_pivot_orientation(app: &mut IncaApp, q: DQuat) {
    if app.pivot_edit.bake_orientation {
        bake_pivot_orientation(app, q);
    } else {
        set_custom_pivot_orientation(app, q);
    }
}

/// MEL that writes a world orientation into the selected objects' rotateAxis / rotate so
/// their axes take it and they do not move. Objects whose rotate is locked, limited or keyed are
/// left out (the rotate would not hold, so the object would turn); their names come back too.
fn bake_pivot_mel(app: &IncaApp, q: DQuat) -> (String, Vec<String>) {
    // full precision: the rotate axis and rotate must cancel exactly for the object to stay put
    let f = |x: f64| format!("{x}");
    let (mut mel, mut skipped) = (String::new(), vec![]);
    const ATTRS: [&str; 8] = ["rotate", "rotateX", "rotateY", "rotateZ", "rotateAxis", "rotateAxisX", "rotateAxisY", "rotateAxisZ"];
    for id in &app.s.sel {
        let Some(node) = app.s.node(id) else { continue };
        if node.startup() || app.s.world_matrix(id).determinant().abs() < 1e-12 {
            continue;
        }
        let n = app.s.name_of(id);
        let fixed = ATTRS.iter().any(|a| node.is_locked(a)) || node.xf.lim.rotate.on || ["rotateX", "rotateY", "rotateZ"].iter().any(|a| app.s.anim_is_keyed(id, a));
        if fixed {
            skipped.push(n);
            continue;
        }
        let Some((ra, r)) = app.s.baked_axis_channels(id, q) else { continue };
        mel += &format!("setAttr {n}.rotateAxis {} {} {};
setAttr {n}.rotate {} {} {};
", f(ra[0]), f(ra[1]), f(ra[2]), f(r[0]), f(r[1]), f(r[2]));
    }
    (mel, skipped)
}

/// Run pivot MEL (a snap and/or a bake) as one undo step, and keep `q` as the custom
/// orientation so the manipulator keeps showing it, also in World space after a bake.
fn run_pivot_edit(app: &mut IncaApp, mel: &str, skipped: &[String], q: Option<DQuat>) {
    if !mel.is_empty() {
        if let Err(e) = app.run_mel("edit pivot", mel) {
            app.last_result = format!("// Error: {e} //");
        }
    } else if q.is_some() {
        // an orientation-only snap (Ctrl / Ctrl+Shift) still gets its own undo step
        app.s.checkpoint("edit pivot");
    }
    if !skipped.is_empty() {
        app.last_result = format!("// Warning: pivot orientation not baked on {} (rotate is locked, limited or keyed) //", skipped.join(", "));
    }
    if let Some(q) = q {
        set_custom_pivot_orientation(app, q);
    }
}

/// Bake a world orientation into the selected objects (one undo step).
fn bake_pivot_orientation(app: &mut IncaApp, q: DQuat) {
    let (mel, skipped) = bake_pivot_mel(app, q);
    run_pivot_edit(app, &mel, &skipped, Some(q));
}

/// Maya's Pin Component Pivot. Unpinning drops the component pivot (and the object custom
/// orientation) so the manipulator follows the selection again.
pub(crate) fn set_pivot_pinned(app: &mut IncaApp, pinned: bool) {
    app.pivot_edit.pinned = pinned;
    if !pinned {
        if app.s.comp_pivot.is_some() {
            app.s.checkpoint("pivot");
            app.s.comp_pivot = None;
            app.s.comp_pivot_sel = None;
        }
        app.s.pivot_orientation = None;
    }
}

/// The Pivot Reset button: back to the selection's centre and the object's axes.
pub(crate) fn reset_pivot(app: &mut IncaApp) {
    if app.s.comp_editing() {
        if app.s.comp_pivot.is_some() {
            app.s.checkpoint("pivot");
            app.s.comp_pivot = None;
            app.s.comp_pivot_sel = None;
        }
    } else {
        app.s.pivot_orientation = None;
        app.action("centerPivot");
    }
}

/// An item of the Edit Pivot marking menu.
pub(crate) fn pivot_menu_action(app: &mut IncaApp, act: crate::marking::PivotAct) {
    use crate::marking::PivotAct as P;
    match act {
        P::PinComponentPivot => {
            let pinned = !app.pivot_edit.pinned;
            set_pivot_pinned(app, pinned);
        }
        P::SnapOrientation => app.pivot_edit.snap_orientation = !app.pivot_edit.snap_orientation,
        P::SnapPosition => app.pivot_edit.snap_position = !app.pivot_edit.snap_position,
        P::ShowOrientationHandle => app.pivot_edit.show_orientation_handle = !app.pivot_edit.show_orientation_handle,
        P::BakeOrientation => {
            app.pivot_edit.bake_orientation = !app.pivot_edit.bake_orientation;
            // Maya bakes the custom orientation that is already there
            if app.pivot_edit.bake_orientation {
                if let Some(q) = custom_pivot_orientation(app) {
                    bake_pivot_orientation(app, q);
                }
            }
        }
        P::Exit => app.set_pivot_mode(false),
        P::ResetOrientation => {
            if app.s.comp_editing() {
                if app.s.comp_pivot.is_some_and(|c| c.ori.is_some()) {
                    app.s.checkpoint("pivot");
                    if let Some(cp) = app.s.comp_pivot.as_mut() {
                        cp.ori = None;
                    }
                }
            } else {
                app.s.pivot_orientation = None;
            }
        }
        // Maya resets an object pivot to its bounding-box centre
        P::ResetPosition => {
            if app.s.comp_editing() {
                if app.s.comp_pivot.is_some() {
                    app.s.checkpoint("pivot");
                    app.s.comp_pivot = None;
                    app.s.comp_pivot_sel = None;
                }
            } else {
                app.action("centerPivot");
            }
        }
        P::Reset => reset_pivot(app),
    }
}

/// World orientation a component gives the pivot (Maya's Snap Pivot Orientation): X along a
/// face's normal, along the bisector of an edge's two faces, or along a vertex's normal; Y along
/// the face's first edge, along the edge, or the anchoring of world -Z for a vertex; Z completes
/// the frame. (Frames taken from Maya 2020 itself, not guessed.)
pub(crate) fn component_frame(pm: &inca_core::mesh::PolyMesh, comp: &Comp) -> DQuat {
    let topo = pm.topo();
    let normal = |f: usize| pm.face_normal(f).normalize_or_zero();
    let normal_sum = |fs: Option<&Vec<usize>>| fs.map(|fs| fs.iter().map(|&f| normal(f)).sum::<DVec3>()).unwrap_or(DVec3::ZERO);
    let (x, y_hint) = match *comp {
        Comp::F(f) => {
            let face = &pm.f[f];
            (normal(f), pm.v[face[1 % face.len()] as usize] - pm.v[face[0] as usize])
        }
        // X between the two faces, Y along the edge.
        Comp::E(a, b) => (topo.edge(a, b).map(|e| normal_sum(Some(&topo.edge_faces[e]))).unwrap_or(DVec3::ZERO), pm.v[b as usize] - pm.v[a as usize]),
        // X along the vertex normal; the roll does not follow the mesh's edge order.
        Comp::V(v) => (normal_sum(topo.vert_faces.get(v as usize)), -DVec3::Z),
    };
    let x = x.normalize_or_zero();
    if x == DVec3::ZERO {
        return DQuat::IDENTITY;
    }
    let mut y = y_hint - x * y_hint.dot(x);
    if y.length() < 1e-9 {
        y = x.any_orthonormal_vector();
    }
    let y = y.normalize();
    DQuat::from_mat3(&glam::DMat3::from_cols(x, y, x.cross(y))).normalize()
}

/// Maya's Edit Pivot modifier cursors, and what a click then changes: no modifier aligns
/// (position and orientation), Shift moves only, Ctrl turns only, Ctrl+Shift aims an axis at the
/// component. The selected pivot handle narrows Shift to one axis or plane and Ctrl+Shift to the
/// axis that aims (Maya's active handle; center aims X).
pub(crate) fn pivot_cursor_mode(mods: &egui::Modifiers, handle: Option<GizmoMode>) -> crate::icons::PivotCursor {
    use crate::icons::PivotCursor as C;
    match (mods.ctrl || mods.command, mods.shift) {
        (true, true) => match handle {
            Some(GizmoMode::TranslateY | GizmoMode::RotateY) => C::AimY,
            Some(GizmoMode::TranslateZ | GizmoMode::RotateZ) => C::AimZ,
            _ => C::AimX,
        },
        (true, false) => C::Orient,
        (false, true) => match handle {
            Some(GizmoMode::TranslateX | GizmoMode::ScaleX) => C::PosX,
            Some(GizmoMode::TranslateY | GizmoMode::ScaleY) => C::PosY,
            Some(GizmoMode::TranslateZ | GizmoMode::ScaleZ) => C::PosZ,
            // the gizmo names plane handles after the corner they sit at, so XY frees Y and Z
            Some(GizmoMode::TranslateXY | GizmoMode::ScaleXY) => C::PosYZ,
            Some(GizmoMode::TranslateXZ | GizmoMode::ScaleXZ) => C::PosXZ,
            Some(GizmoMode::TranslateYZ | GizmoMode::ScaleYZ) => C::PosXY,
            _ => C::Pos,
        },
        (false, false) => C::Align,
    }
}

/// The pivot handle picked in the active viewport: Maya's active handle.
pub(crate) fn pivot_active_handle(app: &IncaApp) -> Option<GizmoMode> {
    let tool = if app.pivot_mode { Tool::Move } else { app.tool };
    app.vp_state.active_handles[mode_index(tool)]
}

/// Maya's pos x / pos xy: the component point, projected onto the pivot axes the active handle
/// frees. All three axes give the point itself.
fn constrained_point(pivot: DVec3, point: DVec3, frame: DQuat, axes: &[usize]) -> DVec3 {
    let d = point - pivot;
    let axis = |i: usize| frame * [DVec3::X, DVec3::Y, DVec3::Z][i];
    axes.iter().fold(pivot, |p, &i| p + axis(i) * d.dot(axis(i)))
}

/// Maya's aim x / y / z: the pivot turns as little as it can so that `axis` points at the
/// component, keeping the rest of the current roll.
fn aim_frame(current: DQuat, axis: usize, dir: DVec3) -> Option<DQuat> {
    let d = dir.normalize_or_zero();
    (d != DVec3::ZERO).then(|| {
        let a = current * [DVec3::X, DVec3::Y, DVec3::Z][axis];
        (DQuat::from_rotation_arc(a, d) * current).normalize()
    })
}

/// A component a pivot can snap to: its world-space outline (a point, two edge ends or a face
/// loop) and the point the pivot goes to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PivotSnapTarget {
    pub mesh: String,
    pub comp: Comp,
    pub outline: Vec<DVec3>,
    pub point: DVec3,
    /// Pivot orientation the component gives (world): X along a face's normal, along an edge,
    /// or along a vertex normal, as Maya's Snap Pivot Orientation does.
    pub frame: DQuat,
}

/// The vertex, edge or face of a selected mesh under the cursor, in that order of preference
/// (Maya's multi-component pick), and where the pivot would snap to on it.
pub(crate) fn pivot_snap_target(s: &inca_core::scene::Scene, vp: &viewport::Viewport, mesh_cache: &mut viewport::MeshCache, cv: &CamView, cursor: Pos2, objects: &[String]) -> Option<PivotSnapTarget> {
    let meshes: Vec<String> = objects.iter().filter(|i| s.node(i).is_some_and(|n| n.mesh().is_some())).cloned().collect();
    if meshes.is_empty() {
        return None;
    }
    let (mesh, comp) = [CompMode::Vertex, CompMode::Edge, CompMode::Face]
        .into_iter()
        .find_map(|mode| viewport::pick_best_component(s, vp, cv, &meshes, mode, cursor, mesh_cache))?;
    // a selected mesh hidden behind another object under the cursor is not a target: the click
    // belongs to the object in front
    if viewport::pick_object_if(s, vp, cv, cursor, mesh_cache, &|_| true).is_some_and(|front| !meshes.contains(&front)) {
        return None;
    }
    let pm = s.mesh_world(&mesh)?;
    let outline: Vec<DVec3> = match comp {
        Comp::V(v) => vec![*pm.v.get(v as usize)?],
        Comp::E(a, b) => vec![*pm.v.get(a as usize)?, *pm.v.get(b as usize)?],
        Comp::F(f) => pm.f.get(f)?.iter().map(|&v| pm.v[v as usize]).collect(),
    };
    let point = match comp {
        Comp::F(f) => pm.face_center(f),
        _ => outline.iter().copied().sum::<DVec3>() / outline.len() as f64,
    };
    let frame = component_frame(&pm, &comp);
    Some(PivotSnapTarget { mesh, comp, outline, point, frame })
}

/// Maya's red pre-selection highlight of the pivot snap target.
fn draw_pivot_snap_target(painter: &egui::Painter, cv: &CamView, rect: Rect, t: &PivotSnapTarget) {
    const RED: Color32 = Color32::from_rgb(255, 0, 0);
    let pts: Vec<Pos2> = t.outline.iter().filter_map(|p| cv.project(*p, rect)).collect();
    if pts.len() != t.outline.len() {
        return;
    }
    match t.comp {
        Comp::V(_) => {
            painter.circle_filled(pts[0], 3.5, RED);
        }
        Comp::E(..) => {
            painter.line_segment([pts[0], pts[1]], Stroke::new(2.0, RED));
        }
        Comp::F(_) => {
            viewport::draw_polygon(
                painter,
                &pts,
                Color32::from_rgba_unmultiplied(255, 0, 0, 70),
                Some(Stroke::new(2.0, RED)),
            );
        }
    }
}

/// MEL that moves the pivots of `objects` to a world point (`xform -ws -piv`). Objects
/// flattened to zero scale are skipped: their world matrix can't be inverted.
fn snap_pivots_mel(app: &IncaApp, objects: &[String], p: DVec3) -> String {
    let f = |x: f64| format!("{}", (x * 1e6).round() / 1e6);
    let cmds: Vec<String> = objects
        .iter()
        .filter(|o| app.s.world_matrix(o).determinant().abs() > 1e-12)
        .map(|o| format!("xform -ws -piv {} {} {} {};", f(p.x), f(p.y), f(p.z), app.s.name_of(o)))
        .collect();
    cmds.iter().map(|c| format!("{c}\n")).collect()
}

/// Shift+drag: the axis whose screen direction best matches the drag (JS `middleDrag` auto).
fn auto_axis(tool: Tool, pivot: DVec3, rot: DQuat, cv: &CamView, rect: Rect, origin: Pos2, cursor: Pos2) -> GizmoMode {
    let (dx, dy) = (cursor.x - origin.x, cursor.y - origin.y);
    let mut best = axis_handle(tool, 0);
    let mut bd = -1.0f32;
    if let Some(a) = cv.project(pivot, rect) {
        for (i, axis) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
            let Some(b) = cv.project(pivot + rot * axis, rect) else { continue };
            let (sx, sy) = (b.x - a.x, b.y - a.y);
            let l = (sx * sx + sy * sy).sqrt();
            if l < 1e-6 {
                continue;
            }
            let d = ((sx * dx + sy * dy) / l).abs();
            if d > bd {
                bd = d;
                best = axis_handle(tool, i);
            }
        }
    }
    best
}

/// Edit Pivot draws rotation rings around the move handles. Give only the rings the current
/// Rotate tool's 1 px width and keep them visible while one is dragged; the translation shafts
/// keep their Move styling.
fn pivot_ring_visuals(mut visuals: GizmoVisuals) -> GizmoVisuals {
    visuals.ring_width = Some(1.0);
    visuals.draw_all_when_active = true;
    // Move handles keep their full radius; the rings use Maya's small Edit Pivot radius.
    visuals.ring_scale = PIVOT_RING_SCALE;
    // The translation arrows start outside the small orientation sphere, so they do not appear
    // to pass through it, like Maya's Edit Pivot manipulator.
    visuals.arrow_start_px = Some(visuals.gizmo_size * PIVOT_RING_SCALE + 2.0);
    // Put the plane centres on the corners of a square inscribed in the axis-length circle:
    // per-axis offset = axis length / sqrt(2), clear of the small rotation sphere.
    let axis_len = visuals.gizmo_size - visuals.stroke_width * 2.0;
    visuals.plane_offset_px = Some(axis_len * std::f32::consts::FRAC_1_SQRT_2);
    visuals
}

/// Snapping settings for the manipulator. Rotation handles use the rotate step, never the Move
/// grid step: passing `snapping = true` with a zero `snap_angle` makes transform-gizmo divide by
/// zero while drawing the rotation ticks.
fn gizmo_snap(mode_tool: Tool, rotating: bool, trans_step: Option<f64>, rot_step: Option<f64>, scl_step: Option<f64>) -> (bool, f32, f32, f32) {
    if rotating {
        (rot_step.is_some(), 0.0, (rot_step.unwrap_or(15.0) as f32).to_radians(), 0.0)
    } else {
        match mode_tool {
            Tool::Move => (trans_step.is_some(), trans_step.unwrap_or(1.0) as f32, (15.0f32).to_radians(), 0.0),
            Tool::Rotate => (rot_step.is_some(), 0.0, (rot_step.unwrap_or(15.0) as f32).to_radians(), 0.0),
            _ => (scl_step.is_some(), 0.0, 0.0, scl_step.unwrap_or(1.0) as f32),
        }
    }
}

fn paint_gizmo(painter: &egui::Painter, draw: GizmoDrawData) {
    painter.add(egui::Mesh {
        indices: draw.indices,
        vertices: draw.vertices.into_iter().zip(draw.colors).map(|(p, [r, gg, b, a])| egui::epaint::Vertex { pos: p.into(), uv: Pos2::ZERO, color: egui::Rgba::from_rgba_premultiplied(r, gg, b, a).into() }).collect(),
        ..Default::default()
    });
}

/// Orientation from the rotation channels, ignoring negative scale signs.
fn rotation_without_scale(app: &IncaApp, id: &str) -> DQuat {
    let Some(n) = app.s.node(id) else { return DQuat::IDENTITY };
    let ra = quat_from_euler_deg(n.xf.ra, "xyz");
    let local = n.xf.jo_quat() * ra * quat_from_euler_deg(n.xf.r, &n.xf.ro) * ra.inverse();
    finite_quat(app.s.parent_world(id).to_scale_rotation_translation().1 * local)
}

/// A zero-scale matrix has no usable rotation; normalizing it would give NaNs and panic egui.
fn finite_quat(q: DQuat) -> DQuat {
    if q.to_array().iter().all(|v| v.is_finite()) { q } else { DQuat::IDENTITY }
}

/// The trailing Extrude node currently shown by the manipulator, with the extruded cap's centre
/// (after this node's own transform, so the manipulator follows the cap) and normal.
struct ExtrudeTarget {
    center: DVec3,
    normal: DVec3,
    mesh_normal: DVec3,
}

/// The mesh is the current object-level selection target (component target or lead object).
fn manip_object_selected(app: &IncaApp, mesh: &str) -> bool {
    app.s.hilite().iter().any(|m| m == mesh) || app.s.lead().is_some_and(|m| m == mesh)
}

/// The Extrude node whose manipulator is visible right now. Extrude is component-only:
/// Show Manipulator must be the tool, component mode must be on, and the node's mesh must be
/// the current selection target. The armed node itself survives object-level selections, so
/// clicking back on the object can restore the gizmo without T.
fn extrude_node(app: &IncaApp) -> Option<(String, usize)> {
    if !app.show_manips_tool {
        return None;
    }
    // Automatic component shows are component-only; an explicit Channel Box/T recall works in
    // Object mode too.
    if !app.extrude_forced && !app.s.comp_editing() {
        return None;
    }
    let (mesh, idx) = app.extrude_manip.clone()?;
    manip_object_selected(app, &mesh).then_some((mesh, idx))
}

fn extrude_target(app: &IncaApp) -> Option<ExtrudeTarget> {
    let (mesh, idx) = extrude_node(app)?;
    // Only the trailing Extrude can be edited; an older one in the stack has no manipulator.
    if idx + 1 != app.s.node(&mesh)?.mesh()?.history.len() {
        return None;
    }
    let h = app.s.history_node(&mesh, idx)?;
    if h.ty != "polyExtrudeFace" {
        return None;
    }
    let faces: Vec<usize> = h.params.get("faces")?.as_array()?.iter().filter_map(|v| v.as_u64().map(|x| x as usize)).collect();
    // Read the cap from this node's output, not its input: the manipulator has to sit on the
    // extruded polygon, wherever the previous drag/values left it.
    let base = app.s.history_out(&mesh, idx).or_else(|| app.s.history_output(&mesh, idx + 1)).or_else(|| app.s.node(&mesh).and_then(|n| n.mesh()).map(|m| (*m.mesh).clone()))?;
    let mut center = DVec3::ZERO;
    let mut normal = DVec3::ZERO;
    for &f in &faces {
        if f < base.f.len() {
            center += base.face_center(f);
            normal += base.face_normal(f);
        }
    }
    if faces.is_empty() || normal.length_squared() < 1e-12 {
        let b = base.bbox();
        center = b.center();
        normal = DVec3::Y;
    } else {
        center /= faces.len() as f64;
        normal = normal.normalize_or_zero();
    }
    let wm = app.s.world_matrix(&mesh);
    Some(ExtrudeTarget {
        center: wm.transform_point3(center),
        normal: wm.transform_vector3(normal).normalize_or_zero(),
        mesh_normal: normal.normalize_or_zero(),
    })
}

/// Split an Extrude manipulator drag (a mesh-space delta) into Local Translate Z along the face
/// normal and the in-plane translate vector, so the cap follows the handle on any face side.
fn extrude_drag_offsets(t0: DVec3, ltz0: f64, normal: DVec3, local: DVec3) -> (DVec3, f64) {
    let along = local.dot(normal);
    (t0 + local - normal * along, ltz0 + along)
}

/// Local manipulator frame with Z along the extrude normal.
fn face_quat(normal: DVec3) -> DQuat {
    let z = normal.normalize_or_zero();
    if z.length_squared() < 1e-12 {
        return DQuat::IDENTITY;
    }
    let up = if z.dot(DVec3::Y).abs() < 0.99 { DVec3::Y } else { DVec3::Z };
    let x = z.cross(up).normalize_or_zero();
    let y = z.cross(x).normalize_or_zero();
    DQuat::from_mat3(&glam::DMat3::from_cols(x, y, z))
}

fn gizmo(app: &mut IncaApp, ui: &mut egui::Ui, idx: usize, resp: &egui::Response, cv: &CamView, painter: &egui::Painter, interact: bool) -> bool {
    app.vp_state.gizmo_solo[idx] = None;
    if !app.vps[idx].show_manips {
        return false;
    }
    // JS `manipActiveOnly`: other panes keep drawing the scene but hide their manipulators
    if app.prefs.manip_active_only && app.active_vp != idx {
        return false;
    }
    let chan = channel_modes(app);
    let channel_manip = chan.is_some();
    let history_channel_armed = channel_manip_is_history(app);
    // Selecting a history node's channel takes over from its Show Manipulator gizmo until T.
    // An object-transform channel manip takes over the same way (and is drawn at the object).
    let extrude_active = extrude_target(app).is_some() && !history_channel_armed && !channel_manip;
    let slice_pose = crate::mesh_tools::slice_manip_pose(app).filter(|_| !history_channel_armed && !channel_manip);
    let slice_active = slice_pose.is_some();
    let show_manip_active = extrude_active || slice_active;
    // Show Manipulator tool: no transform gizmo for the current selection at all, except an
    // explicitly armed object-transform channel manipulator.
    if app.show_manips_tool && !show_manip_active && !channel_manip {
        return false;
    }
    if !app.tool.is_manip() && chan.is_none() && !show_manip_active {
        return false;
    }
    if let Some(d) = &app.vp_state.drag {
        if d.vp != idx {
            return false;
        }
    }
    // target frame: pivot + orientation
    let comp_editing = app.s.comp_editing();
    let comp_targets: Vec<(String, Vec<u32>)> = if comp_editing { app.s.hilite().into_iter().map(|id| { let v = app.s.comp_verts(&id); (id, v) }).filter(|(_, v)| !v.is_empty()).collect() } else { vec![] };
    let objects: Vec<String> = if comp_editing { vec![] } else { app.s.sel.iter().filter(|i| app.s.node(i).is_some_and(|n| !n.startup())).cloned().collect() };
    if comp_targets.is_empty() && objects.is_empty() && app.vp_state.drag.is_none() && !show_manip_active {
        return false;
    }
    let pivot_mode = app.pivot_mode;
    let tool = if show_manip_active { Tool::Move } else { chan.map(|c| c.0).unwrap_or(app.tool) };
    // a custom pivot orientation (Edit Pivot) orients the pivot manipulator and the Move and
    // Rotate tools, as Maya's Custom axis orientation does; Scale keeps the object's axes
    let custom_ori = if !show_manip_active && chan.is_none() && (pivot_mode || matches!(tool, Tool::Move | Tool::Rotate)) { custom_pivot_orientation(app) } else { None };
    let (pivot, rot) = if let Some(d) = &app.vp_state.drag {
        (DVec3::from(d.cur.translation), DQuat::from(d.cur.rotation))
    } else if !comp_targets.is_empty() {
        let mut c = DVec3::ZERO;
        let mut n = 0;
        // the JS `placeProxy`: component rotate/scale (and object-space translate) use the
        // last hilited object's world quaternion for the manipulator axes
        let comp_local = tool != Tool::Move || !app.space_world(Tool::Move);
        let mut rot = DQuat::IDENTITY;
        for (id, vs) in &comp_targets {
            let wm = app.s.world_matrix(id);
            let Some(node) = app.s.node(id) else { continue };
            for v in vs {
                let p = match node.curve() {
                    Some(cu) => cu.cvs.get(*v as usize).copied(),
                    None => node.mesh().and_then(|m| m.mesh.v.get(*v as usize).copied()),
                };
                if let Some(p) = p {
                    c += wm.transform_point3(p);
                    n += 1;
                }
            }
            if comp_local {
                rot = finite_quat(wm.to_scale_rotation_translation().1);
            }
        }
        let mut pos = c / n.max(1) as f64;
        if let Some(cp) = app.s.comp_pivot {
            pos = cp.pos;
            if let Some(q) = cp.ori {
                rot = q;
            }
        }
        (pos, rot)
    } else if let Some(lead) = objects.last() {
        let rot = if let Some(q) = custom_ori {
            q
        } else if tool == Tool::Scale {
            rotation_without_scale(app, lead)
        } else if app.space_world(tool) {
            DQuat::IDENTITY
        } else if app.s.node(lead).is_some_and(|n| n.xf.ra != [0.0; 3]) {
            // a rotate axis (e.g. a baked pivot orientation) turns the object's axes
            app.s.axis_frame(lead)
        } else {
            finite_quat(app.s.world_matrix(lead).to_scale_rotation_translation().1)
        };
        (app.s.world_pivot(lead), rot)
    } else {
        // The Extrude manipulator can be live with no object selection (for example after a
        // viewport click); the face frame below supplies its real pivot.
        (DVec3::ZERO, DQuat::IDENTITY)
    };
    // History Show Manipulators sit on their editable point: the extruded cap centre with
    // local Z along its normal, or the slice plane centre and orientation.
    let history_axes = if extrude_active {
        extrude_target(app).map(|t| (t.center, face_quat(t.normal)))
    } else if slice_active {
        slice_pose
    } else {
        None
    };
    // Mid-drag, pivot/rot already come from the drag's current transform. Re-seeding them from
    // the node every frame discards transform-gizmo's incremental delta (the drag sticks).
    let (pivot, rot) = if app.vp_state.drag.is_some() { (pivot, rot) } else { history_axes.unwrap_or((pivot, rot)) };
    let mut modes = if show_manip_active {
        // Maya Show Manipulator style (Extrude / Slice Along Plane): move arrows + plane
        // handles, scale cubes on the same axes, and the cyan view-rotation ring.
        GizmoMode::all_translate() | GizmoMode::all_scale() | GizmoMode::RotateView
    } else {
        match tool {
            _ if pivot_mode && app.pivot_edit.show_orientation_handle => GizmoMode::all_translate() | GizmoMode::RotateX | GizmoMode::RotateY | GizmoMode::RotateZ,
            _ if pivot_mode => GizmoMode::all_translate(),
            _ if chan.is_some() => chan.unwrap().1,
            Tool::Move => GizmoMode::all_translate(),
            Tool::Rotate => {
                // Maya's free rotate: dragging the grey area inside the rings is a trackball.
                let mut m = GizmoMode::all_rotate();
                m.insert(GizmoMode::Arcball);
                m
            }
            _ => GizmoMode::all_scale(),
        }
    };
    // JS `manipPlaneHandles`: Edit Pivot keeps the plane handles; their normal offset is still
    // outside the small pivot rotation sphere.
    if !app.prefs.manip_plane_handles {
        for m in [GizmoMode::TranslateXY, GizmoMode::TranslateXZ, GizmoMode::TranslateYZ, GizmoMode::ScaleXY, GizmoMode::ScaleXZ, GizmoMode::ScaleYZ] {
            modes.remove(m);
        }
    }
    // the active handle must be one of the shown handles (JS remembers one per mode)
    let mode_tool = if pivot_mode { Tool::Move } else { tool };
    let mi = mode_index(mode_tool);
    let gizmo_size = MANIP_SIZE * app.manip_size * tool_gizmo_scale(mode_tool);
    let default_handle = match mode_tool {
        Tool::Rotate => GizmoMode::RotateView,
        Tool::Scale => GizmoMode::ScaleUniform,
        _ => GizmoMode::TranslateView,
    };
    let mut active = app.vp_state.active_handles[mi].filter(|m| modes.contains(*m)).or_else(|| modes.contains(default_handle).then_some(default_handle)).or_else(|| modes.iter().next());
    let ppp = ui.ctx().pixels_per_point();
    let custom_axes = custom_ori.is_some() || app.s.comp_pivot.is_some_and(|c| c.ori.is_some());
    let space_world = app.space_world(tool) && history_axes.is_none() && !custom_axes;
    let pointer = ui.input(|i| i.pointer.clone());
    let mods = ui.input(|i| i.modifiers);
    let ctrl = mods.ctrl || mods.command;
    let hover_pos = pointer.hover_pos().unwrap_or_default();
    // Picking uses the pointer at the centre of the transform cursor's square; the enlarged
    // gizmo pick radius makes the whole square the hit area.
    let cursor = hover_pos;
    // Maya's Hide Manipulator preference hides the idle manipulator so clicks pass through
    // to component/object selection. Do not abort a drag that is already underway.
    if manipulator_hidden(&app.prefs, ctrl, mods.shift, app.vp_state.drag.is_some()) {
        return false;
    }
    let lmb_pressed = interact && resp.hovered() && pointer.button_pressed(egui::PointerButton::Primary);
    let mmb_pressed = interact && resp.hovered() && pointer.button_pressed(egui::PointerButton::Middle) && !mods.alt;
    let locked_pressed = interact && app.lock_selection && lmb_pressed;
    // A new press during an old drag (for example LMB right after an MMB drag) must finish the
    // old drag and drop the gizmo's internal active subgizmo. Otherwise the new press keeps
    // driving the previous handle and the manipulator looks stuck.
    if (lmb_pressed && (app.vp_state.drag.is_some() || app.vp_state.mmb.is_some())) || (mmb_pressed && app.vp_state.drag.is_some()) {
        if let Some(d) = app.vp_state.drag.take() {
            finish_drag(app, d);
        }
        app.vp_state.mmb = None;
        app.vp_state.force_handle = None;
        app.vp_state.auto_drag = None;
        app.vp_state.press_handle = None;
        app.vp_state.gizmos[idx] = Gizmo::default();
    }
    // a forced / MMB drag ends with its button
    if app.vp_state.force_handle.is_some_and(|(v, _, b)| v == idx && !pointer.button_down(b)) {
        app.vp_state.force_handle = None;
    }
    if app.vp_state.mmb == Some(idx) && !pointer.button_down(egui::PointerButton::Middle) {
        app.vp_state.mmb = None;
    }
    // The pressed-handle look is only for the press that owns the button now. A stale handle
    // made any later LMB press (Alt+LMB navigation included) draw the scale press state.
    if app.vp_state.press_handle.is_some() && !pointer.button_down(egui::PointerButton::Primary) {
        app.vp_state.press_handle = None;
    }
    let g = &mut app.vp_state.gizmos[idx];
    let mut visuals = manip_visuals(mode_tool, app.manip_size);
    if show_manip_active {
        // The combined Show Manipulator's outer ring is the same cyan view-rotation ring as Rotate.
        visuals.s_color = VIEW_ROTATE_CYAN;
        visuals.ring_width = Some(1.0);
    }
    if pivot_mode {
        visuals = pivot_ring_visuals(visuals);
    }
    // The interaction gizmo (drawn while rotating) keeps the strong yellow; the drawing gizmo
    // below overrides this to pale yellow so hover and selected stay distinct.
    visuals.highlight_color = Some(MANIP_SELECTED);
    // JS `dragStep`: grid snap (X) snaps translation to the grid spacing; discrete move / rotate /
    // scale each have their own step; holding J is a 15 degree rotate snap
    let key_x = mode_tool == Tool::Move && ui.input(|i| i.key_down(egui::Key::X));
    let key_j = (mode_tool == Tool::Rotate || pivot_mode) && ui.input(|i| i.key_down(egui::Key::J));
    let trans_step = if app.snap_grid || key_x {
        Some(app.prefs.grid_spacing)
    } else if app.vp_state.discrete[0] {
        Some(app.vp_state.snap_step)
    } else {
        None
    };
    let rot_step = if key_j {
        Some(15.0)
    } else if app.vp_state.discrete[1] {
        Some(app.vp_state.snap_angle)
    } else {
        None
    };
    let scl_step = app.vp_state.discrete[2].then_some(app.vp_state.snap_scale);
    let mut base = GizmoConfig {
        view_matrix: cv.view.into(),
        projection_matrix: cv.proj.into(),
        viewport: resp.rect,
        modes,
        orientation: if space_world && tool != Tool::Scale && !app.s.comp_editing() { GizmoOrientation::Global } else { GizmoOrientation::Local },
        // MMB: drag the active handle from anywhere in the view; Ctrl+LMB / auto-axis force a handle
        mode_override: app.vp_state.force_handle.filter(|f| f.0 == idx).map(|f| f.1).or(if app.vp_state.mmb == Some(idx) { active } else { None }),
        // Chosen below from the handle being picked/dragged; the initial values only need to be
        // safe for handle_at and the first update.
        snapping: false,
        snap_distance: 1.0,
        snap_angle: (15.0f32).to_radians(),
        snap_scale: 1.0,
        visuals,
        pixels_per_point: ppp,
        ..Default::default()
    };
    let tf = Transform::from_scale_rotation_translation(DVec3::ONE, rot, pivot);
    let hover = if lmb_pressed || mmb_pressed {
        handle_at(&base, cursor, &tf)
    } else {
        None
    };
    let snap_handle = app.vp_state.drag.as_ref().and_then(|d| d.handle)
        .or(app.vp_state.force_handle.filter(|f| f.0 == idx).map(|f| f.1))
        .or(app.vp_state.press_handle)
        .or(hover)
        .or(active);
    let rotating = snap_handle.is_some_and(|m| matches!(m, GizmoMode::RotateX | GizmoMode::RotateY | GizmoMode::RotateZ | GizmoMode::RotateView));
    let (snapping, snap_distance, snap_angle, snap_scale) = gizmo_snap(mode_tool, rotating, trans_step, rot_step, scl_step);
    base.snapping = snapping;
    base.snap_distance = snap_distance;
    base.snap_angle = snap_angle;
    base.snap_scale = snap_scale;
    g.update_config(base);
    // A click / MMB press on a handle makes it the active one. Ctrl turns move/scale axes into
    // their drag plane and starts that drag at once; Shift on the centre (or Shift+MMB away from
    // a handle) picks the axis closest to the drag after 6 px, as the JS `middleDrag` does.
    let mut consume_primary = false;
    let mut start_mmb = false;
    let mut start_auto = false;
    let mut start_force: Option<GizmoMode> = None;
    let mut axis_lock: Option<usize> = None;
    let mut press = None;
    let mut mmb_press = None;
    if let Some(h) = hover {
        let center = is_center_handle(h);
        let mut set_active = Some(h);
        let mut drive = h;
        if mmb_pressed {
            if ctrl && mode_tool != Tool::Rotate {
                drive = plane_of(h);
                set_active = Some(drive);
                if mode_tool == Tool::Scale {
                    axis_lock = scale_axis_index(h);
                }
            }
            start_mmb = true;
            press = Some(drive);
        } else if lmb_pressed {
            if ctrl && !mods.shift && mode_tool != Tool::Rotate {
                drive = plane_of(h);
                set_active = Some(drive);
                start_force = Some(drive);
                press = Some(drive);
                consume_primary = true;
                if mode_tool == Tool::Scale {
                    axis_lock = scale_axis_index(h);
                }
            } else if mods.shift && !ctrl && mode_tool != Tool::Rotate && center {
                // JS remembers the centre ('XYZ') until the drag picks an axis
                set_active = Some(h);
                start_auto = true;
                consume_primary = true;
            } else {
                press = Some(h);
            }
        }
        app.vp_state.active_handles[mi] = set_active;
    } else if mmb_pressed {
        // MMB away from a handle: Shift picks an axis from the drag, otherwise the remembered one
        if mods.shift && mode_tool != Tool::Rotate {
            start_auto = true;
        } else {
            start_mmb = true;
        }
    } else if locked_pressed {
        // Lock Current Selection: LMB drags the active handle from anywhere, like MMB normally.
        start_force = active;
        press = active;
    }
    if let Some(h) = start_force {
        app.vp_state.force_handle = Some((idx, h, egui::PointerButton::Primary));
    }
    if start_mmb {
        app.vp_state.mmb = Some(idx);
        mmb_press = Some(cursor);
    }
    if lmb_pressed {
        app.vp_state.press_handle = press;
    }
    if start_auto {
        app.vp_state.auto_drag = Some(AutoDrag {
            vp: idx,
            button: if mmb_pressed { egui::PointerButton::Middle } else { egui::PointerButton::Primary },
            origin: pointer.press_origin().unwrap_or(cursor),
            tool: mode_tool,
            pivot,
            rot,
        });
    }
    // resolve a pending auto-axis drag; consume the press until it has a direction
    let mut auto_started = false;
    let mut auto_pending = false;
    let mut auto_cursor = cursor;
    let mut auto_origin = None;
    if let Some(a) = app.vp_state.auto_drag.filter(|a| a.vp == idx) {
        if !pointer.button_down(a.button) {
            app.vp_state.auto_drag = None;
            auto_pending = true; // swallow the click release too
        } else if (cursor - a.origin).length() >= 6.0 {
            let h = auto_axis(a.tool, a.pivot, a.rot, cv, app.vps[idx].rect, a.origin, cursor);
            app.vp_state.active_handles[mode_index(a.tool)] = Some(h);
            app.vp_state.press_handle = Some(h);
            if a.button == egui::PointerButton::Middle {
                app.vp_state.mmb = Some(idx);
            } else {
                app.vp_state.force_handle = Some((idx, h, egui::PointerButton::Primary));
            }
            app.vp_state.auto_drag = None;
            auto_started = true;
            auto_origin = Some(a.origin);
            // start the drag at the press point, so the first threshold movement is not lost
            auto_cursor = a.origin;
        } else {
            auto_pending = true;
        }
    }
    active = app.vp_state.active_handles[mi].filter(|m| modes.contains(*m)).or_else(|| modes.contains(default_handle).then_some(default_handle)).or_else(|| modes.iter().next());
    let override_mode = app.vp_state.force_handle.filter(|f| f.0 == idx).map(|f| f.1).or(if app.vp_state.mmb == Some(idx) { active } else { None });
    if override_mode != g.config().mode_override {
        base.mode_override = override_mode;
        g.update_config(base);
    }
    let drag_handle = app.vp_state.force_handle.filter(|f| f.0 == idx).map(|f| f.1).or(if app.vp_state.mmb == Some(idx) { active } else { app.vp_state.press_handle });
    let interaction = GizmoInteraction {
        cursor_pos: if auto_started { (auto_cursor.x, auto_cursor.y) } else { (cursor.x, cursor.y) },
        hovered: interact && !auto_pending && (resp.hovered() || app.vp_state.drag.is_some() || app.vp_state.mmb == Some(idx) || app.vp_state.force_handle.is_some_and(|f| f.0 == idx)),
        drag_started: interact && !auto_pending && (lmb_pressed || (app.vp_state.mmb == Some(idx) && pointer.button_pressed(egui::PointerButton::Middle)) || auto_started),
        dragging: interact && !auto_pending && (pointer.button_down(egui::PointerButton::Primary) || app.vp_state.mmb == Some(idx)),
    };
    let focused_before = g.is_focused();
    let mut result = g.update(interaction, &[tf]);
    if auto_started {
        // apply the movement already dragged past the 6 px threshold in this same frame
        result = g.update(GizmoInteraction { cursor_pos: (cursor.x, cursor.y), ..interaction }, &[tf]);
    }
    // The interaction gizmo can have its internal transform moved by the raw result (the
    // off-handle axis pick starts with a jump), which would make its handles follow the cursor.
    // Draw from a separate gizmo fed the object's real transform instead.
    let js_drag = auto_origin.or(mmb_press);
    let forced = !auto_started && (js_drag.is_some() || app.vp_state.force_handle.is_some_and(|f| f.0 == idx));
    let rebase = if app.vp_state.drag.is_none() && forced && drag_handle.is_some_and(|m| m.is_translate()) {
        result.as_ref().and_then(|(_, t)| t.first()).map(|n| DVec3::from(n.translation) - DVec3::from(tf.translation))
    } else {
        None
    };
    let mut draw_tf = result.as_ref().and_then(|(_, t)| t.first()).copied().unwrap_or(tf);
    if let Some(bias) = rebase {
        draw_tf.translation = (DVec3::from(draw_tf.translation) - bias).into();
    }
    // MMB / Shift+MMB drags show only the active handle, as the JS version did.
    let solo = app.vp_state.drag.as_ref().filter(|d| d.vp == idx && d.js_drag.is_some()).and_then(|d| d.handle).or_else(|| {
        if js_drag.is_some() && interaction.drag_started {
            drag_handle
        } else {
            None
        }
    });
    app.vp_state.gizmo_solo[idx] = solo;
    // Maya's Move tool collapses to the clicked axis while the LMB is held; the centre square
    // (or Edit Pivot's sphere) is drawn separately and stays.
    let lmb_axis = app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| move_axis_solo(d.tool, d.handle, d.js_drag.is_some(), d.extrude.is_some() || d.slice.is_some()));
    let lmb_plane = app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| move_plane_solo(d.tool, d.handle, d.js_drag.is_some(), d.extrude.is_some() || d.slice.is_some()));
    let plane_drag = app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.handle).is_some_and(|h| matches!(h, GizmoMode::TranslateXY | GizmoMode::TranslateXZ | GizmoMode::TranslateYZ));
    // Handle under the cursor for the idle hover tint. During a press/drag the pressed-state
    // drawing takes over instead.
    let hover_handle = if interact && resp.hovered() && app.vp_state.drag.is_none() && !interaction.dragging {
        handle_at(g.config(), cursor, &tf)
    } else {
        None
    };
    // Edit Pivot, as in Maya: the vertex / edge / face of a selected mesh under the cursor is
    // highlighted in red, and clicking it snaps the pivot there (to a vertex, an edge's midpoint
    // or a face's centre) instead of changing the selection
    // Tab and Lock Selection keep their usual meaning.
    let selection_edit = ui.input(|i| i.key_down(egui::Key::Tab)) || app.lock_selection;
    let snaps = app.pivot_edit.snap_position || app.pivot_edit.snap_orientation;
    let snap_objects: Vec<String> = if app.s.comp_editing() { app.s.hilite() } else { objects.clone() };
    if pivot_mode && snaps && interact && resp.hovered() && hover_handle.is_none() && app.vp_state.drag.is_none() && !interaction.dragging {
        let clicked = resp.clicked_by(egui::PointerButton::Primary);
        let key = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (idx, hover_pos.x.to_bits(), hover_pos.y.to_bits(), app.s.rev, &app.s.sel).hash(&mut h);
            for x in cv.view_proj().to_cols_array() {
                x.to_bits().hash(&mut h);
            }
            h.finish()
        };
        // the component picks are costly on dense meshes: reuse the last one while nothing
        // changed, and while the cursor moves re-pick at most every 30 ms
        let target = match &app.vp_state.pivot_snap {
            Some((k, _, t)) if *k == key => t.clone(),
            Some((_, at, t)) if !clicked && at.elapsed() < std::time::Duration::from_millis(30) => {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
                t.clone()
            }
            _ => {
                // Like component/object selection, the pivot snap uses the actual pointer, not
                // the transform cursor's square offset (which only drives gizmo handles).
                let t = pivot_snap_target(&app.s, &app.vps[idx], &mut app.mesh_cache, cv, hover_pos, &snap_objects);
                app.vp_state.pivot_snap = Some((key, std::time::Instant::now(), t.clone()));
                t
            }
        };
        if let Some(target) = target {
            draw_pivot_snap_target(painter, cv, app.vps[idx].rect, &target);
            if clicked && !selection_edit {
                use crate::icons::PivotCursor as C;
                let mode = pivot_cursor_mode(&mods, app.vp_state.active_handles[mi]);
                let frame = custom_pivot_orientation(app).or_else(|| app.s.comp_pivot.and_then(|c| c.ori)).unwrap_or(DQuat::IDENTITY);
                // In component mode the pivot is tool state, not an object channel: snapping
                // only moves the component pivot, never the mesh or the object's pivot.
                if app.s.comp_editing() {
                    let before = app.s.comp_pivot;
                    let axes: Vec<usize> = match mode {
                        C::PosX => vec![0],
                        C::PosY => vec![1],
                        C::PosZ => vec![2],
                        C::PosXY => vec![0, 1],
                        C::PosYZ => vec![1, 2],
                        C::PosXZ => vec![0, 2],
                        _ => vec![0, 1, 2],
                    };
                    let mut cp = before.unwrap_or(CompPivot { pos: pivot, ori: None });
                    if matches!(mode, C::Align | C::Pos | C::PosX | C::PosY | C::PosZ | C::PosXY | C::PosYZ | C::PosXZ) && app.pivot_edit.snap_position {
                        cp.pos = constrained_point(pivot, target.point, frame, &axes);
                    }
                    let dir = target.point - pivot;
                    let ori = match mode {
                        C::Align | C::Orient => Some(target.frame),
                        C::AimX => aim_frame(frame, 0, dir),
                        C::AimY => aim_frame(frame, 1, dir),
                        C::AimZ => aim_frame(frame, 2, dir),
                        _ => None,
                    };
                    if let Some(q2) = ori.filter(|_| app.pivot_edit.snap_orientation) {
                        cp.ori = Some(q2);
                    }
                    if before != Some(cp) {
                        app.s.checkpoint("pivot");
                        app.s.comp_pivot = Some(cp);
                        app.s.comp_pivot_sel = Some(app.component_sel_key());
                    }
                    app.vp_state.pivot_snap = None;
                    ui.ctx().request_repaint();
                    return true;
                }
                // position and a baked orientation go in as one undo step (the bake keeps the
                // object's world matrix, so it does not depend on where the pivot is)
                let mut mel = if matches!(mode, C::Align | C::Pos | C::PosX | C::PosY | C::PosZ | C::PosXY | C::PosYZ | C::PosXZ) && app.pivot_edit.snap_position {
                    // Maya's pos x / pos xy: the pivot only slides along the selected handle's axes
                    let axes: Vec<usize> = match mode {
                        C::PosX => vec![0],
                        C::PosY => vec![1],
                        C::PosZ => vec![2],
                        C::PosXY => vec![0, 1],
                        C::PosYZ => vec![1, 2],
                        C::PosXZ => vec![0, 2],
                        _ => vec![0, 1, 2],
                    };
                    snap_pivots_mel(app, &objects, constrained_point(pivot, target.point, frame, &axes))
                } else {
                    String::new()
                };
                let (mut skipped, mut q) = (vec![], None);
                let dir = target.point - pivot;
                let ori = match mode {
                    C::Align | C::Orient => Some(target.frame),
                    C::AimX => aim_frame(frame, 0, dir),
                    C::AimY => aim_frame(frame, 1, dir),
                    C::AimZ => aim_frame(frame, 2, dir),
                    _ => None,
                };
                if let Some(q2) = ori.filter(|_| app.pivot_edit.snap_orientation) {
                    q = Some(q2);
                    if app.pivot_edit.bake_orientation {
                        let (bake, s) = bake_pivot_mel(app, q2);
                        mel += &bake;
                        skipped = s;
                    }
                }
                run_pivot_edit(app, &mel, &skipped, q);
                app.vp_state.pivot_snap = None;
                ui.ctx().request_repaint();
                return true;
            }
        }
    }
    // The Show Manipulator (Extrude / Slice Along Plane) does not carry over a remembered Move
    // handle highlight from the transform tools; only a handle being dragged is highlighted.
    let remembered_active = if show_manip_active { None } else { app.vp_state.active_handles[mi] };
    let active_draw = app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.handle).or_else(|| remembered_active.filter(|m| modes.contains(*m)));
    let plane_lock = if mode_tool == Tool::Move { active_draw.and_then(plane_lock_axis) } else { None };
    let snap = app.snap_grid || app.snap_point || app.snap_curve || ui.input(|i| i.key_down(egui::Key::X) || i.key_down(egui::Key::V) || i.key_down(egui::Key::C));
    let move_center = mode_tool == Tool::Move
        && solo.map_or(true, |h| h == GizmoMode::TranslateView)
        && (plane_lock.is_some() || (modes.contains(GizmoMode::TranslateView) && !snap));
    let scale_center = mode_tool == Tool::Scale && solo.map_or(true, |h| h == GizmoMode::ScaleUniform);
    let center_square = move_center || scale_center;
    // With a snap on, Maya replaces the yellow square with a same-size circle.
    let center_circle = mode_tool == Tool::Move
        && snap
        && !center_square
        && solo.map_or(true, |h| h == GizmoMode::TranslateView)
        && modes.contains(GizmoMode::TranslateView);
    let center_color = if scale_center {
        if hover_handle == Some(GizmoMode::ScaleUniform) {
            MANIP_HOVER
        } else {
            scale_center_color(active_draw.or(active))
        }
    } else if hover_handle == Some(GizmoMode::TranslateView) {
        MOVE_CENTER_HOVER
    } else {
        center_square_color(active_draw)
    };
    // The image was rendered before interaction, so during a drag it shows the previous drag
    // result. Draw the manipulator from that same transform instead of the new one.
    let visual_tf = if app.vp_state.drag.is_some() {
        app.vp_state.gizmo_draw_tf[idx].unwrap_or(draw_tf)
    } else {
        draw_tf
    };
    let draw_pivot = DVec3::from(visual_tf.translation);
    let draw_rot = DQuat::from(visual_tf.rotation);
    let scale_drag_mode = if mode_tool == Tool::Scale {
        app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.handle).filter(|m| matches!(m, GizmoMode::ScaleX | GizmoMode::ScaleY | GizmoMode::ScaleZ))
    } else {
        None
    };
    let scale_pressed = if mode_tool == Tool::Scale && scale_drag_mode.is_none() && pointer.button_down(egui::PointerButton::Primary) {
        app.vp_state.press_handle.filter(|m| matches!(m, GizmoMode::ScaleX | GizmoMode::ScaleY | GizmoMode::ScaleZ))
    } else {
        None
    };
    let scale_custom_axis = scale_drag_mode.or(scale_pressed);
    let scale_uniform_drag = if mode_tool == Tool::Scale {
        app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.handle).filter(|m| *m == GizmoMode::ScaleUniform)
    } else {
        None
    };
    // Maya hides the three plane handles as soon as the centre cube is clicked, keeps them hidden
    // through the drag, and shows them again on release. The axis cubes stay visible.
    let scale_uniform_press = if mode_tool == Tool::Scale && pointer.button_down(egui::PointerButton::Primary) {
        app.vp_state.press_handle.filter(|m| *m == GizmoMode::ScaleUniform)
    } else {
        None
    };
    let scale_uniform_active = scale_uniform_drag.or(scale_uniform_press);
    let scale_plane_drag = if mode_tool == Tool::Scale {
        app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.handle).filter(|m| matches!(m, GizmoMode::ScaleXY | GizmoMode::ScaleXZ | GizmoMode::ScaleYZ))
    } else {
        None
    };
    // Ctrl+LMB/MMB on a scale axis runs as the opposite plane; the locked axis keeps the yellow
    // highlight, not the two axes that scale.
    let scale_axis_lock = if mode_tool == Tool::Scale {
        app.vp_state.drag.as_ref().filter(|d| d.vp == idx).and_then(|d| d.axis_lock)
    } else {
        None
    };
    let mut draw_base = base;
    draw_base.mode_override = None;
    draw_base.visuals.highlight_color = Some(MANIP_HOVER);
    if let Some(h) = solo {
        // Keep the full mode set so the arrow geometry (inner radius / length) matches the full
        // gizmo; the override builds and draws only the active subgizmo.
        if mode_tool != Tool::Scale {
            draw_base.mode_override = Some(h);
        }
    }
    if let Some(h) = lmb_axis {
        // Maya's Move axis drag: only the clicked arrow, plus the separately drawn centre
        // square.
        draw_base.mode_override = Some(h);
    }
    if let Some(h) = lmb_plane {
        // Maya's Move plane drag: the plane handle turns yellow; the free/locked axis lines
        // are drawn separately below, without arrowheads.
        draw_base.mode_override = Some(h);
        draw_base.visuals.highlight_color = Some(MANIP_SELECTED);
    }
    if let Some(_h) = scale_custom_axis {
        // Maya shows only the grabbed cube and the centre cube while an axis cube is held.
        for m in [
            GizmoMode::ScaleX,
            GizmoMode::ScaleY,
            GizmoMode::ScaleZ,
            GizmoMode::ScaleXY,
            GizmoMode::ScaleXZ,
            GizmoMode::ScaleYZ,
        ] {
            draw_base.modes.remove(m);
        }
    }
    if scale_uniform_active.is_some() {
        // Maya hides the three plane squares as soon as the centre cube is pressed, and keeps
        // them hidden until release. The axis cubes stay visible.
        for m in [GizmoMode::ScaleXY, GizmoMode::ScaleXZ, GizmoMode::ScaleYZ] {
            draw_base.modes.remove(m);
        }
    }
    if scale_uniform_drag.is_some() {
        // During the uniform drag the custom axis cubes replace the base axis handles.
        for m in [GizmoMode::ScaleX, GizmoMode::ScaleY, GizmoMode::ScaleZ] {
            draw_base.modes.remove(m);
        }
    }
    if let Some(h) = scale_plane_drag {
        if scale_axis_lock.is_some() {
            // Ctrl+axis: the custom cubes cover all three axes, and the plane handle is not the
            // grabbed one in Maya, so hide the base copies to avoid a second, red/yellow handle.
            for m in [
                GizmoMode::ScaleX,
                GizmoMode::ScaleY,
                GizmoMode::ScaleZ,
                GizmoMode::ScaleXY,
                GizmoMode::ScaleXZ,
                GizmoMode::ScaleYZ,
            ] {
                draw_base.modes.remove(m);
            }
        } else {
            for i in previous_state_axes(Some(h)) {
                draw_base.modes.remove([GizmoMode::ScaleX, GizmoMode::ScaleY, GizmoMode::ScaleZ][i]);
            }
            // Only the clicked plane handle stays visible until release.
            for m in [GizmoMode::ScaleXY, GizmoMode::ScaleXZ, GizmoMode::ScaleYZ] {
                if m != h {
                    draw_base.modes.remove(m);
                }
            }
        }
    }
    if center_square || center_circle {
        if solo == Some(GizmoMode::TranslateView) || solo == Some(GizmoMode::ScaleUniform) {
            draw_base.modes = EnumSet::new();
            draw_base.mode_override = None;
        } else {
            draw_base.modes.remove(GizmoMode::TranslateView);
            draw_base.modes.remove(GizmoMode::ScaleUniform);
        }
    }
    // Holding the Edit Pivot centre circle hides the arrow cones and the plane squares; the
    // shafts and Maya's gray previous-state ghost stay.
    let pivot_center_active = pivot_mode && (
        app.vp_state.drag.as_ref().is_some_and(|d| d.vp == idx && d.handle == Some(GizmoMode::TranslateView))
            || (pointer.button_down(egui::PointerButton::Primary) && app.vp_state.press_handle == Some(GizmoMode::TranslateView))
    );
    if pivot_center_active {
        for m in [GizmoMode::TranslateXY, GizmoMode::TranslateXZ, GizmoMode::TranslateYZ] {
            draw_base.modes.remove(m);
        }
        draw_base.visuals.show_cones = false;
    }
    // Move's centre-square state colour must not leak into the Show Manipulator's cyan view ring.
    if mode_tool == Tool::Move && !show_manip_active {
        draw_base.visuals.s_color = center_color;
    }
    let mut draw_gizmo = Gizmo::new(draw_base);
    // While a drag is active, lock the highlights to the dragged handle: no hover tint on the
    // other pivot rings or shafts, even with snapping on.
    draw_gizmo.update(GizmoInteraction {
        cursor_pos: (cursor.x, cursor.y),
        // No hover tint while Alt navigation runs: the handles must look inert as in Maya.
        hovered: app.vp_state.drag.is_none() && (solo.is_some() || (resp.hovered() && !mods.alt && app.vp_state.nav.is_none())),
        drag_started: false,
        dragging: false,
    }, &[visual_tf]);
    let pivot_rotate_drag = pivot_mode && app.vp_state.drag.as_ref().is_some_and(|d| d.vp == idx && d.handle.is_some_and(|m| matches!(m, GizmoMode::RotateX | GizmoMode::RotateY | GizmoMode::RotateZ | GizmoMode::RotateView)));
    let draw = if (mode_tool == Tool::Rotate && app.vp_state.drag.as_ref().is_some_and(|d| d.vp == idx)) || pivot_rotate_drag {
        // The interaction gizmo holds the active swept-arc state; the fresh drawing gizmo would
        // only show the idle rings.
        g.draw()
    } else {
        draw_gizmo.draw()
    };
    if !plane_drag {
        if let Some(d) = app.vp_state.drag.as_ref().filter(|d| d.vp == idx && d.tool == Tool::Move) {
            draw_previous_state(painter, d, cv, app.vps[idx].rect, gizmo_size, app.prefs.manip_prev_size * app.manip_size);
        }
    }
    if let Some(h) = lmb_plane {
        // Under the plane handle: only the three axis lines, without the usual cones.
        let axis_rot = if base.orientation == GizmoOrientation::Global { DQuat::IDENTITY } else { draw_rot };
        draw_plane_drag_axes(painter, h, draw_pivot, axis_rot, cv, app.vps[idx].rect, gizmo_size);
    }
    if mode_tool == Tool::Rotate || pivot_mode {
        // Under the colored rings: the dark circle fills the halves the axis rings hide.
        let ring_size = if pivot_mode { gizmo_size * PIVOT_RING_SCALE } else { gizmo_size };
        draw_rotate_inner_ring(painter, draw_pivot, cv, app.vps[idx].rect, ring_size);
    }
    paint_gizmo(painter, draw);
    // Edit Pivot keeps its orientation sphere - the three small rings - while an axis or plane
    // handle is held; only the translation handles collapse, as in Maya.
    if pivot_mode && (lmb_axis.is_some() || lmb_plane.is_some()) && draw_base.modes.contains(GizmoMode::RotateX) {
        let mut rings = draw_base;
        rings.mode_override = None;
        rings.modes = EnumSet::only(GizmoMode::RotateX);
        rings.modes.insert(GizmoMode::RotateY);
        rings.modes.insert(GizmoMode::RotateZ);
        let mut rings = Gizmo::new(rings);
        rings.update(
            GizmoInteraction { cursor_pos: (cursor.x, cursor.y), hovered: false, drag_started: false, dragging: false },
            &[visual_tf],
        );
        paint_gizmo(painter, rings.draw());
    }
    if mode_tool == Tool::Rotate || pivot_mode {
        if let Some(d) = app.vp_state.drag.as_ref().filter(|d| d.vp == idx) {
            let ring_size = if pivot_mode { gizmo_size * PIVOT_RING_SCALE } else { gizmo_size };
            draw_rotate_pie(painter, d, cv, app.vps[idx].rect, ring_size, app.prefs.manip_prev_size * app.manip_size);
        }
    }
    // Edit Pivot: Maya's small yellow pivot marker inside the Move centre square - a thin ring
    // with a solid circle inscribed in it. Draw it above the axis lines so the N/S ticks are not
    // clipped by the Y axis.
    if pivot_mode {
        if let Some(c) = cv.project(pivot, app.vps[idx].rect) {
            let ring_r = MANIP_SIZE * 0.046 * app.manip_size;
            let center_r = (MANIP_SIZE * 0.052 * app.manip_size * 0.42).max(1.5);
            painter.circle_stroke(c, ring_r, Stroke::new(1.0, MANIP_SELECTED));
            painter.circle_filled(c, center_r, MANIP_SELECTED);
            // Maya's pivot icon has four 2 px screen-space ticks at N/S/E/W.
            let tick = Stroke::new(1.0, MANIP_SELECTED);
            let inner = ring_r + 0.5;
            let outer = inner + 2.0;
            for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                painter.line_segment([c + vec2(dx * inner, dy * inner), c + vec2(dx * outer, dy * outer)], tick);
            }
        }
    }
    if mode_tool == Tool::Scale {
        let drag = app.vp_state.drag.as_ref().filter(|d| d.vp == idx && d.tool == Tool::Scale);
        let factors = drag.map_or([1.0; 3], |d| {
            let s = DVec3::from(d.start.scale);
            let c = DVec3::from(d.cur.scale);
            let f = |c: f64, s: f64| {
                if s.abs() < 1e-9 {
                    1.0
                } else {
                    let f = c / s;
                    if f.abs() < 0.02 { 0.02 * if f < 0.0 { -1.0 } else { 1.0 } } else { f }
                }
            };
            [f(c.x, s.x), f(c.y, s.y), f(c.z, s.z)]
        });
        if let Some(h) = scale_custom_axis {
            let dragged = [
                h == GizmoMode::ScaleX,
                h == GizmoMode::ScaleY,
                h == GizmoMode::ScaleZ,
            ];
            draw_scale_axis_cubes(painter, draw_pivot, draw_rot, cv, app.vps[idx].rect, gizmo_size, app.manip_size, Some(h), dragged, dragged, factors);
        }
        if scale_uniform_drag.is_some() {
            // Uniform scaling moves all three axis cubes in or out together.
            draw_scale_axis_cubes(painter, draw_pivot, draw_rot, cv, app.vps[idx].rect, gizmo_size, app.manip_size, Some(GizmoMode::ScaleUniform), [true; 3], [true; 3], factors);
        }
        if let Some(h) = scale_plane_drag {
            // A plane drag moves the two free axes' cubes like a single-axis drag.
            let mut free = [false; 3];
            for i in previous_state_axes(Some(h)) {
                free[i] = true;
            }
            // Ctrl+axis shows all three cubes but highlights only the locked one.
            let color_handle = Some(scale_color_handle(h, scale_axis_lock));
            let axes = if scale_axis_lock.is_some() { [true; 3] } else { free };
            draw_scale_axis_cubes(painter, draw_pivot, draw_rot, cv, app.vps[idx].rect, gizmo_size, app.manip_size, color_handle, axes, free, factors);
        }
        // Maya draws the previous-state ghost sticks on top of the current cubes.
        if let Some(d) = drag {
            draw_scale_previous(painter, d, cv, app.vps[idx].rect, gizmo_size, app.prefs.manip_prev_size * app.manip_size);
        } else if let Some(h) = scale_pressed {
            draw_scale_old_axes(painter, draw_pivot, draw_rot, cv, app.vps[idx].rect, gizmo_size, app.prefs.manip_prev_size * app.manip_size, &previous_state_axes(Some(h)));
        }
    }
    // Highlight a remembered/active handle by drawing it again above the full gizmo.
    // Using the gizmo's own geometry keeps the selected shape identical to the hovered one.
    // While the cursor is on that handle, draw the overlay in the hover colour instead of
    // suppressing it; the base gizmo's own hover tint can arrive a frame later, which made the
    // selected axis flash back to its red/green/blue colour.
    if solo.is_none() && lmb_plane.is_none() && scale_custom_axis.is_none() && scale_axis_lock.is_none() && !(mode_tool == Tool::Rotate && app.vp_state.drag.as_ref().is_some_and(|d| d.vp == idx)) {
        if let Some(h) = active_draw.filter(|m| !matches!(m, GizmoMode::TranslateView | GizmoMode::ScaleUniform | GizmoMode::Arcball)) {
            let mut hl_base = base;
            hl_base.mode_override = Some(h);
            hl_base.visuals.highlight_color = Some(if hover_handle == Some(h) { MANIP_HOVER } else { MANIP_SELECTED });
            let mut hl_gizmo = Gizmo::new(hl_base);
            hl_gizmo.update(GizmoInteraction { cursor_pos: (cursor.x, cursor.y), hovered: true, drag_started: false, dragging: false }, &[visual_tf]);
            paint_gizmo(painter, hl_gizmo.draw());
        }
    }
    let rect = app.vps[idx].rect;
    if scale_center {
        draw_scale_center_cube(painter, draw_pivot, draw_rot, cv, rect, app.manip_size, center_color);
    } else if center_square {
        draw_center_square(painter, draw_pivot, draw_rot, cv, rect, app.manip_size, plane_lock, center_color);
    } else if center_circle {
        draw_center_circle(painter, draw_pivot, cv, rect, app.manip_size, center_color);
    }
    match result {
        Some((_, new_tfs)) => {
            if app.vp_state.drag.is_none() {
                // The Extrude manipulator takes this drag, as in Maya/JS: its divisions then
                // spread along the moved distance.
                let extrude = extrude_node(app).filter(|_| extrude_active && !pivot_mode).and_then(|(id, i)| {
                    let len = app.s.node(&id).and_then(|n| n.mesh()).map(|m| m.history.len()).unwrap_or(0);
                    let h = app.s.history_node(&id, i).filter(|h| h.ty == "polyExtrudeFace" && i + 1 == len)?;
                    let g = |k: &str, d: f64| h.params.get(k).and_then(|v| v.as_f64()).unwrap_or(d);
                    let target = extrude_target(app)?;
                    let obj_q = finite_quat(app.s.world_matrix(&id).to_scale_rotation_translation().1);
                    Some(ExtrudeDrag {
                        id: id.clone(),
                        idx: i,
                        t0: DVec3::new(g("translateX", 0.0), g("translateY", 0.0), g("translateZ", 0.0)),
                        ltz0: g("localTranslateZ", 0.0),
                        normal: target.mesh_normal,
                        scale0: DVec3::new(g("localScaleX", 1.0), g("localScaleY", 1.0), g("localScaleZ", 1.0)),
                        rot0: [g("localRotateX", 0.0), g("localRotateY", 0.0), g("localRotateZ", 0.0)],
                        frame_mesh: face_quat(target.mesh_normal),
                        obj_q,
                    })
                });
                let slice = if slice_active { crate::mesh_tools::slice_manip_extents(app) } else { None };
                // drag start: snapshot what we move (one undo step per drag)
                let label = if extrude.is_some() {
                    "extrude"
                } else if slice.is_some() {
                    "adjust slice plane"
                } else if pivot_mode {
                    "pivot"
                } else {
                    match app.tool {
                        Tool::Move => "move",
                        Tool::Rotate => "rotate",
                        _ => "scale",
                    }
                };
                // Edit Pivot in component mode edits tool state, which the scene snapshot keeps
                // with the rest of the undo data (`compPivot`).
                let comp_pivot = (pivot_mode && app.s.comp_editing()).then_some(pivot);
                // A drag is one undo step; pivot orientation is scene tool state now, so it is
                // captured by the same snapshot.
                let undo_len = app.s.undo_stack.len();
                app.s.checkpoint(label);
                if comp_pivot.is_some() {
                    app.s.comp_pivot_sel = Some(app.component_sel_key());
                }
                let objs: Vec<(String, DMat4)> = objects.iter().filter(|o| !objects.iter().any(|p| p != *o && app.s.is_ancestor(p, o))).map(|o| (o.clone(), app.s.world_matrix(o))).collect();
                // soft selection widens the moved set with falloff weights; symmetry adds mirror partners
                let mut comps = vec![];
                let (mut weights, mut mirror) = (vec![], vec![]);
                for (id, v) in &comp_targets {
                    let Some(node) = app.s.node(id) else { continue };
                    // the JS applies soft selection to meshes only (`kind === 'mesh'`)
                    let soft_mesh = app.soft.on && node.mesh().is_some();
                    let (mut verts, mut w): (Vec<u32>, Vec<f64>) = if soft_mesh {
                        viewport::soft_weights(&app.s, id, v, app.soft.radius, app.soft.linear).into_iter().unzip()
                    } else {
                        (v.clone(), vec![])
                    };
                    let m = viewport::symmetry_partners(&app.s, id, &mut verts, &mut w, app.symmetry);
                    let geom = if let Shape::Mesh(m) = &node.shape {
                        DragGeom::Mesh(Arc::clone(&m.mesh))
                    } else if let Some(c) = node.curve() {
                        DragGeom::Curve(c.clone())
                    } else {
                        continue;
                    };
                    comps.push((id.clone(), verts, geom));
                    weights.push(w);
                    mirror.push(m);
                }
                let pivots = if comp_pivot.is_some() { None } else { pivot_mode.then(|| objs.iter().map(|(o, _)| app.s.world_pivot(o)).collect()) };
                let (comps, weights, mirror) = if extrude.is_some() || slice.is_some() || comp_pivot.is_some() { (vec![], vec![], vec![]) } else { (comps, weights, mirror) };
                let local_scales: Vec<DVec3> = objs.iter().map(|(o, _)| app.s.node(o).map(|n| DVec3::from(n.xf.s)).unwrap_or(DVec3::ONE)).collect();
                app.vp_state.drag = Some(GizmoDrag { vp: idx, start: tf, cur: tf, objects: objs, local_scales, comps, tool: if extrude.is_some() || slice.is_some() || pivot_mode { Tool::Move } else { app.tool }, pivots, comp_pivot, weights, mirror, extrude, slice, handle: drag_handle, axis_lock, js_drag, press_px: auto_origin.or(mmb_press).unwrap_or(cursor), rebase, undo_len });
            }
            let d = app.vp_state.drag.as_mut().unwrap();
            if let Some(n) = new_tfs.first() {
                d.cur = *n;
                if let Some(bias) = d.rebase.take() {
                    d.cur.translation = (DVec3::from(d.cur.translation) - bias).into();
                }
            }
            // JS `middleDrag` maths for MMB / Shift auto-axis drags: rotate by dx * 0.5 degrees
            // around the active axis and scale by exp(dx * 0.01). Normal LMB handle drags keep
            // TransformControls' tangential / radial behaviour.
            if let (Some(origin), Some(handle)) = (d.js_drag, d.handle) {
                let dx = (cursor.x - origin.x) as f64;
                // JS `dragStep`: holding J is a 15 degree rotation snap, otherwise the mode's
                // discrete step (if enabled)
                let key_j = ui.input(|i| i.key_down(egui::Key::J));
                match handle {
                    GizmoMode::RotateX | GizmoMode::RotateY | GizmoMode::RotateZ | GizmoMode::RotateView => {
                        let snap = if key_j {
                            Some(15.0)
                        } else if app.vp_state.discrete[1] {
                            Some(app.vp_state.snap_angle)
                        } else {
                            None
                        };
                        d.cur.rotation = js_rotate(DQuat::from(d.start.rotation), handle, dx, snap, cv.fwd).into();
                        d.cur.translation = d.start.translation;
                        d.cur.scale = d.start.scale;
                    }
                    GizmoMode::ScaleX | GizmoMode::ScaleY | GizmoMode::ScaleZ | GizmoMode::ScaleXY | GizmoMode::ScaleXZ | GizmoMode::ScaleYZ | GizmoMode::ScaleUniform => {
                        let snap = app.vp_state.discrete[2].then_some(app.vp_state.snap_scale);
                        // Maya drags the scale handle along its 3D axis projection; only the
                        // uniform centre keeps the horizontal drag.
                        let drag = if handle == GizmoMode::ScaleUniform {
                            dx
                        } else {
                            scale_drag_along(handle, d, cv, app.vps[idx].rect, cursor).unwrap_or(dx)
                        };
                        let m = js_scale(handle, drag, snap);
                        d.cur.scale = (m * DVec3::from(d.start.scale)).into();
                        d.cur.rotation = d.start.rotation;
                        d.cur.translation = d.start.translation;
                    }
                    // Free rotate: keep the gizmo's trackball result instead of the dx maths.
                    GizmoMode::Arcball => {}
                    _ => {}
                }
            }
            // hold C (or the status line toggle): the moved pivot snaps to the nearest curve point
            // (a Rust extension; the point and grid snaps below take priority as in the JS)
            if d.handle.is_some_and(|m| m.is_translate()) && (app.snap_curve || ui.input(|i| i.key_down(egui::Key::C))) {
                let moving: HashSet<String> = d.objects.iter().map(|o| o.0.clone()).collect();
                if let Some(w) = snap_curve_point(&app.s, &app.vps[idx], cv, cursor, &moving) {
                    d.cur.translation = w.into();
                }
            }
            // JS `snapDuringDrag`: the point snap runs first and wins over the grid; the centre
            // handle with grid snap slides on the ground grid (persp) or the view plane's grid (ortho)
            if d.handle.is_some_and(|m| m.is_translate()) {
                let point_on = app.snap_point || ui.input(|i| i.key_down(egui::Key::V));
                let comp = app.s.comp_editing();
                let pivot = d.pivots.is_some();
                if point_on {
                    // object mode never snaps to a selected object (moved or not); a pivot may snap
                    // to its own object, and moved components never snap onto themselves
                    let excl: HashSet<String> = if comp || pivot { HashSet::new() } else { app.s.sel.iter().cloned().collect() };
                    let skip: std::collections::HashMap<String, HashSet<u32>> = if comp {
                        d.comps.iter().map(|(id, v, _)| (id.clone(), v.iter().copied().collect())).collect()
                    } else {
                        Default::default()
                    };
                    if let Some(sp) = snap_point_near(&app.s, &app.vps[idx], &app.sel_mask_off, cv, cursor, &excl, &skip, f32::INFINITY) {
                        let st = DVec3::from(d.start.translation);
                        let handle = d.handle.unwrap_or(GizmoMode::TranslateView);
                        d.cur.translation = project_snap_point(sp, st, DQuat::from(d.start.rotation), handle).into();
                        d.cur.rotation = d.start.rotation;
                        d.cur.scale = d.start.scale;
                    }
                }
            }
            // The app can fail to name the centre handle (handle=None) while the gizmo still
            // starts the drag; the centre grid snap must not depend on the handle being named.
            if matches!(d.handle, Some(GizmoMode::TranslateView) | None) && (app.snap_grid || ui.input(|i| i.key_down(egui::Key::X))) {
                let st = DVec3::from(d.start.translation);
                if let Some(w) = grid_snap_center(cv, app.vps[idx].rect, st, cursor, d.press_px, app.prefs.grid_spacing.max(1e-6)) {
                    d.cur.translation = w.into();
                }
            }
            let slice_drag = app.vp_state.drag.as_ref().and_then(|d| d.slice.map(|s| (s, d.cur, d.start)));
            if let Some(((axis, hu0, hv0), cur, start)) = slice_drag {
                let sf = DVec3::from(cur.scale) / DVec3::from(start.scale);
                let hu = hu0 * sf[(axis + 1) % 3];
                let hv = hv0 * sf[(axis + 2) % 3];
                crate::mesh_tools::slice_manip_set_pose(app, DVec3::from(cur.translation), DQuat::from(cur.rotation), hu, hv);
                if !interaction.dragging {
                    if let Some(d) = app.vp_state.drag.take() {
                        finish_drag(app, d);
                    }
                }
                app.vp_state.gizmo_draw_tf[idx] = Some(cur);
                ui.ctx().request_repaint();
                return true;
            }
            let d = app.vp_state.drag.as_mut().unwrap();
            if let Some(ex) = d.extrude.clone() {
                let world = DVec3::from(d.cur.translation) - DVec3::from(d.start.translation);
                let local = app.s.world_matrix(&ex.id).inverse().transform_vector3(world);
                let (t, z) = extrude_drag_offsets(ex.t0, ex.ltz0, ex.normal, local);
                let handle = d.handle;
                let is_scale = handle.is_some_and(|h| h.is_scale());
                let is_rotate = handle.is_some_and(|h| h.is_rotate());
                let (scale, rot_deg) = if is_scale {
                    let sf = DVec3::from(d.cur.scale) / DVec3::from(d.start.scale);
                    (ex.scale0 * sf, ex.rot0)
                } else if is_rotate {
                    let q_cur = DQuat::from(d.cur.rotation);
                    let q_start = DQuat::from(d.start.rotation);
                    let delta_world = q_cur * q_start.inverse();
                    let delta_mesh = ex.obj_q.inverse() * delta_world * ex.obj_q;
                    let delta_local = ex.frame_mesh.inverse() * delta_mesh * ex.frame_mesh;
                    let q0 = quat_from_euler_deg(ex.rot0, "xyz");
                    (ex.scale0, inca_core::math::euler_deg_from_quat(delta_local * q0, "xyz"))
                } else {
                    (ex.scale0, ex.rot0)
                };
                let (t, z) = if is_scale || is_rotate { (ex.t0, ex.ltz0) } else { (t, z) };
                app.s.set_history_params(&ex.id, ex.idx, &[
                    ("translateX".into(), serde_json::json!(t.x)),
                    ("translateY".into(), serde_json::json!(t.y)),
                    ("translateZ".into(), serde_json::json!(t.z)),
                    ("localTranslateZ".into(), serde_json::json!(z)),
                    ("localRotateX".into(), serde_json::json!(rot_deg[0])),
                    ("localRotateY".into(), serde_json::json!(rot_deg[1])),
                    ("localRotateZ".into(), serde_json::json!(rot_deg[2])),
                    ("localScaleX".into(), serde_json::json!(scale.x)),
                    ("localScaleY".into(), serde_json::json!(scale.y)),
                    ("localScaleZ".into(), serde_json::json!(scale.z)),
                ]);
                let final_tf = app.vp_state.drag.as_ref().map(|d| d.cur).unwrap_or(tf);
                if !interaction.dragging {
                    if let Some(d) = app.vp_state.drag.take() {
                        finish_drag(app, d);
                    }
                }
                app.vp_state.gizmo_draw_tf[idx] = Some(final_tf);
                return true;
            }
            let d = app.vp_state.drag.as_mut().unwrap();
            let delta = tf_matrix(&d.cur) * tf_matrix(&d.start).inverse();
            let objs = d.objects.clone();
            let local_scales = d.local_scales.clone();
            let pivots = d.pivots.clone();
            let comp_pivot = d.comp_pivot;
            let (d_handle, d_cur_rot) = (d.handle, DQuat::from(d.cur.rotation));
            let comps: Vec<(String, Vec<u32>, DragGeom)> = d.comps.iter().map(|(a, b, c)| match c {
                DragGeom::Mesh(pm) => (a.clone(), b.clone(), DragGeom::Mesh(Arc::clone(pm))),
                DragGeom::Curve(cu) => (a.clone(), b.clone(), DragGeom::Curve(cu.clone())),
            }).collect();
            let (weights, mirror) = (d.weights.clone(), d.mirror.clone());
            let sym = app.symmetry;
            match (comp_pivot, pivots) {
                // Edit Pivot in component mode: move/turn the component pivot, not the mesh.
                (Some(p0), _) => {
                    let rotate = d_handle.is_some_and(|h| h.is_rotate());
                    let pos = if rotate { p0 } else { delta.transform_point3(p0) };
                    let ori = if rotate { Some(d_cur_rot) } else { app.s.comp_pivot.and_then(|c| c.ori) };
                    app.s.comp_pivot = Some(CompPivot { pos, ori });
                }
                // Edit Pivot orientation handle: turn the custom pivot orientation, not the object
                (None, Some(_)) if d_handle.is_some_and(|h| h.is_rotate()) => {
                    set_custom_pivot_orientation(app, d_cur_rot);
                }
                (None, Some(pv)) => {
                    for ((id, _), p0) in objs.iter().zip(pv) {
                        app.s.set_pivot_world(id, delta.transform_point3(p0));
                    }
                }
                (None, None) => {
                    if mode_tool == Tool::Scale && comps.is_empty() {
                        // Apply signed scale directly to the local channels. Going through the
                        // world matrix forces the negative sign onto X during decomposition.
                        let factor = DVec3::from(d.cur.scale) / DVec3::from(d.start.scale);
                        for ((id, _), base) in objs.iter().zip(&local_scales) {
                            if let Some(n) = app.s.nodes.get_mut(id) {
                                n.xf.s = [base.x * factor.x, base.y * factor.y, base.z * factor.z];
                                n.rev += 1;
                            }
                            app.s.refresh_dependents(id);
                        }
                    } else {
                        for (id, start) in objs {
                            app.s.set_world_matrix(&id, delta * start);
                        }
                    }
                }
            }
            for (ci, (id, verts, orig)) in comps.into_iter().enumerate() {
                let wm = app.s.world_matrix(&id);
                let inv = wm.inverse();
                let local = inv * delta * wm;
                let w = &weights[ci];
                let src: &[DVec3] = match &orig {
                    DragGeom::Mesh(pm) => &pm.v,
                    DragGeom::Curve(c) => &c.cvs,
                };
                let mut out: Vec<DVec3> = verts.iter().enumerate().map(|(i, v)| {
                    let o = src[*v as usize];
                    o.lerp(local.transform_point3(o), w.get(i).copied().unwrap_or(1.0))
                }).collect();
                if let Some(map) = &mirror[ci] {
                    for (i, &src) in map.iter().enumerate() {
                        if src >= 0 {
                            let p = out[src as usize];
                            out[i] = if sym == 1 { viewport::mirror_point(p, sym) } else { inv.transform_point3(viewport::mirror_point(wm.transform_point3(p), sym)) };
                        }
                    }
                }
                match orig {
                    DragGeom::Mesh(_) => {
                        if let Some(m) = app.s.nodes.get_mut(&id).and_then(|n| n.mesh_mut()) {
                            for (v, p) in verts.iter().zip(out) {
                                Arc::make_mut(&mut m.mesh).v[*v as usize] = p;
                            }
                        }
                    }
                    // a curve has no history for its shape: the CVs are it (the JS rebuildShape)
                    DragGeom::Curve(_) => {
                        if let Some(c) = app.s.nodes.get_mut(&id).and_then(|n| n.curve_mut()) {
                            for (v, p) in verts.iter().zip(out) {
                                c.cvs[*v as usize] = p;
                            }
                        }
                    }
                }
                if let Some(n) = app.s.nodes.get_mut(&id) {
                    n.rev += 1;
                }
                app.s.refresh_dependents(&id);
            }
            app.s.touch();
            ui.ctx().request_repaint();
            // The gizmo can return a final result on the release frame. Finish the drag here too,
            // otherwise the next press reuses this drag's start point and press position.
            let final_tf = app.vp_state.drag.as_ref().map(|d| d.cur).unwrap_or(tf);
            if !interaction.dragging {
                if let Some(d) = app.vp_state.drag.take() {
                    finish_drag(app, d);
                }
            }
            app.vp_state.gizmo_draw_tf[idx] = Some(final_tf);
            true
        }
        None => {
            if auto_pending || consume_primary {
                app.vp_state.gizmo_draw_tf[idx] = Some(tf);
                return true;
            }
            if let Some(d) = app.vp_state.drag.take() {
                let final_tf = d.cur;
                finish_drag(app, d);
                app.vp_state.gizmo_draw_tf[idx] = Some(final_tf);
                return true;
            }
            // a press on a handle belongs to the gizmo
            app.vp_state.gizmo_draw_tf[idx] = Some(tf);
            focused_before && pointer.primary_down()
        }
    }
}

/// Where a click lands: the ground grid in perspective, the view plane in orthographic views.
fn place_point(cv: &CamView, rect: Rect, p: Pos2, snap: Option<f64>) -> Option<DVec3> {
    let r = cv.ray(p, rect);
    let n = if cv.ortho { -cv.fwd } else { DVec3::Y };
    let d = r.dir.dot(n);
    if d.abs() < 1e-9 {
        return None;
    }
    let t = -r.origin.dot(n) / d;
    if t < 0.0 && !cv.ortho {
        return None;
    }
    let mut w = r.at(t);
    if let Some(st) = snap {
        w = (w / st).round() * st;
    }
    // keep exactly on the plane
    w -= n * w.dot(n);
    Some(w)
}

fn creation_tool(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, painter: &egui::Painter) {
    let rect = app.vps[idx].rect;
    let snap = app.snap_grid.then_some(app.prefs.grid_spacing);
    // a live surface takes the points (Make Live)
    let live = |app: &IncaApp, p: Pos2| crate::mesh_tools::live_point(app, cv, rect, p).or_else(|| place_point(cv, rect, p, snap));
    if app.tool == Tool::Pencil {
        // freehand: collect points while dragging, simplify and make an EP curve on release
        let wpp = cv.units_per_px();
        if resp.dragged_by(egui::PointerButton::Primary) || resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(w) = resp.interact_pointer_pos().and_then(|p| live(app, p)) {
                if app.vp_state.tool_pts.last().is_none_or(|l| l.distance(w) > wpp * 6.0) {
                    app.vp_state.tool_pts.push(w);
                }
            }
        }
        let sp: Vec<Pos2> = app.vp_state.tool_pts.iter().filter_map(|p| cv.project(*p, rect)).collect();
        painter.add(egui::Shape::line(sp, Stroke::new(1.5, Color32::from_rgb(255, 225, 74))));
        if resp.drag_stopped() {
            let pts = std::mem::take(&mut app.vp_state.tool_pts);
            let keep = simplify(&pts, wpp * 4.0);
            if keep.len() >= 2 {
                let f = inca_core::math::fmt_num;
                let eps: Vec<String> = keep.iter().map(|p| format!("-ep {} {} {}", f(p.x), f(p.y), f(p.z))).collect();
                let _ = app.run_mel("pencil curve", &format!("curve -d 3 {};", eps.join(" ")));
            }
        }
        return;
    }
    if app.tool == Tool::Arc && app.vp_state.tool_pts.len() == 3 && arc_edit(app, idx, resp, cv, painter) {
        return;
    }
    if app.tool == Tool::Joint {
        if resp.clicked_by(egui::PointerButton::Primary) {
            if let Some(p) = resp.interact_pointer_pos().and_then(|p| live(app, p)) {
                let f = inca_core::math::fmt_num;
                let _ = app.run_mel("joint", &format!("joint -p {} {} {};", f(p.x), f(p.y), f(p.z)));
            }
        }
        return;
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos().and_then(|p| live(app, p)) {
            app.vp_state.tool_pts.push(p);
            if app.tool == Tool::Distance && app.vp_state.tool_pts.len() == 2 {
                finish_creation(app);
            }
        }
    }
    if resp.clicked_by(egui::PointerButton::Secondary) {
        finish_creation(app);
    }
    // preview
    let pts = app.vp_state.tool_pts.clone();
    let mut preview = pts.clone();
    if let Some(h) = resp.hover_pos().and_then(|p| live(app, p)) {
        preview.push(h);
    }
    let line: Vec<DVec3> = match app.tool {
        Tool::CvCurve if preview.len() >= 2 => inca_core::curves::Curve::new(preview.clone(), 3.min(preview.len() - 1), "open", "cv").sample(12),
        Tool::EpCurve if preview.len() >= 2 => inca_core::curves::Curve::new(preview.clone(), 3, "open", "ep").sample(12),
        Tool::Arc if preview.len() == 3 => inca_core::curves::arc_through_points(preview[0], preview[2], preview[1], 0.05).unwrap_or(preview.clone()),
        Tool::Polygon if preview.len() >= 2 => {
            let mut l = preview.clone();
            l.push(preview[0]);
            l
        }
        _ => preview.clone(),
    };
    let sp: Vec<Pos2> = line.iter().filter_map(|p| cv.project(*p, rect)).collect();
    painter.add(egui::Shape::line(sp, Stroke::new(1.5, Color32::from_rgb(255, 225, 74))));
    for p in &pts {
        if let Some(q) = cv.project(*p, rect) {
            painter.rect_filled(Rect::from_center_size(q, vec2(6.0, 6.0)), 0.0, Color32::from_rgb(92, 255, 92));
        }
    }
}

/// Three Point Circular Arc, once its three points are placed: drag a point or the centre, click the
/// arc to flip it to the other side of the chord, live radius readout; Enter / RMB finishes,
/// Backspace steps back, Esc cancels. Returns true when it handled the input.
fn arc_edit(app: &mut IncaApp, idx: usize, resp: &egui::Response, cv: &CamView, painter: &egui::Painter) -> bool {
    let rect = app.vps[idx].rect;
    let snap = app.snap_grid.then_some(app.prefs.grid_spacing);
    let [a, m, b] = [app.vp_state.tool_pts[0], app.vp_state.tool_pts[1], app.vp_state.tool_pts[2]];
    let yellow = Color32::from_rgb(255, 225, 74);
    let line = inca_core::curves::arc_through_points(a, b, m, 0.04).unwrap_or(vec![a, m, b]);
    let centre = circumcentre(a, m, b);
    let sp: Vec<Pos2> = line.iter().filter_map(|p| cv.project(*p, rect)).collect();
    painter.add(egui::Shape::line(sp.clone(), Stroke::new(2.0, yellow)));
    for p in [a, m, b] {
        if let Some(q) = cv.project(p, rect) {
            painter.rect_filled(Rect::from_center_size(q, vec2(8.0, 8.0)), 0.0, Color32::from_rgb(92, 255, 92));
        }
    }
    if let Some((c, r)) = centre {
        if let Some(q) = cv.project(c, rect) {
            painter.circle_stroke(q, 5.0, Stroke::new(1.5, yellow));
            painter.text(q + vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, format!("r = {}", inca_core::math::fmt_num(r)), egui::FontId::proportional(12.0), Color32::WHITE);
        }
    }
    app.help = "Three Point Arc: drag a point or the centre, click the arc to flip it; Enter finishes, Backspace steps back, Esc cancels".into();
    let press = resp.ctx.input(|i| i.pointer.press_origin());
    if resp.drag_started_by(egui::PointerButton::Primary) {
        if let Some(p) = press {
            let near = |w: DVec3| cv.project(w, rect).is_some_and(|q| q.distance(p) < 10.0);
            app.vp_state.arc_drag = [a, m, b].iter().position(|w| near(*w)).or_else(|| centre.filter(|(c, _)| near(*c)).map(|_| 3));
            app.vp_state.arc_anchor = place_point(cv, rect, p, None);
        }
    }
    if let (Some(k), Some(q)) = (app.vp_state.arc_drag, resp.interact_pointer_pos()) {
        if let Some(w) = place_point(cv, rect, q, snap) {
            if k < 3 {
                app.vp_state.tool_pts[k] = w;
            } else if let Some(anchor) = app.vp_state.arc_anchor {
                // the centre moves the whole arc
                let d = w - anchor;
                for p in app.vp_state.tool_pts.iter_mut() {
                    *p += d;
                }
                app.vp_state.arc_anchor = Some(w);
            }
        }
        if resp.drag_stopped() {
            app.vp_state.arc_drag = None;
        }
        return true;
    }
    if resp.clicked_by(egui::PointerButton::Primary) {
        if let Some(p) = resp.interact_pointer_pos() {
            if sp.windows(2).any(|w| viewport::seg_dist(p, w[0], w[1]) < 6.0) {
                // flip: mirror the middle point across the chord
                let u = (b - a).normalize_or_zero();
                let foot = a + u * (m - a).dot(u);
                app.vp_state.tool_pts[1] = foot * 2.0 - m;
            }
        }
        return true;
    }
    if resp.clicked_by(egui::PointerButton::Secondary) {
        finish_creation(app);
    }
    true
}

/// Centre and radius of the circle through three points.
fn circumcentre(a: DVec3, b: DVec3, c: DVec3) -> Option<(DVec3, f64)> {
    let (ab, ac) = (b - a, c - a);
    let n = ab.cross(ac);
    let d = 2.0 * n.length_squared();
    if d < 1e-12 {
        return None;
    }
    let o = a + (n.cross(ab) * ac.length_squared() + ac.cross(n) * ab.length_squared()) / d;
    Some((o, (o - a).length()))
}

/// Ramer–Douglas–Peucker: drop points closer than `tol` to the simplified polyline.
fn simplify(pts: &[DVec3], tol: f64) -> Vec<DVec3> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let ab = b - a;
    let dist = |p: DVec3| {
        let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
        (a + ab * t - p).length()
    };
    let (i, d) = pts.iter().enumerate().skip(1).take(pts.len() - 2).map(|(i, p)| (i, dist(*p))).fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
    if d <= tol {
        return vec![a, b];
    }
    let mut left = simplify(&pts[..=i], tol);
    left.pop();
    left.extend(simplify(&pts[i..], tol));
    left
}

/// Complete the active creation tool (Enter).
pub fn finish_creation(app: &mut IncaApp) {
    if app.tool == Tool::Joint {
        // finish the chain: orient it, then the next click starts a new one
        let root = app.s.lead().filter(|l| app.s.node(l).is_some_and(|n| n.kind == "joint")).map(|l| {
            let mut r = l.clone();
            while let Some(p) = app.s.node(&r).and_then(|n| n.parent.clone()).filter(|p| app.s.node(p).is_some_and(|n| n.kind == "joint")) {
                r = p;
            }
            r
        });
        if let Some(r) = root {
            let _ = app.run_mel("orient joints", &format!("joint -e -oj xyz -sao yup -ch {};", app.s.name_of(&r)));
        }
        app.select_names(&[], SelMode::Replace);
        return;
    }
    let pts = std::mem::take(&mut app.vp_state.tool_pts);
    let f = |p: &DVec3| format!("-p {} {} {}", inca_core::math::fmt_num(p.x), inca_core::math::fmt_num(p.y), inca_core::math::fmt_num(p.z));
    let flags = |pts: &[DVec3]| pts.iter().map(f).collect::<Vec<_>>().join(" ");
    let mel = match app.tool {
        Tool::CvCurve if pts.len() >= 2 => format!("curve -d {} {};", 3.min(pts.len() - 1), flags(&pts)),
        Tool::EpCurve if pts.len() >= 2 => format!("curve -d 3 {};", pts.iter().map(|p| f(p).replacen("-p", "-ep", 1)).collect::<Vec<_>>().join(" ")),
        Tool::Arc if pts.len() == 3 => format!("curve -arc {};", flags(&pts)),
        Tool::Distance if pts.len() == 2 => format!("distanceDimension {} {};", f(&pts[0]).replacen("-p", "-sp", 1), f(&pts[1]).replacen("-p", "-ep", 1)),
        Tool::Polygon if pts.len() >= 3 => {
            // face the camera that drew it
            let cam = viewport::cam_view(&app.s, &app.vps[app.active_vp].camera.clone(), [1.0, 1.0]);
            let n = inca_core::mesh::newell(&pts);
            let mut p = pts.clone();
            if n.dot(-cam.fwd) < 0.0 {
                p.reverse();
            }
            format!("polyCreateFacet {};", flags(&p))
        }
        _ => return,
    };
    let _ = app.run_mel("create", &mel);
}

/// Nearest vertex of a visible mesh (not one being moved) within 40 px of the cursor.
/// Nearest point on a visible curve (not one being moved) within 40 px of the cursor.
fn snap_curve_point(s: &inca_core::scene::Scene, vp: &viewport::Viewport, cv: &CamView, cursor: Pos2, skip: &HashSet<String>) -> Option<DVec3> {
    let mut best: Option<(f32, DVec3)> = None;
    for id in s.all_dag(false) {
        if skip.contains(&id) || !s.is_visible(&id) {
            continue;
        }
        let Some(inca_core::scene::Shape::Curve(c)) = s.node(&id).map(|n| &n.shape) else { continue };
        let wm = s.world_matrix(&id);
        let pts: Vec<DVec3> = c.sample(16).into_iter().map(|p| wm.transform_point3(p)).collect();
        for w in pts.windows(2) {
            let (Some(a), Some(b)) = (cv.project(w[0], vp.rect), cv.project(w[1], vp.rect)) else { continue };
            let ab = b - a;
            let t = ((cursor - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
            let d = (a + ab * t).distance(cursor);
            if d < 40.0 && best.as_ref().is_none_or(|x| d < x.0) {
                best = Some((d, w[0].lerp(w[1], t as f64)));
            }
        }
    }
    best.map(|b| b.1)
}

/// The JS `snapPointNear`: the mesh vertex or curve CV nearest the cursor among visible nodes.
///
/// `exclude` drops whole objects (the selected objects in object mode), `skip` drops individual
/// vertices of moved components, and `radius` caps the screen distance (`Infinity` during a drag:
/// the nearest point always wins, so the manipulator stays on it until another is closer).
#[allow(clippy::too_many_arguments)]
fn snap_point_near(
    s: &inca_core::scene::Scene,
    vp: &viewport::Viewport,
    off: &HashSet<String>,
    cv: &CamView,
    cursor: Pos2,
    exclude: &HashSet<String>,
    skip: &std::collections::HashMap<String, HashSet<u32>>,
    radius: f32,
) -> Option<DVec3> {
    let mut best: Option<(f32, DVec3)> = None;
    for id in s.all_dag(false) {
        if exclude.contains(&id) || !s.is_visible(&id) || s.is_template(&id) || !crate::toolbar::mask_allows_scene(s, off, &id) {
            continue;
        }
        if let Some(iso) = &vp.isolate {
            if !iso.iter().any(|r| r == &id || s.is_ancestor(r, &id)) {
                continue;
            }
        }
        let Some(node) = s.node(&id) else { continue };
        let wm = s.world_matrix(&id);
        let sk = skip.get(&id);
        let mut test = |p: DVec3| {
            let w = wm.transform_point3(p);
            if let Some(q) = cv.project(w, vp.rect) {
                let d = q.distance(cursor);
                if d < radius && best.is_none_or(|b| d < b.0) {
                    best = Some((d, w));
                }
            }
        };
        match &node.shape {
            Shape::Mesh(m) => {
                for (i, p) in m.mesh.v.iter().enumerate() {
                    if sk.is_some_and(|s| s.contains(&(i as u32))) {
                        continue;
                    }
                    test(*p);
                }
            }
            Shape::Curve(c) => {
                for (i, p) in c.cvs.iter().enumerate() {
                    if sk.is_some_and(|s| s.contains(&(i as u32))) {
                        continue;
                    }
                    test(*p);
                }
            }
            _ => {}
        }
    }
    best.map(|b| b.1)
}

/// JS `snapDuringDrag`: project a snapped point onto the dragged axis, or onto the dragged
/// plane (dropping the component along the plane's normal). Centre handles take the point as is.
///
/// transform-gizmo names its plane handles after the corner they sit at, so `TranslateXY` keeps
/// X fixed (normal X) and `TranslateYZ` keeps Z fixed (normal Z).
fn project_snap_point(sp: DVec3, st: DVec3, rot: DQuat, handle: GizmoMode) -> DVec3 {
    let d = sp - st;
    let axis = |a: DVec3| st + a * d.dot(a);
    let plane = |n: DVec3| sp - n * d.dot(n);
    match handle {
        GizmoMode::TranslateX => axis(rot * DVec3::X),
        GizmoMode::TranslateY => axis(rot * DVec3::Y),
        GizmoMode::TranslateZ => axis(rot * DVec3::Z),
        GizmoMode::TranslateXY => plane(rot * DVec3::X),
        GizmoMode::TranslateXZ => plane(rot * DVec3::Y),
        GizmoMode::TranslateYZ => plane(rot * DVec3::Z),
        _ => sp,
    }
}

/// JS `snapDuringDrag` grid branch for the centre handle: the start point's screen position
/// plus the mouse delta picks a point on the ground plane (persp, y = 0) or the view plane
/// through the start (ortho, keeping the depth along the dominant view axis), then X/Z snap
/// to the grid spacing.
fn grid_snap_center(cv: &CamView, rect: Rect, st: DVec3, cursor: Pos2, press: Pos2, spacing: f64) -> Option<DVec3> {
    let a = cv.project(st, rect)?;
    let ray = cv.ray(a + (cursor - press), rect);
    let snap = |x: f64| (x / spacing).round() * spacing;
    if cv.ortho {
        let n = cv.fwd;
        let denom = ray.dir.dot(n);
        if denom.abs() < 1e-9 {
            return None;
        }
        let t = (st - ray.origin).dot(n) / denom;
        let p = ray.at(t);
        let back = [n.x.abs(), n.y.abs(), n.z.abs()];
        let depth = if back[0] >= back[1] && back[0] >= back[2] { 0 } else if back[1] >= back[2] { 1 } else { 2 };
        let mut out = [snap(p.x), snap(p.y), snap(p.z)];
        out[depth] = [st.x, st.y, st.z][depth];
        Some(DVec3::from(out))
    } else {
        if ray.dir.y.abs() < 1e-9 {
            return None;
        }
        let t = (0.0 - ray.origin.y) / ray.dir.y;
        let p = ray.at(t);
        Some(DVec3::new(snap(p.x), 0.0, snap(p.z)))
    }
}

/// A press on a manipulator handle without movement: no transform and no undo step.
fn gizmo_drag_is_click(d: &GizmoDrag) -> bool {
    (tf_matrix(&d.cur) * tf_matrix(&d.start).inverse()).abs_diff_eq(DMat4::IDENTITY, 1e-9)
}

fn finish_drag(app: &mut IncaApp, d: GizmoDrag) {
    let delta = tf_matrix(&d.cur) * tf_matrix(&d.start).inverse();
    if delta.abs_diff_eq(DMat4::IDENTITY, 1e-9) {
        // A click on a handle must not leave a zero move in the undo stack.
        app.s.undo_stack.truncate(d.undo_len);
        return;
    }
    if d.slice.is_some() {
        app.echo("polyCut;");
        return;
    }
    let (s, r, t) = delta.to_scale_rotation_translation();
    let names: Vec<String> = d.objects.iter().map(|o| app.s.name_of(&o.0)).collect();
    let f = inca_core::math::fmt_num;
    // components: commit as a polyTweak history node (curves have no shape history: the
    // JS skips them in `endDrag`, their CVs are the curve)
    for (id, verts, orig) in &d.comps {
        let DragGeom::Mesh(orig) = orig else { continue };
        let Some(cur) = app.s.node(id).and_then(|n| n.mesh()).map(|m| Arc::clone(&m.mesh)) else { continue };
        let deltas: Vec<[f64; 3]> = verts.iter().map(|&v| (cur.v[v as usize] - orig.v[v as usize]).to_array()).collect();
        if let Some(m) = app.s.nodes.get_mut(id).and_then(|n| n.mesh_mut()) {
            m.mesh = Arc::clone(orig);
        }
        let mut p = inca_core::params::Params::new();
        p.insert("verts".into(), serde_json::json!(verts));
        p.insert("deltas".into(), serde_json::json!(deltas));
        app.s.apply_op(id, "polyTweak", p, true);
    }
    if d.comp_pivot.is_some() {
        // The component pivot is tool state, not a scene channel: nothing to echo or tweak.
        return;
    }
    if d.pivots.is_some() && d.handle.is_some_and(|h| h.is_rotate()) {
        let q = DQuat::from(d.cur.rotation);
        commit_pivot_orientation(app, q);
        return;
    }
    if d.pivots.is_some() {
        for (id, _) in &d.objects {
            let p = app.s.world_pivot(id);
            let n = app.s.name_of(id);
            app.echo(format!("xform -ws -piv {} {} {} {n};", f(p.x), f(p.y), f(p.z)));
        }
        return;
    }
    let echo = match d.tool {
        Tool::Move => format!("move -r {} {} {}{};", f(t.x), f(t.y), f(t.z), if names.is_empty() { String::new() } else { format!(" {}", names.join(" ")) }),
        Tool::Rotate => {
            let e = inca_core::math::euler_deg_from_quat(r, "xyz");
            format!("rotate -r -ws {} {} {};", f(e[0]), f(e[1]), f(e[2]))
        }
        _ => format!("scale -r {} {} {};", f(s.x), f(s.y), f(s.z)),
    };
    app.echo(echo);
    if app.s.time.auto_key {
        for (id, _) in &d.objects {
            let attrs: Vec<String> = inca_core::scene::CHANNELS.iter().filter(|c| app.s.anim_is_keyed(id, c)).map(|c| c.to_string()).collect();
            for a in attrs {
                app.s.set_key(id, &a, None, None);
            }
        }
    }
}

fn hud(app: &mut IncaApp, idx: usize, cv: &CamView, p: &egui::Painter) {
    let r = app.vps[idx].rect;
    let camera = app.vps[idx].camera.clone();
    let isolate = app.vps[idx].isolate.is_some();
    let hud_on = app.vps[idx].hud;
    let h = app.hud;
    // axis triad
    if h.view_axis {
        let o = pos2(r.min.x + 32.0, r.max.y - 32.0);
        for (ax, c, l) in [(DVec3::X, Color32::from_rgb(224, 57, 62), "x"), (DVec3::Y, Color32::from_rgb(92, 214, 92), "y"), (DVec3::Z, Color32::from_rgb(74, 132, 255), "z")] {
            let v = cv.view.transform_vector3(ax);
            let e = o + vec2(v.x as f32, -v.y as f32) * 20.0;
            p.line_segment([o, e], Stroke::new(2.0, c));
            p.text(e, egui::Align2::CENTER_CENTER, l, egui::FontId::proportional(11.0), c);
        }
    }
    if !hud_on {
        return;
    }
    let text = Color32::from_gray(0xe8);
    if h.cam_names {
        p.text(pos2(r.center().x, r.max.y - 12.0), egui::Align2::CENTER_CENTER, &camera, egui::FontId::proportional(11.0), Color32::from_gray(0xe6));
    }
    // poly count: totals, the selected objects, selected components (JS drawHud)
    if h.poly_count {
        let (tot, sel) = app.hud_poly_stats();
        let hil = app.s.hilite();
        let mut comp = [0usize; 3];
        for id in &hil {
            let cs = app.s.comp_sel_active(id);
            comp[0] += cs.v.len();
            comp[1] += cs.e.len();
            comp[2] += cs.f.len();
        }
        let rows: String = ["Verts:", "Edges:", "Faces:", "Tris:", "UVs:"]
            .iter()
            .enumerate()
            .map(|(k, l)| format!("{l:<7}{:>9}{:>9}{:>9}\n", tot[k], sel[k], comp.get(k).copied().unwrap_or(0)))
            .collect();
        p.text(pos2(r.min.x + 8.0, r.min.y + 6.0), egui::Align2::LEFT_TOP, rows.trim_end(), egui::FontId::monospace(11.0), text);
    }
    let mut right = String::new();
    if h.frame {
        // JS `drawHud` uses `fmt(App.time.current, 2)` (two decimals, trailing zeros trimmed)
        right += &format!("Current Frame: {}\n", inca_core::math::fmt_num(inca_core::math::round_to(app.s.time.current, 2)));
    }
    if h.fps {
        right += &format!("{:.1} fps\n", app.fps_measured);
    }
    let mut y = r.min.y + 6.0;
    if !right.is_empty() {
        let g = p.text(pos2(r.max.x - 8.0, y), egui::Align2::RIGHT_TOP, right.trim_end(), egui::FontId::monospace(11.0), text);
        y = g.max.y + 4.0;
    }
    let mut tag = |t: &str, c: Color32| {
        let g = p.text(pos2(r.max.x - 8.0, y), egui::Align2::RIGHT_TOP, t, egui::FontId::proportional(12.0), c);
        y = g.max.y + 2.0;
    };
    if let Some(m) = app.s.comp_mode {
        let m = match m {
            CompMode::Vertex => "Vertex",
            CompMode::Edge => "Edge",
            CompMode::Face => "Face",
        };
        let m = if app.uv_mode { "UV" } else { m };
        tag(&format!("{m} mode"), Color32::from_rgb(255, 200, 120));
    }
    if isolate {
        tag("Isolate Select", Color32::from_rgb(255, 230, 120));
    }
    if app.pivot_mode {
        tag("Edit Pivot", Color32::from_rgb(95, 211, 255));
    }
}

const INVIEW_W: f32 = 250.0;
const INVIEW_GAP: f32 = 40.0;

/// Spawn the In-View Editor beside the pointer: to its right when there is room, at the same
/// height, and inside the viewport. Opened from a shelf/menu outside the view, use the right
/// side of the viewport instead.
fn inview_spawn_pos(pointer: Option<Pos2>, rect: Rect) -> Pos2 {
    let (mut x, mut y) = (rect.max.x - INVIEW_W - 12.0, rect.min.y + (rect.height() * 0.25).min(160.0));
    if let Some(p) = pointer.filter(|p| rect.contains(*p)) {
        x = p.x + INVIEW_GAP;
        if x + INVIEW_W > rect.max.x {
            x = p.x - INVIEW_GAP - INVIEW_W;
        }
        y = p.y - 10.0;
    }
    x = x.clamp(rect.min.x + 4.0, (rect.max.x - INVIEW_W - 4.0).max(rect.min.x + 4.0));
    // leave room for the usual channel rows, so it never spawns half under the bottom edge
    y = y.clamp(rect.min.y + 4.0, (rect.max.y - 260.0).max(rect.min.y + 4.0));
    pos2(x, y)
}

/// Restore the Bevel tool's defaults from its gear menu.
fn reset_bevel_params(app: &mut IncaApp, id: &str, i: usize) {
    for (k, v) in [("fraction", 0.5), ("segments", 1.0), ("depth", 1.0), ("mitering", 0.0), ("miterAlong", 0.0)] {
        app.s.set_history_param(id, i, k, serde_json::json!(v));
    }
    app.s.set_history_param(id, i, "chamfer", serde_json::json!(true));
}

/// Restore the Extrude show's zero offsets from its gear menu.
fn reset_extrude_params(app: &mut IncaApp, id: &str, i: usize) {
    for k in ["thickness", "localTranslateZ", "offset", "localRotateX", "localRotateY", "localRotateZ"] {
        app.s.set_history_param(id, i, k, serde_json::json!(0.0));
    }
    for k in ["localScaleX", "localScaleY", "localScaleZ"] {
        app.s.set_history_param(id, i, k, serde_json::json!(1.0));
    }
}

/// In-View Editor: the channels of the history node an op just made, in the viewport (JS showHistoryEditor).
fn inview_editor(app: &mut IncaApp, ui: &mut egui::Ui, rect: Rect) {
    app.inview_rect = None;
    let Some((id, i)) = app.inview.clone() else {
        app.inview_shown = None;
        return;
    };
    let Some(meta) = app.s.history_meta(&id, i) else {
        app.inview = None;
        app.inview_shown = None;
        return;
    };
    let is_bevel = meta.ty == "polyBevel";
    let is_extrude = meta.ty == "polyExtrudeFace";
    let is_polycut = meta.ty == "polyCut";
    if is_extrude {
        // Automatic Extrude shows are component-only; an explicit Channel Box/T recall also
        // works in Object mode. A viewport click disarms it, so a random polygon cannot re-arm.
        if !app.show_manips_tool
            || (!app.extrude_forced && !app.s.comp_editing())
            || !manip_object_selected(app, &id)
        {
            return;
        }
    } else if is_polycut {
        let hid = app.s.history_id(&id, i);
        let node_sel = hid.is_some() && app.dep_sel == hid;
        if !node_sel && !app.s.sel.contains(&id) && !app.s.hilite().contains(&id) {
            app.inview = None;
            app.inview_shown = None;
            return;
        }
    } else if !app.s.sel.contains(&id) && !app.s.hilite().contains(&id) {
        app.inview = None;
        app.inview_shown = None;
        return;
    }
    let name = meta.name;
    // Spawn beside the pointer, on the right when there is room; keep the user's drag.
    let key = (id.clone(), i);
    if app.inview_shown.as_ref() != Some(&key) {
        app.inview_shown = Some(key);
        app.inview_offset = egui::Vec2::ZERO;
        app.inview_spawn = inview_spawn_pos(ui.ctx().pointer_hover_pos(), rect);
    }
    let min = app.inview_spawn + app.inview_offset;
    let min = pos2(min.x.clamp(rect.min.x, (rect.max.x - INVIEW_W).max(rect.min.x)), min.y.clamp(rect.min.y, (rect.max.y - 40.0).max(rect.min.y)));
    let r = Rect::from_min_size(min, vec2(INVIEW_W, 10.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(r.min, vec2(INVIEW_W, rect.height() - 110.0))));
    let mut close = false;
    let frame = egui::Frame::new().fill(Color32::from_rgba_unmultiplied(55, 55, 55, 235)).stroke(Stroke::new(1.0, Color32::from_gray(0x22))).corner_radius(3).inner_margin(egui::Margin::same(6)).show(&mut child, |ui| {
        ui.set_width(INVIEW_W - 12.0);
        // The whole top bar drags, except the button cluster on the right.
        let header_w = ui.available_width();
        let buttons_w = 64.0;
        let (drag_rect, header) = ui.allocate_exact_size(vec2((header_w - buttons_w).max(0.0), 20.0), Sense::drag());
        let header = header.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("Drag to move the In-View Editor");
        if header.dragged() {
            app.inview_offset += header.drag_delta();
        }
        let full_header = Rect::from_min_size(drag_rect.min, vec2(header_w, drag_rect.height()));
        let mut header_ui = ui.new_child(egui::UiBuilder::new().max_rect(full_header).layout(egui::Layout::left_to_right(egui::Align::Center)));
        header_ui.label(RichText::new(&name).strong());
        header_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui.small_button("×").on_hover_text("Close the In-View Editor").clicked();
            ui.menu_button("⚙", |ui| {
                if is_bevel && ui.button("Reset Bevel").clicked() {
                    reset_bevel_params(app, &id, i);
                    ui.close();
                }
                if is_extrude && ui.button("Reset Extrude").clicked() {
                    reset_extrude_params(app, &id, i);
                    ui.close();
                }
                if ui.button("Delete History").clicked() {
                    app.s.delete_history(&id);
                    app.inview = None;
                    app.extrude_manip = None;
                    app.polycut_manip = None;
                    app.manip_node = None;
                    ui.close();
                }
                if ui.button("Close").clicked() {
                    close = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("In-View Editor options");
        });
        crate::panels::history_channels(app, ui, &id, i);
    });
    app.inview_rect = Some(frame.response.rect);
    // Using the floating editor must never hide the viewport gizmo (only real Channel Box
    // channel clicks do that). Mark any interaction with the panel as In-View-originated.
    if ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| frame.response.rect.contains(p)) {
        app.panels.cb_pick_from_inview = true;
    }
    if close || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.close_manip();
    }
}

/// After +/-: the manipulator size with a bar and a Reset button (JS panel-manipsize).
fn manip_size_readout(app: &mut IncaApp, ui: &mut egui::Ui, rect: Rect) {
    if app.manip_size_shown <= 0.0 {
        return;
    }
    app.manip_size_shown -= ui.input(|i| i.unstable_dt).min(0.1);
    ui.ctx().request_repaint();
    let r = Rect::from_min_size(pos2(rect.max.x - 230.0, rect.max.y - 34.0), vec2(222.0, 26.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(40, 40, 40, 225)).stroke(Stroke::new(1.0, Color32::from_gray(0x1d))).corner_radius(3).inner_margin(egui::Margin::symmetric(8, 3)).show(&mut child, |ui| {
        ui.label(RichText::new("Manipulator size").size(11.0));
        let (bar, _) = ui.allocate_exact_size(vec2(60.0, 6.0), Sense::hover());
        ui.painter().rect_filled(bar, 2.0, Color32::from_gray(0x55));
        let f = ((app.manip_size - 0.2) / 3.8).clamp(0.0, 1.0);
        ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())), 2.0, Color32::from_rgb(0x5d, 0x9b, 0xd5));
        ui.label(RichText::new(format!("{:.2}", app.manip_size)).size(11.0));
        if ui.small_button("Reset").clicked() {
            app.manip_size = 1.0;
            app.manip_size_shown = 2.5;
        }
    });
}

/// Display > Polygons > Face Normals / Border Edges overlays.
fn mesh_overlays(app: &IncaApp, cv: &CamView, rect: Rect, p: &egui::Painter) {
    let line = |a: DVec3, b: DVec3, c: Color32| {
        if let (Some(qa), Some(qb)) = (cv.project(a, rect), cv.project(b, rect)) {
            p.line_segment([qa, qb], Stroke::new(1.0, c));
        }
    };
    for id in &app.overlay_normals {
        let Some(pm) = app.s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { continue };
        let wm = app.s.world_matrix(id);
        let b = pm.bbox();
        let len = (b.size().length() * 0.05).max(0.05);
        for f in 0..pm.f.len() {
            let c = pm.face_center(f);
            line(wm.transform_point3(c), wm.transform_point3(c + pm.face_normal(f) * len), Color32::from_rgb(0xff, 0xff, 0x40));
        }
    }
    for id in &app.overlay_border {
        let Some(pm) = app.s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { continue };
        let wm = app.s.world_matrix(id);
        let t = pm.topo();
        for (e, &(a, b)) in t.edges.iter().enumerate() {
            if t.edge_faces[e].len() == 1 {
                line(wm.transform_point3(pm.v[a as usize]), wm.transform_point3(pm.v[b as usize]), Color32::from_rgb(0xff, 0x70, 0x30));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;
    use inca_core::params::Params;
    use inca_core::scene::Scene;

    #[test]
    fn extrude_z_drag_uses_the_face_normal() {
        let t0 = DVec3::new(1.0, 2.0, 3.0);
        let (t, z) = extrude_drag_offsets(t0, 0.5, DVec3::Y, DVec3::new(0.0, 2.0, 0.0));
        assert_eq!(t, t0);
        assert!((z - 2.5).abs() < 1e-9, "Z drag did not follow the face normal: {z}");
        // An X drag on a side face must move the cap in the face plane, not vanish.
        let (t, z) = extrude_drag_offsets(DVec3::ZERO, 0.0, DVec3::X, DVec3::new(0.0, 0.0, 3.0));
        assert_eq!(t, DVec3::new(0.0, 0.0, 3.0));
        assert_eq!(z, 0.0);
    }

    /// Switching Display > Polygons > Soft/Hard Edges must redraw the viewport: it changes the
    /// drawn wire without touching the scene, so it has to be part of the render key.
    #[test]
    fn soft_hard_edges_toggle_changes_the_render_key() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        let idx = app.active_vp;
        let cam = app.vps[idx].camera.clone();
        let cv = viewport::cam_view(&app.s, &cam, [800.0, 600.0]);
        let off = vp_render_key(&app, idx, [800, 600], &cv);
        app.action("toggleSoftHardEdges");
        let on = vp_render_key(&app, idx, [800, 600], &cv);
        assert_ne!(on, off, "turning Soft/Hard Edges on must redraw");
        app.action("toggleSoftHardEdges");
        assert_eq!(vp_render_key(&app, idx, [800, 600], &cv), off, "turning it off again restores the key");
    }

    /// A live surface cannot be picked in the viewport; it is only selectable from the Outliner.
    #[test]
    fn live_surface_cannot_be_picked_in_the_viewport() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let idx = app.active_vp;
        let cam = app.vps[idx].camera.clone();
        let cv = viewport::cam_view(&app.s, &cam, [800.0, 600.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut vp = app.vps[idx].clone();
        vp.rect = rect;
        let p = cv.project(DVec3::ZERO, rect).unwrap();
        assert_eq!(pick_masked(&mut app, &vp, &cv, p).as_deref(), Some(id.as_str()), "test setup: the cube is pickable");
        app.live_surface = Some(id.clone());
        assert_eq!(pick_masked(&mut app, &vp, &cv, p), None, "live surface is skipped by viewport picking");
        assert!(filter_picks(&app, vec![id.clone()]).is_empty(), "marquee/filter picks skip the live surface");
    }

    /// Live Constraint Options override drawing of the active live surface, so changing them
    /// has to invalidate the cached viewport render.
    #[test]
    fn live_constraint_options_change_the_render_key() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        app.live_surface = Some(id);
        app.set_tool(Tool::MultiCut);
        let idx = app.active_vp;
        let cam = app.vps[idx].camera.clone();
        let cv = viewport::cam_view(&app.s, &cam, [800.0, 600.0]);
        let base = vp_render_key(&app, idx, [800, 600], &cv);
        app.mesh_opts.live_mesh_color = [1.0, 0.0, 0.0];
        let color = vp_render_key(&app, idx, [800, 600], &cv);
        assert_ne!(color, base, "Mesh Color must redraw");
        app.mesh_opts.live_mesh_alpha = 0.5;
        let alpha = vp_render_key(&app, idx, [800, 600], &cv);
        assert_ne!(alpha, color, "Mesh Alpha must redraw");
        app.mesh_opts.live_wire_overlay = false;
        assert_ne!(vp_render_key(&app, idx, [800, 600], &cv), alpha, "Wireframe Overlay must redraw");
    }

    /// The Move manipulator matches Maya's look: pure red / green / blue axes, one-pixel opaque
    /// shafts and a bright yellow centre; the other tools keep their wider strokes.
    #[test]
    fn move_manipulator_uses_mayas_look() {
        let v = manip_visuals(Tool::Move, 1.0);
        assert_eq!([v.x_color, v.y_color, v.z_color], [Color32::from_rgb(255, 0, 0), Color32::from_rgb(0, 255, 0), Color32::from_rgb(0, 0, 255)]);
        assert_eq!(v.shaft_width, Some(1.0));
        assert_eq!(v.ring_width, None);
        assert!(!v.draw_all_when_active);
        // the drawn shaft is thin, but sizes and picking keep the 3 px stroke
        assert_eq!(v.stroke_width, 3.0);
        assert_eq!(v.pick_padding, 9.8);
        assert_eq!(v.inactive_alpha, 1.0);
        assert_eq!(v.s_color, MOVE_CENTER_IDLE);
  // Edit Pivot keeps the Move shafts but draws its orientation rings like the Rotate tool.
  let p = pivot_ring_visuals(v);
  assert_eq!(p.ring_width, Some(1.0));
  assert!(p.draw_all_when_active);
  assert_eq!(p.shaft_width, Some(1.0));
  assert_eq!(p.ring_scale, PIVOT_RING_SCALE);
  assert_eq!(p.arrow_start_px, Some(p.gizmo_size * PIVOT_RING_SCALE + 2.0));
  assert_eq!(p.plane_offset_px, Some((p.gizmo_size - p.stroke_width * 2.0) * std::f32::consts::FRAC_1_SQRT_2));
  assert_eq!(p.s_color, v.s_color);
        assert_eq!(center_square_color(None), MOVE_CENTER_IDLE);
        assert_eq!(center_square_color(Some(GizmoMode::TranslateX)), VIEW_ROTATE_CYAN);
        assert_eq!(VIEW_ROTATE_CYAN, Color32::from_rgb(135, 199, 255), "same cyan as the wireframe hilite");
        assert_ne!(MOVE_CENTER_HOVER, MOVE_CENTER_IDLE, "hovering the centre must show");
        let r = manip_visuals(Tool::Rotate, 1.0);
        assert_eq!(r.stroke_width, 3.0);
        assert_eq!(r.shaft_width, None);
        assert_eq!(r.ring_width, Some(1.0));
        assert!(r.draw_all_when_active);
        assert_eq!(r.inactive_alpha, 1.0);
        assert_eq!(r.gizmo_size, MANIP_SIZE * ROTATE_SIZE_SCALE);
        assert_eq!(r.x_color, Color32::from_rgb(255, 0, 0));
        let s = manip_visuals(Tool::Scale, 1.0);
        assert_eq!(s.shaft_width, Some(1.0));
        assert_eq!(s.inactive_alpha, 1.0);
        assert_eq!(manip_visuals(Tool::Move, 2.0).gizmo_size, MANIP_SIZE * 2.0);
    }

    /// The dark inner ring uses the axis-ring radius, completing their hidden halves.
    #[test]
    fn rotate_inner_ring_matches_the_axis_rings() {
        assert_eq!(rotate_inner_radius(115.0), 115.0);
    }

    /// Grid snapping moves pivots, not the pivot orientation rings; a rotation snap angle must
    /// never be zero when snapping is enabled.
    #[test]
    fn move_snapping_does_not_snap_pivot_rotation_rings() {
        let (snapping, _, angle, _) = gizmo_snap(Tool::Move, true, Some(1.0), None, None);
        assert!(!snapping, "Move grid snap must not rotate-snap the pivot rings");
        assert!(angle > 0.0, "rotation snap angle must stay positive");
        let (snapping, _, angle, _) = gizmo_snap(Tool::Move, true, Some(1.0), Some(15.0), None);
        assert!(snapping);
        assert!((angle - 15.0f32.to_radians()).abs() < 1e-6);
        let (snapping, distance, angle, _) = gizmo_snap(Tool::Move, false, Some(2.0), None, None);
        assert!(snapping);
        assert!((distance - 2.0).abs() < 1e-6);
        assert!(angle > 0.0);
    }

    /// A Scale plane handle highlights the cubes of its two free axes; the locked axis keeps its
    /// colour. A single-axis handle highlights only that axis.
    #[test]
    fn scale_plane_drag_highlights_the_free_axes() {
        let yellow = MANIP_SELECTED;
        assert_eq!(scale_cube_color(Some(GizmoMode::ScaleX), 0), yellow);
        assert_eq!(scale_cube_color(Some(GizmoMode::ScaleX), 1), AXIS_COLORS[1]);
        // ScaleXY locks X, so Y and Z are the free axes.
        assert_eq!(scale_cube_color(Some(GizmoMode::ScaleXY), 0), AXIS_COLORS[0]);
        assert_eq!(scale_cube_color(Some(GizmoMode::ScaleXY), 1), yellow);
        assert_eq!(scale_cube_color(Some(GizmoMode::ScaleXY), 2), yellow);
        // Ctrl+X runs as ScaleXY but Maya highlights only the locked X cube.
        assert_eq!(scale_color_handle(GizmoMode::ScaleXY, Some(0)), GizmoMode::ScaleX);
        let locked = Some(scale_color_handle(GizmoMode::ScaleXY, Some(0)));
        assert_eq!(scale_cube_color(locked, 0), yellow);
        assert_eq!(scale_cube_color(locked, 1), AXIS_COLORS[1]);
        assert_eq!(scale_cube_color(locked, 2), AXIS_COLORS[2]);
        // Without Ctrl the direct plane drag keeps highlighting its free axes.
        assert_eq!(scale_color_handle(GizmoMode::ScaleXY, None), GizmoMode::ScaleXY);
        assert_eq!(scale_axis_index(GizmoMode::ScaleX), Some(0));
        assert_eq!(scale_axis_index(GizmoMode::ScaleXY), None);
        // Maya's saturated centre cube, and pure yellow when the centre itself is grabbed.
        assert_eq!(scale_center_color(Some(GizmoMode::ScaleX)), Color32::from_rgb(0, 255, 255));
        assert_eq!(scale_center_color(Some(GizmoMode::ScaleUniform)), yellow);
    }

    /// Maya collapses the Move gizmo to the clicked axis while the LMB is held; centre, plane,
    /// MMB and extrude drags are not affected. Edit Pivot drags with the Move manipulator, so it
    /// collapses the same way.
    #[test]
    fn move_axis_drag_soloes_the_clicked_axis() {
        let x = Some(GizmoMode::TranslateX);
        assert_eq!(move_axis_solo(Tool::Move, x, false, false), x);
        assert_eq!(move_axis_solo(Tool::Move, Some(GizmoMode::TranslateY), false, false), Some(GizmoMode::TranslateY));
        assert_eq!(move_axis_solo(Tool::Move, Some(GizmoMode::TranslateZ), false, false), Some(GizmoMode::TranslateZ));
        assert_eq!(move_axis_solo(Tool::Move, Some(GizmoMode::TranslateView), false, false), None);
        assert_eq!(move_axis_solo(Tool::Scale, Some(GizmoMode::ScaleX), false, false), None);
        assert_eq!(move_axis_solo(Tool::Move, x, true, false), None, "MMB/Shift drags use the solo path");
        assert_eq!(move_axis_solo(Tool::Move, x, false, true), None, "extrude manipulator");
    }

    /// Maya's plane drag is a different display: no arrowheads, free axes yellow, locked axis in
    /// its own colour. The clicked plane is isolated only for Move LMB drags (Edit Pivot included,
    /// since it drags with the Move manipulator).
    #[test]
    fn move_plane_drag_soloes_the_clicked_plane() {
        for h in [GizmoMode::TranslateXY, GizmoMode::TranslateXZ, GizmoMode::TranslateYZ] {
            assert_eq!(move_plane_solo(Tool::Move, Some(h), false, false), Some(h));
            assert_eq!(move_plane_solo(Tool::Move, Some(h), true, false), None);
            assert_eq!(move_plane_solo(Tool::Move, Some(h), false, true), None);
            assert_eq!(move_plane_solo(Tool::Scale, Some(h), false, false), None);
        }
        assert_eq!(move_plane_solo(Tool::Move, Some(GizmoMode::TranslateX), false, false), None);
        assert_eq!(move_plane_solo(Tool::Move, Some(GizmoMode::TranslateView), false, false), None);
    }

    /// Plane-drag lines use the normal Move arrow shaft length: inside the centre to the cone
    /// base, not the full arrow tip.
    #[test]
    fn plane_drag_lines_match_the_arrow_shaft() {
        let (start, end) = move_arrow_world(1.0, 115.0);
        assert!((start - 24.5).abs() < 1e-6, "{start}");
        assert!((end - 89.0).abs() < 1e-6, "{end}");
        let (start, end) = move_arrow_world(1.0, 23.0);
        let tip = 23.0 - MANIP_STROKE * 2.0;
        let cone = MOVE_CONE_HEIGHT.min((tip - start as f32).max(0.0) * 0.4);
        assert!((end - (tip - cone) as f64).abs() < 1e-6, "{end}");
    }

    #[test]
    fn extrude_manip_visibility_and_cap_position() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let mut p = Params::new();
        p.insert("faces".into(), serde_json::json!([0]));
        p.insert("thickness".into(), serde_json::json!(0.0));
        app.s.add_history(&id, "polyExtrudeFace", p);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        app.s.comp_mode = Some(CompMode::Face);
        app.s.comp.entry(id.clone()).or_default().f.insert(0);
        app.s.set_hilite(std::slice::from_ref(&id));
        app.inview = Some((id.clone(), 1));
        app.extrude_manip = Some((id.clone(), 1));
        app.manip_node = Some((id.clone(), 1));
        app.show_manips_tool = true;
        let t = extrude_target(&app).expect("extrude target");
        assert!((t.normal.length() - 1.0).abs() < 1e-6, "{:?}", t.normal);
        assert!(t.center.is_finite());
        // The manipulator sits on the extruded cap, not the original face.
        app.s.set_history_param(&id, 1, "localTranslateZ", serde_json::json!(2.0));
        let moved = extrude_target(&app).expect("extrude target").center - t.center;
        assert!((moved.dot(t.normal) - 2.0).abs() < 1e-6, "manip did not follow the cap: {moved:?}");

        // Selecting another object hides it but keeps the remembered node; clicking the same
        // object back restores the gizmo without T.
        let other = app.s.create_mesh("polyCube", &Params::new(), None);
        app.s.select(std::slice::from_ref(&other), SelMode::Replace);
        app.s.set_hilite(std::slice::from_ref(&other));
        assert!(extrude_target(&app).is_none());
        assert_eq!(app.extrude_manip, Some((id.clone(), 1)), "the node is remembered across selection");
        assert_eq!(app.inview, Some((id.clone(), 1)));
        app.s.set_hilite(std::slice::from_ref(&id));
        assert!(extrude_target(&app).is_some(), "reselecting the object must restore the gizmo");

        // Extrude is component-only: Object mode hides gizmo and editor, Face mode returns them.
        app.set_comp_mode(None);
        assert!(extrude_target(&app).is_none());
        assert_eq!(app.extrude_manip, Some((id.clone(), 1)), "component state survives Object mode");
        assert_eq!(app.inview, Some((id.clone(), 1)));
        app.set_comp_mode(Some(CompMode::Face));
        assert!(extrude_target(&app).is_some(), "Face mode must restore the gizmo");

        // Choosing another tool ends Show Manipulator; T can recall it later.
        app.set_tool(Tool::Rotate);
        assert!(!app.show_manips_tool);
        assert!(app.extrude_manip.is_none());
        assert!(app.inview.is_none());
    }

    #[test]
    fn extrude_manip_survives_cleared_selection() {
        // Regression: clicking empty space during Extrude cleared the object selection and the
        // manipulator pivot code unwrapped a missing lead object.
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let mut p = Params::new();
        p.insert("faces".into(), serde_json::json!([0]));
        app.s.add_history(&id, "polyExtrudeFace", p);
        app.inview = Some((id.clone(), 1));
        app.extrude_manip = Some((id, 1));
        app.show_manips_tool = true;
        app.s.select(&[], SelMode::Replace);
        let mut frame = eframe::Frame::_new_kittest();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        raw.time = Some(0.0);
        let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
        out.textures_delta.clear();
    }

    #[test]
    fn extrude_manip_recalls_without_components_and_polygon_selection_does_not_rearm() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let mut p = Params::new();
        p.insert("faces".into(), serde_json::json!([0]));
        app.s.add_history(&id, "polyExtrudeFace", p);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        app.s.comp_mode = Some(CompMode::Face);
        app.s.set_hilite(std::slice::from_ref(&id));
        // Channel Box recall: the history node shows its manipulator without a component selection.
        app.show_manips_tool = true;
        app.extrude_manip = Some((id.clone(), 1));
        app.inview = Some((id.clone(), 1));
        app.manip_node = Some((id.clone(), 1));
        assert!(extrude_target(&app).is_some(), "the history entry must recall without selected components");
        // A marquee collapses the Channel Box INPUTS entry but keeps the show armed.
        let hname = app.s.history_meta(&id, 1).expect("history node").name;
        app.panels.expanded.insert(format!("{id}:{hname}"));
        app.collapse_extrude_entry();
        assert!(!app.panels.expanded.iter().any(|k| k.starts_with(&format!("{id}:"))), "Channel Box entry must collapse");
        assert!(extrude_target(&app).is_some(), "collapsing the entry must keep the gizmo armed");
        // A single component click drops the show; a later polygon selection must not re-arm it.
        app.disarm_manip();
        app.s.comp.entry(id.clone()).or_default().f.insert(0);
        assert!(extrude_target(&app).is_none(), "a polygon selection must not re-arm Extrude");
    }

    #[test]
    fn extrude_channel_box_recall_works_in_object_mode() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let mut p = Params::new();
        p.insert("faces".into(), serde_json::json!([0]));
        app.s.add_history(&id, "polyExtrudeFace", p);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        app.show_manips_tool = true;
        app.extrude_manip = Some((id.clone(), 1));
        app.inview = Some((id.clone(), 1));
        app.manip_node = Some((id, 1));
        app.extrude_forced = false;
        assert!(extrude_target(&app).is_none(), "automatic Extrude shows are component-only");
        app.extrude_forced = true;
        assert!(extrude_target(&app).is_some(), "the Channel Box entry must recall Extrude in Object mode");
    }

    #[test]
    fn extrude_action_starts_show_manips_not_move() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        app.s.comp_mode = Some(CompMode::Face);
        app.s.comp.entry(id.clone()).or_default().f.insert(0);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        app.s.set_hilite(std::slice::from_ref(&id));
        app.action("extrude");
        assert_eq!(app.tool, Tool::Select, "Extrude leaves the Show Manipulator selection tool active");
        assert!(app.show_manips_tool, "Extrude must suppress the transform gizmo");
        assert!(app.extrude_manip.is_some(), "the new Extrude node takes the manipulator");
        assert!(!app.extrude_forced, "the new Extrude show is automatic, not an explicit recall");
        assert!(app.inview.is_some());
        assert!(extrude_target(&app).is_some());
        let hname = app.s.history_meta(&id, 1).expect("history node").name;
        assert!(app.panels.expanded.contains(&format!("{id}:{hname}")), "Ctrl+E must open the Channel Box INPUTS entry");
    }

    #[test]
    fn active_plane_is_redrawn_yellow() {
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let view = DMat4::look_at_rh(DVec3::new(0.0, 0.0, 10.0), DVec3::ZERO, DVec3::Y);
        let proj = DMat4::perspective_rh(45.0_f64.to_radians(), 1.0, 0.1, 100.0);
        let mut visuals = GizmoVisuals::default();
        visuals.highlight_color = Some(Color32::from_rgb(240, 225, 80));
        let mut g = Gizmo::new(GizmoConfig {
            view_matrix: view.into(),
            projection_matrix: proj.into(),
            viewport: Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)),
            modes: GizmoMode::all_translate(),
            mode_override: Some(GizmoMode::TranslateYZ),
            pixels_per_point: 1.0,
            visuals,
            ..Default::default()
        });
        g.update(GizmoInteraction { cursor_pos: (400.0, 300.0), hovered: true, drag_started: false, dragging: false }, &[tf]);
        let draw = g.draw();
        assert!(!draw.vertices.is_empty(), "plane highlight drew nothing");
        for c in &draw.colors {
            if c[3] < 0.1 {
                continue;
            }
            assert!(c[0] > 0.5 && c[1] > 0.4 && c[2] < 0.4, "plane highlight was not yellow: {c:?}");
        }
    }

    #[test]
    fn center_square_is_cyan_while_an_axis_or_plane_is_selected() {
        let cyan = VIEW_ROTATE_CYAN;
        // Maya's bright yellow
        let yellow = MOVE_CENTER_IDLE;
        for handle in [
            GizmoMode::TranslateX,
            GizmoMode::TranslateY,
            GizmoMode::TranslateZ,
            GizmoMode::TranslateXY,
            GizmoMode::TranslateXZ,
            GizmoMode::TranslateYZ,
        ] {
            assert_eq!(center_square_color(Some(handle)), cyan, "{handle:?} should deselect the centre");
        }
        for other in [None, Some(GizmoMode::TranslateView)] {
            assert_eq!(center_square_color(other), yellow, "{other:?} should keep the centre yellow");
        }
    }

    #[test]
    fn plane_handles_report_the_locked_axis() {
        assert_eq!(plane_lock_axis(GizmoMode::TranslateXY), Some(0));
        assert_eq!(plane_lock_axis(GizmoMode::TranslateXZ), Some(1));
        assert_eq!(plane_lock_axis(GizmoMode::TranslateYZ), Some(2));
        assert_eq!(plane_lock_axis(GizmoMode::ScaleXY), Some(0));
        assert_eq!(plane_lock_axis(GizmoMode::TranslateX), None);
    }

    #[test]
    fn solo_gizmo_draws_only_the_active_arrow() {
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let view = DMat4::look_at_rh(DVec3::new(0.0, 0.0, 10.0), DVec3::ZERO, DVec3::Y);
        let proj = DMat4::perspective_rh(45.0_f64.to_radians(), 1.0, 0.1, 100.0);
        let mut visuals = GizmoVisuals::default();
        visuals.highlight_color = Some(Color32::from_rgb(240, 225, 80));
        let mut g = Gizmo::new(GizmoConfig {
            view_matrix: view.into(),
            projection_matrix: proj.into(),
            viewport: Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)),
            modes: GizmoMode::all_translate(),
            mode_override: Some(GizmoMode::TranslateX),
            pixels_per_point: 1.0,
            visuals,
            ..Default::default()
        });
        g.update(GizmoInteraction { cursor_pos: (400.0, 300.0), hovered: true, drag_started: false, dragging: false }, &[tf]);
        let draw = g.draw();
        assert!(!draw.vertices.is_empty(), "solo gizmo drew nothing");
        for c in &draw.colors {
            if c[3] < 0.1 {
                continue;
            }
            assert!(c[0] > 0.5 && c[1] > 0.4 && c[2] < 0.4, "solo gizmo drew a non-active handle: {c:?}");
        }
    }

    /// The scale axis cube is pickable across its whole drawn shape, not just the shaft end point.
    #[test]
    fn scale_cubes_pick_from_the_whole_cube() {
        let (cv, rect) = {
            let mut s = Scene::new();
            let id = s.create_mesh("polyCube", &Params::new(), None);
            let mut vp = viewport::Viewport::new("persp");
            vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            let b = s.world_bbox(&id);
            viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
            (viewport::cam_view(&s, "persp", [800.0, 600.0]), vp.rect)
        };
        let visuals = manip_visuals(Tool::Scale, 1.0);
        let cfg = GizmoConfig {
            view_matrix: cv.view.into(),
            projection_matrix: cv.proj.into(),
            viewport: rect,
            modes: GizmoMode::all_scale(),
            orientation: GizmoOrientation::Global,
            visuals,
            ..Default::default()
        };
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let mvp = cv.view_proj();
        let scale_factor = mvp.w_axis.w as f32 / cv.proj.x_axis.x as f32 / rect.width() * 2.0;
        let end = DVec3::X * ((visuals.gizmo_size - 6.0) as f64 * scale_factor as f64);
        let p = cv.project(end, rect).expect("X scale cube on screen");
        // The old shaft-end pick stopped at 6.5 px; the cube extends further out.
        for d in [vec2(7.0, 0.0), vec2(0.0, 7.0), vec2(5.0, 5.0)] {
            assert_eq!(handle_at(&cfg, p + d, &tf), Some(GizmoMode::ScaleX), "probe {d:?}");
        }
    }

    #[test]
    fn previous_state_shows_only_the_dragged_axis() {
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateX)), vec![0]);
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateY)), vec![1]);
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateZ)), vec![2]);
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateXY)), vec![1, 2]);
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateYZ)), vec![0, 1]);
        assert_eq!(previous_state_axes(Some(GizmoMode::TranslateView)), vec![0, 1, 2]);
        assert_eq!(previous_state_axes(None), vec![0, 1, 2]);
    }

    #[test]
    fn manipulator_visibility_modifiers() {
        let mut p = crate::prefs::Prefs::default();
        assert!(!manipulator_hidden(&p, true, false, false));
        p.hide_manip_ctrl = true;
        assert!(manipulator_hidden(&p, true, false, false));
        assert!(!manipulator_hidden(&p, false, true, false));
        p.hide_manip_shift = true;
        assert!(manipulator_hidden(&p, false, true, false));
        p.hide_manip_ctrl = false;
        p.hide_manip_shift = false;
        p.hide_manip_ctrl_shift = true;
        assert!(manipulator_hidden(&p, true, true, false));
        assert!(!manipulator_hidden(&p, true, false, false));
        assert!(!manipulator_hidden(&p, true, true, true));
    }

    #[test]
    fn active_handles_are_remembered_per_mode() {
        let mut vp = VpState::default();
        vp.active_handles[mode_index(Tool::Move)] = Some(GizmoMode::TranslateX);
        vp.active_handles[mode_index(Tool::Rotate)] = Some(GizmoMode::RotateZ);
        vp.active_handles[mode_index(Tool::Scale)] = Some(GizmoMode::ScaleUniform);
        // the JS `Manip.activeAxis` reset only clears the current mode
        vp.reset_active_handle(Tool::Rotate);
        assert_eq!(vp.active_handle(Tool::Rotate), None);
        assert_eq!(vp.active_handle(Tool::Move), Some(GizmoMode::TranslateX));
        assert_eq!(vp.active_handle(Tool::Scale), Some(GizmoMode::ScaleUniform));
        assert!(is_center_handle(GizmoMode::TranslateView));
        assert!(is_center_handle(GizmoMode::RotateView));
        assert!(is_center_handle(GizmoMode::ScaleUniform));
        assert!(!is_center_handle(GizmoMode::TranslateX));
    }

    /// Shift+MMB scale uses the screen projection of the handle axis, not horizontal dx.
    #[test]
    fn scale_drag_follows_the_projected_axis() {
        let (p, q) = (Pos2::new(100.0, 100.0), Pos2::new(200.0, 100.0));
        let along = |cursor: Pos2| along_projected(p, q, p, cursor).unwrap();
        assert!((along(Pos2::new(150.0, 100.0)) - 50.0).abs() < 1e-6);
        assert!((along(Pos2::new(50.0, 100.0)) + 50.0).abs() < 1e-6);
        assert!(along(Pos2::new(100.0, 0.0)).abs() < 1e-6);
    }

    #[test]
    fn mmb_rotate_and_scale_use_middle_drag_math() {
        let s2 = 0.5f64.sqrt();
        // rotation: 90 px -> 45 degrees, premultiplied in world space (`quaternion.copy(st.quat).premultiply(q)`)
        let q = js_rotate(DQuat::IDENTITY, GizmoMode::RotateY, 90.0, None, -DVec3::Z);
        assert!((q * DVec3::X - DVec3::new(s2, 0.0, -s2)).length() < 1e-9);
        // discrete 15 degree steps
        let q = js_rotate(DQuat::IDENTITY, GizmoMode::RotateY, 20.0, Some(15.0), -DVec3::Z);
        let a = 15f64.to_radians();
        assert!((q * DVec3::X - DVec3::new(a.cos(), 0.0, -a.sin())).length() < 1e-9);
        // the view handle turns the other way around the camera axis
        let q = js_rotate(DQuat::IDENTITY, GizmoMode::RotateView, 90.0, None, -DVec3::Z);
        assert!((q * DVec3::X - DVec3::new(s2, -s2, 0.0)).length() < 1e-9);
        // scale: exp(dx * 0.01) on the freed axes (transform-gizmo's corner names are swapped)
        let s = js_scale(GizmoMode::ScaleX, 100.0, None);
        assert!((s - DVec3::new(std::f64::consts::E, 1.0, 1.0)).length() < 1e-9, "{s:?}");
        let s = js_scale(GizmoMode::ScaleXY, 100.0, None);
        assert!((s - DVec3::new(1.0, std::f64::consts::E, std::f64::consts::E)).length() < 1e-9, "{s:?}");
        let s = js_scale(GizmoMode::ScaleYZ, 100.0, None);
        assert!((s - DVec3::new(std::f64::consts::E, std::f64::consts::E, 1.0)).length() < 1e-9, "{s:?}");
        // the discrete scale step (JS default 1) rounds the factor and never goes below it
        let dx = 100.0 * 1.24f64.ln();
        assert_eq!(js_scale(GizmoMode::ScaleUniform, dx, Some(1.0)), DVec3::splat(1.0));
        let dx = 100.0 * 1.6f64.ln();
        assert_eq!(js_scale(GizmoMode::ScaleUniform, dx, Some(1.0)), DVec3::splat(2.0));
        assert_eq!(js_scale(GizmoMode::ScaleUniform, -10_000.0, Some(1.0)), DVec3::splat(1.0));
    }

    #[test]
    fn point_snap_projects_onto_the_dragged_handle() {
        let st = DVec3::ZERO;
        let sp = DVec3::new(3.0, 4.0, 5.0);
        let id = DQuat::IDENTITY;
        // single axes: slide the start pivot along that axis
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateX), DVec3::new(3.0, 0.0, 0.0));
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateY), DVec3::new(0.0, 4.0, 0.0));
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateZ), DVec3::new(0.0, 0.0, 5.0));
        // transform-gizmo's corner names: XY keeps X, XZ keeps Y, YZ keeps Z
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateXY), DVec3::new(0.0, 4.0, 5.0));
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateXZ), DVec3::new(3.0, 0.0, 5.0));
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateYZ), DVec3::new(3.0, 4.0, 0.0));
        // the centre handle takes the point itself
        assert_eq!(project_snap_point(sp, st, id, GizmoMode::TranslateView), sp);
        // object-space axes are rotated by the manipulator's start orientation
        let rot = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let a = rot * DVec3::Y;
        let p = project_snap_point(sp, st, rot, GizmoMode::TranslateY);
        assert!((p - a * sp.dot(a)).length() < 1e-9);
    }

    #[test]
    fn grid_snap_center_lands_on_the_ground_or_view_plane() {
        let s = Scene::new();
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let p = pos2(400.0, 300.0);
        let st = DVec3::new(1.3, 5.0, -2.6);
        let w = grid_snap_center(&cv, rect, st, p, p, 1.0).unwrap();
        // perspective: the centre handle slides on the ground grid (y = 0)
        assert!(w.y.abs() < 1e-9, "{w:?}");
        assert!((w.x - w.x.round()).abs() < 1e-9 && (w.z - w.z.round()).abs() < 1e-9, "{w:?}");
        // orthographic: the view plane through the start keeps the depth, snaps the other two
        let cv = viewport::cam_view(&s, "front", [800.0, 600.0]);
        assert!(cv.ortho);
        let w = grid_snap_center(&cv, rect, st, p, p, 1.0).unwrap();
        assert!((w.x - 1.0).abs() < 1e-9 && (w.y - 5.0).abs() < 1e-9 && (w.z - st.z).abs() < 1e-9, "{w:?}");
        // moving the mouse keeps the grab offset from where the start projects
        let w2 = grid_snap_center(&cv, rect, st, p + vec2(17.0, 0.0), p, 1.0).unwrap();
        assert_ne!(w2, w);
    }

    #[test]
    fn snap_point_near_has_no_radius_cap_and_includes_curves() {
        use inca_core::curves::Curve;
        let mut s = Scene::new();
        let mesh = s.create_mesh("polyCube", &Params::new(), None);
        let mut vp = viewport::Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let off = pos2(5.0, 5.0);
        let none = HashSet::new();
        let empty = std::collections::HashMap::new();
        // the cube sits near the middle of the view: with a 40 px cap the corner finds nothing,
        // during a drag (Infinity) the nearest vertex always wins
        assert!(snap_point_near(&s, &vp, &none, &cv, off, &none, &empty, 40.0).is_none());
        assert!(snap_point_near(&s, &vp, &none, &cv, off, &none, &empty, f32::INFINITY).is_some());
        // selected objects are excluded in object mode
        let mut excl = HashSet::new();
        excl.insert(mesh.clone());
        assert!(snap_point_near(&s, &vp, &none, &cv, off, &excl, &empty, f32::INFINITY).is_none());
        // every vertex can be skipped (moved components never snap to themselves)
        let verts: HashSet<u32> = (0..s.node(&mesh).unwrap().mesh().unwrap().mesh.v.len() as u32).collect();
        let mut skip = std::collections::HashMap::new();
        skip.insert(mesh, verts);
        assert!(snap_point_near(&s, &vp, &none, &cv, off, &none, &skip, f32::INFINITY).is_none());
        // curve CVs count as snap points too
        let curve = s.create_curve(Curve::new(vec![DVec3::ZERO], 1, "open", "cv"), "curve1");
        let q = cv.project(DVec3::ZERO, vp.rect).unwrap();
        let hit = snap_point_near(&s, &vp, &none, &cv, q, &none, &empty, f32::INFINITY).unwrap();
        assert!(hit.length() < 1e-9, "{hit:?}");
        assert!(s.node(&curve).is_some());
    }

    #[test]
    fn ctrl_axis_locks_to_the_other_plane() {
        // transform-gizmo names its plane handles after the corner they sit at: XY is the handle
        // between +Y/+Z (normal X, locks X), YZ is the one between +X/+Y (normal Z, locks Z).
        assert_eq!(plane_of(GizmoMode::TranslateX), GizmoMode::TranslateXY);
        assert_eq!(plane_of(GizmoMode::TranslateY), GizmoMode::TranslateXZ);
        assert_eq!(plane_of(GizmoMode::TranslateZ), GizmoMode::TranslateYZ);
        assert_eq!(plane_of(GizmoMode::ScaleX), GizmoMode::ScaleXY);
        assert_eq!(plane_of(GizmoMode::ScaleY), GizmoMode::ScaleXZ);
        assert_eq!(plane_of(GizmoMode::ScaleZ), GizmoMode::ScaleYZ);
        // planes stay planes, and the centre / rotate axes are untouched
        assert_eq!(plane_of(GizmoMode::TranslateXY), GizmoMode::TranslateXY);
        assert_eq!(plane_of(GizmoMode::TranslateXZ), GizmoMode::TranslateXZ);
        assert_eq!(plane_of(GizmoMode::TranslateYZ), GizmoMode::TranslateYZ);
        assert_eq!(plane_of(GizmoMode::TranslateView), GizmoMode::TranslateView);
        assert_eq!(plane_of(GizmoMode::RotateX), GizmoMode::RotateX);
        assert!(is_center_handle(GizmoMode::TranslateView));
        assert!(!is_center_handle(GizmoMode::TranslateX));
    }

    /// Force a plane mode (as a Ctrl+click does) and drag from the pivot; returns the translation.
    fn plane_drag(mode: GizmoMode) -> [f64; 3] {
        let (cv, rect) = {
            let mut s = Scene::new();
            let id = s.create_mesh("polyCube", &Params::new(), None);
            let mut vp = viewport::Viewport::new("persp");
            vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            let b = s.world_bbox(&id);
            viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
            (viewport::cam_view(&s, "persp", [800.0, 600.0]), vp.rect)
        };
        let q = cv.project(DVec3::ZERO, rect).unwrap();
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let mut g = Gizmo::default();
        g.update_config(GizmoConfig {
            view_matrix: cv.view.into(),
            projection_matrix: cv.proj.into(),
            viewport: rect,
            modes: GizmoMode::all_translate(),
            mode_override: Some(mode),
            orientation: GizmoOrientation::Global,
            ..Default::default()
        });
        assert!(g.update(GizmoInteraction { cursor_pos: (q.x, q.y), hovered: true, drag_started: true, dragging: true }, std::slice::from_ref(&tf)).is_some());
        let (_, out) = g.update(GizmoInteraction { cursor_pos: (q.x + 40.0, q.y + 12.0), hovered: true, drag_started: false, dragging: true }, std::slice::from_ref(&tf)).unwrap();
        let t = out[0].translation;
        [t.x, t.y, t.z]
    }

    #[test]
    fn forced_plane_override_drags_the_plane_not_the_handle_under_the_cursor() {
        // Ctrl on X locks X: the forced drag must keep X fixed even though the press is elsewhere
        for (mode, keep) in [
            (plane_of(GizmoMode::TranslateX), 0),
            (plane_of(GizmoMode::TranslateY), 1),
            (plane_of(GizmoMode::TranslateZ), 2),
        ] {
            let t = plane_drag(mode);
            assert!(t[keep].abs() < 1e-9, "{mode:?} must keep axis {keep} fixed: {t:?}");
            assert!(t.iter().enumerate().any(|(i, v)| i != keep && v.abs() > 1e-6), "{mode:?} did not move: {t:?}");
        }
    }

    /// A selected 6-unit cube framed in an 800 x 600 persp view: (scene, cube, viewport, camera).
    fn pivot_scene() -> (Scene, String, viewport::Viewport, CamView) {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        for a in ["sx", "sy", "sz"] {
            s.set_attr_f(&id, a, 6.0);
        }
        s.select(std::slice::from_ref(&id), SelMode::Replace);
        let mut vp = viewport::Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let b = s.world_bbox(&id);
        viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        (s, id, vp, cv)
    }

    /// The cube corner nearest the camera, and one of its edges and faces, in world space.
    fn front_corner(s: &Scene, id: &str, cv: &CamView) -> (u32, (u32, u32), usize) {
        let pm = s.mesh_world(id).unwrap();
        let v = (0..pm.v.len()).min_by(|&a, &b| pm.v[a].distance(cv.eye).total_cmp(&pm.v[b].distance(cv.eye))).unwrap() as u32;
        let t = pm.topo();
        let e = *t.edges.iter().find(|(a, b)| *a == v || *b == v).unwrap();
        let f = (0..pm.f.len()).find(|&f| pm.f[f].contains(&v)).unwrap();
        (v, e, f)
    }

    /// Edit Pivot snaps to the vertex, edge midpoint or face centre under the cursor (#Maya D).
    #[test]
    fn edit_pivot_modifiers_name_the_snap() {
        use crate::icons::PivotCursor as C;
        use GizmoMode as M;
        let m = |ctrl, shift| egui::Modifiers { ctrl, shift, ..egui::Modifiers::NONE };
        assert_eq!(pivot_cursor_mode(&m(false, false), None), C::Align);
        assert_eq!(pivot_cursor_mode(&m(true, false), None), C::Orient);
        assert_eq!(pivot_cursor_mode(&m(false, true), None), C::Pos);
        assert_eq!(pivot_cursor_mode(&m(true, true), None), C::AimX);
        // the selected handle narrows Shift to an axis or a plane...
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateX)), C::PosX);
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateY)), C::PosY);
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateZ)), C::PosZ);
        // ...and Ctrl+Shift to the axis that aims (center aims X, as in Maya)
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateXY)), C::PosYZ);
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateXZ)), C::PosXZ);
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::TranslateYZ)), C::PosXY);
        // a rotation ring has no plane to slide in: it keeps the plain pos cursor
        assert_eq!(pivot_cursor_mode(&m(false, true), Some(M::RotateY)), C::Pos);
        assert_eq!(pivot_cursor_mode(&m(true, true), Some(M::RotateY)), C::AimY);
        assert_eq!(pivot_cursor_mode(&m(true, true), Some(M::TranslateZ)), C::AimZ);
        assert_eq!(pivot_cursor_mode(&m(true, true), Some(M::TranslateView)), C::AimX);
        // pos x / pos xy slide along the pivot's own axes only
        let frame = DQuat::IDENTITY;
        let p = DVec3::new(1.0, 2.0, 3.0);
        assert!(constrained_point(DVec3::ZERO, p, frame, &[0]).distance(DVec3::new(1.0, 0.0, 0.0)) < 1e-9);
        assert!(constrained_point(DVec3::ZERO, p, frame, &[0, 1]).distance(DVec3::new(1.0, 2.0, 0.0)) < 1e-9);
        assert!(constrained_point(DVec3::ZERO, p, frame, &[0, 1, 2]).distance(p) < 1e-9);
        let q = DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
        assert!(constrained_point(DVec3::ZERO, DVec3::NEG_Z, q, &[0]).distance(DVec3::NEG_Z) < 1e-9);
        // aim turns the pivot as little as it can, so the other axes keep their roll
        let q = aim_frame(q, 1, DVec3::X).unwrap();
        assert!((q * DVec3::Y).distance(DVec3::X) < 1e-9);
        assert!((q * DVec3::X).distance(DVec3::NEG_Z) < 1e-9, "the rest of the roll is kept");
    }

    #[test]
    fn pivot_snap_targets_vertex_edge_and_face() {
        let (s, id, vp, cv) = pivot_scene();
        let mut cache = viewport::MeshCache::default();
        let pm = s.mesh_world(&id).unwrap();
        let (v, (a, b), f) = front_corner(&s, &id, &cv);
        let objs = [id.clone()];
        // on the corner: the vertex
        let p = cv.project(pm.v[v as usize], vp.rect).unwrap();
        let t = pivot_snap_target(&s, &vp, &mut cache, &cv, p, &objs).unwrap();
        assert_eq!(t.comp, Comp::V(v));
        assert!(t.point.distance(pm.v[v as usize]) < 1e-9);
        // halfway along one of its edges: the edge, snapping to its midpoint
        let mid = (pm.v[a as usize] + pm.v[b as usize]) * 0.5;
        let p = cv.project(mid, vp.rect).unwrap();
        let t = pivot_snap_target(&s, &vp, &mut cache, &cv, p, &objs).unwrap();
        assert!(matches!(t.comp, Comp::E(x, y) if (x, y) == (a, b) || (x, y) == (b, a)), "{:?}", t.comp);
        assert!(t.point.distance(mid) < 1e-9);
        // a face centre: the face, snapping to its centre
        let c = pm.face_center(f);
        let p = cv.project(c, vp.rect).unwrap();
        let t = pivot_snap_target(&s, &vp, &mut cache, &cv, p, &objs).unwrap();
        assert_eq!(t.comp, Comp::F(f));
        assert!(t.point.distance(c) < 1e-9);
        // empty space and unselected meshes give nothing
        assert!(pivot_snap_target(&s, &vp, &mut cache, &cv, pos2(5.0, 5.0), &objs).is_none());
        assert!(pivot_snap_target(&s, &vp, &mut cache, &cv, p, &[]).is_none());
    }

    /// The pivot frame a component gives follows Maya: X along a face normal, an edge, or a
    /// vertex normal.
    #[test]
    fn component_frame_follows_mayas_axes() {
        let pm = inca_core::primitives::generate("polyCube", &serde_json::Map::new()).unwrap();
        let axes = |q: DQuat| (q * DVec3::X, q * DVec3::Y, q * DVec3::Z);
        let orthonormal = |q: DQuat| {
            let (x, y, z) = axes(q);
            assert!(x.dot(y).abs() < 1e-9 && (x.cross(y) - z).length() < 1e-9, "not a right-handed frame");
        };
        // a face: X along its normal, Y in the face
        let top = (0..pm.f.len()).find(|&f| pm.face_normal(f).normalize().dot(DVec3::Y) > 0.99).unwrap();
        let q = component_frame(&pm, &Comp::F(top));
        orthonormal(q);
        assert!(axes(q).0.distance(DVec3::Y) < 1e-9);
        assert!(axes(q).1.dot(DVec3::Y).abs() < 1e-9);
        // an edge: X between its two faces, Y along the edge
        let t = pm.topo();
        let (e, &(a, b)) = t.edges.iter().enumerate().find(|(_, &(a, b))| (pm.v[b as usize] - pm.v[a as usize]).normalize().dot(DVec3::X).abs() > 0.99).unwrap();
        let q = component_frame(&pm, &Comp::E(a, b));
        orthonormal(q);
        let bis: DVec3 = t.edge_faces[e].iter().map(|&f| pm.face_normal(f).normalize()).sum::<DVec3>().normalize();
        assert!(axes(q).0.distance(bis) < 1e-9, "X should be the faces' bisector");
        assert!(axes(q).1.dot(DVec3::X).abs() > 1.0 - 1e-9, "Y should run along the edge");
        // a corner: X along its normal (the diagonal), Y anchored to world -Z
        let v = pm.v.iter().position(|p| p.x > 0.0 && p.y > 0.0 && p.z > 0.0).unwrap() as u32;
        let q = component_frame(&pm, &Comp::V(v));
        orthonormal(q);
        let x = DVec3::ONE.normalize();
        assert!(axes(q).0.distance(x) < 1e-9);
        let y = (DVec3::NEG_Z - x * DVec3::NEG_Z.dot(x)).normalize();
        assert!(axes(q).1.distance(y) < 1e-9, "vertex roll should not depend on the edge order");
        // the numbers Maya 2020 itself reports for that corner (manipPivot -q -orientation)
        assert!(axes(q).1.distance(DVec3::new(0.4082483, 0.4082483, -0.8164966)) < 1e-6);
        assert!(axes(q).2.distance(DVec3::new(-0.7071068, 0.7071068, 0.0)) < 1e-6);
        // Maya's vertical edge at +X/+Z: X between its faces, Y up the edge
        let e = t
            .edges
            .iter()
            .position(|&(a, b)| {
                let (pa, pb) = (pm.v[a as usize], pm.v[b as usize]);
                (pa.x - pb.x).abs() < 1e-9 && (pa.z - pb.z).abs() < 1e-9 && pa.x > 0.0 && pa.z > 0.0
            })
            .unwrap();
        let (a, b) = t.edges[e];
        let q = component_frame(&pm, &Comp::E(a, b));
        assert!((axes(q).0 - DVec3::new(0.7071068, 0.0, 0.7071068)).length() < 1e-6, "X between the faces: {:?}", axes(q).0);
        assert!(axes(q).1.distance(DVec3::Y) < 1e-6, "Y runs up the edge: {:?}", axes(q).1);
    }

    /// Maya's Edit Pivot marking menu: the items in place, the toggles, pin, resets and Exit.
    #[test]
    fn pivot_menu_items_and_actions() {
        use crate::marking::PivotAct as P;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        let other = app.s.create_mesh("polySphere", &Params::new(), None);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        app.pivot_mode = true;
        let (radial, list) = crate::marking::pivot_menu_items(&app);
        let at = |d: &str| radial.iter().find(|(k, _)| *k == d).map(|(_, i)| (i.label.clone(), i.check, i.enabled)).unwrap();
        assert_eq!(at("N"), ("Pin Component Pivot".into(), Some(false), false), "pin needs a custom pivot");
        assert_eq!(at("NW"), ("Snap Pivot Orientation".into(), Some(true), true));
        assert_eq!(at("NE"), ("Snap Pivot Position".into(), Some(true), true));
        assert_eq!(at("W"), ("Show Orientation Handle".into(), Some(true), true));
        assert_eq!(at("E").0, "Exit");
        assert_eq!(at("SW").0, "Reset Pivot Orientation");
        assert_eq!(at("SE").0, "Reset Pivot Position");
        assert_eq!(at("S").0, "Reset Pivot");
        let bake = list[0].as_ref().unwrap();
        assert_eq!((bake.label.as_str(), bake.check), ("Bake Pivot Orientation", Some(false)));
        // toggles
        for (a, get) in [(P::SnapPosition, (|a: &IncaApp| a.pivot_edit.snap_position) as fn(&IncaApp) -> bool), (P::SnapOrientation, |a| a.pivot_edit.snap_orientation), (P::ShowOrientationHandle, |a| a.pivot_edit.show_orientation_handle), (P::BakeOrientation, |a| a.pivot_edit.bake_orientation)] {
            let before = get(&app);
            pivot_menu_action(&mut app, a);
            assert_eq!(get(&app), !before, "{a:?}");
            pivot_menu_action(&mut app, a);
        }
        // a custom orientation belongs to its selection, unless pinned
        let q = DQuat::from_rotation_z(0.7);
        commit_pivot_orientation(&mut app, q);
        assert_eq!(custom_pivot_orientation(&app), Some(q.normalize()));
        assert!(crate::marking::pivot_menu_items(&app).0[0].1.enabled, "pin is available now");
        app.s.select(std::slice::from_ref(&other), SelMode::Replace);
        assert_eq!(custom_pivot_orientation(&app), None, "another selection has its own pivot");
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        pivot_menu_action(&mut app, P::PinComponentPivot);
        app.s.select(std::slice::from_ref(&other), SelMode::Replace);
        assert!(custom_pivot_orientation(&app).is_some(), "a pinned pivot survives a selection change");
        pivot_menu_action(&mut app, P::PinComponentPivot);
        assert_eq!(custom_pivot_orientation(&app), None, "unpinning resets the custom pivot");
        // resets: orientation, position (to the bounding-box centre), both
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        commit_pivot_orientation(&mut app, q);
        pivot_menu_action(&mut app, P::ResetOrientation);
        assert_eq!(custom_pivot_orientation(&app), None);
        app.s.set_pivot_world(&id, DVec3::new(2.0, 1.0, -3.0));
        pivot_menu_action(&mut app, P::ResetPosition);
        assert!(app.s.world_pivot(&id).distance(app.s.world_bbox(&id).center()) < 1e-9);
        app.s.set_pivot_world(&id, DVec3::new(2.0, 1.0, -3.0));
        commit_pivot_orientation(&mut app, q);
        pivot_menu_action(&mut app, P::Reset);
        assert!(app.s.world_pivot(&id).distance(app.s.world_bbox(&id).center()) < 1e-9);
        assert_eq!(custom_pivot_orientation(&app), None);
        pivot_menu_action(&mut app, P::Exit);
        assert!(!app.pivot_mode);
    }

    /// The custom pivot orientation is part of the undo snapshot: orientation-ring drags are
    /// undoable, not just position/bake edits.
    #[test]
    fn pivot_orientation_is_undoable() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        let q1 = DQuat::from_rotation_z(0.4).normalize();
        let q2 = DQuat::from_rotation_x(0.9).normalize();
        set_custom_pivot_orientation(&mut app, q1);
        app.s.checkpoint("pivot");
        set_custom_pivot_orientation(&mut app, q2);
        assert_eq!(custom_pivot_orientation(&app), Some(q2));
        app.s.undo();
        assert_eq!(custom_pivot_orientation(&app), Some(q1));
        app.s.redo();
        assert_eq!(custom_pivot_orientation(&app), Some(q2));
    }

    /// Bake Pivot Orientation writes the orientation into rotateAxis / rotate: the object's axes
    /// take it, the object does not move, and one undo puts the channels back.
    #[test]
    fn baked_pivot_orientation_turns_the_axes_not_the_object() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &Params::new(), None);
        for (a, v) in [("rx", 15.0), ("ry", 40.0), ("tx", 2.0)] {
            app.s.set_attr_f(&id, a, v);
        }
        app.s.select(std::slice::from_ref(&id), SelMode::Replace);
        let before = app.s.world_matrix(&id);
        let xf0 = (app.s.nodes[&id].xf.ra, app.s.nodes[&id].xf.r);
        app.pivot_edit.bake_orientation = true;
        let q = DQuat::from_euler(glam::EulerRot::XYZ, 0.4, 1.0, -0.6);
        commit_pivot_orientation(&mut app, q);
        assert!(app.s.world_matrix(&id).abs_diff_eq(before, 1e-6), "the object must not move");
        assert!(app.s.axis_frame(&id).dot(q).abs() > 1.0 - 1e-6, "its axes take the orientation");
        assert!(custom_pivot_orientation(&app).is_some_and(|c| c.dot(q).abs() > 1.0 - 1e-9), "the manipulator keeps showing it, also in World space");
        app.s.undo();
        assert_eq!((app.s.nodes[&id].xf.ra, app.s.nodes[&id].xf.r), xf0, "undo restores the channels");
        app.s.redo();

        // picking World / Object in the tool settings drops the custom orientation
        app.set_space_world(Tool::Move, true);
        assert_eq!(custom_pivot_orientation(&app), None);

        // turning Bake on bakes the custom orientation that is already there
        app.pivot_edit.bake_orientation = false;
        let q2 = DQuat::from_euler(glam::EulerRot::XYZ, -0.3, 0.2, 0.9);
        commit_pivot_orientation(&mut app, q2);
        let before = app.s.world_matrix(&id);
        pivot_menu_action(&mut app, crate::marking::PivotAct::BakeOrientation);
        assert!(app.s.axis_frame(&id).dot(q2).abs() > 1.0 - 1e-6, "the existing orientation is baked");
        assert!(app.s.world_matrix(&id).abs_diff_eq(before, 1e-6));

        // a locked, limited or keyed rotate would not hold the compensation: no bake, a warning
        for fix in ["lock", "limit", "key"] {
            let c = app.s.create_mesh("polyCube", &Params::new(), None);
            app.s.set_attr_f(&c, "ry", 30.0);
            match fix {
                "lock" => {
                    app.s.nodes.get_mut(&c).unwrap().locks.insert("rotateY".into(), serde_json::json!(true));
                }
                "limit" => app.s.nodes.get_mut(&c).unwrap().xf.lim.rotate.on = true,
                _ => {
                    app.run_mel("key", &format!("setKeyframe -at rotateY {};", app.s.name_of(&c))).unwrap();
                }
            }
            app.s.select(std::slice::from_ref(&c), SelMode::Replace);
            let (before, xf) = (app.s.world_matrix(&c), (app.s.nodes[&c].xf.ra, app.s.nodes[&c].xf.r));
            bake_pivot_orientation(&mut app, q);
            assert_eq!((app.s.nodes[&c].xf.ra, app.s.nodes[&c].xf.r), xf, "{fix}: channels untouched");
            assert!(app.s.world_matrix(&c).abs_diff_eq(before, 1e-9), "{fix}: the object does not turn");
            assert!(app.last_result.contains("not baked"), "{fix}: {}", app.last_result);
            assert!(custom_pivot_orientation(&app).is_some(), "{fix}: still shown as a custom orientation");
        }
    }

    /// In Edit Pivot mode a click on a component moves the pivot there (one undo step) and keeps
    /// the selection; the object itself does not move.
    #[test]
    fn pivot_mode_click_snaps_the_pivot_and_keeps_the_selection() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let (s, id, vp, cv) = pivot_scene();
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Move;
        app.pivot_mode = true;
        let pm = app.s.mesh_world(&id).unwrap();
        // a front corner well away from the manipulator at the pivot (a click on a handle
        // rightly goes to the handle)
        let centre = cv.project(DVec3::ZERO, vp.rect).unwrap();
        let corner = pm
            .v
            .iter()
            .copied()
            .filter(|v| v.distance(cv.eye) < cv.eye.length())
            .max_by(|a, b| cv.project(*a, vp.rect).unwrap().distance(centre).total_cmp(&cv.project(*b, vp.rect).unwrap().distance(centre)))
            .unwrap();
        let p = cv.project(corner, vp.rect).unwrap();
        assert!(p.distance(centre) > MANIP_SIZE + 20.0, "test corner too close to the manipulator");
        let before_t = app.s.world_matrix(&id);
        let rect = vp.rect;
        // click at `p` with `modifiers`, starting at time `t0`; true if gizmo() took the click
        let click = |app: &mut IncaApp, modifiers: egui::Modifiers, t0: f64| -> bool {
            let mut used = false;
            for (i, events) in [
                vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(p)],
                vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers }],
                vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers }],
                vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
            ]
            .into_iter()
            .enumerate()
            {
                let mut raw = egui::RawInput::default();
                raw.screen_rect = Some(rect);
                raw.time = Some(t0 + i as f64 * 0.05);
                raw.events = events;
                let mut out = ctx.run_ui(raw, |ui| {
                    let resp = ui.interact(rect, egui::Id::new("pivot snap test"), Sense::click_and_drag());
                    let painter = ui.painter().clone();
                    // the viewport skips click-selection when gizmo() takes the click
                    used |= gizmo(app, ui, idx, &resp, &cv, &painter, true) && resp.clicked();
                });
                out.textures_delta.clear();
            }
            used
        };
        // Maya's Edit Pivot modifiers: Ctrl orients, Shift moves, Ctrl+Shift aims X, plain aligns.
        let target = pivot_snap_target(&app.s, &app.vps[idx], &mut app.mesh_cache, &cv, p, std::slice::from_ref(&id)).unwrap();
        let ori = |app: &IncaApp| custom_pivot_orientation(app);
        // Ctrl: the pivot turns to the component's frame but stays where it is
        assert!(click(&mut app, egui::Modifiers::CTRL, 0.0), "Ctrl+click snaps the orientation");
        assert!(app.s.world_pivot(&id).distance(DVec3::ZERO) < 1e-9, "Ctrl+click keeps the pivot position");
        assert!(ori(&app).is_some_and(|c| c.dot(target.frame).abs() > 1.0 - 1e-6), "Ctrl+click gives the component frame");
        assert!(app.s.world_matrix(&id).abs_diff_eq(before_t, 1e-9), "the object must not move");
        app.s.undo();
        assert!(ori(&app).is_none(), "undo drops the snapped orientation");
        // Shift: the pivot moves, the orientation stays as it was
        assert!(click(&mut app, egui::Modifiers::SHIFT, 1.0), "Shift+click snaps the position");
        assert!(app.s.world_pivot(&id).distance(target.point) < 1e-5, "pivot {} should be at {}", app.s.world_pivot(&id), target.point);
        assert!(ori(&app).is_none(), "Shift+click keeps the orientation");
        app.s.undo();
        // Ctrl+Shift: X aims at the component from the pivot
        let both = egui::Modifiers { ctrl: true, shift: true, ..egui::Modifiers::NONE };
        assert!(click(&mut app, both, 2.0), "Ctrl+Shift+click aims the pivot");
        assert!(app.s.world_pivot(&id).distance(DVec3::ZERO) < 1e-9, "aim keeps the pivot position");
        let x = ori(&app).expect("aim sets an orientation") * DVec3::X;
        assert!(x.dot(target.point.normalize()) > 1.0 - 1e-6, "X should aim at the component");
        app.s.undo();
        // a plain click aligns both, and gizmo() takes it so the selection code never runs
        assert!(click(&mut app, egui::Modifiers::NONE, 3.0), "the snap click must be consumed");
        assert!(app.s.world_pivot(&id).distance(corner) < 1e-5, "pivot {} should be at {corner}", app.s.world_pivot(&id));
        assert!(ori(&app).is_some_and(|c| c.dot(target.frame).abs() > 1.0 - 1e-6), "plain click also orients");
        assert_eq!(app.s.sel, vec![id.clone()]);
        assert!(app.s.world_matrix(&id).abs_diff_eq(before_t, 1e-9), "the object must not move");
        app.s.undo();
        assert!(app.s.world_pivot(&id).distance(DVec3::ZERO) < 1e-9, "undo restores the pivot");
        assert!(ori(&app).is_none(), "undo restores the orientation too");
    }

    #[test]
    fn pivot_mode_drag_is_undoable() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let (s, id, vp, cv) = pivot_scene();
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Move;
        app.pivot_mode = true;
        let rect = vp.rect;
        let c = cv.project(DVec3::ZERO, rect).unwrap();
        let end = c + vec2(35.0, 0.0);
        let mut run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("pivot drag test"), Sense::click_and_drag());
                let painter = ui.painter().clone();
                gizmo(app, ui, idx, &resp, &cv, &painter, true);
            });
            out.textures_delta.clear();
        };
        run(&mut app, vec![egui::Event::PointerMoved(c)], 0.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], 0.1);
        run(&mut app, vec![egui::Event::PointerMoved(end)], 0.2);
        run(&mut app, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], 0.3);
        assert!(app.s.world_pivot(&id).distance(DVec3::ZERO) > 1e-3, "pivot drag did not move the pivot");
        assert_eq!(app.s.undo_stack.back().map(|s| s.label.as_str()), Some("pivot"));
        app.s.undo();
        assert!(app.s.world_pivot(&id).distance(DVec3::ZERO) < 1e-9, "undo did not restore the pivot");
    }

    /// Edit Pivot in component mode: the gizmo sits on the component pivot and dragging it
    /// moves the pivot, not the selected vertices.
    #[test]
    fn component_edit_pivot_drags_the_pivot_not_the_mesh() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let (mut s, id, vp, cv) = pivot_scene();
        s.select(&[], SelMode::Replace);
        s.comp_mode = Some(CompMode::Vertex);
        s.hilite = vec![id.clone()];
        let pm = s.mesh_world(&id).unwrap();
        let vi = (0..pm.v.len()).min_by(|&a, &b| pm.v[a].distance(cv.eye).total_cmp(&pm.v[b].distance(cv.eye))).unwrap() as u32;
        let p0 = pm.v[vi as usize];
        let mut cs = inca_core::scene::CompSel::default();
        cs.v.insert(vi);
        s.comp.insert(id.clone(), cs);
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Move;
        app.set_pivot_mode(true);
        assert!(app.pivot_mode && app.s.comp_pivot.is_none(), "starts on the component selection");
        let rect = vp.rect;
        let c = cv.project(p0, rect).unwrap();
        let end = c + vec2(35.0, 0.0);
        let mut run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("component pivot drag test"), Sense::click_and_drag());
                let painter = ui.painter().clone();
                gizmo(app, ui, idx, &resp, &cv, &painter, true);
            });
            out.textures_delta.clear();
        };
        run(&mut app, vec![egui::Event::PointerMoved(c)], 0.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], 0.1);
        run(&mut app, vec![egui::Event::PointerMoved(end)], 0.2);
        run(&mut app, vec![egui::Event::PointerButton { pos: end, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], 0.3);
        let cp = app.s.comp_pivot.expect("dragging the gizmo sets the component pivot");
        assert!(cp.pos.distance(p0) > 1e-3, "the pivot follows the drag");
        assert!((app.s.mesh_world(&id).unwrap().v[vi as usize] - p0).length() < 1e-9, "the mesh must not move");
        app.end_pivot_mode_on_deselect();
        assert_eq!(app.s.comp_pivot, Some(cp), "a frame tick keeps the pivot while the component selection is unchanged");
        assert_eq!(app.s.undo_stack.back().map(|s| s.label.as_str()), Some("pivot"), "the pivot drag is one undo step");
        app.s.undo();
        assert!(app.s.comp_pivot.is_none(), "undo returns to the pre-drag component pivot");
        assert!((app.s.mesh_world(&id).unwrap().v[vi as usize] - p0).length() < 1e-9, "undo must not move the mesh either");
        app.s.redo();
        assert_eq!(app.s.comp_pivot, Some(cp), "redo restores the moved component pivot");
        app.set_pivot_mode(false);
        assert_eq!(app.s.comp_pivot, Some(cp), "leaving Edit Pivot keeps the component pivot, as in Object mode");
        // Unpinned: choosing a different component resets the custom pivot (Maya).
        let other = (vi as usize + 1) % app.s.mesh_world(&id).unwrap().v.len();
        app.s.comp.get_mut(&id).unwrap().v.insert(other as u32);
        app.end_pivot_mode_on_deselect();
        assert!(app.s.comp_pivot.is_none(), "a different component resets the unpinned pivot");
        // Pinned: the same selection change keeps it.
        app.pivot_edit.pinned = true;
        app.s.comp_pivot = Some(cp);
        app.s.comp_pivot_sel = Some(app.component_sel_key());
        app.s.comp.get_mut(&id).unwrap().v.remove(&(other as u32));
        app.end_pivot_mode_on_deselect();
        assert_eq!(app.s.comp_pivot, Some(cp), "Pin Component Pivot keeps it across component changes");
    }

    /// Maya's Shift+double-click face loop and Ctrl+double-click deselection, through the
    /// viewport input path (the click selection before the double-click included).
    #[test]
    fn shift_and_ctrl_double_click_select_face_loops() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let mut s = Scene::new();
        let mut p = Params::new();
        p.insert("subdivisionsWidth".into(), serde_json::json!(4));
        p.insert("subdivisionsHeight".into(), serde_json::json!(4));
        let id = s.create_mesh("polyPlane", &p, None);
        s.select(std::slice::from_ref(&id), SelMode::Replace);
        s.set_comp_mode(Some(CompMode::Face));
        let mut cs = inca_core::scene::CompSel::default();
        cs.f.insert(5);
        s.comp.insert(id.clone(), cs);
        let mut vp = viewport::Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let b = s.world_bbox(&id);
        viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let p6 = cv.project(s.mesh_world(&id).unwrap().face_center(6), vp.rect).unwrap();
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Move;
        let rect = vp.rect;
        let run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("face loop double click test"), Sense::click_and_drag());
                let painter = ui.painter().clone();
                interact(app, ui, idx, &resp, &cv, &painter);
            });
            out.textures_delta.clear();
        };
        let shift = egui::Modifiers { shift: true, ..egui::Modifiers::NONE };
        run(&mut app, vec![egui::Event::ModifiersChanged(shift), egui::Event::PointerMoved(p6)], 0.0);
        for (t, pressed) in [(0.1, true), (0.12, false), (0.2, true), (0.22, false)] {
            run(&mut app, vec![egui::Event::PointerButton { pos: p6, button: egui::PointerButton::Primary, pressed, modifiers: shift }], t);
        }
        let faces: Vec<usize> = app.s.comp_sel(&id).f.iter().copied().collect();
        assert_eq!(faces, vec![4, 5, 6, 7], "Shift+double-click must select the face loop");
        let ctrl = egui::Modifiers { ctrl: true, ..egui::Modifiers::NONE };
        run(&mut app, vec![egui::Event::ModifiersChanged(ctrl), egui::Event::PointerMoved(p6)], 1.0);
        for (t, pressed) in [(1.1, true), (1.12, false), (1.2, true), (1.22, false)] {
            run(&mut app, vec![egui::Event::PointerButton { pos: p6, button: egui::PointerButton::Primary, pressed, modifiers: ctrl }], t);
        }
        assert!(app.s.comp_sel(&id).f.is_empty(), "Ctrl+double-click must deselect the face loop, got {:?}", app.s.comp_sel(&id).f);
        // A little hand movement between the clicks still counts as a double-click (Maya).
        let mut cs = inca_core::scene::CompSel::default();
        cs.f.insert(5);
        app.s.comp.insert(id.clone(), cs);
        app.face_loop_click = None;
        let p6b = p6 + vec2(10.0, 0.0);
        run(&mut app, vec![egui::Event::ModifiersChanged(shift), egui::Event::PointerMoved(p6)], 2.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: p6, button: egui::PointerButton::Primary, pressed: true, modifiers: shift }], 2.1);
        run(&mut app, vec![egui::Event::PointerButton { pos: p6, button: egui::PointerButton::Primary, pressed: false, modifiers: shift }], 2.12);
        run(&mut app, vec![egui::Event::PointerMoved(p6b)], 2.2);
        run(&mut app, vec![egui::Event::PointerButton { pos: p6b, button: egui::PointerButton::Primary, pressed: true, modifiers: shift }], 2.3);
        run(&mut app, vec![egui::Event::PointerButton { pos: p6b, button: egui::PointerButton::Primary, pressed: false, modifiers: shift }], 2.32);
        let faces: Vec<usize> = app.s.comp_sel(&id).f.iter().copied().collect();
        assert_eq!(faces, vec![4, 5, 6, 7], "10 px of hand movement between clicks must still select the loop");
    }

    /// A released press must not keep driving the pressed-handle drawing. It used to stay set
    /// and made any later LMB press - Alt+LMB tumble included - look like a click on that handle.
    #[test]
    fn scale_press_does_not_outlive_its_button() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let (s, _id, vp, cv) = pivot_scene();
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Scale;
        let rect = vp.rect;
        let c = cv.project(DVec3::ZERO, rect).unwrap();
        let mut run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("scale press test"), Sense::click_and_drag());
                let painter = ui.painter().clone();
                gizmo(app, ui, idx, &resp, &cv, &painter, true);
            });
            out.textures_delta.clear();
        };
        run(&mut app, vec![egui::Event::PointerMoved(c)], 0.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], 0.1);
        assert!(app.vp_state.press_handle.is_some(), "test setup: the press lands on a handle");
        run(&mut app, vec![egui::Event::PointerButton { pos: c, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }], 0.2);
        assert_eq!(app.vp_state.press_handle, None, "a released press must not be reused by a later drag");
    }

    /// Alt held during an LMB marquee freezes its shape and moves it; releasing Alt while the
    /// button is still down resumes drawing. Releasing the button fires and removes the box.
    /// Without Alt the marquee stays one-shot (no box is left on screen).
    #[test]
    fn alt_toggles_the_marquee_move_and_draw() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = IncaApp::new(&cc);
        let (mut s, id, vp, cv) = pivot_scene();
        s.select(&[], SelMode::Replace);
        app.s = s;
        let idx = app.active_vp;
        app.vps[idx].camera = vp.camera.clone();
        app.vps[idx].rect = vp.rect;
        app.tool = Tool::Select;
        let rect = vp.rect;
        let none = egui::Modifiers::NONE;
        let run = |app: &mut IncaApp, events: Vec<egui::Event>, t: f64| {
            let mut raw = egui::RawInput::default();
            raw.screen_rect = Some(rect);
            raw.time = Some(t);
            raw.events = events;
            let mut out = ctx.run_ui(raw, |ui| {
                let resp = ui.interact(rect, egui::Id::new("marquee drag test"), Sense::click_and_drag());
                let painter = ui.painter().clone();
                interact(app, ui, idx, &resp, &cv, &painter);
            });
            out.textures_delta.clear();
        };
        let a = pos2(5.0, 5.0);
        let b = pos2(rect.max.x - 5.0, rect.max.y - 5.0);
        let alt = egui::Modifiers { alt: true, ..egui::Modifiers::NONE };
        run(&mut app, vec![egui::Event::PointerMoved(a)], 0.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: none }], 0.1);
        run(&mut app, vec![egui::Event::PointerMoved(b)], 0.2);
        // Alt arrives with the button still held: the box locks at its current shape.
        run(&mut app, vec![egui::Event::ModifiersChanged(alt)], 0.3);
        let m = app.vp_state.marquee.as_ref().expect("the drag is still live");
        assert_eq!(m.move_from, Some(b), "Alt locked the box");
        assert_eq!(Rect::from_two_pos(m.start, m.end), Rect::from_two_pos(a, b));

        // the held button now moves the whole box, anywhere on screen
        let drop = b + vec2(1000.0, 1000.0);
        run(&mut app, vec![egui::Event::PointerMoved(drop)], 0.4);
        let m = app.vp_state.marquee.as_ref().expect("the box is still being moved");
        assert_eq!(m.start, a + (drop - b), "Alt-drag moved the box's start corner");
        assert_eq!(m.end, b + (drop - b), "moving the box keeps its shape");
        assert!(app.vp_state.nav.is_none(), "Alt moved the box instead of navigating");

        // Alt released with the button still held: the box draws again from the moved start.
        run(&mut app, vec![egui::Event::ModifiersChanged(none)], 0.5);
        let m = app.vp_state.marquee.as_ref().expect("the drag is still live");
        assert!(m.move_from.is_none(), "releasing Alt unfreezes the box");
        let resume = b;
        run(&mut app, vec![egui::Event::PointerMoved(resume)], 0.6);
        let m = app.vp_state.marquee.as_ref().expect("the box is drawing again");
        assert_eq!(m.start, a + (drop - b), "the moved start corner stays put");
        assert_eq!(m.end, resume, "the box follows the pointer again");

        run(&mut app, vec![egui::Event::PointerButton { pos: resume, button: egui::PointerButton::Primary, pressed: false, modifiers: none }], 0.7);
        assert!(app.vp_state.marquee.is_none(), "releasing fires the selection and removes the box");
        assert!(app.s.sel.is_empty(), "the selection fired at the resumed position, off the cube");

        // Back to one-shot behaviour: a plain drag selects on release and leaves no box behind.
        run(&mut app, vec![egui::Event::PointerMoved(a)], 0.8);
        run(&mut app, vec![egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: none }], 0.9);
        run(&mut app, vec![egui::Event::PointerMoved(b)], 1.0);
        run(&mut app, vec![egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: none }], 1.1);
        assert!(app.s.sel.contains(&id), "the plain marquee still selects the cube");
        assert!(app.vp_state.marquee.is_none(), "no marquee is left behind without Alt");
    }

    /// Unselected meshes are never targets, and one in front of the selected mesh hides it.
    #[test]
    fn pivot_snap_ignores_unselected_and_hidden_meshes() {
        let (mut s, id, vp, _) = pivot_scene();
        let pm = s.mesh_world(&id).unwrap();
        // a second, unselected cube between the camera and the selected one's front corner
        let cv0 = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let (v, _, _) = front_corner(&s, &id, &cv0);
        let corner = pm.v[v as usize];
        let blocker = s.create_mesh("polyCube", &Params::new(), None);
        let between = corner + (cv0.eye - corner) * 0.3;
        for (a, x) in [("tx", between.x), ("ty", between.y), ("tz", between.z)] {
            s.set_attr_f(&blocker, a, x);
        }
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let mut cache = viewport::MeshCache::default();
        let p = cv.project(corner, vp.rect).unwrap();
        assert_eq!(viewport::pick_object_if(&s, &vp, &cv, p, &mut cache, &|_| true).as_deref(), Some(blocker.as_str()), "test setup: the blocker is in front");
        assert!(pivot_snap_target(&s, &vp, &mut cache, &cv, p, std::slice::from_ref(&id)).is_none(), "a hidden component is not a target");
        // with only the blocker selected, its own components are the targets, never the cube's
        let t = pivot_snap_target(&s, &vp, &mut cache, &cv, p, std::slice::from_ref(&blocker)).unwrap();
        assert_eq!(t.mesh, blocker);
    }

    #[test]
    fn auto_axis_follows_the_drag_direction() {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        let mut vp = viewport::Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let b = s.world_bbox(&id);
        viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
        let cv = viewport::cam_view(&s, "persp", [800.0, 600.0]);
        let pivot = DVec3::ZERO;
        let origin = cv.project(pivot, vp.rect).unwrap();
        for (axis, mode) in [(DVec3::X, GizmoMode::TranslateX), (DVec3::Y, GizmoMode::TranslateY), (DVec3::Z, GizmoMode::TranslateZ)] {
            let tip = cv.project(pivot + axis, vp.rect).unwrap();
            let drag = (tip - origin) * 4.0;
            let got = auto_axis(Tool::Move, pivot, DQuat::IDENTITY, &cv, vp.rect, origin, origin + drag);
            assert_eq!(got, mode, "drag along {axis:?}");
        }
        // the same drag with the scale tool picks the scale axis
        let tip = cv.project(pivot + DVec3::Y, vp.rect).unwrap();
        let drag = (tip - origin) * 4.0;
        assert_eq!(auto_axis(Tool::Scale, pivot, DQuat::IDENTITY, &cv, vp.rect, origin, origin + drag), GizmoMode::ScaleY);
    }

    #[test]
    fn uniform_scale_follows_horizontal_drag() {
        let (cv, rect) = {
            let mut s = Scene::new();
            let id = s.create_mesh("polyCube", &Params::new(), None);
            let mut vp = viewport::Viewport::new("persp");
            vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            let b = s.world_bbox(&id);
            viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
            (viewport::cam_view(&s, "persp", [800.0, 600.0]), vp.rect)
        };
        let q = cv.project(DVec3::ZERO, rect).unwrap();
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let drag = |dx: f32| {
            let mut g = Gizmo::default();
            g.update_config(GizmoConfig {
                view_matrix: cv.view.into(),
                projection_matrix: cv.proj.into(),
                viewport: rect,
                modes: GizmoMode::all_scale(),
                mode_override: Some(GizmoMode::ScaleUniform),
                orientation: GizmoOrientation::Local,
                ..Default::default()
            });
            assert!(g.update(GizmoInteraction { cursor_pos: (q.x, q.y), hovered: true, drag_started: true, dragging: true }, std::slice::from_ref(&tf)).is_some());
            let (_, out) = g.update(GizmoInteraction { cursor_pos: (q.x + dx, q.y), hovered: true, drag_started: false, dragging: true }, std::slice::from_ref(&tf)).unwrap();
            out[0].scale
        };
        let right = drag(90.0);
        assert!(right.x > 1.0 && right.x < 2.0, "dragging right must grow gently: {right:?}");
        assert!(
            (right.x - right.y).abs() < 1e-9 && (right.x - right.z).abs() < 1e-9,
            "all three axes must scale together: {right:?}"
        );
        let left = drag(-90.0);
        assert!(left.x > 0.0 && left.x < 1.0, "dragging left must shrink: {left:?}");
        // past the pivot the factor goes negative and the object flips
        let negative = drag(-240.0);
        assert!(negative.x < 0.0, "dragging past zero must go negative: {negative:?}");
        assert!(
            (negative.x - negative.y).abs() < 1e-9 && (negative.x - negative.z).abs() < 1e-9,
            "all three axes must stay uniform: {negative:?}"
        );
    }

    #[test]
    fn plane_scale_crosses_zero() {
        let (cv, rect) = {
            let mut s = Scene::new();
            let id = s.create_mesh("polyCube", &Params::new(), None);
            let mut vp = viewport::Viewport::new("persp");
            vp.rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
            let b = s.world_bbox(&id);
            viewport::frame_box(&mut s, "persp", &b, 800.0 / 600.0);
            (viewport::cam_view(&s, "persp", [800.0, 600.0]), vp.rect)
        };
        let o = cv.project(DVec3::ZERO, rect).unwrap();
        // ScaleXY sits at the X normal (the Y/Z corner); its drag axis is that diagonal.
        let d = (cv.project(DVec3::Y + DVec3::Z, rect).unwrap() - o).normalized();
        let tf = Transform::from_scale_rotation_translation(DVec3::ONE, DQuat::IDENTITY, DVec3::ZERO);
        let mut g = Gizmo::default();
        g.update_config(GizmoConfig {
            view_matrix: cv.view.into(),
            projection_matrix: cv.proj.into(),
            viewport: rect,
            modes: GizmoMode::all_scale(),
            mode_override: Some(GizmoMode::ScaleXY),
            orientation: GizmoOrientation::Local,
            ..Default::default()
        });
        let press = o + d * 30.0;
        assert!(g.update(GizmoInteraction { cursor_pos: (press.x, press.y), hovered: true, drag_started: true, dragging: true }, std::slice::from_ref(&tf)).is_some());
        let drag = o - d * 60.0;
        let (_, out) = g.update(GizmoInteraction { cursor_pos: (drag.x, drag.y), hovered: true, drag_started: false, dragging: true }, std::slice::from_ref(&tf)).unwrap();
        let s = out[0].scale;
        assert!((s.x - 1.0).abs() < 1e-6, "fixed axis must not scale: {s:?}");
        assert!(s.y < 0.0, "free axes must go negative: {s:?}");
        assert!((s.y - s.z).abs() < 1e-6, "both free axes take the same ratio: {s:?}");
    }

    #[test]
    fn inview_spawns_beside_the_pointer_and_inside_the_viewport() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(800.0, 600.0));
        // middle of the view: to the right, same height
        let p = pos2(300.0, 250.0);
        let s = inview_spawn_pos(Some(p), rect);
        assert!(s.x > p.x + 20.0 && (s.y - p.y).abs() <= 12.0, "{s:?}");
        assert!(s.x + INVIEW_W <= rect.max.x && s.y < rect.max.y, "{s:?}");
        // near the right edge: flips to the left but stays inside
        let p = pos2(880.0, 250.0);
        let s = inview_spawn_pos(Some(p), rect);
        assert!(s.x < p.x && s.x + INVIEW_W <= rect.max.x, "{s:?}");
        // opened from a shelf outside the view: right side, not bottom
        let s = inview_spawn_pos(None, rect);
        assert!(s.x > rect.center().x && s.y < rect.center().y, "{s:?}");
        assert!(s.x + INVIEW_W <= rect.max.x && s.y < rect.max.y, "{s:?}");
    }

    #[test]
    fn reset_bevel_restores_the_tool_defaults() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let id = app.s.create_mesh("polyCube", &inca_core::params::Params::new(), None);
        let mut p = inca_core::params::Params::new();
        p.insert("fraction".into(), serde_json::json!(0.9));
        p.insert("segments".into(), serde_json::json!(6));
        p.insert("depth".into(), serde_json::json!(1.5));
        p.insert("mitering".into(), serde_json::json!(1));
        p.insert("miterAlong".into(), serde_json::json!(1));
        p.insert("chamfer".into(), serde_json::json!(false));
        app.s.add_history(&id, "polyBevel", p);
        reset_bevel_params(&mut app, &id, 1);
        let hr = NodeRef::History(id, 1);
        assert_eq!(app.s.get_attr(&hr, "fraction"), Some(serde_json::json!(0.5)));
        assert_eq!(app.s.get_attr(&hr, "segments"), Some(serde_json::json!(1.0)));
        assert_eq!(app.s.get_attr(&hr, "depth"), Some(serde_json::json!(1.0)));
        assert_eq!(app.s.get_attr(&hr, "mitering"), Some(serde_json::json!(0.0)));
        assert_eq!(app.s.get_attr(&hr, "miterAlong"), Some(serde_json::json!(0.0)));
        assert_eq!(app.s.get_attr(&hr, "chamfer"), Some(serde_json::json!(true)));
    }

    #[test]
    fn image_plane_import_dialogs_use_separate_filters() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let cam = app.s.create_camera("cam", inca_core::scene::CamShape::default(), false);
        import_image_plane_for_camera(&mut app, cam.clone());
        assert_eq!(app.windows_state.file_dialog.spec_filter_labels(), vec!["Images"]);
        import_movie_plane_for_camera(&mut app, cam);
        assert_eq!(app.windows_state.file_dialog.spec_filter_labels(), vec!["Movies"]);
    }

    #[test]
    fn detach_image_plane_preserves_center_and_size() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let cam = app.s.create_camera("cam", inca_core::scene::CamShape::default(), false);
        let mut p = inca_core::scene::ImagePlaneShape::default();
        p.locked_to_camera = true;
        let id = app.s.create_image_plane(&cam, "imagePlane1", p);
        detach_image_plane(&mut app, &id);
        let n = app.s.node(&id).expect("image plane survives");
        assert!(n.parent.is_none(), "detach must leave the camera hierarchy");
        let Shape::ImagePlane(p) = &n.shape else { panic!("imagePlane shape") };
        assert!(!p.locked_to_camera);
        assert_eq!(p.look_through_camera, "cam");
        assert!((p.image_center_z + 100.0).abs() < 1e-6, "default camera depth is 100");
        assert!(p.width > 0.0 && p.height > 0.0);
    }
}
