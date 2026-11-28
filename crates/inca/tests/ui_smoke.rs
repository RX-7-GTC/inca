//! Phase 2: three raw kittest tests on IncaApp. Copy-paste between tests is deliberate (rule of three).
use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;
use inca::app::{AppPaths, IncaApp};
use inca_core::scene::{CompMode, MsgKind};

#[test]
fn s01_boot_smoke() {
    let dir = std::env::temp_dir().join(format!("inca-test-{}-s01", std::process::id()));
    let paths = AppPaths::temp(&dir);
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_eframe(|cc| IncaApp::with_paths(cc, paths));
    for _ in 0..10 {
        h.step();
    }
    // The menu bar buttons have AccessKit labels; most other panels do not (no widget_info in the app).
    for l in ["File", "Edit", "Create", "Select", "Modify", "Display", "Windows", "Help"] {
        assert!(h.query_all_by_label(l).next().is_some(), "menu bar: no '{l}'");
    }
    // Channel box: no label on the panel, but its heading is a Label whose text is the node value.
    assert!(h.query_all_by_value("Channel Box / Layer Editor").next().is_some(), "channel box heading"); // Label + its TextRun child both match
    // Timeline: no labels at all, only unlabelled spin buttons (start 1, range end 120, ...).
    assert!(h.query_all_by_value("120.0").next().is_some(), "timeline range end field");
    // Outliner: hidden by default (no storage), so open it from Windows > Outliner.
    // The main menu bar and the channel box each have an Edit menu; the outliner adds a third once opened.
    let edits = h.query_all_by_label("Edit").count();
    assert_eq!(edits, 2, "outliner is closed: only the menu bar's and the channel box's Edit");
    h.get_by_label("Windows").click();
    h.step();
    h.step();
    h.get_by_label_contains("Outliner").click();
    h.step();
    h.step();
    assert!(h.state().show_outliner, "Windows > Outliner opened the outliner");
    // The outliner has its own Edit menu; its other widgets (search box, rows) have no label.
    assert_eq!(h.query_all_by_label("Edit").count(), edits + 1, "outliner's own Edit menu");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn s05_menu_extrude_one_undo() {
    let dir = std::env::temp_dir().join(format!("inca-test-{}-s05", std::process::id()));
    let paths = AppPaths::temp(&dir);
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_eframe(|cc| IncaApp::with_paths(cc, paths));
    h.step();
    {
        let app = h.state_mut();
        app.exec_mel("polyCube;", false).unwrap();
        app.set_comp_mode(Some(CompMode::Face));
        app.exec_mel("select -r pCube1.f[0];", false).unwrap();
        assert_eq!(app.s.comp_mode, Some(CompMode::Face));
    }
    h.step();
    let (hash0, depth0) = (h.state().s.scene_hash(), h.state().s.undo_stack.len());
    // Extrude lives in "Edit Mesh" (Modeling menu set), not "Mesh". Item labels carry the hotkey: "Extrude Ctrl+E".
    h.get_by_label("Edit Mesh").click();
    h.step();
    h.step();
    h.get_by_label_contains("Extrude").click();
    h.step();
    h.step();
    let app = h.state();
    assert!(app.script_log.iter().any(|(k, l)| *k == MsgKind::Echo && l.contains("polyExtrudeFacet")), "echo: {:?}", app.script_log);
    assert_ne!(app.s.scene_hash(), hash0, "extrude changed the scene");
    assert_eq!(app.s.undo_stack.len(), depth0 + 1, "one undo step");
    h.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    h.step();
    h.step();
    assert_eq!(h.state().s.scene_hash(), hash0, "one Ctrl+Z restores the scene");
    assert_eq!(h.state().s.undo_stack.len(), depth0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn s19_viewport_click_selects() {
    let dir = std::env::temp_dir().join(format!("inca-test-{}-s19", std::process::id()));
    let paths = AppPaths::temp(&dir);
    // No .wgpu(): the viewport shows the grey placeholder but picking is CPU-side and still works.
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280.0, 800.0)).build_eframe(|cc| IncaApp::with_paths(cc, paths));
    h.step();
    h.state_mut().exec_mel("polyCube;", false).unwrap();
    h.state_mut().exec_mel("select -cl;", false).unwrap();
    h.step();
    // Default persp camera looks at the origin; the pixels come from the viewport's own rect (922x539 at 1280x800).
    let rect = h.state().vps[0].rect;
    let (centre, corner) = (rect.center(), rect.min + egui::vec2(20.0, 20.0));
    let click = |h: &mut egui_kittest::Harness<'_, IncaApp>, pos: egui::Pos2| {
        h.hover_at(pos);
        h.drag_at(pos);
        h.drop_at(pos);
        h.step();
        h.step();
    };
    click(&mut h, corner);
    assert!(h.state().s.sel.is_empty(), "a corner click selects nothing");
    click(&mut h, centre);
    let app = h.state();
    assert_eq!(app.s.sel.iter().map(|i| app.s.name_of(i)).collect::<Vec<_>>(), ["pCube1"], "centre click picks the cube");
    click(&mut h, corner);
    assert!(h.state().s.sel.is_empty(), "a corner click clears the selection");
    let _ = std::fs::remove_dir_all(&dir);
}
