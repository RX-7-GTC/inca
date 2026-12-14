# Node reference: Inca vs Maya

A dated snapshot of the node types Inca creates today and how close each is to its Maya counterpart.
It is a living document: update the row when a node lands or changes. [PARITY.md](PARITY.md) tracks
the JS → Rust port; this file tracks Maya node parity, which is a separate axis.

- **Reference:** Maya 2020.4 Technical Documentation, *Nodes* section. This pass used the online
  Maya 2020 pages (`help.autodesk.com/cloudhelp/2020/ENU/Maya-Tech-Docs/Nodes/<type>.html`), which
  carry no point-release number; the 2020.4 offline help has the same section.
- **Checked against:** Inca 3.0.0, branch `3.0` at `d52cd13`.
- **How it was checked:** each node was created through MEL in a scratch scene and queried with
  `nodeType`. `createNode` accepts the shading nodes below, `transform` and `locator`, and
  nothing else (`commands.rs`, `createNode` / `shadingNode`). Attribute lists come from the node
  registries in `inca-core` (`ops.rs`, `primitives.rs`, `deformers.rs`, `materials.rs`,
  `scene.rs`, `dynamics.rs`). Maya names were checked against their 2020 node pages; for the rows marked **full**, the
  attribute names and defaults were compared one by one.

## Status

- **full**: `nodeType` returns Maya's type name, the node evaluates live (changing an attribute
  updates the result and undoes as one step), and every attribute that changes the result in
  Maya's Attribute Editor exists under Maya's long name with Maya's default. Attributes that every
  node of a family shares (`axis`, `createUVs` on poly primitives, `weightList` on deformers) are
  listed once in the group's notes and don't demote a row by themselves.
- **partial**: the node works, but at least one of the above doesn't hold. The note says which.
- **record**: Inca has the feature, but it is stored as data on another node, not as a node. It
  can't be named, queried with `nodeType`, or connected.

Columns:

