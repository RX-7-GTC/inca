//! Maya-style in-app file browser for Open / Save / Save As / Import / Export / Set Project
//! and the other file pickers, so Linux desktops' native dialogs are not involved.
//!
//! It reuses the Content Browser's directory cache and listing worker: every directory read
//! happens on the worker, and the dialog only paints the cache.

use crate::app::IncaApp;
use crate::content_browser::{drives, fmt_size, fmt_time, home_dir, icon_for, type_label, CbState, Item, Loc, Target};
use crate::theme;
use egui::{pos2, vec2, Align2, Color32, FontId, Layout, Rect, RichText, Sense};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FileMode {
    Open,
    Save,
    Folder,
}

#[derive(Clone, Copy)]
pub struct FileFilter {
    pub label: &'static str,
    pub exts: &'static [&'static str],
}

/// One pending file-browser request. The callback runs after the dialog is closed, so callers
/// keep their existing open/save/import code.
pub struct FileSpec {
    pub title: &'static str,
    pub confirm: &'static str,
    pub mode: FileMode,
    pub filters: Vec<FileFilter>,
    pub start_dir: PathBuf,
    pub file_name: String,
    pub on_pick: Box<dyn FnOnce(&mut IncaApp, PathBuf)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Drives,
    Dir(PathBuf),
}

impl Default for Place {
    fn default() -> Self {
        Place::Drives
    }
}

impl Place {
    fn label(&self) -> String {
        match self {
            Place::Drives => "My Computer".into(),
            Place::Dir(p) => p.display().to_string(),
        }
    }
}

fn bookmark(ui: &mut egui::Ui, selected: bool, label: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        crate::icons::paint(ui, r, "cbFolder", Color32::WHITE);
        clicked = ui.selectable_label(selected, RichText::new(label).size(12.0)).clicked();
    });
    clicked
}

#[derive(Default)]
struct UiResult {
    accept: Option<PathBuf>,
    cancel: bool,
    set_project: bool,
}

pub struct FileDialog {
    open: bool,
    spec: Option<FileSpec>,
    place: Place,
    selected: Option<PathBuf>,
    file_name: String,
    filter: usize,
    path_text: String,
    back: Vec<Place>,
    fwd: Vec<Place>,
    browser: CbState,
    overwrite: Option<PathBuf>,
    error: Option<String>,
    /// Selected image and its egui preview (Maya's Open window preview).
    preview: Option<(PathBuf, egui::TextureHandle)>,
    /// Show the Maya Options/Referencing sections. Image-plane import turns this off.
    show_options: bool,
    /// Last folder the browser was in; reused by later Open/Save/Import requests.
    pub(crate) last_dir: Option<PathBuf>,
    /// Name, Size, Type and Date Modified widths. Dragged from the header separators.
    col_widths: [f32; 4],
    col_drag: Option<usize>,
    /// Header column the list is sorted by (0 Name, 1 Size, 2 Type, 3 Date Modified).
    sort_col: usize,
    sort_desc: bool,
    /// Horizontal scroll when the columns are wider than the file pane.
    scroll_x: f32,
    /// Width of the Options pane; the file list takes the rest.
    options_w: f32,
    split_drag: bool,
    #[cfg(test)]
    split_rect: Option<Rect>,
    #[cfg(test)]
    sep_rects: [Option<Rect>; 4],
    #[cfg(test)]
    head_rects: [Option<Rect>; 4],
}

impl Default for FileDialog {
    fn default() -> Self {
        FileDialog {
            open: false,
            spec: None,
            place: Place::Drives,
            selected: None,
            file_name: String::new(),
            filter: 0,
            path_text: "My Computer".into(),
            back: vec![],
            fwd: vec![],
            browser: CbState::default(),
            overwrite: None,
            error: None,
            preview: None,
            show_options: true,
            last_dir: None,
            col_widths: [160.0, 70.0, 100.0, 160.0],
            col_drag: None,
            sort_col: 0,
            sort_desc: false,
            scroll_x: 0.0,
            options_w: 300.0,
            split_drag: false,
            #[cfg(test)]
            split_rect: None,
            #[cfg(test)]
            sep_rects: [None; 4],
            #[cfg(test)]
            head_rects: [None; 4],
        }
    }
}

fn is_image_path(path: &std::path::Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "tga" | "bmp" | "tif" | "tiff" | "gif" | "webp")
}

/// Folders stay on top; each group follows the chosen column, ties broken by name.
fn sort_items(items: &mut [Item], col: usize, desc: bool) {
    let key = |a: &Item, b: &Item| {
        let primary = match col {
            1 => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
            2 => type_label(a).to_lowercase().cmp(&type_label(b).to_lowercase()),
            3 => a.modified.cmp(&b.modified),
            _ => std::cmp::Ordering::Equal,
        };
        primary.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    };
    items.sort_by(|a, b| {
        let af = matches!(a.target, Target::Folder(_));
        let bf = matches!(b.target, Target::Folder(_));
        bf.cmp(&af).then_with(|| if desc { key(b, a) } else { key(a, b) })
    });
}

impl FileDialog {
    pub fn is_open(&self) -> bool {
        self.open && self.spec.is_some()
    }

