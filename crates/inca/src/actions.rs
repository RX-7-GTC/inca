//! Actions: every menu item, shelf button and hotkey is an action id. Most map to MEL so they
//! echo in the Script Editor and undo as one step; the rest are UI built-ins.

use crate::app::{IncaApp, Layout, MenuSet, RightTab, Tool};
use crate::viewport::{self, LightMode, ShadeMode};
use egui::{Key, Modifiers};
use inca_core::primitives::GEN_INFO;
use inca_core::scene::{CompMode, SelMode, LIGHT_TYPES};
use inca_core::selection;
use std::collections::{HashMap, HashSet};

/// (id, label, hotkey shown in menus)
pub static ACTIONS: &[(&str, &str, &str)] = &[
    ("newScene", "New Scene", "Ctrl+N"),
    ("openScene", "Open Scene...", "Ctrl+O"),
    ("saveScene", "Save Scene", "Ctrl+S"),
    ("saveSceneAs", "Save Scene As...", "Ctrl+Shift+S"),
    ("cut", "Cut", "Ctrl+X"),
    ("copyKeys", "Copy Keys", ""),
    ("pasteKeys", "Paste Keys", ""),
    ("bakeKeys", "Bake Simulation", ""),
    ("createGhost", "Ghost Selected", ""),
    ("unghostSelected", "Unghost Selected", ""),
    ("unghostAll", "Unghost All", ""),
    ("toggleGhosts", "Show/Hide ghosts", ""),
    ("motionTrail", "Create Motion Trail", ""),
    ("playblast", "Playblast", ""),
    ("deleteAllLights", "Lights (All)", ""),
    ("deleteAllCameras", "Cameras (All)", ""),
    ("deleteAllCurves", "NURBS Curves (All)", ""),
    ("duplicateSpecial", "Duplicate Special", "Ctrl+Shift+D"),
    ("duplicateSpecialOptions", "Duplicate Special Options...", ""),
    ("duplicateWithTransform", "Duplicate with Transform", "Shift+D"),
    ("searchReplace", "Search and Replace Names...", ""),
    ("prefixHierarchy", "Prefix Hierarchy Names...", ""),
    ("selectByName", "Select by Name...", ""),
    ("selectAllGeometry", "Geometry", ""),
    ("selectAllLights", "Lights", ""),
    ("selectAllCameras", "Cameras", ""),
    ("selectAllCurves", "NURBS Curves", ""),
    ("selectSimilar", "Similar", ""),
    ("incrementAndSave", "Increment & Save", "Ctrl+Alt+S"),
    ("revertScene", "Revert to Saved", ""),
    ("projectWindow", "Project Window", ""),
    ("setProject", "Set Project...", ""),
    ("importFile", "Import...", ""),
    ("exportAll", "Export All...", ""),
    ("exportSelection", "Export Selection...", ""),
    ("quit", "Exit", "Ctrl+Q"),
    ("undo", "Undo", "Ctrl+Z"),
    ("redo", "Redo", "Ctrl+Y"),
    ("repeatLast", "Repeat Last", "G"),
    ("copy", "Copy", "Ctrl+C"),
    ("paste", "Paste", "Ctrl+V"),
    ("deleteSel", "Delete", "Del"),
    ("deleteHistory", "History", ""),
    ("deleteAllHistory", "All History", ""),
    ("deleteChannels", "Channels (keys)", ""),
    ("duplicate", "Duplicate", "Ctrl+D"),
    ("duplicateHistory", "Duplicate with Input Graph", ""),
    ("group", "Group", "Ctrl+G"),
    ("ungroup", "Ungroup", ""),
    ("createContainer", "Create Container", ""),
    ("publishAttributes", "Publish Attributes", ""),
    ("parent", "Parent", "P"),
    ("unparent", "Unparent", "Shift+P"),
    ("renameSel", "Rename...", ""),
    ("nurbsCircle", "Circle", ""),
    ("nurbsSquare", "Square", ""),
    ("createCamera", "Camera", ""),
    ("createCameraAim", "Camera and Aim", ""),
    ("gettingStarted", "Getting Started with Inca", ""),
    ("mouseHelp", "Mouse & Navigation", ""),
    ("createType", "Type", ""),
    ("distanceTool", "Distance Tool", ""),
    ("instance", "Instance", ""),
    ("createLocator", "Locator", ""),
    ("createEmptyGroup", "Empty Group", "Ctrl+Shift+G"),
    ("cvCurveTool", "CV Curve Tool", ""),
    ("epCurveTool", "EP Curve Tool", ""),
    ("arcTool", "Three Point Circular Arc", ""),
    ("createPolygonTool", "Create Polygon Tool", ""),
    ("jointTool", "Create Joints", ""),
    ("ikHandleTool", "Create IK Handle", ""),
    ("insertJoint", "Insert Joint", ""),
    ("mirrorJoint", "Mirror Joints", ""),
    ("orientJoint", "Orient Joint", ""),
    ("humanIK", "HumanIK...", ""),
    ("hikCreateSkeleton", "Create HumanIK Skeleton", ""),
    ("hikDefineCharacter", "Define Character from Selection", ""),
    ("hikCreateControlRig", "Create Control Rig", ""),
    ("hikBakeCharacter", "Bake to Skeleton", ""),
    ("smoothBind", "Bind Skin", ""),
    ("unbindSkin", "Unbind Skin", ""),
    ("paintWeights", "Paint Skin Weights", ""),
    ("createCluster", "Cluster", ""),
    ("softModDeformer", "Soft Modification", ""),
    ("createLattice", "Lattice", ""),
    ("latticePointTool", "Lattice Point Tool", ""),
    ("blendShape", "Blend Shape", ""),
    ("deleteDeformers", "Delete Deformers", ""),
    ("poleVectorConstraint", "Pole Vector", ""),
    ("removeConstraints", "Remove Constraints", ""),
    ("attachToMotionPath", "Attach to Motion Path", ""),
    ("setDrivenKeyWindow", "Set Driven Key...", ""),
    ("bendDeformer", "Bend", ""),
    ("twistDeformer", "Twist", ""),
    ("flareDeformer", "Flare", ""),
    ("sineDeformer", "Sine", ""),
    ("squashDeformer", "Squash", ""),
    ("waveDeformer", "Wave", ""),
    ("parentConstraint", "Parent", ""),
    ("pointConstraint", "Point", ""),
    ("orientConstraint", "Orient", ""),
    ("scaleConstraint", "Scale", ""),
    ("aimConstraint", "Aim", ""),
    ("createEmitter", "Create Emitter (omni)", ""),
    ("createDirectionalEmitter", "Create Emitter (directional)", ""),
    ("emitFromObject", "Emit from Object (surface)", ""),
    ("gravityField", "Gravity", ""),
    ("dragField", "Drag", ""),
    ("turbulenceField", "Turbulence", ""),
    ("radialField", "Radial", ""),
    ("vortexField", "Vortex", ""),
    ("airField", "Air", ""),
    ("createParticles", "Create Particles", ""),
    ("affectSelected", "Affect Selected Object(s)", ""),
    ("removeRigidBody", "Remove Rigid Body", ""),
    ("dynamicsReset", "Rewind Simulation", ""),
    ("createActiveRigidBody", "Create Active Rigid Body", ""),
    ("createPassiveRigidBody", "Create Passive Rigid Body", ""),
    ("createFire", "Fire", ""),
    ("createSmoke", "Smoke", ""),
    ("finishTool", "Complete Tool", "Enter"),
    ("toolUndoPoint", "Remove Last Point", "Backspace"),
    ("cancelTool", "Cancel Tool", "Esc"),
    ("selectAll", "All", "Ctrl+Shift+A"),
    ("deselectAll", "Deselect All", ""),
    ("selectHierarchy", "Hierarchy", ""),
    ("invertSelection", "Inverse", "Ctrl+Shift+I"),
    ("objectMode", "Object/Component", "F8"),
    ("vertexMode", "Vertex", "F9"),
    ("edgeMode", "Edge", "F10"),
    ("faceMode", "Face", "F11"),
    ("uvMode", "UV", "F12"),
    ("growSelection", "Grow", ">"),
    ("shrinkSelection", "Shrink", "<"),
    ("selectEdgeLoop", "Select Edge Loop", ""),
    ("selectEdgeRing", "Select Edge Ring", ""),
    ("selectBorder", "Select Border Edges", ""),
    ("toVertices", "To Vertices", ""),
    ("toEdges", "To Edges", ""),
    ("toFaces", "To Faces", ""),
    ("selectTool", "Select Tool", "Q"),
    ("moveTool", "Move Tool", "W"),
    ("rotateTool", "Rotate Tool", "E"),
    ("scaleTool", "Scale Tool", "R"),
    ("lastToolUsed", "Last Tool", "Y"),
    ("manipulatorTool", "Show Manipulator Tool", "T"),
    ("resetTransformations", "Reset Transformations", ""),
    ("freezeTransformations", "Freeze Transformations", ""),
    ("centerPivot", "Center Pivot", ""),
    ("snapToGround", "Snap to Ground", ""),
    ("matchTranslation", "Match Translation", ""),
    ("matchRotation", "Match Rotation", ""),
    ("matchAll", "Match Transformations", ""),
    ("addAttribute", "Add Attribute...", ""),
    ("convertNurbsToPoly", "NURBS to Polygons", ""),
    ("toggleGrid", "Grid", ""),
    ("toggleHud", "Heads Up Display", ""),
    ("toggleWireOnShaded", "Wireframe on Shaded", ""),
    ("toggleXray", "X-Ray", "Alt+A"),
    ("toggleShadows", "Shadows", ""),
    ("toggleBackface", "Backface Culling", ""),
    ("shadeWire", "Wireframe", "4"),
    ("shadeSmooth", "Smooth Shade All", "5"),
    ("shadeTextured", "Textured", "6"),
    ("shadeAllLights", "Use All Lights", "7"),
    ("shadeDefaultLights", "Use Default Lighting", ""),
    ("shadeFlatLights", "Flat Lighting", ""),
    ("smoothOff", "Smooth Mesh Preview Off", "1"),
    ("smoothCage", "Smooth Mesh Preview (cage)", "2"),
    ("smoothOn", "Smooth Mesh Preview", "3"),
    ("hideSelection", "Hide Selection", "Ctrl+H"),
    ("showSelection", "Show Selection", "Shift+H"),
    ("showLastHidden", "Show Last Hidden", "Ctrl+Shift+H"),
    ("hideUnselected", "Hide Unselected Objects", "Alt+H"),
    ("hideAllLights", "Lights", ""),
    ("hideAllCameras", "Cameras", ""),
    ("hideAllGeometry", "All Geometry", ""),
    ("showAllLights", "Lights", ""),
    ("showAllCameras", "Cameras", ""),
    ("showAllGeometry", "All Geometry", ""),
    ("templateSel", "Template", ""),
    ("untemplateSel", "Untemplate", ""),
    ("untemplateAll", "Untemplate All", ""),
    ("toggleNormals", "Face Normals", ""),
    ("toggleBorderEdges", "Border Edges", ""),
    ("toggleSoftHardEdges", "Soft/Hard Edges", ""),
    ("faceCenters", "Face Centers", ""),
    ("frameSelectedAll", "Frame Selection in All Views", "Shift+F"),
    ("frameAllAll", "Frame All in All Views", "Shift+A"),
    ("hudPolyCount", "Poly Count", ""),
    ("hudFrameRate", "Frame Rate", ""),
    ("hudCurrentFrame", "Current Frame", ""),
    ("hudCameraNames", "Camera Names", ""),
    ("hudViewAxis", "View Axis", ""),
    ("showAll", "All", ""),
    ("isolateSelect", "Isolate Select", "Ctrl+1"),
    ("frameSelected", "Frame Selection", "F"),
    ("frameAll", "Frame All", "A"),
    ("undoView", "Undo View Change", "Alt+Z"),
    ("redoView", "Redo View Change", "Alt+Y"),
    ("defaultView", "Default View", "Alt+Home"),
    ("layoutSingle", "Single Pane", ""),
    ("layoutFour", "Four Panes", ""),
    ("layoutTwoSide", "Two Panes Side by Side", ""),
    ("layoutTwoStack", "Two Panes Stacked", ""),
    ("layoutThree", "Three Panes Split Left", ""),
    ("toggleLayout", "Toggle Single / Four View", "Space"),
    ("outlinerWindow", "Outliner", ""),
    ("attributeEditor", "Attribute Editor", "Ctrl+A"),
    ("channelBox", "Channel Box / Layer Editor", ""),
    ("toolSettings", "Tool Settings", ""),
    ("scriptEditor", "Script Editor", ""),
    ("hypershade", "Hypershade", ""),
    ("contentBrowser", "Content Browser", ""),
    ("graphEditor", "Graph Editor", ""),
    ("dopeSheet", "Dope Sheet", ""),
    ("graphFrameSelected", "Graph Editor: Frame Selected", "F"),
    ("graphFrameAll", "Graph Editor: Frame All", "A"),
    ("graphDeleteKey", "Graph Editor: Delete Selected Keys", "Del"),
    ("graphCopy", "Graph Editor: Copy Keys", "Ctrl+C"),
    ("graphPaste", "Graph Editor: Paste Keys", "Ctrl+V"),
    ("graphScaleKeys", "Graph Editor: Scale Keys", "R"),
    ("graphSelectKeys", "Graph Editor: Select Keys", "Q"),
    ("timelineCopy", "Timeline: Copy Keys", "Ctrl+C"),
    ("timelinePaste", "Timeline: Paste Keys", "Ctrl+V"),
    ("dopeFrameSelected", "Dope Sheet: Frame Selected", "F"),
    ("dopeFrameAll", "Dope Sheet: Frame All", "A"),
    ("dopeDeleteKeys", "Dope Sheet: Delete Keys", "Del"),
    ("renderView", "Render View", ""),
    ("renderSettings", "Render Settings", ""),
    ("preferences", "Preferences", ""),
    ("hotkeyList", "Keyboard Shortcuts", ""),
    ("hotkeyEditor", "Hotkey Editor...", ""),
    ("panelShelf", "Shelf Panel", ""),
    ("panelToolbox", "Tool Box Panel", ""),
    ("panelOutliner", "Outliner Panel", ""),
    ("panelRight", "Attribute Editor / Channel Box Panel", ""),
    ("panelTimeslider", "Time Slider Panel", ""),
    ("panelRangeslider", "Range Slider Panel", ""),
    ("panelCmdline", "Command Line Panel", ""),
    ("menuSetModeling", "Modeling Menu Set", "F2"),
    ("menuSetRigging", "Rigging Menu Set", "F3"),
    ("menuSetAnimation", "Animation Menu Set", "F4"),
    ("menuSetFx", "FX Menu Set", "F5"),
    ("menuSetRendering", "Rendering Menu Set", "F6"),
    ("componentEditor", "Component Editor", ""),
    ("shelfEditor", "Shelf Editor...", ""),
    ("hypergraph", "Hypergraph: Hierarchy", ""),
    ("hypergraphConnections", "Hypergraph: Connections", ""),
    ("connectionEditor", "Connection Editor", ""),
    ("modelingToolkit", "Modeling Toolkit", ""),
    ("melReference", "MEL Command Reference", ""),
    ("about", "About Inca", ""),
    ("combine", "Combine", ""),
    ("separate", "Separate", ""),
    ("booleanUnion", "Union", ""),
    ("booleanDifference", "Difference", ""),
    ("booleanIntersection", "Intersection", ""),
    ("smooth", "Smooth", ""),
    ("triangulate", "Triangulate", ""),
    ("quadrangulate", "Quadrangulate", ""),
    ("mirror", "Mirror", ""),
    ("fillHole", "Fill Hole", ""),
    ("addDivisions", "Add Divisions", ""),
    ("extrude", "Extrude", "Ctrl+E"),
    ("bevel", "Bevel", "Ctrl+B"),
    ("bridge", "Bridge", ""),
    ("pivotEdit", "Edit Pivot", "Insert"),
    ("insertEdgeLoop", "Insert Edge Loop (on selected edge)", ""),
    ("cleanup", "Cleanup", ""),
    ("insertEdgeLoopTool", "Insert Edge Loop Tool", "Ctrl+K"),
    ("multiCutTool", "Multi-Cut", "Ctrl+Shift+X"),
    ("targetWeldTool", "Target Weld", ""),
    ("quadDrawTool", "Quad Draw", "Ctrl+Shift+Q"),
    ("sculptTool", "Sculpt Tool", ""),
    ("smoothSculptTool", "Smooth Sculpt Tool", ""),
    ("relaxSculptTool", "Relax Sculpt Tool", ""),
    ("grabSculptTool", "Grab Sculpt Tool", ""),
    ("pinchSculptTool", "Pinch Sculpt Tool", ""),
    ("flattenSculptTool", "Flatten Sculpt Tool", ""),
    ("inflateSculptTool", "Inflate Sculpt Tool", ""),
    ("makeLive", "Make Live", ""),
    ("uvEditor", "UV Editor", ""),
    ("softSelect", "Soft Select", "B"),
    ("componentTypeCycle", "Cycle Component Type", "Shift+Q"),
    ("symmetryOff", "Symmetry: Off", ""),
    ("symmetryObjectX", "Symmetry: Object X", ""),
    ("symmetryWorldX", "Symmetry: World X", ""),
    ("symmetryWorldY", "Symmetry: World Y", ""),
    ("symmetryWorldZ", "Symmetry: World Z", ""),
    ("pencilCurveTool", "Pencil Curve Tool", ""),
    ("openCloseCurve", "Open/Close", ""),
    ("collapse", "Collapse", ""),
    ("connect", "Connect", ""),
    ("chamferVertex", "Chamfer Vertices", ""),
    ("curveFromEdges", "Polygon Edges to Curve", ""),
    ("softHardAngle", "Soften/Harden Edges (30°)", ""),
    ("merge", "Merge", ""),
    ("mergeToCenter", "Merge To Center", ""),
    ("poke", "Poke", ""),
    ("deleteEdgeVertex", "Delete Edge/Vertex", "Ctrl+Del"),
    ("extract", "Extract", ""),
    ("duplicateFaces", "Duplicate", ""),
    ("reverseNormals", "Reverse", ""),
    ("softenEdge", "Soften Edge", ""),
    ("hardenEdge", "Harden Edge", ""),
    ("planarMap", "Planar", ""),
    ("cylindricalMap", "Cylindrical", ""),
    ("sphericalMap", "Spherical", ""),
    ("automaticMap", "Automatic", ""),
    ("revolve", "Revolve", ""),
    ("loft", "Loft", ""),
    ("extrudeCurve", "Extrude", ""),
    ("planarSurface", "Planar", ""),
    ("rebuildCurve", "Rebuild", ""),
    ("reverseCurve", "Reverse Direction", ""),
    ("setKey", "Set Key", "S"),
    ("keyTranslate", "Key Translate", "Shift+W"),
    ("keyRotate", "Key Rotate", "Shift+E"),
    ("keyScale", "Key Scale", "Shift+R"),
    ("deleteKeysCurrent", "Delete Keys", ""),
    ("playToggle", "Play / Stop", "Alt+V"),
    ("playBackwards", "Play Backwards", ""),
    ("stopPlayback", "Stop", "Esc"),
    ("nextFrame", "Next Frame", "Alt+."),
    ("prevFrame", "Previous Frame", "Alt+,"),
    ("nextKey", "Next Key", "."),
    ("prevKey", "Previous Key", ","),
    ("goToStart", "Go to Start", "Shift+Alt+V"),
    ("goToEnd", "Go to End", ""),
    ("toggleAutoKey", "Auto Key", ""),
    ("assignNew_lambert", "Lambert", ""),
    ("assignNew_blinn", "Blinn", ""),
    ("assignNew_phong", "Phong", ""),
    ("assignNew_standardSurface", "Standard Surface", ""),
    ("assignNew_surfaceShader", "Surface Shader", ""),
    ("renderCurrent", "Render Current Frame", ""),
    ("ipr", "IPR Render Current Frame", ""),
    ("renderSequence", "Render Sequence...", ""),
    ("assignNewMaterial", "Assign New Material...", ""),
    ("materialAttributes", "Material Attributes...", ""),
    ("snapGrid", "Snap to Grids (hold X)", "X"),
    ("snapCurve", "Snap to Curves (hold C)", "C"),
    ("snapPoint", "Snap to Points (hold V)", "V"),
    ("manipBigger", "Increase Manipulator Size", "="),
    ("manipSmaller", "Decrease Manipulator Size", "-"),
    ("toggleWorld", "World / Object space", ""),
    ("toggleHistory", "Construction History", ""),
    ("toggleShelf", "Shelf", ""),
    ("toggleTimeline", "Time Slider", ""),
    ("toggleCmdline", "Command Line", ""),
    ("toggleToolbox", "Tool Box", ""),
    ("toggleUIElements", "Hide/Show UI Elements", "Ctrl+Space"),
    ("cycleBackground", "Toggle Background Color", "Alt+B"),
];

