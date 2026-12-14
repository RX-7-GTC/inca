# Cached Playback / image-plane caching point — implementation guide

Status: **not implemented** (planned after 3.0). This is the research and design note
for adding Maya 2020's Cached Playback behaviour for image planes.

## 1. What Maya 2020 does

Maya 2020's **Cached Playback** is a scene-level evaluation cache. When it is active, a thin
status line appears on the Time Slider (blue by default for valid cached frames) and fills as a
background process caches the timeline. Playback restores cached values instead of re-evaluating
the scene. Editing animation invalidates the affected frames and the cache refills them.

The blue Time Slider bar is **not** the image plane's `frameCache` attribute:

- `imagePlane.frameCache` is the image-plane node's per-plane read cache (how many decoded frames
  read from disk are kept). This is what Inca already implements as an LRU in `Gpu`.
- Cached Playback is the **Evaluation Cache**: scene-level, per-timeline-frame, filled in the
  background, with invalidation, memory limits, and a Time Slider status line.

`imagePlane` is one of Maya's **caching points**: when Use Image Sequence is on (movie image planes
force it), Maya loads the image-plane frames in the background and stores the per-frame output in the
Evaluation Cache. The old behaviour loaded images on first playback; Maya 2020's background fill is
what makes the blue bar grow after importing a movie or sequence. Autodesk recommends 8-bit images
for image-plane caching, and Cached Playback works only in **Evaluation Cache** mode (not the VP2
hardware/software cache modes).

### Maya 2020 references used

- Whitepaper: <https://download.autodesk.com/us/company/files/MayaCachedPlayback/2020/MayaCachedPlaybackWhitePaper.html>
  (sections: Evaluation Cache, Caching Points, Background Filling / Playback, Cache Invalidation,
  Options/Color Options for the Cache Display in the Time Slider).
- Installed UI sources:
  - `Python/Lib/site-packages/maya/plugin/evaluator/CacheUiTimesliderPreferences.py`
  - `.../cache_optionvar_states_res.py`, `cache_preferences_res.py`, `CacheUiColour.py`
  - `.../cache_preferences.py` (fill type/direction values)
- Installed scripts:
  - `scripts/others/buildImagePlaneMenu.mel`
  - `scripts/others/importImagePlane.mel`
  - `scripts/others/importMovieImagePlane.mel`
  - `scripts/AETemplates/AEimagePlaneTemplate.mel` (`AEassignImageCB`)
- Local command docs: `help/Commands/cacheEvaluator.html`, `help/Nodes/imagePlane.html`.

Maya 2020 optionVar defaults observed from the installed Python/optionVars:

| optionVar | default | meaning |
| --- | --- | --- |
| `cachedPlaybackEnable` | `1` | Cached Playback enabled |
| `cachedPlaybackMode` | `evaluationCache` | preferred cache mode |
| `cachedPlaybackFillType` | `syncAsync` | "Playback & Background" |
| `cachedPlaybackFillDirection` | `bidirectional` | forward & backward |
| `cachedPlaybackMemoryThreshold` | `50.0` | % of RAM guard threshold |
| `cachedPlaybackResourceGuard` | `1` | stop caching at the memory limit |
| `cachedPlaybackDiscardFramesOutOfRange` | `1` | drop cache outside the playback range |
| `cachedPlaybackShowCacheStatus` | `1` | show the status line |
| `cachedPlaybackPosition` | `below` | below the timeline |
| `cachedPlaybackHeight` | `2` | bar height |
| `cachedPlaybackShowInvalidatedFrames` | `0` | show invalidated frames |
| `cachedPlaybackShowCachedSubframes` | `1` | show cached subframes |
| `cachedPlaybackShowWarningFrames` | `1` | show warning frames |
| `cachedPlaybackShowWarningMessages` | `1` | show diagnostic messages |

Status-line color names (`displayRGBColor`): `cachedPlaybackCachedFrames` (blue),
`cachedPlaybackUncachedFrames`, `cachedPlaybackInvalidatedFrames`, `cachedPlaybackWarningFrames`,
`cachedPlaybackCachedSubframes`, `cachedPlaybackInvalidatedSubframes`,
`cachedPlaybackFramesOPACITY`. Dynamics has its own cached line (`cachedPlaybackCachedFxFrames`).

