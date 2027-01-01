//! Construction-history node types. Each history entry: `{ id, name, type, params }`;
//! evaluating a mesh's history runs these in order.

use crate::curves::{self, Curve};
use crate::math::DVec3;
use crate::mesh::{self, OpOut, PolyMesh};
use crate::params::*;
use crate::primitives::{self, ch, ChanKind, Channel};
use std::collections::HashSet;

/// Things an op may need from the scene (input curves / meshes in world space).
pub trait OpCtx {
    fn world_curve(&self, id: &str) -> Option<Curve>;
    fn world_mesh(&self, id: &str) -> Option<PolyMesh>;
    fn world_matrix(&self, _id: &str) -> Option<crate::math::DMat4> {
        None
    }
    /// A node's rig record (lattice points ...).
    fn node_rig(&self, _id: &str) -> Option<serde_json::Value> {
        None
    }
    /// A node's keyable extra attribute.
    fn node_extra(&self, _id: &str, _key: &str) -> Option<f64> {
        None
    }
    /// A mesh node's current (local) vertices.
    fn local_verts(&self, _id: &str) -> Option<Vec<glam::DVec3>> {
        None
    }
}

pub struct NoCtx;
impl OpCtx for NoCtx {
    fn world_curve(&self, _: &str) -> Option<Curve> {
        None
    }
    fn world_mesh(&self, _: &str) -> Option<PolyMesh> {
        None
    }
}

pub struct OpInfo {
    pub ty: &'static str,
    /// base for the history node name (polyExtrudeFace1, ...)
    pub base: &'static str,
    pub hidden: bool,
    pub channels: &'static [Channel],
}

const F: ChanKind = ChanKind::Float;
const I: ChanKind = ChanKind::Int;
const B: ChanKind = ChanKind::Bool;
const AXES: &[&str] = &["X", "Y", "Z"];
pub const BOOL_OPS: &[&str] = &["Union", "Difference", "Intersection"];

