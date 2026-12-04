//! Boots IncaApp in an egui_kittest Harness, with and without a wgpu render state.
use std::time::Instant;

fn run(wgpu: bool) {
    let mut b = egui_kittest::Harness::builder().with_size(egui::vec2(1600.0, 1000.0));
    if wgpu {
        b = b.wgpu();
    }
    let dir = std::env::temp_dir().join(format!("inca-test-{}-spike-{wgpu}", std::process::id()));
    let paths = inca::app::AppPaths::temp(&dir);
    let t = Instant::now();
    let mut h = b.build_eframe(|cc| {
        eprintln!("render state present: {}", cc.wgpu_render_state.is_some());
        inca::app::IncaApp::with_paths(cc, paths)
    });
    eprintln!("[wgpu={wgpu}] build + first frame: {:?}", t.elapsed());
    let mut total = std::time::Duration::ZERO;
    for i in 0..10 {
        let t = Instant::now();
        h.step();
        let d = t.elapsed();
        total += d;
        eprintln!("[wgpu={wgpu}] frame {i}: {d:?}");
    }
    eprintln!("[wgpu={wgpu}] 10 frames: {total:?}");
    use egui_kittest::kittest::Queryable;
    eprintln!("[wgpu={wgpu}] has 'File' menu: {}", h.query_by_label("File").is_some());
    if wgpu {
        let t = Instant::now();
        let img = h.render().expect("render");
        eprintln!("render() {:?} -> {}x{}", t.elapsed(), img.width(), img.height());
        h.step();
        let img = h.render().expect("render2");
        let _ = img.save(std::env::temp_dir().join("inca_spike.png"));
        let nonbg = img.pixels().filter(|p| p.0 != img.get_pixel(0, 0).0).count();
        eprintln!("render2 non-corner-colour px: {nonbg}");
        h.set_render_every_step(true);
        let t = Instant::now();
        for _ in 0..10 { h.step(); }
        eprintln!("10 frames with render every step: {:?}", t.elapsed());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spike_no_wgpu() {
    run(false);
}

#[test]
fn spike_wgpu() {
    run(true);
}