pub fn label(id: &str) -> String {
    if let Some(a) = ACTIONS.iter().find(|a| a.0 == id) {
        return a.1.to_string();
    }
    if let Some(g) = GEN_INFO.iter().find(|g| g.ty == id) {
        return g.label.to_string();
    }
    if let Some(l) = LIGHT_TYPES.iter().find(|l| l.0 == id) {
        return l.1.to_string();
    }
    id.to_string()
}

/// Does the Rust app implement this action (menus / shelves dim the rest)?
pub fn available(id: &str) -> bool {
    ACTIONS.iter().any(|a| a.0 == id) || GEN_INFO.iter().any(|g| g.ty == id) || LIGHT_TYPES.iter().any(|l| l.0 == id)
}

/// Whether G (Repeat Last) should repeat this command: modeling commands and tools do; tool
/// completion, the transform tools, selection, view, playback, files and windows don't.
pub fn repeatable(id: &str) -> bool {
    const NO: &[&str] = &[
        "repeatLast", "undo", "redo", "undoView", "redoView", "defaultView", "finishTool", "toolUndoPoint", "cancelTool", "selectTool", "moveTool", "rotateTool", "scaleTool", "lastToolUsed", "lassoTool", "paintSelectTool",
        "objectMode", "vertexMode", "edgeMode", "faceMode", "uvMode", "componentTypeCycle", "softSelect", "pivotEdit", "manipBigger", "manipSmaller", "copy", "paste", "cut",
        "newScene", "openScene", "saveScene", "saveSceneAs", "incrementAndSave", "quit", "isolateSelect", "playToggle", "playBackwards", "stopPlayback", "nextFrame", "prevFrame",
        "nextKey", "prevKey", "goToStart", "goToEnd", "attributeEditor", "channelBox", "toolSettings", "modelingToolkit", "outlinerWindow", "cycleBackground", "invertSelection",
        "growSelection", "shrinkSelection", "deselectAll", "selectAll", "selectHierarchy", "hideSelection", "showSelection", "showLastHidden", "hideUnselected",
    ];
    const NO_PREFIX: &[&str] = &["frame", "toggle", "shade", "layout", "menuSet", "symmetry", "smoothO", "smoothC", "hud", "select", "to", "show", "snap"];
    !NO.contains(&id) && !NO_PREFIX.iter().any(|p| id.starts_with(p) && id[p.len()..].starts_with(|c: char| c.is_uppercase())) && !matches!(id, "graphEditor" | "dopeSheet" | "hypershade" | "contentBrowser" | "renderView" | "renderSettings" | "scriptEditor" | "uvEditor" | "preferences" | "hotkeyEditor" | "hotkeyList" | "shelfEditor" | "componentEditor" | "connectionEditor" | "hypergraph" | "hypergraphConnections" | "playblast" | "projectWindow" | "humanIK")
}

pub fn hotkey_label(id: &str) -> &'static str {
    ACTIONS.iter().find(|a| a.0 == id).map(|a| a.2).unwrap_or("")
}

/// Maya's echoed creation command for a primitive (all defaults spelled out).
fn primitive_mel(ty: &str, history: bool) -> String {
    let g = GEN_INFO.iter().find(|g| g.ty == ty).unwrap();
    let mut s = String::from(ty);
    for (short, long) in g.short {
        if let Some(v) = g.params.iter().find(|p| p.0 == *long) {
            if !s.contains(&format!(" -{short} ")) && !g.short.iter().take_while(|x| x.0 != *short).any(|x| x.1 == *long) {
                s += &format!(" -{short} {}", inca_core::math::fmt_num_long(v.1));
            }
        }
    }
    s += &format!(" -ch {};", history as i32);
    s
}

/// Publish the Channel Box picks of the selected node on its container.
fn publish_attributes_mel(app: &IncaApp) -> Option<String> {
    let Some(id) = app.s.lead() else {
        return Some("warning \"Select a node inside a container.\";".into());
    };
    let Some(container) = app.s.container_of(id) else {
        return Some("warning \"Select a node inside a container.\";".into());
    };
    if app.panels.cb_sel.is_empty() {
        return Some("warning \"Select channels in the Channel Box first.\";".into());
    }
    let node = app.s.name_of(id);
    let container = app.s.name_of(&container);
    let mut src = String::new();
    for ch in &app.panels.cb_sel {
        src.push_str(&format!("container -e -ba {node}.{ch} {ch} {container};\n"));
    }
    Some(src)
}