`cacheEvaluator` controls the configuration in MEL/Python (e.g. `cacheEvaluator -q -safeModeMessages`).

## 2. Scope

Recommended scope for Inca: **the image-plane caching point only** — background-cached image-plane
frames, per-frame state, timeline status line, invalidation, and a memory cap. Do **not** attempt a
full scene-wide Evaluation Cache in the first pass.

In scope:

- Movie and image-sequence image planes (the frames that currently decode synchronously).
- Per timeline frame state and background fill.
- Timeline status line for the active camera's image planes.
- Invalidation on image-plane / timing / range edits and undo/redo.
- Memory budget, eviction, warning/error state.

Out of scope for the first pass (these are full Cached Playback):

- Caching meshes, deformers, transforms, skin, dynamics, or arbitrary node datablocks.
- Evaluation-graph-based range invalidation and background evaluation contexts.
- VP2 hardware/software cache, hybrid cache, dynamics status line, subframes.
- Safe mode for unsupported nodes, cache HUD, full `cacheEvaluator` command surface.

Full parity with the caching-point system (not just image planes) would require a plug-level
evaluation graph and datablock snapshot/restore. Inca currently evaluates animation with a monolithic
`Scene::set_time` → `apply_anim` pass that writes values into `Shape` fields; that is a core
architecture change, noted at the end of this document.

## 3. Current Inca implementation (starting point)

### Data model — `crates/inca-core/src/scene.rs`

`ImagePlaneShape` has the relevant movie/sequence fields:

- `ty`: `0` Image File, `1` Texture, `2` Movie.
- `image_name`, `use_frame_extension`, `frame_extension`, `frame_offset`, `frame_in`, `frame_out`,
  `frame_cache`, `display_mode`, `frame_visibility`, `look_through_camera`, placement fields.
- `current_image()` resolves the zero-padded image sequence filename from
  `frame_extension + frame_offset` when `use_frame_extension` is on.
- `movie_frame()` resolves the 1-based movie frame: clamp `frame_extension` to
  `frame_in`/`frame_out` (when >= 0), add `frame_offset`, clamp to >= 1.
- `sync_movie_timeline(anim_start, current)` implements Maya's `importMovieImagePlane.mel` setup:
  `frame_in = min(0, anim_start as i32)`, `frame_offset = 1 - start`, `frame_extension = current`.

`crates/inca/src/vp_ui.rs` (Import Movie / Replace Movie) additionally inserts a per-node expression
`frameExtension = frame` (into `Node::expressions`) and calls `Scene::apply_expressions()`. With the
`set_compound` integer coercion in `scene.rs`, integer shape channels can be driven by expressions
and keys. `Scene::set_time(t)` → `apply_anim()` → `apply_expressions()` therefore updates
`frame_extension` as the timeline moves. This is the equivalent of Maya's `timeToUnitConversion`
connection when Use Frame Extension is enabled.

`TimeState` (`Scene::time`): `current`, `start`, `end`, `anim_start`, `anim_end`, `fps`, `playing`,
`loop`, `auto_key`, `play_every`. `TimeState::default()` is `start=1, end=120, anim_start=1,
anim_end=200, fps=24`.

### Movie decoding — `crates/inca-core/src/movie.rs`

- `ffmpeg_status()`: checks `ffmpeg` and `ffprobe -version` on `PATH`; cached in a `OnceLock`.
- `movie_size(path)`: `ffprobe` width/height; cached per path.
- `decode_frame(path, frame)`: 1-based frame; runs
  `ffmpeg -v error -nostdin -noautorotate -an -i <path> -vf select=eq(n\,index) -frames:v 1 -f rawvideo -pix_fmt rgba -`.
  It decodes from the start of the movie on every call. This is fine for static/occasional use, but
  too slow to fill a range in the background — see Phase 1.
- `MOVIE_EXTENSIONS` / `is_movie_path` and `MovieFrame { width, height, pixels }`.
- Windows `CommandExt::creation_flags(0x0800_0000)` keeps FFmpeg from flashing a console.

Maya's own 2020 install ships ancient FFmpeg libraries (`avcodec-53.dll`, `avformat-53.dll`, …) plus
a `quicktimeShim.exe`. Inca intentionally does **not** bundle FFmpeg: movie planes require user
FFmpeg/FFprobe on `PATH`, and the Attribute Editor shows the warning when they are absent.

