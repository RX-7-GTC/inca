//! The JS app's SVG icon set (icons_svg.rs, Inca's SVG icon set), rasterized with
//! resvg into cached egui textures.

use crate::icons_svg::{CMD_ICONS, ICONS};
use egui::{vec2, Color32, Rect, Response, Sense, TextureHandle, Ui};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Exact icon for an action id, if one exists (no fallback).
pub fn action_icon(id: &str) -> Option<&'static str> {
    if let Some((_, i)) = CMD_ICONS.iter().find(|(c, _)| *c == id) {
        return Some(i);
    }
    ICONS.iter().find(|(n, _)| *n == id).map(|(n, _)| *n)
}

/// Icon name for an action id: the JS command's icon, an icon of the same name, or `help`.
pub fn for_action(id: &str) -> &'static str {
    if let Some((_, i)) = CMD_ICONS.iter().find(|(c, _)| *c == id) {
        return i;
    }
    if let Some((n, _)) = ICONS.iter().find(|(n, _)| *n == id) {
        return n;
    }
    // a few Rust action ids without a JS twin
    match id {
        "createDirectionalEmitter" | "createEmitter" | "emitFromObject" => "pointLight",
        "gravityField" | "dragField" | "turbulenceField" | "radialField" | "vortexField" | "airField" => "move",
        _ if id.starts_with("assignNew_") => match &id[10..] {
            "lambert" => "lambert",
            "blinn" => "blinn",
            "phong" => "phong",
            "surfaceShader" => "surfaceShader",
            _ => "standardSurface",
        },
        _ => "help",
    }
}

fn fontdb() -> Arc<resvg::usvg::fontdb::Database> {
    static DB: OnceLock<Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        db.set_sans_serif_family("DejaVu Sans");
        Arc::new(db)
    })
    .clone()
}

