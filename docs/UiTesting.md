# UI testing roadmap

Goal: catch UI breakage before users do. Every scenario in this file runs in `cargo test` with no window.
Approach: a thin test layer on top of `egui_kittest`, grown from real tests, plus a viewport driver for the 3D view.
Done when: all 36 scenarios pass in CI, and layers 1 and 2 run in under about 1 minute.

## Decisions

- **kittest runs headless.** It builds an egui `Context` in memory, feeds it fake input and runs `IncaApp::ui` each frame. No window opens.
- **No hidden real window.** Reasons: winit allows one event loop per process and wants the main thread, hidden windows may not repaint, Linux CI needs xvfb, and OS input is flaky. These winit facts are from memory: verify in spike.
- **`test_hook.rs` stays as one release smoke test.** It checks that the real app starts and draws. All other tests use kittest.
- **Thin layer, grown from real tests.** Write the tests first. Move a helper into `tests/support/` only after it has been copied 3 times (rule of three).
- **Test state, not pixels.** Assert on the scene, selection, undo stack and MEL echo. Screenshots are a small extra layer (Phase 8).

## Test layers

| Layer | What | Speed | Tool |
|---|---|---|---|
| L1 | Actions → MEL → scene. No UI | ms | plain `#[test]` |
| L2 | Panels, menus, dialogs, hotkeys | ~10-100 ms/test | kittest `Harness` |
| L3 | Viewport by coordinates. Fixed camera, assert on state | ~100 ms/test | kittest + `Vp` driver |
| L4 | Screenshots (ubuntu only) and the real-window smoke | s | kittest `snapshot`, `test_hook.rs` |

## Conventions

