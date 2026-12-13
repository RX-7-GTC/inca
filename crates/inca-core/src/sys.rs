//! Defaults Maya derives from the machine.

use std::sync::OnceLock;

/// Maya reserves 10% of physical memory for image-plane frames and allows
/// roughly 16 MiB per cached frame. A 16 GB machine therefore gets 98 frames,
/// which is what Maya 2020 reports here.
const FRAME_BYTES: u64 = 16 * 1024 * 1024;
const MAX_FRAMES: i32 = 9999;

/// Frame cache for a machine with `bytes` of physical memory.
pub fn frame_cache_for_memory(bytes: u64) -> i32 {
    let frames = (bytes as f64 * 0.10 / FRAME_BYTES as f64) as i64;
    frames.clamp(1, MAX_FRAMES as i64) as i32
}

/// Maya's image-plane `frameCache` default for this machine.
pub fn default_frame_cache() -> i32 {
    match *PHYSICAL_MEMORY.get_or_init(physical_memory) {
        Some(bytes) if bytes > 0 => frame_cache_for_memory(bytes),
        // Maya's documented static node default when the query is unavailable.
        _ => 24,
    }
}

static PHYSICAL_MEMORY: OnceLock<Option<u64>> = OnceLock::new();

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    // SAFETY: `length` is the size of the struct the API writes into.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0 && status.total_phys > 0).then_some(status.total_phys)
}

#[cfg(target_os = "linux")]
fn physical_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = info
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kb * 1024)
}

#[cfg(target_os = "macos")]
fn physical_memory() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: `hw.memsize` is a u64 and `len` describes the output buffer.
    let ok = unsafe {
        libc::sysctlbyname(
            b"hw.memsize\0".as_ptr() as *const libc::c_char,
            &mut bytes as *mut u64 as *mut libc::c_void,
            &mut len as *mut libc::size_t,
            std::ptr::null_mut(),
            0,
        )
    };
    (ok == 0 && bytes > 0).then_some(bytes)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn physical_memory() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_cache_matches_maya_on_16_gb() {
        // Maya 2020 reports 98 on this machine (16,483,872,768 bytes).
        assert_eq!(frame_cache_for_memory(16_483_872_768), 98);
        assert_eq!(frame_cache_for_memory(0), 1);
        assert_eq!(frame_cache_for_memory(u64::MAX), MAX_FRAMES);
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn physical_memory_is_available() {
        assert!(physical_memory().is_some_and(|bytes| bytes > 0));
    }
}
