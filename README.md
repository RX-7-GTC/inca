# Inca

A free, open-source 3D modeling, animation and rendering application for the desktop, with the
workflow and layout of Autodesk Maya. Inca is a native app written in Rust (egui + wgpu).

Website and downloads: **https://incacad.com**

![INCA](inca-3.0.png)

See [FEATURES.md](FEATURES.md) for the full feature list.

Inca saves `.inca` scenes, opens, imports and exports Maya ASCII (`.ma`) and FBX (with skeletons, skin
weights and animation), imports OBJ, glTF/GLB, STL and 3MF, and exports OBJ, GLB, STL and 3MF. Maya Binary (`.mb`)
is an undocumented format Inca can't read: in Maya, save the scene as Maya ASCII instead.

## What's new in Inca 3.0

Inca 3.0 is a major update focused on Maya-parity modeling, history editing, image planes and the Hotbox.

- **Multi-Cut & Slice Along Plane:** expanded Maya-style Multi-Cut workflow — midpoint cuts, quick slice, slice-plane preview, Ctrl+Shift loop paths, protractor constraint, Edge Flow, live constraint options, subdivisions and smoothing angle — plus a live Slice Along Plane manipulator backed by a Maya-style `polyCut` history node.
- **Extrude & Bevel:** Extrude with a live manipulator and In-View workflow; new Bevel tool with rounded/sharp chamfer and stable UV layout.
- **History nodes in the Outliner & editors:** `polyCut1`, `polyCube1` and other history nodes appear in the Outliner and are editable in both the Channel Box and Attribute Editor, with immediate mesh re-evaluation. The Attribute Editor now shows history parameters with its own slider/field layout.
- **Hotbox:** rebuilt around Maya's layout — centered menu rows, pane-specific menus, Recent Commands, Hotbox Controls, and Maya-style press/hold/release behavior with a no-click delay.
- **Image planes:** camera image planes, image sequences and movie planes (using system FFmpeg), look-through cameras, frame cache/eviction, coverage and color controls, and View > Image Plane menu options.
- **Content Browser:** Maya-style Content Browser with example scenes, material presets and animation examples, plus background thumbnail loading.
- **File dialogs & scene safety:** Maya-style in-app file browser for every dialog, image previews, sortable columns, and save prompts before replacing or closing a scene.
- **Viewport & modeling polish:** reversed-depth perspective, studio reflections for metals under default lighting, Make Live surfaces, soft/hard edge display, shared UV counting/export, sculpt Smooth Mesh Preview behavior, joint bone display, and Maya-style Move/Rotate/Scale manipulators and Edit Pivot snapping.
- **Formats & testing:** 3MF import/export and a headless `egui_kittest` UI test harness.

## Contributing