    #[cfg(test)]
    pub(crate) fn spec_filter_labels(&self) -> Vec<&'static str> {
        self.spec.as_ref().map(|s| s.filters.iter().map(|f| f.label).collect()).unwrap_or_default()
    }

    pub fn request(&mut self, spec: FileSpec) {
        self.request_with_options(spec, true);
    }

    /// Request a dialog; image-plane import hides the Maya Options pane.
    pub fn request_with_options(&mut self, spec: FileSpec, show_options: bool) {
        self.show_options = show_options;
        self.browser.idle();
        self.back.clear();
        self.fwd.clear();
        self.selected = None;
        self.preview = None;
        self.overwrite = None;
        self.error = None;
        self.filter = 0;
        self.file_name = spec.file_name.clone();
        let remembered = self.last_dir.clone().filter(|p| p.is_dir());
        let start = remembered.or_else(|| spec.start_dir.is_dir().then(|| spec.start_dir.clone()));
        if let Some(p) = &start {
            self.last_dir = Some(p.clone());
        }
        self.place = start.map(Place::Dir).unwrap_or(Place::Drives);
        self.path_text = self.place.label();
        self.scroll_x = 0.0;
        self.spec = Some(spec);
        self.open = true;
    }

    fn close(&mut self) {
        self.open = false;
        self.spec = None;
        self.overwrite = None;
        self.error = None;
        self.browser.idle();
    }

    fn set_place(&mut self, place: Place) {
        if let Place::Dir(p) = &place {
            self.last_dir = Some(p.clone());
        }
        self.place = place;
        self.selected = None;
        self.preview = None;
        self.file_name.clear();
        self.path_text = self.place.label();
        self.scroll_x = 0.0;
        self.error = None;
    }

    fn go(&mut self, place: Place) {
        if self.place != place {
            self.back.push(self.place.clone());
            self.fwd.clear();
            self.set_place(place);
        }
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.fwd.push(self.place.clone());
            self.set_place(p);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.fwd.pop() {
            self.back.push(self.place.clone());
            self.set_place(p);
        }
    }

    fn go_up(&mut self) {
        if let Place::Dir(p) = &self.place {
            if let Some(parent) = p.parent() {
                self.go(Place::Dir(parent.to_path_buf()));
            }
        }
    }

    fn mode(&self) -> FileMode {
        self.spec.as_ref().map(|s| s.mode).unwrap_or(FileMode::Open)
    }

    fn filter_exts(&self) -> Vec<&'static str> {
        self.spec.as_ref().and_then(|s| s.filters.get(self.filter)).map(|f| f.exts.to_vec()).unwrap_or_default()
    }

    fn items(&mut self, ctx: &egui::Context) -> Vec<Item> {
        let mode = self.mode();
        let exts = self.filter_exts();
        let mut out: Vec<Item> = match &self.place {
            Place::Drives => drives()
                .into_iter()
                .map(|d| Item { name: d.display().to_string(), target: Target::Folder(Loc::Dir(d)), size: None, modified: None, created: None })
                .collect(),
            Place::Dir(dir) => {
                let dir = dir.clone();
                self.browser.poll_dirs(ctx);
                let items = self.browser.list_dir(&dir);
                items
                    .iter()
                    .filter(|i| match &i.target {
                        Target::Folder(_) => true,
                        Target::File(p) => {
                            mode != FileMode::Folder
                                && (exts.is_empty() || p.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| x.eq_ignore_ascii_case(e))))
                        }
                        _ => false,
                    })
                    .cloned()
                    .collect()
            }
        };
        sort_items(&mut out, self.sort_col, self.sort_desc);
        out
    }

    fn is_pending(&self) -> bool {
        match &self.place {
            Place::Dir(d) => self.browser.dir_pending(d),
            Place::Drives => false,
        }
    }

    fn resize_column(&mut self, i: usize, delta: f32) {
        const MIN: [f32; 4] = [80.0, 50.0, 60.0, 80.0];
        self.col_widths[i] = (self.col_widths[i] + delta).max(MIN[i]);
    }

    fn confirm_path(&self) -> Option<PathBuf> {
        match self.mode() {
            FileMode::Folder => match &self.place {
                Place::Dir(d) => Some(d.clone()),
                Place::Drives => None,
            },
            _ => {
                if self.file_name.trim().is_empty() {
                    return None;
                }
                match &self.place {
                    Place::Dir(d) => Some(d.join(self.file_name.trim())),
                    Place::Drives => {
                        let p = PathBuf::from(self.file_name.trim());
                        p.is_dir().then_some(p)
                    }
                }
            }
        }
    }

    fn accept(&mut self, app: &mut IncaApp, path: PathBuf) {
        let mode = self.mode();
        if mode == FileMode::Folder {
            self.last_dir = Some(path.clone());
            self.finish(app, path);
            return;
        }
        if path.is_dir() {
            self.go(Place::Dir(path));
            return;
        }
        if let Some(parent) = path.parent() {
            self.last_dir = Some(parent.to_path_buf());
        }
        if mode == FileMode::Save {
            let mut path = path;
            if path.extension().is_none() {
                if let Some(ext) = self.spec.as_ref().and_then(|s| s.filters.get(self.filter)).and_then(|f| f.exts.first()) {
                    path.set_extension(ext);
                }
            }
            if path.exists() {
                self.overwrite = Some(path);
                return;
            }
            self.finish(app, path);
        } else {
            self.finish(app, path);
        }
    }

    fn finish(&mut self, app: &mut IncaApp, path: PathBuf) {
        self.open = false;
        self.browser.idle();
        self.overwrite = None;
        if let Some(spec) = self.spec.take() {
            (spec.on_pick)(app, path);
        }
    }

    fn path_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.back.is_empty(), egui::Button::new("◀").small()).on_hover_text("Back").clicked() {
                self.go_back();
            }
            if ui.add_enabled(!self.fwd.is_empty(), egui::Button::new("▶").small()).on_hover_text("Forward").clicked() {
                self.go_forward();
            }
            if ui.add_enabled(matches!(self.place, Place::Dir(_)), egui::Button::new("▲").small()).on_hover_text("Up one level").clicked() {
                self.go_up();
            }
            if ui.add(egui::Button::new("⟳").small()).on_hover_text("Refresh").clicked() {
                self.browser.refresh();
            }
            ui.label(RichText::new("Look in:").color(theme::TEXT_DIM));
            let (icon, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            crate::icons::paint(ui, icon, "cbFolder", Color32::WHITE);
            let w = (ui.available_width() - 6.0).max(80.0);
            let resp = ui.add(egui::TextEdit::singleline(&mut self.path_text).desired_width(w));
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && (resp.has_focus() || resp.lost_focus()) {
                let t = self.path_text.trim().to_string();
                if t.eq_ignore_ascii_case("My Computer") {
                    self.go(Place::Drives);
                } else {
                    let p = PathBuf::from(&t);
                    if p.is_dir() {
                        self.go(Place::Dir(p));
                    } else {
                        self.error = Some(format!("Not a folder: {t}"));
                    }
                }
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(Color32::from_rgb(240, 110, 110)));
        }
    }

    fn bookmarks(&mut self, ui: &mut egui::Ui, project: &ProjectInfo, result: &mut UiResult) {
        ui.label(RichText::new("Folder Bookmarks:").color(theme::TEXT_DIM));
        let home = home_dir();
        for (name, place) in [
            ("My Computer", Place::Drives),
            ("Desktop", Place::Dir(home.join("Desktop"))),
            ("Documents", Place::Dir(home.join("Documents"))),
            ("Home", Place::Dir(home)),
        ] {
            if bookmark(ui, self.place == place, name) {
                self.go(place);
            }
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Current Project:").color(theme::TEXT_DIM));
        egui::ComboBox::from_id_salt("fd_project").selected_text(&project.name).show_ui(ui, |ui| {
            ui.label(&project.name);
        });
        for (name, path) in &project.folders {
            if bookmark(ui, self.place == Place::Dir(path.clone()), name) {
                self.go(Place::Dir(path.clone()));
            }
        }
        ui.add_space(6.0);
        if ui.button("Set Project...").clicked() {
            result.set_project = true;
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, result: &mut UiResult) {
        let items = self.items(ctx);
        let pending = self.is_pending();
        let mode = self.mode();
        let pane_w = ui.available_width();
        let total_w: f32 = self.col_widths.iter().sum();
        let max_scroll = (total_w - pane_w + 2.0).max(0.0);
        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll);
        let cols = self.col_widths;
        let scroll_x = self.scroll_x;
        let font = FontId::proportional(11.0);
        let sep = Color32::from_gray(0x55);

        let (header, _) = ui.allocate_exact_size(vec2(pane_w, 20.0), Sense::hover());
        let hp = ui.painter_at(header);
        for (i, label) in ["Name", "Size", "Type", "Date Modified"].iter().enumerate() {
            let x = header.min.x - scroll_x + cols[..i].iter().sum::<f32>();
            let clip = Rect::from_min_max(
                pos2(x.max(header.min.x), header.min.y),
                pos2((x + cols[i]).min(header.max.x), header.max.y),
            );
            if clip.width() <= 2.0 {
                continue;
            }
            #[cfg(test)]
            {
                self.head_rects[i] = Some(clip);
            }
            let resp = ui.interact(clip, egui::Id::new(("fd_col_sort", i)), Sense::click());
            if resp.clicked() {
                if self.sort_col == i {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort_col = i;
                    self.sort_desc = false;
                }
            }
            let active = self.sort_col == i;
            let color = if active || resp.hovered() { theme::TEXT } else { theme::TEXT_DIM };
            let tx = x + if i == 0 { 4.0 } else { 8.0 };
            let cp = hp.with_clip_rect(clip);
            let galley = cp.layout_no_wrap((*label).to_string(), font.clone(), color);
            let text_w = galley.size().x;
            cp.galley(pos2(tx, header.center().y - galley.size().y * 0.5), galley, color);
            if active {
                let cx = tx + text_w + 8.0;
                let cy = header.center().y;
                let r = 3.0;
                let pts = if self.sort_desc {
                    vec![pos2(cx - r, cy - r * 0.8), pos2(cx + r, cy - r * 0.8), pos2(cx, cy + r * 0.8)]
                } else {
                    vec![pos2(cx - r, cy + r * 0.8), pos2(cx + r, cy + r * 0.8), pos2(cx, cy - r * 0.8)]
                };
                cp.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
            }
        }
        for i in 0..4 {
            let x = header.min.x - scroll_x + cols[..=i].iter().sum::<f32>();
            let r = Rect::from_min_max(pos2(x - 4.0, header.min.y), pos2(x + 4.0, header.max.y));
            #[cfg(test)]
            {
                self.sep_rects[i] = Some(r);
            }
            // Keep the active drag alive when the handle is dragged past the pane edge, without
            // letting a hidden handle steal clicks from the Options pane.
            let hit = if r.intersects(header) {
                r.intersect(header)
            } else if self.col_drag == Some(i) {
                Rect::from_min_max(pos2(header.max.x - 1.0, header.min.y), pos2(header.max.x, header.max.y))
            } else {
                Rect::from_min_max(pos2(-1.0, -1.0), pos2(-1.0, -1.0))
            };
            let resp = ui.interact(hit, egui::Id::new(("fd_col_sep", i)), Sense::drag());
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if resp.drag_started() {
                self.col_drag = Some(i);
            }
            if resp.dragged() && self.col_drag == Some(i) {
                self.resize_column(i, resp.drag_delta().x);
            }
            if resp.drag_stopped() {
                self.col_drag = None;
            }
            if x >= header.min.x && x <= header.max.x {
                ui.painter().line_segment([pos2(x, header.min.y + 2.0), pos2(x, header.max.y - 2.0)], egui::Stroke::new(1.0, sep));
            }
        }

        // Always reserve the horizontal scrollbar strip so the window does not move when the
        // columns grow past the pane.
        let bar_h = 14.0;
        let h = (ui.available_height() - 2.0 - bar_h).max(80.0);
        egui::ScrollArea::vertical().id_salt("fd_files").auto_shrink([false, false]).max_height(h).show(ui, |ui| {
            if items.is_empty() {
                ui.add_space(12.0);
                let msg = if pending { "Loading..." } else if mode == FileMode::Folder { "No folders." } else { "No files of this type." };
                ui.label(RichText::new(msg).color(theme::TEXT_DIM));
                return;
            }
            for item in &items {
                let path = match &item.target {
                    Target::Folder(Loc::Dir(p)) | Target::File(p) => p.clone(),
                    _ => continue,
                };
                let key = format!("{}|{}", item.name, path.display());
                ui.push_id(key, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
                    let selected = self.selected.as_ref() == Some(&path);
                    if selected {
                        ui.painter().rect_filled(rect, 0.0, theme::HI);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(0x4d));
                    }
                    let p = ui.painter_at(rect);
                    let color = if selected { Color32::WHITE } else { theme::TEXT };
                    let icon = Rect::from_min_size(pos2(rect.min.x - scroll_x + 4.0, rect.min.y + 2.0), vec2(16.0, 16.0));
                    if let Some(t) = crate::icons::texture(ui.ctx(), icon_for(item), 16.0) {
                        p.image(t, icon, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }

                    let size = item.size.map(fmt_size).unwrap_or_default();
                    let ty = type_label(item);
                    let date = fmt_time(item.modified);
                    for (i, text) in [item.name.as_str(), size.as_str(), ty.as_str(), date.as_str()].iter().enumerate() {
                        let x0 = rect.min.x - scroll_x + cols[..i].iter().sum::<f32>();
                        let x1 = x0 + cols[i];
                        let clip = Rect::from_min_max(
                            pos2(x0.max(rect.min.x), rect.min.y),
                            pos2(x1.min(rect.max.x), rect.max.y),
                        );
                        if clip.width() <= 1.0 {
                            continue;
                        }
                        let tx = x0 + if i == 0 { 24.0 } else { 8.0 };
                        p.with_clip_rect(clip).text(pos2(tx, rect.center().y), Align2::LEFT_CENTER, *text, font.clone(), if i == 0 { color } else { theme::TEXT_DIM });
                    }

                    if resp.clicked() {
                        self.selected = Some(path.clone());
                        self.file_name = item.name.clone();
                        self.error = None;
                    }
                    if resp.double_clicked() {
                        if matches!(item.target, Target::Folder(_)) {
                            self.go(Place::Dir(path.clone()));
                        } else {
                            match mode {
                                FileMode::Open => result.accept = Some(path.clone()),
                                FileMode::Save => self.file_name = item.name.clone(),
                                FileMode::Folder => {}
                            }
                        }
                    }
                    resp.on_hover_text(&item.name);
                });
            }
        });
        let out = egui::ScrollArea::horizontal()
            .id_salt("fd_hscroll")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .auto_shrink([false, false])
            .max_height(bar_h)
            .show(ui, |ui| {
                ui.allocate_exact_size(vec2(total_w.max(pane_w), 1.0), Sense::hover());
            });
        self.scroll_x = out.state.offset.x.clamp(0.0, max_scroll);
    }

    /// Maya Open-window image preview for the selected file.
    fn preview_image(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(path) = self.selected.clone() else {
            self.preview = None;
            if !self.show_options {
                ui.label(RichText::new("Preview").strong());
                ui.label(RichText::new("No image selected").color(theme::TEXT_DIM));
            }
            return false;
        };
        let movie = inca_core::movie::is_movie_path(&path);
        if !movie && !is_image_path(&path) {
            self.preview = None;
            if !self.show_options {
                ui.label(RichText::new("Preview").strong());
                ui.label(RichText::new("No image selected").color(theme::TEXT_DIM));
            }
            return false;
        }
        if !self.preview.as_ref().is_some_and(|(p, _)| p == &path) {
            let (w, h, rgba) = if movie {
                match inca_core::movie::decode_frame(&path.display().to_string(), 1) {
                    Ok(f) => (f.width as usize, f.height as usize, f.pixels),
                    Err(e) => {
                        self.preview = None;
                        ui.label(RichText::new("Preview").strong());
                        ui.label(RichText::new(format!("Cannot preview this movie: {e}")).color(theme::TEXT_DIM));
                        return false;
                    }
                }
            } else {
                let Ok(img) = image::open(&path) else {
                    self.preview = None;
                    ui.label(RichText::new("Preview").strong());
                    ui.label(RichText::new("Cannot preview this image.").color(theme::TEXT_DIM));
                    return false;
                };
                let img = img.to_rgba8();
                let (w, h) = img.dimensions();
                (w as usize, h as usize, img.into_raw())
            };
            let color = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            let tex = ui.ctx().load_texture(format!("fd-preview:{}", path.display()), color, egui::TextureOptions::LINEAR);
            self.preview = Some((path, tex));
        }
        let Some((_, tex)) = &self.preview else { return false };
        let size = tex.size_vec2();
        let max = vec2(ui.available_width().min(260.0), 200.0);
        let scale = (max.x / size.x.max(1.0)).min(max.y / size.y.max(1.0)).min(1.0);
        ui.label(RichText::new("Preview").strong());
        ui.image((tex.id(), size * scale));
        true
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        if self.preview_image(ui) {
            ui.separator();
        }
        ui.label(RichText::new("Options...").strong());
        egui::CollapsingHeader::new("General Options").default_open(true).show(ui, |ui| {
            let mut execute = true;
            ui.add_enabled(false, egui::Checkbox::new(&mut execute, "Execute script nodes")).on_disabled_hover_text("Not supported in Inca yet");
        });
        egui::CollapsingHeader::new("Referencing").default_open(true).show(ui, |ui| {
            ui.add_enabled_ui(false, |ui| {
                let mut reserve = false;
                let mut selective = false;
                ui.checkbox(&mut reserve, "Reserve unloaded namespaces");
                ui.checkbox(&mut selective, "Selective preload");
                ui.label("Load saved reference state");
                egui::ComboBox::from_id_salt("fd_ref").selected_text("Load saved reference state").show_ui(ui, |ui| {
                    ui.label("Load saved reference state");
                });
            });
        });
        egui::CollapsingHeader::new("File Type Specific Options").show(ui, |ui| {
            ui.label(RichText::new("No options for this file type.").color(theme::TEXT_DIM));
        });
        ui.add_space(8.0);
        ui.label(RichText::new("Maya options are shown for layout parity; Inca does not use them yet.").size(10.0).color(theme::TEXT_DIM));
    }

    fn bottom(&mut self, ui: &mut egui::Ui, result: &mut UiResult, folder: bool) {
        let mode = self.mode();
        let confirm = self.spec.as_ref().map(|s| s.confirm).unwrap_or("Open");
        if !folder {
            ui.horizontal(|ui| {
                ui.label("File name:");
                let w = (ui.available_width() - 4.0).max(120.0);
                ui.add(egui::TextEdit::singleline(&mut self.file_name).desired_width(w));
            });
        }
        ui.horizontal(|ui| {
            if !folder {
                ui.label("Files of type:");
                let labels: Vec<&'static str> = self.spec.as_ref().map(|s| s.filters.iter().map(|f| f.label).collect()).unwrap_or_default();
                let label = labels.get(self.filter).copied().unwrap_or("All Files");
                egui::ComboBox::from_id_salt("fd_filter").selected_text(label).show_ui(ui, |ui| {
                    for (i, l) in labels.iter().enumerate() {
                        if ui.selectable_label(self.filter == i, *l).clicked() {
                            self.filter = i;
                        }
                    }
                });
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    result.cancel = true;
                }
                let path = self.confirm_path();
                let enabled = match mode {
                    FileMode::Folder => matches!(self.place, Place::Dir(_)),
                    FileMode::Open => path.as_ref().is_some_and(|p| p.exists()),
                    FileMode::Save => path.as_ref().is_some_and(|p| !p.is_dir()),
                };
                if ui.add_enabled(enabled, egui::Button::new(confirm)).clicked() {
                    result.accept = path;
                }
            });
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            result.cancel = true;
        }
        if !folder && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let path = self.confirm_path();
            let enabled = match mode {
                FileMode::Open => path.as_ref().is_some_and(|p| p.exists()),
                FileMode::Save => path.as_ref().is_some_and(|p| !p.is_dir()),
                FileMode::Folder => false,
            };
            if enabled {
                result.accept = path;
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, project: &ProjectInfo) -> UiResult {
        let mut result = UiResult::default();
        self.path_bar(ui);
        ui.separator();
        let body_h = (ui.available_height() - 84.0).max(220.0);
        let total_w = ui.available_width();
        let folder = self.mode() == FileMode::Folder;
        let left_w = 180.0;
        let show_right = !folder;
        let split_w = if show_right { 8.0 } else { 0.0 };
        let min_center = 300.0;
        let min_options = 220.0;
        let max_options = (total_w - left_w - min_center - split_w - 22.0).max(min_options);
        let right_w = if show_right { self.options_w.clamp(min_options, max_options) } else { 0.0 };
        if self.show_options {
            self.options_w = right_w;
        }
        let center_w = (total_w - left_w - right_w - split_w - 22.0).max(min_center);
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(left_w, body_h), Layout::top_down(egui::Align::LEFT), |ui| self.bookmarks(ui, project, &mut result));
            ui.separator();
            ui.allocate_ui_with_layout(vec2(center_w, body_h), Layout::top_down(egui::Align::LEFT), |ui| self.file_list(ui, ctx, &mut result));
            if show_right {
                let (r, _) = ui.allocate_exact_size(vec2(split_w, body_h), Sense::hover());
                if self.show_options {
                    #[cfg(test)]
                    {
                        self.split_rect = Some(r);
                    }
                    let resp = ui.interact(r, egui::Id::new("fd_split"), Sense::drag());
                    if resp.hovered() || resp.dragged() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    if resp.drag_started() {
                        self.split_drag = true;
                    }
                    if resp.dragged() && self.split_drag {
                        self.options_w = (self.options_w - resp.drag_delta().x).clamp(min_options, max_options);
                    }
                    if resp.drag_stopped() {
                        self.split_drag = false;
                    }
                }
                let x = r.center().x;
                ui.painter().line_segment([pos2(x, r.min.y + 2.0), pos2(x, r.max.y - 2.0)], egui::Stroke::new(1.0, Color32::from_gray(0x55)));
                ui.allocate_ui_with_layout(vec2(right_w, body_h), Layout::top_down(egui::Align::LEFT), |ui| {
                    if self.show_options {
                        self.options(ui);
                    } else {
                        self.preview_image(ui);
                    }
                });
            }
        });
        ui.separator();
        self.bottom(ui, &mut result, folder);
        result
    }
}