### Rendering and caching — viewport

`crates/inca/src/viewport/mod.rs`, `image_plane_draws`:

- Builds image-plane draws for each viewport build. Movie branch:
  - resolve `image_name` via `inca_core::sky::resolve_path(project, file)`;
  - `frame = p.movie_frame()`;
  - cache key `movie:{resolved}:{frame}`;
  - if `Gpu::image_plane_texture_dims(&key)` has the texture, reuse it;
  - otherwise call `inca_core::movie::decode_frame` synchronously and upload with
    `Gpu::image_plane_texture_rgba(&key, w, h, &pixels)`.
- Image-file/sequence branch uses path keys through `image_plane_texture[_ex]`; texture-source
  planes use hashed keys (`texture:{id}:{hash}`, `texture-placed:{id}:{hash}`).
- After the loop, `frames: Vec<(plane_id, key, frame_cache)>` is passed to
  `Gpu::touch_image_frame` and `Gpu::forget_image_planes` for the per-plane frame-cache LRU.

`crates/inca/src/viewport/gpu.rs`:

- `image_texs: HashMap<String, (wgpu::Texture, wgpu::TextureView, [u32; 2])>`
- `image_bgs: HashMap<String, wgpu::BindGroup>` keyed `"{key}|f{filter}"`
- `image_frames: HashMap<String, VecDeque<String>>` per-plane LRU of texture keys
- `record_frame(q, key, limit)` pure LRU helper; `touch_image_frame`, `forget_image_planes`,
  `drop_image_texture`; `image_plane_texture_dims` for a cache hit without decoding.
- `store_image_plane_texture` uploads RGBA8 and builds a CPU box-filtered mip chain.

Consequences today: the first access to each movie frame blocks the UI thread while FFmpeg decodes
from frame 0; the `frameCache` LRU only bounds GPU textures that have already been decoded; a hidden
plane does not upload; and nothing prefetches ahead or knows about timeline-frame state.

### Timeline and playback — `crates/inca/src/timeline.rs`, `app.rs`

- `time_slider` allocates a 30 px-high slider (`ui.allocate_exact_size(vec2(w, 30.0), …)`) and calls
  `slider_canvas`.
- `slider_canvas` maps time to x with `pad = 8.0`, `t0 = s.time.start`,
  `t1 = s.time.end.max(s.time.start + 1.0)` (`x_of` / `t_of`), draws ticks, key ticks, playhead and
  range selection.
- `IncaApp::tick_playback` (`app.rs`) advances `time.current` with `play_dir`, handles loop modes
  (`continuous`, `once`, `oscillate`), and calls `s.set_time(t.round())`.
- View menu items: `vp_ui.rs::panel_menus` → `menu_submenu("Image Plane", …)` with
  `Import Image...`, `Import Movie...`, `Image Plane Attributes`.
- Import helpers in `vp_ui.rs`: `import_movie_plane_for_camera`,
  `create_image_plane_from_file(..., movie = true)`, `replace_image_plane_movie`.

### Edit / invalidation notes

- `Scene::touch()` bumps `Scene::rev` and sets `modified = true`.
- `Scene::set_time(t)` bumps `rev` directly (does **not** set `modified`).
- However `set_attr_ex` calls `touch()`, and `apply_anim`/`apply_expressions` call `set_attr_ex`
  whenever an animated/expressed value changes. During playback with `frameExtension = frame`,
  `touch()`/`rev` therefore change every frame. **Do not use `Scene::rev` or `Scene::modified` as
  the sole cache-edit signal.** Use an explicit plane signature (section 5).
- Undo/redo uses `checkpoint` / `undo` / `redo` snapshots (`snapshot_data`, `restore`); scene
  new/open/close and project changes also reset state.
- `Gpu::touch_image_frame` evicts GPU textures not used by the current viewport draw list. The new
  decoded-frame cache is separate from that draw list.

## 4. Proposed architecture

Keep the work split into three layers so most of it is testable without a GPU or FFmpeg:

```
UI thread (Scene, IncaApp)                     Worker thread(s)                 UI/render thread
---------------------------                    ----------------                 ----------------
plane state / timeline frames  --job snapshot-->  decode source
drain results each frame       <--results chan---  (persistent ffmpeg or image::open)
ImageFrameCache state/budget                       decoded RGBA + dimensions
Gpu upload lazily in image_plane_draws  <---- cached pixels
timeline status bar reads per-frame state
```

### 4.1 `ImageFrameCache` (new core module, pure logic first)

Suggested location: `crates/inca-core/src/image_cache.rs` (or app-side if it needs app types; prefer
core so unit tests do not need egui/wgpu). Keep all policy here and test it:

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FrameState { Uncached, Pending, Cached, Invalidated, Warning }

pub struct FrameSlot {
    pub image_key: String,      // "movie:<path>:<frame>" or resolved sequence file
    pub state: FrameState,
    pub bytes: usize,
    pub last_used: u64,
}

pub struct ImageFrameCache {
    frames: HashMap<(String /*plane id*/, i32 /*timeline frame*/), FrameSlot>,
    pixels: HashMap<String /*image_key*/, DecodedFrame>, // shared by identical image keys
    bytes: usize,
    budget: usize,
    clock: u64,
    generation: u64,
}