pub static OPS: &[OpInfo] = &[
    OpInfo { ty: "meshData", base: "meshData", hidden: true, channels: &[] },
    OpInfo { ty: "polyTweak", base: "polyTweak", hidden: true, channels: &[] },
    OpInfo {
        ty: "polyExtrudeFace",
        base: "polyExtrudeFace",
        hidden: false,
        channels: &[ch("thickness", F, None, None), ch("translateX", F, None, None), ch("translateY", F, None, None), ch("translateZ", F, None, None), ch("localTranslateZ", F, None, None), ch("localRotateX", F, None, None), ch("localRotateY", F, None, None), ch("localRotateZ", F, None, None), ch("localScaleX", F, None, None), ch("localScaleY", F, None, None), ch("localScaleZ", F, None, None), ch("offset", F, Some(-1.0), Some(1.0)), ch("divisions", I, Some(1.0), Some(50.0)), ch("keepFacesTogether", B, None, None)],
    },
    OpInfo { ty: "polyExtrudeEdge", base: "polyExtrudeEdge", hidden: false, channels: &[ch("offset", F, None, None), ch("translateY", F, None, None)] },
    OpInfo {
        ty: "polyBevel",
        base: "polyBevel",
        hidden: false,
        channels: &[
            ch("offsetAsFraction", B, None, None),
            ch("forceParallel", B, None, None),
            ch("offset", F, None, None),
            ch("fraction", F, Some(0.001), Some(1.0)),
            ch("segments", I, Some(1.0), Some(50.0)),
            ch("depth", F, Some(-2.0), Some(2.0)),
            Channel { key: "mitering", kind: ChanKind::Enum(&["Auto", "Uniform"]), min: Some(0.0), max: Some(1.0), label: Some("Mitering") },
            Channel { key: "miterAlong", kind: ChanKind::Enum(&["Auto", "Center"]), min: Some(0.0), max: Some(1.0), label: Some("Miter Along") },
            ch("chamfer", B, None, None),
            ch("angleTolerance", F, None, None),
            ch("subdivideNgons", B, None, None),
            ch("mergeVertices", B, None, None),
            ch("mergeVertexTolerance", F, None, None),
            ch("smoothingAngle", F, None, None),
        ],
    },
    OpInfo { ty: "skinCluster", base: "skinCluster", hidden: false, channels: &[] },
    OpInfo { ty: "polySplitRing", base: "polySplitRing", hidden: false, channels: &[Channel { key: "t", kind: F, min: Some(0.001), max: Some(0.999), label: Some("Weight") }, Channel { key: "multiple", kind: I, min: Some(1.0), max: Some(50.0), label: Some("Number Of Edge Loops") }, ch("smoothingAngle", F, Some(0.0), Some(180.0)), ch("subdivision", I, Some(1.0), Some(100000.0)), ch("insertWithEdgeFlow", B, None, None), ch("adjustEdgeFlow", F, None, None)] },
    OpInfo { ty: "deleteComponent", base: "deleteComponent", hidden: false, channels: &[] },
    OpInfo { ty: "polyMergeVert", base: "polyMergeVert", hidden: false, channels: &[ch("threshold", F, Some(0.0), None)] },
    OpInfo { ty: "polyMergeCenter", base: "polyMergeVert", hidden: false, channels: &[] },
    OpInfo { ty: "polyChamferVtx", base: "polyChamfer", hidden: false, channels: &[ch("width", F, Some(0.001), None)] },
    OpInfo { ty: "polySplit", base: "polySplit", hidden: false, channels: &[ch("smoothingAngle", F, Some(0.0), Some(180.0)), ch("subdivision", I, Some(1.0), Some(100000.0)), ch("insertWithEdgeFlow", B, None, None), ch("adjustEdgeFlow", F, None, None)] },
    OpInfo {
        ty: "polyCut",
        base: "polyCut",
        hidden: false,
        channels: &[
            ch("cutPlaneCenterX", F, None, None),
            ch("cutPlaneCenterY", F, None, None),
            ch("cutPlaneCenterZ", F, None, None),
            ch("cutPlaneRotateX", F, None, None),
            ch("cutPlaneRotateY", F, None, None),
            ch("cutPlaneRotateZ", F, None, None),
            ch("cutPlaneWidth", F, Some(0.001), None),
            ch("cutPlaneHeight", F, Some(0.001), None),
            ch("deleteFaces", B, None, None),
            ch("extractFaces", B, None, None),
            ch("extractOffsetX", F, None, None),
            ch("extractOffsetY", F, None, None),
            ch("extractOffsetZ", F, None, None),
        ],
    },
    // Legacy hidden slice op kept for old scene files; new slices use Maya's polyCut node.
    OpInfo { ty: "polySlicePlane", base: "polySlicePlane", hidden: true, channels: &[] },
    OpInfo { ty: "polyUVSet", base: "polyUVSet", hidden: true, channels: &[] },
    OpInfo { ty: "cluster", base: "cluster", hidden: false, channels: &[ch("envelope", F, Some(0.0), Some(1.0))] },
    OpInfo { ty: "softMod", base: "softMod", hidden: false, channels: &[ch("envelope", F, Some(0.0), Some(1.0)), ch("falloffRadius", F, Some(0.0001), None)] },
    OpInfo { ty: "ffd", base: "ffd", hidden: false, channels: &[ch("envelope", F, Some(0.0), Some(1.0))] },
    OpInfo { ty: "blendShape", base: "blendShape", hidden: false, channels: &[ch("envelope", F, Some(0.0), Some(1.0))] },
    OpInfo { ty: "polySmoothFace", base: "polySmoothFace", hidden: false, channels: &[ch("divisions", I, Some(0.0), Some(4.0))] },
    OpInfo { ty: "polySubdFace", base: "polySubdFace", hidden: false, channels: &[ch("divisions", I, Some(1.0), Some(4.0))] },
    OpInfo { ty: "polyTriangulate", base: "polyTriangulate", hidden: false, channels: &[] },
    OpInfo { ty: "polyQuad", base: "polyQuad", hidden: false, channels: &[ch("angle", F, Some(0.0), Some(180.0))] },
    OpInfo { ty: "polyNormal", base: "polyNormal", hidden: false, channels: &[] },
    OpInfo { ty: "polyPoke", base: "polyPoke", hidden: false, channels: &[] },
    OpInfo { ty: "polyCloseBorder", base: "polyCloseBorder", hidden: false, channels: &[] },
    OpInfo { ty: "polyMirror", base: "polyMirror", hidden: false, channels: &[ch("axis", ChanKind::Enum(AXES), None, None), ch("position", F, None, None), ch("merge", B, None, None), ch("threshold", F, Some(0.0), None)] },
    OpInfo {
        ty: "polyBridgeEdge",
        base: "polyBridgeEdge",
        hidden: false,
        channels: &[
            ch("divisions", I, Some(0.0), Some(100.0)),
            ch("twist", F, None, None),
            ch("taper", F, Some(0.0), None),
            ch("bridgeOffset", I, Some(0.0), None),
            Channel { key: "curveType", kind: ChanKind::Enum(&["Linear", "Blend", "Curve"]), min: Some(0.0), max: Some(2.0), label: Some("Bridge Type") },
            Channel { key: "direction", kind: ChanKind::Enum(&["Auto", "Custom"]), min: Some(0.0), max: Some(1.0), label: Some("Bridge Direction") },
            Channel { key: "sourceDirection", kind: ChanKind::Enum(&["+", "-"]), min: Some(0.0), max: Some(1.0), label: Some("Source Direction") },
            Channel { key: "targetDirection", kind: ChanKind::Enum(&["+", "-"]), min: Some(0.0), max: Some(1.0), label: Some("Target Direction") },
            ch("smoothingAngle", F, Some(0.0), Some(180.0)),
            ch("reverse", B, None, None),
            ch("worldSpace", B, None, None),
            ch("startVert1", I, None, None),
            ch("startVert2", I, None, None),
        ],
    },
    OpInfo { ty: "polySoftEdge", base: "polySoftEdge", hidden: false, channels: &[ch("angle", F, Some(0.0), Some(180.0))] },
    OpInfo { ty: "polyProj", base: "polyProj", hidden: false, channels: &[ch("mode", ChanKind::Enum(&["planar", "cylindrical", "spherical", "automatic"]), None, None), ch("axis", ChanKind::Enum(AXES), None, None)] },
    OpInfo { ty: "polyCBoolOp", base: "polyCBoolOp", hidden: false, channels: &[ch("operation", ChanKind::Enum(BOOL_OPS), None, None)] },
    OpInfo { ty: "revolve", base: "revolve", hidden: false, channels: &[ch("axis", ChanKind::Enum(AXES), None, None), ch("startSweep", F, None, None), ch("endSweep", F, None, None), ch("sections", I, Some(1.0), Some(50.0)), Channel { key: "segments", kind: I, min: Some(1.0), max: Some(50.0), label: Some("Curve Segments") }] },
    OpInfo { ty: "loft", base: "loft", hidden: false, channels: &[ch("segments", I, Some(1.0), Some(50.0)), ch("close", B, None, None)] },
    OpInfo { ty: "extrude", base: "extrude", hidden: false, channels: &[ch("segments", I, Some(1.0), Some(50.0)), ch("scale", F, Some(0.0), None), ch("twist", F, None, None)] },
    OpInfo { ty: "planarTrim", base: "planarTrimSurface", hidden: false, channels: &[ch("segments", I, Some(1.0), Some(50.0))] },
];