struct ProjectInfo {
    name: String,
    folders: Vec<(String, PathBuf)>,
}

impl ProjectInfo {
    fn new(app: &IncaApp) -> Self {
        let root = crate::project::default_dir(app, "");
        let name = app
            .s
            .project
            .as_ref()
            .and_then(|p| Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "default".into());
        let mut folders = vec![("Workspace Root".to_string(), root.clone())];
        for d in ["scenes", "images", "sourceimages", "clips", "data"] {
            folders.push((d.to_string(), root.join(d)));
        }
        ProjectInfo { name, folders }
    }
}

fn perform_overwrite(app: &mut IncaApp, dialog: &mut FileDialog, path: PathBuf, replace: bool) {
    dialog.overwrite = None;
    if replace {
        dialog.finish(app, path);
    }
}

pub fn window(app: &mut IncaApp, ctx: &egui::Context) {
    if !app.windows_state.file_dialog.is_open() {
        return;
    }
    let project = ProjectInfo::new(app);
    let mut d = std::mem::take(&mut app.windows_state.file_dialog);
    let title = d.spec.as_ref().map(|s| s.title.to_string()).unwrap_or_else(|| "Open".into());
    let mut open = d.open;
    let mut result = UiResult::default();
    egui::Window::new(title)
        .id(egui::Id::new("file_dialog"))
        .open(&mut open)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([1000.0, 640.0])
        .min_size([780.0, 520.0])
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            result = d.ui(ui, ctx, &project);
        });
    d.open = open;
    if !open || result.cancel {
        d.close();
    } else if result.set_project {
        d.close();
        app.windows_state.file_dialog = d;
        app.action("setProject");
        return;
    } else if let Some(p) = result.accept {
        d.accept(app, p);
    }
    if let Some(p) = d.overwrite.clone() {
        let mut replace = false;
        let mut cancel = false;
        egui::Modal::new(egui::Id::new("fd_overwrite")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(RichText::new("File already exists").strong());
            ui.label(format!("Replace \"{}\"?", p.display()));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Replace").clicked() {
                    replace = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if replace {
            perform_overwrite(app, &mut d, p, true);
        } else if cancel {
            d.overwrite = None;
        }
    }
    if app.windows_state.file_dialog.spec.is_none() {
        app.windows_state.file_dialog = d;
    }
}

