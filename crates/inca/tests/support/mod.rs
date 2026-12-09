//! Phase 3: `IncaHarness`, a thin wrapper over `egui_kittest::Harness<IncaApp>`. Only what the Phase 2 tests repeated.
#![allow(dead_code)] // every test file declares `mod support;` but none uses every helper
use egui::{Key, Modifiers, Pos2, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
use inca::app::{AppPaths, IncaApp};
use inca_core::scene::MsgKind;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

/// Removes the temp dir on drop, so a panicking test cleans up too.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct IncaHarness {
    h: egui_kittest::Harness<'static, IncaApp>, // declared before `_dir`: the app drops first
    _dir: TempDir,
}

impl IncaHarness {
    /// Temp dir unique per harness (pid + counter), 1280x800, no `.wgpu()` (the viewport is a grey placeholder; picking is CPU-side). One frame stepped. The outliner stays closed.
    pub fn new() -> Self {
        let dir = TempDir(std::env::temp_dir().join(format!("inca-test-{}-{}", std::process::id(), NEXT_DIR.fetch_add(1, Ordering::Relaxed))));
        let paths = AppPaths::temp(&dir.0);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_eframe(|cc| IncaApp::with_paths(cc, paths));
        h.step();
        IncaHarness { h, _dir: dir }
    }

    /// `new()` plus a setup script (no echo checks).
    pub fn with_mel(src: &str) -> Self {
        let mut h = Self::new();
        h.run_mel(src).unwrap_or_else(|e| panic!("setup MEL failed: {e}\n{src}"));
        h.step(1);
        h
    }

    pub fn app(&self) -> &IncaApp {
        self.h.state()
    }

    pub fn app_mut(&mut self) -> &mut IncaApp {
        self.h.state_mut()
    }

    pub fn step(&mut self, frames: usize) {
        for _ in 0..frames {
            self.h.step();
        }
    }

    pub fn run_mel(&mut self, src: &str) -> Result<(), String> {
        self.h.state_mut().exec_mel(src, false).map(|_| ())
    }

    /// Clicks `top` (exact label), then each `>`-separated part of `item` (label contains: labels carry hotkey text). 2 frames after every click.
    pub fn menu(&mut self, top: &str, item: &str) {
        self.click_label(top);
        for part in item.split('>') {
            self.find(part, false).click();
            self.step(2);
        }
    }

    /// Exact label match (the first node if the label repeats, like "Edit"), then 2 frames.
    pub fn click_label(&mut self, label: &str) {
        self.find(label, true).click();
        self.step(2);
    }

    pub fn hotkey(&mut self, key: Key, mods: Modifiers) {
        self.h.key_press_modifiers(mods, key);
        self.step(2);
    }

    /// Hover, press and release at `pos`, then 2 frames.
    pub fn click_at(&mut self, pos: Pos2) {
        self.h.hover_at(pos);
        self.h.drag_at(pos);
        self.h.drop_at(pos);
        self.step(2);
    }

    pub fn viewport_rect(&self) -> Rect {
        self.app().vps.first().expect("IncaApp has no viewport").rect
    }

    pub fn last_echo(&self) -> Option<String> {
        self.app().script_log.iter().rev().find(|(k, _)| *k == MsgKind::Echo).map(|(_, l)| l.clone())
    }

    pub fn undo(&mut self) {
        self.hotkey(Key::Z, Modifiers::COMMAND);
    }

    /// Ctrl+Y (see `actions::hotkey`).
    pub fn redo(&mut self) {
        self.hotkey(Key::Y, Modifiers::COMMAND);
    }

    pub fn undo_depth(&self) -> usize {
        self.app().s.undo_stack.len()
    }

    pub fn scene_hash(&self) -> u64 {
        self.app().s.scene_hash()
    }

    pub fn selection(&self) -> Vec<String> {
        let s = &self.app().s;
        s.sel.iter().map(|i| s.name_of(i)).collect()
    }

    /// Menu bar buttons and other widgets with an AccessKit label.
    pub fn has_label(&self, label: &str) -> bool {
        self.h.query_all_by_label(label).next().is_some()
    }

    pub fn count_label(&self, label: &str) -> usize {
        self.h.query_all_by_label(label).count()
    }

    /// Plain labels expose their text as `value` (Label + TextRun make duplicate nodes).
    pub fn has_value(&self, value: &str) -> bool {
        self.h.query_all_by_value(value).next().is_some()
    }

    fn find<'a>(&'a self, label: &'a str, exact: bool) -> egui_kittest::Node<'a> {
        let mut hits: Vec<_> = if exact { self.h.query_all_by_label(label).collect() } else { self.h.query_all_by_label_contains(label).collect() };
        if hits.is_empty() {
            self.miss(label, exact);
        }
        if !exact && hits.len() > 1 {
            let all: Vec<_> = hits.iter().map(|n| n.accesskit_node().label().unwrap_or_default()).collect();
            panic!("label containing '{label}' is ambiguous, {} matches: {all:?}", hits.len());
        }
        hits.swap_remove(0)
    }

    /// Panics with up to 20 labels and values from the AccessKit tree (those containing `query` first). Never dumps the tree (~287 KB).
    fn miss(&self, query: &str, exact: bool) -> ! {
        let (root, q) = (self.h.root(), query.to_lowercase());
        let mut seen: Vec<String> = Vec::new();
        for n in root.children_recursive() {
            let a = n.accesskit_node();
            for (kind, text) in [("label", a.label()), ("value", a.value())] {
                if let Some(t) = text.filter(|t| !t.is_empty()) {
                    let t: String = t.chars().take(60).collect();
                    let item = format!("{kind} '{t}'");
                    if !seen.contains(&item) {
                        seen.push(item);
                    }
                }
            }
        }
        seen.sort_by_key(|i| !i.to_lowercase().contains(&q)); // stable: tree order kept inside each group
        let total = seen.len();
        seen.truncate(20);
        panic!("no node with label {} '{query}'. {} of {total} visible labels and values:\n  {}", if exact { "==" } else { "containing" }, seen.len(), seen.join("\n  "));
    }
}

/// Runs `f`, then checks that undo depth grew by exactly 1 and the scene hash changed, then that one undo restores both.
pub fn assert_one_undo(h: &mut IncaHarness, f: impl FnOnce(&mut IncaHarness)) {
    let (hash0, depth0) = (h.scene_hash(), h.undo_depth());
    f(h);
    assert_eq!(h.undo_depth(), depth0 + 1, "one undo step");
    assert_ne!(h.scene_hash(), hash0, "the action changed the scene");
    h.undo();
    assert_eq!(h.scene_hash(), hash0, "one undo restores the scene");
    assert_eq!(h.undo_depth(), depth0, "one undo restores the undo depth");
}