/// MEL for an action, if it is a scripted one.
/// Attach to Motion Path: the selected objects follow the curve selected last.
fn motion_path_mel(app: &IncaApp) -> Option<String> {
    let curve = app.s.sel.iter().rev().find(|i| app.s.node(i).is_some_and(|n| matches!(n.shape, inca_core::scene::Shape::Curve(_))))?;
    let objs: Vec<String> = app.s.sel.iter().filter(|i| *i != curve).map(|i| app.s.name_of(i)).collect();
    if objs.is_empty() {
        return None;
    }
    let f = crate::options::get(app, "attachToMotionPath", "follow") as i64;
    Some(format!("pathAnimation -c {} -f {f} -fa x -ua y {};", app.s.name_of(curve), objs.join(" ")))
}

/// Graph-capable nodes selected in the Hypershade/Hypergraph, normalized to their actual ids.
fn hypershade_selection(app: &IncaApp) -> std::collections::HashSet<String> {
    let mut ids = app.windows_state.hs.graph_sel.clone();
    // The work-area selection is authoritative; the AE/browser lead only supplies
    // a target when nothing is selected in the graph or the scene.
    if ids.is_empty() && app.s.sel.is_empty() {
        if let Some(id) = &app.snode_sel {
            ids.insert(id.clone());
        }
        if let Some(id) = &app.windows_state.hs_selected {
            ids.insert(id.clone());
        }
    }
    ids.retain(|id| {
        let base = id.strip_prefix("sg:").unwrap_or(id);
        let base = app.s.shading_group_material(base).unwrap_or_else(|| base.to_string());
        app.s.is_shading(&base) || app.s.is_shading_engine(&base) || crate::hypershade::is_graph_dag(app, &base)
    });
    ids
}