fn project_start(app: &IncaApp, sub: &str) -> PathBuf {
    let dir = crate::project::default_dir(app, sub);
    if dir.is_dir() {
        return dir;
    }
    let root = crate::project::default_dir(app, "");
    if root.is_dir() {
        return root;
    }
    home_dir()
}

fn scene_filters() -> Vec<FileFilter> {
    vec![
        FileFilter { label: "All Scenes", exts: &["inca", "ma", "mb", "fbx"] },
        FileFilter { label: "Inca Scenes", exts: &["inca"] },
        FileFilter { label: "Maya Scenes", exts: &["ma", "mb"] },
        FileFilter { label: "FBX", exts: &["fbx"] },
        FileFilter { label: "All Files", exts: &[] },
    ]
}

pub fn request_open_scene(app: &mut IncaApp) {
    let spec = FileSpec {
        title: "Open",
        confirm: "Open",
        mode: FileMode::Open,
        filters: scene_filters(),
        start_dir: project_start(app, "scenes"),
        file_name: String::new(),
        on_pick: Box::new(crate::actions::open_scene_with_confirm),
    };
    app.windows_state.file_dialog.request(spec);
}

pub fn request_save_scene(app: &mut IncaApp) {
    let (start_dir, file_name) = match &app.s.file {
        Some(f) => {
            let p = Path::new(f);
            (
                p.parent().map(PathBuf::from).unwrap_or_else(|| project_start(app, "scenes")),
                p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "untitled.inca".into()),
            )
        }
        None => (project_start(app, "scenes"), "untitled.inca".into()),
    };
    let spec = FileSpec {
        title: "Save Scene As",
        confirm: "Save",
        mode: FileMode::Save,
        filters: vec![FileFilter { label: "Inca Scene", exts: &["inca"] }],
        start_dir,
        file_name,
        on_pick: Box::new(|app, p| crate::project::save_to(app, &p)),
    };
    app.windows_state.file_dialog.request(spec);
}

