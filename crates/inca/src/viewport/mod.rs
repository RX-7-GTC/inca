//! Viewports: cameras & navigation, scene -> GPU draw lists, picking and component display.

pub mod gpu;

use egui::{Color32, Pos2, Rect, Stroke};
use glam::{DMat4, DQuat, DVec2, DVec3, DVec4, Mat4};
use gpu::*;
use inca_core::math::{euler_deg_from_quat, quat_from_euler_deg, Aabb, Ray};
use inca_core::mesh::{PolyMesh, Topo};
use inca_core::scene::{CamShape, CompMode, Id, ImagePlaneShape, Scene, Shape};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub const C_WIRE: [f32; 4] = [0.063, 0.063, 0.43, 1.0];
pub const C_LEAD: [f32; 4] = [0.36, 0.96, 0.64, 1.0];
pub const C_SEL: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
pub const C_HILITE: [f32; 4] = [0.53, 0.78, 1.0, 1.0];
pub const C_TEMPLATE: [f32; 4] = [0.55, 0.55, 0.55, 1.0];
/// a selected template (Maya's light pink, #ff9999)
pub const C_TEMPLATE_SEL: [f32; 4] = [1.0, 0.6, 0.6, 1.0];
pub const C_ICON: [f32; 4] = [0.063, 0.063, 0.063, 1.0];
pub const C_CURVE: [f32; 4] = [0.05, 0.05, 0.4, 1.0];
pub const C_FACE_SEL: [f32; 3] = [1.0, 0.54, 0.12];
/// unselected face-centre dots in face mode (the JS `COMP.dot`)
pub const C_DOT: [f32; 3] = [74.0 / 255.0, 138.0 / 255.0, 214.0 / 255.0];
/// objects driven by the selection (JS COLORS.affected)
pub const C_AFFECTED: [f32; 4] = [0.78, 0.235, 0.82, 1.0];

/// The wire colour assigned to a display layer (`None` when the layer has no colour).
fn layer_wire_color(s: &Scene, layer: Option<&inca_core::scene::Layer>) -> Option<[f32; 4]> {
    let a = s.display_layer_color(&layer?.id)?;
    let a = a.as_array()?;
    if a.len() < 3 {
        return None;
    }
    let mut c = [a[0].as_f64()? as f32, a[1].as_f64()? as f32, a[2].as_f64()? as f32];
    if c.iter().any(|x| *x > 1.0) {
        for x in &mut c {
            *x /= 255.0;
        }
    }
    Some([c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0), 1.0])
}