- Run cargo from PowerShell (Git Bash's `link` breaks the MSVC build).
- **Do not run `cargo fmt`.** Match the style around you.
- UI tests go in `crates/inca/tests/ui_*.rs`. Shared helpers go in `crates/inca/tests/support/mod.rs`. L1 tests sit next to the code (`#[cfg(test)] mod tests` in `actions.rs`).
- Name each test after its scenario: `s05_menu_extrude_one_undo`.
- Every test uses its own temp dirs. A test must never touch the real prefs, autosave or crash folders.
- Add no new clippy warnings. Check with `cargo clippy -p inca -p inca-core --tests`. If one is accepted, record it in a baseline file. None exists yet (`.github/scripts/clippy-gate.sh` and `.github/clippy-baseline.txt` are missing).
- Commit subjects: imperative, sentence case, no prefix, e.g. "Add a minimal kittest harness for the app".

---

## Phase 0: Spike (go/no-go), size S (1 day)

Goal: answer the questions that can break the plan, before writing helpers.

- [x] Check crates.io for an `egui_kittest` release that matches egui 0.36. The survey only saw 0.34.x on docs.rs. Done: 0.36.2 matches (see findings).
- [x] Add it as a dev-dependency in `crates/inca/Cargo.toml` with the features `eframe` and `wgpu`. `snapshot` comes later. Done.
- [x] Build `IncaApp` inside a `Harness`. Find out whether the harness gives a wgpu render state that the viewport paint callback can use. Done: yes, via `.wgpu()` (see findings).
- [x] Find what the app writes on start: prefs (eframe persistence), autosave, crash logs, file logging. List each path. Done (see findings).
- [x] Find the undo/redo path (MEL-level undo in `inca-core` `scene.rs`) and the shared selection behind the viewport, outliner and channel box. Done: both are in `scene.rs` (see findings).
- [x] Find where `CompMode` is. Done: `inca-core` `scene.rs:240`.
- [x] Check that `cargo deny` accepts the new dev-deps (licences in `deny.toml`). Done as far as possible: no `deny.toml` exists and cargo-deny is not installed, so it cannot run yet. The new dev-deps are MIT/Apache (see findings).
- [x] Time one kittest frame of the full app in debug. Done (see findings).

Files: `crates/inca/Cargo.toml`, a scratch `crates/inca/src/ui_spike.rs` (deleted or turned into Phase 2 tests).

Exit criteria:
- Go: kittest matches egui 0.36, `IncaApp` runs 10 frames in the harness, and the viewport either draws or can be skipped cleanly.
- No-go: take the matching fallback under "Risks and fallbacks".

### Phase 0 findings (done)

- Go. `egui_kittest` 0.36.2 matches egui/eframe 0.36.2 (kittest 0.4.0, wgpu 30.0.1).
- Dev-dep: `egui_kittest = { version = "0.36", features = ["eframe", "wgpu"] }`.
- `crates/inca` is bin-only (no `lib.rs`), so `tests/ui_*.rs` cannot import `IncaApp`. Phase 2 prereq: add `src/lib.rs` with `pub mod` lines. `main.rs` keeps `main()`, `icon()` and the `windows_subsystem` attribute and uses `inca::...`. No `main.rs` item is used by other modules. Alternative: in-bin test modules.
- Harness: `Harness::builder().build_eframe(|cc| IncaApp::new(cc))`. `cc.storage` is None: no prefs are loaded, save is never called, and the last project is not restored.
- `.wgpu()` gives a real render state and the viewport draws. It draws only in `harness.render()`, not `step()`. Without `.wgpu()` the viewport shows a grey "wgpu renderer unavailable" box: no panic, no flag needed. Not checked: whether wgpu adapters exist on CI runners.
- Hazard: `IncaApp::new` opens `std::env::args().nth(1)` as a file. Under `cargo test <filter>` that is the filter. It also reads the `INCA_TEST` and `INCA_SHOT` env vars. Phase 2 needs a guard: pass the path as a parameter.
- Timing (dev profile): boot 35 ms without wgpu, 55-60 ms with. One step 0.3-0.7 ms; 10 steps 3-8 ms. First `render()` 310 ms; each `render()` about 190 ms.
- Writes on start and at runtime:
  - eframe persistence: `<data_dir>/Inca/app.ron`. Prefs live inside it under the key "prefs". `prefs.rs` has no file I/O. `IncaApp::save` (`app.rs:774`) writes about 25 keys.
  - Autosave: `autosave_tick` (`project.rs:172`) runs every frame and writes only when enabled (default off). Target: `default_dir()` = `documents()` = `$HOME` or `%USERPROFILE%`/Documents/inca/projects/default/<sub> (`project.rs:11`, `:20`).
  - Playblast and images: via `default_dir`.
  - `windows.rs:300` writes script text.
  - `project.rs:223` writes to `temp_dir()/inca-proj-<pid>`.
  - rfd file dialogs: `render_view.rs:221`.
- No panic hook, crash logs, file logging or crash-recovery loader exist. S31 needs the recovery feature built first.
- Seams: `AppPaths` with `documents()`; `NativeOptions.persistence_path` in `main.rs`; `IncaApp::new`.
- Undo is Scene-level whole-snapshot (`inca-core` `scene.rs`). `undo_stack` and `redo_stack` are `Vec<Snapshot>` (~line 340); `checkpoint` (1606), `undo` (1614) and `redo` (1621) are there. `IncaApp::run_mel` (`app.rs:428`) checkpoints and pops the checkpoint if the scene is unchanged (`app.rs:452`). There is no depth accessor: read `undo_stack.len()`.
- Ctrl+Z maps to the "undo" action (`actions.rs:1110`, `:1123`), handled at `actions.rs:570`.
- Selection is all in Scene: `sel: Vec<Id>`, `comp_mode: Option<CompMode>`, `comp: HashMap<Id, CompSel>` (`scene.rs:332-334`). `CompMode` is at `scene.rs:240` ({Vertex, Edge, Face}). F8-F11 are at `actions.rs:136-139` and `1178-1181`, with handlers at `806-808`. `IncaApp::set_comp_mode` is at `app.rs:582`. Panels read `app.s` directly.
- No AccessKit or `widget_info` use in the app yet.
- No `deny.toml` exists and CI has no cargo-deny step; cargo-deny is not installed. The new dev-deps are permissive (MIT/Apache). Phase 9 needs a `deny.toml` first, or drop that item.
- No `CLAUDE.md` exists in the repo.

## Phase 1: L1 actions → MEL tests (no UI), size M

Goal: cover most breakage cheaply. Every UI action is a MEL string (invariant 1).

- [x] Build a test scene: a cube in object, vertex, edge and face selection, plus an empty scene. Done (see findings).
- [x] For every entry in `ACTIONS`: `mel_for` (`actions.rs:412`) returns MEL that parses in `mel::Interp`. (S3) Done for the 139 scripted ids; the other 207 are UI built-ins (see findings).
- [x] Run each one on the right test scene. The result is `Ok` or a short user error, never a panic. (S3) Done (see findings).
- [x] Keep a skip list for actions that need a dialog or a file. Each skip gives a reason. Done: the list is empty (see findings).
- [x] Every action id used by `set_menus` (`menus.rs:165`), the shelves (`toolbar.rs:342`) and the hotkeys (`actions.rs:1110`) exists in `ACTIONS`. (S4) Done (see findings).
- [x] Undo/redo chain through MEL: 5 ops, undo all, redo all, the scene is equal. (S7) Done (see findings).
- [x] Add `scene_hash()`, a test-only fn over geometry, transforms, attrs and node names. Leave out `node.rev` (it rises on undo). Done (see findings).

Files: `crates/inca/src/actions.rs` (test module), `crates/inca/src/menus.rs` (may need to expose the action ids it uses), `crates/inca-core/src/scene.rs` (hash helper, `#[cfg(test)]` or a `test-support` feature).

Exit criteria: S3, S4 and S7 pass; the skip list is under 10% of `ACTIONS`; runtime under 5 s.

### Phase 1 findings (done)

- Tests: `#[cfg(test)] mod tests` in `actions.rs`: `s03_every_scripted_action_parses_and_runs`, `s04_menu_shelf_and_hotkey_ids_exist`, `s07_undo_redo_chain_restores_the_scene`. All 3 run in 0.11 s; the whole inca test binary takes about 2.9 s.
- Scenes: empty, plus a cube in object, vertex, edge and face selection.
- S3: 346 ids (321 in `ACTIONS` plus primitive and light types). 139 are scripted (`mel_for` returns MEL); each runs on all 5 scenes under `catch_unwind`. None panicked. `S3_SKIP` is empty (0 of 321).
- The other 207 ids are UI built-ins (`mel_for` returns None). They are out of scope for L1 and must be covered at UI level in Phase 4.
- S4: ids come from `menus::common`/`set_menus`, `toolbar::default_shelves`, and `actions::hotkey` (swept over `Key::ALL` x 8 modifier combos, with and without playback), plus 3 tool-only hotkeys added by hand. No new pub items were needed in `menus.rs` or `toolbar.rs`.
- S7: 5 MEL ops via `run_mel`; undo and redo via `app.action("undo")` / `app.action("redo")`; hash asserted at every step.
- `scene_hash()` is `#[doc(hidden)] pub fn` in `scene.rs`, with no cargo feature. It hashes `serialize()` with sorted keys. It excludes `node.rev` and `idCounter` (undo does not rewind `idCounter`).
- Tests build `IncaApp` through `Harness::builder().build_eframe` (`cc.storage` None: no real prefs or autosave touched). The argv[1] guard was removed in Phase 2 (see Phase 2 findings).
- No app bugs found.

## Phase 2: Three raw kittest tests, size S

Goal: learn the real kittest API on Inca before building any abstraction. Copy-paste is allowed here.

- [x] First: add `src/lib.rs` so the tests can import `IncaApp` (see Files). Then land injectable paths (`AppPaths`, see Prereqs) so no test writes to the real user folders. Done (see findings).
- [x] `s01_boot_smoke`: 10 frames, no panic. The menu bar is found by label; outliner, channel box and timeline are not label-findable, so s01 does not check them by label (see findings). Done.
- [x] `s05_menu_extrude_one_undo`: create a cube, select a face, click Edit Mesh > Extrude. The script editor echo has `polyExtrudeFacet`, then one Ctrl+Z restores `scene_hash`. Done.
- [x] `s19_viewport_click_selects`: the default camera (not fixed yet) and a 1280x800 window. Click the screen centre over the cube and the cube is selected; click a corner and nothing is selected. The pixel is hard-coded for now. Done.
- [x] Write down every repeated pattern: setup, the temp dirs, finding menus, reading the echo, the undo check, pixel picking. Done (see Phase 3 notes).

Files: `crates/inca/tests/ui_smoke.rs`, `crates/inca/tests/ui_spike.rs` (moved from `src/ui_spike.rs`), `crates/inca/src/lib.rs` (new, `pub mod` lines), `crates/inca/src/main.rs` (keeps `main()`, `icon()` and the `windows_subsystem` attribute; uses `inca::...`), `crates/inca/src/app.rs` (`AppPaths`, `IncaApp::with_paths`).

Exit criteria: all 3 tests pass on Windows locally and in CI on all 3 OSes.

### Phase 2 findings (done)

- Not verified: CI on all 3 OSes. There is no CI run; the 3 tests pass on Windows locally only. The exit criterion stays open until a CI run passes.
- Lib target: `crates/inca/src/lib.rs` has the `pub mod` lines. `main.rs` is a thin bin (`main()`, `icon()`, `windows_subsystem`) that uses `inca::...`.
- `AppPaths { documents_root, open_arg }` is in `app.rs`, with `from_env()` and `temp(dir)`. `IncaApp::new(cc)` calls `IncaApp::with_paths(cc, AppPaths::from_env())`. `project::documents()` is removed. `default_dir`, the open-project window, autosave, playblast and render view dirs use `app.paths.documents_root`.
- The `!cfg!(test)` argv guard is removed: it cannot work for integration tests.
- Still outside `AppPaths`: the final path from native rfd dialogs (`windows.rs` script load/save, `render_view.rs:221`, `actions.rs` open/save). Only their start dir is routed. Path injection is needed before S29-S32 (Phase 7).
- `INCA_TEST` and `INCA_SHOT` are unchanged. Tests must not set them. eframe persistence is untouched; the harness has `cc.storage` None.
- Tests: `tests/ui_smoke.rs` has `s01_boot_smoke`, `s05_menu_extrude_one_undo`, `s19_viewport_click_selects`. `tests/ui_spike.rs` was moved from `src/ui_spike.rs`; it boots 10 frames with and without `.wgpu()`. Timing: ui_smoke 0.04-0.07 s; spike about 3 s.
- Menus: Extrude is under "Edit Mesh" in the Modeling menu set. The Mesh menu has no Extrude. Labels carry hotkey text ("Extrude Ctrl+E", "Extract "), so match with `get_by_label_contains`.
- Picking is CPU-side and works without `.wgpu()`, so the light harness is enough. The viewport pixel comes from `vps[0].rect` (922x539 at 1280x800). The camera is the default perspective, not fixed; Phase 6 `world_to_screen` is still needed.
- AccessKit: only buttons expose `label` (menu bar, Edit Mesh, tabs, menu items). Plain labels expose text as `value`, and Label + TextRun make duplicate nodes, so `query_by_value` panics: use `query_all_by_value`. Not findable by label: outliner, channel box, timeline, viewport, toolbox/shelf icons (Unknown role), outliner search box. The outliner is closed by default without storage (`show_outliner` false): open it via Windows > Outliner. The label "Edit" repeats (menu and outliner menu), so `query_by_label` panics.
- kittest: `step()` runs one frame per queued event (plus one if none). `node.click()` only queues hover, press and release, so always `step()` after it. Menu popups need 2 steps after each click. Read `label()` and `role()` with `use kittest::NodeT` and `.accesskit_node()`. `state()` and `state_mut()` give the app. `Modifiers::COMMAND` works as Ctrl. Pointer API: `hover_at`, `drag_at`, `drop_at` (`drop_at` also sends PointerGone).
- A failed `get_by_*` prints the whole AccessKit tree (~287 KB).

## Phase 3: Extract `IncaHarness` and the helpers, size M

Goal: a small API that turns each later test into a few lines. Extract only what Phase 2 repeated. Add the rest when a later phase needs it a third time.

```rust
// crates/inca/tests/support/mod.rs
pub struct IncaHarness { /* kittest Harness<IncaApp>, TempDir */ }
impl IncaHarness {
    pub fn new() -> Self;                                  // temp dirs, 1280x800, camera (default today; fixed in Phase 6), AccessKit on
    pub fn with_mel(src: &str) -> Self;                    // new() + setup MEL, no echo checks
    pub fn step(&mut self, frames: usize);
    pub fn run_mel(&mut self, src: &str) -> Result<(), String>;
    pub fn menu(&mut self, top: &str, item: &str);         // also nested: "Edit Mesh>Extrude" (label match by contains)
    pub fn option_box(&mut self, action_id: &str);         // opens the box from options.rs SPECS
    pub fn click_label(&mut self, label: &str);
    pub fn type_into(&mut self, label: &str, text: &str);
    pub fn hotkey(&mut self, key: egui::Key, mods: egui::Modifiers);
    pub fn last_echo(&self) -> Option<String>;
    pub fn undo(&mut self);
    pub fn redo(&mut self);
    pub fn undo_depth(&self) -> usize;
    pub fn scene_hash(&self) -> u64;
    pub fn selection(&self) -> Vec<String>;                // node names or component ids
    pub fn vp(&mut self) -> Vp<'_>;                        // Phase 6
    pub fn monkey(&mut self, seed: u64, frames: usize);    // Phase 8
}
pub fn assert_one_undo(h: &mut IncaHarness, f: impl FnOnce(&mut IncaHarness));
```

- [x] Move the Phase 2 tests onto the API. They should get shorter. Done.
- [x] `assert_one_undo` checks that undo depth grows by exactly 1 and that one undo restores `scene_hash`. Done.
- [x] When an item is not found, the panic message lists the nearby labels. Done.

Notes from Phase 2 (see its findings for the facts):
- Menu items match with `get_by_label_contains` (labels carry hotkey text). `menu` clicks the top label, steps 2, clicks the item, steps 2.
- Use `query_all_by_label` or scope the query for "Edit": it repeats, and `query_by_label` panics.
- Use `query_all_by_value` for plain labels. Only buttons have usable `label`s.
- `new()` opens the outliner via Windows > Outliner, because it is closed by default.
- The nearby-labels message lists labels and values near the miss. It must not dump the AccessKit tree (~287 KB).
- Copied 3x each in Phase 2 (extract these): setup (unique temp dir, `AppPaths::temp`, `Harness::builder().with_size(1280x800).build_eframe`); menu click; cube and selection setup via `state_mut().exec_mel`, `set_comp_mode`, `select -r`; echo check on `script_log` (`MsgKind::Echo`); undo check; viewport pick via `vps[0].rect` with hover/drag/drop; `step()` before and after state changes.
- The temp dir needs a Drop guard. A panic skips `remove_dir_all`.

Files: `crates/inca/tests/support/mod.rs`, `crates/inca/tests/ui_smoke.rs`.

Exit criteria: each Phase 2 test is under 15 lines; the helpers have no `unwrap` without a message.

### Phase 3 findings (done)

- `crates/inca/tests/support/mod.rs` has `IncaHarness` (wraps `Harness<'static, IncaApp>` plus a Drop guard that removes the temp dir, also on panic) and `assert_one_undo`. Test files declare `mod support;`. The module has `#![allow(dead_code)]`.
- Helpers: `new`, `with_mel`, `step(n)`, `run_mel` (`exec_mel(src, false)`, error is `String`), `menu(top, item)` (item may be `A>B`), `click_label`, `hotkey`, `click_at(Pos2)`, `viewport_rect`, `last_echo`, `undo`, `redo`, `undo_depth`, `scene_hash`, `selection` (node names), `app`, `app_mut`. Added for s01: `has_label`, `has_value`, `count_label`.
- `new()`: temp dir is `inca-test-<pid>-<counter>` (atomic counter, so parallel tests in one binary do not collide), 1280x800, no `.wgpu()`, one frame stepped.
- `menu`: top is an exact label match (first node if the label repeats); each item part is a label-contains match and panics if it is ambiguous. `redo` is Ctrl+Y (`actions::hotkey` also binds Ctrl+Shift+Z); both use `Modifiers::COMMAND`.
- A miss panics with up to 20 labels and values (those containing the query first), read through `accesskit_node()`. It does not dump the tree. Checked with a throwaway test (not kept): the message is about 25 lines.
- Left out (not repeated 3x yet): `option_box`, `type_into`, `vp`, `monkey`.
- Deviation: `new()` does not open the outliner. s01 asserts that it is closed by default, so it opens it with `menu("Windows", "Outliner")`. No `open_outliner()` helper; add one when a second test needs it.
- Tests: bodies are `s01` 12 lines, `s05` 10, `s19` 10. `s05` checks the echo inside the `assert_one_undo` closure, so it checks the last echo, not any echo. ui_smoke runs in 0.05 s. Clippy: no new warnings.

## Phase 4: P0 smoke, size S

Goal: a fast safety net on every PR.

- [ ] S1 boot smoke (moved from Phase 2).
- [ ] S2: open and close each window in `windows.rs:125 show`. That includes the script editor, attribute editor, UV editor, Hypershade, Hypergraph, Connection Editor, Graph Editor, Dope Sheet, render view and settings, component editor, hotkey editor, prefs, project window, Character Controls, Set Driven Key and playblast options. Table-driven, one test per window or one loop with a clear failure message.
- [ ] S4 at UI level: click each top-level menu and each item that opens without a dialog, with no panic. The id check stays in L1.

Files: `crates/inca/tests/ui_p0.rs`.

Exit criteria: S1, S2 and S4 green; the file runs in under 10 s.

## Phase 5: P1 command path, selection, channel box, option boxes, size L

Goal: the core editing flows.

Command path:
- [ ] S5: menu op shows the MEL echo and undoes in one step, for polyCube, extrude, bevel, delete and duplicate.
- [ ] S6: the same action from the menu, shelf, hotkey and marking menu gives the same echo and `scene_hash`. Needs a helper that opens the marking menu (`marking.rs:79 open_rmb`). Add it here if Phase 7 will need it too.

Selection (`panels.rs:95 outliner`, `:238 outliner_row`):
- [ ] S8: clicking an outliner row syncs the viewport selection, channel box (`panels.rs:959`) and attribute editor (`panels.rs:1242`).
- [ ] S9: Ctrl-click and Shift-click in the outliner add to or toggle the selection.
- [ ] S10: rename in the outliner updates every panel, and undo works.
- [ ] S11: the Delete key removes the node from every panel.
- [ ] S12: the component-mode hotkeys (F8-F11) change the selection mask. `CompMode` is in `inca-core` `scene.rs:240`; F8-F11 are at `actions.rs:136-139`.

Channel box and attribute editor:
- [ ] S13: typing in translateX echoes `setAttr` and is one undo step.
- [ ] S14: one drag-scrub is one undo step (`assert_one_undo` around a drag on the field).
- [ ] S15: typing "abc" leaves the value unchanged with no panic.
- [ ] S16: editing a history param (`polyExtrudeFace1.offset`) changes the mesh and raises `node.rev`.
- [ ] S17: the key-selected shortcut keys the channel and its colour state changes (assert on state, not colour pixels).

Option boxes (`options.rs:29 SPECS`, `:69 open`):
- [ ] S18: for each `SPECS` entry, change a value and Apply; the echo has the flag. Reset restores the defaults. The value persists when the box reopens.

Files: `crates/inca/tests/ui_command_path.rs`, `ui_selection.rs`, `ui_channel_box.rs`, `ui_option_boxes.rs`.

Exit criteria: S5-S18 green; no test sleeps or depends on time.

## Phase 6: Viewport driver and viewport scenarios, size L

Goal: test the 3D view without hard-coded pixels. AccessKit can't see it, so drive it by coordinates.

- [ ] `Vp` driver: `world_to_screen` uses the app's own camera matrices and viewport rect, so tests click on 3D points.
- [ ] Fixed camera preset and window size come from `IncaHarness::new()`.

```rust
impl Vp<'_> {
    pub fn world_to_screen(&self, p: glam::Vec3) -> egui::Pos2;
    pub fn click_world(&mut self, p: glam::Vec3, mods: egui::Modifiers);
    pub fn drag(&mut self, from: egui::Pos2, to: egui::Pos2, btn: egui::PointerButton, mods: egui::Modifiers);
    pub fn marquee(&mut self, a: egui::Pos2, b: egui::Pos2);
    pub fn drag_gizmo(&mut self, axis: Axis, px: f32);     // handle position from the gizmo, verify in spike
    pub fn camera(&self) -> CameraState;
    pub fn resize(&mut self, size: egui::Vec2);
}
```

- [ ] S19: click the cube to select it, click empty space to clear (moved from Phase 2, now using `click_world`).
- [ ] S20: a marquee selects exactly the objects inside it.
- [ ] S21: in vertex mode, a click near a known vertex selects that index (`viewport/mod.rs:1273 pick_component`).
- [ ] S22: drag the move gizmo's X handle; translateX goes up, Y and Z are unchanged, one undo step. The same for rotate and scale. The gizmo comes from transform-gizmo-egui 0.11 (`vp_ui.rs:926`); its handle positions: verify in spike.
- [ ] S23: Alt + LMB / MMB / RMB change only the camera, never `scene_hash` or the undo depth. F and A frame the view.
- [ ] S24: W / E / R / Q switch tools (`app.rs:11 Tool`). Typing "w" in the script editor must not switch tools (`app.rs:689 hotkeys`).
- [ ] S25: multi-cut on two edges + Enter adds one history node; Escape makes no change; Backspace removes the last point (`mesh_tools.rs`, `actions.rs:1112-1127`).
- [ ] S26: resize the window, then pick again; it still hits the right object.

Files: `crates/inca/tests/support/vp.rs`, `crates/inca/tests/ui_viewport.rs`, and possibly `crates/inca/src/viewport/mod.rs` to expose the camera and rect to tests.

Exit criteria: S19-S26 green on all 3 OSes; no hard-coded pixels except in marquee corners built from `world_to_screen`.

## Phase 7: P2 flows, size M

- [ ] S27: hold RMB on an object, release over "Vertex" to get vertex mode (`marking.rs:284 show`). A Space tap opens the hotbox (`menus.rs:336`).
- [ ] S28: in the script editor (`windows.rs:266`), `polyCube;` + Ctrl+Enter creates a cube. Bad MEL shows an error line and the scene is unchanged.
- [ ] S29: New with unsaved changes shows the save prompt (`project.rs:370`).
- [ ] S30: save, then reopen in the temp dir; `scene_hash` is equal (`project.rs:46 save_to`).
- [ ] S31: autosave writes a file (`project.rs:322 autosave_tick`). Simulate a crash with a second harness on the same temp dir; the recovery dialog appears (`project.rs:440`) and restoring gives the same hash. Needs an injectable clock. No recovery loader exists yet (Phase 0), so this is blocked until one is built.
- [ ] S32: a newer `FORMAT_VERSION` loads with a warning. A corrupt file shows an error and keeps the current scene (`project.rs:412` problems dialog).
- [ ] S33: UV editor (`uv_editor.rs:90`): move a UV, then one undo restores it.
- [ ] S34: hotkey editor (`hotkey_editor.rs:82`): rebinding works, a conflict warns, the binding persists. Shelf editor (`toolbar.rs:450`): add or remove a button, and it runs its MEL.

Files: `crates/inca/tests/ui_p2.rs`, `ui_files.rs`.

Exit criteria: S27-S34 green; no native file dialog is ever opened (paths are injected).

## Phase 8: Snapshots and the monkey test, size M

Snapshots (L4):
- [ ] Turn on kittest's `snapshot` feature behind a crate feature, `ui-snapshots`.
- [ ] S35: about 5 images: the default layout, the main panels, and a cube in shaded and wireframe views from a fixed camera.
- [ ] Commit the images from ubuntu CI only (`tests/snapshots/*.png`). Never commit Windows images.
- [ ] Set thresholds in `kittest.toml`, starting from Rerun's (relaxed threshold ~2.5, ~1% broken pixels). Tune on real CI runs.
- [ ] Upload the `.diff.png` / `.new.png` files as CI artifacts on failure.

Monkey (S36):
- [ ] `monkey(seed, frames)`: random clicks, drags and keys inside the window, using a seeded RNG.
- [ ] Block quit, window close, file open/save and screenshot commands.
- [ ] After every frame: no panic, debug asserts pass, undo depth ≥ 0, `scene_hash` replays the same after undo-all/redo-all at the end.
- [ ] On failure, print the seed and frame. Add a test that replays a given seed.
- [ ] PRs run 3 short seeds. A nightly or manual job runs long seeds.

Files: `crates/inca/tests/ui_snapshots.rs`, `crates/inca/tests/ui_monkey.rs`, `crates/inca/tests/support/monkey.rs`, `kittest.toml`.

Exit criteria: snapshots pass 10 CI runs in a row with no flake; the monkey finds no failure over 3 seeds × 2k frames.

## Phase 9: CI integration, size S

- [ ] L1-L3 run inside the existing `cargo test --workspace` in `.github/workflows/ci.yml` on all 3 OSes. They are headless and need no GPU, unless the spike shows the viewport needs one.
- [ ] Snapshots: an ubuntu-only step, `cargo test -p inca --features ui-snapshots --test ui_snapshots`, using software rendering (lavapipe/llvmpipe; setup: verify in spike).
- [ ] Real-window smoke: one release step that runs the app with `INCA_TEST` (`test_hook.rs:9`). Linux needs xvfb, or the step runs on Windows only.
- [ ] Clippy gate: the new test code adds no warnings. Run `cargo clippy -p inca -p inca-core --tests`. No baseline file exists yet (`.github/scripts/clippy-gate.sh` and `.github/clippy-baseline.txt` are missing); create one only when a warning is accepted.
- [ ] `cargo deny` passes with the new dev-deps. Blocked: no `deny.toml` exists, CI has no cargo-deny step, and cargo-deny is not installed. Create `deny.toml` and a CI step first, or drop this item. The new dev-deps are MIT/Apache, so they should pass.
- [ ] Time budgets (targets, not measured): L1 under 5 s, L2+L3 under 60 s, snapshots under 60 s. Record the real numbers in `docs/Progress.md`.
- [ ] Document how to run each layer in `CLAUDE.md` (Build and test). No `CLAUDE.md` exists yet: create one, or put this in the README or `docs/`.

Exit criteria: CI is green on 3 OSes and has no flakes over a week.

---

## Scenario coverage

| # | Scenario | Phase | Layer | Helpers |
|---|---|---|---|---|
| 1 | Boot smoke | 2→4 | L2 | `new`, `step`, `click_label` |
| 2 | Every window opens and closes | 4 | L2 | `menu`, `click_label` |
| 3 | Every action → valid MEL that runs | 1 | L1 | test scene, `mel_for`, `Interp` |
| 4 | Menu, shelf, hotkey ids exist | 1, 4 | L1/L2 | `menu` |
| 5 | Menu op → echo + one undo | 2→5 | L2 | `menu`, `last_echo`, `assert_one_undo` |
| 6 | Same MEL from 4 entry points | 5 | L2 | `menu`, `hotkey`, `click_label`, marking helper |
| 7 | Undo/redo chain | 1 | L1 | `scene_hash` |
| 8 | Outliner click syncs panels | 5 | L2 | `click_label`, `selection` |
| 9 | Ctrl- and Shift-click in outliner | 5 | L2 | `click_label`, `selection` |
| 10 | Rename updates all panels | 5 | L2 | `type_into`, `undo` |
| 11 | Delete removes everywhere | 5 | L2 | `hotkey`, `selection` |
| 12 | Component mode keys | 5 | L2 | `hotkey`, `selection` |
| 13 | Typing in a channel → `setAttr`, one undo | 5 | L2 | `type_into`, `assert_one_undo` |
| 14 | Drag-scrub = one undo | 5 | L2 | `vp().drag` on a field, `assert_one_undo` |
| 15 | Bad input ignored | 5 | L2 | `type_into`, `scene_hash` |
| 16 | History param edit raises rev | 5 | L2 | `type_into` |
| 17 | Key selected | 5 | L2 | `hotkey` |
| 18 | Option boxes apply, reset, persist | 5 | L2 | `option_box`, `last_echo` |
| 19 | Click select and clear | 2→6 | L3 | `vp().click_world` |
| 20 | Marquee select | 6 | L3 | `vp().marquee`, `world_to_screen` |
| 21 | Vertex pick | 6 | L3 | `vp().click_world`, `selection` |
| 22 | Move, rotate, scale gizmo | 6 | L3 | `vp().drag_gizmo`, `assert_one_undo` |
| 23 | Camera moves don't touch scene or undo | 6 | L3 | `vp().drag`, `camera`, `scene_hash` |
| 24 | Tool hotkeys; no tool switch while typing | 6 | L2/L3 | `hotkey`, `type_into` |
| 25 | Multi-cut Enter, Escape, Backspace | 6 | L3 | `vp().click_world`, `hotkey` |
| 26 | Pick after resize | 6 | L3 | `vp().resize`, `click_world` |
| 27 | Marking menu and hotbox | 7 | L3 | `vp().drag` (RMB), `hotkey` |
| 28 | Script editor run and error | 7 | L2 | `type_into`, `hotkey`, `last_echo` |
| 29 | Unsaved-changes prompt | 7 | L2 | `menu`, `click_label` |
| 30 | Save and reopen round trip | 7 | L2 | `menu`, `scene_hash` |
| 31 | Autosave and crash recovery | 7 | L2 | 2 harnesses on 1 temp dir, clock |
| 32 | Newer format and corrupt file | 7 | L2 | `run_mel`, `scene_hash` |
| 33 | UV move and undo | 7 | L3 | `vp().drag` in the UV editor, `assert_one_undo` |
| 34 | Hotkey and shelf editors | 7 | L2 | `click_label`, `hotkey` |
| 35 | Screenshots | 8 | L4 | kittest `snapshot` |
| 36 | Seeded monkey | 8 | L2/L3 | `monkey` |

## Prereqs in app code

- **Injectable paths.** An `AppPaths` struct (or similar) for prefs, autosave, crash logs and file logs. Done in Phase 2 for the documents root and the open arg (`AppPaths`). eframe persistence is untouched, but the harness never saves it (`cc.storage` None).
- **No native file dialogs in tests.** Open and save take a path when one is given. Not done: only the dialog's start dir is routed; the final path still comes from the native dialog (Phase 2 findings).
- **Injectable clock** for `autosave_tick` (S31).
- **AccessKit labels** for icon-only buttons (shelves, toolbar, viewport toolbar): use `widget_info` or hover text that kittest can query. None is used in the app yet.
- **Fixed camera and window size.** A camera preset and viewport rect that tests can set and read.
- **Test access to state.** Read the selection, undo depth, echo log and camera. Use `pub(crate)` plus a `test-support` feature only if integration tests can't reach them. Otherwise keep them `#[cfg(test)]`.
- **`IncaApp` constructor.** Done in Phase 2: `IncaApp::new(cc)` calls `with_paths(cc, AppPaths::from_env())`, and the argv guard is removed. `INCA_TEST` and `INCA_SHOT` are still read from the env, so tests must not set them.

## Risks and fallbacks

| Risk | Fallback |
|---|---|
| No `egui_kittest` release for the egui in use. Resolved for 0.36: `egui_kittest` 0.36.2 matches | On a future egui bump with no matching release, pin a git rev of egui_kittest that matches the new egui, or wait and ship Phase 1 (L1) meanwhile. Don't downgrade egui. |
| Viewport doesn't render in CI (no wgpu adapter). Phase 0: `.wgpu()` gives a render state locally; without it the viewport shows a grey placeholder with no panic. CI adapters not checked yet | Skip viewport painting in tests (headless flag); picking is CPU-side (`pick_object`, `pick_component`), so L3 state tests still work. Snapshots of the viewport move to `test_hook.rs` screenshots. |
| Gizmo handle positions not reachable | Compute handles from the gizmo config and camera; or test gizmos through MEL plus one coordinate drag. |
| Snapshot flakes across GPUs/drivers | Ubuntu only, software rendering, Rerun-style thresholds, few images. If they still flake: make snapshots manual-only. |
| App writes to real user folders | Phase 0 lists every path; no Phase 2 test lands before `AppPaths` exists. |
| Tests slow (full app per test) | Share one harness per file where state allows; keep most coverage in L1. |
| Monkey triggers quit, dialogs or file I/O | Block-list commands and inject paths. |
| CI Windows/macOS behave differently (keys, modifiers) | Use egui `Modifiers::COMMAND` rather than CTRL in helpers. |
| winit claims (one event loop, main thread) are wrong | Doesn't change the plan; kittest needs no window. Verify in spike for the `test_hook.rs` step only. |

## Handover

Status:
- Phases 0, 1, 2 and 3 are done. Phase 2's exit criterion "pass in CI on all 3 OSes" is not verified: there is no CI run yet, and the tests pass on Windows locally only.
- Next: Phase 4 (P0 smoke), written on `IncaHarness`. Add `option_box`, `type_into`, `vp` or `monkey` only when a phase needs them (see Phase 3 findings).

Repo state:
- Lib target and `AppPaths` exist. `IncaHarness::new()` in `crates/inca/tests/support/mod.rs` is the test constructor (it calls `IncaApp::with_paths(cc, AppPaths::temp(dir))`).
- L1 tests: `#[cfg(test)] mod tests` in `crates/inca/src/actions.rs` (s03, s04, s07). `Scene::scene_hash()` is in `inca-core` `scene.rs`.
- L2 tests: `crates/inca/tests/ui_smoke.rs` (s01, s05, s19, on `IncaHarness`) and `crates/inca/tests/ui_spike.rs` (raw kittest).

How to run:
- If there is no PowerShell tool, run from Git Bash with `powershell.exe -NoProfile -Command "cargo test -p inca --test ui_smoke"`. Never call cargo directly from bash: Git Bash's link.exe breaks the MSVC build.
- Whole suite: `cargo test -p inca -p inca-core`.
- Clippy: `cargo clippy -p inca -p inca-core --tests`. About 11 warnings already exist (hypershade, panels, scripting, test_hook, theme, viewport/mod, windows); none are in test code.
- Do not run `cargo fmt`.
- Some working copies are CRLF (`core.autocrlf=true`; `app.rs`, `project.rs`, `actions.rs`). Preserve line endings.

Working rules:
- Delegate each task to a subagent with an explicit model and effort: docs and mechanical edits to haiku at medium, code to sonnet at high.
- Review the diff and run the cheapest test that proves the change.
- Commit only when the user asks, via the /commit skill, as the user with no Claude trailer or co-author. Subjects are imperative, sentence case, no prefix.
- After each phase, tick its boxes and add a "Phase N findings (done)" subsection.

Open items and known gaps:
- CI has never run the new tests (3 OSes; wgpu adapter availability is unchecked).
- No `deny.toml` and no cargo-deny CI step. No `CLAUDE.md`. No clippy baseline file.
- S3 covers only the 139 scripted ids. The 207 UI built-in ids need Phase 4 UI coverage.
- Native rfd file dialogs still pick their own final path. Injection is needed before Phase 7 S29-S32.
- No crash-recovery loader exists, so S31 is blocked. There is no autosave clock injection.
- Panels (outliner, channel box, timeline, viewport, shelf icons) have no AccessKit labels. Add `widget_info` in Phase 3 or 4.
- s19 uses the default camera and the viewport rect, not a fixed camera.
- The roadmap's "Mesh > Extrude" is really "Edit Mesh > Extrude".
- Line numbers in this doc (e.g. `actions.rs:412`, `panels.rs:95`) predate the Phase 1-2 edits and may have drifted.

Gotchas for kittest in this repo: see Phase 2 findings.