/// Maya's `performBridgeOrFill`: selected edges that form one border loop (or sit on one) fill the hole instead of bridging.
fn bridge_fills_hole(app: &IncaApp) -> bool {
    let s = &app.s;
    if s.comp_mode != Some(CompMode::Edge) {
        return false;
    }
    let mut chosen: Option<(String, Vec<(u32, u32)>)> = None;
    for id in s.hilite() {
        let edges: Vec<(u32, u32)> = s.comp_sel(&id).e.iter().copied().collect();
        if edges.is_empty() {
            continue;
        }
        if chosen.is_some() {
            return false;
        }
        chosen = Some((id, edges));
    }
    let Some((id, edges)) = chosen else { return false };
    let Some(mesh) = s.node(&id).and_then(|n| n.mesh()).map(|m| &m.mesh) else { return false };
    let topo = mesh.topo();
    for &(a, b) in &edges {
        let Some(e) = topo.edge(a, b) else { return false };
        if topo.edge_faces[e].len() != 1 {
            return false;
        }
    }
    if edges.len() == 1 {
        return true;
    }
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(a, b) in &edges {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    if adj.values().any(|n| n.len() != 2) {
        return false;
    }
    let Some(&start) = adj.keys().next() else { return false };
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(v) = stack.pop() {
        if seen.insert(v) {
            stack.extend(adj[&v].iter().copied());
        }
    }
    seen.len() == adj.len()
}

pub fn mel_for(app: &IncaApp, id: &str) -> Option<String> {
    if GEN_INFO.iter().any(|g| g.ty == id) {
        return Some(primitive_mel(id, app.history_on));
    }
    if LIGHT_TYPES.iter().any(|l| l.0 == id) {
        return Some(format!("{id};"));
    }
    let ch = app.history_on as i32;
    let opt = |a: &str, k: &str| crate::options::get(app, a, k);
    let f = inca_core::math::fmt_num_long;
    Some(
        match id {
            "nurbsCircle" => format!("circle -c 0 0 0 -nr 0 1 0 -sw 360 -r 1 -d 3 -s 8 -ch {ch};"),
            "nurbsSquare" => "nurbsSquare -nr 0 1 0 -c 0 0 0 -sl1 1 -sl2 1;".into(),
            "createCamera" => "camera;".into(),
            "createCameraAim" => "string $c[] = `camera`; move 0 0 10 $c[0]; string $a[] = `spaceLocator -n camera1_aim`; aimConstraint -aim 0 0 -1 -u 0 1 0 $a[0] $c[0]; select -r $c[0];".into(),
            "createType" => format!("polyType -t \"{}\" -fs {} -d {};", app.type_text.replace('"', "\\\""), f(opt("createType", "fontSize")), f(opt("createType", "depth"))),
            "instance" => "instance;".into(),
            "createLocator" => "spaceLocator -p 0 0 0;".into(),
            "createEmptyGroup" => "group -em;".into(),
            "deleteSel" => {
                if hypershade_selection(app).is_empty() {
                    "delete;".into()
                } else {
                    return None;
                }
            }
            "deleteHistory" => "delete -ch;".into(),
            "deleteAllHistory" => "delete -all -ch;".into(),
            "deleteChannels" => "delete -c;".into(),
            "duplicate" => "duplicate -rr;".into(),
            "duplicateHistory" => "duplicate -rr -un;".into(),
            "group" => if opt("group", "pivot") == 0.0 { "group; xform -cp;".into() } else { "group;".into() },
            "ungroup" => return ungroup_mel(app),
            "createContainer" => "container;".into(),
            "publishAttributes" => return publish_attributes_mel(app),
            "parent" => "parent;".into(),
            "unparent" => "parent -w;".into(),
            "resetTransformations" => "makeIdentity;".into(),
            "freezeTransformations" => "makeIdentity -apply true -t 1 -r 1 -s 1 -n 0 -pn 1;".into(),
            "centerPivot" => "xform -cp;".into(),
            "convertNurbsToPoly" => "nurbsToPoly -f 3 -pt 1;".into(),
            "hideSelection" => "hide;".into(),
            "showSelection" => "showHidden;".into(),
            "showAll" => "showHidden -all;".into(),
            "combine" => format!("polyUnite -ch {ch};"),
            "separate" => "polySeparate;".into(),
            "booleanUnion" => "polyCBoolOp -op 1;".into(),
            "booleanDifference" => "polyCBoolOp -op 2;".into(),
            "booleanIntersection" => "polyCBoolOp -op 3;".into(),
            "smooth" => format!("polySmooth -dv {} -ch {ch};", opt("smooth", "divisions") as i64),
            "triangulate" => "polyTriangulate;".into(),
            "quadrangulate" => "polyQuad -a 30;".into(),
            "mirror" => format!("polyMirrorFace -ma {} -p 0 -mm {} -mt {};", opt("mirror", "axis") as i64, opt("mirror", "merge") as i64, f(opt("mirror", "threshold"))),
            "fillHole" => "polyCloseBorder;".into(),
            "addDivisions" => format!("polySubdivideFacet -dv {};", opt("addDivisions", "divisions") as i64),
            "extrude" => match app.s.comp_mode {
                Some(CompMode::Edge) => "polyExtrudeEdge -off 0.5;".into(),
                _ => format!("polyExtrudeFacet -thickness {} -ltz 0 -off {} -d {} -kft {} -ch {ch};", f(opt("extrude", "thickness")), f(opt("extrude", "offset")), opt("extrude", "divisions").max(1.0) as i64, opt("extrude", "keepFacesTogether") as i64),
            },
            "bridge" => {
                if bridge_fills_hole(app) {
                    "polyCloseBorder;".into()
                } else {
                    format!(
                        "polyBridgeEdge -dv {} -ctp {} -d {} -sd {} -td {} -twt {} -tp {} -sma {};",
                        opt("bridge", "divisions") as i64,
                        opt("bridge", "curveType") as i64,
                        opt("bridge", "direction") as i64,
                        opt("bridge", "sourceDirection") as i64,
                        opt("bridge", "targetDirection") as i64,
                        f(opt("bridge", "twist")),
                        f(opt("bridge", "taper")),
                        f(opt("bridge", "smoothingAngle")),
                    )
                }
            }
            "bevel" => format!(
                // Maya's Bevel tool settings don't expose these; the Marking Menu hardcodes them.
                "polyBevel -offsetAsFraction 1 -forceParallel 0 -offset 0.2 -f {} -segments {} -depth {} -mitering {} -miterAlong {} -chamfer {} -angleTolerance 180 -subdivideNgons 1 -mergeVertices 1 -mergeVertexTolerance 0.0001 -smoothingAngle 30 -worldSpace 1 -ch {ch};",
                f(opt("bevel", "fraction")),
                opt("bevel", "segments") as i64,
                f(opt("bevel", "depth")),
                opt("bevel", "mitering") as i64,
                opt("bevel", "miterAlong") as i64,
                opt("bevel", "chamfer") as i64
            ),
            "smoothBind" => format!("skinCluster -tsb -mi {};", opt("smoothBind", "maxInfluences") as i64),
            "insertJoint" => "insertJoint;".into(),
            "mirrorJoint" => format!("mirrorJoint -{} -mb -sr \"left\" \"right\";", ["myz", "mxz", "mxy"][(opt("mirrorJoint", "axis") as usize).min(2)]),
            "orientJoint" => "joint -e -oj xyz -sao yup -ch;".into(),
            "unbindSkin" => "skinCluster -e -ub;".into(),
            "createCluster" => "cluster;".into(),
            "softModDeformer" => format!("softMod -fr {};", f(opt("softModDeformer", "falloffRadius"))),
            "createLattice" => format!("lattice -dv {} {} {} -oc true;", opt("createLattice", "s") as i64, opt("createLattice", "t") as i64, opt("createLattice", "u") as i64),
            "blendShape" => "blendShape;".into(),
            "deleteDeformers" => "deleteDeformers;".into(),
            "poleVectorConstraint" => "poleVectorConstraint;".into(),
            "removeConstraints" => "removeConstraints;".into(),
            "attachToMotionPath" => return motion_path_mel(app),
            "createEmitter" => "emitter -type omni -r 100 -spd 1;".into(),
            "createDirectionalEmitter" => "emitter -type directional -r 100 -spd 3 -dx 0 -dy 1 -dz 0;".into(),
            "emitFromObject" => "emitter -type surface -r 200 -spd 0.5;".into(),
            "gravityField" => "gravity -m 9.8;".into(),
            "dragField" => "drag -m 0.5;".into(),
            "turbulenceField" => "turbulence -m 2;".into(),
            "radialField" => "radial -m 5 -mxd 5;".into(),
            "vortexField" => "vortex -m 5;".into(),
            "airField" => "air -m 4 -dx 1;".into(),
            "createParticles" => {
                let (n, sp, y) = (opt("createParticles", "count").max(1.0), opt("createParticles", "spacing").max(0.01), opt("createParticles", "height"));
                let h = (n - 1.0) * sp / 2.0;
                format!("particle -ll {} {} {} -ur {} {} {} -grs {} -c 1;", f(-h), f(y), f(-h), f(h), f(y), f(h), f(sp))
            }
            "affectSelected" => {
                let field = app.s.sel.iter().rev().find(|i| app.s.node(i).is_some_and(|n| n.kind == "field"))?;
                let objs: Vec<String> = app.s.sel.iter().filter(|i| *i != field && app.s.node(i).is_some_and(|n| n.kind == "emitter" || n.extra.get("rigidBody").is_some())).map(|i| app.s.name_of(i)).collect();
                if objs.is_empty() {
                    return None;
                }
                format!("connectDynamic -f {} {};", app.s.name_of(field), objs.join(" "))
            }
            "removeRigidBody" => "deleteRigidBody;".into(),
            "createActiveRigidBody" => "rigidBody -active -m 1 -b 0.6;".into(),
            "createPassiveRigidBody" => "rigidBody -passive;".into(),
            "createFire" => "fireEffect;".into(),
            "createSmoke" => "smokeEffect;".into(),
            "bendDeformer" => "nonLinear -type bend -curvature 0.5;".into(),
            "twistDeformer" => "nonLinear -type twist -endAngle 90;".into(),
            "flareDeformer" => "nonLinear -type flare -endFlareX 1.5 -endFlareZ 1.5;".into(),
            "sineDeformer" => "nonLinear -type sine -amplitude 0.2;".into(),
            "squashDeformer" => "nonLinear -type squash -factor -0.3;".into(),
            "waveDeformer" => "nonLinear -type wave -amplitude 0.1;".into(),
            "parentConstraint" => "parentConstraint -mo;".into(),
            "pointConstraint" => "pointConstraint -mo;".into(),
            "orientConstraint" => "orientConstraint -mo;".into(),
            "scaleConstraint" => "scaleConstraint -mo;".into(),
            "aimConstraint" => "aimConstraint;".into(),
            "insertEdgeLoop" => "polySplitRing -wt 0.5;".into(),
            "cleanup" => "polyCleanup;".into(),
            "collapse" => if app.s.comp_mode == Some(inca_core::scene::CompMode::Face) { "polyCollapseFacet;" } else { "polyCollapseEdge;" }.into(),
            "connect" => "polyConnectComponents;".into(),
            "chamferVertex" => format!("polyChamferVtx -w {};", f(opt("chamferVertex", "width"))),
            "curveFromEdges" => "polyToCurve -form 2 -degree 1;".into(),
            "softHardAngle" => "polySoftEdge -a 30;".into(),
            "merge" => format!("polyMergeVertex -d {};", f(opt("merge", "threshold"))),
            "poke" => "polyPoke;".into(),
            "deleteEdgeVertex" => match app.s.comp_mode {
                Some(inca_core::scene::CompMode::Vertex) => "polyDelVertex;".into(),
                Some(inca_core::scene::CompMode::Face) => "polyDelFacet;".into(),
                Some(inca_core::scene::CompMode::Edge) => "polyDelEdge -cv true;".into(),
                None => "delete;".into(),
            },
            "extract" => "polyChipOff -dup 0;".into(),
            "duplicateFaces" => "polyChipOff -dup 1;".into(),
            "reverseNormals" => "polyNormal;".into(),
            "softenEdge" => "polySoftEdge -a 180;".into(),
            "hardenEdge" => "polySoftEdge -a 0;".into(),
            "planarMap" => format!("polyProjection -t planar -md {};", ["x", "y", "z"][(opt("planarMap", "axis") as usize).min(2)]),
            "cylindricalMap" => "polyProjection -t cylindrical;".into(),
            "sphericalMap" => "polyProjection -t spherical;".into(),
            "automaticMap" => "polyProjection -t automatic;".into(),
            "revolve" => format!("revolve -ax {} -ssw {} -esw {} -s {} -ch {ch};", opt("revolve", "axis") as i64, f(opt("revolve", "startSweep")), f(opt("revolve", "endSweep")), opt("revolve", "sections") as i64),
            "loft" => format!("loft -ch {ch};"),
            "extrudeCurve" => format!("extrude -ch {ch};"),
            "planarSurface" => format!("planarSrf -ch {ch};"),
            "rebuildCurve" => "rebuildCurve -s 4 -d 3;".into(),
            "reverseCurve" => "reverseCurve;".into(),
            "setKey" if app.panels.cb_sync_timeline && !app.panels.cb_pick.is_empty() => {
                let mut m = String::new();
                for p in &app.panels.cb_pick {
                    for t in &p.targets {
                        if matches!(t, inca_core::scene::NodeRef::Dag(_)) {
                            m.push_str(&format!("setKeyframe -at {} {};\n", p.attr, app.s.ref_name(t)));
                        }
                    }
                }
                m
            }
            "setKey" => "setKeyframe;".into(),
            "keyTranslate" => "setKeyframe -at translate;".into(),
            "keyRotate" => "setKeyframe -at rotate;".into(),
            "keyScale" => "setKeyframe -at scale;".into(),
            "matchTranslation" => "matchTransform -pos;".into(),
            "matchRotation" => "matchTransform -rot;".into(),
            "matchAll" => "matchTransform;".into(),
            "deleteKeysCurrent" => format!("cutKey -t {};", inca_core::math::fmt_num_long(app.s.time.current)),
            "assignNew_lambert" => "string $m = `shadingNode -asShader lambert`; hyperShade -assign $m;".into(),
            "assignNew_blinn" => "string $m = `shadingNode -asShader blinn`; hyperShade -assign $m;".into(),
            "assignNew_phong" => "string $m = `shadingNode -asShader phong`; hyperShade -assign $m;".into(),
            "assignNew_standardSurface" => "string $m = `shadingNode -asShader standardSurface`; hyperShade -assign $m;".into(),
            "assignNew_surfaceShader" => "string $m = `shadingNode -asShader surfaceShader`; hyperShade -assign $m;".into(),
            _ => return None,
        },
    )
    .map(|m| {
        // key translate/rotate/scale expand to the three channels
        m.replace("setKeyframe -at translate;", "setKeyframe -at translateX -at translateY -at translateZ;")
            .replace("setKeyframe -at rotate;", "setKeyframe -at rotateX -at rotateY -at rotateZ;")
            .replace("setKeyframe -at scale;", "setKeyframe -at scaleX -at scaleY -at scaleZ;")
    })
}

fn ungroup_mel(app: &IncaApp) -> Option<String> {
    let groups: Vec<String> = app.s.sel.iter().filter(|i| app.s.node(i).is_some_and(|n| n.kind == "group")).map(|i| app.s.name_of(i)).collect();
    if groups.is_empty() {
        return None;
    }
    // ungroup = parent the children one level up, then delete the group
    let mut m = String::new();
    for g in groups {
        m += &format!("string $c[] = `listRelatives -c {g}`; string $p[] = `listRelatives -p {g}`; if (size($p)) {{ for ($x in $c) parent $x $p[0]; }} else {{ for ($x in $c) parent -w $x; }} delete {g};\n");
    }
    Some(m)
}

/// Clear the scene for File > New Scene; the caller has already handled unsaved changes.
pub(crate) fn new_scene(app: &mut IncaApp) {
    app.s.checkpoint("new scene");
    app.s.reset();
    // the startup cameras/materials touch the scene; a new file is clean
    app.s.modified = false;
    app.echo("file -f -new;");
    app.smooth_cache.clear();
    app.windows_state.hs.reset_work_tabs();
    app.reset_camera_names();
    app.clear_view_history();
}

/// Open a scene after the file dialog's Open button, asking to save first.
pub(crate) fn open_scene_with_confirm(app: &mut IncaApp, path: std::path::PathBuf) {
    if app.s.modified && app.test.is_none() {
        app.panels.pending_scene = Some(crate::panels::PendingScene::Open(path));
    } else {
        app.open_path(&path);
    }
}

/// Undo/redo keeps the active tool and Show Manipulator live; only a show whose history node
/// was removed by the scene restore is closed.
fn prune_stale_shows(app: &mut IncaApp) {
    if let Some(t) = app.polycut_manip.clone() {
        if !app.s.history_meta(&t.0, t.1).is_some_and(|h| h.ty == "polyCut") {
            app.end_polycut();
            if app.manip_node.as_ref() == Some(&t) {
                app.manip_node = None;
            }
        }
    }
    if let Some(t) = app.extrude_manip.clone() {
        if !app.s.history_meta(&t.0, t.1).is_some_and(|h| h.ty == "polyExtrudeFace") {
            app.end_extrude();
            if app.manip_node.as_ref() == Some(&t) {
                app.manip_node = None;
            }
        }
    }
    if app.inview.as_ref().is_some_and(|t| app.s.history_meta(&t.0, t.1).is_none()) {
        app.inview = None;
    }
    if app.manip_node.as_ref().is_some_and(|t| app.s.history_meta(&t.0, t.1).is_none()) {
        app.manip_node = None;
    }
}

/// Actions that aren't plain MEL.
pub fn builtin(app: &mut IncaApp, id: &str) {
    let vp = app.active_vp;
    match id {
        "undo" => {
            // While a Multi-Cut is in progress, Ctrl+Z removes its last point instead of undoing
            // the tool activation. Once the cut is committed it falls through to the scene undo.
            if app.tool == Tool::MultiCut && !app.mesh_tool.cut.is_empty() {
                app.mesh_tool.cut.pop();
                app.mesh_tool.cut_cams.pop();
                if app.mesh_tool.cut.is_empty() {
                    app.mesh_tool.clear_cut();
                }
                app.echo("undo;");
                app.last_result = "// Undo: Multi-Cut point".into();
                return;
            }
            let cameras = app.view_cameras();
            match app.s.undo() {
                Some(l) => {
                    app.restore_view_cameras(cameras);
                    app.echo("undo;");
                    app.last_result = format!("// Undo: {l}");
                    app.smooth_cache.clear();
                    app.sync_camera_names();
                }
                None => app.last_result = "// Warning: There are no more commands to undo.".into(),
            }
            prune_stale_shows(app);
        }
        "redo" => {
            let cameras = app.view_cameras();
            match app.s.redo() {
                Some(l) => {
                    app.restore_view_cameras(cameras);
                    app.echo("redo;");
                    app.last_result = format!("// Redo: {l}");
                    app.smooth_cache.clear();
                    app.sync_camera_names();
                }
                None => app.last_result = "// Warning: There are no more commands to redo.".into(),
            }
            prune_stale_shows(app);
        }
        "repeatLast" => {
            if let Some(a) = app.last_action.clone() {
                app.action(&a);
            }
        }
        "newScene" => {
            if app.s.modified && app.test.is_none() {
                app.panels.pending_scene = Some(crate::panels::PendingScene::New);
            } else {
                new_scene(app);
            }
        }
        "openScene" => crate::file_dialog::request_open_scene(app),
        "saveScene" if app.prefs.incremental_save && app.s.file.is_some() => crate::project::increment_and_save(app),
        "saveScene" => {
            if let Some(p) = app.s.file.clone() {
                crate::project::save_to(app, std::path::Path::new(&p));
            } else {
                crate::file_dialog::request_save_scene(app);
            }
        }
        "saveSceneAs" => crate::file_dialog::request_save_scene(app),
        "incrementAndSave" => crate::project::increment_and_save(app),
        "revertScene" => crate::project::revert(app),
        "projectWindow" => crate::project::open_project_window(app),
        "setProject" => crate::file_dialog::request_set_project(app),
        "importFile" => crate::file_dialog::request_import(app),
        "exportAll" | "exportSelection" => crate::file_dialog::request_export(app, id == "exportSelection"),
        "quit" => {
            if app.prefs.confirm_quit && app.s.modified {
                app.panels.quit_confirm = true;
            } else {
                app.panels.quit = true;
            }
        }
        "cut" => {
            app.action("copy");
            app.action("deleteSel");
        }
        "copyKeys" => {
            if app.win.graph_editor && !app.windows_state.ge_keys.is_empty() {
                crate::windows::copy_selected_keys(app);
            } else {
                let ks = app.s.anim_key_times(&app.s.sel);
                if let (Some(a), Some(b)) = (ks.first().copied(), ks.last().copied()) {
                    crate::timeline::copy_keys(app, a, b);
                    app.windows_state.key_clip_kind = crate::windows::KeyClipKind::Timeline;
                    app.windows_state.key_clipboard_marker = true;
                    let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
                    app.help = format!("Copied {n} timeline key{}", if n == 1 { "" } else { "s" });
                }
            }
        }
        "pasteKeys" => {
            let kind = app.windows_state.key_clip_kind;
            if kind == crate::windows::KeyClipKind::Graph && !app.windows_state.ge_clipboard.is_empty() {
                crate::windows::paste_keys(app);
            } else if kind == crate::windows::KeyClipKind::Timeline && !app.key_clip.is_empty() {
                let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
                crate::timeline::paste_keys(app);
                app.help = format!("Pasted {n} timeline key{}", if n == 1 { "" } else { "s" });
            } else if app.win.graph_editor && !app.windows_state.ge_keys.is_empty() && !app.windows_state.ge_clipboard.is_empty() {
                crate::windows::paste_keys(app);
            } else {
                let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
                crate::timeline::paste_keys(app);
                app.help = format!("Pasted {n} timeline key{}", if n == 1 { "" } else { "s" });
            }
        }
        "bakeKeys" => crate::edit_cmds::bake(app),
        "createGhost" => crate::anim_extras::ghost(app),
        "unghostSelected" => crate::anim_extras::unghost_selected(app),
        "toggleGhosts" => crate::anim_extras::toggle_ghosts(app),
        "dynamicsReset" => {
            app.s.reset_dynamics();
            let t = app.s.time.start;
            app.s.set_time(t);
            app.echo(format!("currentTime {t};"));
        }
        "unghostAll" => crate::anim_extras::unghost(app),
        "motionTrail" => crate::anim_extras::motion_trail(app),
        "playblast" => app.playblast.open = true,
        "deleteAllLights" => crate::edit_cmds::delete_by_type(app, "light"),
        "deleteAllCameras" => crate::edit_cmds::delete_by_type(app, "camera"),
        "deleteAllCurves" => crate::edit_cmds::delete_by_type(app, "curve"),
        "duplicateSpecial" => {
            let o = app.dup_opts.clone();
            crate::edit_cmds::duplicate_special(app, &o);
        }
        "duplicateSpecialOptions" => app.dup_special_open = true,
        "duplicateWithTransform" => crate::edit_cmds::duplicate_with_transform(app),
        "searchReplace" => crate::edit_cmds::ask(app, crate::edit_cmds::PromptKind::SearchFor),
        "prefixHierarchy" => {
            if app.s.sel.is_empty() {
                app.last_result = "// Warning: Nothing selected".into();
            } else {
                crate::edit_cmds::ask(app, crate::edit_cmds::PromptKind::Prefix);
            }
        }
        "selectByName" => crate::edit_cmds::ask(app, crate::edit_cmds::PromptKind::SelectByName),
        "selectAllGeometry" => crate::edit_cmds::select_by_type(app, "geometry"),
        "selectAllLights" => crate::edit_cmds::select_by_type(app, "light"),
        "selectAllCameras" => crate::edit_cmds::select_by_type(app, "camera"),
        "selectAllCurves" => crate::edit_cmds::select_by_type(app, "curve"),
        "selectSimilar" => crate::edit_cmds::select_similar(app),
        "insertEdgeLoopTool" => app.set_tool(Tool::EdgeLoop),
        "multiCutTool" => app.set_tool(Tool::MultiCut),
        "targetWeldTool" => app.set_tool(Tool::TargetWeld),
        "quadDrawTool" => app.set_tool(Tool::QuadDraw),
        "sculptTool" | "smoothSculptTool" | "relaxSculptTool" | "grabSculptTool" | "pinchSculptTool" | "flattenSculptTool" | "inflateSculptTool" => {
            let b = id.trim_end_matches("SculptTool").trim_end_matches("Tool");
            app.mesh_opts.brush = crate::mesh_tools::BRUSHES.iter().position(|x| *x == b).unwrap_or(0);
            app.set_tool(Tool::Sculpt);
            app.right_tab = crate::app::RightTab::ToolSettings;
            app.show_right = true;
        }
        "makeLive" => crate::mesh_tools::make_live(app),
        "uvEditor" => crate::uv_editor::open(app),
        "softSelect" => {
            app.soft.on = !app.soft.on;
            app.help = format!("Soft Select: {}", if app.soft.on { "ON" } else { "OFF" });
        }
        "symmetryOff" => app.symmetry = 0,
        "symmetryObjectX" => app.symmetry = 1,
        "symmetryWorldX" => app.symmetry = 2,
        "symmetryWorldY" => app.symmetry = 3,
        "symmetryWorldZ" => app.symmetry = 4,
        "componentTypeCycle" => {
            use inca_core::scene::CompMode;
            let next = match app.s.comp_mode {
                Some(CompMode::Vertex) => CompMode::Edge,
                Some(CompMode::Edge) => CompMode::Face,
                _ => CompMode::Vertex,
            };
            app.set_comp_mode(Some(next));
        }
        "pencilCurveTool" => app.set_tool(Tool::Pencil),
        "openCloseCurve" => {
            let mel: String = app
                .s
                .sel
                .iter()
                .filter_map(|i| match &app.s.node(i)?.shape {
                    inca_core::scene::Shape::Curve(c) => Some(format!("{} {};\n", if c.form == "periodic" { "openCurve" } else { "closeCurve" }, app.s.name_of(i))),
                    _ => None,
                })
                .collect();
            if mel.is_empty() {
                app.last_result = "// Warning: Select a curve".into();
            } else {
                let _ = app.run_mel("open/close", &mel);
            }
        }
        "showLastHidden" => crate::edit_cmds::show_last_hidden(app),
        "hideUnselected" => crate::edit_cmds::hide_unselected(app),
        "hideAllLights" => crate::edit_cmds::show_type(app, "light", false),
        "hideAllCameras" => crate::edit_cmds::show_type(app, "camera", false),
        "hideAllGeometry" => crate::edit_cmds::show_type(app, "geometry", false),
        "showAllLights" => crate::edit_cmds::show_type(app, "light", true),
        "showAllCameras" => crate::edit_cmds::show_type(app, "camera", true),
        "showAllGeometry" => crate::edit_cmds::show_type(app, "geometry", true),
        "templateSel" => crate::edit_cmds::template(app, true, false),
        "untemplateSel" => crate::edit_cmds::template(app, false, false),
        "untemplateAll" => crate::edit_cmds::template(app, false, true),
        "toggleNormals" => crate::edit_cmds::toggle_overlay(app, crate::edit_cmds::MeshOverlay::Normals),
        "toggleBorderEdges" => crate::edit_cmds::toggle_overlay(app, crate::edit_cmds::MeshOverlay::BorderEdges),
        "toggleSoftHardEdges" => crate::edit_cmds::toggle_overlay(app, crate::edit_cmds::MeshOverlay::SoftHardEdges),
        "hudPolyCount" => app.hud.poly_count = !app.hud.poly_count,
        "hudFrameRate" => app.hud.fps = !app.hud.fps,
        "hudCurrentFrame" => app.hud.frame = !app.hud.frame,
        "hudCameraNames" => app.hud.cam_names = !app.hud.cam_names,
        "hudViewAxis" => app.hud.view_axis = !app.hud.view_axis,
        "frameSelectedAll" | "frameAllAll" => {
            // JS `frameSelection`: frame the selected components/objects, and fall back to the
            // whole scene when the selection box is empty (`frameSelection` -> `frameAll`)
            let b = if id == "frameAllAll" {
                viewport::scene_bbox(&app.s)
            } else {
                let sb = viewport::selection_bbox(&app.s);
                if sb.is_empty() { viewport::scene_bbox(&app.s) } else { sb }
            };
            for v in 0..app.vps.len() {
                let r = app.vps[v].rect;
                let aspect = if r.height() > 1.0 { (r.width() / r.height()) as f64 } else { 1.5 };
                let cam = app.vps[v].camera.clone();
                app.push_view_change(v);
                viewport::frame_box(&mut app.s, &cam, &b, aspect);
            }
        }
        "addAttribute" => app.add_attr = Some(crate::edit_cmds::AddAttr { name: String::new(), ty: 0, default: 0.0 }),
        "copy" => {
            if app.win.graph_editor && !app.windows_state.ge_keys.is_empty() {
                crate::windows::copy_selected_keys(app);
            } else {
                let data: Vec<serde_json::Value> = app.s.sel.iter().flat_map(|i| app.s.subtree(i)).map(|i| app.s.serialize_node(&i)).collect();
                let n = data.len();
                app.clipboard = Some(serde_json::Value::Array(data));
                app.windows_state.key_clip_kind = crate::windows::KeyClipKind::None;
                app.windows_state.key_clipboard_marker = true;
                app.help = format!("Copied {n} object{}", if n == 1 { "" } else { "s" });
            }
        }
        "paste" => {
            let kind = app.windows_state.key_clip_kind;
            if kind == crate::windows::KeyClipKind::Graph && !app.windows_state.ge_clipboard.is_empty() {
                crate::windows::paste_keys(app);
            } else if kind == crate::windows::KeyClipKind::Timeline && !app.key_clip.is_empty() {
                let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
                crate::timeline::paste_keys(app);
                app.help = format!("Pasted {n} timeline key{}", if n == 1 { "" } else { "s" });
            } else if let Some(serde_json::Value::Array(list)) = app.clipboard.clone() {
                app.s.checkpoint("paste");
                let mut map = std::collections::HashMap::new();
                let mut made = vec![];
                for d in list {
                    let parent = d["parent"].as_str().and_then(|p| map.get(p).cloned());
                    let nid = app.s.deserialize_node(&d, parent.as_deref(), true);
                    map.insert(d["id"].as_str().unwrap_or("").to_string(), nid.clone());
                    if parent.is_none() {
                        made.push(nid);
                    }
                }
                let n = made.len();
                app.s.select(&made, SelMode::Replace);
                app.help = format!("Pasted {n} object{}", if n == 1 { "" } else { "s" });
            }
        }
        "renameSel" => {
            if let Some(l) = app.s.lead() {
                app.win.rename = Some(app.s.name_of(l));
            }
        }
        "selectAll" => {
            app.s.checkpoint_selection("select");
            if app.s.comp_editing() {
                selection::all_components(&mut app.s, false);
            } else {
                let _ = app.exec_mel("select -all;", true);
            }
        }
        "deselectAll" => {
            // JS `deselectAll` in component mode clears the active component type, not the others
            if app.s.comp_editing() {
                if app.s.hilite().iter().any(|id| !app.s.comp_sel_active(id).is_empty()) {
                    app.s.checkpoint_selection("select");
                    for id in app.s.hilite() {
                        app.s.clear_active_comp(&id);
                    }
                    app.s.rev += 1;
                }
            } else if !app.s.sel.is_empty() {
                app.s.checkpoint_selection("select");
                app.select_names(&[], SelMode::Replace);
            }
        }
        "selectHierarchy" => {
            let all: Vec<String> = app.s.sel.iter().flat_map(|i| app.s.subtree(i)).collect();
            if !all.is_empty() {
                app.s.checkpoint_selection("select");
                app.select_names(&all, SelMode::Replace);
            }
        }
        "invertSelection" => {
            app.s.checkpoint_selection("select");
            if app.s.comp_editing() {
                selection::all_components(&mut app.s, true);
            } else {
                let inv: Vec<String> = app.s.roots.iter().filter(|r| !app.s.sel.contains(r) && !app.s.node(r).unwrap().startup()).cloned().collect();
                app.select_names(&inv, SelMode::Replace);
            }
        }
        "objectMode" => {
            let m = match app.s.comp_mode {
                Some(c) => {
                    // F8 remembers the component mode it is leaving (even if set by MEL).
                    app.last_comp_mode = c;
                    None
                }
                None => Some(app.last_comp_mode),
            };
            app.set_comp_mode(m);
        }
        "vertexMode" => app.set_comp_mode(Some(CompMode::Vertex)),
        "edgeMode" => app.set_comp_mode(Some(CompMode::Edge)),
        "faceMode" => app.set_comp_mode(Some(CompMode::Face)),
        "uvMode" => {
            app.set_comp_mode(Some(CompMode::Vertex));
            app.uv_mode = true;
            app.uv_editor.open = true;
            app.echo("selectType -puv 1;");
        }
        "growSelection" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::grow(&mut app.s, false);
            }
            app.echo("GrowPolygonSelectionRegion;");
        }
        "shrinkSelection" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::grow(&mut app.s, true);
            }
            app.echo("ShrinkPolygonSelectionRegion;");
        }
        "selectEdgeLoop" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::loops(&mut app.s, false);
            }
            app.echo("SelectEdgeLoopSp;");
        }
        "selectEdgeRing" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::loops(&mut app.s, true);
            }
            app.echo("SelectEdgeRingSp;");
        }
        "selectBorder" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::border(&mut app.s);
            }
            app.echo("SelectPolygonSelectionBoundary;");
        }
        "toVertices" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::convert(&mut app.s, CompMode::Vertex);
            }
            app.echo("ConvertSelectionToVertices;");
        }
        "toEdges" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::convert(&mut app.s, CompMode::Edge);
            }
            app.echo("ConvertSelectionToEdges;");
        }
        "toFaces" => {
            if app.s.comp_editing() {
                app.s.checkpoint_selection("select");
                selection::convert(&mut app.s, CompMode::Face);
            }
            app.echo("ConvertSelectionToFaces;");
        }
        "selectTool" => app.set_tool(Tool::Select),
        "moveTool" => app.set_tool(Tool::Move),
        "rotateTool" => app.set_tool(Tool::Rotate),
        "scaleTool" => app.set_tool(Tool::Scale),
        "lastToolUsed" => app.set_tool(app.last_tool),
        "manipulatorTool" => app.show_manipulator(),
        "cvCurveTool" => app.set_tool(Tool::CvCurve),
        "epCurveTool" => app.set_tool(Tool::EpCurve),
        "arcTool" => app.set_tool(Tool::Arc),
        "createPolygonTool" => app.set_tool(Tool::Polygon),
        "ikHandleTool" => app.set_tool(Tool::IkHandle),
        "distanceTool" => app.set_tool(Tool::Distance),
        "gettingStarted" | "mouseHelp" => app.win.help = true,
        "latticePointTool" => app.set_tool(Tool::LatticePoint),
        "paintWeights" => app.set_tool(Tool::PaintWeights),
        "setDrivenKeyWindow" => app.win.sdk = true,
        "humanIK" => app.win.hik = true,
        "hikCreateSkeleton" => {
            crate::hik_ui::create_skeleton(app);
            app.win.hik = true;
        }
        "hikDefineCharacter" => {
            crate::hik_ui::define_from_selection(app);
            app.win.hik = true;
        }
        "hikCreateControlRig" => crate::hik_ui::create_control_rig(app),
        "hikBakeCharacter" => crate::hik_ui::bake(app),
        "jointTool" => {
            app.select_names(&[], SelMode::Replace);
            app.set_tool(Tool::Joint);
        }
        "finishTool" => match app.tool {
            Tool::MultiCut => crate::mesh_tools::multi_cut_complete(app),
            Tool::QuadDraw => crate::mesh_tools::quad_complete(app),
            _ => crate::vp_ui::finish_creation(app),
        },
        "toolUndoPoint" => {
            if app.mesh_tool.slice_active() {
                app.mesh_tool.clear_cut();
            } else {
                app.vp_state.tool_pts.pop();
                app.mesh_tool.cut_cams.pop();
                if app.mesh_tool.cut.pop().is_some() && app.mesh_tool.cut.is_empty() {
                    app.mesh_tool.clear_cut();
                }
                if app.tool == Tool::QuadDraw {
                    app.mesh_tool.dots.pop();
                }
            }
        }
        "cancelTool" => {
            app.vp_state.tool_pts.clear();
            app.mesh_tool.clear_cut();
            app.set_tool(Tool::Select);
        }
        "snapToGround" => {
            let mut m = String::new();
            for id in app.s.sel.clone() {
                let b = app.s.world_bbox(&id);
                if !b.is_empty() {
                    m += &format!("move -r 0 {} 0 {};\n", inca_core::math::fmt_num_long(-b.min.y), app.s.name_of(&id));
                }
            }
            if !m.is_empty() {
                let _ = app.run_mel("snap to ground", &m);
            }
        }
        "toggleGrid" => app.vps[vp].grid = !app.vps[vp].grid,
        "toggleHud" => app.vps[vp].hud = !app.vps[vp].hud,
        "toggleWireOnShaded" => app.vps[vp].wire_on_shaded = !app.vps[vp].wire_on_shaded,
        "faceCenters" => app.vps[vp].face_centers = !app.vps[vp].face_centers,
        "toggleXray" => app.vps[vp].xray = !app.vps[vp].xray,
        "toggleShadows" => {
            app.vps[vp].shadows = !app.vps[vp].shadows;
            if app.vps[vp].shadows {
                app.vps[vp].lights = LightMode::All;
            }
        }
        "toggleBackface" => app.set_backface(!app.backface),
        "shadeWire" => {
            app.vps[vp].shade = ShadeMode::Wire;
            if app.vps[vp].lights == LightMode::All {
                app.vps[vp].lights = LightMode::Default;
            }
        }
        "shadeSmooth" => {
            app.vps[vp].shade = ShadeMode::Shaded;
            if app.vps[vp].lights == LightMode::All {
                app.vps[vp].lights = LightMode::Default;
            }
        }
        "shadeTextured" => {
            app.vps[vp].shade = ShadeMode::Textured;
            if app.vps[vp].lights == LightMode::All {
                app.vps[vp].lights = LightMode::Default;
            }
        }
        "shadeAllLights" => {
            // Maya's 7 hotkey selects Use All Lights; it does not toggle back off.
            app.vps[vp].lights = LightMode::All;
        }
        "shadeDefaultLights" => app.vps[vp].lights = LightMode::Default,
        "shadeFlatLights" => app.vps[vp].lights = LightMode::Flat,
        "smoothOff" | "smoothCage" | "smoothOn" => {
            let lvl = match id {
                "smoothOff" => 0,
                "smoothCage" => 1,
                _ => 2,
            };
            let names: Vec<String> = app.s.sel.iter().flat_map(|i| app.s.subtree(i)).filter(|i| app.s.node(i).is_some_and(|n| n.mesh().is_some())).map(|i| app.s.name_of(&i)).collect();
            if !names.is_empty() {
                let m: String = names.iter().map(|n| format!("setAttr {n}.smoothLevel {lvl};\n")).collect();
                let _ = app.run_mel("smooth preview", &m);
            }
        }
        "isolateSelect" => {
            let v = &mut app.vps[vp];
            v.isolate = if v.isolate.is_some() || app.s.sel.is_empty() { None } else { Some(app.s.sel.clone()) };
        }
        "undoView" => {
            app.undo_view(app.active_vp);
        }
        "redoView" => {
            app.redo_view(app.active_vp);
        }
        "defaultView" => {
            app.push_view_change(app.active_vp);
            let cam = app.vps[app.active_vp].camera.clone();
            viewport::default_view(&mut app.s, &cam);
        }
        "frameSelected" | "frameAll" => {
            // JS `frameSelection` falls back to `frameAll` when the selection box is empty, and
            // frames the selected components even when the object selection is empty
            let b = if id == "frameAll" {
                viewport::scene_bbox(&app.s)
            } else {
                let sb = viewport::selection_bbox(&app.s);
                if sb.is_empty() { viewport::scene_bbox(&app.s) } else { sb }
            };
            let r = app.vps[vp].rect;
            let aspect = if r.height() > 1.0 { (r.width() / r.height()) as f64 } else { 1.5 };
            let cam = app.vps[vp].camera.clone();
            app.push_view_change(vp);
            viewport::frame_box(&mut app.s, &cam, &b, aspect);
        }
        "layoutSingle" => app.layout = Layout::Single,
        "layoutFour" => {
            app.layout = Layout::Four;
            app.layout_before = Layout::Four;
        }
        "layoutTwoSide" => {
            app.layout = Layout::TwoSide;
            app.layout_before = Layout::TwoSide;
        }
        "layoutTwoStack" => {
            app.layout = Layout::TwoStack;
            app.layout_before = Layout::TwoStack;
        }
        "layoutThree" => {
            app.layout = Layout::Three;
            app.layout_before = Layout::Three;
        }
        "toggleLayout" => {
            if app.layout == Layout::Single {
                app.layout = if app.layout_before == Layout::Single { Layout::Four } else { app.layout_before };
            } else {
                app.layout_before = app.layout;
                app.layout = Layout::Single;
            }
        }
        "outlinerWindow" => app.show_outliner = !app.show_outliner,
        "attributeEditor" => {
            app.show_right = true;
            app.right_tab = RightTab::AttributeEditor;
        }
        "channelBox" => {
            app.show_right = true;
            app.right_tab = RightTab::ChannelBox;
        }
        "toolSettings" => {
            app.show_right = true;
            app.right_tab = RightTab::ToolSettings;
        }
        "scriptEditor" => app.win.script_editor = !app.win.script_editor,
        "hypershade" => app.win.hypershade = !app.win.hypershade,
        "contentBrowser" => app.win.content_browser = !app.win.content_browser,
        "graphEditor" => app.win.graph_editor = !app.win.graph_editor,
        "dopeSheet" => app.win.dope_sheet = !app.win.dope_sheet,
        "graphFrameSelected" => app.windows_state.ge_frame = Some(1),
        "graphFrameAll" => app.windows_state.ge_frame = Some(2),
        "graphDeleteKey" => crate::windows::delete_selected_keys(app),
        "graphCopy" => crate::windows::copy_selected_keys(app),
        "graphPaste" => crate::windows::paste_keys(app),
        "graphScaleKeys" => {
            crate::windows::finish_graph_scale(app);
            app.windows_state.ge_scale = !app.windows_state.ge_scale;
            app.help = if app.windows_state.ge_scale { "Scale Keys: ON - middle-drag in the graph".into() } else { "Scale Keys: OFF".into() };
        }
        "graphSelectKeys" => {
            crate::windows::finish_graph_scale(app);
            app.windows_state.ge_scale = false;
        }
        "dopeFrameSelected" => crate::windows::dope_frame(app, true),
        "dopeFrameAll" => crate::windows::dope_frame(app, false),
        "dopeDeleteKeys" => crate::windows::delete_keys_at_current_time(app),
        "timelineCopy" => {
            let (lo, hi) = crate::timeline::key_range(app);
            crate::timeline::copy_keys(app, lo, hi);
            app.windows_state.key_clipboard_marker = true;
            app.windows_state.key_clip_kind = crate::windows::KeyClipKind::Timeline;
            let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
            app.help = format!("Copied {n} timeline key{}", if n == 1 { "" } else { "s" });
        }
        "timelinePaste" => {
            let n: usize = app.key_clip.iter().map(|c| c.2.len()).sum();
            crate::timeline::paste_keys(app);
            app.help = format!("Pasted {n} timeline key{}", if n == 1 { "" } else { "s" });
        }
        "renderView" => app.win.render_view = !app.win.render_view,
        "renderSettings" => app.win.render_settings = !app.win.render_settings,
        "preferences" => app.win.prefs = !app.win.prefs,
        "hotkeyList" | "hotkeyEditor" => app.win.hotkeys = !app.win.hotkeys,
        "menuSetModeling" => app.menu_set = MenuSet::Modeling,
        "menuSetRigging" => app.menu_set = MenuSet::Rigging,
        "menuSetAnimation" => app.menu_set = MenuSet::Animation,
        "menuSetFx" => app.menu_set = MenuSet::Fx,
        "menuSetRendering" => app.menu_set = MenuSet::Rendering,
        "componentEditor" => app.win.component_editor = !app.win.component_editor,
        "shelfEditor" => app.win.shelf_editor = !app.win.shelf_editor,
        "hypergraph" => {
            app.win.hypergraph = true;
            app.hg.connections = false;
            app.hg.active_key = None;
            app.hg.frame_all();
        }
        "hypergraphConnections" => {
            app.win.hypergraph = true;
            app.hg.connections = true;
            app.hg.io = app.s.sel.clone();
            app.hg.active_key = None;
            app.hg.frame_all();
        }
        "connectionEditor" => {
            app.win.connection_editor = true;
            crate::hypergraph::load_connection_editor(app);
        }
        "modelingToolkit" => {
            app.show_right = true;
            app.right_tab = RightTab::ModelingToolkit;
        }
        "melReference" => app.win.command_list = !app.win.command_list,
        "about" => app.win.about = true,
        "mergeToCenter" => {
            let mut m = String::new();
            // mesh-only, as the JS `mergeToCenter` (`kind === 'mesh'`)
            for id in app.s.hilite().into_iter().filter(|id| app.s.node(id).is_some_and(|n| n.mesh().is_some())) {
                let v = app.s.comp_verts(&id);
                if v.len() > 1 {
                    m += &format!("polyMergeVertex -d 1000000 {};\n", v.iter().map(|x| format!("{}.vtx[{x}]", app.s.name_of(&id))).collect::<Vec<_>>().join(" "));
                }
            }
            if !m.is_empty() {
                let _ = app.run_mel("merge to center", &m);
            }
        }
        "playToggle" => app.toggle_play(1.0),
        "playBackwards" => app.toggle_play(-1.0),
        "stopPlayback" => {
            if app.playing {
                app.toggle_play(app.play_dir);
            }
        }
        "nextFrame" | "prevFrame" | "goToStart" | "goToEnd" => {
            let t = &app.s.time;
            let nt = match id {
                "nextFrame" => {
                    if t.current + 1.0 > t.end {
                        t.start
                    } else {
                        t.current + 1.0
                    }
                }
                "prevFrame" => {
                    if t.current - 1.0 < t.start {
                        t.end
                    } else {
                        t.current - 1.0
                    }
                }
                "goToStart" => t.start,
                _ => t.end,
            };
            app.s.set_time(nt);
        }
        "nextKey" | "prevKey" => {
            let ts = app.s.anim_key_times(&app.s.sel);
            let cur = app.s.time.current;
            let t = if id == "nextKey" { ts.iter().copied().find(|&t| t > cur + 1e-6).or(ts.first().copied()) } else { ts.iter().rev().copied().find(|&t| t < cur - 1e-6).or(ts.last().copied()) };
            if let Some(t) = t {
                app.s.set_time(t);
            }
        }
        "toggleAutoKey" => app.s.time.auto_key = !app.s.time.auto_key,
        "renderCurrent" => {
            app.win.render_view = true;
            app.windows_state.rv.ipr = false;
            crate::render_view::render(app);
        }
        "ipr" => crate::render_view::toggle_ipr(app),
        "renderSequence" => crate::render_view::render_sequence(app),
        "assignNewMaterial" => app.win.assign_material = true,
        "materialAttributes" => crate::panels::show_material_attributes(app),
        "snapGrid" => app.snap_grid = !app.snap_grid,
    "snapCurve" => app.snap_curve = !app.snap_curve,
    "snapPoint" => app.snap_point = !app.snap_point,
        "manipBigger" | "manipSmaller" => {
            let f = if id == "manipBigger" { 1.15 } else { 1.0 / 1.15 };
            app.manip_size = (app.manip_size * f).clamp(0.2, 4.0);
            app.manip_size_shown = 2.5;
        }
        "pivotEdit" => app.toggle_pivot_mode(),
        "toggleWorld" => {
            let t = app.manip_tool();
            app.set_space_world(t, !app.space_world(t));
        }
        "deleteSel" => {
            // Graph nodes in the shared Hypershade/Hypergraph selection.
            let ids = hypershade_selection(app);
            if !ids.is_empty() {
                crate::hypershade::delete_graph_nodes(app, &ids);
            }
        }
        "toggleHistory" => app.history_on = !app.history_on,
        "toggleShelf" => app.set_shown("shelf", !app.shown("shelf")),
        "toggleTimeline" => app.set_shown("timeslider", !app.shown("timeslider")),
        "toggleCmdline" => app.set_shown("cmdline", !app.shown("cmdline")),
        "toggleToolbox" => app.set_shown("toolbox", !app.shown("toolbox")),
        "toggleUIElements" => crate::workspace::toggle_all(app),
        "cycleBackground" => app.bg_mode = (app.bg_mode + 1) % crate::viewport::BG_MODES.len(),
        _ => app.last_result = format!("// Warning: {} is not available yet.", label(id)),
    }
}