/// The twelve edges of a world-space bounding box (layer Level of Detail = Bounding Box).
fn bbox_lines(min: DVec3, max: DVec3, c: [f32; 4]) -> Vec<LineVertex> {
    let p = |i: usize| {
        DVec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        )
    };
    let mut out = vec![];
    for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
        push_line(&mut out, p(a), p(b), c);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShadeMode {
    Wire,
    Shaded,
    Textured,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LightMode {
    Default,
    All,
    Flat,
    None,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    pub camera: String,
    pub shade: ShadeMode,
    pub lights: LightMode,
    /// JS `opts.shadows`: depth-map shadows, only with Use All Lights
    pub shadows: bool,
    /// hardware renderer: every light casts (JS `hwAllShadows`)
    pub all_shadows: bool,
    pub wire_on_shaded: bool,
    /// Display > Polygons > Face Centers (Maya default: off)
    pub face_centers: bool,
    pub xray: bool,
    pub backface: bool,
    pub grid: bool,
    pub hud: bool,
    pub show_lights: bool,
    pub show_cameras: bool,
    pub show_curves: bool,
    pub show_meshes: bool,
    /// NURBS surfaces imported/converted into meshes (JS `show.nurbsSurfaces`)
    pub show_nurbs: bool,
    pub show_locators: bool,
    pub show_manips: bool,
    pub show_sel_highlight: bool,
    pub film_gate: bool,
    pub res_gate: bool,
    /// display exposure (stops) and gamma, applied to shaded surfaces
    pub exposure: f32,
    pub gamma: f32,
    pub isolate: Option<Vec<Id>>,
    pub rect: Rect,
    /// final-render look (hardware renderer): meshes only, no wires or highlights
    pub beauty: bool,
    /// grid length/width, line spacing, major line every n lines (Preferences > Display)
    pub grid_cfg: (f64, f64, i32),
}

impl Viewport {
    /// Show menu filters by object type.
    pub fn shows(&self, n: &inca_core::scene::Node) -> bool {
        match &n.shape {
            Shape::Mesh(m) => if m.nurbs { self.show_nurbs } else { self.show_meshes },
            Shape::Light(_) => self.show_lights,
            Shape::Camera(_) => self.show_cameras,
            Shape::Curve(_) => self.show_curves,
            Shape::Locator if n.kind == "locator" => self.show_locators,
            _ => true,
        }
    }
    /// Show > All / None.
    pub fn show_all(&mut self, on: bool) {
        self.show_meshes = on;
        self.show_lights = on;
        self.show_cameras = on;
        self.show_curves = on;
        self.show_nurbs = on;
        self.show_locators = on;
        self.grid = on;
        self.show_sel_highlight = on;
    }
    pub fn new(camera: &str) -> Self {
        Viewport {
            camera: camera.into(),
            shade: ShadeMode::Shaded,
            lights: LightMode::Default,
            shadows: false,
            all_shadows: false,
            wire_on_shaded: false,
            face_centers: false,
            xray: false,
            backface: false,
            grid: true,
            hud: true,
            show_lights: true,
            show_cameras: true,
            show_curves: true,
            show_meshes: true,
            show_nurbs: true,
            show_locators: true,
            show_manips: true,
            show_sel_highlight: true,
            beauty: false,
            grid_cfg: (12.0, 1.0, 5),
            film_gate: false,
            res_gate: false,
            exposure: 0.0,
            gamma: 1.0,
            isolate: None,
            rect: Rect::NOTHING,
        }
    }
}

/// Camera state derived from a camera node.
#[derive(Clone, Copy, Debug)]
pub struct CamView {
    pub view: DMat4,
    pub proj: DMat4,
    pub eye: DVec3,
    pub fwd: DVec3,
    pub up: DVec3,
    pub right: DVec3,
    pub ortho: bool,
    pub ortho_width: f64,
    pub fov_y: f64,
    pub coi: f64,
    pub size: [f32; 2],
}

impl CamView {
    pub fn view_proj(&self) -> DMat4 {
        self.proj * self.view
    }
    /// The view-projection the GPU draws with. Perspective views get reversed depth (near 1,
    /// far 0): with a float depth buffer it keeps nearly constant relative precision with
    /// distance, so a small object far from the camera doesn't depth-fight its own back faces
    /// and back edges (#35). Ortho depth is linear, where forward depth is the more precise
    /// one, so ortho views keep it (`FrameUniform::reversed_depth` picks the matching depth
    /// test). Picking and the manipulators keep the forward `proj`.
    pub fn gpu_view_proj(&self) -> DMat4 {
        if self.ortho { self.view_proj() } else { reverse_depth(self.proj) * self.view }
    }
    /// World -> screen (relative to the viewport rect). Returns None behind the camera.
    pub fn project(&self, p: DVec3, rect: Rect) -> Option<Pos2> {
        let c = self.view_proj() * p.extend(1.0);
        if c.w <= 1e-9 && !self.ortho {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(Pos2::new(rect.min.x + ((n.x + 1.0) * 0.5) as f32 * rect.width(), rect.min.y + ((1.0 - n.y) * 0.5) as f32 * rect.height()))
    }
    pub fn depth(&self, p: DVec3) -> f64 {
        (p - self.eye).dot(self.fwd)
    }
    pub fn ray(&self, pos: Pos2, rect: Rect) -> Ray {
        let nx = ((pos.x - rect.min.x) / rect.width()) as f64 * 2.0 - 1.0;
        let ny = 1.0 - ((pos.y - rect.min.y) / rect.height()) as f64 * 2.0;
        let inv = self.view_proj().inverse();
        let a = inv.project_point3(DVec3::new(nx, ny, 0.0));
        let b = inv.project_point3(DVec3::new(nx, ny, 0.5));
        Ray { origin: a, dir: (b - a).normalize() }
    }
    /// World units per pixel at the centre of interest.
    pub fn units_per_px(&self) -> f64 {
        if self.ortho {
            self.ortho_width / self.size[0].max(1.0) as f64
        } else {
            2.0 * self.coi * (self.fov_y / 2.0).tan() / self.size[1].max(1.0) as f64
        }
    }
}

pub fn camera_id(s: &Scene, name: &str) -> Option<Id> {
    s.find(name).filter(|i| matches!(s.node(i).map(|n| &n.shape), Some(Shape::Camera(_)))).or_else(|| s.find("persp"))
}

/// A 0..1 depth projection with its depth reversed: clip z becomes w - z, so NDC depth d
/// becomes 1 - d. Done in f64 before the f32 upload, so the matrix is as exact as building it
/// with near and far swapped.
pub fn reverse_depth(proj: DMat4) -> DMat4 {
    let flip = DMat4::from_cols(DVec4::X, DVec4::Y, DVec4::new(0.0, 0.0, -1.0, 0.0), DVec4::new(0.0, 0.0, 1.0, 1.0));
    flip * proj
}

pub fn cam_view(s: &Scene, cam: &str, size: [f32; 2]) -> CamView {
    let id = camera_id(s, cam);
    let (m, c) = match id.as_ref().and_then(|i| s.node(i).map(|n| (i, n))) {
        Some((i, n)) => (s.world_matrix(i), if let Shape::Camera(c) = &n.shape { c.clone() } else { Default::default() }),
        None => (DMat4::look_at_rh(DVec3::new(28.0, 21.0, 28.0), DVec3::ZERO, DVec3::Y).inverse(), Default::default()),
    };
    let aspect = (size[0] / size[1].max(1.0)) as f64;
    let eye = m.transform_point3(DVec3::ZERO);
    let fwd = m.transform_vector3(-DVec3::Z).normalize();
    let up = m.transform_vector3(DVec3::Y).normalize();
    let right = fwd.cross(up).normalize();
    let view = DMat4::look_to_rh(eye, fwd, up);
    let fov_y = c.fov_y(aspect);
    let proj = if c.ortho {
        let w = c.ortho_width / 2.0;
        let h = w / aspect;
        DMat4::orthographic_rh(-w, w, -h, h, c.near.max(0.01), c.far.max(10.0) + 2000.0)
    } else {
        DMat4::perspective_rh(fov_y, aspect, c.near.max(0.001), c.far.max(1.0))
    };
    CamView { view, proj, eye, fwd, up, right, ortho: c.ortho, ortho_width: c.ortho_width, fov_y, coi: c.coi.max(0.01), size }
}

// ------------------------------------------------------------------ navigation

/// Alt+LMB tumble around the centre of interest.
pub fn tumble(s: &mut Scene, cam: &str, dx: f32, dy: f32, allow_ortho: bool) {
    let Some(id) = camera_id(s, cam) else { return };
    let (coi, mut r, ro, t) = {
        let Some(n) = s.nodes.get(&id) else { return };
        let Shape::Camera(c) = &n.shape else { return };
        if c.ortho && !allow_ortho {
            return;
        }
        (c.coi, n.xf.r, n.xf.ro.clone(), n.xf.t)
    };
    let q = quat_from_euler_deg(r, &ro);
    let target = DVec3::from_array(t) + (q * -DVec3::Z) * coi;
    // JS `tumble` adjusts the stored Euler angles directly: `r[1] -= dx*0.4; r[0] -= dy*0.4`.
    // It does not clamp at the poles and keeps the rotate order, so the view flips over.
    r[1] -= dx as f64 * 0.4;
    r[0] -= dy as f64 * 0.4;
    let q = quat_from_euler_deg(r, &ro);
    let n = s.nodes.get_mut(&id).unwrap();
    n.xf.r = r;
    n.xf.t = (target + (q * DVec3::Z) * coi).to_array();
    s.rev += 1;
}

/// Alt+MMB track (pan).
pub fn track(s: &mut Scene, cv: &CamView, cam: &str, dx: f32, dy: f32) {
    let Some(id) = camera_id(s, cam) else { return };
    let k = cv.units_per_px();
    let d = cv.right * (-dx as f64 * k) + cv.up * (dy as f64 * k);
    if let Some(n) = s.nodes.get_mut(&id) {
        n.xf.t = (DVec3::from_array(n.xf.t) + d).to_array();
    }
    s.rev += 1;
}

/// Alt+RMB / wheel dolly: `amount` > 0 moves in.
pub fn dolly(s: &mut Scene, cam: &str, amount: f64) {
    let Some(id) = camera_id(s, cam) else { return };
    let Some(n) = s.nodes.get_mut(&id) else { return };
    let q = quat_from_euler_deg(n.xf.r, &n.xf.ro);
    let fwd = q * -DVec3::Z;
    if let Shape::Camera(c) = &mut n.shape {
        let f = (-amount).exp();
        if c.ortho {
            c.ortho_width = (c.ortho_width * f).clamp(0.01, 100000.0);
        } else {
            let center = DVec3::from_array(n.xf.t) + fwd * c.coi;
            c.coi = (c.coi * f).clamp(0.01, 1e6);
            n.xf.t = (center - fwd * c.coi).to_array();
        }
    }
    s.rev += 1;
}

/// Place a camera (translate, rotate in degrees, centre of interest).
pub fn set_view(s: &mut Scene, cam: &str, t: [f64; 3], r: [f64; 3], coi: Option<f64>) {
    let Some(id) = camera_id(s, cam) else { return };
    let Some(n) = s.nodes.get_mut(&id) else { return };
    n.xf.t = t;
    n.xf.r = r;
    // JS camera helpers set `inc.r` in place and never touch `inc.ro`
    if let (Shape::Camera(c), Some(d)) = (&mut n.shape, coi) {
        c.coi = d;
    }
    s.rev += 1;
}

/// View > Default View (the JS defaultView).
pub fn default_view(s: &mut Scene, cam: &str) {
    let Some(id) = camera_id(s, cam) else { return };
    let (ortho, name) = match s.node(&id) {
        Some(n) => (matches!(&n.shape, Shape::Camera(c) if c.ortho), n.name.clone()),
        None => return,
    };
    if !ortho || name == "persp" {
        set_view(s, cam, [28.0, 21.0, 28.0], [-27.938, 45.0, 0.0], Some(44.82));
        return;
    }
    let d = match name.as_str() {
        "top" => Some(([0.0, 1000.1, 0.0], [-90.0, 0.0, 0.0])),
        "front" => Some(([0.0, 0.0, 1000.1], [0.0, 0.0, 0.0])),
        "side" => Some(([1000.1, 0.0, 0.0], [0.0, 90.0, 0.0])),
        _ => None,
    };
    if let Some((t, r)) = d {
        set_view(s, cam, t, r, None);
    }
    if let Some(Shape::Camera(c)) = s.nodes.get_mut(&id).map(|n| &mut n.shape) {
        c.ortho_width = 30.0;
    }
}

/// View > Look at Selection: aim the camera at a point, keeping its position.
pub fn look_at(s: &mut Scene, cam: &str, target: DVec3) {
    let Some(id) = camera_id(s, cam) else { return };
    let Some(n) = s.nodes.get(&id) else { return };
    // the JS `lookAtSelection` works in orthographic views too (it only aims the camera)
    let eye = DVec3::from_array(n.xf.t);
    let d = target - eye;
    if d.length() < 1e-9 {
        return;
    }
    let f = d.normalize();
    let yaw = f.x.atan2(f.z).to_degrees() + 180.0;
    let pitch = f.y.clamp(-1.0, 1.0).asin().to_degrees();
    let q = DQuat::from_euler(glam::EulerRot::YXZ, yaw.to_radians(), pitch.to_radians(), 0.0);
    let t = n.xf.t;
    set_view(s, cam, t, euler_deg_from_quat(q, "xyz"), Some(d.length()));
}

/// Film / resolution gate: darken outside the gate and outline it (as the JS drawGate).
pub fn draw_gate(s: &Scene, vp: &Viewport, painter: &egui::Painter) {
    if !(vp.res_gate || vp.film_gate) {
        return;
    }
    let rs = inca_core::render::RenderSettings::from_scene(s);
    let asp = if vp.res_gate {
        rs.width as f32 / rs.height.max(1) as f32
    } else {
        match camera_id(s, &vp.camera).and_then(|id| s.node(&id)).map(|n| &n.shape) {
            Some(Shape::Camera(c)) => (c.horizontal_film_aperture / c.vertical_film_aperture.max(1e-6)) as f32,
            _ => 1.5,
        }
    };
    let r = vp.rect;
    let mut gw = r.width() * 0.9;
    let mut gh = gw / asp;
    if gh > r.height() * 0.9 {
        gh = r.height() * 0.9;
        gw = gh * asp;
    }
    let g = Rect::from_center_size(r.center(), egui::vec2(gw, gh));
    let mask = Color32::from_black_alpha(90);
    painter.rect_filled(Rect::from_min_max(r.min, egui::pos2(r.max.x, g.min.y)), 0.0, mask);
    painter.rect_filled(Rect::from_min_max(egui::pos2(r.min.x, g.max.y), r.max), 0.0, mask);
    painter.rect_filled(Rect::from_min_max(egui::pos2(r.min.x, g.min.y), egui::pos2(g.min.x, g.max.y)), 0.0, mask);
    painter.rect_filled(Rect::from_min_max(egui::pos2(g.max.x, g.min.y), egui::pos2(r.max.x, g.max.y)), 0.0, mask);
    let col = if vp.res_gate { Color32::from_gray(0xdd) } else { Color32::from_rgb(0xe0, 0xb0, 0x30) };
    painter.rect_stroke(g, 0.0, egui::Stroke::new(1.0, col), egui::StrokeKind::Inside);
    let label = if vp.res_gate { format!("{} x {}", rs.width, rs.height) } else { "Film Gate".to_string() };
    painter.text(egui::pos2(g.min.x + 4.0, g.min.y - 3.0), egui::Align2::LEFT_BOTTOM, label, egui::FontId::proportional(11.0), Color32::from_gray(0xee));
}

/// Frame a world box (F / A). An empty box frames the JS default ±6 box (`frame(box)`).
pub fn frame_box(s: &mut Scene, cam: &str, b: &Aabb, aspect: f64) {
    // JS `Viewport.frame`: `if (!box || box.isEmpty()) box = new Box3((-6,-6,-6), (6,6,6))`
    let default_box;
    let b = if b.is_empty() {
        default_box = Aabb { min: DVec3::splat(-6.0), max: DVec3::splat(6.0) };
        &default_box
    } else {
        b
    };
    let Some(id) = camera_id(s, cam) else { return };
    let Some(n) = s.nodes.get_mut(&id) else { return };
    let q = quat_from_euler_deg(n.xf.r, &n.xf.ro);
    let fwd = q * -DVec3::Z;
    let center = b.center();
    let mut radius = b.size().length() * 0.5;
    if radius < 0.01 {
        radius = 1.0;
    }
    if let Shape::Camera(c) = &mut n.shape {
        if c.ortho {
            // JS: orthoWidth = radius * 2.4 * max(1, viewportAspect / 1.5), then park the
            // camera 1000 units back and set coi = 1000
            c.ortho_width = radius * 2.4 * (aspect / 1.5).max(1.0);
            c.coi = 1000.0;
            n.xf.t = (center - fwd * 1000.0).to_array();
        } else {
            let fov = c.fov_y(aspect).min(2.0 * ((c.fov_y(aspect) / 2.0).tan() * aspect).atan());
            let d = radius / (fov / 2.0).sin() * 1.05;
            c.coi = d;
            n.xf.t = (center - fwd * d).to_array();
        }
    }
    s.rev += 1;
}

// ------------------------------------------------------------------ display meshes

fn to_f32(p: DVec3) -> [f32; 3] {
    [p.x as f32, p.y as f32, p.z as f32]
}

fn hash_f(h: &mut DefaultHasher, x: f32) {
    x.to_bits().hash(h);
}

/// The mesh shown in the viewport (smooth mesh preview applied).
pub fn display_mesh(s: &Scene, id: &str, cache: &mut std::collections::HashMap<String, (u64, Arc<PolyMesh>)>, divisions: u32) -> Option<Arc<PolyMesh>> {
    let n = s.node(id)?;
    let m = n.mesh()?;
    if m.smooth_level == 0 {
        return Some(Arc::clone(&m.mesh));
    }
    // the display level is just a flag in the JS; the subdivision count comes from the
    // `smoothDivisions` preference
    let key = (n.rev << 5) | ((m.smooth_level.min(3) as u64) << 2) | divisions.clamp(1, 4) as u64;
    if let Some((k, pm)) = cache.get(id) {
        if *k == key {
            return Some(Arc::clone(pm));
        }
    }
    let pm = Arc::new(inca_core::mesh::subdivide(&m.mesh, divisions.clamp(1, 4), true));
    cache.insert(id.to_string(), (key, Arc::clone(&pm)));
    Some(pm)
}

pub fn build_mesh_buffers(pm: &PolyMesh, color_of: &dyn Fn(Option<&String>) -> [f32; 3], tex_of: &dyn Fn(Option<&String>) -> Option<MatTex>, emit_of: &dyn Fn(Option<&String>) -> [f32; 3]) -> (Vec<MeshVertex>, Vec<LineVertex>) {
    let normals = pm.corner_normals();
    let face_tris = pm.triangulate_all();
    let mut tris = Vec::with_capacity(pm.tri_count() * 3);
    for (fi, ft) in face_tris.iter().enumerate() {
        let f = &pm.f[fi];
        let col = color_of(pm.face_mat(fi));
        let tex = tex_of(pm.face_mat(fi));
        let mut emission = emit_of(pm.face_mat(fi));
        let layer = |l: Option<u32>| l.map(|x| x as f32).unwrap_or(-1.0);
        let (texv, aux, extra) = match tex {
            Some(t) => {
                // With an emissive map three.js replaces the flat emissive colour by white (or
                // the Standard Surface emission factor) and lets the map supply the colour.
                if t.emission.is_some() {
                    emission = [t.emission_scale; 3];
                }
                ([layer(t.color), t.tint], [layer(t.roughness), layer(t.metalness), layer(t.emission), layer(t.alpha)], [layer(t.specular), layer(t.bump), t.emission_scale, t.bump_scale])
            }
            None => ([-1.0, 1.0], [-1.0; 4], [-1.0, -1.0, 1.0, 1.0]),
        };
        for t in ft {
            for &c in t {
                let uv = pm.face_uv(fi).and_then(|u| u.get(c)).copied().unwrap_or(DVec2::ZERO);
                let raw = [uv.x as f32, uv.y as f32];
                // three.js gives every texture its own repeat/offset/rotation matrix; bake each
                // channel's transformed UV into a separate vertex attribute.
                let uvs = match tex {
                    Some(t) => t.uv_xf.map(|x| x.uv(raw)),
                    None => [raw; 7],
                };
                tris.push(MeshVertex { pos: to_f32(pm.v[f[c] as usize]), normal: to_f32(normals[fi][c]), color: col, uv: uvs[0], uv_rough: uvs[1], uv_metal: uvs[2], uv_emit: uvs[3], uv_alpha: uvs[4], uv_spec: uvs[5], uv_bump: uvs[6], tex: texv, emission, aux, extra, alpha_src: tex.map(|t| t.alpha_src as f32).unwrap_or(0.0) });
            }
        }
    }
    let wire = build_wire_lines(pm);
    (tris, wire)
}

/// Edge list of a mesh, with the culling normals the JS wire shader uses.
pub fn build_wire_lines(pm: &PolyMesh) -> Vec<LineVertex> {
    let mut wire = vec![];
    let col = [1.0, 1.0, 1.0, 1.0];
    match &pm.display_edges {
        Some(de) => {
            for e in de {
                wire.push(LineVertex { pos: to_f32(pm.v[e[0] as usize]), color: col, ..Default::default() });
                wire.push(LineVertex { pos: to_f32(pm.v[e[1] as usize]), color: col, ..Default::default() });
            }
        }
        None => {
            // each edge carries the normals of its (up to two) faces so the shader can hide
            // wires of back-facing faces, like the JS `cullA` / `cullB`
            let topo = pm.topo();
            let fnorm: Vec<DVec3> = (0..pm.f.len()).map(|i| pm.face_normal(i)).collect();
            for &(a, b) in &topo.edges {
                let (na, nb) = edge_normals(&topo, &fnorm, a, b);
                for &v in &[a, b] {
                    wire.push(LineVertex { pos: to_f32(pm.v[v as usize]), color: col, normal: to_f32(na), normal_b: to_f32(nb), ..Default::default() });
                }
            }
        }
    }
    wire
}

/// The GPU mesh-buffer key: `mesh_key` plus whether the wire shows Soft/Hard Edges.
fn mesh_wire_key(key: u64, soft_hard: bool) -> u64 {
    if soft_hard {
        key.rotate_left(17) ^ 0x5f0f_7a8d_0000_0037
    } else {
        key
    }
}

/// Display > Polygons > Soft/Hard Edges: the mesh's wireframe, with soft edges marked for the
/// line shader's screen-space stipple (hard edges stay solid). Same culling normals as
/// `build_wire_lines`.
pub fn soft_hard_wire(pm: &PolyMesh) -> Vec<LineVertex> {
    if pm.display_edges.is_some() {
        return build_wire_lines(pm);
    }
    let col = [1.0, 1.0, 1.0, 1.0];
    let topo = pm.topo();
    let hard = pm.hard_edges(&topo);
    let fnorm: Vec<DVec3> = (0..pm.f.len()).map(|i| pm.face_normal(i)).collect();
    let mut out = vec![];
    for (e, &(a, b)) in topo.edges.iter().enumerate() {
        let (na, nb) = edge_normals(&topo, &fnorm, a, b);
        let (pa, pb) = (pm.v[a as usize], pm.v[b as usize]);
        if hard[e] {
            push_line_n(&mut out, pa, pb, col, na, nb);
        } else {
            push_soft_line_n(&mut out, pa, pb, col, na, nb);
        }
    }
    out
}

/// Grid on the ground plane (or facing an ortho camera).
pub fn grid_lines(cv: &CamView, cfg: (f64, f64, i32)) -> Vec<LineVertex> {
    let mut out = vec![];
    // JS makeGrid colours
    let (sub, maj, axis) = (hex(0x5c5c5c), hex(0x4d4d4d), hex(0x1e1e1e));
    let (size, step, major) = cfg;
    // ortho cameras get a grid in their view plane
    let (u, v) = if cv.ortho {
        let f = cv.fwd.abs();
        if f.y > 0.9 {
            (DVec3::X, DVec3::Z)
        } else if f.z > 0.9 {
            (DVec3::X, DVec3::Y)
        } else {
            (DVec3::Z, DVec3::Y)
        }
    } else {
        (DVec3::X, DVec3::Z)
    };
    let n = ((size / step) as i32).min(2000);
    for i in -n..=n {
        let c = if i == 0 { axis } else if i % major.max(1) == 0 { maj } else { sub };
        let k = i as f64 * step;
        for (a, b) in [(u * k - v * size, u * k + v * size), (v * k - u * size, v * k + u * size)] {
            out.push(LineVertex { pos: to_f32(a), color: c, ..Default::default() });
            out.push(LineVertex { pos: to_f32(b), color: c, ..Default::default() });
        }
    }
    out
}

fn push_line(out: &mut Vec<LineVertex>, a: DVec3, b: DVec3, c: [f32; 4]) {
    out.push(LineVertex { pos: to_f32(a), color: c, ..Default::default() });
    out.push(LineVertex { pos: to_f32(b), color: c, ..Default::default() });
}

/// A line that participates in backface culling: `na`/`nb` are the normals of the (up to two)
/// faces sharing the edge, as the JS `cullA`/`cullB`.
fn push_line_n(out: &mut Vec<LineVertex>, a: DVec3, b: DVec3, c: [f32; 4], na: DVec3, nb: DVec3) {
    out.push(LineVertex { pos: to_f32(a), color: c, normal: to_f32(na), normal_b: to_f32(nb), ..Default::default() });
    out.push(LineVertex { pos: to_f32(b), color: c, normal: to_f32(na), normal_b: to_f32(nb), ..Default::default() });
}

/// A soft edge for the Soft/Hard Edges display: each vertex carries the other endpoint so the
/// shader can project the edge and stipple it in screen space, anchored at both vertices.
fn push_soft_line_n(out: &mut Vec<LineVertex>, a: DVec3, b: DVec3, c: [f32; 4], na: DVec3, nb: DVec3) {
    out.push(LineVertex { pos: to_f32(a), color: c, normal: to_f32(na), normal_b: to_f32(nb), soft: 1.0, other: to_f32(b) });
    out.push(LineVertex { pos: to_f32(b), color: c, normal: to_f32(na), normal_b: to_f32(nb), soft: 1.0, other: to_f32(a) });
}

/// The (up to two) face normals of one edge of a mesh, zero-filled when absent. Matches the
/// JS `edgeCullNormals`: a single face duplicates its normal, more than two mean never culled.
fn edge_normals(topo: &Topo, fnorm: &[DVec3], a: u32, b: u32) -> (DVec3, DVec3) {
    let fs = topo.edge(a, b).map_or(&[][..], |ei| topo.edge_faces[ei].as_slice());
    match fs {
        [f] => (fnorm[*f], fnorm[*f]),
        [f, g] => (fnorm[*f], fnorm[*g]),
        _ => (DVec3::ZERO, DVec3::ZERO),
    }
}

fn circle_n(out: &mut Vec<LineVertex>, c: DVec3, u: DVec3, v: DVec3, r: f64, n: usize, col: [f32; 4]) {
    for i in 0..n {
        let a0 = std::f64::consts::TAU * i as f64 / n as f64;
        let a1 = std::f64::consts::TAU * (i + 1) as f64 / n as f64;
        push_line(out, c + (u * a0.cos() + v * a0.sin()) * r, c + (u * a1.cos() + v * a1.sin()) * r, col);
    }
}

fn circle(out: &mut Vec<LineVertex>, c: DVec3, u: DVec3, v: DVec3, r: f64, col: [f32; 4]) {
    circle_n(out, c, u, v, r, 24, col);
}

/// s/t/u divisions of a lattice node.
pub fn lattice_div(s: &Scene, id: &str) -> [usize; 3] {
    ["sDivisions", "tDivisions", "uDivisions"].map(|k| s.extra_f(id, k, 2.0).round().max(2.0) as usize)
}

/// Object-space icon lines for lights, cameras, locators and curves.
/// Bones of a joint (world space): a thin pyramid from the joint to each child joint.
pub fn joint_bone_lines(s: &Scene, id: &str, col: [f32; 4]) -> Vec<LineVertex> {
    let mut l = vec![];
    let Some(n) = s.node(id) else { return l };
    let wm = s.world_matrix(id);
    let a = wm.transform_point3(DVec3::ZERO);
    // as thick as the joint's own circles (drawn in its space, so scaled with it), whatever the
    // bone's length
    let scale = (wm.x_axis.truncate().length() + wm.y_axis.truncate().length() + wm.z_axis.truncate().length()) / 3.0;
    let r = n.passthrough.get("rig").and_then(|r| r["radius"].as_f64()).unwrap_or(0.5) * 0.5 * scale;
    // the base turns with the joint (its world Y axis), not with the bone's direction alone
    let side = wm.transform_vector3(DVec3::Y);
    let side2 = wm.transform_vector3(DVec3::Z);
    for k in n.children.iter().filter(|k| s.node(k).is_some_and(|c| c.kind == "joint")) {
        let b = s.world_matrix(k).transform_point3(DVec3::ZERO);
        bone_lines(&mut l, a, b, r, side, side2, col);
    }
    l
}

/// One bone from `a` to `b`: a pyramid whose square base sits 15% along it, `half_width` from
/// the axis (at most a quarter of the bone's length). The base's corners point along `side`
/// projected across the bone, or along `side2` when `side` runs (almost exactly) along the bone.
/// The projection turns smoothly as the bone moves; it can only jump when the bone passes
/// right through `side`.
fn bone_lines(l: &mut Vec<LineVertex>, a: DVec3, b: DVec3, half_width: f64, side: DVec3, side2: DVec3, col: [f32; 4]) {
    let d = b - a;
    let len = d.length();
    if len < 1e-6 {
        return;
    }
    let dir = d / len;
    let across = |v: DVec3| v - dir * v.dot(dir);
    let u = [side, side2].into_iter().map(|v| (across(v), v.length())).find(|(u, l)| u.length() > 1e-4 * l.max(1e-12)).map(|(u, _)| u).unwrap_or_else(|| dir.any_orthonormal_vector());
    let u = u.normalize() * half_width.min(len * 0.25);
    let v = dir.cross(u);
    let base = a + d * 0.15;
    for corner in [u, v, -u, -v] {
        push_line(l, a, base + corner, col);
        push_line(l, base + corner, b, col);
    }
}

pub fn icon_lines(s: &Scene, id: &str, col: [f32; 4]) -> Vec<LineVertex> {
    let mut o = vec![];
    let Some(n) = s.node(id) else { return o };
    match &n.shape {
        Shape::Locator if n.kind == "joint" => {
            let r = n.passthrough.get("rig").and_then(|r| r["radius"].as_f64()).unwrap_or(0.5) * 0.5;
            circle(&mut o, DVec3::ZERO, DVec3::X, DVec3::Y, r, col);
            circle(&mut o, DVec3::ZERO, DVec3::Y, DVec3::Z, r, col);
            circle(&mut o, DVec3::ZERO, DVec3::Z, DVec3::X, r, col);
        }
        Shape::Locator if n.kind == "emitter" && n.extra["emitterType"].as_str() == Some("particles") => {
            // particle object: a small diamond at its pivot
            let d = [DVec3::X, DVec3::Z, -DVec3::X, -DVec3::Z].map(|v| v * 0.25);
            for i in 0..4 {
                push_line(&mut o, d[i], d[(i + 1) % 4], col);
                push_line(&mut o, d[i], DVec3::Y * 0.25, col);
                push_line(&mut o, d[i], -DVec3::Y * 0.25, col);
            }
        }
        Shape::Locator if n.kind == "emitter" => {
            for ax in [DVec3::X, DVec3::Y, DVec3::Z, DVec3::new(1.0, 1.0, 0.0).normalize(), DVec3::new(0.0, 1.0, 1.0).normalize(), DVec3::new(1.0, 0.0, 1.0).normalize()] {
                push_line(&mut o, -ax * 0.4, ax * 0.4, col);
            }
            circle(&mut o, DVec3::ZERO, DVec3::X, DVec3::Z, 0.25, col);
        }
        Shape::Locator if n.kind == "field" => {
            circle(&mut o, DVec3::ZERO, DVec3::X, DVec3::Z, 0.5, col);
            let d = DVec3::new(n.extra["directionX"].as_f64().unwrap_or(0.0), n.extra["directionY"].as_f64().unwrap_or(-1.0), n.extra["directionZ"].as_f64().unwrap_or(0.0)).normalize_or(-DVec3::Y);
            push_line(&mut o, DVec3::ZERO, d, col);
            let s = d.any_orthonormal_vector() * 0.15;
            push_line(&mut o, d, d * 0.75 + s, col);
            push_line(&mut o, d, d * 0.75 - s, col);
        }
        Shape::Locator if n.kind == "deformer" => {
            push_line(&mut o, -DVec3::Y, DVec3::Y, col);
            for y in [-1.0, 0.0, 1.0] {
                circle(&mut o, DVec3::Y * y, DVec3::X, DVec3::Z, 0.5, col);
            }
        }
        Shape::Locator if n.kind == "distanceDimension" => {
            if let Some((a, b, _)) = s.distance_of(id) {
                let inv = s.world_matrix(id).inverse();
                let (a, b) = (inv.transform_point3(a), inv.transform_point3(b));
                push_line(&mut o, a, b, col);
                let t = (b - a).normalize_or_zero().any_orthonormal_vector() * 0.1;
                for p in [a, b] {
                    push_line(&mut o, p - t, p + t, col);
                }
            }
        }
        Shape::Locator if n.kind == "ikHandle" => {
            for ax in [DVec3::X, DVec3::Y, DVec3::Z] {
                push_line(&mut o, -ax * 0.3, ax * 0.3, col);
            }
            // a line back to the start joint
            if let Some(sj) = s.rig(id)["start"].as_str() {
                let p = s.world_matrix(id).inverse().transform_point3(s.world_pos(sj));
                push_line(&mut o, DVec3::ZERO, p, col);
            }
        }
        Shape::Locator if n.kind == "clusterHandle" => {
            // the "C" glyph
            let n = 16;
            for i in 0..n {
                let a0 = 0.8 + (std::f64::consts::TAU - 1.6) * i as f64 / n as f64;
                let a1 = 0.8 + (std::f64::consts::TAU - 1.6) * (i + 1) as f64 / n as f64;
                push_line(&mut o, DVec3::new(a0.cos(), a0.sin(), 0.0) * 0.4, DVec3::new(a1.cos(), a1.sin(), 0.0) * 0.4, col);
            }
        }
        Shape::Locator if n.kind == "lattice" => {
            let div = lattice_div(s, id);
            let pts: Vec<DVec3> = s.rig(id)["pts"].as_array().map(|a| a.iter().map(|p| DVec3::new(p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0), p[2].as_f64().unwrap_or(0.0))).collect()).unwrap_or_default();
            if pts.len() == div[0] * div[1] * div[2] {
                let ix = |i, j, k| pts[inca_core::deformers::lattice_index(div, i, j, k)];
                for i in 0..div[0] {
                    for j in 0..div[1] {
                        for k in 0..div[2] {
                            if i + 1 < div[0] {
                                push_line(&mut o, ix(i, j, k), ix(i + 1, j, k), col);
                            }
                            if j + 1 < div[1] {
                                push_line(&mut o, ix(i, j, k), ix(i, j + 1, k), col);
                            }
                            if k + 1 < div[2] {
                                push_line(&mut o, ix(i, j, k), ix(i, j, k + 1), col);
                            }
                        }
                    }
                }
            }
        }
        Shape::Locator => {
            for ax in [DVec3::X, DVec3::Y, DVec3::Z] {
                push_line(&mut o, -ax, ax, col);
            }
        }
        Shape::Curve(c) => {
            // the JS builds the curve line with `sample(16)`
            let pts = c.sample(16);
            for w in pts.windows(2) {
                push_line(&mut o, w[0], w[1], col);
            }
        }
        Shape::Light(l) => {
            // the JS `lightIcon` geometry, one branch per light type
            let z = DVec3::ZERO;
            match l.ty.as_str() {
                "directionalLight" => {
                    for (x, y) in [(-0.3, 0.0), (0.3, 0.0), (0.0, 0.3)] {
                        let a = DVec3::new(x, y, 0.5);
                        let b = DVec3::new(x, y, -0.5);
                        push_line(&mut o, a, b, col);
                        for (dx, dy) in [(0.08, 0.0), (-0.08, 0.0), (0.0, 0.08), (0.0, -0.08)] {
                            push_line(&mut o, b, DVec3::new(x + dx, y + dy, -0.3), col);
                        }
                    }
                }
                "spotLight" => {
                    circle(&mut o, z, DVec3::X, DVec3::Y, 0.15, col);
                    let r = 0.5;
                    let back = -DVec3::Z * 1.2;
                    circle(&mut o, back, DVec3::X, DVec3::Y, r, col);
                    for k in 0..4 {
                        let a = k as f64 * std::f64::consts::FRAC_PI_2;
                        let u = DVec3::X * a.cos() + DVec3::Y * a.sin();
                        push_line(&mut o, u * 0.15, back + u * r, col);
                    }
                    push_line(&mut o, z, -DVec3::Z * 1.5, col);
                }
                "areaLight" => {
                    let c = [DVec3::new(-1.0, -1.0, 0.0), DVec3::new(1.0, -1.0, 0.0), DVec3::new(1.0, 1.0, 0.0), DVec3::new(-1.0, 1.0, 0.0)];
                    for i in 0..4 {
                        push_line(&mut o, c[i], c[(i + 1) % 4], col);
                    }
                    push_line(&mut o, c[0], c[2], col);
                    push_line(&mut o, c[1], c[3], col);
                    push_line(&mut o, z, -DVec3::Z, col);
                }
                "ambientLight" => {
                    circle(&mut o, z, DVec3::X, DVec3::Y, 0.3, col);
                    circle(&mut o, z, DVec3::Y, DVec3::Z, 0.3, col);
                    circle(&mut o, z, DVec3::X, DVec3::Z, 0.3, col);
                    circle_n(&mut o, z, DVec3::X, DVec3::Z, 0.5, 6, col);
                }
                "skyDomeLight" => {
                    circle(&mut o, z, DVec3::X, DVec3::Z, 0.6, col);
                    for k in 0..8 {
                        let a = k as f64 / 8.0 * std::f64::consts::TAU;
                        let d = DVec3::new(a.cos(), 0.0, a.sin());
                        push_line(&mut o, d * 0.6, d * 0.3 + DVec3::Y * 0.5, col);
                    }
                    circle(&mut o, DVec3::Y * 0.5, DVec3::X, DVec3::Z, 0.3, col);
                }
                _ => {
                    // pointLight
                    circle(&mut o, z, DVec3::X, DVec3::Y, 0.25, col);
                    circle(&mut o, z, DVec3::Y, DVec3::Z, 0.25, col);
                    circle(&mut o, z, DVec3::Z, DVec3::X, 0.25, col);
                    for d in [
                        DVec3::new(1.0, 0.0, 0.0),
                        DVec3::new(0.0, 1.0, 0.0),
                        DVec3::new(0.0, 0.0, 1.0),
                        DVec3::new(0.7, 0.7, 0.0),
                        DVec3::new(0.7, -0.7, 0.0),
                        DVec3::new(0.0, 0.7, 0.7),
                        DVec3::new(0.0, 0.7, -0.7),
                        DVec3::new(0.7, 0.0, 0.7),
                        DVec3::new(-0.7, 0.0, 0.7),
                    ] {
                        push_line(&mut o, d * 0.35, d * 0.6, col);
                        push_line(&mut o, -d * 0.35, -d * 0.6, col);
                    }
                }
            }
        }
        Shape::Camera(c) if !c.startup => {
            // JS `cameraIcon`: a body box, a lens cone and two film reels
            let b = [DVec3::new(-0.25, -0.3, 0.6), DVec3::new(0.25, -0.3, 0.6), DVec3::new(0.25, 0.3, 0.6), DVec3::new(-0.25, 0.3, 0.6), DVec3::new(-0.25, -0.3, -0.2), DVec3::new(0.25, -0.3, -0.2), DVec3::new(0.25, 0.3, -0.2), DVec3::new(-0.25, 0.3, -0.2)];
            for (i, j) in [(0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7)] {
                push_line(&mut o, b[i], b[j], col);
            }
            for i in 0..4 {
                let a = i as f64 / 4.0 * std::f64::consts::TAU + std::f64::consts::FRAC_PI_4;
                let b = a + std::f64::consts::FRAC_PI_2;
                let u = DVec3::new(a.cos(), a.sin(), 0.0);
                let v = DVec3::new(b.cos(), b.sin(), 0.0);
                push_line(&mut o, u * 0.12 + DVec3::new(0.0, 0.0, -0.2), u * 0.25 + DVec3::new(0.0, 0.0, -0.6), col);
                push_line(&mut o, u * 0.25 + DVec3::new(0.0, 0.0, -0.6), v * 0.25 + DVec3::new(0.0, 0.0, -0.6), col);
            }
            for zz in [0.15, 0.45] {
                let c = DVec3::new(0.0, 0.45, zz);
                circle_n(&mut o, c, DVec3::Y, DVec3::Z, 0.15, 12, col);
            }
        }
        _ => {}
    }
    o
}

pub fn mat_color(s: &Scene, mid: &str) -> [f32; 3] {
    match s.material(mid) {
        // the flat colour (JS `matsU`); Hardware Texturing samples the map in the shader.
        // Emission is a separate additive vertex attribute, like three.js `emissive`.
        Some(m) => m.pbr().base,
        None => [0.4, 0.4, 0.4],
    }
}

/// Additive emission of a material (JS `emissive` / `incandescence`).
pub fn mat_emission(s: &Scene, mid: &str) -> [f32; 3] {
    match s.material(mid) {
        // surfaceShader is unlit: its outColor is the vertex base, not an added emission
        Some(m) => {
            let p = m.pbr();
            if p.unlit { [0.0; 3] } else { p.emission }
        }
        None => [0.0; 3],
    }
}

/// Scalar the JS multiplies a colour map by (`applyAttrs`: white * base/diffuse).
fn tex_tint(m: &inca_core::materials::Material) -> f32 {
    let f = |k: &str, d: f64| m.attrs.get(k).and_then(|v| v.as_f64()).unwrap_or(d) as f32;
    match m.ty.as_str() {
        "standardSurface" => f("base", 0.8),
        "surfaceShader" => 1.0,
        _ => f("diffuse", 0.8),
    }
}

/// A texture's UV transform, matching three.js `Matrix3.setUvTransform` with its default
/// (0, 0) centre. three.js keeps one transform per texture; the viewport bakes each material
/// channel's transform into its own vertex UV attribute.
#[derive(Clone, Copy)]
pub struct UvXf {
    /// [m00, m01, m10, m11]
    pub m: [f32; 4],
    /// [offsetU, offsetV]
    pub t: [f32; 2],
}

impl Default for UvXf {
    fn default() -> Self {
        UvXf { m: [1.0, 0.0, 0.0, 1.0], t: [0.0; 2] }
    }
}

impl UvXf {
    /// All 2D placement (repeat/offset/coverage/mirror/wrap/...) is baked into the
    /// 256² texture array by `materials::Texture::placed_uv`.
    pub fn from_texture(_t: Option<&inca_core::materials::Texture>) -> Self {
        UvXf::default()
    }

    pub fn uv(&self, uv: [f32; 2]) -> [f32; 2] {
        [self.m[0] * uv[0] + self.m[1] * uv[1] + self.t[0], self.m[2] * uv[0] + self.m[3] * uv[1] + self.t[1]]
    }
}

/// Material maps for one face material: array layers, JS tint and one UV transform per channel.
#[derive(Clone, Copy)]
pub struct MatTex {
    pub color: Option<u32>,
    pub roughness: Option<u32>,
    pub metalness: Option<u32>,
    pub emission: Option<u32>,
    pub alpha: Option<u32>,
    pub specular: Option<u32>,
    pub bump: Option<u32>,
    pub tint: f32,
    /// JS `max(a.emission, 0.0001)` for a Standard Surface emission map (1 otherwise).
    pub emission_scale: f32,
    pub bump_scale: f32,
    /// Bits for maps connected from `outAlpha`: color, roughness, metalness, emission,
    /// alpha/opacity, specular, bump. Those channels sample alpha instead of RGB.
    pub alpha_src: u8,
    /// Per-channel UV transforms in the order color, roughness, metalness, emission, alpha,
    /// specular, bump (the same order as the map slots in `mesh_textures`).
    pub uv_xf: [UvXf; 7],
}

impl Default for MatTex {
    fn default() -> Self {
        MatTex { color: None, roughness: None, metalness: None, emission: None, alpha: None, specular: None, bump: None, tint: 1.0, emission_scale: 1.0, bump_scale: 1.0, alpha_src: 0, uv_xf: [UvXf::default(); 7] }
    }
}

/// Make sure a texture is in the GPU array; returns its layer.
fn ensure_texture(g: &mut crate::viewport::gpu::Gpu, s: &Scene, t: &inca_core::materials::Texture) -> Option<u32> {
    let mut h = DefaultHasher::new();
    t.ty.hash(&mut h);
    serde_json::to_string(&t.attrs).unwrap_or_default().hash(&mut h);
    if let Some(p) = s.place_of(t) {
        serde_json::to_string(&p.attrs).unwrap_or_default().hash(&mut h);
    }
    let project = s.project.clone();
    let place = s.place_of(t).map(|p| p.attrs.clone());
    g.texture_layer(&t.id, h.finish(), || inca_core::materials::viewport_texture_pixels(t, place.as_ref(), project.as_deref()))
}

/// Upload the linear 16-bit height version of a bump texture to its own GPU array.
fn ensure_bump(g: &mut crate::viewport::gpu::Gpu, s: &Scene, t: &inca_core::materials::Texture, layer: u32) {
    let mut h = DefaultHasher::new();
    t.ty.hash(&mut h);
    serde_json::to_string(&t.attrs).unwrap_or_default().hash(&mut h);
    if let Some(p) = s.place_of(t) {
        serde_json::to_string(&p.attrs).unwrap_or_default().hash(&mut h);
    }
    let project = s.project.clone();
    let place = s.place_of(t).map(|p| p.attrs.clone());
    g.bump_texture_layer(&t.id, layer, h.finish(), || inca_core::materials::viewport_bump_pixels(t, place.as_ref(), project.as_deref()));
}

fn texture_slot(g: &mut crate::viewport::gpu::Gpu, s: &Scene, mat: &inca_core::materials::Material, slot: &str) -> Option<(inca_core::materials::Texture, u32, bool)> {
    let tid = mat.maps.get(slot)?.as_str()?;
    let t = s.texture(tid)?;
    let layer = ensure_texture(g, s, &t)?;
    Some((t, layer, mat.map_out(slot) == "outAlpha"))
}

/// Map layers of every material used by a mesh (empty = no maps).
fn mesh_textures(g: &mut crate::viewport::gpu::Gpu, s: &Scene, m: &inca_core::scene::MeshShape) -> std::collections::HashMap<String, MatTex> {
    let mut out = std::collections::HashMap::new();
    let mut ids: Vec<&String> = vec![&m.material];
    if let Some(fm) = &m.mesh.fm {
        ids.extend(fm.iter().flatten());
    }
    for mid in ids {
        if out.contains_key(mid) {
            continue;
        }
        let Some(mat) = s.material(mid) else { continue };
        let color = texture_slot(g, s, &mat, mat.color_attr());
        let (rough, metal, emission_slot, alpha, spec, bump) = match mat.ty.as_str() {
            "standardSurface" => (
                texture_slot(g, s, &mat, "specularRoughness"),
                texture_slot(g, s, &mat, "metalness"),
                texture_slot(g, s, &mat, "emissionColor"),
                texture_slot(g, s, &mat, "opacity"),
                None,
                texture_slot(g, s, &mat, "bump"),
            ),
            "surfaceShader" => (None, None, None, None, None, None),
            ty => (
                None,
                None,
                texture_slot(g, s, &mat, "incandescence"),
                texture_slot(g, s, &mat, "transparency"),
                if ty == "lambert" { None } else { texture_slot(g, s, &mat, "specularColor") },
                texture_slot(g, s, &mat, "bump"),
            ),
        };
        // Maya: bump 0 means no bump, not three.js' "bumpScale defaults to 1".
        let bump_amount = mat.attrs.get("bump").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0);
        if bump_amount > 0.0 {
            if let Some((t, layer, _)) = &bump {
                ensure_bump(g, s, t, *layer);
            }
        }
        let mut alpha_src = 0u8;
        let mut take = |bit: u8, s: Option<&(inca_core::materials::Texture, u32, bool)>| -> Option<u32> {
            let (_, layer, alpha) = s?;
            if *alpha {
                alpha_src |= 1 << bit;
            }
            Some(*layer)
        };
        let mut mt = MatTex::default();
        mt.color = take(0, color.as_ref());
        mt.roughness = take(1, rough.as_ref());
        mt.metalness = take(2, metal.as_ref());
        mt.emission = take(3, emission_slot.as_ref());
        mt.alpha = take(4, alpha.as_ref());
        mt.specular = take(5, spec.as_ref());
        mt.bump = if bump_amount > 0.0 { take(6, bump.as_ref()) } else { None };
        mt.alpha_src = alpha_src;
        let uv_src = [color.as_ref(), rough.as_ref(), metal.as_ref(), emission_slot.as_ref(), alpha.as_ref(), spec.as_ref(), bump.as_ref()];
        mt.uv_xf = uv_src.map(|s| UvXf::from_texture(s.map(|(t, _, _)| t)));
        mt.tint = tex_tint(&mat);
        if mat.ty == "standardSurface" {
            mt.emission_scale = mat.attrs.get("emission").and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0001) as f32;
        }
        // Maya's bump depth 1 is a gentle normal offset; the raw height-map derivative
        // used by the shader is much stronger, so map 1 -> 0.1.
        mt.bump_scale = bump_amount as f32 * 0.1;
        out.insert(mid.clone(), mt);
    }
    out
}