pub struct DecodedFrame { pub width: u32, pub height: u32, pub pixels: Vec<u8> }
```

Decisions to make explicit while implementing:

- **Key by `(plane_id, timeline_frame)` for state, by `image_key` for pixels.** Two planes showing
  the same movie frame share pixels. When pixels are evicted or invalidated, every slot referencing
  that key must be invalidated (or refcounted).
- **CPU pixels are the cache of record.** GPU textures remain in `Gpu.image_texs` and are uploaded
  lazily from cached pixels. Decide a memory policy: either count both CPU prefetched frames and GPU
  textures against one budget, or budget the CPU cache (Maya's evaluation cache holds the
  bitmap/datablock output) and keep the existing `frameCache` limit for GPU textures. Do not silently
  double-count 4K frames without a policy: 4096×2160 RGBA is ~35 MB per frame plus ~33% for mips;
  the 50% RAM guard would be hit quickly otherwise. A simple first rule: CPU cache budget handles
  prefetched frames; GPU textures are bounded by the existing per-plane `frameCache` LRU; document
  it in the AE/preferences if needed.
- **States**: `Cached` = valid decoded pixels available; `Pending` = worker asked to decode;
  `Invalidated` = previously cached, now stale (Maya only shows this if "Show invalidated frames"
  is enabled); `Warning` = could not cache (decode failed, missing FFmpeg, budget reached). Display
  `Pending` as uncached. `Uncached` is the initial state.
- **Budget/eviction**: global LRU across pixels (or per plane), bounded by bytes; when full, evict
  least-recently-used frames that are not pinned by the current job/current frame, update referencing
  slots to `Uncached` or `Warning`. Mirror Maya's defaults if desired (`50%` RAM guard, but for an
  image-plane-only cache pick a smaller conservative default and make it configurable).
- API sketch: `plan_jobs(...)`, `mark_pending(key)`, `insert_decoded(plane, timeline_frame,
  image_key, DecodedFrame)`, `pixels(image_key) -> Option<&DecodedFrame>`,
  `state(plane, timeline_frame) -> FrameState`, `invalidate_plane(id)`, `invalidate_all()`,
  `set_budget(bytes)`, `flush()`.

Keep a pure helper for the timeline frame → image mapping so the worker never sees `Scene`:

```rust
/// Only background-cache planes whose Frame Extension is driven by the default
/// `frameExtension = frame` expression (the Import Movie setup) in phase 1.
fn movie_frame_for_timeline(p: &ImagePlaneShape, timeline_frame: i32) -> i32 {
    // clamp(timeline_frame, frame_in, frame_out) + frame_offset, >= 1
}
```

For sequences with a static `frameExtension` there is nothing to prefetch; for keyed/custom
`frameExtension` expressions the mapping is not linear — either skip background caching for those
planes in phase 1 (fall back to today's on-demand decode) or sample the mapping on the UI thread
using the existing expression/curve evaluators. For the default Import Movie case the mapping is
known (`frameExtension = frame`), so the worker job can simply be a list of
`(timeline_frame, image_key, source_frame)` entries.

### 4.2 Background fill worker

- One worker (or at most 2) per `IncaApp`/session, created lazily when a cacheable plane exists.
- UI thread builds immutable `FillJob` snapshots: generation, plane id, source
  (movie path + `ffprobe` size, or sequence template info), timeline range
  (`time.start..=time.end`, respecting `cachedPlaybackDiscardFramesOutOfRange`), ordered frame list
  (Maya default: bidirectional around current time; phase 1 may start with forward from the current
  frame or animation start).
- Communication: `std::sync::mpsc` channels (no new dependency) or an `Arc<Mutex<…>>` queue. Include
  a generation id on every job/result and discard stale results. Cancellation via `AtomicU64`
  generation plus killing the FFmpeg child process.
- **Never send `&Scene`, `&mut Gpu`, or egui/wgpu types to the worker.** Send only paths, sizes,
  frame indices, and pixel results.

#### Persistent movie decoding (Phase 1 prerequisite)

`movie::decode_frame` starts a new FFmpeg and decodes from frame 0 on every call. For sequential
filling, use a long-lived process instead:

```
ffmpeg -v error -nostdin -noautorotate -an -i <path> -f rawvideo -pix_fmt rgba -
```

- `movie_size(path)` gives `width, height`; each frame is exactly `width * height * 4` bytes on
  stdout. Read with `Read::read_exact` into a buffer; frame index is 0-based.
- Read/discard frames until the desired start, then stream sequentially. For a forward fill this is
  one process for the whole range. For a jump/backward fill, restart the process (optionally with
  `-ss <seconds>` before `-i` for keyframe-accurate seeking or decode-and-discard for frame
  accuracy; measure both).
- Kill and reap the child on cancellation/drop; drain stderr so a full stderr pipe cannot deadlock the
  child. Reuse the Windows no-console creation flags from `movie.rs` (move the helper to a shared
  `pub(crate)` function).
- Keep `decode_frame` for one-off/static use and for the viewport's synchronous fallback.
- Image sequences: decode with `image::open` in the worker; apply the same max-dimension cap and
  color handling as the viewport image loader. Factor the shared "load file to RGBA
  (capped/raw-aware)" logic out of `gpu.rs::image_plane_texture_ex` so worker and renderer produce
  identical pixels.
- Failure to start FFmpeg or missing tools: mark frames `Warning`, surface the message in the AE
  (already shown when `ffmpeg_status()` fails), and stop scheduling that plane; do not spin.

### 4.3 Playback and viewport integration

- Drain worker results once per app frame (alongside `tick_playback`/before painting) into
  `ImageFrameCache`. Keep the UI thread the only owner of `ImageFrameCache`, `Scene`, and `Gpu`.
- In `image_plane_draws`'s movie branch (and sequence branch if cached):
  1. Compute the plane's timeline frame (`s.time.current.round() as i32`; the cache is keyed by
     integer timeline frames).
  2. If a GPU texture for the image key already exists (`image_plane_texture_dims`), use it.
  3. Else if the cache has decoded pixels for the requested timeline frame/image key, upload with
     `image_plane_texture_rgba` and reuse.
  4. Else fall back to synchronous `movie::decode_frame` / image load so a frame is never blank while
     the worker fills; this preserves current behaviour and correctness. Intermediate option: while
     playing, prefer showing the last cached frame / skip synchronous decode to avoid hitches, but
     document the trade-off.
- `Touch`/`frameCache`: continue calling `touch_image_frame` for GPU keys used in the current
  viewport. The CPU cache is independent and survives GPU eviction (so revisiting a frame is a fast
  upload, not a re-decode) until its own budget evicts it.
- Keep draws viewport-independent: background caching belongs to the app/session, not to one
  viewport. `image_plane_draws` is called per viewport; downloading/uploading only on demand is fine.
- Hidden planes / non-active cameras: the cache worker should still follow the plane's timeline
  frames if it is part of the active camera's cache scope; decide whether hidden/non-visible planes
  are cached (Maya caches caching points in the scene, not only visible ones). For phase 1 limit to
  image planes on the active/visible cameras or all scene image planes — document the choice.

### 4.4 Invalidation

No evaluation graph exists for animation, so invalidation is coarse in phase 1:

- Build a **PlaneSignature** on the UI thread from everything that determines the frame mapping:
  `image_name`, `ty`, `frame_in`, `frame_out`, `frame_offset`, `use_frame_extension`, the
  `frameExtension` expression source (if any), the hash/identify of anim curves targeting this node's
  `frameExtension`, `time.anim_start`, `time.start`, `time.end`, project path. Do **not** include the
  current value of `frame_extension` for time-driven expressions (it changes every frame).
- If the signature for a plane differs from the active job's signature: cancel the job, mark that
  plane's frames `Invalidated`/`Uncached`, clear its job, and schedule a new fill. Displaying
  `Invalidated` only matters when "Show invalidated frames" is on; otherwise show them as uncached.
- Add explicit invalidation calls where edits already go through narrow paths:
  - AE image-plane edit block in `panels.rs` (`plane != orig` branch);
  - `vp_ui.rs` import/replace image and movie callbacks;
  - MEL `setAttr`/`setExpression`/delete/undo/redo (a signature check covers missed hooks within a
    frame, but an immediate invalidation avoids showing stale frames for a frame);
  - scene new/open/close/reset and project folder change: flush everything;
  - timeline range change: stop job, drop/invalidate out-of-range frames (Maya default
    `cachedPlaybackDiscardFramesOutOfRange = 1`).
- Image sequence files changed on disk: decide whether to include mtime/size in the image key
  (recommended if cheap) or document that reload requires re-import/changing the frame range.
- Undo/redo restores scene snapshots; treat it like any edit: signatures change or explicit
  invalidate-all is safe (coarse is acceptable for phase 1).

### 4.5 Timeline status line UI

- `crates/inca/src/timeline.rs`: `time_slider` allocates the slider; `slider_canvas` paints. Add a
  separate thin strip (Maya default below the timeline) instead of painting over ticks/keys:
  - Allocate the strip height when the cache bar is shown (e.g. 4–6 px + spacing) and paint it with
    the same `t0/t1/pad` mapping as `slider_canvas`. Factor the mapping into a small shared helper
    so the bar and slider cannot drift.
  - For each integer timeline frame in `t0..=t1`, aggregate states across the active camera's image
    planes (suggested: `Warning` if any warning, else `Invalidated` if any invalidated, else `Cached`
    only if every active plane's frame is cached, else `Uncached`/`Pending`). Paint one segment per
    frame (or merge runs when `px_per` is small). Default colors: cached blue (Maya's
    `cachedPlaybackCachedFrames`), uncached dark/empty, warning amber/red, invalidated darker blue.
    Only show the bar when there is at least one cacheable image plane (or when a preference enables
    it).
- Preferences (optional in phase 1, but mirror Maya if added): show status, above/below, height,
  show invalidated/warning frames, color overrides. The Maya optionVar names in section 1 are the
  reference; Inca stores its own prefs in `app.ron` (`Prefs` in `crates/inca/src/prefs.rs`).
- If cache states are unavailable (no worker / no FFmpeg), hide the bar rather than drawing a fake
  cached line.

## 5. Testing plan

Pure/core tests (no GPU, no FFmpeg):

- Cache state transitions (uncached → pending → cached; invalidated → pending → cached; warning),
  budget/eviction order, shared `image_key` reference behavior, timeline range eviction.
- Movie timeline mapping: `movie_frame()` with `frame_in`/`frame_out`/`frame_offset`, `Import Movie`
  sync (`sync_movie_timeline`), signature changes on offset/path/expression/curve/range edits.
- Timeline bar aggregation for multiple planes and states.
- Worker protocol using a fake `FrameSource` behind a trait; cancellation discards stale generation
  results; kill-on-drop.

Integration (FFmpeg-gated, like the existing movie work):

- Generate a small test movie with FFmpeg (e.g. 400×200, 24 fps, red frames 1–24 and blue 25–48;
  `%TEMP%\inca_movie_test.mp4` pattern) and verify sequential decoder frame indices, cancellation,
  and re-seek.
- Real app run via `INCA_TEST` + `INCA_SHOT` (and manual UI): import movie via View > Image Plane >
  Import Movie...; watch the bar fill in the background; play/scrub; edit image plane offset/path;
  undo; change playback range; remove/re-add plane; missing FFmpeg; two image planes; 4K memory
  pressure.

## 6. Suggested phases (each independently committable)

1. **Persistent movie decoder** (`inca-core::movie`): sequential `MovieStream`/reader with
   frame-at/streaming, cancellation/kill, size/error handling; keep `decode_frame`; unit/integration
   tests with generated movie. Measure throughput at 1080p/4K. *This is required before prefetching
   is useful.*
2. **`ImageFrameCache` core model** in `inca-core`: states, signatures, mapping helpers, budget/LRU,
   invalidation; unit tests. No worker or UI yet.
3. **Worker + integration**: background fill of movie/sequence frames, result draining in
   `IncaApp`, viewport uses cached pixels / uploads lazily, synchronous fallback retained, explicit
   invalidation hooks; test with generated movie. No timeline bar yet.
4. **Timeline cache status strip**: render state bar in `timeline.rs` for the active camera's image
   planes; optional show/hide preference; styles matching Maya's blue cached / empty uncached /
   warning / invalidated.
5. **Polish**: memory warning state, range changes, undo/redo/scene reset, cleanup/kill children on
   exit, two-plane/shared-key cases, docs.

Optional later (not needed for image-plane parity): bidirectional fill preference, playback-vs-
background fill modes, subframes, dynamics line, mesh/transform caching points (full Evaluation
Cache).

## 7. Open questions / pitfalls

- **Memory**: 4K RGBA frames are ~35 MB each; mips add ~33% on the GPU. Decide CPU-vs-GPU budget
  accounting before enabling prefetch for large movies. A 50% RAM guard is Maya's default for the
  entire scene cache; image-plane-only may want a lower default.
- **Ordering / cancellation**: changing the timeline or editing the plane while FFmpeg is mid-decode
  must not block the UI. Kill or abandon the child; ignore results with stale generation ids.
- **Movie decoding accuracy**: `-noautorotate` is current behaviour; rotated phone videos show in
  coded orientation. Variable frame rate and `select=eq(n,…)` frame counting are frame-number based;
  keep that consistent with `movie_frame()` (1-based).
- **`frameExtension` semantics**: imported movies get `frameExtension = frame`; user keys/custom
  expressions on `frameExtension` are valid Maya workflows. Phase 1 can disable prefetch for custom
  mappings and use synchronous decode; later compute the mapping read-only per timeline frame.
- **`frameCache` vs evaluation cache**: they are separate in Maya. Keep `frameCache` as the GPU
  texture LRU unless a deliberate unified budget is designed; document the difference in the UI.
- **Scene edits**: `touch()`/`rev` are not clean edit signals (time changes during playback also
  bump them). Prefer explicit invalidation hooks plus the per-plane signature.
- **FFmpeg availability**: image planes already need `ffmpeg`/`ffprobe` on PATH; the cache must
  degrade to today's behaviour (or blank planes with the AE warning) when they are missing, not
  crash or spin.
- **GPU upload thread**: keep wgpu resource creation/upload on the UI/render thread (where `Gpu`
  lives). The worker returns CPU RGBA only. Do not share `Gpu` across threads.
- **Hidden planes / multiple viewports**: cache scope should be the active camera's image planes
  (matching the timeline bar); `image_plane_draws` runs per viewport, so keep cache ownership in the
  app, not per viewport.

## 8. Full Evaluation Cache (why it is out of scope)

To cache arbitrary Maya caching points (transforms, meshes, deformers, image planes) Maya has an
evaluation manager, caching-point registry, background evaluation context, dependency-graph
invalidation, datablock snapshots, memory guard, safe mode, VP2 hardware/software/hybrid cache, and
the dynamics cache. Inca's animation currently calls `Scene::apply_anim` on the UI thread and writes
`Shape` fields directly; there is no plug-level evaluation graph or datablock snapshot/restore.
Adding that would be a core architecture project, not an image-plane feature. The image-plane
caching point in sections 4–6 gives the visible Cached Playback behaviour for the reference-image
workflow without that rewrite.

## 9. Current release status

Not part of 3.0. Current movie planes decode on demand, cache GPU textures in the existing per-plane
`frameCache` LRU, and follow the timeline through the `frameExtension = frame` expression created by
Import Movie. The blue Time Slider bar is deliberately not drawn yet, because there is no background
cache behind it.