Write an issue on the [GitHub issues page](https://github.com/RX-7-GTC/inca/issues). Pull requests are welcome;
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the code is organised, and
[docs/NODES.md](docs/NODES.md) lists the Maya node types Inca implements and how close each one is.

## Download and run

Go to the [Releases page](https://github.com/RX-7-GTC/inca/releases) and open the newest release. Under **Assets**, download the file for your computer.

### Windows
1. Download **`Inca-<version>-win-x64-portable.exe`**.
2. Double-click it. You don't need to install anything.
3. If Windows shows "Windows protected your PC", click **More info**, then **Run anyway**. Windows shows this for apps from small developers. It doesn't mean anything is wrong.

You can also download the **`.zip`** instead. Unzip it, then double-click **`Inca.exe`** inside the folder.

Inca needs a graphics card with DirectX 12, Vulkan or OpenGL support (any card from the last ten years).

### Linux
1. Download **`Inca-<version>-linux-x86_64.AppImage`**.
2. Right-click the file, open **Properties → Permissions**, and tick **Allow executing file as program**.
   In a terminal you can do the same with `chmod +x Inca-*.AppImage`.
3. Double-click it to start Inca.

If it doesn't open, start it from a terminal so you can see the error: `./Inca-*.AppImage`.
On Ubuntu 22.04 or newer, if you get an error about **FUSE**, run `sudo apt install libfuse2` once. On Ubuntu 24.04 the package is called `libfuse2t64`.
You can also download the **`.tar.gz`**, unpack it and run `./inca` inside the folder.

Inca needs a Vulkan or OpenGL driver (Mesa is fine) and the usual X11 / Wayland libraries.

**Navigation:** Inca uses Maya's controls: hold **Alt** and drag with the left (tumble), middle (track)
or right (dolly) mouse button. Many Linux desktops use Alt+drag to move or resize windows, so the
window moves and only the scroll wheel reaches Inca. Change the window manager's modifier to Super:
- **KDE Plasma:** System Settings → Window Management → Window Behavior → Window Actions → Modifier key → Meta.
- **GNOME:** `gsettings set org.gnome.desktop.wm.preferences mouse-button-modifier '<Super>'`
- **Xfce:** Settings Editor → xfwm4 → `easy_click` → `Super`.

### macOS
1. Download **`Inca-<version>-mac-arm64.dmg`** for Apple Silicon Macs (M1 and newer), or **`Inca-<version>-mac-x64.dmg`** for older Intel Macs.
   To check which you have, open the Apple menu → **About This Mac**: "Chip: Apple M…" means Apple Silicon.
2. Open the `.dmg` and drag **Inca** into **Applications**.
3. The first time, macOS says it can't check Inca for malware, because Inca isn't registered with Apple (that costs $99 a year).
   Click **Done**, then open **System Settings → Privacy & Security**, scroll down and click **Open Anyway** next to the message about Inca.
   On macOS 14 or older you can instead right-click Inca in Applications and choose **Open**.
   You only need to do this once.

## Run from source

1. Install Rust (current stable) from https://rustup.rs, or update it with `rustup update`.
2. In the `inca` folder:
   ```
   cargo run --release -p inca                 # start Inca
   cargo run --release -p inca -- scene.inca   # open a scene
   ```
   The first build takes a few minutes; later builds are quick.

### Python scripting (optional)

Python in the Script Editor (`import maya.cmds as cmds`, `maya.mel.eval`, MEL's `python`) is
behind the `python` feature, so the default build needs no Python:
```
cargo run --release -p inca --features python
```
It needs CPython 3.10 or newer, both to build and on the `PATH` (or next to `inca`) when Inca
runs. Set `PYO3_PYTHON` to pick the interpreter if several are installed. Python only starts
the first time a script uses it.

Linux builds need no extra packages beyond a C toolchain (`build-essential`); running needs a
Vulkan or OpenGL driver and X11 / Wayland. Windows needs the MSVC build tools (rustup offers to
install them). macOS needs the Xcode command line tools (`xcode-select --install`).

## Tests
```
cargo test --workspace     # geometry kernel, construction history, MEL, file IO, booleans, path tracer, rigging, UI logic
cargo test --workspace --features inca/python   # also the Python scripting tests (needs CPython)
```
Drive the real app from a MEL script and capture the window:
```
INCA_TEST=script.mel INCA_SHOT=out.png [INCA_SHOT_FRAME=12] cargo run -p inca
```
Lines starting with `//!ui <action>` in the script run UI actions, e.g. `//!ui layoutFour` or `//!ui renderCurrent`.

## Build release packages
```
cargo build --release -p inca
packaging/package.sh linux                          # dist/Inca-<ver>-linux-x86_64.AppImage and .tar.gz
packaging/package.sh windows                        # dist/Inca-<ver>-win-x64.zip and -portable.exe (run in Git Bash)
cargo build --release -p inca --target aarch64-apple-darwin
packaging/package.sh mac aarch64-apple-darwin       # dist/Inca-<ver>-mac-arm64.dmg (x86_64-apple-darwin for Intel)
```

## Releases
Bump `version` under `[workspace.package]` in `Cargo.toml` and push to `master`. The
[release workflow](.github/workflows/release.yml) tags `v<version>`, builds Windows, Linux and macOS
packages and publishes them on the [Releases page](https://github.com/RX-7-GTC/inca/releases). Pushing a
`v*` tag does the same. Every push and pull request also runs the [CI workflow](.github/workflows/ci.yml)
(tests and release builds on all three platforms).

## Layout
- `crates/inca-core` — engine without a GUI: scene graph and construction history, polygon kernel and
  modeling ops, primitives, curves, materials, animation, undo, MEL interpreter, file I/O, rigging,
  deformers, constraints, dynamics, booleans, the Inca Path Tracer
- `crates/inca` — the application: viewports, menus, shelves, panels, editors and tools
- `packaging/` — release packaging (AppImage, zip, dmg)
- `build/` — app icons

The `.inca` scene format is the same JSON format the earlier Electron versions (up to 0.1.12) used,
so old scenes open in this version.

## License

MIT. See [LICENSE](LICENSE) for the full text. Third-party notices are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Maya and Autodesk are trademarks or registered trademarks of Autodesk, Inc.
Blender is a trademark of the Blender Foundation. Inca is not affiliated with,
endorsed by, or sponsored by Autodesk or the Blender Foundation.

Built with egui, wgpu, glam, rapier3d, boolmesh, rhai and other Rust crates.