fn rasterize(svg: &str, px: u32) -> Option<egui::ColorImage> {
    let opt = resvg::usvg::Options { fontdb: fontdb(), ..Default::default() };
    let tree = resvg::usvg::Tree::from_str(svg, &opt).ok()?;
    let mut pm = resvg::tiny_skia::Pixmap::new(px, px)?;
    let s = tree.size();
    let k = px as f32 / s.width().max(s.height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    // tiny-skia pixels are premultiplied
    Some(egui::ColorImage::from_rgba_premultiplied([px as usize, px as usize], pm.data()))
}

#[derive(Clone, Default)]
struct Cache(Arc<Mutex<HashMap<(&'static str, u32), TextureHandle>>>);

/// Texture for an icon at `size` points (rendered at the screen's pixel density).
pub fn texture(ctx: &egui::Context, name: &str, size: f32) -> Option<egui::TextureId> {
    let (name, svg) = ICONS.iter().find(|(n, _)| *n == name).or_else(|| ICONS.iter().find(|(n, _)| *n == "help"))?;
    let px = (size * ctx.pixels_per_point()).round().max(8.0) as u32;
    let cache = ctx.data_mut(|d| d.get_temp_mut_or_default::<Cache>(egui::Id::new("inca-icons")).clone());
    let mut map = cache.0.lock().ok()?;
    if let Some(t) = map.get(&(*name, px)) {
        return Some(t.id());
    }
    let img = rasterize(svg, px)?;
    let t = ctx.load_texture(format!("icon-{name}-{px}"), img, egui::TextureOptions::LINEAR);
    let id = t.id();
    map.insert((*name, px), t);
    Some(id)
}

pub fn paint(ui: &Ui, rect: Rect, name: &str, tint: Color32) {
    if let Some(t) = texture(ui.ctx(), name, rect.width()) {
        ui.painter().image(t, rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
    }
}

fn cursor_from_icon(name: &str, px: u32, hotspot: [u16; 2]) -> Option<egui::CustomCursorImage> {
    let svg = ICONS.iter().find(|(n, _)| *n == name)?.1;
    let img = rasterize(svg, px)?;
    let mut rgba = Vec::with_capacity(img.pixels.len() * 4);
    for p in &img.pixels {
        rgba.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    Some(egui::CustomCursorImage { rgba: rgba.into(), size: [px as u16, px as u16], hotspot })
}

/// Multi-Cut's knife cursor, rasterized once. Kept as straight RGBA because winit wants an
/// unpremultiplied bitmap; the hotspot is the blade tip.
pub fn multicut_cursor() -> Option<egui::CustomCursorImage> {
    static CURSOR: OnceLock<Option<egui::CustomCursorImage>> = OnceLock::new();
    CURSOR.get_or_init(|| cursor_from_icon("multiCutCursor", 32, [5, 3])).clone()
}

/// Cursor for moving an already placed cut point: pointer arrow with a small four-way glyph.
pub fn move_point_cursor() -> Option<egui::CustomCursorImage> {
    static CURSOR: OnceLock<Option<egui::CustomCursorImage>> = OnceLock::new();
    CURSOR.get_or_init(|| cursor_from_icon("movePointCursor", 32, [3, 3])).clone()
}

/// Inca's default arrow pointer, used instead of the OS arrow wherever no semantic cursor
/// (text, hand, resize, tool cursor) is requested.
pub fn default_cursor() -> Option<egui::CustomCursorImage> {
    static CURSOR: OnceLock<Option<egui::CustomCursorImage>> = OnceLock::new();
    CURSOR.get_or_init(|| cursor_from_icon("defaultCursor", 64, [32, 32])).clone()
}

/// Maya's transform-tool cursor: a thin black/white/black wireframe square centred on the pointer
/// hotspot, with the standard arrow's tip at the same point.
pub fn transform_cursor() -> Option<egui::CustomCursorImage> {
    static CURSOR: OnceLock<Option<egui::CustomCursorImage>> = OnceLock::new();
    CURSOR.get_or_init(|| cursor_from_icon("transformCursor", 64, [32, 32])).clone()
}

/// Edit Pivot component-hover cursor variants: Maya shows the snap action, and the selected pivot
/// handle narrows it to one axis or one plane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PivotCursor {
    Align,
    Orient,
    Pos,
    PosX,
    PosY,
    PosZ,
    PosXY,
    PosYZ,
    PosXZ,
    AimX,
    AimY,
    AimZ,
}

/// Maya labels the snap mode on the pointer itself, and a separate bitmap is the only way to keep
/// that label glued to the hotspot (text drawn in-app lags the OS cursor).
pub fn pivot_cursor(kind: PivotCursor) -> Option<egui::CustomCursorImage> {
    // The artwork sits 4 px above the transform cursor's so label descenders fit in the bitmap.
    const HOTSPOT: [u16; 2] = [32, 28];
    // In `PivotCursor` order.
    static CURSORS: OnceLock<[Option<egui::CustomCursorImage>; 12]> = OnceLock::new();
    CURSORS
        .get_or_init(|| {
            let load = |name| cursor_from_icon(name, 64, HOTSPOT);
            [
                load("pivotAlignCursor"),
                load("pivotOrientCursor"),
                load("pivotPosCursor"),
                load("pivotPosXCursor"),
                load("pivotPosYCursor"),
                load("pivotPosZCursor"),
                load("pivotPosXYCursor"),
                load("pivotPosYZCursor"),
                load("pivotPosXZCursor"),
                load("pivotAimXCursor"),
                load("pivotAimYCursor"),
                load("pivotAimZCursor"),
            ]
        })[kind as usize]
        .clone()
}

/// A square icon button like the JS `.ib` (hover grey, blue-grey when on).
pub fn button(ui: &mut Ui, name: &str, tip: &str, on: bool, size: f32) -> Response {
    button_ex(ui, name, tip, on, size, size - 4.0, true)
}

pub fn button_ex(ui: &mut Ui, name: &str, tip: &str, on: bool, size: f32, icon: f32, enabled: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), if enabled { Sense::click() } else { Sense::hover() });
    if on {
        ui.painter().rect_filled(r, 3.0, Color32::from_rgb(0x5d, 0x7a, 0x8f));
        ui.painter().rect_stroke(r.shrink(0.5), 3.0, egui::Stroke::new(1.0, Color32::from_rgb(0x81, 0xa9, 0xc4)), egui::StrokeKind::Inside);
    } else if resp.hovered() && enabled {
        ui.painter().rect_filled(r, 3.0, Color32::from_rgb(0x57, 0x57, 0x57));
    }
    let tint = if enabled { Color32::WHITE } else { Color32::from_white_alpha(100) };
    paint(ui, Rect::from_center_size(r.center(), vec2(icon, icon)), name, tint);
    if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    }
}

/// Dotted double-line separator between status line groups.
pub fn separator(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(8.0, 22.0), Sense::hover());
    let c = Color32::from_gray(0x77);
    for x in [r.min.x + 3.0, r.min.x + 5.0] {
        let mut y = r.min.y + 3.0;
        while y < r.max.y - 3.0 {
            ui.painter().line_segment([egui::pos2(x, y), egui::pos2(x, y + 1.0)], egui::Stroke::new(1.0, c));
            y += 2.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_rasterizes() {
        for (n, svg) in ICONS {
            assert!(rasterize(svg, 24).is_some(), "{n}");
        }
        assert_eq!(for_action("polyCube"), "polyCube");
        assert_eq!(for_action("moveTool"), "move");
    }

    #[test]
    fn multicut_cursor_is_a_valid_bitmap() {
        let c = multicut_cursor().expect("Multi-Cut cursor");
        assert_eq!(c.size, [32, 32]);
        assert_eq!(c.rgba.len(), 32 * 32 * 4);
        assert!(c.rgba.chunks(4).any(|p| p[3] > 0), "cursor is fully transparent");
    }

    #[test]
    fn move_point_cursor_is_a_valid_bitmap() {
        let c = move_point_cursor().expect("move point cursor");
        assert_eq!(c.size, [32, 32]);
        assert_eq!(c.rgba.len(), 32 * 32 * 4);
        assert!(c.rgba.chunks(4).any(|p| p[3] > 0), "cursor is fully transparent");
    }

    #[test]
    fn default_cursor_is_a_valid_bitmap() {
        let c = default_cursor().expect("default cursor");
        assert_eq!(c.size, [64, 64]);
        assert_eq!(c.hotspot, [32, 32]);
        assert_eq!(c.rgba.len(), 64 * 64 * 4);
        assert!(c.rgba.chunks(4).any(|p| p[3] > 0), "cursor is fully transparent");
    }

    #[test]
    fn transform_cursor_square_is_centred_on_the_hotspot() {
        let c = transform_cursor().expect("transform cursor");
        assert_eq!(c.size, [64, 64]);
        assert_eq!(c.hotspot, [32, 32]);
        assert_eq!(c.rgba.len(), 64 * 64 * 4);
        let px = |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            [c.rgba[i], c.rgba[i + 1], c.rgba[i + 2], c.rgba[i + 3]]
        };
        // Black / white / black bands, then a transparent centre; the arrow tip is in that centre.
        let outer = px(32, 24);
        assert!(outer[3] > 150 && outer[0] < 60, "outer black band: {outer:?}");
        let white = px(32, 26);
        assert!(white[3] > 200 && white[0] > 200, "white band: {white:?}");
        let inner = px(32, 27);
        assert!(inner[3] > 150 && inner[0] < 60, "inner black band: {inner:?}");
        assert_eq!(px(32, 30)[3], 0, "square centre must stay transparent");
        assert!(px(32, 32)[3] > 0, "arrow tip missing at the hotspot");
    }

    #[test]
    fn pivot_cursors_carry_a_label_below_the_arrow() {
        use PivotCursor as C;
        // every variant has its own label, so a duplicated bitmap means a miswired name
        let mut seen = std::collections::HashSet::new();
        for kind in [C::Align, C::Orient, C::Pos, C::PosX, C::PosY, C::PosZ, C::PosXY, C::PosYZ, C::PosXZ, C::AimX, C::AimY, C::AimZ] {
            let c = pivot_cursor(kind).unwrap_or_else(|| panic!("{kind:?} cursor"));
            assert!(seen.insert(c.rgba.clone()), "{kind:?}: art repeated from another variant");
            assert_eq!(c.size, [64, 64]);
            // Square centre and arrow tip, matching the transform cursor's pointer position.
            assert_eq!(c.hotspot, [32, 28]);
            assert_eq!(c.rgba.len(), 64 * 64 * 4);
            let at = |x: usize, y: usize| c.rgba[(y * 64 + x) * 4 + 3];
            assert!(at(32, 28) > 0, "{kind:?}: arrow tip missing at the hotspot");
            let labelled = c.rgba.chunks(4).enumerate().filter(|(i, p)| i / 64 >= 44 && p[3] > 0).count();
            assert!(labelled > 4, "{kind:?}: no label pixels below the arrow");
        }
    }
}