/// JS `applyAttrs` alpha map slot: Standard Surface uses `opacity`, the classic materials use
/// `transparency`; a Surface Shader has none.
fn mat_has_alpha_map(m: &inca_core::materials::Material) -> bool {
    let slot = match m.ty.as_str() {
        "standardSurface" => "opacity",
        "surfaceShader" => return false,
        _ => "transparency",
    };
    m.maps.get(slot).and_then(|v| v.as_str()).is_some()
}

fn mesh_has_alpha_map(s: &Scene, m: &inca_core::scene::MeshShape) -> bool {
    let mut ids: Vec<&String> = vec![&m.material];
    if let Some(fm) = &m.mesh.fm {
        ids.extend(fm.iter().flatten());
    }
    ids.into_iter().any(|mid| s.material(mid).is_some_and(|m| mat_has_alpha_map(&m)))
}

/// Key for the GPU cache of a mesh node: geometry revision, smoothing and material colours.
pub fn mesh_key(s: &Scene, id: &str, divisions: u32) -> u64 {
    let mut h = DefaultHasher::new();
    let Some(n) = s.node(id) else { return 0 };
    n.rev.hash(&mut h);
    if let Some(m) = n.mesh() {
        m.smooth_level.hash(&mut h);
        divisions.clamp(1, 4).hash(&mut h);
        m.material.hash(&mut h);
        let mut mats: Vec<&String> = vec![&m.material];
        if let Some(fm) = &m.mesh.fm {
            mats.extend(fm.iter().flatten());
        }
        mats.sort();
        mats.dedup();
        for mid in mats {
            for c in mat_color(s, mid) {
                hash_f(&mut h, c);
            }
            for c in mat_emission(s, mid) {
                hash_f(&mut h, c);
            }
            // UV transforms and map layers are baked into the vertex buffer, so texture edits
            // (and the bump strength) rebuild it.
            if let Some(mat) = s.material(mid.as_str()) {
                mat.attrs.get("bump").and_then(|v| v.as_f64()).map(|v| v.to_bits()).hash(&mut h);
                for slot in inca_core::materials::mat_type(&mat.ty).mappable {
                    if let Some(t) = mat.maps.get(*slot).and_then(|v| v.as_str()).and_then(|tid| s.texture(tid)) {
                        t.id.hash(&mut h);
                        t.ty.hash(&mut h);
                        mat.map_out(slot).hash(&mut h);
                        serde_json::to_string(&t.attrs).unwrap_or_default().hash(&mut h);
                        if let Some(p) = s.place_of(&t) {
                            serde_json::to_string(&p.attrs).unwrap_or_default().hash(&mut h);
                        }
                    }
                }
            }
        }
    }
    h.finish()
}

/// Cache key for a mesh's component dots: mode, geometry, the relevant selection and
/// soft-selection settings. Deliberately not `Scene::rev`: camera moves, object transforms and
/// animation bump that every frame but leave the dots (which live in object space) unchanged.
fn points_key(s: &Scene, id: &str, mode: CompMode, soft: Option<(f64, bool)>) -> u64 {
    let mut h = DefaultHasher::new();
    if let Some(n) = s.node(id) {
        n.rev.hash(&mut h);
    }
    mode.hash(&mut h);
    if let Some(cs) = s.comp.get(id) {
        match mode {
            CompMode::Vertex => {
                cs.v.len().hash(&mut h);
                for v in &cs.v {
                    v.hash(&mut h);
                }
            }
            CompMode::Face => {
                cs.f.len().hash(&mut h);
                for f in &cs.f {
                    f.hash(&mut h);
                }
            }
            CompMode::Edge => {}
        }
    }
    soft.map(|(r, lin)| (r.to_bits(), lin)).hash(&mut h);
    h.finish()
}

/// Cache key for the Display > Polygons > Face Centers dots. Selected faces only change the
/// colour in face component mode, so the component mode is part of the key along with the
/// geometry revision and, in face mode, the face selection.
fn face_centers_key(s: &Scene, id: &str) -> u64 {
    let mut h = DefaultHasher::new();
    if let Some(n) = s.node(id) {
        n.rev.hash(&mut h);
    }
    s.comp_mode.hash(&mut h);
    if s.comp_mode == Some(CompMode::Face) {
        let cs = s.comp_sel(id);
        cs.f.len().hash(&mut h);
        for f in &cs.f {
            f.hash(&mut h);
        }
    }
    h.finish()
}

/// One dot per vertex face corner, coloured like the JS overlay (selected, soft falloff,
/// plain). Duplicating the dot per adjacent face normal lets backface culling hide a dot
/// only when every adjacent face is turned away, which one dot per vertex cannot express.
fn component_points(s: &Scene, id: &str, soft: Option<(f64, bool)>, mesh_cache: &mut MeshCache) -> Vec<PointVertex> {
    let Some(pm) = s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return vec![] };
    let cs = s.comp_sel(id);
    let weights: HashMap<u32, f64> = match soft {
        Some((r, lin)) if !cs.v.is_empty() => soft_weights(s, id, &cs.v.iter().copied().collect::<Vec<_>>(), r, lin).into_iter().collect(),
        _ => HashMap::new(),
    };
    let topo = mesh_cache.topo(s, id);
    let geo = mesh_cache.faces(s, id);
    let mut pts = Vec::with_capacity(pm.v.len());
    for (i, p) in pm.v.iter().enumerate() {
        let i = i as u32;
        let color = if cs.v.contains(&i) {
            [1.0, 230.0 / 255.0, 0.0, 1.0]
        } else if let Some(&w) = weights.get(&i) {
            let c = falloff_color(w);
            [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
        } else {
            [194.0 / 255.0, 58.0 / 255.0, 214.0 / 255.0, 1.0]
        };
        let fs = topo.as_ref().map(|t| &t.vert_faces[i as usize]);
        let ns = match (fs, geo.as_ref()) {
            (Some(fs), Some(geo)) if !fs.is_empty() => fs.iter().map(|&f| to_f32(geo.normals[f].normalize_or_zero())).collect::<Vec<_>>(),
            // no topology (or an isolated vertex): a zero normal is never culled
            _ => vec![[0.0; 3]],
        };
        for n in ns {
            pts.push(PointVertex { pos: to_f32(*p), color, normal: n });
        }
    }
    pts
}

/// One dot per face centre, as the JS face-mode overlay: selected faces orange, the rest blue.
/// The face normal lets the shader cull dots of back-facing faces.
fn face_center_points(s: &Scene, id: &str, geo: &FaceGeo) -> Vec<PointVertex> {
    // only highlight selected faces while face components are being edited; the stored
    // component sets survive object mode, but the dots are plain then
    let cs = if s.comp_mode == Some(CompMode::Face) { s.comp_sel(id) } else { Default::default() };
    let mut pts = Vec::with_capacity(geo.centers.len());
    for (fi, (&c, &n)) in geo.centers.iter().zip(&geo.normals).enumerate() {
        let color = if cs.f.contains(&fi) {
            [C_FACE_SEL[0], C_FACE_SEL[1], C_FACE_SEL[2], 1.0]
        } else {
            [C_DOT[0], C_DOT[1], C_DOT[2], 1.0]
        };
        pts.push(PointVertex { pos: to_f32(c), color, normal: to_f32(n.normalize_or_zero()) });
    }
    pts
}

/// Background colours (top, bottom) per Alt+B mode, as the JS `BG` table:
/// grey, black, dark grey, light grey, gradient.
pub const BG_MODES: [&str; 5] = ["Gray", "Black", "Dark Gray", "Light Gray", "Gradient"];

fn hex(c: u32) -> [f32; 4] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0, 1.0]
}

pub fn background(mode: usize) -> ([f32; 4], [f32; 4]) {
    match mode {
        1 => (hex(0x000000), hex(0x000000)),
        2 => (hex(0x3a3a3a), hex(0x3a3a3a)),
        3 => (hex(0xa0a0a0), hex(0xa0a0a0)),
        4 => (hex(0x8a8f96), hex(0x3d3f42)),
        _ => (hex(0x6b6b6b), hex(0x6b6b6b)),
    }
}

/// The sky dome light that supplies the viewport environment, mirroring the JS
/// `Viewport.prepareScene`: the last visible sky dome in "Use All Lights".
#[derive(Clone, Debug)]
pub struct SkyLight {
    pub file: String,
    pub color: [f64; 3],
    pub intensity: f64,
    pub show_background: bool,
}

pub fn sky_light(s: &Scene, vp: &Viewport) -> Option<SkyLight> {
    if vp.lights != LightMode::All {
        return None;
    }
    let mut found = None;
    for n in s.nodes.values() {
        let Shape::Light(l) = &n.shape else { continue };
        if l.ty != "skyDomeLight" || !s.is_visible(&n.id) {
            continue;
        }
        let color = l
            .attrs
            .get("color")
            .and_then(|c| c.as_array())
            .map(|a| [a[0].as_f64().unwrap_or(1.0).max(0.0), a[1].as_f64().unwrap_or(1.0).max(0.0), a[2].as_f64().unwrap_or(1.0).max(0.0)])
            .unwrap_or([1.0; 3]);
        found = Some(SkyLight {
            file: l.attrs.get("textureFile").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            color,
            intensity: l.attrs.get("intensity").and_then(|v| v.as_f64()).unwrap_or(1.0),
            show_background: l.attrs.get("showBackground").and_then(|v| v.as_bool()).unwrap_or(true),
        });
    }
    found
}

/// Resolved `textureFile` of the active sky dome, for `Gpu::prepare_sky`.
pub fn sky_texture_file(s: &Scene, vp: &Viewport) -> Option<String> {
    sky_light(s, vp).and_then(|l| (!l.file.is_empty()).then_some(l.file))
}

pub fn frame_uniform(s: &Scene, vp: &Viewport, cv: &CamView, bg_mode: usize) -> FrameUniform {
    let (bg_top, bg_bottom) = background(bg_mode);
    let m4 = |m: DMat4| m.as_mat4().to_cols_array_2d();
    let mut lights = [GpuLight { pos: [0.0; 4], dir: [0.0; 4], color: [0.0; 4], params: [0.0; 4], half_u: [0.0; 4], half_v: [0.0; 4] }; MAX_LIGHTS];
    let mut shadow_mats = [[[0.0; 4]; 4]; MAX_LIGHTS];
    let mut shadow_info = [[-1.0, 0.0, 0.0, 0.0]; MAX_LIGHTS];
    let mut shadow_layer = 0u32;
    let shadows_on = vp.shadows && vp.lights == LightMode::All;
    let mut count = 0;
    let light_mode = match vp.lights {
        LightMode::Default => 0.0,
        LightMode::All => 1.0,
        LightMode::Flat => 2.0,
        LightMode::None => 3.0,
    };
    // JS prepareScene: the last visible sky dome in "Use All Lights" becomes the scene
    // environment; it is not fed to the punctual light loop (three.js intensity stays 0).
    // sky.x = 0 none, 1 procedural fallback, 2 equirect texture (patched back to 1 by the
    // renderer when the file fails to load).
    let mut sky = [0.0; 4];
    let mut sky_col = [0.0, 0.0, 0.0, 1.0];
    sky[2] = (cv.fov_y * 0.5).tan() as f32;
    sky[3] = cv.size[0] / cv.size[1].max(1.0);
    if let Some(l) = sky_light(s, vp) {
        sky[0] = if l.file.is_empty() { 1.0 } else { 2.0 };
        sky[1] = if l.show_background { 1.0 } else { 0.0 };
        sky_col = [l.color[0] as f32, l.color[1] as f32, l.color[2] as f32, l.intensity as f32];
    }
    if vp.lights == LightMode::All {
        for n in s.nodes.values() {
            if count >= MAX_LIGHTS {
                break;
            }
            let Shape::Light(l) = &n.shape else { continue };
            if !s.is_visible(&n.id) || l.ty == "skyDomeLight" {
                continue;
            }
            let wm = s.world_matrix(&n.id);
            let pos = wm.transform_point3(DVec3::ZERO);
            let dir = wm.transform_vector3(-DVec3::Z).normalize();
            // JS `syncLight`: RectAreaLight width/height = 2 * |scale.x| / 2 * |scale.y|, i.e.
            // the local axes scaled by the object. These are half-axis vectors for the shader.
            let (half_u, half_v) = if l.ty == "areaLight" {
                let u = wm.transform_vector3(DVec3::X);
                let v = wm.transform_vector3(DVec3::Y);
                ([u.x as f32, u.y as f32, u.z as f32, 0.0], [v.x as f32, v.y as f32, v.z as f32, 0.0])
            } else {
                ([0.0; 4], [0.0; 4])
            };
            let col = l.attrs.get("color").and_then(|c| c.as_array()).map(|a| [a[0].as_f64().unwrap_or(1.0), a[1].as_f64().unwrap_or(1.0), a[2].as_f64().unwrap_or(1.0)]).unwrap_or([1.0; 3]);
            let i = l.attrs.get("intensity").and_then(|v| v.as_f64()).unwrap_or(1.0);
            let ty = match l.ty.as_str() {
                "ambientLight" => 0.0,
                "directionalLight" => 1.0,
                "pointLight" => 2.0,
                "spotLight" => 3.0,
                "areaLight" => 4.0,
                _ => 0.0,
            };
            let cone = l.attrs.get("coneAngle").and_then(|v| v.as_f64()).unwrap_or(40.0).to_radians() / 2.0;
            let pen = l.attrs.get("penumbraAngle").and_then(|v| v.as_f64()).unwrap_or(0.0).to_radians();
            let outer = (cone + pen.max(0.0)).cos();
            let inner = (cone + pen.min(0.0)).cos().max(outer + 1e-4);
            let decay = l.attrs.get("decayRate").and_then(|v| v.as_f64()).unwrap_or(0.0);
            // JS `syncLight`: L.castShadow = !!a.shadows, L.shadow.radius = a.shadowRadius || 1;
            // three.js only renders maps while `shadowMap.enabled`, which needs Use All Lights.
            if shadows_on && (vp.all_shadows || l.attrs.get("shadows").and_then(|v| v.as_bool()).unwrap_or(false)) {
                let radius = l.attrs.get("shadowRadius").and_then(|v| v.as_f64()).unwrap_or(2.0).max(0.0) as f32;
                let radius = if radius > 0.0 { radius } else { 1.0 };
                let up = if dir.dot(DVec3::Y).abs() > 0.999 { DVec3::Z } else { DVec3::Y };
                let view = DMat4::look_at_rh(pos, pos + dir, up);
                match ty as i32 {
                    1 if shadow_layer < SHADOW_LAYERS => {
                        let proj = DMat4::orthographic_rh(-25.0, 25.0, -25.0, 25.0, 0.1, 500.0);
                        shadow_mats[count] = m4(proj * view);
                        shadow_info[count] = [shadow_layer as f32, 1.0, radius, 0.0];
                        shadow_layer += 1;
                    }
                    2 if shadow_layer + 6 <= SHADOW_LAYERS => {
                        // point light: six faces are generated by the renderer; the shader
                        // only needs the first layer and the shared perspective constants
                        shadow_info[count] = [shadow_layer as f32, 3.0, radius, 0.0];
                        shadow_layer += 6;
                    }
                    3 if shadow_layer < SHADOW_LAYERS => {
                        // three.js SpotLightShadow: fov = 2 * light.angle, near 0.5, far 500
                        let angle = (cone + pen.max(0.0)).min(89f64.to_radians());
                        let proj = DMat4::perspective_rh(angle * 2.0, 1.0, 0.5, 500.0);
                        shadow_mats[count] = m4(proj * view);
                        shadow_info[count] = [shadow_layer as f32, 2.0, radius, 0.0];
                        shadow_layer += 1;
                    }
                    _ => {}
                }
            }
            lights[count] = GpuLight {
                pos: [pos.x as f32, pos.y as f32, pos.z as f32, ty],
                dir: [dir.x as f32, dir.y as f32, dir.z as f32, 0.0],
                color: [(col[0] * i) as f32, (col[1] * i) as f32, (col[2] * i) as f32, 1.0],
                params: [outer as f32, inner as f32, decay as f32, 0.0],
                half_u,
                half_v,
            };
            count += 1;
        }
    }
    FrameUniform {
        view_proj: m4(cv.gpu_view_proj()),
        view: m4(cv.view),
        cam_pos: [cv.eye.x as f32, cv.eye.y as f32, cv.eye.z as f32, if cv.ortho { 1.0 } else { 0.0 }],
        cam_dir: [cv.fwd.x as f32, cv.fwd.y as f32, cv.fwd.z as f32, 0.0],
        bg_top,
        bg_bottom,
        mode: [light_mode, count as f32, if vp.xray { 1.0 } else { 0.0 }, if vp.backface { 1.0 } else { 0.0 }],
        post: [vp.exposure, vp.gamma.max(0.05), cv.size[0].max(1.0), cv.size[1].max(1.0)],
        render: [0.0, 0.0, 0.0, if vp.beauty { 0.0 } else { 1.0 }],
        sky,
        sky_col,
        lights,
        shadow_mats,
        shadow_info,
    }
}

/// Which mesh pass a material uses: three.js puts transmissive materials in their own list
/// and draws them after the opaque scene, while alpha-mapped / x-ray meshes are transparent.
fn mesh_pass(pbr: &inca_core::materials::Pbr, xray: bool, alpha_map: bool) -> Pass {
    if pbr.transmission > 0.0 && !xray {
        Pass::MeshTransmission
    } else if xray || pbr.opacity < 0.99 || alpha_map {
        Pass::MeshBlend
    } else {
        Pass::Mesh
    }
}

/// Camera-attached Maya `imagePlane` quads for the active camera, far to near.
/// World-space metrics of a camera-locked image plane, in the camera's local frame.
pub(crate) struct LockedPlaneMetrics {
    /// Centre in camera space (x right, y up, -z forward).
    pub center: DVec3,
    pub world_w: f64,
    pub world_h: f64,
}

pub(crate) fn locked_plane_metrics(p: &ImagePlaneShape, cam: &CamShape) -> LockedPlaneMetrics {
    let film_aspect = (cam.horizontal_film_aperture / cam.vertical_film_aperture).max(1e-6);
    let depth = p.depth.max(1e-3);
    let (view_w, view_h) = if cam.ortho {
        (cam.ortho_width, cam.ortho_width / film_aspect)
    } else {
        let h = 2.0 * depth * (cam.fov_y(film_aspect) * 0.5).tan();
        (h * film_aspect, h)
    };
    let h_ap = cam.horizontal_film_aperture.max(1e-6);
    let v_ap = cam.vertical_film_aperture.max(1e-6);
    let squeeze = p.squeeze_correction.clamp(1e-3, 1e3);
    LockedPlaneMetrics {
        center: DVec3::new(view_w * (p.offset_x / h_ap), view_h * (p.offset_y / v_ap), -depth),
        world_w: view_w * (p.size_x / h_ap) / squeeze,
        world_h: view_h * (p.size_y / v_ap),
    }
}

/// Attached planes default to visible through any camera; Display Only If Current
/// restricts them to the camera they hang under. Free planes use their look-through camera.
fn image_plane_visible(p: &ImagePlaneShape, parent: Option<&str>, active_id: &str, active_name: &str) -> bool {
    if !p.display_only_if_current {
        return true;
    }
    if p.locked_to_camera {
        return parent.is_none_or(|id| id == active_id);
    }
    p.look_through_camera.is_empty() || p.look_through_camera == active_name
}

/// World-space outline of the image plane quad (four edges, eight vertices).
fn plane_frame_lines(model: Mat4, color: [f32; 4]) -> Vec<LineVertex> {
    let p = [
        model.transform_point3(glam::vec3(-1.0, -1.0, 0.0)),
        model.transform_point3(glam::vec3(1.0, -1.0, 0.0)),
        model.transform_point3(glam::vec3(1.0, 1.0, 0.0)),
        model.transform_point3(glam::vec3(-1.0, 1.0, 0.0)),
    ];
    let mut lines = Vec::with_capacity(8);
    for i in 0..4 {
        for pos in [p[i], p[(i + 1) % 4]] {
            lines.push(LineVertex { pos: pos.to_array(), color, ..Default::default() });
        }
    }
    lines
}

fn image_plane_draws(s: &Scene, cv: &CamView, g: &mut Gpu, cam: Option<&str>, show_frames: bool) -> Vec<DrawCmd> {
    let Some(cam_id) = cam else { return vec![] };
    let active_name = s.name_of(cam_id);
    let mut out: Vec<(f32, DrawCmd)> = vec![];
    // plane id, current image key and its frameCache limit
    let mut frames: Vec<(String, String, i32)> = vec![];
    for n in s.nodes.values() {
        if !s.is_visible(&n.id) {
            continue;
        }
        let Shape::ImagePlane(p) = &n.shape else { continue };
        // Attached planes default to being visible through any camera; Display Only If
        // Current restricts them to the camera they hang under.
        if !image_plane_visible(p, n.parent.as_deref(), cam_id, &active_name) {
            continue;
        }
        let squeeze = p.squeeze_correction.clamp(1e-3, 1e3);
        let (model, plane_aspect, center) = if p.locked_to_camera {
            let Some(parent_id) = n.parent.as_deref() else { continue };
            let Some(pcam) = s.node(parent_id).and_then(|n| match &n.shape {
                Shape::Camera(c) => Some(c),
                _ => None,
            }) else {
                continue;
            };
            let parent_wm = s.world_matrix(parent_id);
            let m = locked_plane_metrics(p, pcam);
            let model = parent_wm.as_mat4()
                * Mat4::from_translation(m.center.as_vec3())
                * Mat4::from_rotation_z((p.rotate as f32).to_radians())
                * Mat4::from_scale(glam::vec3((m.world_w * 0.5) as f32, (m.world_h * 0.5) as f32, 1.0));
            let center = parent_wm.transform_point3(m.center);
            (model, (m.world_w / m.world_h.max(1e-6)) as f32, center)
        } else {
            let center = DVec3::new(p.image_center_x, p.image_center_y, p.image_center_z);
            let (sin, cos) = p.rotate.to_radians().sin_cos();
            let right = cv.right * cos + cv.up * sin;
            let up = cv.up * cos - cv.right * sin;
            let sx = (p.width.max(1e-6) / squeeze * 0.5) as f32;
            let sy = (p.height.max(1e-6) * 0.5) as f32;
            let model = Mat4::from_cols(
                (right.as_vec3() * sx).extend(0.0),
                (up.as_vec3() * sy).extend(0.0),
                (right.cross(up).normalize().as_vec3()).extend(0.0),
                glam::vec3(center.x as f32, center.y as f32, center.z as f32).extend(1.0),
            );
            (model, (p.width.max(1e-6) / squeeze / p.height.max(1e-6)) as f32, center)
        };
        let dist = (center - cv.eye).length() as f32;
        // The frame is the shape's outline, so it also shows with no image or with the
        // image hidden by the display mode.
        if show_frames && p.frame_visibility {
            out.push((dist, DrawCmd {
                pass: Pass::LinesUnder,
                geo: Geo::TransientLines(plane_frame_lines(model, C_WIRE)),
                u: DrawUniform::new(Mat4::IDENTITY),
            }));
        }
        if p.display_mode == 0 || p.ty > 2 {
            continue;
        }
        let (key, [img_w, img_h]) = if p.ty == 2 {
            let file = p.image_name.trim();
            if file.is_empty() {
                continue;
            }
            let resolved = inca_core::sky::resolve_path(s.project.as_deref(), file).to_string_lossy().replace('\\', "/");
            let frame = p.movie_frame();
            let key = format!("movie:{resolved}:{frame}");
            if let Some(dims) = g.image_plane_texture_dims(&key) {
                (key, dims)
            } else {
                let Ok(movie) = inca_core::movie::decode_frame(&resolved, frame) else { continue };
                let Some((_, _, dims)) = g.image_plane_texture_rgba(&key, movie.width, movie.height, &movie.pixels) else { continue };
                (key, dims)
            }
        } else if p.ty == 1 {
            let Some(t) = s.texture(&p.source_texture).or_else(|| s.textures().into_iter().find(|t| t.name == p.source_texture)) else { continue };
            if t.ty == "file" {
                let file = t.attrs.get("fileTextureName").and_then(|v| v.as_str()).unwrap_or("");
                if file.trim().is_empty() {
                    continue;
                }
                let raw = t.attrs.get("colorSpace").and_then(|v| v.as_str()) == Some("Raw");
                let place = s.place_of(&t).map(|p| p.attrs.clone());
                if let Some(place) = place {
                    let Some((w, h, px)) = inca_core::materials::placed_file_pixels(&t, Some(&place), s.project.as_deref(), 2048) else { continue };
                    let mut hash = DefaultHasher::new();
                    serde_json::to_string(&t.attrs).unwrap_or_default().hash(&mut hash);
                    serde_json::to_string(&place).unwrap_or_default().hash(&mut hash);
                    let key = format!("texture-placed:{}:{:x}", t.id, hash.finish());
                    let Some((key, _, dims)) = g.image_plane_texture_rgba(&key, w, h, &px) else { continue };
                    (key, dims)
                } else {
                    let Some((key, _, dims)) = g.image_plane_texture_ex(file, s.project.as_deref(), raw) else { continue };
                    (key, dims)
                }
            } else {
                let place = s.place_of(&t).map(|p| p.attrs.clone());
                let Some(px) = inca_core::materials::viewport_texture_pixels(&t, place.as_ref(), s.project.as_deref()) else { continue };
                let mut h = DefaultHasher::new();
                t.ty.hash(&mut h);
                serde_json::to_string(&t.attrs).unwrap_or_default().hash(&mut h);
                if let Some(p) = &place {
                    serde_json::to_string(p).unwrap_or_default().hash(&mut h);
                }
                let key = format!("texture:{}:{:x}", t.id, h.finish());
                let size = inca_core::materials::VIEW_TEX_SIZE;
                let Some((key, _, dims)) = g.image_plane_texture_rgba(&key, size, size, &px) else { continue };
                (key, dims)
            }
        } else {
            let file = p.current_image();
            if file.trim().is_empty() {
                continue;
            }
            let Some((key, _, dims)) = g.image_plane_texture(&file, s.project.as_deref()) else { continue };
            (key, dims)
        };
        let Some(bind_key) = g.image_plane_bind_key(&key, p.texture_filter) else { continue };
        frames.push((n.id.clone(), key.clone(), p.frame_cache));
        let full = p.coverage[0] <= 1 || p.coverage[1] <= 1;
        let (cov_x, cov_y, cov_w, cov_h) = if full {
            (0u32, 0u32, img_w, img_h)
        } else {
            let x = p.coverage_origin[0].max(0).min(img_w as i32 - 1) as u32;
            let y = p.coverage_origin[1].max(0).min(img_h as i32 - 1) as u32;
            let w = p.coverage[0].max(1).min((img_w - x) as i32) as u32;
            let h = p.coverage[1].max(1).min((img_h - y) as i32) as u32;
            (x, y, w, h)
        };
        let cov_aspect = (cov_w as f32 / cov_h.max(1) as f32).max(1e-6);
        let u0 = cov_x as f32 / img_w as f32;
        let v0 = 1.0 - (cov_y + cov_h) as f32 / img_h as f32;
        let cw = cov_w as f32 / img_w as f32;
        let ch = cov_h as f32 / img_h as f32;
        let v = |x: f32, y: f32, u: f32, v: f32| MeshVertex { pos: [x, y, 0.0], uv: [u, v], tex: [-1.0, 1.0], ..Default::default() };
        let verts = vec![
            v(-1.0, 1.0, 0.0, 0.0),
            v(-1.0, -1.0, 0.0, 1.0),
            v(1.0, -1.0, 1.0, 1.0),
            v(-1.0, 1.0, 0.0, 0.0),
            v(1.0, -1.0, 1.0, 1.0),
            v(1.0, 1.0, 1.0, 0.0),
        ];
        let mut u = DrawUniform::new(model);
        u.params = [p.display_mode as f32, p.fit as f32, p.alpha_gain as f32, 0.0];
        u.params2 = [cov_aspect, plane_aspect, if p.maintain_ratio { 1.0 } else { 0.0 }, 0.0];
        u.tint = [p.color_gain[0], p.color_gain[1], p.color_gain[2], 1.0];
        u.spec = [p.color_offset[0], p.color_offset[1], p.color_offset[2], 0.0];
        u.image = [u0, v0, cw, ch];
        u.shadow = [0.0; 4];
        out.push((dist, DrawCmd { pass: Pass::ImagePlane, geo: Geo::ImagePlane(bind_key, verts), u }));
    }
    let keep: HashSet<String> = frames.iter().map(|f| f.1.clone()).collect();
    for (id, key, cache) in &frames {
        g.touch_image_frame(id, key, *cache, &keep);
    }
    let live: HashSet<String> = s.nodes.values().filter(|n| matches!(&n.shape, Shape::ImagePlane(_))).map(|n| n.id.clone()).collect();
    g.forget_image_planes(&live, &keep);
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.into_iter().map(|(_, d)| d).collect()
}

