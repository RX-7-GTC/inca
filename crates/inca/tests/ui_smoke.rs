//! Phase 3: the Phase 2 smoke tests, now on `IncaHarness`.
mod support;
use egui::{vec2, Pos2};
use inca_core::scene::CompMode;
use support::{assert_one_undo, IncaHarness};

#[test]
fn s01_boot_smoke() {
    let mut h = IncaHarness::new();
    h.step(10);
    // The menu bar buttons have AccessKit labels; most other panels do not (no widget_info in the app).
    for l in ["File", "Edit", "Create", "Select", "Modify", "Display", "Windows", "Help"] {
        assert!(h.has_label(l), "menu bar: no '{l}'");
    }
    assert!(h.has_value("Channel Box / Layer Editor"), "channel box heading (a Label, so a value)");
    assert!(h.has_value("120.0"), "timeline range end field (no labels there)");
    // The main menu bar and the channel box each have an Edit menu; the outliner adds a third once opened.
    let edits = h.count_label("Edit");
    assert_eq!(edits, 2, "outliner is closed by default: only the menu bar's and the channel box's Edit");
    h.menu("Windows", "Outliner");
    assert!(h.app().show_outliner, "Windows > Outliner opened the outliner");
    assert_eq!(h.count_label("Edit"), edits + 1, "outliner's own Edit menu");
}

#[test]
fn s05_menu_extrude_one_undo() {
    let mut h = IncaHarness::with_mel("polyCube;");
    h.app_mut().set_comp_mode(Some(CompMode::Face));
    h.run_mel("select -r pCube1.f[0];").expect("select face 0");
    h.step(1);
    assert_eq!(h.app().s.comp_mode, Some(CompMode::Face));
    // Extrude lives in "Edit Mesh" (Modeling menu set), not "Mesh".
    assert_one_undo(&mut h, |h| {
        h.menu("Edit Mesh", "Extrude");
        assert!(h.last_echo().is_some_and(|e| e.contains("polyExtrudeFacet")), "echo: {:?}", h.last_echo());
    });
}

#[test]
fn s19_viewport_click_selects() {
    let mut h = IncaHarness::with_mel("polyCube; select -cl;");
    // Default persp camera looks at the origin; the pixels come from the viewport's own rect (922x539 at 1280x800).
    let rect = h.viewport_rect();
    let (centre, corner): (Pos2, Pos2) = (rect.center(), rect.min + vec2(20.0, 20.0));
    h.click_at(corner);
    assert!(h.selection().is_empty(), "a corner click selects nothing");
    h.click_at(centre);
    assert_eq!(h.selection(), ["pCube1"], "centre click picks the cube");
    h.click_at(corner);
    assert!(h.selection().is_empty(), "a corner click clears the selection");
}
