//! Convert: Add File -> Choose Format -> Convert.
//!
//! The hardware encoder is picked automatically (VideoToolbox, NVENC or Quick Sync) by
//! test-encoding a single frame, with libx264 as the fallback. Users never see codec flags.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::media::{self, ProbeInfo};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub size: u64,
    #[serde(flatten)]
    pub probe: ProbeInfo,
}

#[tauri::command]
pub async fn probe_file(path: String) -> Result<FileInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        let probe = media::probe(&p)?;
        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        let kind = if probe.has_video {
            format!("Video ({ext})")
        } else if probe.has_audio {
            format!("Audio ({ext})")
        } else {
            format!("File ({ext})")
        };
        Ok(FileInfo {
            name: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            size: p.metadata().map(|m| m.len()).unwrap_or(probe.size),
            path,
            kind,
            probe,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------
// Encoder detection
// ---------------------------------------------------------------------------

fn encoder_works(name: &str) -> bool {
    let Ok(mut cmd) = media::ffmpeg_cmd() else { return false };
    cmd.args(["-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:r=30:d=0.1", "-frames:v", "1"])
        .args(["-pix_fmt", "yuv420p", "-c:v", name, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

static H264: OnceLock<&'static str> = OnceLock::new();
static PRORES: OnceLock<&'static str> = OnceLock::new();

fn h264_encoder() -> &'static str {
    H264.get_or_init(|| {
        let candidates: &[&'static str] = if cfg!(target_os = "macos") {
            &["h264_videotoolbox"]
        } else {
            &["h264_nvenc", "h264_qsv", "h264_amf"]
        };
        candidates.iter().copied().find(|e| encoder_works(e)).unwrap_or("libx264")
    })
}

fn prores_encoder() -> &'static str {
    PRORES.get_or_init(|| {
        if cfg!(target_os = "macos") && encoder_works("prores_videotoolbox") {
            "prores_videotoolbox"
        } else {
            "prores_ks"
        }
    })
}

// ---------------------------------------------------------------------------
// Building the ffmpeg arguments
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Format {
    Mp4,
    Mov,
    MovAlpha,
    Webm,
    Wav,
    Mp3,
}

impl Format {
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        Ok(match s {
            "mp4" => Format::Mp4,
            "mov" => Format::Mov,
            "mov_alpha" => Format::MovAlpha,
            "webm" => Format::Webm,
            "wav" => Format::Wav,
            "mp3" => Format::Mp3,
            _ => return Err(format!("Unknown format {s}")),
        })
    }
    fn ext(self) -> &'static str {
        match self {
            Format::Mp4 => "mp4",
            Format::Mov | Format::MovAlpha => "mov",
            Format::Webm => "webm",
            Format::Wav => "wav",
            Format::Mp3 => "mp3",
        }
    }
    fn is_audio(self) -> bool {
        matches!(self, Format::Wav | Format::Mp3)
    }
}

/// Bits per second for the video stream, or None for "original quality".
/// `scale` < 1 tightens the budget when a first attempt came out too big.
fn video_budget(info: &ProbeInfo, limit_mb: Option<u32>, audio_kbps: u32, scale: f64) -> Result<Option<u64>, String> {
    let Some(mb) = limit_mb else { return Ok(None) };
    let total_bits = mb as f64 * 8.0 * 1024.0 * 1024.0 * 0.94 * scale; // leave room for the container
    let video = total_bits / info.duration.max(0.1) - audio_kbps as f64 * 1000.0;
    if video < 120_000.0 {
        return Err(format!("This file is too long to fit under {mb} MB."));
    }
    Ok(Some(video as u64))
}

fn build_args(info: &ProbeInfo, fmt: Format, limit_mb: Option<u32>, scale: f64) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));

    if fmt.is_audio() || !info.has_video {
        if !info.has_audio {
            return Err("This file has no audio to convert.".into());
        }
    }

    match fmt {
        Format::Wav => push(&["-map", "0:a:0", "-vn", "-c:a", "pcm_s16le"]),
        Format::Mp3 => {
            push(&["-map", "0:a:0", "-vn", "-c:a", "libmp3lame"]);
            match limit_mb {
                Some(mb) => {
                    let kbps = ((mb as f64 * 8.0 * 1024.0 * 0.96 * scale) / info.duration.max(0.1)).floor() as u32;
                    if kbps < 32 {
                        return Err(format!("This file is too long to fit under {mb} MB."));
                    }
                    push(&["-b:a", &format!("{}k", kbps.min(320))]);
                }
                None => push(&["-q:a", "2"]),
            }
        }
        Format::Mp4 => {
            push(&["-map", "0:v:0?", "-map", "0:a?"]);
            let enc = h264_encoder();
            push(&["-c:v", enc, "-pix_fmt", "yuv420p"]);
            match video_budget(info, limit_mb, 128, scale)? {
                Some(bps) => push(&[
                    "-b:v", &bps.to_string(),
                    "-maxrate", &(bps * 3 / 2).to_string(),
                    "-bufsize", &(bps * 2).to_string(),
                ]),
                None => match enc {
                    "libx264" => push(&["-crf", "19", "-preset", "fast"]),
                    "h264_nvenc" => push(&["-rc", "vbr", "-cq", "20", "-b:v", "0"]),
                    "h264_qsv" => push(&["-global_quality", "20"]),
                    _ => {
                        // VideoToolbox / AMF: pick a generous bitrate from resolution and frame rate.
                        let fps = if info.fps() > 0.0 { info.fps() } else { 30.0 };
                        let bps = (info.width.max(640) as f64 * info.height.max(360) as f64 * fps * 0.12) as u64;
                        push(&["-b:v", &bps.clamp(2_000_000, 80_000_000).to_string()]);
                    }
                },
            }
            push(&["-c:a", "aac", "-b:a", if limit_mb.is_some() { "128k" } else { "192k" }]);
            push(&["-movflags", "+faststart"]);
        }
        Format::Mov => {
            push(&["-map", "0:v:0?", "-map", "0:a?"]);
            let enc = prores_encoder();
            push(&["-c:v", enc, "-profile:v"]);
            push(&[if enc == "prores_ks" { "2" } else { "standard" }]);
            push(&["-pix_fmt", "yuv422p10le", "-c:a", "pcm_s16le"]);
        }
        Format::MovAlpha => {
            push(&["-map", "0:v:0?", "-map", "0:a?"]);
            push(&["-c:v", "prores_ks", "-profile:v", "4", "-pix_fmt", "yuva444p10le", "-alpha_bits", "16"]);
            push(&["-c:a", "pcm_s16le"]);
        }
        Format::Webm => {
            push(&["-map", "0:v:0?", "-map", "0:a:0?"]);
            push(&["-c:v", "libvpx-vp9", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4"]);
            match video_budget(info, limit_mb, 96, scale)? {
                Some(bps) => push(&["-b:v", &bps.to_string()]),
                None => push(&["-crf", "31", "-b:v", "0"]),
            }
            push(&["-c:a", "libopus", "-b:a", if limit_mb.is_some() { "96k" } else { "160k" }]);
        }
    }
    Ok(a)
}

// ---------------------------------------------------------------------------
// Running the queue
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ConvertJob {
    pub id: String,
    pub path: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConvertProgress {
    id: String,
    status: &'static str,
    progress: f64,
    output: Option<String>,
    error: Option<String>,
}

static CANCEL: AtomicBool = AtomicBool::new(false);
static CURRENT: Mutex<Option<Child>> = Mutex::new(None);

#[tauri::command]
pub fn convert_cancel() {
    CANCEL.store(true, Ordering::SeqCst);
    if let Ok(mut cur) = CURRENT.lock() {
        if let Some(child) = cur.as_mut() {
            let _ = child.kill();
        }
    }
}

#[tauri::command]
pub fn convert_files(app: AppHandle, jobs: Vec<ConvertJob>, format: String, size_limit_mb: Option<u32>) -> Result<(), String> {
    let fmt = Format::parse(&format)?;
    CANCEL.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        for job in jobs {
            if CANCEL.load(Ordering::SeqCst) {
                emit(&app, &job.id, "ready", 0.0, None, None);
                continue;
            }
            emit(&app, &job.id, "converting", 0.0, None, None);
            let id = job.id.clone();
            let progress = |pct: f64| emit(&app, &id, "converting", pct, None, None);
            match convert_one(&progress, &job.path, fmt, size_limit_mb) {
                Ok(out) => emit(&app, &job.id, "done", 100.0, Some(out), None),
                Err(e) if CANCEL.load(Ordering::SeqCst) => {
                    let _ = e;
                    emit(&app, &job.id, "ready", 0.0, None, None)
                }
                Err(e) => emit(&app, &job.id, "error", 0.0, None, Some(e)),
            }
        }
        let _ = app.emit("convert-finished", ());
    });
    Ok(())
}

