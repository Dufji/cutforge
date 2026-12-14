//! Locating and running the ffmpeg / ffprobe binaries.
//!
//! Release builds ship static ffmpeg + ffprobe sidecars next to the app executable.
//! Development builds (and anyone who builds from source without the sidecars) fall
//! back to an `ffmpeg` found on PATH or in the usual Homebrew / system locations,
//! because GUI apps on macOS do not inherit the shell PATH.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde::Serialize;

#[cfg(windows)]
const EXE_SUFFIX: &str = ".exe";
#[cfg(not(windows))]
const EXE_SUFFIX: &str = "";

/// Find a tool by name: bundled sidecar first, then well-known locations, then PATH.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{EXE_SUFFIX}");

    // 1. Sidecar next to the running executable (Tauri strips the target triple when bundling).
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&file);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 2. Common install locations that a GUI app's PATH usually misses.
    let mut dirs: Vec<PathBuf> = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ];

    // 3. Everything on PATH.
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }

    dirs.into_iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

static FFMPEG: OnceLock<Option<PathBuf>> = OnceLock::new();
static FFPROBE: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn ffmpeg() -> Result<PathBuf, String> {
    FFMPEG
        .get_or_init(|| find_tool("ffmpeg"))
        .clone()
        .ok_or_else(|| "ffmpeg was not found. Install ffmpeg or use a release build that bundles it.".into())
}

pub fn ffprobe() -> Result<PathBuf, String> {
    FFPROBE
        .get_or_init(|| find_tool("ffprobe"))
        .clone()
        .ok_or_else(|| "ffprobe was not found. Install ffmpeg or use a release build that bundles it.".into())
}

/// A `Command` for ffmpeg with quiet defaults and no console window on Windows.
pub fn ffmpeg_cmd() -> Result<Command, String> {
    let mut cmd = Command::new(ffmpeg()?);
    cmd.args(["-hide_banner", "-nostdin", "-y"]);
    hide_window(&mut cmd);
    Ok(cmd)
}

pub fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Run a prepared command, returning a readable error with the tail of stderr on failure.
pub fn run(mut cmd: Command) -> Result<Vec<u8>, String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Could not start {}: {e}", cmd.get_program().to_string_lossy()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(4).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(tail.join("\n"));
    }
    Ok(out.stdout)
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProbeInfo {
    pub duration: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
    /// Frame rate as a rational (numerator, denominator); (0, 1) if unknown.
    pub fps_num: u32,
    pub fps_den: u32,
    pub format_name: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub audio_channels: u32,
    pub audio_rate: u32,
    /// A still picture (PNG, JPG, HEIC...) rather than a video.
    pub is_image: bool,
    #[serde(skip_serializing)]
    pub size: u64,
}

impl ProbeInfo {
    pub fn fps(&self) -> f64 {
        if self.fps_num == 0 || self.fps_den == 0 {
            0.0
        } else {
            self.fps_num as f64 / self.fps_den as f64
        }
    }
}

fn parse_rational(s: &str) -> (u32, u32) {
    let mut it = s.split('/');
    let n = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let d = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(1);
    (n, d.max(1))
}

pub fn probe(path: &Path) -> Result<ProbeInfo, String> {
    let mut cmd = Command::new(ffprobe()?);
    hide_window(&mut cmd);
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path);
    let out = run(cmd)?;
    let v: serde_json::Value =
        serde_json::from_slice(&out).map_err(|e| format!("Unreadable probe output: {e}"))?;

    let mut info = ProbeInfo {
        fps_den: 1,
        ..Default::default()
    };
    if let Some(fmt) = v.get("format") {
        info.duration = fmt
            .get("duration")
            .and_then(|d| d.as_str())
            .and_then(|d| d.parse().ok())
            .unwrap_or(0.0);
        info.format_name = fmt
            .get("format_name")
            .and_then(|d| d.as_str())
            .unwrap_or_default()
            .to_string();
        info.size = fmt
            .get("size")
            .and_then(|d| d.as_str())
            .and_then(|d| d.parse().ok())
            .unwrap_or(0);
    }
    if let Some(streams) = v.get("streams").and_then(|s| s.as_array()) {
        for s in streams {
            let kind = s.get("codec_type").and_then(|c| c.as_str()).unwrap_or("");
            let codec = s.get("codec_name").and_then(|c| c.as_str()).unwrap_or("");
            // Cover art in audio files shows up as a single-frame "video" stream.
            let attached_pic = s
                .get("disposition")
                .and_then(|d| d.get("attached_pic"))
                .and_then(|a| a.as_i64())
                == Some(1);
            if kind == "video" && !info.has_video && !attached_pic {
                info.has_video = true;
                info.video_codec = codec.to_string();
                info.width = s.get("width").and_then(|w| w.as_u64()).unwrap_or(0) as u32;
                info.height = s.get("height").and_then(|w| w.as_u64()).unwrap_or(0) as u32;
                let rate = s
                    .get("avg_frame_rate")
                    .and_then(|r| r.as_str())
                    .filter(|r| *r != "0/0")
                    .or_else(|| s.get("r_frame_rate").and_then(|r| r.as_str()))
                    .unwrap_or("0/1");
                let (n, d) = parse_rational(rate);
                info.fps_num = n;
                info.fps_den = d;
            } else if kind == "audio" && !info.has_audio {
                info.has_audio = true;
                info.audio_codec = codec.to_string();
                info.audio_channels = s.get("channels").and_then(|c| c.as_u64()).unwrap_or(2) as u32;
                info.audio_rate = s
                    .get("sample_rate")
                    .and_then(|r| r.as_str())
                    .and_then(|r| r.parse().ok())
                    .unwrap_or(48000);
            }
        }
    }
    // Stills come through image demuxers (png_pipe, image2...) and have no duration.
    info.is_image = info.has_video
        && !info.has_audio
        && (info.format_name.ends_with("_pipe") || info.format_name == "image2" || info.duration <= 0.0);
    if info.duration <= 0.0 && !info.is_image {
        return Err("Could not read the length of this file.".into());
    }
    Ok(info)
}

/// Decode the first audio stream of a file to mono f32 PCM at the given sample rate.
pub fn decode_mono_f32(path: &Path, sample_rate: u32) -> Result<Vec<f32>, String> {
    let mut cmd = ffmpeg_cmd()?;
    cmd.args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-ac", "1", "-ar"])
        .arg(sample_rate.to_string())
        .args(["-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or("ffmpeg produced no output")?
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mut err = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() && bytes.is_empty() {
        let msg = err.lines().last().unwrap_or("this file has no readable audio").to_string();
        return Err(msg);
    }
    Ok(bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

/// Return a path that does not exist yet: `name.ext`, `name (1).ext`, `name (2).ext`, ...
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}).{ext}")))
        .find(|p| !p.exists())
        .expect("unbounded iterator")
}

/// Make a string safe to use as a file name on every platform.
pub fn safe_file_stem(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "untitled".into()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Convert seconds to a whole number of frames at the given rational frame rate.
pub fn secs_to_frames(secs: f64, fps_num: u32, fps_den: u32) -> u64 {
    ((secs * fps_num as f64 / fps_den as f64).round().max(0.0)) as u64
}