- **Inca type**: what `nodeType` returns for the node (`-` if the name doesn't resolve).
- **Maya type**: the Maya 2020 node it stands for.
- **`createNode`**: whether `createNode <Maya type>` works. Most nodes are only made through their
  own command (`polyCube`, `cluster`, `pointLight` ...).

## Geometry and construction history

Shapes and the creation and history nodes that build them. Every history node reports its Maya type
to `nodeType`, can be edited in the Channel Box and the Attribute Editor, and re-evaluates the mesh
downstream. None of them can be made with `createNode`.

Family notes: poly primitives have no `axis`, `createUVs`, `texture` or `reverseTexture` (they are
always built along +Y with Maya's default UVs). The rows marked full match Maya's other attributes and
defaults. NURBS primitives and NURBS surface operations (`revolve`, `loft`, `extrude`, `planarSrf`)
produce **polygon** meshes: the shape reports `mesh`, not `nurbsSurface`.

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| `transform` | `transform` | translate, rotate, scale, rotateOrder, pivots, visibility | partial | Groups, containers and every handle (see below) also report `transform`. `createNode transform` works. |
| `mesh` | `mesh` | vertices, faces, UVs, normals, smooth mesh preview level | partial | `createNode mesh` fails. |
| `nurbsCurve` | `nurbsCurve` | degree, CVs, knots, periodic | partial | CV, EP, arc and Bezier curves all become this shape. |
| `polyCube` | `polyCube` | width, height, depth, subdivisionsWidth/Height/Depth | full | |
| `polySphere` | `polySphere` | radius, subdivisionsAxis, subdivisionsHeight | full | |
| `polyCylinder` | `polyCylinder` | radius, height, subdivisionsAxis/Height/Caps | partial | No `roundCap`. |
| `polyCone` | `polyCone` | radius, height, subdivisionsAxis/Height/Cap | partial | No `roundCap`. |
| `polyPlane` | `polyPlane` | width, height, subdivisionsWidth/Height | full | |
| `polyTorus` | `polyTorus` | radius, sectionRadius, twist, subdivisionsAxis/Height | full | |
| `polyPyramid` | `polyPyramid` | sideLength, numberOfSides | partial | No `subdivisionsHeight` / `subdivisionsCaps`. |
| `polyPrism` | `polyPrism` | length, sideLength, numberOfSides | partial | No `subdivisionsHeight` / `subdivisionsCaps`. |
| `polyPipe` | `polyPipe` | radius, height, thickness, subdivisionsAxis/Height | partial | No `subdivisionsCaps` / `roundCap`. |
| `polyHelix` | `polyHelix` | coils, height, width, radius, subdivisionsAxis, subdivisionsCoil, direction | partial | No `subdivisionsCaps` / `roundCap`. |
| `polyDisc` | — | radius, sides, subdivisions | partial | The 2020 Nodes reference has no `polyDisc` page. |
| `polyPlatonic` | `polyPlatonicSolid` | primitive, radius | partial | Type name differs from Maya's. |
| `polyType` | `type` (Type tool) | fontSize, extrudeDepth, curveResolution | partial | One node where Maya's Type tool builds a `type` + extrude network; Maya's type is a plug-in node, not in the 2020 Nodes reference. |
| `nurbsSphere`, `nurbsCube`, `nurbsCylinder`, `nurbsCone`, `nurbsPlane`, `nurbsTorus` | `makeNurbSphere`, `makeNurbCube`, `makeNurbCylinder`, `makeNurbCone`, `makeNurbPlane`, `makeNurbTorus` | radius / width, sections, spans, patches, ratios | partial | Named `makeNurbSphere1` ... like Maya, but `nodeType` returns `nurbsSphere` etc., and the output is a mesh. |
| `polyExtrudeFace` | `polyExtrudeFace` | thickness, translateX/Y/Z, localTranslateZ, offset, divisions, keepFacesTogether | partial | No local rotate / scale, no `taper`, `twist`. |
| `polyExtrudeEdge` | `polyExtrudeEdge` | offset, translateY | partial | |
| `polyBevel` | `polyBevel3` | offsetAsFraction, offset, fraction, segments, depth, mitering, miterAlong, chamfer, angleTolerance, subdivideNgons, mergeVertices, mergeVertexTolerance, smoothingAngle, forceParallel | partial | `polyBevel3` builds it, but the type reports `polyBevel` (Maya's older node). |
| `polySplitRing` | `polySplitRing` | weight (stored as `t`), multiple (number of edge loops) | partial | `weight` isn't under its Maya name. |
| `polySplit` | `polySplit` | split points | partial | |
| `deleteComponent` | `deleteComponent` | deleted components | full | |
| `polyMergeVert` | `polyMergeVert` | distance (`threshold`) | partial | Merge To Center makes a `polyMergeVert1` whose type is `polyMergeCenter`. |
| `polyChamferVtx` | — | width | partial | Named `polyChamfer1`; the 2020 Nodes reference has no Chamfer Vertex node. |
| `polySmoothFace` | `polySmoothFace` | divisions | partial | Only `divisions`; no continuity, boundary or UV options. |
| `polySubdFace` | `polySubdFace` | divisions | partial | |
| `polyTriangulate` | `polyTriangulate` | — | full | |
| `polyQuad` | `polyQuad` | angle | partial | |
| `polyNormal` | `polyNormal` | — | partial | Reverse only. |
| `polyPoke` | `polyPoke` | — | partial | No offset translate. |
| `polyCloseBorder` | `polyCloseBorder` | — | full | |
| `polyMirror` | `polyMirror` | axis, position, merge, threshold | partial | Maya names: `mirrorPosition`, `mergeMode`, `mergeThreshold`; no `cutMesh`, `axisDirection`, `flipUVs`. |
| `polyBridgeEdge` | `polyBridgeEdge` | divisions | partial | No twist, taper, curve type. |
| `polySoftEdge` | `polySoftEdge` | angle | partial | The command's default `angle` is 180 (Maya: 30). |
| `polyProj` | `polyPlanarProj`, `polyCylProj`, `polySphProj`, `polyAutoProj` | mode, axis | partial | One node with a `mode` where Maya has a node per projection. |
| `polyCBoolOp` | `polyCBoolOp` | operation (Union, Difference, Intersection) | partial | |
| `revolve` | `revolve` | axis, startSweep, endSweep, sections, segments | partial | Polygon output. |
| `loft` | `loft` | segments, close | partial | Polygon output. |
| `extrude` | `extrude` | segments, scale, twist | partial | Maya calls `twist` `rotation`; no `extrudeType`, `length`, `direction`. Polygon output. |
| `planarTrim` | `planarTrimSurface` | segments | partial | Type name differs; polygon output. |
| `polyTweak` | `polyTweak` | vertex deltas | partial | Hidden; moving mesh components adds one, but its name doesn't resolve. |
| `meshData`, `polyUVSet` | — | — | — | Hidden Inca internals (baked mesh data, UV set edits), no Maya node. |

## Shading

Created through `shadingNode` / `createNode` and the Hypershade. All are dependency nodes that
connect through `connectAttr`.

Family note: Maya's 2D textures inherit the `texture2d` Color Balance and Effects attributes
(`colorGain`, `colorOffset`, `defaultColor`, `alphaGain`, `alphaOffset`, `alphaIsLuminance`,
`invert`, `filter`, `filterOffset`). Inca has none of them, so no texture is **full** yet.

| Inca type | Maya type | Supported attributes | `createNode` | Status | Notes |
|---|---|---|---|---|---|
| `lambert` | `lambert` | color, transparency, ambientColor, incandescence, diffuse, bump | yes | partial | No `translucence`, `glowIntensity`; `normalCamera` is a `bump` amount. |
| `blinn` | `blinn` | lambert + eccentricity, specularRollOff, specularColor, reflectivity | yes | partial | As lambert; no `reflectedColor`. |
| `phong` | `phong` | lambert + cosinePower, specularColor, reflectivity | yes | partial | As blinn. |
| `standardSurface` | `standardSurface` | base, baseColor, diffuseRoughness, metalness, specular, specularColor, specularRoughness, specularIOR, transmission, transmissionColor, coat, coatRoughness, sheen, sheenColor, emission, emissionColor, opacity, thinWalled, bump | yes | partial | Subset: no subsurface, thin film, anisotropy, coat colour/IOR. |
| `surfaceShader` | `surfaceShader` | outColor, outTransparency | yes | partial | No `outGlowColor`, `outMatteOpacity`. |
| `file` | `file` | fileTextureName, colorSpace, placement | yes | partial | |
| `checker` | `checker` | color1, color2, contrast | yes | partial | Own attributes and defaults match Maya; missing only the `texture2d` family. |
| `ramp` | `ramp` | type, colour entries | yes | partial | No interpolation, noise or HSV controls. |
| `noise` | `noise` | color1, color2, frequency, amplitude | yes | partial | No noise type, ratio, octaves, threshold. |
| `grid` | `grid` | lineColor, fillerColor, uWidth, vWidth | yes | partial | No contrast. |
| `cloth` | `cloth` | uColor, vColor, gapColor, uWidth, vWidth, uWave, vWave, randomness, widthSpread, brightSpread | yes | partial | Defaults differ: Maya's `uColor` is 1,1,1 and `vColor` 0.5,0.5,0.5. |
| `fractal` | `fractal` | amplitude, ratio, threshold, levelMax, frequencyRatio, bias | yes | partial | No animated / time. |
| `mountain` | `mountain` | snowColor, rockColor, amplitude, snow/rockRoughness, boundary, snowAltitude, snowDropoff, snowSlope, depthMax | yes | partial | Own attributes and defaults match Maya; missing only the `texture2d` family. |
| `water` | `water` | numberOfWaves, waveTime, waveVelocity, waveAmplitude, waveFrequency, subWaveFrequency, smoothness, windU/V | yes | partial | No ripple attributes. |
| `bulge` | `bulge` | uWidth, vWidth | yes | partial | Own attributes and defaults match Maya; missing only the `texture2d` family. |
| `ocean` | `ocean` | colorMode, numFrequencies, waveLengthMin/Max, waveHeight, waveTurbulence, wavePeaking, waveDirSpread, windU/V, scale, time, observerSpeed, foamThreshold, foamEmission | yes | partial | No wave height / turbulence / peaking ramps. |
| `place2dTexture` | `place2dTexture` | coverage, translateFrame, rotateFrame, mirror, wrap, stagger, noise, repeat, offset, rotateUV | yes | partial | |
| `shadingEngine` | `shadingEngine` | members, surfaceShader | no | partial | Made with each material (`blinn1SG`); `initialShadingGroup` exists. |

## Lights and cameras

Made by their commands (`pointLight`, `camera` ...); `createNode` fails for all of them. The
transform reports `transform` and the shape reports the light type, as in Maya.

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| `ambientLight` | `ambientLight` | color, intensity, ambientShade | partial | No emit / shadow attributes. |
| `directionalLight` | `directionalLight` | color, intensity, shadows, shadowRadius, shadowColor | partial | Shadows are on/off + radius, not depth-map or raytrace settings. |
| `pointLight` | `pointLight` | color, intensity, decayRate, shadows, shadowRadius | partial | As above. |
| `spotLight` | `spotLight` | color, intensity, decayRate, coneAngle, penumbraAngle, dropoff, shadows, shadowRadius | partial | No barn doors, decay regions. |
| `areaLight` | `areaLight` | color, intensity, decayRate, shadows | partial | |
| `skyDomeLight` | `aiSkyDomeLight` (Arnold) | color, intensity, textureFile, showBackground | partial | No native Maya 2020 node; closest is Arnold's. |
| `camera` | `camera` | focalLength, near, far, orthographic, orthoWidth, coi, horizontal/verticalFilmAperture | partial | Channel names aren't Maya's (`nearClipPlane`, `farClipPlane`, `orthographicWidth`, `centerOfInterest`); new-camera defaults differ (`orthoWidth` 30, `coi` 10; Maya 10 and 5). No filmFit, fStop / depth of field, overscan. |

## Animation

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| — | `animCurveTL`, `animCurveTA`, `animCurveTU` | keys, tangents, infinity | record | Keys live on the animated node; `pCube1_translateX` doesn't resolve. `.ma` export writes them as typed `animCurveT*` nodes. |
| `animLayer` | `animLayer` | weight, mute, solo, lock, override, passthrough, rotation/scaleAccumulationMode, ghost, ghostColor | partial | `createNode animLayer` fails. |
| `animBlendNode` | `animBlendNodeAdditiveDL`, `animBlendNodeAdditiveRotation` ... | inputA, inputB, weight, output | partial | One generic type where Maya has one per value type. Layer curves are `animCurve` dependency nodes. |
| — | `expression` | per-channel expression source | record | No `expression` command (`Cannot find procedure`); expressions are set per channel. |
| — | `animCurveUL` ... (driven keys) | driver, driven, keys | record | `setDrivenKeyframe` stores the keys on the driven node. |
| — | `motionPath` | curve, follow, frontAxis, upAxis, uValue | record | `pathAnimation` stores it on the animated node and keys `uValue`. |

## Deformers and rigging

Deformers are history nodes on the mesh (`nodeType bend1` returns `bend`). None can be made with
`createNode`. Their handles are transforms, as in Maya, but Inca gives them no shape node: Maya puts
a `deformBend`, `clusterHandle`, `softModHandle` or `lattice` shape under each one.

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| `bend`, `flare`, `sine`, `squash`, `twist`, `wave` | `nonLinear` + `deformBend`, `deformFlare`, `deformSine`, `deformSquash`, `deformTwist`, `deformWave` | envelope + each type's own (curvature, start/endFlareX/Z, amplitude, wavelength, dropoff, factor, expand, maxExpandPos, start/endAngle, min/maxRadius, low/highBound) | partial | The history node is typed by deformer (Maya: one `nonLinear` type); the handle has no `deformBend` etc. shape. |
| `cluster` | `cluster` + `clusterHandle` | envelope, weights | partial | The handle has no `clusterHandle` shape. |
| `softMod` | `softMod` + `softModHandle` | envelope, falloffRadius | partial | The handle has no `softModHandle` shape. |
| `ffd` | `ffd` + `lattice` + `baseLattice` | envelope, divisions | partial | `ffd1Lattice` has no `lattice` shape; no `ffd1Base`. |
| `blendShape` | `blendShape` | envelope, target weights | partial | No in-betweens. |
| `skinCluster` | `skinCluster` | influences, weights, maximumInfluences | partial | `envelope` not exposed. `.ma` export writes it. |
| `joint` | `joint` | translate, rotate, scale, jointOrient, rotateAxis, radius | partial | |
| — (`transform`) | `ikHandle`, `ikEffector`, `ikRPsolver`, `ikSCsolver` | start / end joint, solver, ikBlend, twist, poleVector | partial | `ikHandle1` reports `transform` (in Maya `ikHandle` is its own transform type); no effector node; the solver is a string, not a solver node. |
| — | `parentConstraint`, `pointConstraint`, `orientConstraint`, `scaleConstraint`, `aimConstraint`, `poleVectorConstraint` | targets, weights, maintainOffset, aimVector, upVector | record | The command returns `drvB_parentConstraint1`, but that name doesn't resolve. |
| — | `HIKCharacterNode` ... | skeleton, character definition, control rig, retarget source | record | HumanIK lives in the scene's character records. |

## Dynamics

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| — (`transform`) | `pointEmitter` + `particle` | emitterType (omni, directional, volume, surface), rate, speed, spread, lifespan, direction, color, endColor, size, seed | partial | Emitter reports `transform` (Maya's `pointEmitter` is its own transform type); the particles have no `particle` shape. |
| — (`transform`) | `gravityField`, `dragField`, `turbulenceField`, `radialField`, `vortexField`, `airField` | fieldType, magnitude, direction, frequency, maxDistance, attenuation | partial | `gravityField1` reports `transform` (Maya's fields are their own transform types). |
| — | `rigidBody` | active / passive, mass, bounciness, friction | record | Stored on the mesh; `rigidBody_rb1` doesn't resolve. |

## Utilities and scene nodes

| Inca type | Maya type | Supported attributes | Status | Notes |
|---|---|---|---|---|
| `locator` | `locator` | — | partial | Shape reports `locator`; no `localPosition` / `localScale`. `createNode locator` works. |
| `transform` | `container` | published attributes, members | partial | Inca makes a DAG transform; Maya's `container` is a non-DAG node. |
| — (`transform`) | `distanceDimShape` | startPoint, endPoint, distance | partial | `distanceDimension1` is a transform, as in Maya, but has no `distanceDimShape` shape. |
| `displayLayer` | `displayLayer` | visibility, displayType, playback, enabled, shading, texturing, lod, color, members | partial | `createNode displayLayer` fails. |
| `layerManager` | `displayLayerManager` | — | partial | Type name differs. |

## Important gaps

Not a full list of missing Maya nodes, only the ones that block common Maya workflows or scripts:

1. **Utility nodes**: no `multiplyDivide`, `plusMinusAverage`, `condition`, `reverse`,
   `blendColors`, `clamp`, `remapValue`, `setRange`. Node-based rigging needs these.
2. **`createNode`** only knows shading nodes, `transform` and `locator`. Scripts that build
   networks with `createNode` fail on everything else.
3. **Records, not nodes**: constraints, animation curves, expressions, driven keys, motion paths and
   rigid bodies can't be named, listed with `ls -type` or connected.
4. **Handles without their Maya types**: IK handles, emitters and fields report `transform`, where
   Maya has `ikHandle`, `pointEmitter` and `gravityField` etc.; deformer handles, lattices and
   distance tools have no shape node under the transform.
5. **No NURBS surfaces**: NURBS primitives and surface operations produce polygon meshes.
6. **`nurbsSurface`, `subdiv`, `nParticle`, `nCloth`, `follicle`, `hairSystem`** and other
   shape types are missing.
