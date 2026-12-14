//! Movie frame decoding through a system-installed FFmpeg.
//!
//! Inca deliberately does not bundle a decoder. `ffmpeg` and `ffprobe` must be
//! on `PATH`; the image plane shows a warning in the Attribute Editor when they
//! are missing. Frames are decoded on demand and cached by the viewport.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

/// One decoded movie frame, top-down RGBA8.
pub struct MovieFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Movie containers offered by the image plane pickers.
pub const MOVIE_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v", "avi", "mkv", "webm", "mpg", "mpeg"];

/// Whether `path` has a movie extension the image plane can offer to FFmpeg.
pub fn is_movie_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| MOVIE_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(ext)))
}

/// Whether both FFmpeg tools are available. The result is cached after the
/// first call.
pub fn ffmpeg_status() -> Result<(), String> {
    static STATUS: OnceLock<Result<(), String>> = OnceLock::new();
    STATUS.get_or_init(check_tools).clone()
}

fn check_tools() -> Result<(), String> {
    for tool in ["ffmpeg", "ffprobe"] {
        match command(tool).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status() {
            Ok(status) if status.success() => {}
            Ok(_) => return Err(format!("{tool} on PATH is not working")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!("Movie image planes need {tool} on PATH"));
            }
            Err(e) => return Err(format!("Could not run {tool}: {e}")),
        }
    }
    Ok(())
}

/// Movie pixel dimensions from `ffprobe`, cached per path.
pub fn movie_size(path: &str) -> Result<(u32, u32), String> {
    static SIZES: OnceLock<Mutex<HashMap<String, (u32, u32)>>> = OnceLock::new();
    let sizes = SIZES.get_or_init(Default::default);
    if let Ok(map) = sizes.lock() {
        if let Some(size) = map.get(path) {
            return Ok(*size);
        }
    }
    let size = probe_size(path)?;
    if let Ok(mut map) = sizes.lock() {
        map.insert(path.to_string(), size);
    }
    Ok(size)
}

fn probe_size(path: &str) -> Result<(u32, u32), String> {
    if path.trim().is_empty() {
        return Err("No movie file".into());
    }
    ffmpeg_status()?;
    let out = command("ffprobe")
        .args([
            "-v", "error",
            "-select_streams", "v:0",
            "-show_entries", "stream=width,height",
            "-of", "csv=p=0:s=x",
            path,
        ])
        .output()
        .map_err(|e| format!("Could not run ffprobe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Could not read movie '{path}': {}", err.trim()));
    }
    parse_size(&String::from_utf8_lossy(&out.stdout))
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| "ffprobe returned no video stream".to_string())?;
    let (w, h) = line
        .split_once('x')
        .ok_or_else(|| format!("Unexpected ffprobe size: {line}"))?;
    let width: u32 = w.parse().map_err(|_| format!("Unexpected ffprobe width: {line}"))?;
    let height: u32 = h.parse().map_err(|_| format!("Unexpected ffprobe height: {line}"))?;
    if width == 0 || height == 0 {
        return Err(format!("Invalid movie size: {line}"));
    }
    Ok((width, height))
}

/// Decode frame `frame` (1-based, matching Maya's Frame Extension).
///
/// The frame is decoded from the start of the movie, so random access is slow
/// on long files; the viewport's frame cache hides repeat reads.
pub fn decode_frame(path: &str, frame: i32) -> Result<MovieFrame, String> {
    if path.trim().is_empty() {
        return Err("No movie file".into());
    }
    ffmpeg_status()?;
    let (width, height) = movie_size(path)?;
    let index = frame.max(1) - 1;
    let filter = format!("select=eq(n\\,{index})");
    let out = command("ffmpeg")
        .args([
            "-v", "error",
            "-nostdin",
            "-noautorotate",
            "-an",
            "-i", path,
            "-vf", &filter,
            "-frames:v", "1",
            "-f", "rawvideo",
            "-pix_fmt", "rgba",
            "-",
        ])
        .output()
        .map_err(|e| format!("Could not run ffmpeg: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Could not decode movie frame {frame}: {}", err.trim()));
    }
    let expected = width as usize * height as usize * 4;
    if out.stdout.len() != expected {
        return Err(format!(
            "Movie frame {frame} decoded to {} bytes, expected {expected} ({width}x{height})",
            out.stdout.len()
        ));
    }
    Ok(MovieFrame { width, height, pixels: out.stdout })
}

#[cfg(windows)]
fn command(bin: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(bin);
    // Do not flash a console window for each decoded frame.
    cmd.creation_flags(0x0800_0000);
    cmd
}

#[cfg(not(windows))]
fn command(bin: &str) -> Command {
    Command::new(bin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_size() {
        assert_eq!(parse_size("1920x1080\n"), Ok((1920, 1080)));
        assert_eq!(parse_size("\n\n640x480\n"), Ok((640, 480)));
        assert!(parse_size("").is_err());
        assert!(parse_size("1920").is_err());
        assert!(parse_size("0x1080").is_err());
    }

    #[test]
    fn recognizes_movie_extensions() {
        assert!(is_movie_path(std::path::Path::new("shot.MP4")));
        assert!(is_movie_path(std::path::Path::new("C:/clips/ref.mov")));
        assert!(!is_movie_path(std::path::Path::new("shot.png")));
        assert!(!is_movie_path(std::path::Path::new("movie")));
    }
}