fn emit(app: &AppHandle, id: &str, status: &'static str, progress: f64, output: Option<String>, error: Option<String>) {
    let _ = app.emit(
        "convert-progress",
        ConvertProgress { id: id.to_string(), status, progress, output, error },
    );
}

pub(crate) fn convert_one(progress: &dyn Fn(f64), path: &str, fmt: Format, limit_mb: Option<u32>) -> Result<String, String> {
    let input = Path::new(path);
    let info = media::probe(input)?;
    let dir = input.parent().ok_or("Bad file path")?;
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "converted".into());
    let out = media::unique_path(dir, &stem, fmt.ext());

    // Hardware encoders treat the bitrate as a target, not a ceiling. If a size-limited
    // file comes out too big, encode again with the budget scaled down to fit.
    let mut scale = 1.0;
    for attempt in 0..3 {
        run_ffmpeg(progress, input, &info, &build_args(&info, fmt, limit_mb, scale)?, &out)?;
        let Some(mb) = limit_mb else { break };
        let limit = mb as f64 * 1024.0 * 1024.0;
        let size = out.metadata().map(|m| m.len() as f64).unwrap_or(0.0);
        if size <= limit {
            break;
        }
        if attempt == 2 {
            let _ = std::fs::remove_file(&out);
            return Err(format!("Could not get this file under {mb} MB."));
        }
        scale *= limit / size * 0.95;
    }
    Ok(out.to_string_lossy().into_owned())
}