/// Visual overrides for the active live surface (Live Constraint Options).
#[derive(Clone, Copy, Debug)]
pub struct LiveConstraintStyle {
    pub wire_overlay: bool,
    pub wire_color: [f32; 3],
    pub mesh_color: bool,
    pub color: [f32; 3],
    pub mesh_alpha: bool,
    pub alpha: f32,
}

/// Maya draws backface/silhouette wire edges of the live surface in a bright, unlit tone
/// of the mesh colour, while the front wire overlay keeps the chosen wire colour.
fn live_backface_wire(ls: &LiveConstraintStyle) -> [f32; 3] {
    let c = if ls.mesh_color { ls.color } else { ls.wire_color };
    c.map(|x| x.clamp(0.0, 1.0).powf(1.0 / 2.2))
}

/// Draw list for one viewport; uploads changed meshes.
pub fn build_draws(
    s: &Scene,
    vp: &Viewport,
    cv: &CamView,
    g: &mut Gpu,
    smooth_cache: &mut std::collections::HashMap<String, (u64, Arc<PolyMesh>)>,
    live: &std::collections::HashSet<String>,
    mesh_cache: &mut MeshCache,
    soft: Option<(f64, bool)>,
    smooth_divisions: u32,
    soft_hard: &std::collections::HashSet<String>,
    live_surface: Option<&str>,
    live_style: Option<LiveConstraintStyle>,
) -> Vec<DrawCmd> {
    let active_cam = camera_id(s, &vp.camera);
    let live_style = if vp.beauty { None } else { live_style };
    let live_surface = live_surface.filter(|_| live_style.is_some());
    let mut draws: Vec<DrawCmd> = image_plane_draws(s, cv, g, active_cam.as_deref(), !vp.beauty);
    // transparent meshes, sorted back-to-front like three.js's transparent pass
    let mut blend_draws: Vec<(f32, DrawCmd)> = vec![];
    // transmissive meshes, also sorted back-to-front (three.js sorts its transmission list)
    let mut trans_draws: Vec<(f32, DrawCmd)> = vec![];
    if vp.grid {
        // drawn first without depth so any geometry (e.g. a ground plane) covers it
        draws.push(DrawCmd { pass: Pass::LinesUnder, geo: Geo::TransientLines(grid_lines(cv, vp.grid_cfg)), u: DrawUniform::new(Mat4::IDENTITY) });
    }
    let hilite = s.hilite();
    let lead = s.lead().cloned();
    let affected = if vp.show_sel_highlight && !s.sel.is_empty() && !vp.beauty { s.affected_by(&s.sel) } else { Default::default() };
    for id in s.all_dag(false) {
        if !s.is_visible(&id) {
            continue;
        }
        if let Some(iso) = &vp.isolate {
            if !iso.iter().any(|r| r == &id || s.is_ancestor(r, &id)) {
                continue;
            }
        }
        let n = s.node(&id).unwrap();
        if !vp.shows(n) || (vp.beauty && !matches!(n.shape, Shape::Mesh(_))) {
            continue;
        }
        // Display layer per-object overrides: shading/texturing, bounding-box LOD and colour.
        let layer = s.layer_for(&id);
        let bbox_mode = layer.is_some_and(|l| s.display_layer_lod(&l.id) == "bbox");
        let shaded = layer.is_none_or(|l| s.display_layer_shading(&l.id));
        let textured = vp.shade == ShadeMode::Textured && layer.is_none_or(|l| s.display_layer_texturing(&l.id));
        let layer_col = layer_wire_color(s, layer);
        let wm = s.world_matrix(&id).as_mat4();
        let selected = vp.show_sel_highlight && s.sel.iter().any(|x| x == &id || s.is_ancestor(x, &id));
        let is_lead = vp.show_sel_highlight && lead.as_ref().is_some_and(|l| l == &id || s.is_ancestor(l, &id));
        let template = s.is_templated_display(&id);
        let is_affected = !selected && affected.contains(&id);
        let sel_col = if template && selected { C_TEMPLATE_SEL } else if template { C_TEMPLATE } else if is_lead { C_LEAD } else if selected { C_SEL } else if is_affected { C_AFFECTED } else { layer_col.unwrap_or(C_WIRE) };
        match &n.shape {
            Shape::Mesh(m) => {
                if bbox_mode {
                    let b = s.world_bbox(&id);
                    if !b.is_empty() {
                        let c = if template || selected || is_affected { sel_col } else { layer_col.unwrap_or(C_WIRE) };
                        draws.push(DrawCmd { pass: Pass::Lines, geo: Geo::TransientLines(bbox_lines(b.min, b.max, c)), u: DrawUniform::new(Mat4::IDENTITY) });
                    }
                    continue;
                }
                // Display > Polygons > Soft/Hard Edges goes into the cached wire buffer, so
                // switching it re-uploads once and drawing costs nothing extra per frame
                let soft_hard_on = soft_hard.contains(&id);
                let key = mesh_wire_key(mesh_key(s, &id, smooth_divisions), soft_hard_on);
                if g.mesh_key(&id) != Some(key) || live.contains(&id) {
                    if let Some(pm) = display_mesh(s, &id, smooth_cache, smooth_divisions) {
                        let texs = mesh_textures(g, s, m);
                        let (t, mut w) = build_mesh_buffers(
                            &pm,
                            &|fm| mat_color(s, fm.map(|x| x.as_str()).unwrap_or(&m.material)),
                            &|fm| texs.get(fm.map(|x| x.as_str()).unwrap_or(&m.material)).copied(),
                            &|fm| mat_emission(s, fm.map(|x| x.as_str()).unwrap_or(&m.material)),
                        );
                        // the JS draws the base cage for levels 1 and 3 and the smooth mesh
                        // only for \"cage + smooth\" (level 2)
                        let wire_mesh = if m.smooth_level == 1 || m.smooth_level == 3 { &m.mesh } else { &pm };
                        if soft_hard_on {
                            w = soft_hard_wire(wire_mesh);
                        } else if m.smooth_level == 1 || m.smooth_level == 3 {
                            w = build_wire_lines(&m.mesh);
                        }
                        g.upload_mesh(&id, if live.contains(&id) { 0 } else { key }, &t, &w);
                    }
                }
                let pbr = s.material(&m.material).map(|x| x.pbr()).unwrap_or_default();
                let in_comp = hilite.contains(&id) && !vp.beauty;
                let live_override = live_style.filter(|_| live_surface == Some(id.as_str()));
                // Render Stats flags (JS defaults mesh.castShadow/receiveShadow to true)
                let cast_shadows = n.extra.get("castShadows").and_then(|v| v.as_bool()).unwrap_or(true);
                let receive_shadows = n.extra.get("receiveShadows").and_then(|v| v.as_bool()).unwrap_or(true);
                // templates draw as wireframe only, whatever the shading mode; a layer can
                // also switch its objects to unshaded (wireframe) display
                if vp.shade != ShadeMode::Wire && !template && shaded {
                    let mut u = DrawUniform::new(wm).spec(pbr.specular, pbr.roughness).spec_tint(pbr.spec_color, pbr.metalness).ior(pbr.ior as f32).textured(textured).shadows(cast_shadows, receive_shadows).coat(pbr.coat, pbr.coat_roughness).sheen(pbr.sheen_color, pbr.sheen);
                    if pbr.unlit {
                        u = u.unlit();
                    }
                    if let Some(ls) = live_override.filter(|ls| ls.mesh_color) {
                        u = u.tint(ls.color, 1.0).textured(false);
                    }
                    let xray = vp.xray || n.xray;
                    // three.js sets `material.transparent` when an alpha map is assigned, even
                    // with opacity 1, so those meshes use the sorted transparent pass.
                    let alpha_map = !xray && textured && mesh_has_alpha_map(s, m);
                    // Live Constraint Options > Mesh Alpha overrides the active surface opacity.
                    if let Some(a) = live_override.filter(|ls| ls.mesh_alpha).map(|ls| ls.alpha.clamp(0.0, 1.0)) {
                        let wp = DVec3::new(wm.w_axis.x as f64, wm.w_axis.y as f64, wm.w_axis.z as f64);
                        if a < 0.999 {
                            // Cull hidden faces so a closed live mesh blends once, not front+back.
                            blend_draws.push(((wp - cv.eye).dot(cv.fwd) as f32, DrawCmd { pass: Pass::MeshBlend, geo: Geo::MeshTris(id.clone()), u: u.alpha(a).cull_backfaces(true) }));
                        } else {
                            draws.push(DrawCmd { pass: Pass::Mesh, geo: Geo::MeshTris(id.clone()), u: u.alpha(1.0) });
                        }
                    } else {
                        // Standard Surface transmission (JS `material.transmission`): three.js draws
                        // these after the opaque scene and samples the refracted screen colour.
                        match mesh_pass(&pbr, xray, alpha_map) {
                            Pass::MeshTransmission => {
                                let wp = DVec3::new(wm.w_axis.x as f64, wm.w_axis.y as f64, wm.w_axis.z as f64);
                                trans_draws.push(((wp - cv.eye).dot(cv.fwd) as f32, DrawCmd { pass: Pass::MeshTransmission, geo: Geo::MeshTris(id.clone()), u: u.transmission(pbr.transmission, pbr.thickness).alpha(pbr.opacity) }));
                            }
                            Pass::MeshBlend => {
                                // JS: opacity = min(material opacity, 0.5), depth write off. Unlike the old
                                // viewport, opacity 0 stays fully transparent (the JS clamps to [0, 1]).
                                let a = if xray { pbr.opacity.min(0.5) } else { pbr.opacity };
                                // three.js sorts the transparent pass back-to-front by world position
                                let wp = DVec3::new(wm.w_axis.x as f64, wm.w_axis.y as f64, wm.w_axis.z as f64);
                                blend_draws.push(((wp - cv.eye).dot(cv.fwd) as f32, DrawCmd { pass: Pass::MeshBlend, geo: Geo::MeshTris(id.clone()), u: u.alpha(a) }));
                            }
                            _ => draws.push(DrawCmd { pass: Pass::Mesh, geo: Geo::MeshTris(id.clone()), u }),
                        }
                    }
                }
                let live_wire = live_override.filter(|ls| ls.wire_overlay);
                let show_wire = !vp.beauty && live_wire.is_none() && (vp.shade == ShadeMode::Wire || vp.wire_on_shaded || selected || in_comp || is_affected || template || !shaded);
                if show_wire {
                    let c = if in_comp {
                        C_HILITE
                    } else if vp.shade == ShadeMode::Wire || selected || template || is_affected {
                        sel_col
                    } else {
                        // JS `WIRE_MATS.wire` = 0x10106e (wireframe on shaded, unselected)
                        layer_col.unwrap_or([0.0627451, 0.0627451, 0.43137255, 1.0])
                    };
                    // wires of back-facing faces are culled in the shader from the cached
                    // per-edge normals (the JS `cullable`), so no per-frame Edge rebuild
                    draws.push(DrawCmd {
                        pass: Pass::Lines,
                        geo: Geo::MeshWire(id.clone()),
                        u: DrawUniform::new(wm).tint([c[0], c[1], c[2]], 1.0).cull_wire(vp.backface),
                    });
                }
                if let Some(ls) = live_wire {
                    // Drawn after the blended live faces; edges touching a back-facing face
                    // (including silhouettes) take the bright backface colour.
                    draws.push(DrawCmd {
                        pass: Pass::LiveWire,
                        geo: Geo::MeshWire(id.clone()),
                        u: DrawUniform::new(wm).tint(ls.wire_color, 1.0).wire_backfaces(live_backface_wire(&ls)),
                    });
                }
                // Display > Polygons > Face Centers (off by default, like Maya). The dots are
                // independent of component mode and use their own buffer so face mode and
                // vertex mode can both be displayed.
                if vp.face_centers && !vp.beauty && !template && !m.nurbs {
                    if let Some(geo) = mesh_cache.faces(s, &id) {
                        let key = face_centers_key(s, &id);
                        if g.face_point_key(&id) != Some(key) {
                            let pts = face_center_points(s, &id, &geo);
                            g.upload_face_points(&id, key, &pts);
                        }
                        draws.push(DrawCmd { pass: Pass::Points, geo: Geo::MeshFacePoints(id.clone()), u: DrawUniform::new(wm).point_size(2.0).cull_wire(vp.backface) });
                    }
                }
                if in_comp {
                    match s.comp_mode {
                        Some(CompMode::Vertex) => {
                            // dots live on the GPU (cached by geometry + selection): drawing them
                            // with egui every frame is what made component mode unusable on heavy meshes
                            let key = points_key(s, &id, CompMode::Vertex, soft);
                            if g.point_key(&id) != Some(key) {
                                let pts = component_points(s, &id, soft, mesh_cache);
                                g.upload_points(&id, key, &pts);
                            }
                            draws.push(DrawCmd { pass: Pass::Points, geo: Geo::MeshPoints(id.clone()), u: DrawUniform::new(wm).point_size(3.0).cull_wire(vp.backface) });
                        }
                        _ => {}
                    }
                }
                if in_comp && s.comp_mode == Some(CompMode::Face) {
                    if s.comp.get(&id).is_some_and(|c| !c.f.is_empty()) {
                        // cached by geometry + selected faces: rebuilding this list every frame
                        // made large face selections crawl (100k faces was ~44 ms/frame)
                        if let Some(key) = mesh_cache.comp_key(s, &id, CompMode::Face) {
                            if g.comp_tri_key(&id) != Some(key) {
                                let cs = s.comp_sel(&id);
                                let mut tris = vec![];
                                let pm = &m.mesh;
                                for &fi in &cs.f {
                                    let Some(f) = pm.f.get(fi) else { continue };
                                    for t in pm.triangulate_face(fi) {
                                        for &c in &t {
                                            tris.push(MeshVertex { pos: to_f32(pm.v[f[c] as usize]), normal: [0.0, 1.0, 0.0], color: C_FACE_SEL, ..Default::default() });
                                        }
                                    }
                                }
                                g.upload_comp_tris(&id, key, &tris);
                            }
                            draws.push(DrawCmd { pass: Pass::MeshBlend, geo: Geo::CompTris(id.clone()), u: DrawUniform::new(wm).unlit().alpha(0.45) });
                        }
                    }
                }
                if in_comp && s.comp_mode == Some(CompMode::Edge) {
                    if s.comp.get(&id).is_some_and(|c| !c.e.is_empty()) {
                        // same for the selected-edge overlay (200k edges was ~110 ms/frame)
                        if let Some(key) = mesh_cache.comp_key(s, &id, CompMode::Edge) {
                            if g.comp_line_key(&id) != Some(key) {
                                let cs = s.comp_sel(&id);
                                let pm = &m.mesh;
                                let topo = mesh_cache.topo(s, &id);
                                let fnorm: Vec<DVec3> = topo.as_ref().map_or_else(Vec::new, |_| (0..pm.f.len()).map(|f| pm.face_normal(f)).collect());
                                let mut l = vec![];
                                for &(a, b) in &cs.e {
                                    if (a as usize) < pm.v.len() && (b as usize) < pm.v.len() {
                                        let (na, nb) = topo.as_ref().map_or((DVec3::ZERO, DVec3::ZERO), |t| edge_normals(t, &fnorm, a, b));
                                        push_line_n(&mut l, pm.v[a as usize], pm.v[b as usize], [1.0, 0.54, 0.12, 1.0], na, nb);
                                    }
                                }
                                g.upload_comp_lines(&id, key, &l);
                            }
                            draws.push(DrawCmd { pass: Pass::Lines, geo: Geo::CompLines(id.clone()), u: DrawUniform::new(wm).cull_wire(vp.backface) });
                        }
                    }
                }
            }
            Shape::Light(_) => {
                // JS light icons use `WIRE_MATS.icon` (near-black), not yellow; selection,
                // affected, lead and template colours replace it through `wireMat`
                let c = if template || selected || is_affected { sel_col } else { C_ICON };
                draws.push(DrawCmd { pass: Pass::Lines, geo: Geo::TransientLines(icon_lines(s, &id, c)), u: DrawUniform::new(wm) });
            }
            Shape::Camera(_) => {
                // JS prepareScene: the active panel camera never draws its own icon
                if active_cam.as_ref() == Some(&id) {
                    continue;
                }
                let c = if template || selected || is_affected { sel_col } else { C_ICON };
                draws.push(DrawCmd { pass: Pass::Lines, geo: Geo::TransientLines(icon_lines(s, &id, c)), u: DrawUniform::new(wm) });
            }
            Shape::Curve(_) => {
                // JS `prepareScene`: a hilited curve uses the hilite wire colour when it is not
                // the selection lead/selected/affected (e.g. after selecting another object)
                let c = if selected || is_affected { sel_col } else if template { C_TEMPLATE } else if hilite.contains(&id) { C_HILITE } else { C_CURVE };
                draws.push(DrawCmd { pass: Pass::Lines, geo: Geo::TransientLines(icon_lines(s, &id, c)), u: DrawUniform::new(wm) });
            }
            Shape::Locator => {
                let c = if template || selected || is_affected {
                    sel_col
                } else if n.kind == "joint" {
                    [0.1, 0.35, 0.9, 1.0]
                } else if n.kind == "deformer" {
                    [0.75, 0.3, 0.85, 1.0]
                } else if n.kind == "emitter" || n.kind == "field" {
                    [0.95, 0.6, 0.2, 1.0]
                } else if n.kind == "ikHandle" {
                    [0.85, 0.75, 0.2, 1.0]
                } else if n.kind == "lattice" || n.kind == "clusterHandle" {
                    [0.75, 0.3, 0.85, 1.0]
                } else {
                    C_WIRE
                };
                draws.push(DrawCmd { pass: Pass::LinesTop, geo: Geo::TransientLines(icon_lines(s, &id, c)), u: DrawUniform::new(wm) });
                if n.kind == "joint" {
                    draws.push(DrawCmd { pass: Pass::LinesTop, geo: Geo::TransientLines(joint_bone_lines(s, &id, c)), u: DrawUniform::new(Mat4::IDENTITY) });
                }
            }
            _ => {}
        }
    }
    // back-to-front, like three.js's transparent pass; kept before the selected-face
    // overlay so an alpha-blended mesh does not dim the orange face highlight
    trans_draws.sort_by(|a, b| b.0.total_cmp(&a.0));
    draws.extend(trans_draws.into_iter().map(|(_, d)| d));
    blend_draws.sort_by(|a, b| b.0.total_cmp(&a.0));
    let insert_at = draws.iter().position(|d| d.pass == Pass::MeshBlend).unwrap_or(draws.len());
    for (i, (_, d)) in blend_draws.into_iter().enumerate() {
        draws.insert(insert_at + i, d);
    }
    draws
}

// ------------------------------------------------------------------ picking

/// Nearest object under the cursor.
/// Nearest visible object under the cursor (unfiltered; production picks pass a mask).
#[cfg(test)]
pub fn pick_object(s: &Scene, vp: &Viewport, cv: &CamView, pos: Pos2, mesh_cache: &mut MeshCache) -> Option<Id> {
    pick_object_if(s, vp, cv, pos, mesh_cache, &|_| true)
}