/// Maya default hotkeys.
pub fn hotkey(key: Key, m: Modifiers, app: &IncaApp) -> Option<&'static str> {
    let ctrl = m.command || m.ctrl;
    if crate::mesh_tools::is_mesh_tool(app.tool) {
        match key {
            Key::Enter => return Some("finishTool"),
            // Maya uses both Backspace and Delete to remove the last Multi-Cut/Quad Draw point.
            Key::Backspace | Key::Delete if app.mesh_tool.has_cut_session() || !app.mesh_tool.dots.is_empty() => return Some("toolUndoPoint"),
            Key::Escape => return Some("cancelTool"),
            _ => {}
        }
    }
    if app.tool.is_creation() {
        match key {
            Key::Enter => return Some("finishTool"),
            Key::Backspace if !app.vp_state.tool_pts.is_empty() => return Some("toolUndoPoint"),
            Key::Escape => return Some("cancelTool"),
            _ => {}
        }
    }
    Some(match (key, ctrl, m.shift, m.alt) {
        (Key::Space, true, false, false) => "toggleUIElements",
        (Key::F2, false, false, false) => "menuSetModeling",
        (Key::F3, false, false, false) => "menuSetRigging",
        (Key::F4, false, false, false) => "menuSetAnimation",
        (Key::F5, false, false, false) => "menuSetFx",
        (Key::F6, false, false, false) => "menuSetRendering",
        (Key::F9, true, _, _) => "toVertices",
        (Key::F10, true, _, _) => "toEdges",
        (Key::F11, true, _, _) => "toFaces",
        (Key::Z, false, false, false) => "undo",
        (Key::Z, false, true, false) => "redo",
        (Key::S, false, true, false) => "setKey",
        (Key::D, false, true, true) => "deleteHistory",
        (Key::Home, false, false, false) => "frameAll",
        (Key::Backspace, true, _, _) => "deleteEdgeVertex",
        (Key::N, true, true, _) => "createEmptyGroup",
        (Key::N, true, false, _) => "newScene",
        (Key::O, true, false, _) => "openScene",
        (Key::S, true, false, true) => "incrementAndSave",
        (Key::S, true, false, _) => "saveScene",
        (Key::S, true, true, _) => "saveSceneAs",
        (Key::Q, true, false, _) => "quit",
        (Key::Z, false, false, true) => "undoView",
        (Key::Y, false, false, true) => "redoView",
        (Key::Home, false, false, true) => "defaultView",
        (Key::Z, true, false, _) => "undo",
        (Key::Z, true, true, _) | (Key::Y, true, _, _) => "redo",
        (Key::C, true, _, _) => "copy",
        (Key::V, true, _, _) => "paste",
        (Key::D, true, true, _) => "duplicateSpecial",
        (Key::K, true, false, _) => "insertEdgeLoopTool",
        (Key::X, true, true, _) => "multiCutTool",
        (Key::Q, true, true, _) => "quadDrawTool",
        (Key::D, true, false, _) => "duplicate",
        (Key::D, false, true, false) => "duplicateWithTransform",
        (Key::X, true, false, false) => "cut",
        (Key::G, true, true, _) => "createEmptyGroup",
        (Key::G, true, false, _) => "group",
        (Key::H, true, false, _) => "hideSelection",
        (Key::H, false, true, false) => "showSelection",
        (Key::H, true, true, _) => "showLastHidden",
        (Key::H, false, false, true) => "hideUnselected",
        (Key::A, true, true, _) => "selectAll",
        (Key::A, true, false, _) => "attributeEditor",
        (Key::I, true, true, _) => "invertSelection",
        (Key::E, true, _, _) => "extrude",
        (Key::B, true, _, _) => "bevel",
        (Key::B, false, false, false) => "softSelect",
        (Key::D, false, false, false) => "pivotEdit",
        (Key::X, false, false, false) => "snapGrid",
        (Key::C, false, false, false) => "snapCurve",
        (Key::V, false, false, false) => "snapPoint",
        (Key::Equals | Key::Plus, false, _, false) => "manipBigger",
        (Key::Minus, false, false, false) => "manipSmaller",
        (Key::Q, false, true, false) => "componentTypeCycle",
        (Key::B, false, false, true) => "cycleBackground",
        (Key::Insert, ..) => "pivotEdit",
        (Key::Num1, true, _, _) => "isolateSelect",
        (Key::Delete, true, _, _) => "deleteEdgeVertex",
        (Key::Delete | Key::Backspace, false, _, _) => "deleteSel",
        (Key::G, false, false, false) => "repeatLast",
        (Key::P, false, true, _) => "unparent",
        (Key::P, false, false, _) => "parent",
        (Key::Q, false, false, false) => "selectTool",
        (Key::W, false, false, false) => "moveTool",
        (Key::E, false, false, false) => "rotateTool",
        (Key::R, false, false, false) => "scaleTool",
        (Key::Y, false, false, false) => "lastToolUsed",
        (Key::T, false, false, false) => "manipulatorTool",
        (Key::W, false, true, _) => "keyTranslate",
        (Key::E, false, true, _) => "keyRotate",
        (Key::R, false, true, _) => "keyScale",
        (Key::S, false, false, false) => "setKey",
        (Key::F, false, false, false) => "frameSelected",
        (Key::A, false, false, false) => "frameAll",
        (Key::F, false, true, false) => "frameSelectedAll",
        (Key::A, false, true, false) => "frameAllAll",
        (Key::A, false, false, true) => "toggleXray",
        (Key::Num1, false, false, false) => "smoothOff",
        (Key::Num2, false, false, false) => "smoothCage",
        (Key::Num3, false, false, false) => "smoothOn",
        (Key::Num4, false, false, false) => "shadeWire",
        (Key::Num5, false, false, false) => "shadeSmooth",
        (Key::Num6, false, false, false) => "shadeTextured",
        (Key::Num7, false, false, false) => "shadeAllLights",
        (Key::F8, ..) => "objectMode",
        (Key::F9, ..) => "vertexMode",
        (Key::F10, ..) => "edgeMode",
        (Key::F11, ..) => "faceMode",
        (Key::F12, ..) => "uvMode",
        (Key::V, false, false, true) => "playToggle",
        (Key::V, false, true, true) => "goToStart",
        (Key::Period, false, false, true) => "nextFrame",
        (Key::Comma, false, false, true) => "prevFrame",
        (Key::Period, false, true, false) => "growSelection",
        (Key::Comma, false, true, false) => "shrinkSelection",
        (Key::Period, false, false, false) => "nextKey",
        (Key::Comma, false, false, false) => "prevKey",
        (Key::Escape, ..) if app.playing => "stopPlayback",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use inca_core::scene::Scene;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    /// An IncaApp with no prefs, no storage and no file: the harness gives `cc.storage = None`.
    fn app() -> egui_kittest::Harness<'static, IncaApp> {
        egui_kittest::Harness::builder().build_eframe(|cc| IncaApp::new(cc))
    }

    #[derive(Clone, Copy, Debug)]
    enum Sc {
        Empty,
        Object,
        Vertex,
        Edge,
        Face,
    }
    const SCENES: [Sc; 5] = [Sc::Empty, Sc::Object, Sc::Vertex, Sc::Edge, Sc::Face];

    /// A fresh scene: empty, or a cube in object / vertex / edge / face selection.
    fn setup(app: &mut IncaApp, sc: Sc) {
        app.s = Scene::new();
        if let Sc::Empty = sc {
            return;
        }
        let (mode, sel) = match sc {
            Sc::Vertex => (Some(CompMode::Vertex), "pCube1.vtx[0:3]"),
            Sc::Edge => (Some(CompMode::Edge), "pCube1.e[0:3]"),
            Sc::Face => (Some(CompMode::Face), "pCube1.f[0:1]"),
            _ => (None, ""),
        };
        app.exec_mel("polyCube;", false).unwrap();
        assert_eq!(app.s.sel.len(), 1, "{sc:?}: the cube is selected");
        if mode.is_some() {
            app.set_comp_mode(mode);
            app.exec_mel(&format!("select -r {sel};"), false).unwrap();
            assert_eq!(app.s.comp_mode, mode, "{sc:?}");
            assert!(app.s.comp.values().any(|c| !c.is_empty()), "{sc:?}: components are selected");
        }
        app.s.undo_stack.clear();
    }

    /// Every id that `mel_for` knows: ACTIONS plus the primitive and light types.
    fn all_ids() -> Vec<&'static str> {
        ACTIONS.iter().map(|a| a.0).chain(GEN_INFO.iter().map(|g| g.ty)).chain(LIGHT_TYPES.iter().map(|l| l.0)).collect()
    }

    /// MEL actions that cannot run headless. Empty: every scripted action runs on every test scene.
    const S3_SKIP: &[(&str, &str)] = &[];

    #[test]
    fn s03_every_scripted_action_parses_and_runs() {
        let mut h = app();
        let app = h.state_mut();
        let (mut scripted, mut failures) = (0, vec![]);
        for id in all_ids() {
            let mut any = false;
            if S3_SKIP.iter().any(|s| s.0 == id) {
                continue;
            }
            for sc in SCENES {
                setup(app, sc);
                let Some(mel) = mel_for(app, id) else { continue };
                any = true;
                match catch_unwind(AssertUnwindSafe(|| app.run_mel(id, &mel))) {
                    Err(_) => failures.push(format!("{id} on {sc:?}: PANIC running `{mel}`")),
                    Ok(Err(e)) if e.starts_with("Syntax error") => failures.push(format!("{id}: `{mel}` does not parse: {e}")),
                    Ok(Err(e)) if e.len() > 200 || e.contains("panicked") => failures.push(format!("{id} on {sc:?}: long or odd error: {e}")),
                    Ok(_) => {}
                }
            }
            scripted += usize::from(any);
        }
        eprintln!("S3: {scripted} scripted of {} ids ({} in ACTIONS; the rest are UI built-ins), {} skipped", all_ids().len(), ACTIONS.len(), S3_SKIP.len());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        assert!(S3_SKIP.len() * 10 < ACTIONS.len(), "skip list is over 10% of ACTIONS");
        assert!(scripted > 100, "only {scripted} scripted actions found");
        for (id, why) in S3_SKIP {
            assert!(ACTIONS.iter().any(|a| a.0 == *id) && !why.is_empty(), "stale skip entry {id}");
        }
    }

    fn menu_ids(list: &[crate::menus::M], out: &mut Vec<String>) {
        use crate::menus::M;
        for m in list {
            match m {
                M::A(id) => out.push(id.to_string()),
                M::Sub(_, v) => menu_ids(v, out),
                _ => {}
            }
        }
    }

    #[test]
    fn s04_menu_shelf_and_hotkey_ids_exist() {
        let mut h = app();
        let app = h.state_mut();
        let mut used: Vec<(String, String)> = vec![];
        let mut menus = vec![];
        for name in ["File", "Edit", "Create", "Select", "Modify", "Display", "Windows", "Help"] {
            menu_ids(&crate::menus::common(name), &mut menus);
        }
        for ms in MenuSet::ALL {
            for (_, list) in crate::menus::set_menus(ms) {
                menu_ids(&list, &mut menus);
            }
        }
        used.extend(menus.into_iter().map(|id| ("menu".to_string(), id)));
        for sh in crate::toolbar::default_shelves(&[]) {
            used.extend(sh.items.iter().filter_map(|i| i.action.clone()).map(|id| (format!("shelf {}", sh.name), id)));
        }
        // hotkeys: every key with every modifier combination, with and without a running playback
        for playing in [false, true] {
            app.playing = playing;
            for key in Key::ALL {
                for bits in 0..8u8 {
                    let m = Modifiers { ctrl: bits & 1 != 0, shift: bits & 2 != 0, alt: bits & 4 != 0, command: bits & 1 != 0, ..Modifiers::NONE };
                    if let Some(id) = hotkey(*key, m, app) {
                        used.push((format!("hotkey {key:?}"), id.to_string()));
                    }
                }
            }
        }
        // the tool-mode hotkeys (Enter / Backspace / Escape) are only reachable inside a tool
        for id in ["finishTool", "toolUndoPoint", "cancelTool"] {
            used.push(("tool hotkeys".to_string(), id.to_string()));
        }
        assert!(used.len() > 300, "collected only {} ids", used.len());
        let missing: std::collections::BTreeSet<String> = used.iter().filter(|(_, id)| !available(id)).map(|(w, id)| format!("{id} ({w})")).collect();
        assert!(missing.is_empty(), "ids not in ACTIONS, GEN_INFO or LIGHT_TYPES:\n{}", missing.into_iter().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn s07_undo_redo_chain_restores_the_scene() {
        let mut h = app();
        let app = h.state_mut();
        setup(app, Sc::Empty);
        let ops = ["polyCube;", "move -r 2 0 0;", "polySphere;", "scale 2 2 2;", "polyBevel -f 0.2 -ch 1;"];
        let mut hashes = vec![app.s.scene_hash()];
        for (i, op) in ops.iter().enumerate() {
            app.run_mel(op, op).unwrap_or_else(|e| panic!("{op}: {e}"));
            hashes.push(app.s.scene_hash());
            assert_ne!(hashes[i], hashes[i + 1], "`{op}` changed nothing");
        }
        assert_eq!(app.s.undo_stack.len(), ops.len());
        for i in (0..ops.len()).rev() {
            app.action("undo");
            assert_eq!(app.s.scene_hash(), hashes[i], "after undoing `{}`", ops[i]);
        }
        assert_eq!(app.s.undo_stack.len(), 0);
        for (i, op) in ops.iter().enumerate() {
            app.action("redo");
            assert_eq!(app.s.scene_hash(), hashes[i + 1], "after redoing `{op}`");
        }
        assert_eq!(app.s.redo_stack.len(), 0);
    }

    #[test]
    fn issue92_bridge_and_delete_edge_vertex_commands() {
        let mut h = app();
        let app = h.state_mut();
        setup(app, Sc::Edge);
        assert_eq!(
            mel_for(app, "bridge").as_deref(),
            Some("polyBridgeEdge -dv 0 -ctp 0 -d 0 -sd 0 -td 0 -twt 0 -tp 1 -sma 30;")
        );
        assert_eq!(mel_for(app, "deleteEdgeVertex").as_deref(), Some("polyDelEdge -cv true;"));
        setup(app, Sc::Vertex);
        assert_eq!(mel_for(app, "deleteEdgeVertex").as_deref(), Some("polyDelVertex;"));
        setup(app, Sc::Face);
        assert_eq!(mel_for(app, "deleteEdgeVertex").as_deref(), Some("polyDelFacet;"));
        setup(app, Sc::Object);
        assert_eq!(mel_for(app, "deleteEdgeVertex").as_deref(), Some("delete;"));
    }

    #[test]
    fn bridge_falls_back_to_fill_hole_only_for_one_border_loop() {
        let mut h = app();
        let app = h.state_mut();
        app.s = Scene::new();
        app.exec_mel("polyPlane -n p -sx 1 -sy 1 -w 2 -h 2;", false).unwrap();
        let id = app.s.find("p").unwrap();
        let mesh = app.s.node(&id).unwrap().mesh().unwrap().mesh.clone();
        let loops = mesh.boundary_loops();
        assert_eq!(loops.len(), 1);
        let edges: Vec<(u32, u32)> = (0..loops[0].len()).map(|i| inca_core::mesh::epair(loops[0][i], loops[0][(i + 1) % loops[0].len()])).collect();
        let select_edges = |app: &mut IncaApp, edges: &[(u32, u32)]| {
            app.s.comp_mode = Some(CompMode::Edge);
            app.s.comp.entry(id.clone()).or_default().e = edges.iter().map(|&(a, b)| inca_core::mesh::epair(a, b)).collect();
            app.s.select(std::slice::from_ref(&id), SelMode::Replace);
            app.s.set_hilite(std::slice::from_ref(&id));
        };
        select_edges(app, &edges);
        assert_eq!(mel_for(app, "bridge").as_deref(), Some("polyCloseBorder;"));
        select_edges(app, &edges[..1]);
        assert_eq!(mel_for(app, "bridge").as_deref(), Some("polyCloseBorder;"), "one border edge selects its hole");
        select_edges(app, &edges[..2]);
        assert!(mel_for(app, "bridge").unwrap().starts_with("polyBridgeEdge "), "an open chain still bridges");
        select_edges(app, &edges);
        app.s.comp_mode = Some(CompMode::Face);
        assert!(mel_for(app, "bridge").unwrap().starts_with("polyBridgeEdge "), "face mode never falls back to Fill Hole");
        app.exec_mel("polyPlane -n grid -sx 2 -sy 1 -w 2 -h 2;", false).unwrap();
        let gid = app.s.find("grid").unwrap();
        let gmesh = app.s.node(&gid).unwrap().mesh().unwrap().mesh.clone();
        let gtopo = gmesh.topo();
        let inner = gtopo.edges.iter().enumerate().find(|(e, _)| gtopo.edge_faces[*e].len() == 2).unwrap().1;
        app.s.comp_mode = Some(CompMode::Edge);
        app.s.comp.entry(gid.clone()).or_default().e.insert(inca_core::mesh::epair(inner.0, inner.1));
        app.s.select(std::slice::from_ref(&gid), SelMode::Replace);
        app.s.set_hilite(std::slice::from_ref(&gid));
        assert!(mel_for(app, "bridge").unwrap().starts_with("polyBridgeEdge "), "interior edges never trigger Fill Hole");
    }

    #[test]
    fn bridge_action_fills_a_single_hole_loop() {
        let mut h = app();
        let app = h.state_mut();
        app.s = Scene::new();
        app.exec_mel("polyPlane -n p -sx 1 -sy 1 -w 2 -h 2; select -r p.e[*];", false).unwrap();
        app.action("bridge");
        let id = app.s.find("p").unwrap();
        assert_eq!(app.s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 2, "the quad hole gets a face");
        let hist = app.s.history_metas(&id);
        assert!(hist.iter().any(|h| h.ty == "polyCloseBorder"));
        assert!(hist.iter().all(|h| h.ty != "polyBridgeEdge"));
        assert!(!app.show_manips_tool && app.inview.is_none(), "Fill Hole does not switch to Show Manipulator");
    }

    #[test]
    fn bridge_action_joins_two_edges_of_one_border_or_shows_an_error() {
        let mut h = app();
        let app = h.state_mut();
        app.s = Scene::new();
        app.exec_mel("polyPlane -n p -sx 3 -sy 2 -w 3 -h 2; delete p.f[1]; select -r p.e[0] p.e[1];", false).unwrap();
        let id = app.s.find("p").unwrap();
        app.action("bridge");
        assert_eq!(app.s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 5, "connected edges are not bridged");
        assert!(app.last_result.starts_with("// Error: "), "the command line says why: {}", app.last_result);
        app.exec_mel("select -r p.e[1] p.e[7];", false).unwrap();
        app.action("bridge");
        assert_eq!(app.s.node(&id).unwrap().mesh().unwrap().mesh.f.len(), 6, "the gap is bridged");
        assert!(app.s.history_metas(&id).iter().any(|h| h.ty == "polyBridgeEdge"));
    }

    #[test]
    fn bridge_action_switches_to_show_manipulator() {
        let mut h = app();
        let app = h.state_mut();
        app.s = Scene::new();
        app.exec_mel(
            "polyPlane -n a -sx 1 -sy 1 -w 2 -h 2; polyPlane -n b -sx 1 -sy 1 -w 2 -h 2; move -r 4 0 0 b; polyUnite -n mesh a b; select -r mesh.e[*];",
            false,
        )
        .unwrap();
        assert!(mel_for(app, "bridge").unwrap().starts_with("polyBridgeEdge "));
        app.action("bridge");
        let id = app.s.find("mesh").unwrap();
        let hist = app.s.history_metas(&id);
        let idx = hist.iter().position(|h| h.ty == "polyBridgeEdge").expect("bridge history node");
        assert_eq!(app.inview, Some((id.clone(), idx)));
        assert_eq!(app.manip_node, Some((id.clone(), idx)));
        assert!(app.show_manips_tool && app.tool == Tool::Select);
        assert!(app.extrude_manip.is_none() && app.polycut_manip.is_none());
        // T recalls the bridge node's Show Manipulator after another tool is chosen.
        app.set_tool(Tool::Move);
        assert!(app.inview.is_none());
        assert_eq!(app.manip_node, Some((id.clone(), idx)));
        app.show_manipulator();
        assert_eq!(app.inview, Some((id.clone(), idx)));
        assert!(app.show_manips_tool);
    }

    #[test]
    fn bridge_options_emit_all_maya_tool_flags() {
        let mut h = app();
        let app = h.state_mut();
        setup(app, Sc::Edge);
        let o = app.options.entry("bridge".into()).or_default();
        for (k, v) in [("divisions", 2.0), ("curveType", 1.0), ("direction", 1.0), ("sourceDirection", 1.0), ("targetDirection", 1.0), ("twist", 45.0), ("taper", 0.5), ("smoothingAngle", 60.0)] {
            o.insert(k.into(), v);
        }
        assert_eq!(
            mel_for(app, "bridge").as_deref(),
            Some("polyBridgeEdge -dv 2 -ctp 1 -d 1 -sd 1 -td 1 -twt 45 -tp 0.5 -sma 60;")
        );
    }

    /// Issue #92: Delete Edge/Vertex and Delete act on the selected components, never the mesh.
    #[test]
    fn issue92_delete_actions_remove_components_not_the_mesh() {
        let mut h = app();
        let app = h.state_mut();
        let plane = |app: &mut IncaApp| {
            app.s = Scene::new();
            app.exec_mel("polyPlane -n p -sx 2 -sy 2 -w 4 -h 4;", false).unwrap();
            let id = app.s.find("p").unwrap();
            let mesh = app.s.node(&id).unwrap().mesh().unwrap().mesh.clone();
            let topo = mesh.topo();
            let picks: Vec<String> = topo
                .edges
                .iter()
                .enumerate()
                .filter(|(_, &(a, b))| {
                    let (pa, pb) = (mesh.v[a as usize], mesh.v[b as usize]);
                    pa.x.abs() < 1e-6 && pb.x.abs() < 1e-6 && pa.y.abs() < 1e-6 && pb.y.abs() < 1e-6 && !(pa.z.abs() > 1.9 && pb.z.abs() > 1.9)
                })
                .map(|(i, _)| format!("p.e[{i}]"))
                .collect();
            assert_eq!(picks.len(), 2, "two vertical inner edges");
            (id, picks.join(" "))
        };

        // Ctrl+Delete (Delete Edge/Vertex) in edge mode dissolves the loop and its winged vertices
        let (id, picks) = plane(app);
        app.set_comp_mode(Some(CompMode::Edge));
        app.exec_mel(&format!("select -r {picks};"), false).unwrap();
        app.action("deleteEdgeVertex");
        let m = &app.s.node(&id).unwrap().mesh().unwrap().mesh;
        assert_eq!((m.v.len(), m.topo().edges.len(), m.f.len()), (6, 7, 2));

        // plain Delete in edge mode keeps the winged vertices
        let (id, picks) = plane(app);
        app.set_comp_mode(Some(CompMode::Edge));
        app.exec_mel(&format!("select -r {picks};"), false).unwrap();
        app.action("deleteSel");
        let m = &app.s.node(&id).unwrap().mesh().unwrap().mesh;
        assert_eq!((m.v.len(), m.topo().edges.len(), m.f.len()), (9, 10, 2));

        // Delete in vertex mode removes only winged vertices; the faces turn into triangles
        let (id, _) = plane(app);
        app.set_comp_mode(Some(CompMode::Vertex));
        app.exec_mel("select -r p.vtx[*];", false).unwrap();
        app.action("deleteSel");
        let m = &app.s.node(&id).unwrap().mesh().unwrap().mesh;
        assert_eq!((m.v.len(), m.topo().edges.len(), m.f.len()), (5, 8, 4));

        // deleting a single plane corner turns its quad into a triangle instead of dropping it
        let (id, _) = plane(app);
        app.set_comp_mode(Some(CompMode::Vertex));
        app.exec_mel("select -r p.vtx[0];", false).unwrap();
        app.action("deleteEdgeVertex");
        let m = &app.s.node(&id).unwrap().mesh().unwrap().mesh;
        assert_eq!((m.v.len(), m.topo().edges.len(), m.f.len()), (8, 11, 4));
    }

    /// Issue #48: Maya's Bevel tool defaults to world-space offset, so scaling the object
    /// beforehand doesn't stretch the bevel.
    #[test]
    fn bevel_action_ignores_object_scale_like_maya() {
        let mut h = app();
        let app = h.state_mut();
        app.s = Scene::new();
        app.exec_mel("polyCube -n c; scale 3 1 1 c; select -r c;", false).unwrap();
        assert!(mel_for(app, "bevel").unwrap().contains("-worldSpace 1"));
        app.action("bevel");
        let id = app.s.find("c").unwrap();
        let wm = app.s.world_matrix(&id);
        let m = &app.s.node(&id).unwrap().mesh().unwrap().mesh;
        let xs: Vec<f64> = {
            let mut v: Vec<f64> = m.v.iter().map(|p| (wm.transform_point3(*p).x * 1000.0).round() / 1000.0).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            v.dedup();
            v
        };
        let ys: Vec<f64> = {
            let mut v: Vec<f64> = m.v.iter().map(|p| (wm.transform_point3(*p).y * 1000.0).round() / 1000.0).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            v.dedup();
            v
        };
        assert_eq!(xs, vec![-1.5, -1.25, 1.25, 1.5]);
        assert_eq!(ys, vec![-0.5, -0.25, 0.25, 0.5]);
        // Maya's bevel leaves every edge of the scaled box hard, so the faces shade flat
        let topo = m.topo();
        assert!(m.hard_edges(&topo).iter().all(|&h| h), "scaled bevel must stay flat shaded");
        let normals = m.corner_normals();
        for (fi, f) in m.f.iter().enumerate() {
            let n = m.face_normal(fi).normalize_or_zero();
            assert!(f.iter().enumerate().all(|(ci, _)| normals[fi][ci].dot(n) > 0.9999), "face {fi} has smoothed corner normals");
        }
    }
}