/// Op description (history types and primitive generators).
pub fn info(ty: &str) -> Option<(&'static str, bool, &'static [Channel])> {
    if let Some(k) = crate::deformers::KINDS.iter().find(|k| **k == ty) {
        return Some((k, false, crate::deformers::channels(k)));
    }
    if let Some(o) = OPS.iter().find(|o| o.ty == ty) {
        return Some((o.base, o.hidden, o.channels));
    }
    primitives::gen_info(ty).map(|g| (if g.nurbs { nurbs_base(g.ty) } else { g.ty }, false, g.channels))
}

fn nurbs_base(ty: &str) -> &'static str {
    // history node names as in Maya: makeNurbSphere1 (not nurbsSphere2, which reads as a second object)
    match ty {
        "nurbsSphere" => "makeNurbSphere",
        "nurbsCube" => "makeNurbCube",
        "nurbsCylinder" => "makeNurbCylinder",
        "nurbsCone" => "makeNurbCone",
        "nurbsPlane" => "makeNurbPlane",
        "nurbsTorus" => "makeNurbTorus",
        _ => "makeNurb",
    }
}

pub fn is_generator(ty: &str) -> bool {
    primitives::gen_info(ty).is_some() || matches!(ty, "revolve" | "loft" | "extrude" | "planarTrim" | "polyCBoolOp")
}

pub fn nice_name(k: &str) -> String {
    if k == "t" {
        return "Weight".into();
    }
    let mut s = String::new();
    for (i, c) in k.chars().enumerate() {
        if i == 0 {
            s.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            s.push(' ');
            s.push(c);
        } else {
            s.push(c);
        }
    }
    s
}