/// Picking with a candidate filter (the JS `visibleNodes` selection mask).
pub fn pick_object_if(s: &Scene, vp: &Viewport, cv: &CamView, pos: Pos2, mesh_cache: &mut MeshCache, allow: &dyn Fn(&str) -> bool) -> Option<Id> {
    let ray = cv.ray(pos, vp.rect);
    let mut best: Option<(f64, Id)> = None;
    for id in s.all_dag(false) {
        if !allow(&id) {
            continue;
        }
        if !s.is_visible(&id) {
            continue;
        }
        if let Some(iso) = &vp.isolate {
            if !iso.iter().any(|r| r == &id || s.is_ancestor(r, &id)) {
                continue;
            }
        }
        let n = s.node(&id).unwrap();
        if !n.selectable {
            continue;
        }
        if !vp.shows(n) {
            continue;
        }
        let wm = s.world_matrix(&id);
        match &n.shape {
            Shape::Mesh(m) => {
                let lr = ray.transformed(&wm.inverse());
                let bb = m.mesh.bbox();
                let bbox_hit = inca_core::math::ray_aabb(&lr, &bb).is_some();
                // the cached BVH makes this a few microseconds even at 400k faces
                let hit = if bbox_hit {
                    match mesh_cache.bvh(s, &id) {
                        Some(b) => b.raycast(&m.mesh, &lr, vp.backface),
                        None => m.mesh.raycast(&lr, vp.backface),
                    }
                } else {
                    None
                };
                if let Some((t, _)) = hit {
                    let wp = wm.transform_point3(lr.at(t));
                    let d = cv.depth(wp);
                    if best.as_ref().is_none_or(|b| d < b.0) {
                        best = Some((d, id.clone()));
                    }
                } else if vp.shade == ShadeMode::Wire {
                    // the JS pickObjects falls back to the wire `LineSegments` when the
                    // surface ray misses; three.js Line uses a 6-pixel world threshold
                    // divided by the object's average scale to reach local space
                    if let Some(topo) = mesh_cache.topo(s, &id) {
                        let sc = wm.to_scale_rotation_translation().0.abs();
                        let thresh = cv.units_per_px() * 6.0 / ((sc.x + sc.y + sc.z) / 3.0).max(1e-9);
                        let tol = DVec3::splat(thresh);
                        let ebb = Aabb { min: bb.min - tol, max: bb.max + tol };
                        if inca_core::math::ray_aabb(&lr, &ebb).is_none() {
                            continue;
                        }
                        let mut edge: Option<(f64, DVec3)> = None;
                        for &(a, b) in &topo.edges {
                            let (pa, pb) = (m.mesh.v[a as usize], m.mesh.v[b as usize]);
                            let (dist, t) = ray_seg_closest(&lr, pa, pb);
                            if dist < thresh {
                                let wp = wm.transform_point3(pa.lerp(pb, t as f64));
                                let d = cv.depth(wp);
                                if edge.as_ref().is_none_or(|x| d < x.0) {
                                    edge = Some((d, wp));
                                }
                            }
                        }
                        if let Some((d, _)) = edge {
                            if best.as_ref().is_none_or(|x| d < x.0) {
                                best = Some((d, id.clone()));
                            }
                        }
                    }
                }
            }
            Shape::Group => {}
            // the JS pick intersects the sampled display line (`ud.line`, 16 per span) and only
            // wins ties by 0.001: a mesh in front still takes the pick
            Shape::Curve(c) => {
                // the JS raycaster uses a Line threshold of 6 screen pixels in world units
                let thresh = cv.units_per_px() * 6.0;
                let pts: Vec<DVec3> = c.sample(16).iter().map(|p| wm.transform_point3(*p)).collect();
                for seg in pts.windows(2) {
                    let (dist, t) = ray_seg_closest(&ray, seg[0], seg[1]);
                    if dist < thresh {
                        let d = cv.depth(seg[0].lerp(seg[1], t)) - 0.001;
                        if best.as_ref().is_none_or(|x| d < x.0) {
                            best = Some((d, id.clone()));
                        }
                    }
                }
            }
            Shape::Camera(c) if c.startup => {}
            _ => {
                // the JS picker intersects the invisible `ud.pick` box/sphere of an icon
                // object rather than its drawn lines (joints and lattices have a pick bias)
                let lr = ray.transformed(&wm.inverse());
                if let Some(t) = icon_pick_local(&n.shape, &n.kind, &lr) {
                    let d = cv.depth(wm.transform_point3(lr.at(t))) - icon_pick_bias(&n.kind);
                    if best.as_ref().is_none_or(|x| d < x.0) {
                        best = Some((d, id.clone()));
                    }
                } else if n.kind != "constraint" {
                    // kinds without a JS pick mesh (e.g. distance dimensions): fall back to
                    // the drawn lines at their true depth
                    let lines = icon_lines(s, &id, [1.0; 4]);
                    for seg in lines.chunks(2) {
                        let a = wm.transform_point3(DVec3::new(seg[0].pos[0] as f64, seg[0].pos[1] as f64, seg[0].pos[2] as f64));
                        let b = wm.transform_point3(DVec3::new(seg[1].pos[0] as f64, seg[1].pos[1] as f64, seg[1].pos[2] as f64));
                        if let (Some(pa), Some(pb)) = (cv.project(a, vp.rect), cv.project(b, vp.rect)) {
                            let (dist, t) = seg_closest(pos, pa, pb);
                            if dist < 6.0 {
                                let d = cv.depth(a.lerp(b, t as f64)) - 0.001;
                                if best.as_ref().is_none_or(|x| d < x.0) {
                                    best = Some((d, id.clone()));
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    best.map(|b| b.1)
}

/// Distance from `p` to the segment `ab` and the closest parameter along it.
fn seg_closest(p: Pos2, a: Pos2, b: Pos2) -> (f32, f32) {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    ((a + ab * t).distance(p), t)
}

/// Whether an icon object has a JS invisible pick volume at all.
fn icon_has_pick(shape: &Shape, kind: &str) -> bool {
    match (shape, kind) {
        (Shape::Locator, "joint" | "locator" | "emitter" | "field" | "ikHandle" | "clusterHandle" | "lattice" | "deformer" | "deformHandle") => true,
        (Shape::Light(_), _) => true,
        (Shape::Camera(c), _) => !c.startup,
        _ => false,
    }
}

/// Invisible local-space pick volume of an icon object (the JS `addPick` geometry).
fn icon_pick_local(shape: &Shape, kind: &str, r: &Ray) -> Option<f64> {
    let bx = |h: DVec3| inca_core::math::ray_aabb(r, &Aabb { min: -h, max: h });
    match (shape, kind) {
        // joints use a SphereGeometry(0.5)
        (Shape::Locator, "joint") => ray_sphere(r, DVec3::ZERO, 0.5),
        // locators, emitters/fields, IK and cluster handles, lattices, deform handles
        (Shape::Locator, "locator") => bx(DVec3::ONE),
        (Shape::Locator, "emitter" | "field") => bx(DVec3::splat(0.6)),
        (Shape::Locator, "ikHandle") => bx(DVec3::splat(0.3)),
        (Shape::Locator, "clusterHandle") => bx(DVec3::splat(0.35)),
        (Shape::Locator, "lattice") => bx(DVec3::splat(0.5)),
        // nonlinear deformers: JS `deformHandle` (BoxGeometry(0.25, 2, 0.25))
        (Shape::Locator, "deformer" | "deformHandle") => bx(DVec3::new(0.125, 1.0, 0.125)),
        (Shape::Light(l), _) => bx(if matches!(l.ty.as_str(), "directionalLight" | "spotLight") { DVec3::new(0.6, 0.6, 1.0) } else { DVec3::splat(0.6) }),
        (Shape::Camera(c), _) if !c.startup => bx(DVec3::new(0.5, 0.5, 0.8)),
        _ => return None,
    }
}

/// The JS `pickBias` of an icon object (subtracted from the ray distance).
fn icon_pick_bias(kind: &str) -> f64 {
    match kind {
        "joint" => 1000.0,
        // JS stores `userData.pickBias = -1e4` and subtracts it from the ray distance,
        // so a lattice loses to every other object under the cursor
        "lattice" => -1e4,
        "deformer" | "deformHandle" => -0.5,
        _ => 0.0,
    }
}

fn ray_sphere(r: &Ray, c: DVec3, radius: f64) -> Option<f64> {
    let oc = r.origin - c;
    let b = oc.dot(r.dir);
    let disc = b * b - (oc.length_squared() - radius * radius);
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    let t = -b - root;
    if t > 1e-9 {
        Some(t)
    } else {
        let t2 = -b + root;
        (t2 > 1e-9).then_some(t2)
    }
}

/// Closest distance between a ray and a segment (world space) and the segment parameter.
fn ray_seg_closest(r: &Ray, a: DVec3, b: DVec3) -> (f64, f64) {
    let u = b - a;
    let w0 = r.origin - a;
    let (uu, ud, uw, c) = (u.length_squared(), u.dot(r.dir), u.dot(w0), r.dir.dot(w0));
    // minimizing |O + sD - (a + tU)|^2 gives t = (U.(O-a) - (D.(O-a))(U.D)) / (|U|^2 - (U.D)^2)
    // and s = t(U.D) - D.(O-a). For a parallel segment any point gives the distance,
    // so project the ray origin instead of dividing by ~0.
    let denom = uu - ud * ud;
    let mut t = if uu < 1e-12 {
        0.0
    } else if denom <= 1e-12 * uu {
        uw / uu
    } else {
        (uw - c * ud) / denom
    };
    t = t.clamp(0.0, 1.0);
    let mut ray_t = ud * t - c;
    if ray_t < 0.0 {
        // the closest point is behind the eye: clamp to the origin and reproject the segment
        ray_t = 0.0;
        t = if uu < 1e-12 { 0.0 } else { (uw / uu).clamp(0.0, 1.0) };
    }
    ((r.at(ray_t) - a.lerp(b, t)).length(), t)
}
pub fn seg_dist(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    seg_closest(p, a, b).0
}

/// Objects inside a marquee (any projected vertex or the centre inside).
#[cfg(test)]
pub fn marquee_objects(s: &Scene, vp: &Viewport, cv: &CamView, r: Rect) -> Vec<Id> {
    region_objects(s, vp, cv, &|q| r.contains(q), Some(r.center()), &mut MeshCache::default(), true)
}

/// Screen-space point-in-polygon (even-odd), for the lasso.
pub fn in_polygon(poly: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Within `r` pixels of a brush stroke (paint selection).
pub fn on_stroke(stroke: &[Pos2], r: f32, p: Pos2) -> bool {
    match stroke {
        [] => false,
        [a] => a.distance(p) <= r,
        _ => stroke.windows(2).any(|w| seg_dist(p, w[0], w[1]) <= r),
    }
}

/// Objects with a projected vertex (or icon point) satisfying `inside`.
pub fn region_objects(s: &Scene, vp: &Viewport, cv: &CamView, inside: &dyn Fn(Pos2) -> bool, center: Option<Pos2>, mesh_cache: &mut MeshCache, allow_templates: bool) -> Vec<Id> {
    let mut out = vec![];
    for id in s.all_dag(false) {
        if !s.is_visible(&id) || (!allow_templates && s.is_template(&id)) {
            continue;
        }
        let n = s.node(&id).unwrap();
        if !n.selectable || !vp.shows(n) {
            continue;
        }
        let wm = s.world_matrix(&id);
        let at = |p: DVec3| cv.project(wm.transform_point3(p), vp.rect).is_some_and(inside);
        let hit = match &n.shape {
            Shape::Mesh(m) => {
                // the JS marquee tests every vertex, or every 7th above 20k
                let step = if m.mesh.v.len() > 20000 { 7 } else { 1 };
                let mut hit = m.mesh.v.iter().step_by(step).any(|p| at(*p));
                // a marquee inside one big face has no vertex inside; JS then casts a
                // ray through the marquee centre and selects the mesh it hits
                if !hit {
                    if let Some(c) = center {
                        let lr = cv.ray(c, vp.rect).transformed(&wm.inverse());
                        let h = match mesh_cache.bvh(s, &id) {
                            Some(b) => b.raycast(&m.mesh, &lr, vp.backface),
                            None => m.mesh.raycast(&lr, vp.backface),
                        };
                        hit = h.is_some();
                    }
                }
                hit
            }
            Shape::Group => false,
            Shape::Camera(c) if c.startup => false,
            // the JS samples the marquee curve 4 times per span
            Shape::Curve(c) => c.sample(4).iter().any(|p| at(*p)),
            _ => {
                if icon_has_pick(&n.shape, &n.kind) {
                    // JS tests icon pick nodes by their pivot only
                    at(DVec3::ZERO)
                } else if n.kind == "constraint" {
                    false
                } else {
                    // Rust-only kinds without a JS pick mesh (distance dimensions)
                    icon_lines(s, &id, [1.0; 4]).iter().any(|v| at(DVec3::new(v.pos[0] as f64, v.pos[1] as f64, v.pos[2] as f64)))
                }
            }
        };
        if hit {
            out.push(id);
        }
    }
    out
}

/// A picked component.
#[derive(Clone, Debug, PartialEq)]
pub enum Comp {
    V(u32),
    E(u32, u32),
    F(usize),
}

/// A mesh that can hide a component: the JS `occluded` checks every visible mesh, so a vertex
/// behind another object must not be pickable either.
struct Occluder<'a> {
    pm: &'a PolyMesh,
    wm: DMat4,
    bvh: Option<Arc<inca_core::mesh::TriBvh>>,
}

/// All visible meshes, with their cached BVHs; rebuilt per pick (the list is short and the
/// BVHs are reused).
fn scene_occluders<'a>(s: &'a Scene, mesh_cache: &mut MeshCache) -> Vec<Occluder<'a>> {
    let mut out = vec![];
    for id in s.all_dag(false) {
        if !s.is_visible(&id) {
            continue;
        }
        let Some(n) = s.node(&id) else { continue };
        let Some(m) = n.mesh() else { continue };
        let bvh = mesh_cache.bvh(s, &id);
        out.push(Occluder { pm: &m.mesh, wm: s.world_matrix(&id), bvh });
    }
    out
}

/// Is a world point visible (not hidden behind any visible mesh)?
fn visible_point(occluders: &[Occluder], cv: &CamView, wp: DVec3) -> bool {
    let to = if cv.ortho { -cv.fwd } else { (cv.eye - wp).normalize() };
    let r = Ray { origin: wp + to * 1e-4 * (1.0 + wp.length()), dir: to };
    let dist = if cv.ortho { f64::INFINITY } else { (cv.eye - wp).length() };
    for o in occluders {
        let lr = r.transformed(&o.wm.inverse());
        let hit = match &o.bvh {
            Some(b) => b.raycast(o.pm, &lr, false),
            None => o.pm.raycast(&lr, false),
        };
        if let Some((t, _)) = hit {
            let hit = o.wm.transform_point3(lr.at(t));
            // a hit at or beyond the point is the far side of a mesh, which cannot hide it
            if (hit - wp).length() < dist - 1e-6 {
                return false;
            }
        }
    }
    true
}

/// Per-face normals and centres, computed once per revision. Besides the front-facing test
/// this feeds the face-centre dots and marquee selection, which would otherwise call
/// `face_normal` / `face_center` for every face on every pick.
#[derive(Default)]
pub struct FaceGeo {
    pub normals: Vec<DVec3>,
    pub centers: Vec<DVec3>,
}

/// Derived per-mesh data cached by node revision: edge topology (the JS `PolyMesh.topo`) and
/// the face-picking BVH (the JS three-mesh-bvh). Both would otherwise be rebuilt on every
/// pointer move, which is far too slow on heavy meshes.
#[derive(Default)]
pub struct MeshCache {
    topo: HashMap<String, (u64, Arc<Topo>)>,
    /// `None` = the mesh is small enough to raycast triangle by triangle
    bvh: HashMap<String, (u64, Option<Arc<inca_core::mesh::TriBvh>>)>,
    faces: HashMap<String, (u64, Arc<FaceGeo>)>,
    /// Last camera-dependent front-facing test per node. Hovering picks every 30 ms and the
    /// marquee picks every component, but the camera only moves while hovering is disabled,
    /// so recomputing the 400k face tests each time is wasted work.
    facing: HashMap<String, (u64, Arc<Vec<bool>>)>,
    /// Hash of the component selection per node/mode, reused while `Scene::rev` is unchanged
    /// (all viewports draw the same frame). Edge/face overlay buffers are cached by this.
    sel: HashMap<(String, u8), (u64, usize, u64)>,
}

fn hash_f64s(h: &mut impl Hasher, vals: impl IntoIterator<Item = f64>) {
    for v in vals {
        v.to_bits().hash(h);
    }
}

fn facing_key(rev: u64, wm: &DMat4, cv: &CamView) -> u64 {
    let mut h = DefaultHasher::new();
    rev.hash(&mut h);
    hash_f64s(&mut h, wm.to_cols_array());
    hash_f64s(&mut h, [cv.eye.x, cv.eye.y, cv.eye.z, cv.fwd.x, cv.fwd.y, cv.fwd.z]);
    cv.ortho.hash(&mut h);
    h.finish()
}

impl MeshCache {
    pub fn topo(&mut self, s: &Scene, id: &str) -> Option<Arc<Topo>> {
        let rev = s.node(id)?.rev;
        if let Some((r, t)) = self.topo.get(id) {
            if *r == rev {
                return Some(t.clone());
            }
        }
        let t = s.node(id)?.mesh()?.mesh.topo();
        self.topo.insert(id.to_string(), (rev, t.clone()));
        Some(t)
    }

    /// Face picking BVH, like the JS `computeBoundsTree` (built lazily above 300 faces).
    pub fn bvh(&mut self, s: &Scene, id: &str) -> Option<Arc<inca_core::mesh::TriBvh>> {
        let rev = s.node(id)?.rev;
        if let Some((r, b)) = self.bvh.get(id) {
            if *r == rev {
                return b.clone();
            }
        }
        let pm = &s.node(id)?.mesh()?.mesh;
        let b = (pm.f.len() > 300).then(|| Arc::new(pm.tri_bvh()));
        self.bvh.insert(id.to_string(), (rev, b.clone()));
        b
    }

    /// Per-face normals and centres of a mesh, cached by revision.
    pub fn faces(&mut self, s: &Scene, id: &str) -> Option<Arc<FaceGeo>> {
        let rev = s.node(id)?.rev;
        if let Some((r, f)) = self.faces.get(id) {
            if *r == rev {
                return Some(f.clone());
            }
        }
        let pm = &s.node(id)?.mesh()?.mesh;
        let mut normals = Vec::with_capacity(pm.f.len());
        let mut centers = Vec::with_capacity(pm.f.len());
        for fi in 0..pm.f.len() {
            normals.push(pm.face_normal(fi));
            centers.push(pm.face_center(fi));
        }
        let f = Arc::new(FaceGeo { normals, centers });
        self.faces.insert(id.to_string(), (rev, f.clone()));
        Some(f)
    }

    /// Backface culling's front-facing flags for a node and camera (the JS `frontFaces`),
    /// cached while the mesh, its world matrix and the camera stay put.
    pub fn facing(&mut self, s: &Scene, id: &str, wm: DMat4, cv: &CamView) -> Option<Arc<Vec<bool>>> {
        let rev = s.node(id)?.rev;
        let key = facing_key(rev, &wm, cv);
        if let Some((k, f)) = self.facing.get(id) {
            if *k == key {
                return Some(f.clone());
            }
        }
        let geo = self.faces(s, id)?;
        let inv = wm.inverse();
        let out: Vec<bool> = if cv.ortho {
            let to = -inv.transform_vector3(cv.fwd);
            geo.normals.iter().map(|n| n.dot(to) > 0.0).collect()
        } else {
            let eye = inv.transform_point3(cv.eye);
            geo.normals.iter().zip(&geo.centers).map(|(n, c)| n.dot(eye - *c) > 0.0).collect()
        };
        let out = Arc::new(out);
        self.facing.insert(id.to_string(), (key, out.clone()));
        Some(out)
    }

    /// Cache key of a node's component selection for the edge/face overlays: geometry revision
    /// plus the selected set. Selection changes bump `Scene::rev` (transforms do too, but the
    /// cached hash is just recomputed then, not the GPU buffers).
    pub fn comp_key(&mut self, s: &Scene, id: &str, mode: CompMode) -> Option<u64> {
        let n = s.node(id)?;
        let cs = s.comp.get(id);
        let len = match mode {
            CompMode::Vertex => cs.map_or(0, |c| c.v.len()),
            CompMode::Edge => cs.map_or(0, |c| c.e.len()),
            CompMode::Face => cs.map_or(0, |c| c.f.len()),
        };
        let k = (id.to_string(), mode as u8);
        if let Some((rev, cached_len, h)) = self.sel.get(&k) {
            if *rev == s.rev && *cached_len == len {
                return Some(*h);
            }
        }
        let mut h = DefaultHasher::new();
        n.rev.hash(&mut h);
        match mode {
            CompMode::Vertex => cs.map(|c| c.v.iter().for_each(|v| v.hash(&mut h))),
            CompMode::Edge => cs.map(|c| c.e.iter().for_each(|e| e.hash(&mut h))),
            CompMode::Face => cs.map(|c| c.f.iter().for_each(|f| f.hash(&mut h))),
        };
        let h = h.finish();
        self.sel.insert(k, (s.rev, len, h));
        Some(h)
    }

    pub fn retain(&mut self, alive: &std::collections::HashSet<&str>) {
        self.topo.retain(|k, _| alive.contains(k.as_str()));
        self.bvh.retain(|k, _| alive.contains(k.as_str()));
        self.faces.retain(|k, _| alive.contains(k.as_str()));
        self.facing.retain(|k, _| alive.contains(k.as_str()));
        self.sel.retain(|(k, _), _| alive.contains(k.as_str()));
    }
}

/// The JS marquee skips per-component raycasts above 4000 vertices (its `many`).
fn marquee_exact(pm: &PolyMesh) -> bool {
    pm.v.len() <= 4000
}

/// Component visibility: exact raycasts where the JS does them, plus the front-facing test
/// when backface culling is on (the JS `frontFaces`, which is a no-op when culling is off).
struct Vis<'a, 'o> {
    pm: &'a PolyMesh,
    wm: DMat4,
    cv: &'a CamView,
    exact: bool,
    /// Front-facing flags from `MeshCache::facing`, `None` when the test does not apply.
    facing: Option<Arc<Vec<bool>>>,
    topo: Option<Arc<Topo>>,
    occluders: &'o [Occluder<'o>],
}

impl<'a, 'o> Vis<'a, 'o> {
    /// `facing` and its `topo` are only needed for the front-facing test, `occluders` only
    /// when `exact` is set.
    fn new(
        pm: &'a PolyMesh,
        wm: DMat4,
        cv: &'a CamView,
        exact: bool,
        facing: Option<Arc<Vec<bool>>>,
        topo: Option<Arc<Topo>>,
        occluders: &'o [Occluder<'o>],
    ) -> Self {
        Vis { pm, wm, cv, exact, facing, topo, occluders }
    }
    fn visible(&self, p: DVec3) -> bool {
        !self.exact || visible_point(self.occluders, self.cv, self.wm.transform_point3(p))
    }
    pub fn vertex(&self, v: u32) -> bool {
        if let (Some(facing), Some(topo)) = (&self.facing, &self.topo) {
            let fs = &topo.vert_faces[v as usize];
            if !fs.is_empty() && !fs.iter().any(|&f| facing[f]) {
                return false;
            }
        }
        self.visible(self.pm.v[v as usize])
    }
    /// `e` is the index in `topo.edges`; doing the front-facing lookup by index avoids a
    /// hash probe per edge, which added ~150 ms to a 798k-edge marquee.
    pub fn edge_idx(&self, e: usize, a: u32, b: u32) -> bool {
        self.edge_idx_at(e, a, b, 0.5)
    }
    /// Visibility at parameter `t` along the edge, as the JS click picker uses the point
    /// closest to the cursor rather than the midpoint.
    pub fn edge_idx_at(&self, e: usize, a: u32, b: u32, t: f64) -> bool {
        if let Some(facing) = &self.facing {
            let Some(topo) = &self.topo else { return false };
            if !topo.edge_faces[e].iter().any(|&f| facing[f]) {
                return false;
            }
        }
        let (pa, pb) = (self.pm.v[a as usize], self.pm.v[b as usize]);
        self.visible(pa + (pb - pa) * t)
    }
    pub fn face(&self, f: usize) -> bool {
        self.facing.as_ref().is_none_or(|x| x[f]) && self.visible(self.pm.face_center(f))
    }
}

/// Per-pick visibility for mesh tools, with the same rules as `pick_component_hit`: shaded modes
/// hide points behind a surface, and backface culling hides components with no front face.
pub struct MeshPick<'a> {
    occ: Vec<Occluder<'a>>,
    exact: bool,
    backface: bool,
}

impl<'a> MeshPick<'a> {
    pub fn new(s: &'a Scene, vp: &Viewport, mesh_cache: &mut MeshCache) -> Self {
        let exact = !vp.xray && vp.shade != ShadeMode::Wire;
        Self { occ: if exact { scene_occluders(s, mesh_cache) } else { vec![] }, exact, backface: vp.backface }
    }

    pub fn vertex(&self, s: &Scene, cv: &CamView, id: &str, v: u32, mesh_cache: &mut MeshCache) -> bool {
        let Some(pm) = s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return false };
        let wm = s.world_matrix(id);
        let facing = if self.backface { mesh_cache.facing(s, id, wm, cv) } else { None };
        let topo = if facing.is_some() { mesh_cache.topo(s, id) } else { None };
        Vis::new(pm, wm, cv, self.exact, facing, topo, &self.occ).vertex(v)
    }

    pub fn edge(&self, s: &Scene, cv: &CamView, id: &str, a: u32, b: u32, t: f64, mesh_cache: &mut MeshCache) -> bool {
        let Some(pm) = s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return false };
        let wm = s.world_matrix(id);
        let facing = if self.backface { mesh_cache.facing(s, id, wm, cv) } else { None };
        let topo = mesh_cache.topo(s, id);
        let Some(e) = topo.as_ref().and_then(|topo| topo.edge(a, b)) else { return false };
        Vis::new(pm, wm, cv, self.exact, facing, topo, &self.occ).edge_idx_at(e, a, b, t)
    }
}

/// One component hit plus the values the JS `pickComponent` compares between meshes.
pub struct CompHit {
    pub comp: Comp,
    /// Cursor distance in pixels (vertex, edge and face-dot picks).
    d: f32,
    /// Eye distance for vertices, world distance along the pick ray for faces.
    z: f64,
    /// Face-centre dot fallback (wireframe/x-ray): only used when no face is hit.
    dot: bool,
}

/// Score one mesh's closest component; `pick_best_component` merges the hits of all
/// highlighted meshes.
pub fn pick_component_hit(s: &Scene, vp: &Viewport, cv: &CamView, id: &str, mode: CompMode, pos: Pos2, mesh_cache: &mut MeshCache) -> Option<CompHit> {
    // the JS picker skips hidden hilited objects (`if (!o.visible) continue`)
    if !s.is_visible(id) {
        return None;
    }
    let n = s.node(id)?;
    let wm = s.world_matrix(id);
    // a curve is a vertex cloud to the JS picker (`o.inca.curve.cvs`); JS picks its CVs in
    // every component mode (the `o.inca.kind === 'curve'` branch of pickComponent)
    if let Some(c) = n.curve() {
        let mut best: Option<CompHit> = None;
        for (i, p) in c.cvs.iter().enumerate() {
            let wp = wm.transform_point3(*p);
            let Some(q) = cv.project(wp, vp.rect) else { continue };
            let d = q.distance(pos);
            let wins = best.as_ref().is_none_or(|b| d < b.d - 0.5 || ((d - b.d).abs() < 0.5 && cv.depth(wp) < b.z));
            if d < 12.0 && wins {
                best = Some(CompHit { comp: Comp::V(i as u32), d, z: cv.depth(wp), dot: false });
            }
        }
        // the JS `occluded` always returns false for curve owners
        return best;
    }
    let pm = &n.mesh()?.mesh;
    // the JS `occluded` returns false in x-ray and wireframe
    let opaque = !vp.xray && vp.shade != ShadeMode::Wire;
    match mode {
        CompMode::Vertex => {
            let facing = if vp.backface { mesh_cache.facing(s, id, wm, cv) } else { None };
            let topo = if facing.is_some() { mesh_cache.topo(s, id) } else { None };
            let occ = if opaque { scene_occluders(s, mesh_cache) } else { vec![] };
            let vis = Vis::new(pm, wm, cv, opaque, facing, topo, &occ);
            let mut best: Option<CompHit> = None;
            for (i, p) in pm.v.iter().enumerate() {
                let wp = wm.transform_point3(*p);
                let Some(q) = cv.project(wp, vp.rect) else { continue };
                let d = q.distance(pos);
                // the JS keeps a vertex within half a pixel of the best when it is nearer
                let wins = best.as_ref().is_none_or(|b| d < b.d - 0.5 || ((d - b.d).abs() < 0.5 && cv.depth(wp) < b.z));
                if d < 12.0 && wins && vis.vertex(i as u32) {
                    best = Some(CompHit { comp: Comp::V(i as u32), d, z: cv.depth(wp), dot: false });
                }
            }
            best
        }
        CompMode::Edge => {
            let facing = if vp.backface { mesh_cache.facing(s, id, wm, cv) } else { None };
            let topo = mesh_cache.topo(s, id)?;
            let occ = if opaque { scene_occluders(s, mesh_cache) } else { vec![] };
            let vis = Vis::new(pm, wm, cv, opaque, facing, Some(topo.clone()), &occ);
            let screen: Vec<Option<Pos2>> = pm.v.iter().map(|p| cv.project(wm.transform_point3(*p), vp.rect)).collect();
            let mut best: Option<CompHit> = None;
            for (ei, &(a, b)) in topo.edges.iter().enumerate() {
                let (Some(qa), Some(qb)) = (screen[a as usize], screen[b as usize]) else { continue };
                let (d, t) = seg_closest(pos, qa, qb);
                if d < 9.0 && best.as_ref().is_none_or(|x| d < x.d) && vis.edge_idx_at(ei, a, b, t as f64) {
                    best = Some(CompHit { comp: Comp::E(a, b), d, z: 0.0, dot: false });
                }
            }
            best
        }
        CompMode::Face => {
            let ray = cv.ray(pos, vp.rect);
            let lr = ray.transformed(&wm.inverse());
            // the BVH turns this from an O(faces) scan (~60 ms at 400k) into a few µs
            let hit = match mesh_cache.bvh(s, id) {
                Some(b) => b.raycast(pm, &lr, vp.backface),
                None => pm.raycast(&lr, vp.backface),
            };
            if let Some((t, f)) = hit {
                // compare hits across meshes by world distance along the pick ray
                let wp = wm.transform_point3(lr.at(t));
                return Some(CompHit { comp: Comp::F(f), d: 0.0, z: (wp - ray.origin).dot(ray.dir), dot: false });
            }
            // the JS fallback picks the nearest face-centre dot in wireframe/x-ray
            if !(vp.shade == ShadeMode::Wire || vp.xray) {
                return None;
            }
            let facing = if vp.backface { mesh_cache.facing(s, id, wm, cv) } else { None };
            let geo = mesh_cache.faces(s, id)?;
            let mut best: Option<CompHit> = None;
            for (fi, c) in geo.centers.iter().enumerate() {
                if facing.as_ref().is_some_and(|ff| !ff[fi]) {
                    continue;
                }
                let Some(q) = cv.project(wm.transform_point3(*c), vp.rect) else { continue };
                let d = q.distance(pos);
                if d < 10.0 && best.as_ref().is_none_or(|b| d < b.d) {
                    best = Some(CompHit { comp: Comp::F(fi), d, z: 0.0, dot: true });
                }
            }
            best
        }
    }
}

/// Pick one mesh's component (no cross-mesh comparison).
#[cfg(test)]
pub fn pick_component(s: &Scene, vp: &Viewport, cv: &CamView, id: &str, mode: CompMode, pos: Pos2, mesh_cache: &mut MeshCache) -> Option<Comp> {
    pick_component_hit(s, vp, cv, id, mode, pos, mesh_cache).map(|h| h.comp)
}

/// Pick the nearest component over several meshes, as the JS `pickComponent` scans the
/// whole highlight list: a closer edge on another object beats a farther one here.
pub fn pick_best_component(s: &Scene, vp: &Viewport, cv: &CamView, ids: &[Id], mode: CompMode, pos: Pos2, mesh_cache: &mut MeshCache) -> Option<(Id, Comp)> {
    let mut best: Option<(Id, CompHit)> = None;
    let mut best_dot: Option<(Id, CompHit)> = None;
    for id in ids {
        let Some(hit) = pick_component_hit(s, vp, cv, id, mode, pos, mesh_cache) else { continue };
        if hit.dot {
            if best_dot.as_ref().is_none_or(|(_, b)| hit.d < b.d) {
                best_dot = Some((id.clone(), hit));
            }
            continue;
        }
        let wins = match &best {
            None => true,
            Some((_, b)) => match mode {
                CompMode::Vertex => hit.d < b.d - 0.5 || ((hit.d - b.d).abs() < 0.5 && hit.z < b.z),
                CompMode::Edge => hit.d < b.d,
                CompMode::Face => hit.z < b.z,
            },
        };
        if wins {
            best = Some((id.clone(), hit));
        }
    }
    best.or(best_dot).map(|(id, hit)| (id, hit.comp))
}

#[cfg(test)]
pub fn marquee_components(s: &Scene, vp: &Viewport, cv: &CamView, id: &str, mode: CompMode, r: Rect) -> Vec<Comp> {
    region_components(s, vp, cv, id, mode, &|q| r.contains(q), Some(r), &mut MeshCache::default())
}

/// True when the segment touches the rectangle (Liang-Barsky).
fn segment_rect_hit(r: Rect, a: Pos2, b: Pos2) -> bool {
    if r.contains(a) || r.contains(b) {
        return true;
    }
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - r.min.x), (d.x, r.max.x - a.x), (-d.y, a.y - r.min.y), (d.y, r.max.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// Even-odd point-in-polygon for a face given by its vertex indices, without allocating the
/// projected polygon for every face.
fn face_contains(p: Pos2, verts: &[u32], screen: &[Option<Pos2>]) -> bool {
    let mut inside = false;
    let n = verts.len();
    for i in 0..n {
        let (Some(a), Some(b)) = (screen[verts[i] as usize], screen[verts[(i + 1) % n] as usize]) else { return false };
        if (a.y > p.y) != (b.y > p.y) {
            let x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            if p.x < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// True when any part of the projected face is in the rectangle. A box wholly inside a big face
/// has no vertex or edge in it, so the face's centre point settles that case.
fn face_rect_hit(verts: &[u32], screen: &[Option<Pos2>], r: Rect) -> bool {
    let n = verts.len();
    let mut complete = true;
    for i in 0..n {
        let (Some(a), Some(b)) = (screen[verts[i] as usize], screen[verts[(i + 1) % n] as usize]) else {
            complete = false;
            continue;
        };
        if segment_rect_hit(r, a, b) {
            return true;
        }
    }
    complete && face_contains(r.center(), verts, screen)
}

/// Components inside `region`. When the region is a marquee box (`rect`), an edge or face is
/// selected if any part of it is in the box, not only when its midpoint / centre is.
pub fn region_components(s: &Scene, vp: &Viewport, cv: &CamView, id: &str, mode: CompMode, region: &dyn Fn(Pos2) -> bool, rect: Option<Rect>, mesh_cache: &mut MeshCache) -> Vec<Comp> {
    let Some(n) = s.node(id) else { return vec![] };
    let wm = s.world_matrix(id);
    let inside = |p: DVec3| cv.project(wm.transform_point3(p), vp.rect).is_some_and(region);
    // curve CVs behave like vertices (and are never occluded), in every component mode
    if let Some(c) = n.curve() {
        return (0..c.cvs.len()).filter(|&i| inside(c.cvs[i])).map(|i| Comp::V(i as u32)).collect();
    }
    let Some(pm) = n.mesh().map(|m| &m.mesh) else { return vec![] };
    let shaded = !vp.xray && vp.shade != ShadeMode::Wire;
    // in shaded mode the JS marquee hides back faces even with backface culling off: you
    // cannot select what you cannot see (wireframe and x-ray show every face)
    let facing = if vp.backface || (mode == CompMode::Face && shaded) { mesh_cache.facing(s, id, wm, cv) } else { None };
    let topo = if mode == CompMode::Edge || (facing.is_some() && mode == CompMode::Vertex) { mesh_cache.topo(s, id) } else { None };
    let exact = shaded && marquee_exact(pm);
    let occ = if exact { scene_occluders(s, mesh_cache) } else { vec![] };
    let vis = Vis::new(pm, wm, cv, exact, facing, topo.clone(), &occ);
    let screen: Vec<Option<Pos2>> = if mode == CompMode::Edge || (mode == CompMode::Face && rect.is_some()) {
        pm.v.iter().map(|p| cv.project(wm.transform_point3(*p), vp.rect)).collect()
    } else {
        vec![]
    };
    match mode {
        CompMode::Vertex => (0..pm.v.len()).filter(|&i| inside(pm.v[i]) && vis.vertex(i as u32)).map(|i| Comp::V(i as u32)).collect(),
        CompMode::Edge => {
            let Some(topo) = topo else { return vec![] };
            topo.edges
                .iter()
                .enumerate()
                .filter(|(ei, &(a, b))| {
                    let (pa, pb) = (screen[a as usize], screen[b as usize]);
                    let hit = match rect {
                        Some(r) => match (pa, pb) {
                            (Some(pa), Some(pb)) => segment_rect_hit(r, pa, pb),
                            _ => pa.is_some_and(region) || pb.is_some_and(region),
                        },
                        None => pa.is_some_and(region) || pb.is_some_and(region) || inside((pm.v[a as usize] + pm.v[b as usize]) * 0.5),
                    };
                    hit && vis.edge_idx(*ei, a, b)
                })
                .map(|(_, &(a, b))| Comp::E(a, b))
                .collect()
        }
        CompMode::Face => (0..pm.f.len())
            .filter(|&f| {
                let hit = match rect {
                    Some(r) => face_rect_hit(&pm.f[f], &screen, r),
                    None => inside(pm.face_center(f)) || pm.f[f].iter().any(|&v| inside(pm.v[v as usize])),
                };
                hit && vis.face(f)
            })
            .map(Comp::F)
            .collect(),
    }
}

/// Particles as soft dots (drawn with egui on top of the image).
/// Distance dimension labels at the middle of their lines.
pub fn draw_annotations(s: &Scene, vp: &Viewport, cv: &CamView, painter: &egui::Painter) {
    for n in s.nodes.values().filter(|n| n.kind == "distanceDimension") {
        if !s.is_visible(&n.id) {
            continue;
        }
        let Some((a, b, d)) = s.distance_of(&n.id) else { continue };
        if let Some(q) = cv.project((a + b) * 0.5, vp.rect) {
            painter.text(q + egui::vec2(0.0, -8.0), egui::Align2::CENTER_BOTTOM, inca_core::math::fmt_num(d), egui::FontId::proportional(12.0), Color32::WHITE);
        }
    }
}

pub fn draw_particles(s: &Scene, vp: &Viewport, cv: &CamView, painter: &egui::Painter) {
    for (em, list) in &s.dynamics.particles {
        let size = s.node(em).and_then(|n| n.extra["size"].as_f64()).unwrap_or(3.0) as f32;
        for p in list {
            if let Some(q) = cv.project(p.p, vp.rect) {
                if !vp.rect.contains(q) {
                    continue;
                }
                let c = inca_core::dynamics::Dynamics::particle_color(s, em, p);
                let col = Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 200.0) as u8);
                painter.circle_filled(q, size * 0.5, col);
            }
        }
    }
}

/// Vertex dots for component mode (drawn with egui on top of the image).
/// Soft Selection weights (JS softWeights): selected verts 1, others by world distance to the nearest selected one.
pub fn soft_weights(s: &Scene, id: &str, verts: &[u32], radius: f64, linear: bool) -> Vec<(u32, f64)> {
    let Some(pm) = s.node(id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return vec![] };
    let wm = s.world_matrix(id);
    let p: Vec<DVec3> = pm.v.iter().map(|q| wm.transform_point3(*q)).collect();
    let sel: std::collections::HashSet<u32> = verts.iter().copied().collect();
    let sp: Vec<DVec3> = verts.iter().map(|&v| p[v as usize]).collect();
    let mut out = vec![];
    for (i, q) in p.iter().enumerate() {
        if sel.contains(&(i as u32)) {
            out.push((i as u32, 1.0));
            continue;
        }
        let d = sp.iter().map(|s| (*s - *q).length()).fold(f64::INFINITY, f64::min);
        if d < radius {
            let t = 1.0 - d / radius;
            out.push((i as u32, if linear { t } else { t * t * (3.0 - 2.0 * t) }));
        }
    }
    out
}

/// Symmetry partners (JS symmetryPartners): appends the mirror image of each vertex to `verts`
/// and returns, per entry, the index of the entry it mirrors (-1 for originals).
/// `mode`: 1 object X, 2 world X, 3 world Y, 4 world Z.
pub fn symmetry_partners(s: &Scene, id: &str, verts: &mut Vec<u32>, weights: &mut Vec<f64>, mode: usize) -> Option<Vec<i64>> {
    if mode == 0 || verts.is_empty() {
        return None;
    }
    let node = s.node(id)?;
    // curves mirror their CVs too (the JS passes `curve.cvs` as the point list)
    let pts: &[DVec3] = match node.curve() {
        Some(c) => &c.cvs,
        None => &node.mesh()?.mesh.v,
    };
    let ax = if mode == 1 { 0 } else { mode - 2 };
    let wm = s.world_matrix(id);
    let p: Vec<DVec3> = pts.iter().map(|q| if mode == 1 { *q } else { wm.transform_point3(*q) }).collect();
    let b = p.iter().fold(Aabb::EMPTY, |mut b, q| {
        b.add(*q);
        b
    });
    let tol = (b.size().length() * 1e-4).max(1e-6);
    let cell = |q: DVec3| ((q.x / tol).floor() as i64, (q.y / tol).floor() as i64, (q.z / tol).floor() as i64);
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    for (i, q) in p.iter().enumerate() {
        grid.entry(cell(*q)).or_default().push(i);
    }
    let find = |q: DVec3| -> Option<usize> {
        let (cx, cy, cz) = cell(q);
        let mut best: Option<(f64, usize)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &j in grid.get(&(cx + dx, cy + dy, cz + dz)).into_iter().flatten() {
                        let d = (p[j] - q).length();
                        if d <= tol && best.is_none_or(|b| d < b.0) {
                            best = Some((d, j));
                        }
                    }
                }
            }
        }
        best.map(|b| b.1)
    };
    let mut idx: HashMap<u32, usize> = verts.iter().enumerate().map(|(i, &v)| (v, i)).collect();
    let mut map = vec![-1i64; verts.len()];
    let n = verts.len();
    for i in 0..n {
        let mut q = p[verts[i] as usize];
        q[ax] = -q[ax];
        let Some(j) = find(q) else { continue };
        if j as u32 == verts[i] || idx.contains_key(&(j as u32)) {
            continue;
        }
        idx.insert(j as u32, verts.len());
        verts.push(j as u32);
        map.push(i as i64);
        if !weights.is_empty() {
            weights.push(weights[i]);
        }
    }
    map.iter().any(|&m| m >= 0).then_some(map)
}