fn run_ffmpeg(progress: &dyn Fn(f64), input: &Path, info: &ProbeInfo, args: &[String], out: &Path) -> Result<(), String> {

    let mut cmd = media::ffmpeg_cmd()?;
    cmd.args(["-v", "error", "-progress", "pipe:1", "-nostats", "-i"])
        .arg(input)
        .args(args)
        .arg(out)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    let stdout = child.stdout.take().ok_or("no ffmpeg output")?;
    let stderr = child.stderr.take();
    *CURRENT.lock().map_err(|e| e.to_string())? = Some(child);

    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut e) = stderr {
            let _ = std::io::Read::read_to_string(&mut e, &mut s);
        }
        s
    });

    let mut last = -1.0f64;
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
            if let Ok(us) = v.trim().parse::<f64>() {
                let pct = (us / 1_000_000.0 / info.duration * 100.0).clamp(0.0, 99.0);
                if pct - last >= 1.0 {
                    last = pct;
                    progress(pct.floor());
                }
            }
        }
    }

    let status = CURRENT
        .lock()
        .map_err(|e| e.to_string())?
        .take()
        .map(|mut c| c.wait())
        .transpose()
        .map_err(|e| e.to_string())?;
    let errors = err_thread.join().unwrap_or_default();
    if status.map(|s| s.success()) != Some(true) {
        let _ = std::fs::remove_file(out);
        if CANCEL.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        let msg = errors.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("Conversion failed.");
        return Err(msg.to_string());
    }
    Ok(())
}

/// The H.264 encoder Convert would pick (shared with Cut Pauses and Captions exports).
pub fn h264_encoder_name() -> &'static str {
    h264_encoder()
}