/// Apply one history op to a mesh.
pub fn apply(ty: &str, pm: &PolyMesh, p: &Params, ctx: &dyn OpCtx) -> Result<OpOut, String> {
    if primitives::gen_info(ty).is_some() {
        return primitives::generate(ty, p).map(Into::into).ok_or_else(|| format!("unknown generator {ty}"));
    }
    let faces = || usize_list(p, "faces");
    let edges = || edge_list(p, "edges");
    let verts = || u32_list(p, "verts");
    Ok(match ty {
        "meshData" => {
            let d = p.get("data").ok_or("meshData without data")?;
            serde_json::from_value::<PolyMesh>(d.clone()).map_err(|e| e.to_string())?.into()
        }
        "polyTweak" => mesh::op_tweak(pm, &verts().unwrap_or_default(), &vec3_list(p, "deltas").unwrap_or_default()).into(),
        "polyExtrudeFace" => mesh::op_extrude_faces(
            pm,
            &faces().unwrap_or_default(),
            &mesh::ExtrudeParams {
                local_translate_z: num_or(p, "localTranslateZ", 0.0) + num_or(p, "thickness", 0.0),
                translate: DVec3::new(num_or(p, "translateX", 0.0), num_or(p, "translateY", 0.0), num_or(p, "translateZ", 0.0)),
                local_scale: DVec3::new(num_or(p, "localScaleX", 1.0), num_or(p, "localScaleY", 1.0), num_or(p, "localScaleZ", 1.0)),
                local_rotate: DVec3::new(num_or(p, "localRotateX", 0.0).to_radians(), num_or(p, "localRotateY", 0.0).to_radians(), num_or(p, "localRotateZ", 0.0).to_radians()),
                offset: num_or(p, "offset", 0.0),
                divisions: num_or(p, "divisions", 1.0).round().max(1.0) as u32,
                keep_faces_together: bool_or(p, "keepFacesTogether", true),
            },
        ),
        "polyExtrudeEdge" => mesh::op_extrude_edges(pm, &edges().unwrap_or_default(), num_or(p, "offset", 0.0), DVec3::new(0.0, num_or(p, "translateY", 0.0), 0.0)),
        "skinCluster" => crate::skin::apply(pm, p, ctx)?.into(),
        "polyBevel" => {
            let es = match edges() {
                Some(e) => e,
                None => pm.topo().edges.clone(),
            };
            let params = mesh::BevelParams {
                fraction: num_or(p, "fraction", 0.5),
                segments: num_or(p, "segments", 1.0).round().clamp(1.0, 50.0) as usize,
                depth: num_or(p, "depth", 1.0),
                mitering: mesh::BevelMitering::from_index(num_or(p, "mitering", 0.0).round() as i32),
                miter_along: mesh::BevelMiterAlong::from_index(num_or(p, "miterAlong", 0.0).round() as i32),
                chamfer: bool_or(p, "chamfer", true),
                subdivide_ngons: bool_or(p, "subdivideNgons", true),
                offset_as_fraction: bool_or(p, "offsetAsFraction", true),
                offset: num_or(p, "offset", 0.2),
                force_parallel: bool_or(p, "forceParallel", false),
                angle_tolerance: num_or(p, "angleTolerance", 180.0),
                merge_vertices: bool_or(p, "mergeVertices", false),
                merge_vertex_tolerance: num_or(p, "mergeVertexTolerance", 0.0),
                smoothing_angle: num_or(p, "smoothingAngle", 30.0),
            };
            let input_matrix = p
                .get("inputMatrix")
                .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                .filter(|a| a.len() == 16)
                .map(|a| crate::math::DMat4::from_cols_slice(&a));
            if bool_or(p, "worldSpace", false) {
                if let Some(m) = input_matrix {
                    // polyBevel3 worldSpace: Maya bevels the mesh under its creation-time world
                    // matrix and inverse-transforms the result, so object scaling doesn't stretch it.
                    let mut out = mesh::op_bevel_params(&pm.transformed(&m), &es, &params);
                    out.mesh = out.mesh.transformed(&m.inverse());
                    return Ok(out);
                }
            }
            mesh::op_bevel_params(pm, &es, &params)
        }
        "polySplitRing" => {
            let e = p.get("edge").and_then(|e| e.as_array()).ok_or("polySplitRing needs an edge")?;
            let a = e.first().and_then(|x| x.as_u64()).ok_or("bad edge")? as u32;
            let b = e.get(1).and_then(|x| x.as_u64()).ok_or("bad edge")? as u32;
            let opts = mesh::CutOptions {
                smoothing_angle: num_or(p, "smoothingAngle", 180.0).clamp(0.0, 180.0),
                subdivisions: num_or(p, "subdivision", 1.0).round().clamp(1.0, 100000.0) as u32,
                edge_flow: bool_or(p, "insertWithEdgeFlow", false),
                edge_flow_value: num_or(p, "adjustEdgeFlow", 1.0),
            };
            mesh::op_insert_edge_loop_with(pm, a, b, num_or(p, "t", 0.5), num_or(p, "multiple", 1.0) as u32, &opts)
        }
        "deleteComponent" => {
            if let Some(f) = faces() {
                mesh::op_delete_faces(pm, &f).into()
            } else if let Some(e) = edges() {
                mesh::op_delete_edges(pm, &e, bool_or(p, "cleanVertices", false)).into()
            } else {
                mesh::op_delete_vertices(pm, &verts().unwrap_or_default()).into()
            }
        }
        "polyMergeVert" => mesh::op_merge_vertices(pm, verts().as_deref(), num_or(p, "threshold", 0.001)).into(),
        "polyMergeCenter" => {
            let groups: Vec<Vec<u32>> = p
                .get("groups")
                .and_then(|g| g.as_array())
                .map(|g| g.iter().filter_map(|x| x.as_array().map(|a| a.iter().filter_map(|v| v.as_u64().map(|v| v as u32)).collect())).collect())
                .unwrap_or_default();
            mesh::op_merge_to_center(pm, &groups).into()
        }
        "polyChamferVtx" => mesh::op_chamfer_vertex(pm, &verts().unwrap_or_default(), num_or(p, "width", 0.25)),
        "polySplit" => {
            let pts: Vec<mesh::SplitPoint> = p
                .get("points")
                .and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|q| {
                            if let Some(v) = q.get("vertex").and_then(|v| v.as_u64()) {
                                return Some(mesh::SplitPoint::Vertex(v as u32));
                            }
                            if let Some(fi) = q.get("face").and_then(|v| v.as_u64()) {
                                let p = q.get("point")?.as_array()?;
                                let x = p.first()?.as_f64()?;
                                let y = p.get(1)?.as_f64()?;
                                let z = p.get(2)?.as_f64()?;
                                return Some(mesh::SplitPoint::Face(fi as usize, DVec3::new(x, y, z)));
                            }
                            let e = q.get("edge")?.as_array()?;
                            Some(mesh::SplitPoint::Edge(e.first()?.as_u64()? as u32, e.get(1)?.as_u64()? as u32, q.get("t").and_then(|t| t.as_f64()).unwrap_or(0.5)))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let opts = mesh::CutOptions {
                smoothing_angle: num_or(p, "smoothingAngle", 180.0).clamp(0.0, 180.0),
                subdivisions: num_or(p, "subdivision", 1.0).round().clamp(1.0, 100000.0) as u32,
                edge_flow: bool_or(p, "insertWithEdgeFlow", false),
                edge_flow_value: num_or(p, "adjustEdgeFlow", 1.0),
            };
            mesh::op_split_with(pm, &pts, &opts)
        }
        "polyCut" => {
            // Maya polyCut: cutPlaneRotate aims the plane's +Z normal; deleteFaces/extractFaces
            // act on its negative side. Our slice helper acts on the positive side, so the
            // internal plane normal is -Z and extraction moves along it.
            let center = DVec3::new(
                num_or(p, "cutPlaneCenterX", 0.0),
                num_or(p, "cutPlaneCenterY", 0.0),
                num_or(p, "cutPlaneCenterZ", 0.0),
            );
            let rot = [
                num_or(p, "cutPlaneRotateX", 0.0),
                num_or(p, "cutPlaneRotateY", 0.0),
                num_or(p, "cutPlaneRotateZ", 0.0),
            ];
            let node_n = (crate::math::quat_from_euler_deg(rot, "xyz") * DVec3::Z).normalize_or_zero();
            let internal_n = -node_n;
            let delete = bool_or(p, "deleteFaces", false);
            let extract = bool_or(p, "extractFaces", false);
            let mode = if delete {
                mesh::SliceMode::Delete
            } else if extract {
                mesh::SliceMode::Extract
            } else {
                mesh::SliceMode::Split
            };
            let fields = [
                num_or(p, "extractOffsetX", 0.5),
                num_or(p, "extractOffsetY", 0.5),
                num_or(p, "extractOffsetZ", 0.5),
            ];
            let offset = DVec3::new(internal_n.x * fields[0], internal_n.y * fields[1], internal_n.z * fields[2]);
            let allow: Option<Vec<bool>> = bool_or(p, "ignoreBackfaces", false).then(|| {
                let set: HashSet<usize> = p
                    .get("visibleFaces")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect())
                    .unwrap_or_default();
                (0..pm.f.len()).map(|i| set.contains(&i)).collect()
            });
            mesh::op_slice_plane_opts(pm, center, internal_n, mode, offset, allow.as_deref())
        }
        "polySlicePlane" => {
            fn vec3(p: &Params, k: &str) -> Option<DVec3> {
                let a = p.get(k)?.as_array()?;
                Some(DVec3::new(a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?))
            }
            let point = vec3(p, "point").ok_or("polySlicePlane needs a point")?;
            let normal = vec3(p, "normal").ok_or("polySlicePlane needs a normal")?;
            let delete = bool_or(p, "deleteFaces", false);
            let extract = bool_or(p, "extractFaces", false);
            let mode = if delete {
                mesh::SliceMode::Delete
            } else if extract {
                mesh::SliceMode::Extract
            } else {
                mesh::SliceMode::Split
            };
            let offset = vec3(p, "extractOffset").unwrap_or(DVec3::splat(0.5));
            let allow: Option<Vec<bool>> = bool_or(p, "ignoreBackfaces", false).then(|| {
                let set: HashSet<usize> = p
                    .get("visibleFaces")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect())
                    .unwrap_or_default();
                (0..pm.f.len()).map(|i| set.contains(&i)).collect()
            });
            mesh::op_slice_plane_opts(pm, point, normal, mode, offset, allow.as_deref())
        }
        "polyUVSet" => {
            // a full per-face UV set written by the UV Editor
            let mut m = pm.clone();
            if let Some(uv) = p.get("uv").and_then(|u| serde_json::from_value::<Vec<Option<Vec<glam::DVec2>>>>(u.clone()).ok()) {
                if uv.len() == m.f.len() {
                    m.uv = Some(uv);
                }
            }
            m.into()
        }
        "polySmoothFace" => mesh::subdivide(pm, num_or(p, "divisions", 1.0).round().clamp(0.0, 4.0) as u32, true).into(),
        "polySubdFace" => mesh::subdivide(pm, num_or(p, "divisions", 1.0).round().clamp(1.0, 4.0) as u32, false).into(),
        "polyTriangulate" => mesh::op_triangulate(pm, faces().as_deref()).into(),
        "polyQuad" => mesh::op_quadrangulate(pm, num_or(p, "angle", 30.0)).into(),
        "polyNormal" => mesh::op_reverse(pm, faces().as_deref()).into(),
        "polyPoke" => mesh::op_poke(pm, &faces().unwrap_or_else(|| (0..pm.f.len()).collect())),
        "polyCloseBorder" => mesh::op_fill_hole(pm, edges().as_deref()).into(),
        "polyMirror" => mesh::op_mirror(pm, num_or(p, "axis", 0.0) as usize, num_or(p, "position", 0.0), bool_or(p, "merge", true), num_or(p, "threshold", 0.001)).into(),
        "polyBridgeEdge" => {
            let owner = str_or(p, "owner", "");
            let owner_wm = ctx.world_matrix(owner);
            let ws = bool_or(p, "worldSpace", false);
            let curve_id = p.get("inputCurve").and_then(|v| v.as_str()).unwrap_or("");
            let input_curve = ctx.world_curve(curve_id).map(|c| if ws {
                c
            } else if let Some(m) = owner_wm {
                c.transformed(&m.inverse())
            } else {
                c
            });
            let taper_curve = p
                .get("taperCurve")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|k| {
                            let k = k.as_array()?;
                            let interp = k.get(2).and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f.max(0.0) as u64))).unwrap_or(1);
                            Some((k.first()?.as_f64()?, k.get(1)?.as_f64()?, interp as u32))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![(0.0, 1.0, 1)]);
            let opts = mesh::BridgeOpts {
                divisions: num_or(p, "divisions", 1.0).max(0.0).round() as u32,
                bridge_offset: num_or(p, "bridgeOffset", 0.0).round() as i32,
                start_vert1: num_or(p, "startVert1", -1.0).round() as i32,
                start_vert2: num_or(p, "startVert2", -1.0).round() as i32,
                smoothing_angle: num_or(p, "smoothingAngle", 30.0),
                twist: num_or(p, "twist", 0.0),
                taper: num_or(p, "taper", 1.0),
                curve_type: num_or(p, "curveType", 0.0).round().clamp(0.0, 2.0) as u32,
                direction: num_or(p, "direction", 0.0).round() as u32,
                source_direction: num_or(p, "sourceDirection", 0.0).round() as u32,
                target_direction: num_or(p, "targetDirection", 0.0).round() as u32,
                reverse: bool_or(p, "reverse", false),
                input_curve,
                taper_curve,
            };
            let wm = ws.then_some(owner_wm).flatten();
            let src = wm.map(|m| pm.transformed(&m)).unwrap_or_else(|| pm.clone());
            let mut out = mesh::op_bridge_opts(&src, faces().as_deref(), edges().as_deref(), &opts);
            if let Some(m) = wm {
                out = out.transformed(&m.inverse());
            }
            out.into()
        }
        "polySoftEdge" => mesh::op_soft_edge(pm, num_or(p, "angle", 180.0), edges().as_deref()).into(),
        "polyProj" => {
            let mode = match p.get("mode") {
                Some(serde_json::Value::Number(n)) => ["planar", "cylindrical", "spherical", "automatic"].get(n.as_u64().unwrap_or(0) as usize).copied().unwrap_or("planar"),
                _ => str_or(p, "mode", "planar"),
            };
            mesh::op_project_uv(pm, mode, num_or(p, "axis", 1.0) as usize, faces().as_deref()).into()
        }
        "polyCBoolOp" => {
            let a = ctx.world_mesh(str_or(p, "a", ""));
            let b = ctx.world_mesh(str_or(p, "b", ""));
            match (a, b) {
                (Some(a), Some(b)) => crate::booleans::boolean(&a, &b, num_or(p, "operation", 0.0) as usize)?.into(),
                _ => return Err("boolean input missing".into()),
            }
        }
        "revolve" => {
            let c = curve_param(p, "curve", ctx).ok_or("revolve: missing curve")?;
            curves::revolve(&c, num_or(p, "axis", 1.0) as usize, num_or(p, "startSweep", 0.0), num_or(p, "endSweep", 360.0), num_or(p, "sections", 8.0) as usize, num_or(p, "segments", 8.0) as usize).into()
        }
        "loft" => {
            let cs: Vec<Curve> = ids(p, "curves").iter().filter_map(|id| ctx.world_curve(id)).collect();
            if cs.len() < 2 {
                return Err("loft needs two curves".into());
            }
            curves::loft(&cs, num_or(p, "segments", 8.0) as usize, bool_or(p, "close", false)).into()
        }
        "extrude" => {
            let a = ctx.world_curve(str_or(p, "profile", "")).ok_or("extrude: missing profile")?;
            let b = ctx.world_curve(str_or(p, "path", "")).ok_or("extrude: missing path")?;
            curves::extrude_along(&a, &b, num_or(p, "segments", 8.0) as usize, num_or(p, "scale", 1.0), num_or(p, "twist", 0.0)).into()
        }
        "planarTrim" => {
            let cs: Vec<Curve> = ids(p, "curves").iter().filter_map(|id| ctx.world_curve(id)).collect();
            curves::planar(&cs, num_or(p, "segments", 8.0) as usize).into()
        }
        "cluster" | "softMod" => {
            let mut m = pm.clone();
            let mw = ctx.world_matrix(str_or(p, "owner", "")).unwrap_or(crate::math::DMat4::IDENTITY);
            let hw = ctx.world_matrix(str_or(p, "handle", "")).ok_or("cluster handle missing")?;
            if ty == "cluster" {
                crate::deformers::cluster(&mut m.v, mw, hw, p);
            } else {
                crate::deformers::soft_mod(&mut m.v, mw, hw, p);
            }
            m.into()
        }
        "ffd" => {
            let mut m = pm.clone();
            let h = str_or(p, "handle", "");
            let mw = ctx.world_matrix(str_or(p, "owner", "")).unwrap_or(crate::math::DMat4::IDENTITY);
            let lw = ctx.world_matrix(h).ok_or("lattice missing")?;
            let rig = ctx.node_rig(h).unwrap_or_default();
            let base = rig.get("base").and_then(|b| serde_json::from_value::<Vec<f64>>(b.clone()).ok()).filter(|b| b.len() == 16).map(|b| crate::math::DMat4::from_cols_slice(&b)).unwrap_or(lw);
            let div = [("sDivisions", 2.0), ("tDivisions", 5.0), ("uDivisions", 2.0)].map(|(k, d)| ctx.node_extra(h, k).unwrap_or(d).round().clamp(2.0, 12.0) as usize);
            let pts: Vec<[f64; 3]> = rig.get("pts").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
            let env = num_or(p, "envelope", 1.0) * ctx.node_extra(h, "envelope").unwrap_or(1.0);
            crate::deformers::ffd(&mut m.v, mw, lw, base, div, &pts, env);
            m.into()
        }
        "blendShape" => {
            let mut m = pm.clone();
            let owner = str_or(p, "owner", "").to_string();
            crate::deformers::blend_shape(&mut m.v, p, &|name| ctx.node_extra(&owner, name).unwrap_or(0.0), &|id| ctx.local_verts(id));
            m.into()
        }
        k if crate::deformers::KINDS.contains(&k) => {
            let mut m = pm.clone();
            let mw = ctx.world_matrix(str_or(p, "owner", "")).unwrap_or(crate::math::DMat4::IDENTITY);
            let hw = ctx.world_matrix(str_or(p, "handle", "")).ok_or("deformer handle missing")?;
            crate::deformers::apply(k, &mut m.v, mw, hw, p);
            m.into()
        }
        _ => return Err(format!("unknown op {ty}")),
    })
}