/// Mirror a world/local point across the symmetry plane (see `symmetry_partners`).
pub fn mirror_point(p: DVec3, mode: usize) -> DVec3 {
    let ax = if mode == 1 { 0 } else { mode - 2 };
    let mut q = p;
    q[ax] = -q[ax];
    q
}

/// Soft Selection falloff colour, as the JS vertex overlay:
/// `0x111111.lerp(1, 0.85k + 0.1, 0), 0.3 + 0.7k)`.
pub fn falloff_color(w: f64) -> Color32 {
    let k = w.clamp(0.0, 1.0) as f32;
    let base = 0x11 as f32 / 255.0;
    let t = 0.3 + 0.7 * k;
    let target = [1.0, 0.85 * k + 0.1, 0.0];
    let ch = |tg: f32| ((base + (tg - base) * t) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(ch(target[0]), ch(target[1]), ch(target[2]))
}

/// Fill a projected convex polygon with an optional outline without epaint's unbounded miter
/// joins: `Shape::convex_polygon`/`closed_line` divide by the squared bisector length, so a
/// projected sharp corner (cone apex, near edge-on cube face) spikes across the viewport.
pub fn draw_polygon(painter: &egui::Painter, pts: &[Pos2], fill: Color32, stroke: Option<Stroke>) {
    if pts.len() < 3 {
        return;
    }
    if fill != Color32::TRANSPARENT {
        let mut mesh = egui::Mesh::default();
        for p in pts {
            mesh.colored_vertex(*p, fill);
        }
        for i in 1..pts.len() as u32 - 1 {
            mesh.add_triangle(0, i, i + 1);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    if let Some(stroke) = stroke {
        if stroke.width > 0.0 && stroke.color.a() > 0 {
            // Open polyline with the first point repeated: epaint bevels sharp joins there.
            let mut loop_pts = Vec::with_capacity(pts.len() + 1);
            loop_pts.extend_from_slice(pts);
            loop_pts.push(pts[0]);
            painter.add(egui::Shape::line(loop_pts, stroke));
        }
    }
}

/// Component dots are drawn by the GPU (`build_draws`); this adds only the preselection
/// highlight, which is at most one component.
pub fn draw_component_overlay(s: &Scene, vp: &Viewport, cv: &CamView, painter: &egui::Painter, hover: Option<(&str, &Comp, bool)>) {
    let Some((id, c, selected)) = hover else { return };
    let Some(n) = s.node(id) else { return };
    let wm = s.world_matrix(id);
    // Maya: red when hovering something that will be added, green when it is already selected.
    let color = if selected { Color32::from_rgb(64, 230, 90) } else { Color32::from_rgb(255, 42, 42) };
    // curve CVs are the curve's vertices (the JS hover point uses `curve.cvs`)
    let pr = |v: u32| {
        let p = match n.curve() {
            Some(cu) => cu.cvs.get(v as usize).copied()?,
            None => n.mesh()?.mesh.v.get(v as usize).copied()?,
        };
        cv.project(wm.transform_point3(p), vp.rect)
    };
    match c {
        Comp::V(v) => {
            if let Some(q) = pr(*v) {
                // the JS hover point is 9 px, square, always on top
                painter.rect_filled(Rect::from_center_size(q, egui::vec2(9.0, 9.0)), 0.0, color);
            }
        }
        Comp::E(a, b) => {
            if let (Some(qa), Some(qb)) = (pr(*a), pr(*b)) {
                painter.line_segment([qa, qb], egui::Stroke::new(2.0, color));
            }
        }
        Comp::F(f) => {
            let Some(pm) = n.mesh().map(|m| &m.mesh) else { return };
            // Maya's prehighlight face: a translucent fill with a contour in the same red
            // (would add) or green (already selected) colour, like the Edit Pivot snap highlight.
            let pts: Vec<Pos2> = pm.f[*f].iter().filter_map(|&v| pr(v)).collect();
            if pts.len() >= 3 {
                let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 89);
                draw_polygon(painter, &pts, fill, Some(egui::Stroke::new(2.0, color)));
            }
        }
    }
}

/// Component overlay for curves: 6 px CV dots (purple, selected yellow, always on top — the
/// JS `pointsMatX` has depthTest off) and the dashed CV hull, as `updateComponentOverlays`.
pub fn draw_curve_components(s: &Scene, vp: &Viewport, cv: &CamView, painter: &egui::Painter) {
    if s.comp_mode.is_none() {
        return;
    }
    let dot = Color32::from_rgb(0xd1, 0x6f, 0xf0);
    let dot_sel = Color32::from_rgb(0xff, 0xe6, 0x00);
    let hull = Color32::from_rgb(0xc0, 0x70, 0xff);
    for id in s.hilite() {
        let Some(c) = s.node(&id).and_then(|n| n.curve()) else { continue };
        let wm = s.world_matrix(&id);
        let sel = s.comp_sel(&id);
        let pts: Vec<Option<Pos2>> = c.cvs.iter().map(|p| cv.project(wm.transform_point3(*p), vp.rect)).collect();
        // the hull is a line through the CVs in order (the JS `THREE.Line`, not the sampled curve)
        let mut run: Vec<Pos2> = vec![];
        for p in pts.iter().chain(std::iter::once(&None)) {
            match p {
                Some(q) => run.push(*q),
                None => {
                    if run.len() > 1 {
                        painter.add(egui::Shape::dashed_line(&run, Stroke::new(1.0, hull), 6.0, 5.0));
                    }
                    run.clear();
                }
            }
        }
        for (i, p) in pts.iter().enumerate() {
            if let Some(q) = p {
                let color = if sel.v.contains(&(i as u32)) { dot_sel } else { dot };
                painter.rect_filled(Rect::from_center_size(*q, egui::vec2(6.0, 6.0)), 0.0, color);
            }
        }
    }
}

/// World bbox of the current selection (components when in component mode).
pub fn selection_bbox(s: &Scene) -> Aabb {
    let mut b = Aabb::EMPTY;
    if s.comp_mode.is_some() {
        for id in s.hilite() {
            let Some(n) = s.node(&id) else { continue };
            let wm = s.world_matrix(&id);
            for v in s.comp_verts(&id) {
                if let Some(c) = n.curve() {
                    if let Some(p) = c.cvs.get(v as usize) {
                        b.add(wm.transform_point3(*p));
                    }
                } else if let Some(pm) = n.mesh() {
                    if let Some(p) = pm.mesh.v.get(v as usize) {
                        b.add(wm.transform_point3(*p));
                    }
                }
            }
        }
        if !b.is_empty() {
            return b;
        }
    }
    selected_objects_bbox(s)
}

/// World bbox of the selected objects only (JS `lookAtSelection` ignores components).
pub fn selected_objects_bbox(s: &Scene) -> Aabb {
    let mut b = Aabb::EMPTY;
    for id in &s.sel {
        b.union(&s.world_bbox(id));
        if s.world_bbox(id).is_empty() {
            b.add(s.world_matrix(id).transform_point3(DVec3::ZERO));
        }
    }
    b
}

pub fn scene_bbox(s: &Scene) -> Aabb {
    let mut b = Aabb::EMPTY;
    for id in s.all_dag(false) {
        let Some(n) = s.node(&id) else { continue };
        // JS `frameAll`: visible objects of these kinds, never the startup cameras
        if !s.is_visible(&id) || n.startup() {
            continue;
        }
        if !matches!(n.kind.as_str(), "mesh" | "curve" | "light" | "locator" | "camera") {
            continue;
        }
        b.union(&s.local_bbox(&id).transformed(&s.world_matrix(&id)));
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_backface_wire_brightens_the_mesh_color() {
        let ls = LiveConstraintStyle { wire_overlay: true, wire_color: [0.0; 3], mesh_color: true, color: [0.0, 0.33, 1.0], mesh_alpha: true, alpha: 0.75 };
        let b = live_backface_wire(&ls);
        assert_eq!(b[0], 0.0);
        assert!(b[1] > 0.5, "backface wire should read as a light blue: {b:?}");
        assert!((b[2] - 1.0).abs() < 1e-6);
    }

    /// A parent joint at the origin and a child joint at `child` (world space): (scene, parent).
    fn bone_scene(child: DVec3) -> (Scene, String) {
        let mut s = Scene::new();
        let j1 = s.create_handle("joint", "j1");
        let j2 = s.create_handle("joint", "j2");
        s.reparent(&j2, Some(&j1), None);
        for (attr, v) in [("tx", child.x), ("ty", child.y), ("tz", child.z)] {
            s.set_attr_f(&j2, attr, v);
        }
        (s, j1)
    }

    /// The four base corners of the first bone, relative to the base centre, and its direction.
    fn bone_corners(s: &Scene, j: &str) -> (Vec<DVec3>, DVec3) {
        let l = joint_bone_lines(s, j, [1.0; 4]);
        assert_eq!(l.len(), 16, "one bone is 8 lines");
        let p = |i: usize| DVec3::new(l[i].pos[0] as f64, l[i].pos[1] as f64, l[i].pos[2] as f64);
        let (a, b) = (p(0), p(3));
        let base = a + (b - a) * 0.15;
        ([1, 5, 9, 13].iter().map(|&i| p(i) - base).collect(), (b - a).normalize())
    }

    /// #46: a bone that doesn't lie along an axis used to blow up, because the base corners came
    /// from `any_orthonormal_vector` of the unnormalised bone vector.
    #[test]
    fn bone_base_stays_small_and_square_off_axis() {
        for child in [DVec3::new(3.0, 4.0, 12.0), DVec3::new(4.0, 4.0, 0.05), DVec3::new(-2.0, 7.0, -5.0), DVec3::new(0.0, 6.0, 0.0)] {
            let (s, j1) = bone_scene(child);
            let (corners, dir) = bone_corners(&s, &j1);
            for c in &corners {
                assert!((c.length() - 0.25).abs() < 1e-5, "{child}: corner {c} should be the joint radius 0.25 from the axis");
                assert!(c.dot(dir).abs() < 1e-5, "{child}: corner {c} isn't across the bone");
            }
            assert!(corners[0].dot(corners[1]).abs() < 1e-5, "{child}: the base isn't square");
        }
    }

    /// The bone's thickness follows the joint radius, not its length (short bones are capped).
    #[test]
    fn bone_width_follows_the_joint_radius_not_the_length() {
        for (len, want) in [(2.0, 0.25), (20.0, 0.25), (200.0, 0.25), (0.4, 0.1)] {
            let (s, j1) = bone_scene(DVec3::new(len, 0.0, 0.0));
            let (corners, _) = bone_corners(&s, &j1);
            assert!((corners[0].length() - want).abs() < 1e-5, "length {len}: half width {}", corners[0].length());
        }
        let (mut s, j1) = bone_scene(DVec3::new(10.0, 0.0, 0.0));
        s.nodes.get_mut(&j1).unwrap().passthrough.insert("rig".into(), serde_json::json!({ "radius": 2.0 }));
        let (corners, _) = bone_corners(&s, &j1);
        assert!((corners[0].length() - 1.0).abs() < 1e-5, "radius 2: half width {}", corners[0].length());
    }

    /// The bone follows the joint circles when the rig is scaled (e.g. a cm rig under a 0.01 group).
    #[test]
    fn bone_width_scales_with_the_joint() {
        for k in [0.01, 3.0] {
            let (mut s, j1) = bone_scene(DVec3::new(4.0, 2.0, 1.0));
            let g = s.create_group("rig", None);
            s.reparent(&j1, Some(&g), None);
            for a in ["sx", "sy", "sz"] {
                s.set_attr_f(&g, a, k);
            }
            let (corners, dir) = bone_corners(&s, &j1);
            for c in &corners {
                assert!((c.length() - 0.25 * k).abs() < 1e-6 * k.max(1.0), "scale {k}: half width {} should be {}", c.length(), 0.25 * k);
                assert!(c.dot(dir).abs() < 1e-6, "scale {k}: corner not across the bone");
            }
        }
    }

    /// Nudging the child joint across a plane doesn't make the bone spin: its base moves only a
    /// little, as the bone itself does.
    #[test]
    fn nudging_a_joint_does_not_flip_its_bone() {
        let cases = [
            (DVec3::new(4.0, 4.0, 0.05), DVec3::new(4.0, 4.0, -0.05)),
            (DVec3::new(4.0, 0.05, 3.0), DVec3::new(4.0, -0.05, 3.0)),
            (DVec3::new(0.05, 4.0, 3.0), DVec3::new(-0.05, 4.0, 3.0)),
            // nearly along the joint's Y axis, leaning diagonally (where a fallback threshold
            // used to swap the reference axis)
            (DVec3::new(0.42, 6.0, 0.42), DVec3::new(0.43, 6.0, 0.43)),
            (DVec3::new(0.05, 6.0, 0.05), DVec3::new(0.06, 6.0, 0.06)),
        ];
        for (p, q) in cases {
            let (s1, j) = bone_scene(p);
            let (s2, _) = bone_scene(q);
            let (c1, _) = bone_corners(&s1, &j);
            let (c2, _) = bone_corners(&s2, &j);
            let moved = c1.iter().zip(&c2).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
            assert!(moved < 0.02, "{p} -> {q}: a base corner jumped {moved}");
        }
    }

    /// Soft/Hard Edges: hard edges are one solid line, soft ones carry their other endpoint for
    /// the shader's screen-space stipple; both keep the edge's culling normals.
    #[test]
    fn soft_hard_wire_marks_only_soft_edges() {
        let gen = |ty: &str| inca_core::primitives::generate(ty, &serde_json::Map::new()).unwrap();
        // a cube is all hard: the same lines as the plain wire, none marked soft
        let cube = gen("polyCube");
        let w = soft_hard_wire(&cube);
        assert_eq!(w.len(), build_wire_lines(&cube).len());
        assert!(w.iter().all(|v| v.soft == 0.0 && v.other == [0.0; 3]));
        // a sphere is all soft: one line per edge, each vertex pointing at the other endpoint
        let sphere = gen("polySphere");
        let topo = sphere.topo();
        let w = soft_hard_wire(&sphere);
        assert_eq!(w.len(), topo.edges.len() * 2);
        for (e, &(a, b)) in topo.edges.iter().enumerate() {
            assert_eq!(w[2 * e].soft, 1.0);
            assert_eq!(w[2 * e].other, to_f32(sphere.v[b as usize]));
            assert_eq!(w[2 * e + 1].soft, 1.0);
            assert_eq!(w[2 * e + 1].other, to_f32(sphere.v[a as usize]));
        }
        // a cylinder mixes both, matching hard_edges edge for edge
        let cyl = gen("polyCylinder");
        let t = cyl.topo();
        let hard = cyl.hard_edges(&t);
        assert!(hard.iter().any(|&h| h) && hard.iter().any(|&h| !h));
        let w = soft_hard_wire(&cyl);
        for (e, &h) in hard.iter().enumerate() {
            assert_eq!([w[2 * e].soft, w[2 * e + 1].soft], [if h { 0.0 } else { 1.0 }; 2]);
        }
        assert!(w.iter().all(|v| v.normal != [0.0; 3]), "the stipple keeps the culling normals");
    }

    /// Switching Soft/Hard Edges on or off, or softening the mesh, changes the GPU buffer key,
    /// so the cached wire is rebuilt.
    #[test]
    fn soft_hard_display_changes_the_mesh_buffer_key() {
        let mut s = Scene::new();
        let c = s.create_mesh("polyCube", &inca_core::params::Params::new(), None);
        let k = mesh_key(&s, &c, 2);
        assert_eq!(mesh_wire_key(k, false), k);
        assert_ne!(mesh_wire_key(k, true), k);
        let mut p = inca_core::params::Params::new();
        p.insert("angle".into(), serde_json::json!(180.0));
        s.apply_op(&c, "polySoftEdge", p, true);
        let k2 = mesh_key(&s, &c, 2);
        assert_ne!(mesh_wire_key(k2, true), mesh_wire_key(k, true));
    }
    use inca_core::params::Params;
    use egui::pos2;

    fn setup() -> (Scene, Viewport, CamView, Id) {
        let mut s = Scene::new();
        let id = s.create_mesh("polyCube", &Params::new(), None);
        let mut vp = Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let b = s.world_bbox(&id);
        frame_box(&mut s, "persp", &b, 800.0 / 600.0);
        let cv = cam_view(&s, "persp", [800.0, 600.0]);
        (s, vp, cv, id)
    }

    #[test]
    fn frame_all_ignores_startup_cameras() {
        let (mut s, _, _, id) = setup();
        let cam = s.find("persp").unwrap();
        s.nodes.get_mut(&cam).unwrap().xf.t = [1000.0, 0.0, 0.0];
        let mesh_box = s.world_bbox(&id);
        let b = scene_bbox(&s);
        assert!((b.center() - mesh_box.center()).length() < 1e-9, "startup camera must not widen the box");
        // user cameras do count (JS frameAll includes kind camera)
        let c = s.create_camera("shotCam", inca_core::scene::CamShape::default(), false);
        s.nodes.get_mut(&c).unwrap().xf.t = [0.0, 10.0, 0.0];
        let b = scene_bbox(&s);
        assert!(b.max.y > mesh_box.max.y, "the user camera must be included");
    }

    #[test]
    fn smooth_preview_uses_the_division_preference() {
        let (mut s, _, _, id) = setup();
        let r = inca_core::scene::NodeRef::Dag(id.clone());
        s.set_attr(&r, "smoothLevel", serde_json::json!(1));
        let mut cache = std::collections::HashMap::new();
        let d1 = display_mesh(&s, &id, &mut cache, 1).unwrap();
        let d2 = display_mesh(&s, &id, &mut cache, 2).unwrap();
        assert!(d2.v.len() > d1.v.len(), "more divisions must add vertices");
        // like the JS, levels 1 and 3 only change the cage; both show the same smooth mesh
        s.set_attr(&r, "smoothLevel", serde_json::json!(3));
        let d3 = display_mesh(&s, &id, &mut cache, 2).unwrap();
        assert_eq!(d3.v.len(), d2.v.len());
    }

    /// The Default Lighting studio reflection is for the interactive viewport only: a hardware
    /// render (beauty) keeps the plain default light.
    #[test]
    fn default_studio_reflection_is_viewport_only() {
        let (s, vp, cv, _) = setup();
        assert_eq!(frame_uniform(&s, &vp, &cv, 0).render[3], 1.0);
        let mut render = vp.clone();
        render.beauty = true;
        assert_eq!(frame_uniform(&s, &render, &cv, 0).render[3], 0.0);
    }

    #[test]
    fn sky_dome_is_the_environment_not_a_punctual_light() {
        let (mut s, vp, cv, _) = setup();
        s.create_light("skyDomeLight");
        // the sky only joins "Use All Lights"
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.sky[0], 0.0);
        let mut all = vp.clone();
        all.lights = LightMode::All;
        let fu = frame_uniform(&s, &all, &cv, 0);
        assert_eq!(fu.sky[0], 1.0);
        assert_eq!(fu.sky[1], 1.0);
        assert_eq!(fu.mode[1], 0.0, "sky dome must not enter the punctual light list");
        assert!((fu.sky_col[3] - 1.0).abs() < 1e-6);
        // a textureFile switches the shader to the equirect texture (2), and the renderer
        // falls back to 1 when the file cannot be loaded
        let id = s.find("skyDomeLight1").unwrap();
        s.set_attr(&inca_core::scene::NodeRef::Dag(id.clone()), "textureFile", serde_json::json!("sky.hdr"));
        let fu = frame_uniform(&s, &all, &cv, 0);
        assert_eq!(fu.sky[0], 2.0);
        assert_eq!(sky_texture_file(&s, &all).as_deref(), Some("sky.hdr"));
        s.set_attr(&inca_core::scene::NodeRef::Dag(id.clone()), "textureFile", serde_json::json!(""));
        // showBackground off keeps the environment but draws the normal viewport background
        s.set_attr(&inca_core::scene::NodeRef::Dag(id), "showBackground", serde_json::json!(false));
        let fu = frame_uniform(&s, &all, &cv, 0);
        assert_eq!(fu.sky[0], 1.0);
        assert_eq!(fu.sky[1], 0.0);
    }

    #[test]
    fn shadow_maps_follow_light_flags_and_use_all_lights() {
        let (mut s, mut vp, cv, _) = setup();
        let d = s.create_light("directionalLight");
        let p = s.create_light("pointLight");
        s.set_attr(&inca_core::scene::NodeRef::Dag(d.clone()), "shadows", serde_json::json!(true));
        s.set_attr(&inca_core::scene::NodeRef::Dag(p.clone()), "shadows", serde_json::json!(true));
        vp.lights = LightMode::All;
        // the viewport option gates every map, like `renderer.shadowMap.enabled`
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.shadow_info[0][0], -1.0);
        vp.shadows = true;
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.shadow_info[0][1], 1.0, "directional light uses an orthographic map");
        assert_eq!(fu.shadow_info[0][0], 0.0);
        assert_eq!(fu.shadow_info[1][1], 3.0, "point light uses a cube map");
        assert_eq!(fu.shadow_info[1][0], 1.0, "the point light starts after the directional map and takes six layers");
        // Use Default Lighting turns the shadow maps off again (JS `o.lighting === 'all'`)
        vp.lights = LightMode::Default;
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.shadow_info[0][0], -1.0);
        // light with shadows off still allocates nothing
        vp.lights = LightMode::All;
        s.set_attr(&inca_core::scene::NodeRef::Dag(d), "shadows", serde_json::json!(false));
        s.set_attr(&inca_core::scene::NodeRef::Dag(p), "shadows", serde_json::json!(false));
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.shadow_info[0][0], -1.0);
        assert_eq!(fu.shadow_info[1][0], -1.0);
    }

    #[test]
    fn area_lights_carry_rectangle_axes_and_more_than_eight_lights_reach_the_gpu() {
        let (mut s, mut vp, cv, _) = setup();
        let a = s.create_light("areaLight");
        s.nodes.get_mut(&a).unwrap().xf.s = [3.0, 2.0, 1.0];
        for _ in 0..10 {
            s.create_light("pointLight");
        }
        vp.lights = LightMode::All;
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.mode[1], 11.0, "the old eight-light cap must be gone");
        let area = (0..11).find(|&i| fu.lights[i].pos[3] == 4.0).expect("area light in the list");
        let au = fu.lights[area].half_u;
        let av = fu.lights[area].half_v;
        let u = glam::Vec3::new(au[0], au[1], au[2]);
        let v = glam::Vec3::new(av[0], av[1], av[2]);
        assert!((u.length() - 3.0).abs() < 1e-5, "JS width = 2 * scale.x, half axis = 3");
        assert!((v.length() - 2.0).abs() < 1e-5, "JS height = 2 * scale.y, half axis = 2");
        // the frame array still has a finite size, but far beyond the old cap
        for _ in 0..(MAX_LIGHTS as usize + 4) {
            s.create_light("pointLight");
        }
        let fu = frame_uniform(&s, &vp, &cv, 0);
        assert_eq!(fu.mode[1], MAX_LIGHTS as f32);
    }

    #[test]
    fn emission_is_additive_and_unlit_shaders_stay_flat() {
        let (mut s, _, _, _) = setup();
        // standardSurface: base and emission travel separately so the shader can add the
        // emission after lighting, like three.js `totalEmissiveRadiance`
        let mid = s.create_material("standardSurface", Some("emissiveMat"));
        s.set_dep_attr(&mid, "base", serde_json::json!(1.0));
        s.set_dep_attr(&mid, "baseColor", serde_json::json!([0.0, 0.0, 1.0]));
        s.set_dep_attr(&mid, "emission", serde_json::json!(2.0));
        s.set_dep_attr(&mid, "emissionColor", serde_json::json!([1.0, 0.0, 0.0]));
        assert_eq!(mat_color(&s, &mid), [0.0, 0.0, 1.0]);
        assert_eq!(mat_emission(&s, &mid), [2.0, 0.0, 0.0]);
        // surfaceShader outColor is the unlit base itself, not an added emission
        let sid = s.create_material("surfaceShader", Some("flatMat"));
        s.set_dep_attr(&sid, "outColor", serde_json::json!([0.25, 0.5, 0.75]));
        assert_eq!(mat_color(&s, &sid), [0.25, 0.5, 0.75]);
        assert_eq!(mat_emission(&s, &sid), [0.0; 3]);
    }

    #[test]
    fn non_colour_maps_fill_the_vertex_channels() {
        let (s, _, _, id) = setup();
        let pm = s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let mut mt = MatTex {
            color: Some(2),
            roughness: Some(3),
            metalness: Some(4),
            emission: Some(5),
            alpha: Some(6),
            specular: Some(7),
            bump: Some(8),
            tint: 0.5,
            emission_scale: 0.3,
            bump_scale: 0.35,
            ..Default::default()
        };
        // each channel has its own three.js texture transform
        mt.uv_xf[1] = UvXf { m: [3.0, 0.0, 0.0, 1.0], t: [0.0; 2] };
        let (tris, _) = build_mesh_buffers(&pm, &|_| [0.4; 3], &|_| Some(mt), &|_| [1.0, 0.0, 0.0]);
        assert!(!tris.is_empty());
        let v = tris[0];
        assert_eq!(v.tex, [2.0, 0.5]);
        assert_eq!(v.aux, [3.0, 4.0, 5.0, 6.0], "roughness, metalness, emission and alpha layers");
        assert_eq!(v.extra, [7.0, 8.0, 0.3, 0.35], "specular, bump, scales");
        assert_eq!(v.emission, [0.3; 3], "an emissive map replaces the flat emission");
        assert!((v.uv_rough[0] - v.uv[0] * 3.0).abs() < 1e-6, "roughness keeps its own UV transform");
        assert!((v.uv_rough[1] - v.uv[1]).abs() < 1e-6);
        assert_eq!(v.uv_bump, v.uv, "untransformed channels keep the raw UV");
    }

    #[test]
    fn history_undo_restores_refresh_the_mesh_cache_key() {
        let (mut s, _, _, id) = setup();
        s.checkpoint("before extrude");
        let mut p = Params::new();
        p.insert("faces".into(), serde_json::json!([0]));
        s.add_history(&id, "polyExtrudeFace", p);
        s.checkpoint("before edit");
        s.set_history_param(&id, 1, "localTranslateZ", serde_json::json!(2.0));
        s.undo();
        let k1 = mesh_key(&s, &id, 1);
        s.undo();
        let k2 = mesh_key(&s, &id, 1);
        assert_ne!(k1, k2, "two undo restores reused the previous viewport mesh cache key");
        assert_eq!(s.node(&id).unwrap().mesh().unwrap().history.len(), 1);
    }

    #[test]
    fn alpha_maps_use_the_transparent_pass_and_invalidate_mesh_buffers() {
        let (mut s, _, _, id) = setup();
        let mid = s.create_material("standardSurface", Some("alphaMat"));
        s.assign_material(&id, &mid, None);
        let tid = s.create_texture("checker", Some("alphaTex"));
        let mesh = s.node(&id).unwrap().mesh().unwrap().clone();
        assert!(!mesh_has_alpha_map(&s, &mesh), "no alpha map yet");
        let before = mesh_key(&s, &id, 1);
        s.set_material_map(&mid, "opacity", &tid, "outColor");
        assert!(mesh_has_alpha_map(&s, &mesh));
        assert_ne!(mesh_key(&s, &id, 1), before, "map edits must rebuild the vertex buffer");
        // Surface Shader ignores an opacity map (applyAttrs leaves alphaMap null).
        let sid = s.create_material("surfaceShader", Some("flatMat"));
        s.set_material_map(&sid, "opacity", &tid, "outColor");
        let mut flat = mesh;
        flat.material = sid;
        assert!(!mesh_has_alpha_map(&s, &flat));
    }

    #[test]
    fn transmissive_materials_use_the_transmission_pass() {
        let mut pbr = inca_core::materials::Pbr::default();
        pbr.transmission = 1.0;
        assert_eq!(mesh_pass(&pbr, false, false), Pass::MeshTransmission);
        // x-ray overrides transmission: the JS sets transparent + depthWrite off instead
        assert_eq!(mesh_pass(&pbr, true, false), Pass::MeshBlend);
        // no transmission: opaque unless transparent or alpha-mapped
        pbr.transmission = 0.0;
        assert_eq!(mesh_pass(&pbr, false, false), Pass::Mesh);
        pbr.opacity = 0.5;
        assert_eq!(mesh_pass(&pbr, false, false), Pass::MeshBlend);
        pbr.opacity = 1.0;
        assert_eq!(mesh_pass(&pbr, false, true), Pass::MeshBlend);
    }

    #[test]
    fn uv_placement_is_baked_into_texture_pixels() {
        let mut place = inca_core::materials::Place2D::new("p".into(), "place2dTexture1".into(), "file");
        place.attrs.insert("repeatU".into(), serde_json::json!(2.0));
        place.attrs.insert("repeatV".into(), serde_json::json!(1.0));
        place.attrs.insert("offsetU".into(), serde_json::json!(0.1));
        place.attrs.insert("offsetV".into(), serde_json::json!(0.2));
        place.attrs.insert("rotateUV".into(), serde_json::json!(90.0));
        // Maya place2dTexture rotates around the UV centre (0.5, 0.5), then repeats/offsets.
        let (u, v) = inca_core::materials::place_uv(Some(&place.attrs), 0.25, 0.5);
        assert!((u - 1.1).abs() < 1e-5, "{u}");
        assert!((v - 0.95).abs() < 1e-5, "{v}");
        // 2D placement is baked into the 256² texture array; UvXf itself is identity.
        let t = inca_core::materials::Texture { id: "t".into(), name: "uvTex".into(), ty: "file".into(), attrs: Params::new(), place: Some(place.id) };
        assert_eq!(UvXf::from_texture(Some(&t)).uv([0.25, 0.5]), [0.25, 0.5]);
    }

    #[test]
    fn render_stats_shadow_flags_pack_into_the_draw_uniform() {
        let u = DrawUniform::new(Mat4::IDENTITY).shadows(false, true);
        assert_eq!(u.shadow, [1.0, 0.0, 0.0, 0.0], "x receives, y casts");
        let u = DrawUniform::new(Mat4::IDENTITY).shadows(true, false);
        assert_eq!(u.shadow, [0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn coat_and_sheen_pack_into_the_draw_uniform() {
        let u = DrawUniform::new(Mat4::IDENTITY).shadows(true, true).coat(0.7, 0.05).sheen([0.2, 0.4, 0.6], 0.5);
        assert_eq!(u.shadow, [1.0, 1.0, 0.7, 0.05], "coat amount/roughness share the shadow vector");
        assert_eq!(u.sheen, [0.1, 0.2, 0.3, 0.5], "three.js premultiplies the sheen colour");
    }

    #[test]
    fn projection_round_trip() {
        let (_, vp, cv, _) = setup();
        let p = DVec3::new(0.2, 0.3, -0.1);
        let q = cv.project(p, vp.rect).unwrap();
        let r = cv.ray(q, vp.rect);
        // the ray through the projected point passes the point
        let t = (p - r.origin).dot(r.dir);
        assert!((r.at(t) - p).length() < 1e-6);
    }

    #[test]
    fn gpu_depth_is_reversed() {
        // near maps to 1 and far to 0, x/y and w are unchanged (perspective and ortho)
        for ortho in [false, true] {
            let proj = if ortho { DMat4::orthographic_rh(-5.0, 5.0, -5.0, 5.0, 0.1, 100.0) } else { DMat4::perspective_rh(0.8, 1.5, 0.1, 100.0) };
            let r = reverse_depth(proj);
            for (z, want) in [(-0.1, 1.0), (-100.0, 0.0)] {
                let p = DVec4::new(0.3, -0.2, z, 1.0);
                let (a, b) = (proj * p, r * p);
                assert!((b.z / b.w - want).abs() < 1e-9, "ortho {ortho} z {z}: {}", b.z / b.w);
                assert!((b.z / b.w - (1.0 - a.z / a.w)).abs() < 1e-9);
                assert_eq!((a.x, a.y, a.w), (b.x, b.y, b.w));
            }
        }
    }

    #[test]
    fn only_perspective_views_draw_with_reversed_depth() {
        // the uploaded view-projection and the depth test the GPU picks must agree: reversed for
        // perspective, forward for ortho (where linear forward depth is the more precise one)
        let (s, vp, persp, _) = setup();
        let top = cam_view(&s, "top", [800.0, 600.0]);
        assert!(top.ortho && !persp.ortho);
        for cv in [&persp, &top] {
            let f = frame_uniform(&s, &vp, cv, 0);
            assert_eq!(f.reversed_depth(), !cv.ortho);
            let near = cv.eye + cv.fwd * 1.0;
            let far = cv.eye + cv.fwd * 50.0;
            let d = |p: DVec3| {
                let c = cv.gpu_view_proj() * p.extend(1.0);
                c.z / c.w
            };
            // nearer is greater with reversed depth, smaller with forward depth
            assert_eq!(d(near) > d(far), f.reversed_depth(), "ortho {}", cv.ortho);
        }
    }

    #[test]
    fn far_small_object_keeps_its_depth_order_in_f32() {
        // #35: a 1-unit cube 1000 units away (near 0.1, far 10000). The GPU gets an f32
        // view-projection and stores f32 depth; the front face must stay clearly nearer than the
        // back face, which forward 0..1 depth could not do (about one ulp apart)
        let proj = DMat4::perspective_rh(0.01, 1.0, 0.1, 10000.0);
        let depth = |m: DMat4, z: f32| {
            let c = m.as_mat4() * glam::Vec4::new(0.0, 0.0, z, 1.0);
            c.z / c.w
        };
        let fwd = (depth(proj, -1000.5), depth(proj, -999.5));
        let rev = (depth(reverse_depth(proj), -1000.5), depth(reverse_depth(proj), -999.5));
        let ulps = |a: f32, b: f32| (a.to_bits() as i64 - b.to_bits() as i64).abs();
        assert!(rev.1 > rev.0, "front must be nearer (greater) in reversed depth");
        assert!(ulps(rev.0, rev.1) > 1000, "reversed: {} ulps apart", ulps(rev.0, rev.1));
        assert!(ulps(fwd.0, fwd.1) < 10, "forward depth was expected to be nearly flat: {}", ulps(fwd.0, fwd.1));
    }

    #[test]
    fn empty_frame_uses_the_js_default_box() {
        // JS `frame`: an empty box grows to (-6,-6,-6)..(6,6,6) instead of doing nothing
        let mut s = Scene::new();
        frame_box(&mut s, "persp", &Aabb::EMPTY, 1.5);
        let id = camera_id(&s, "persp").unwrap();
        let Shape::Camera(c) = &s.node(&id).unwrap().shape else { panic!("persp is not a camera") };
        let radius = DVec3::splat(12.0).length() * 0.5;
        let vf = c.fov_y(1.5);
        let hf = 2.0 * ((vf / 2.0).tan() * 1.5).atan();
        let d = radius / (vf.min(hf) / 2.0).sin() * 1.05;
        assert!((c.coi - d).abs() < 1e-6, "coi {} != {d}", c.coi);
    }

    #[test]
    fn ortho_frame_matches_the_js_aspect_factor() {
        // JS `frame`: orthoWidth = radius * 2.4 * max(1, aspect / 1.5)
        let mut s = Scene::new();
        let b = Aabb { min: DVec3::splat(-1.0), max: DVec3::splat(1.0) };
        frame_box(&mut s, "top", &b, 2.0);
        let id = camera_id(&s, "top").unwrap();
        let Shape::Camera(c) = &s.node(&id).unwrap().shape else { panic!("top is not a camera") };
        let radius = DVec3::splat(2.0).length() * 0.5;
        assert!((c.ortho_width - radius * 2.4 * (2.0f64 / 1.5)).abs() < 1e-9, "ortho width {}", c.ortho_width);
        // JS `frame` always parks an ortho camera 1000 units back and sets coi = 1000
        assert!((c.coi - 1000.0).abs() < 1e-9);
        let n = s.node(&id).unwrap();
        assert!((DVec3::from_array(n.xf.t) - DVec3::new(0.0, 1000.0, 0.0)).length() < 1e-9, "t {:?}", n.xf.t);
    }

    #[test]
    fn nurbs_surfaces_have_their_own_show_filter() {
        // JS `show.nurbsSurfaces` is separate from `show.polymeshes`
        let mut s = Scene::new();
        let id = s.create_mesh("nurbsSphere", &Params::new(), None);
        let mut vp = Viewport::new("persp");
        assert!(vp.shows(s.node(&id).unwrap()));
        vp.show_nurbs = false;
        assert!(!vp.shows(s.node(&id).unwrap()));
        vp.show_nurbs = true;
        vp.show_meshes = false;
        assert!(vp.shows(s.node(&id).unwrap()));
        let cube = s.create_mesh("polyCube", &Params::new(), None);
        assert!(!vp.shows(s.node(&cube).unwrap()));
        vp.show_meshes = true;
        vp.show_all(false);
        assert!(!vp.shows(s.node(&id).unwrap()) && !vp.shows(s.node(&cube).unwrap()));
    }

    #[test]
    fn tumble_follows_the_js_euler_accumulation() {
        // JS `tumble`: `r[1] -= dx * 0.4; r[0] -= dy * 0.4`, with no pole clamp
        let (mut s, _, _, _) = setup();
        let id = camera_id(&s, "persp").unwrap();
        let (r0, t0) = {
            let n = s.node(&id).unwrap();
            (n.xf.r, n.xf.t)
        };
        tumble(&mut s, "persp", 0.0, 300.0, false);
        let n = s.node(&id).unwrap();
        assert!((n.xf.r[0] - (r0[0] - 120.0)).abs() < 1e-9);
        assert!((n.xf.r[1] - r0[1]).abs() < 1e-9);
        assert!(n.xf.r[0] < -90.0, "the JS tumble flips past the pole");
        // the centre of interest stays put
        let cv = cam_view(&s, "persp", [800.0, 600.0]);
        let old_q = quat_from_euler_deg(r0, "xyz");
        let center = DVec3::from_array(t0) + (old_q * -DVec3::Z) * cv.coi;
        assert!(((cv.eye + cv.fwd * cv.coi) - center).length() < 1e-6);
    }

    #[test]
    fn look_at_selection_works_in_ortho_views() {
        let mut s = Scene::new();
        look_at(&mut s, "top", DVec3::new(10.0, 0.0, 0.0));
        let id = camera_id(&s, "top").unwrap();
        let Shape::Camera(c) = &s.node(&id).unwrap().shape else { panic!("top is not a camera") };
        let eye = DVec3::from_array(s.node(&id).unwrap().xf.t);
        assert!((c.coi - (DVec3::new(10.0, 0.0, 0.0) - eye).length()).abs() < 1e-6);
        // it aims at the target: the forward vector points at it
        let cv = cam_view(&s, "top", [800.0, 600.0]);
        let dir = (DVec3::new(10.0, 0.0, 0.0) - eye).normalize();
        assert!((cv.fwd - dir).length() < 1e-6);
    }

    #[test]
    fn look_at_selection_ignores_component_selection() {
        let (mut s, _, _, id) = setup();
        s.sel = vec![id.clone()];
        s.hilite = vec![id.clone()];
        s.set_comp_mode(Some(CompMode::Vertex));
        s.comp.entry(id.clone()).or_default().v.insert(0);
        let all = s.world_bbox(&id);
        let obj = selected_objects_bbox(&s);
        assert!((obj.min - all.min).length() < 1e-9 && (obj.max - all.max).length() < 1e-9);
        // the component box used by framing is just the single vertex
        assert!(selection_bbox(&s).size().length() < all.size().length() * 0.01);
    }

    #[test]
    fn cached_facing_matches_direct_and_reuses() {
        let (s, _vp, cv, id) = setup();
        let wm = s.world_matrix(&id);
        let mut cache = MeshCache::default();
        let facing = cache.facing(&s, &id, wm, &cv).unwrap();
        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
        // the cached local-space test is equivalent to the world-space inverse-transpose one
        let eye = wm.inverse().transform_point3(cv.eye);
        for f in 0..pm.f.len() {
            assert_eq!(facing[f], pm.face_normal(f).dot(eye - pm.face_center(f)) > 0.0, "face {f}");
        }
        // the same camera reuses the flags; a moved camera is a different key
        assert!(Arc::ptr_eq(&facing, &cache.facing(&s, &id, wm, &cv).unwrap()));
        let mut moved = cv;
        moved.eye += DVec3::X * 2.0;
        assert!(!Arc::ptr_eq(&facing, &cache.facing(&s, &id, wm, &moved).unwrap()));

        // edge visibility by index matches the per-edge face test (xray skips exact occlusion)
        let topo = cache.topo(&s, &id).unwrap();
        let vis = Vis::new(pm, wm, &cv, false, Some(facing.clone()), Some(topo.clone()), &[]);
        for (ei, &(a, b)) in topo.edges.iter().enumerate() {
            assert_eq!(vis.edge_idx(ei, a, b), topo.edge_faces[ei].iter().any(|&f| facing[f]), "edge {ei}");
        }
    }

    #[test]
    fn backface_pick_uses_cached_facing() {
        let (s, mut vp, cv, id) = setup();
        vp.backface = true;
        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
        let depth = |i: usize| cv.depth(pm.v[i]);
        let near = (0..pm.v.len()).min_by(|&a, &b| depth(a).total_cmp(&depth(b))).unwrap();
        let q = cv.project(pm.v[near], vp.rect).unwrap();
        let mut cache = MeshCache::default();
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q, &mut cache), Some(Comp::V(near as u32)));
        // the warm cache returns the same pick
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q, &mut cache), Some(Comp::V(near as u32)));
        // the far corner is culled
        let far = (0..pm.v.len()).max_by(|&a, &b| depth(a).total_cmp(&depth(b))).unwrap();
        let fq = cv.project(pm.v[far], vp.rect).unwrap();
        assert_ne!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, fq, &mut cache), Some(Comp::V(far as u32)));
    }

    #[test]
    fn picks_respect_other_meshes() {
        let (mut s, vp, cv, id) = setup();
        let (near, wp, q) = {
            let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
            let near = (0..pm.v.len()).min_by(|&a, &b| cv.depth(pm.v[a]).total_cmp(&cv.depth(pm.v[b]))).unwrap();
            let wp = s.world_matrix(&id).transform_point3(pm.v[near]);
            (near, wp, cv.project(wp, vp.rect).unwrap())
        };
        let mut cache = MeshCache::default();
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q, &mut cache), Some(Comp::V(near as u32)));
        // a big cube between the camera and the vertex hides it (the JS `occluded` checks all meshes)
        let mid = (cv.eye + wp) * 0.5;
        let occ = s.create_mesh("polyCube", &Params::new(), None);
        s.set_world_matrix(&occ, DMat4::from_scale_rotation_translation(DVec3::splat(0.6), DQuat::IDENTITY, mid));
        assert_ne!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q, &mut cache), Some(Comp::V(near as u32)));
    }

    #[test]
    fn pick_prefers_nearer_mesh_across_objects() {
        let (mut s, vp, cv, a) = setup();
        let (v, p) = {
            let pm = &s.node(&a).unwrap().mesh().unwrap().mesh;
            let v = (0..pm.v.len()).min_by(|&i, &j| cv.depth(pm.v[i]).total_cmp(&cv.depth(pm.v[j]))).unwrap();
            (v, s.world_matrix(&a).transform_point3(pm.v[v]))
        };
        let q = cv.project(p, vp.rect).unwrap();
        // put the second cube behind the first along the eye-to-vertex ray, so its vertex
        // projects to the same pixel but is farther away
        let b = s.create_mesh("polyCube", &Params::new(), None);
        let local = s.node(&a).unwrap().mesh().unwrap().mesh.v[v];
        let far = p + (p - cv.eye).normalize() * 3.0;
        s.set_world_matrix(&b, DMat4::from_translation(far - local));
        let mut cache = MeshCache::default();
        // the farther cube comes first in the highlight list, as it might by DAG order
        let (id, c) = pick_best_component(&s, &vp, &cv, &[b, a.clone()], CompMode::Vertex, q, &mut cache).unwrap();
        assert_eq!(id, a);
        assert_eq!(c, Comp::V(v as u32));
    }

    #[test]
    fn face_pick_prefers_nearer_mesh_across_objects() {
        let (mut s, vp, cv, a) = setup();
        let center = s.world_bbox(&a).center();
        let q = cv.project(center, vp.rect).unwrap();
        // a cube behind the first along the same ray: both are hit, the nearer wins
        let b = s.create_mesh("polyCube", &Params::new(), None);
        s.set_world_matrix(&b, DMat4::from_translation((center - cv.eye).normalize() * 3.0));
        let mut cache = MeshCache::default();
        let (id, _) = pick_best_component(&s, &vp, &cv, &[b, a.clone()], CompMode::Face, q, &mut cache).unwrap();
        assert_eq!(id, a);
    }

    #[test]
    fn curve_cvs_pick_and_region() {
        use inca_core::curves::Curve;
        let mut s = Scene::new();
        let c = s.create_curve(Curve::new(vec![DVec3::new(0.0, 0.0, 0.0), DVec3::new(0.5, 0.5, 0.0)], 1, "open", "cv"), "curve1");
        let mut vp = Viewport::new("persp");
        vp.rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let b = s.world_bbox(&c);
        frame_box(&mut s, "persp", &b, 800.0 / 600.0);
        let cv = cam_view(&s, "persp", [800.0, 600.0]);
        let p = s.world_matrix(&c).transform_point3(DVec3::ZERO);
        let q = cv.project(p, vp.rect).unwrap();
        let mut cache = MeshCache::default();
        // a small cube between the eye and the CV: mesh picks would be occluded, curves never are
        let mesh = s.create_mesh("polyCube", &Params::new(), None);
        s.set_world_matrix(&mesh, DMat4::from_translation(cv.eye + (p - cv.eye) * 0.5) * DMat4::from_scale(DVec3::splat(0.2)));
        let (id, comp) = pick_best_component(&s, &vp, &cv, &[mesh, c.clone()], CompMode::Vertex, q, &mut cache).unwrap();
        assert_eq!(id, c);
        assert_eq!(comp, Comp::V(0));
        // the marquee treats CVs like vertices, in every component mode
        let inside = |r: Pos2| vp.rect.contains(r);
        assert_eq!(region_components(&s, &vp, &cv, &c, CompMode::Vertex, &inside, None, &mut cache), vec![Comp::V(0), Comp::V(1)]);
        for mode in [CompMode::Edge, CompMode::Face] {
            assert_eq!(region_components(&s, &vp, &cv, &c, mode, &inside, None, &mut cache), vec![Comp::V(0), Comp::V(1)]);
            // JS pickComponent has a curve branch that picks CVs in edge and face mode too
            assert_eq!(pick_component(&s, &vp, &cv, &c, mode, q, &mut cache), Some(Comp::V(0)));
        }
    }

    #[test]
    fn pick_radii_match_js() {
        let (s, vp, cv, id) = setup();
        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
        let near = (0..pm.v.len()).min_by(|&a, &b| cv.depth(pm.v[a]).total_cmp(&cv.depth(pm.v[b]))).unwrap();
        let q = cv.project(pm.v[near], vp.rect).unwrap();
        let mut cache = MeshCache::default();
        // the JS vertex radius is 12 px (was 10)
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q + egui::vec2(11.0, 0.0), &mut cache), Some(Comp::V(near as u32)));
        // the JS edge radius is 9 px (was 8), measured from the closest point on the segment
        let topo = cache.topo(&s, &id).unwrap();
        let e = topo.edges.iter().position(|&(a, b)| a == near as u32 || b == near as u32).unwrap();
        let (a, b) = topo.edges[e];
        let (qa, qb) = (cv.project(pm.v[a as usize], vp.rect).unwrap(), cv.project(pm.v[b as usize], vp.rect).unwrap());
        let mid = egui::pos2((qa.x + qb.x) * 0.5, (qa.y + qb.y) * 0.5);
        let dir = (qb - qa).normalized();
        let p = mid + egui::vec2(-dir.y, dir.x) * 8.5;
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Edge, p, &mut cache), Some(Comp::E(a, b)));
    }

    #[test]
    fn marquee_face_skips_backfaces_when_shaded() {
        let (s, vp, cv, id) = setup();
        let faces = s.node(&id).unwrap().mesh().unwrap().mesh.f.len();
        let mut cache = MeshCache::default();
        let shaded = region_components(&s, &vp, &cv, &id, CompMode::Face, &|_| true, None, &mut cache);
        assert!(shaded.len() < faces, "back faces are not selectable in shaded mode");
        assert!(!shaded.is_empty());
        // x-ray shows every face, so all of them can be selected
        let mut xray = vp;
        xray.xray = true;
        let all = region_components(&s, &xray, &cv, &id, CompMode::Face, &|_| true, None, &mut cache);
        assert_eq!(all.len(), faces);
    }

    #[test]
    fn marquee_selects_edges_and_faces_by_their_area_not_their_middle() {
        let (s, vp, cv, id) = setup();
        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
        let vi = pm.v.iter().position(|v| v.x > 0.0 && v.y > 0.0 && v.z > 0.0).unwrap() as u32;
        let top = (0..pm.f.len()).find(|&f| pm.face_normal(f).y > 0.9).unwrap();
        let &(a, b) = pm.topo().edges.iter().find(|(a, b)| (*a == vi || *b == vi) && pm.f[top].contains(a) && pm.f[top].contains(b)).unwrap();

        // A small box on the edge's endpoint: only one endpoint is inside, not the middle.
        let q = cv.project(pm.v[vi as usize], vp.rect).unwrap();
        let r = Rect::from_center_size(q, egui::vec2(5.0, 5.0));
        let edges = marquee_components(&s, &vp, &cv, &id, CompMode::Edge, r);
        assert!(edges.contains(&Comp::E(a, b)), "an edge whose endpoint is in the marquee must be selected: {edges:?}");

        // The same box between the top face's centre and one of its corners.
        let poly: Vec<Pos2> = pm.f[top].iter().map(|&v| cv.project(pm.v[v as usize], vp.rect).unwrap()).collect();
        let n = poly.len() as f32;
        let c = Pos2::new(poly.iter().map(|p| p.x).sum::<f32>() / n, poly.iter().map(|p| p.y).sum::<f32>() / n);
        let p = c + (poly[0] - c) * 0.6;
        assert!(in_polygon(&poly, p), "test setup: the sample is inside the face");
        let r = Rect::from_center_size(p, egui::vec2(5.0, 5.0));
        let faces = marquee_components(&s, &vp, &cv, &id, CompMode::Face, r);
        assert!(faces.contains(&Comp::F(top)), "a face must be selected when the box is on any part of it: {faces:?}");
    }

    #[test]
    fn face_center_dots_follow_selection() {
        let (mut s, _vp, _cv, id) = setup();
        let mut cache = MeshCache::default();
        let geo = cache.faces(&s, &id).unwrap();
        let pts = face_center_points(&s, &id, &geo);
        assert_eq!(pts.len(), geo.centers.len());
        for (p, c) in pts.iter().zip(&geo.centers) {
            assert_eq!(p.pos, to_f32(*c));
            assert_eq!(p.color, [C_DOT[0], C_DOT[1], C_DOT[2], 1.0]);
            // face normals drive the shader's backface culling of the dots
            assert!(p.normal.iter().any(|x| *x != 0.0));
        }
        // selecting a face turns only its dot orange while face components are shown
        s.comp.entry(id.clone()).or_default().f.insert(0);
        // the component set survives object mode, but the dots stay plain there
        let pts = face_center_points(&s, &id, &geo);
        assert_eq!(pts[0].color, [C_DOT[0], C_DOT[1], C_DOT[2], 1.0]);
        s.comp_mode = Some(CompMode::Face);
        let pts = face_center_points(&s, &id, &geo);
        assert_eq!(pts[0].color, [C_FACE_SEL[0], C_FACE_SEL[1], C_FACE_SEL[2], 1.0]);
        assert_eq!(pts[1].color, [C_DOT[0], C_DOT[1], C_DOT[2], 1.0]);
    }

    #[test]
    fn comp_key_tracks_selection_and_geometry() {
        let (mut s, _vp, _cv, id) = setup();
        let mut cache = MeshCache::default();
        let k0 = cache.comp_key(&s, &id, CompMode::Face).unwrap();
        // four viewports redraw the same frame: the hash is computed once
        assert_eq!(cache.comp_key(&s, &id, CompMode::Face), Some(k0));
        // a different selection with the same number of faces must change the key
        s.comp.entry(id.clone()).or_default().f.insert(0);
        s.rev += 1;
        let k1 = cache.comp_key(&s, &id, CompMode::Face).unwrap();
        assert_ne!(k0, k1);
        let f = &mut s.comp.get_mut(&id).unwrap().f;
        f.clear();
        f.insert(1);
        s.rev += 1;
        let k2 = cache.comp_key(&s, &id, CompMode::Face).unwrap();
        assert_ne!(k1, k2);
        // geometry edits bump both revisions (see `Scene::touch`)
        s.node_mut(&id).unwrap().rev += 1;
        s.touch();
        let k3 = cache.comp_key(&s, &id, CompMode::Face).unwrap();
        assert_ne!(k2, k3);
        // edge and face overlays have independent keys
        assert_ne!(cache.comp_key(&s, &id, CompMode::Edge).unwrap(), k3);
    }

    #[test]
    fn icon_picks_use_js_boxes_and_bias() {
        let (mut s, vp, cv, cube) = setup();
        let q = cv.project(DVec3::ZERO, vp.rect).unwrap();
        let d = cv.eye.length();
        let behind = cv.eye + cv.fwd * (d + 3.0);
        // `frame_box` puts the eye only ~2.5 units out, so stay well inside the frustum
        let front = cv.eye + cv.fwd * (d * 0.5);
        let l = s.create_locator("loc1");
        // a locator behind the cube loses (pickBias 0)
        s.set_world_matrix(&l, DMat4::from_translation(behind));
        assert_eq!(pick_object(&s, &vp, &cv, q, &mut MeshCache::default()), Some(cube.clone()));
        // its 2x2x2 box is pickable away from the drawn axis lines: local (0.9, 0.9, 0)
        // is inside the box but 0.9 units from every axis
        s.set_world_matrix(&l, DMat4::from_translation(front));
        let p = cv.project(front + DVec3::new(0.9, 0.9, 0.0), vp.rect).unwrap();
        assert_eq!(pick_object(&s, &vp, &cv, p, &mut MeshCache::default()), Some(l.clone()));
        s.delete_node(&l);
        // joints use a sphere and pickBias 1000: a joint behind the cube still wins
        let j = s.create_handle("joint", "j1");
        s.set_world_matrix(&j, DMat4::from_translation(behind));
        assert_eq!(pick_object(&s, &vp, &cv, q, &mut MeshCache::default()), Some(j));
    }

    #[test]
    fn wire_object_pick_falls_back_to_edges() {
        let (s, mut vp, cv, cube) = setup();
        vp.shade = ShadeMode::Wire;
        let pm = &s.node(&cube).unwrap().mesh().unwrap().mesh;
        // the projected vertex farthest from the silhouette centre is on the hull;
        // 4 px further out the surface ray misses but the wire line is still in range
        let pts: Vec<(Pos2, f32)> = pm.v.iter().filter_map(|v| cv.project(*v, vp.rect)).map(|p| (p, p.distance(vp.rect.center()))).collect();
        let (corner, r) = pts.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let q = corner + (corner - vp.rect.center()).normalized() * 4.0;
        assert!(q.distance(vp.rect.center()) > r);
        assert_eq!(pick_object(&s, &vp, &cv, q, &mut MeshCache::default()), Some(cube.clone()));
        // without the wire fallback the same click hits nothing
        vp.shade = ShadeMode::Shaded;
        assert_eq!(pick_object(&s, &vp, &cv, q, &mut MeshCache::default()), None);
    }

    #[test]
    fn ray_segment_closest_is_accurate() {
        let r = Ray { origin: DVec3::new(0.0, 0.0, 5.0), dir: DVec3::new(0.0, 0.0, -1.0) };
        // a segment crossing the ray at its middle
        let (d, t) = ray_seg_closest(&r, DVec3::new(-0.3, 0.0, 0.0), DVec3::new(0.3, 0.0, 0.0));
        assert!(d < 1e-9, "crossing distance {d}");
        assert!((t - 0.5).abs() < 1e-9, "crossing t {t}");
        // a segment off to the side: the nearest point is its start
        let (d, t) = ray_seg_closest(&r, DVec3::new(0.4, 0.0, -1.0), DVec3::new(1.0, 0.0, -1.0));
        assert!((d - 0.4).abs() < 1e-9, "side distance {d}");
        assert!(t.abs() < 1e-9, "side t {t}");
        // a segment parallel to the ray
        let (d, t) = ray_seg_closest(&r, DVec3::new(0.2, 0.0, 1.0), DVec3::new(0.2, 0.0, -1.0));
        assert!((d - 0.2).abs() < 1e-9, "parallel distance {d}");
        assert!((0.0..=1.0).contains(&t), "parallel t {t}");
    }

    #[test]
    fn masked_objects_do_not_block_picks() {
        let (mut s, vp, cv, cube) = setup();
        let q = cv.project(DVec3::ZERO, vp.rect).unwrap();
        let front = cv.eye + cv.fwd * (cv.coi * 0.5);
        let l = s.create_locator("loc1");
        s.set_world_matrix(&l, DMat4::from_translation(front));
        assert_eq!(pick_object(&s, &vp, &cv, q, &mut MeshCache::default()), Some(l.clone()));
        // masked off, the pick passes through to the cube rather than returning nothing
        assert_eq!(pick_object_if(&s, &vp, &cv, q, &mut MeshCache::default(), &|id| id != l), Some(cube));
    }

    #[test]
    fn marquee_selects_by_js_rules() {
        let (mut s, vp, cv, cube) = setup();
        let q = cv.project(DVec3::ZERO, vp.rect).unwrap();
        // a little box at the centre contains no vertex, but the centre ray hits the face
        let inner = Rect::from_center_size(q, egui::vec2(20.0, 20.0));
        let inside = |p: Pos2| inner.contains(p);
        assert_eq!(region_objects(&s, &vp, &cv, &inside, None, &mut MeshCache::default(), true), Vec::<String>::new());
        assert_eq!(region_objects(&s, &vp, &cv, &inside, Some(inner.center()), &mut MeshCache::default(), true), vec![cube.clone()]);
        // icons are marquee-tested at their pivot, not along their drawn lines
        let l = s.create_locator("loc1");
        let at = cv.eye + cv.fwd * (cv.coi * 0.6) + cv.right * 1.5;
        s.set_world_matrix(&l, DMat4::from_translation(at));
        let arm = cv.project(at + DVec3::X * 0.9, vp.rect).unwrap();
        let r = Rect::from_center_size(arm, egui::vec2(12.0, 12.0));
        assert!(!region_objects(&s, &vp, &cv, &|p| r.contains(p), None, &mut MeshCache::default(), true).contains(&l));
        let p = cv.project(at, vp.rect).unwrap();
        let r = Rect::from_center_size(p, egui::vec2(12.0, 12.0));
        assert!(region_objects(&s, &vp, &cv, &|p| r.contains(p), None, &mut MeshCache::default(), true).contains(&l));
    }

    #[test]
    fn curve_object_pick_competes_by_depth() {
        // the JS intersects the sampled curve line at ray distance (-0.001): a mesh in front wins
        let (mut s, vp, cv, mesh) = setup();
        let front = cv.eye + cv.fwd * (cv.coi * 0.5);
        let behind = cv.eye + cv.fwd * (cv.coi + 3.0);
        let mk = |s: &mut Scene, at: DVec3| {
            s.create_curve(
                inca_core::curves::Curve::new(vec![at - cv.right * 0.3, at + cv.right * 0.3], 1, "open", "cv"),
                "c1",
            )
        };
        let c = mk(&mut s, front);
        let p = cv.project(front, vp.rect).unwrap();
        assert_eq!(pick_object(&s, &vp, &cv, p, &mut MeshCache::default()), Some(c.clone()));
        // now behind the cube: the cube occludes the curve pick
        s.set_world_matrix(&c, DMat4::from_translation(behind - front));
        assert_eq!(pick_object(&s, &vp, &cv, p, &mut MeshCache::default()), Some(mesh));
    }

    #[test]
    fn pick_object_and_components() {
        let (mut s, vp, cv, id) = setup();
        let c = cv.project(DVec3::ZERO, vp.rect).unwrap();
        assert_eq!(pick_object(&s, &vp, &cv, c, &mut MeshCache::default()), Some(id.clone()));
        assert_eq!(pick_object(&s, &vp, &cv, Pos2::new(2.0, 2.0), &mut MeshCache::default()), None);
        // the corner facing the camera (+x +y +z) is visible and pickable
        let pm = &s.node(&id).unwrap().mesh().unwrap().mesh;
        let vi = pm.v.iter().position(|v| v.x > 0.0 && v.y > 0.0 && v.z > 0.0).unwrap();
        let q = cv.project(pm.v[vi], vp.rect).unwrap();
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, q + egui::vec2(3.0, 2.0), &mut MeshCache::default()), Some(Comp::V(vi as u32)));
        // the hidden corner is not picked through the cube
        let hidden = pm.v.iter().position(|v| v.x < 0.0 && v.y < 0.0 && v.z < 0.0).unwrap();
        let hq = cv.project(pm.v[hidden], vp.rect).unwrap();
        assert_ne!(pick_component(&s, &vp, &cv, &id, CompMode::Vertex, hq, &mut MeshCache::default()), Some(Comp::V(hidden as u32)));
        // top face under the cursor
        let top = (0..pm.f.len()).find(|&f| pm.face_normal(f).y > 0.9).unwrap();
        let tq = cv.project(pm.face_center(top), vp.rect).unwrap();
        assert_eq!(pick_component(&s, &vp, &cv, &id, CompMode::Face, tq, &mut MeshCache::default()), Some(Comp::F(top)));
        // marquee over everything selects the cube and only visible vertices
        assert_eq!(marquee_objects(&s, &vp, &cv, vp.rect), vec![id.clone()]);
        let vs = marquee_components(&s, &vp, &cv, &id, CompMode::Vertex, vp.rect);
        assert_eq!(vs.len(), 7);
        // unselectable objects are invisible to both picking and the marquee (JS visibleNodes)
        s.nodes.get_mut(&id).unwrap().selectable = false;
        assert_eq!(pick_object(&s, &vp, &cv, c, &mut MeshCache::default()), None);
        assert!(marquee_objects(&s, &vp, &cv, vp.rect).is_empty());
    }

    #[test]
    fn navigation_keeps_center_of_interest() {
        let (mut s, _, cv, _) = setup();
        let center = cv.eye + cv.fwd * cv.coi;
        tumble(&mut s, "persp", 40.0, 10.0, false);
        let cv2 = cam_view(&s, "persp", [800.0, 600.0]);
        let center2 = cv2.eye + cv2.fwd * cv2.coi;
        assert!((center - center2).length() < 1e-6);
        dolly(&mut s, "persp", 0.5);
        let cv3 = cam_view(&s, "persp", [800.0, 600.0]);
        assert!(cv3.coi < cv2.coi);
        assert!(((cv3.eye + cv3.fwd * cv3.coi) - center).length() < 1e-6);
    }

    #[test]
    fn lasso_and_brush_regions() {
        let tri = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(0.0, 10.0)];
        assert!(in_polygon(&tri, pos2(2.0, 2.0)));
        assert!(!in_polygon(&tri, pos2(8.0, 8.0)));
        let stroke = [pos2(0.0, 0.0), pos2(100.0, 0.0)];
        assert!(on_stroke(&stroke, 5.0, pos2(50.0, 4.0)));
        assert!(!on_stroke(&stroke, 5.0, pos2(50.0, 6.0)));
        let (s, vp, cv, id) = setup();
        let r = vp.rect;
        let poly = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
        assert_eq!(region_objects(&s, &vp, &cv, &|q| in_polygon(&poly, q), None, &mut MeshCache::default(), true), vec![id]);
    }

    #[test]
    fn image_plane_display_only_if_current_follows_its_camera() {
        let mut p = inca_core::scene::ImagePlaneShape::default();
        p.display_only_if_current = true;
        assert!(image_plane_visible(&p, Some("d3"), "d3", "persp"));
        assert!(!image_plane_visible(&p, Some("d3"), "d4", "front"));
        p.display_only_if_current = false;
        assert!(image_plane_visible(&p, Some("d3"), "d4", "front"));
        assert!(image_plane_visible(&p, None, "d4", "front"));
        p.display_only_if_current = true;
        p.locked_to_camera = false;
        p.look_through_camera = "front".into();
        assert!(!image_plane_visible(&p, None, "d3", "persp"));
        assert!(image_plane_visible(&p, None, "d4", "front"));
    }

    #[test]
    fn sharp_projected_polygon_stays_within_its_bounds() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 300.0));
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(screen);
        // ~0.6 degree apex, like a cone side face seen from the side.
        let pts = [pos2(200.0, 50.0), pos2(199.0, 250.0), pos2(201.0, 250.0)];
        let mut out = ctx.run_ui(raw, |ui| {
            draw_polygon(
                ui.painter(),
                &pts,
                Color32::from_rgba_unmultiplied(255, 42, 42, 89),
                Some(Stroke::new(2.0, Color32::from_rgb(255, 42, 42))),
            );
        });
        out.textures_delta.clear();
        assert_eq!(out.shapes.len(), 2, "one fill mesh and one outline");
        let limit = Rect::from_min_max(pos2(199.0, 50.0), pos2(201.0, 250.0)).expand(4.0);
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let mut verts = 0;
        for prim in &prims {
            if let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive {
                for v in &mesh.vertices {
                    verts += 1;
                    assert!(limit.contains(v.pos), "polygon vertex spiked outside {limit:?}: {:?}", v.pos);
                }
            }
        }
        assert!(verts >= 6, "filled triangle and its outline were tessellated");
    }

    #[test]
    fn image_plane_frame_outlines_the_quad() {
        let model = Mat4::from_translation(glam::vec3(1.0, 2.0, 3.0));
        let lines = plane_frame_lines(model, C_WIRE);
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0].pos, [0.0, 1.0, 3.0]);
        assert_eq!(lines[1].pos, [2.0, 1.0, 3.0]);
        assert_eq!(lines[7].pos, [0.0, 1.0, 3.0]);
    }
}