pub fn request_set_project(app: &mut IncaApp) {
    let start_dir = app
        .s
        .project
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| project_start(app, ""));
    let spec = FileSpec {
        title: "Set Project",
        confirm: "Set Project",
        mode: FileMode::Folder,
        filters: vec![],
        start_dir,
        file_name: String::new(),
        on_pick: Box::new(|app, p| crate::project::set_project(app, &p.display().to_string(), false)),
    };
    app.windows_state.file_dialog.request(spec);
}

pub fn request_import(app: &mut IncaApp) {
    let spec = FileSpec {
        title: "Import",
        confirm: "Import",
        mode: FileMode::Open,
        filters: vec![FileFilter { label: "Scenes, models and layers", exts: inca_core::io::IMPORT_EXTS }],
        start_dir: project_start(app, ""),
        file_name: String::new(),
        on_pick: Box::new(|app, p| {
            let _ = app.run_mel("import", &format!("file -i \"{}\";", p.display().to_string().replace('\\', "/")));
        }),
    };
    app.windows_state.file_dialog.request(spec);
}

pub fn request_export(app: &mut IncaApp, selection: bool) {
    let spec = FileSpec {
        title: "Export",
        confirm: "Export",
        mode: FileMode::Save,
        filters: vec![FileFilter { label: "Export", exts: inca_core::io::EXPORT_EXTS }],
        start_dir: project_start(app, ""),
        file_name: "export.obj".into(),
        on_pick: Box::new(move |app, p| {
            let flag = if selection { "-es" } else { "-ea" };
            let _ = app.exec_mel(&format!("file {flag} \"{}\";", p.display().to_string().replace('\\', "/")), true);
        }),
    };
    app.windows_state.file_dialog.request(spec);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn save_dialog_adds_extension_and_calls_back() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let mut app = IncaApp::new(&cc);
        let dir = std::env::temp_dir().join(format!("inca_fd_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let picked = Arc::new(Mutex::new(None));
        let picked2 = picked.clone();
        let mut d = FileDialog::default();
        d.request(FileSpec {
            title: "Save",
            confirm: "Save",
            mode: FileMode::Save,
            filters: vec![FileFilter { label: "Inca", exts: &["inca"] }],
            start_dir: dir.clone(),
            file_name: "test".into(),
            on_pick: Box::new(move |_app, p| {
                *picked2.lock().unwrap() = Some(p);
            }),
        });
        d.file_name = "test".into();
        d.accept(&mut app, dir.join("test"));
        assert_eq!(picked.lock().unwrap().clone(), Some(dir.join("test.inca")));
        assert!(!d.is_open());
        assert_eq!(d.last_dir, Some(dir.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn frame(ctx: &egui::Context, d: &mut FileDialog, project: &ProjectInfo, events: Vec<egui::Event>, t: f64) {
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0)));
        raw.time = Some(t);
        raw.events = events;
        let mut out = ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            d.ui(ui, &ctx, project);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn splitter_and_column_handles_drag() {
        let ctx = egui::Context::default();
        let project = ProjectInfo { name: "default".into(), folders: vec![] };
        let dir = std::env::temp_dir();
        let mut d = FileDialog::default();
        d.request(FileSpec {
            title: "Open",
            confirm: "Open",
            mode: FileMode::Open,
            filters: vec![FileFilter { label: "All Files", exts: &[] }],
            start_dir: dir,
            file_name: String::new(),
            on_pick: Box::new(|_, _| {}),
        });
        frame(&ctx, &mut d, &project, vec![], 0.0);
        let split = d.split_rect.expect("splitter rect");
        let start = split.center();
        frame(&ctx, &mut d, &project, vec![egui::Event::PointerMoved(start)], 0.1);
        let press = |p: egui::Pos2, down: bool| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() };
        frame(&ctx, &mut d, &project, vec![press(start, true)], 0.2);
        for k in 1..=10 {
            frame(&ctx, &mut d, &project, vec![egui::Event::PointerMoved(start + vec2(-6.0 * k as f32, 0.0))], 0.2 + 0.02 * k as f64);
        }
        let split_after = d.options_w;
        assert!(split_after > 340.0, "options width did not grow: {split_after}");
        frame(&ctx, &mut d, &project, vec![press(start + vec2(-60.0, 0.0), false)], 0.45);

        frame(&ctx, &mut d, &project, vec![], 0.5);
        let sep = d.sep_rects[0].expect("column separator");
        let before = d.col_widths[0];
        let p = sep.center();
        frame(&ctx, &mut d, &project, vec![egui::Event::PointerMoved(p)], 0.6);
        frame(&ctx, &mut d, &project, vec![press(p, true)], 0.7);
        for k in 1..=10 {
            frame(&ctx, &mut d, &project, vec![egui::Event::PointerMoved(p + vec2(4.0 * k as f32, 0.0))], 0.7 + 0.02 * k as f64);
        }
        assert!(d.col_widths[0] > before + 20.0, "name column did not grow: before={before} after={}", d.col_widths[0]);
        frame(&ctx, &mut d, &project, vec![press(p + vec2(40.0, 0.0), false)], 0.95);
    }

    #[test]
    fn file_list_sorts_by_each_column() {
        use std::time::{Duration, SystemTime};
        let dir = |n: &str| Item { name: n.into(), target: Target::Folder(Loc::Dir(n.into())), size: None, modified: None, created: None };
        let file = |n: &str, size: u64, secs: u64| Item {
            name: n.into(),
            target: Target::File(PathBuf::from(n)),
            size: Some(size),
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
            created: None,
        };
        let names = |v: &[Item]| v.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        let mut v = vec![file("b.png", 300, 10), dir("zdir"), file("a.jpg", 100, 30), dir("adir"), file("c.obj", 200, 20)];
        sort_items(&mut v, 0, false);
        assert_eq!(names(&v), ["adir", "zdir", "a.jpg", "b.png", "c.obj"]);
        sort_items(&mut v, 0, true);
        assert_eq!(names(&v), ["zdir", "adir", "c.obj", "b.png", "a.jpg"]);
        sort_items(&mut v, 1, false);
        assert_eq!(names(&v), ["adir", "zdir", "a.jpg", "c.obj", "b.png"]);
        sort_items(&mut v, 1, true);
        assert_eq!(names(&v), ["zdir", "adir", "b.png", "c.obj", "a.jpg"]);
        sort_items(&mut v, 2, false);
        assert_eq!(names(&v), ["adir", "zdir", "a.jpg", "c.obj", "b.png"]);
        sort_items(&mut v, 3, false);
        assert_eq!(names(&v), ["adir", "zdir", "b.png", "c.obj", "a.jpg"]);
        sort_items(&mut v, 3, true);
        assert_eq!(names(&v), ["zdir", "adir", "a.jpg", "c.obj", "b.png"]);
    }

    fn click_at(ctx: &egui::Context, d: &mut FileDialog, project: &ProjectInfo, p: egui::Pos2, t: f64) {
        frame(ctx, d, project, vec![egui::Event::PointerMoved(p)], t);
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(ctx, d, project, vec![button(true)], t + 0.05);
        frame(ctx, d, project, vec![button(false)], t + 0.10);
    }

    #[test]
    fn header_click_changes_sort_column_and_direction() {
        let ctx = egui::Context::default();
        let project = ProjectInfo { name: "default".into(), folders: vec![] };
        let mut d = FileDialog::default();
        d.request(FileSpec {
            title: "Open",
            confirm: "Open",
            mode: FileMode::Open,
            filters: vec![FileFilter { label: "All Files", exts: &[] }],
            start_dir: std::env::temp_dir(),
            file_name: String::new(),
            on_pick: Box::new(|_, _| {}),
        });
        frame(&ctx, &mut d, &project, vec![], 0.0);
        assert_eq!((d.sort_col, d.sort_desc), (0, false));
        let name = d.head_rects[0].expect("name header").center();
        click_at(&ctx, &mut d, &project, name, 0.1);
        assert_eq!((d.sort_col, d.sort_desc), (0, true));
        let date = d.head_rects[3].expect("date header").center();
        click_at(&ctx, &mut d, &project, date, 0.3);
        assert_eq!((d.sort_col, d.sort_desc), (3, false));
        click_at(&ctx, &mut d, &project, date, 0.5);
        assert_eq!((d.sort_col, d.sort_desc), (3, true));
    }

    #[test]
    fn request_remembers_the_last_folder() {
        let dir = std::env::temp_dir().join(format!("inca_fd_last_{}", std::process::id()));
        let other = std::env::temp_dir().join(format!("inca_fd_other_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let mut d = FileDialog::default();
        d.last_dir = Some(dir.clone());
        d.request(FileSpec {
            title: "Open",
            confirm: "Open",
            mode: FileMode::Open,
            filters: vec![],
            start_dir: other.clone(),
            file_name: String::new(),
            on_pick: Box::new(|_, _| {}),
        });
        assert_eq!(d.place, Place::Dir(dir.clone()));
        assert_eq!(d.last_dir, Some(dir.clone()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn selected_image_shows_a_preview() {
        let ctx = egui::Context::default();
        let project = ProjectInfo { name: "default".into(), folders: vec![] };
        let dir = std::env::temp_dir().join(format!("inca_fd_preview_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preview.png");
        image::RgbaImage::from_pixel(8, 4, image::Rgba([220, 40, 40, 255])).save(&path).unwrap();
        let mut d = FileDialog::default();
        d.request(FileSpec {
            title: "Import Image Plane",
            confirm: "Import",
            mode: FileMode::Open,
            filters: vec![FileFilter { label: "Images", exts: &["png"] }],
            start_dir: dir.clone(),
            file_name: String::new(),
            on_pick: Box::new(|_, _| {}),
        });
        d.selected = Some(path.clone());
        frame(&ctx, &mut d, &project, vec![], 0.0);
        assert!(d.preview.as_ref().is_some_and(|(p, _)| p == &path), "selected image was not previewed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