fn ids(p: &Params, k: &str) -> Vec<String> {
    p.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn curve_param(p: &Params, k: &str, ctx: &dyn OpCtx) -> Option<Curve> {
    ctx.world_curve(str_or(p, k, "")).or_else(|| p.get("curveData").and_then(|d| serde_json::from_value(d.clone()).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_ops_expose_and_parse_smoothing_and_subdivision() {
        for ty in ["polySplit", "polySplitRing"] {
            let (_, _, chans) = info(ty).unwrap();
            let keys: Vec<&str> = chans.iter().map(|c| c.key).collect();
            assert!(keys.contains(&"smoothingAngle"), "{ty} channels {keys:?}");
            assert!(keys.contains(&"subdivision"), "{ty} channels {keys:?}");
            assert!(keys.contains(&"insertWithEdgeFlow"), "{ty} channels {keys:?}");
            assert!(keys.contains(&"adjustEdgeFlow"), "{ty} channels {keys:?}");
        }
        let pm = primitives::generate("polyCube", &Params::new()).unwrap();
        let f = pm.f[0].clone();
        let mut p = Params::new();
        p.insert("points".into(), serde_json::json!([{"edge": [f[0], f[1]], "t": 0.5}, {"edge": [f[2], f[3]], "t": 0.5}]));
        p.insert("smoothingAngle".into(), serde_json::json!(0.0));
        p.insert("subdivision".into(), serde_json::json!(3));
        p.insert("insertWithEdgeFlow".into(), serde_json::json!(true));
        p.insert("adjustEdgeFlow".into(), serde_json::json!(1.5));
        let r = apply("polySplit", &pm, &p, &NoCtx).unwrap();
        let edges = r.select_edges.as_ref().unwrap();
        assert_eq!(edges.len(), 3, "subdivision should split the new cut edge into 3");
        let eh = r.mesh.edge_hard.as_ref().expect("smoothingAngle should harden new edges");
        assert!(edges.iter().all(|&(a, b)| eh.get(&mesh::ekey(a, b).to_string()) == Some(&true)));

        let mut p = Params::new();
        p.insert("edge".into(), serde_json::json!([f[0], f[1]]));
        p.insert("smoothingAngle".into(), serde_json::json!(0.0));
        p.insert("subdivision".into(), serde_json::json!(2));
        p.insert("insertWithEdgeFlow".into(), serde_json::json!(true));
        p.insert("adjustEdgeFlow".into(), serde_json::json!(1.5));
        let r = apply("polySplitRing", &pm, &p, &NoCtx).unwrap();
        let edges = r.select_edges.as_ref().unwrap();
        let base = mesh::op_insert_edge_loop(&pm, f[0], f[1], 0.5, 1);
        assert_eq!(edges.len(), base.select_edges.as_ref().unwrap().len() * 2);
        let eh = r.mesh.edge_hard.as_ref().expect("smoothingAngle should harden new loop edges");
        assert!(edges.iter().all(|&(a, b)| eh.get(&mesh::ekey(a, b).to_string()) == Some(&true)));
    }

    #[test]
    fn poly_bevel_channels_match_maya_order() {
        let (_, _, chans) = info("polyBevel").unwrap();
        let keys: Vec<&str> = chans.iter().map(|c| c.key).collect();
        assert_eq!(
            keys,
            [
                "offsetAsFraction",
                "forceParallel",
                "offset",
                "fraction",
                "segments",
                "depth",
                "mitering",
                "miterAlong",
                "chamfer",
                "angleTolerance",
                "subdivideNgons",
                "mergeVertices",
                "mergeVertexTolerance",
                "smoothingAngle",
            ]
        );
    }
}
