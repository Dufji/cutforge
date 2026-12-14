//! Convert: Add File -> Choose Format -> Convert.
//!
//! Video and audio go through ffmpeg; the encoder is picked automatically (VideoToolbox,
//! NVENC, Quick Sync, AMF) by test-encoding a frame, with software encoders as the
//! fallback. Still images go through the `image` crate, with ffmpeg decoding anything it
//! can't read itself (HEIC, AVIF...). Users never see codec flags.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::media::{self, ProbeInfo};

/// Extensions treated as still pictures even when ffprobe can't open them.
const IMAGE_EXTS: [&str; 15] = [
    "png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "ico", "heic", "heif", "avif", "tga", "qoi", "jfif", "jxl",
];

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

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// ffprobe first; pictures it can't read are measured by the image crate instead.
fn probe_any(p: &Path) -> Result<ProbeInfo, String> {
    match media::probe(p) {
        Ok(mut info) => {
            if IMAGE_EXTS.contains(&ext_of(p).as_str()) && !info.has_audio {
                info.is_image = true;
            }
            Ok(info)
        }
        Err(e) => {
            let (w, h) = image::ImageReader::open(p)
                .and_then(|r| r.with_guessed_format())
                .map_err(|_| e.clone())?
                .into_dimensions()
                .map_err(|_| e)?;
            Ok(ProbeInfo { has_video: true, is_image: true, width: w, height: h, fps_den: 1, ..Default::default() })
        }
    }
}

#[tauri::command]
pub async fn probe_file(path: String) -> Result<FileInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = PathBuf::from(&path);
        let probe = probe_any(&p)?;
        let ext = ext_of(&p).to_uppercase();
        let kind = if probe.is_image {
            format!("Image ({ext})")
        } else if probe.has_video {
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

fn audio_encoder_works(name: &str) -> bool {
    let Ok(mut cmd) = media::ffmpeg_cmd() else { return false };
    cmd.args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.1"])
        .args(["-c:a", name, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

static H264: OnceLock<&'static str> = OnceLock::new();
static HEVC: OnceLock<Option<&'static str>> = OnceLock::new();
static PRORES: OnceLock<&'static str> = OnceLock::new();
static AAC: OnceLock<&'static str> = OnceLock::new();
static VORBIS: OnceLock<bool> = OnceLock::new();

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

fn hevc_encoder() -> Option<&'static str> {
    *HEVC.get_or_init(|| {
        let candidates: &[&'static str] = if cfg!(target_os = "macos") {
            &["hevc_videotoolbox", "libx265"]
        } else {
            &["hevc_nvenc", "hevc_qsv", "hevc_amf", "libx265"]
        };
        candidates.iter().copied().find(|e| encoder_works(e))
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

/// Apple's AAC encoder sounds better than ffmpeg's built-in one when it's there.
fn aac_encoder() -> &'static str {
    AAC.get_or_init(|| if cfg!(target_os = "macos") && audio_encoder_works("aac_at") { "aac_at" } else { "aac" })
}

fn has_vorbis() -> bool {
    *VORBIS.get_or_init(|| audio_encoder_works("libvorbis"))
}

// ---------------------------------------------------------------------------
// Formats
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Format {
    Mp4,
    Mp4Fast,
    Mp4Hevc,
    Mov,
    MovAlpha,
    Webm,
    Mkv,
    Avi,
    Gif,
    Mp3,
    Wav,
    M4a,
    Flac,
    Ogg,
    Opus,
    Aiff,
    Png,
    Jpg,
    Webp,
    Bmp,
    Tiff,
    Ico,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Video,
    Audio,
    Image,
}

impl Format {
    pub(crate) fn parse(s: &str) -> Result<Self, String> {
        Ok(match s {
            "mp4" => Format::Mp4,
            "mp4_fast" => Format::Mp4Fast,
            "mp4_hevc" => Format::Mp4Hevc,
            "mov" => Format::Mov,
            "mov_alpha" => Format::MovAlpha,
            "webm" => Format::Webm,
            "mkv" => Format::Mkv,
            "avi" => Format::Avi,
            "gif" | "gif_still" => Format::Gif,
            "mp3" => Format::Mp3,
            "wav" => Format::Wav,
            "m4a" => Format::M4a,
            "flac" => Format::Flac,
            "ogg" => Format::Ogg,
            "opus" => Format::Opus,
            "aiff" => Format::Aiff,
            "png" => Format::Png,
            "jpg" => Format::Jpg,
            "webp" => Format::Webp,
            "bmp" => Format::Bmp,
            "tiff" => Format::Tiff,
            "ico" => Format::Ico,
            _ => return Err(format!("Unknown format {s}")),
        })
    }

    fn ext(self) -> &'static str {
        match self {
            Format::Mp4 | Format::Mp4Fast | Format::Mp4Hevc => "mp4",
            Format::Mov | Format::MovAlpha => "mov",
            Format::Webm => "webm",
            Format::Mkv => "mkv",
            Format::Avi => "avi",
            Format::Gif => "gif",
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
            Format::M4a => "m4a",
            Format::Flac => "flac",
            Format::Ogg => "ogg",
            Format::Opus => "opus",
            Format::Aiff => "aiff",
            Format::Png => "png",
            Format::Jpg => "jpg",
            Format::Webp => "webp",
            Format::Bmp => "bmp",
            Format::Tiff => "tiff",
            Format::Ico => "ico",
        }
    }

    fn kind(self) -> Kind {
        match self {
            Format::Mp3 | Format::Wav | Format::M4a | Format::Flac | Format::Ogg | Format::Opus | Format::Aiff => Kind::Audio,
            Format::Png | Format::Jpg | Format::Webp | Format::Bmp | Format::Tiff | Format::Ico => Kind::Image,
            _ => Kind::Video,
        }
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

/// Audio bitrate that fits the whole file under the limit (audio-only formats).
fn audio_budget(info: &ProbeInfo, limit_mb: Option<u32>, scale: f64, max_kbps: u32) -> Result<Option<u32>, String> {
    let Some(mb) = limit_mb else { return Ok(None) };
    let kbps = ((mb as f64 * 8.0 * 1024.0 * 0.96 * scale) / info.duration.max(0.1)).floor() as u32;
    if kbps < 32 {
        return Err(format!("This file is too long to fit under {mb} MB."));
    }
    Ok(Some(kbps.min(max_kbps)))
}

/// A generous bitrate from resolution and frame rate, for encoders without a quality mode.
fn bitrate_for(info: &ProbeInfo, bits_per_pixel: f64) -> String {
    let fps = if info.fps() > 0.0 { info.fps() } else { 30.0 };
    let bps = (info.width.max(640) as f64 * info.height.max(360) as f64 * fps * bits_per_pixel) as u64;
    bps.clamp(1_500_000, 80_000_000).to_string()
}

fn h264_args(info: &ProbeInfo, limit_mb: Option<u32>, scale: f64, a: &mut Vec<String>) -> Result<(), String> {
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
    let enc = h264_encoder();
    push(&["-c:v", enc, "-pix_fmt", "yuv420p"]);
    match video_budget(info, limit_mb, 128, scale)? {
        Some(bps) => push(&["-b:v", &bps.to_string(), "-maxrate", &(bps * 3 / 2).to_string(), "-bufsize", &(bps * 2).to_string()]),
        None => match enc {
            "libx264" => push(&["-crf", "19", "-preset", "fast"]),
            "h264_nvenc" => push(&["-rc", "vbr", "-cq", "20", "-b:v", "0"]),
            "h264_qsv" => push(&["-global_quality", "20"]),
            _ => push(&["-b:v", &bitrate_for(info, 0.12)]),
        },
    }
    push(&["-c:a", aac_encoder(), "-b:a", if limit_mb.is_some() { "128k" } else { "192k" }]);
    Ok(())
}

fn build_args(info: &ProbeInfo, fmt: Format, limit_mb: Option<u32>, scale: f64) -> Result<Vec<String>, String> {
    let mut a: Vec<String> = Vec::new();
    macro_rules! push {
        ($($x:expr),* $(,)?) => {{ $( a.push(String::from($x)); )* }};
    }

    if fmt.kind() == Kind::Audio && !info.has_audio {
        return Err("This file has no sound to convert.".into());
    }

    match fmt {
        Format::Wav => push!("-map", "0:a:0", "-vn", "-c:a", "pcm_s16le"),
        Format::Aiff => push!("-map", "0:a:0", "-vn", "-c:a", "pcm_s16be"),
        Format::Flac => push!("-map", "0:a:0", "-vn", "-c:a", "flac"),
        Format::Mp3 => {
            push!("-map", "0:a:0", "-vn", "-c:a", "libmp3lame");
            match audio_budget(info, limit_mb, scale, 320)? {
                Some(kbps) => push!("-b:a", format!("{kbps}k")),
                None => push!("-q:a", "2"),
            }
        }
        Format::M4a => {
            push!("-map", "0:a:0", "-vn", "-c:a", aac_encoder());
            let kbps = audio_budget(info, limit_mb, scale, 256)?.unwrap_or(192);
            push!("-b:a", format!("{kbps}k"), "-movflags", "+faststart");
        }
        Format::Ogg => {
            push!("-map", "0:a:0", "-vn");
            if has_vorbis() {
                push!("-c:a", "libvorbis", "-q:a", "5");
            } else {
                push!("-c:a", "libopus", "-b:a", "160k");
            }
        }
        Format::Opus => push!("-map", "0:a:0", "-vn", "-c:a", "libopus", "-b:a", "128k"),

        Format::Mp4 => {
            push!("-map", "0:v:0?", "-map", "0:a?");
            h264_args(info, limit_mb, scale, &mut a)?;
            push!("-movflags", "+faststart");
        }
        Format::Mp4Fast => push!("-map", "0:v:0?", "-map", "0:a?", "-c", "copy", "-movflags", "+faststart"),
        Format::Mp4Hevc => {
            let enc = hevc_encoder().ok_or("H.265 encoding isn't available on this computer.")?;
            push!("-map", "0:v:0?", "-map", "0:a?", "-c:v", enc, "-tag:v", "hvc1");
            match video_budget(info, limit_mb, 128, scale)? {
                Some(bps) => push!("-b:v", bps.to_string(), "-maxrate", (bps * 3 / 2).to_string(), "-bufsize", (bps * 2).to_string()),
                None => match enc {
                    "libx265" => push!("-crf", "24", "-preset", "fast"),
                    "hevc_nvenc" => push!("-rc", "vbr", "-cq", "25", "-b:v", "0"),
                    "hevc_qsv" => push!("-global_quality", "25"),
                    _ => push!("-b:v", bitrate_for(info, 0.07)),
                },
            }
            push!("-pix_fmt", "yuv420p", "-c:a", aac_encoder(), "-b:a", if limit_mb.is_some() { "128k" } else { "192k" });
            push!("-movflags", "+faststart");
        }
        Format::Mov => {
            push!("-map", "0:v:0?", "-map", "0:a?");
            let enc = prores_encoder();
            push!("-c:v", enc, "-profile:v", if enc == "prores_ks" { "2" } else { "standard" });
            push!("-pix_fmt", "yuv422p10le", "-c:a", "pcm_s16le");
        }
        Format::MovAlpha => {
            push!("-map", "0:v:0?", "-map", "0:a?");
            push!("-c:v", "prores_ks", "-profile:v", "4", "-pix_fmt", "yuva444p10le", "-alpha_bits", "16");
            push!("-c:a", "pcm_s16le");
        }
        Format::Webm => {
            push!("-map", "0:v:0?", "-map", "0:a:0?");
            push!("-c:v", "libvpx-vp9", "-row-mt", "1", "-deadline", "good", "-cpu-used", "4");
            match video_budget(info, limit_mb, 96, scale)? {
                Some(bps) => push!("-b:v", bps.to_string()),
                None => push!("-crf", "31", "-b:v", "0"),
            }
            push!("-c:a", "libopus", "-b:a", if limit_mb.is_some() { "96k" } else { "160k" });
        }
        // Matroska holds nearly anything, so every stream is copied untouched.
        Format::Mkv => push!("-map", "0", "-c", "copy"),
        Format::Avi => {
            push!("-map", "0:v:0?", "-map", "0:a:0?", "-c:v", "mpeg4", "-q:v", "3", "-vtag", "xvid");
            push!("-c:a", "libmp3lame", "-q:a", "2");
        }
        Format::Gif => {
            push!("-map", "0:v:0", "-an", "-vf");
            push!("fps=15,scale=w='min(720,iw)':h=-2:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5");
            push!("-loop", "0");
        }
        Format::Png | Format::Jpg | Format::Webp | Format::Bmp | Format::Tiff | Format::Ico => {
            unreachable!("images are converted without ffmpeg")
        }
    }
    Ok(a)
}

/// When a fast copy can't work (codec not allowed in the container), re-encode instead.
fn fallback(fmt: Format) -> Option<Format> {
    match fmt {
        Format::Mp4Fast => Some(Format::Mp4),
        Format::Mkv => Some(Format::Mp4),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Still images
// ---------------------------------------------------------------------------

static TMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_png() -> PathBuf {
    let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("cutforge-frame-{}-{n}.png", std::process::id()))
}

/// Decode a picture, or a frame of a video, into memory.
fn load_picture(input: &Path, info: &ProbeInfo) -> Result<DynamicImage, String> {
    if info.is_image {
        let direct = image::ImageReader::open(input)
            .map_err(|e| e.to_string())
            .and_then(|r| r.with_guessed_format().map_err(|e| e.to_string()))
            .and_then(|r| r.decode().map_err(|e| e.to_string()));
        if let Ok(img) = direct {
            return Ok(img);
        }
    }
    // HEIC, AVIF and video frames: let ffmpeg turn it into a PNG first.
    let tmp = temp_png();
    let mut cmd = media::ffmpeg_cmd()?;
    cmd.args(["-v", "error"]);
    if !info.is_image && info.duration > 2.0 {
        cmd.args(["-ss", "1"]); // skip the black first frame most recordings start with
    }
    cmd.arg("-i").arg(input).args(["-frames:v", "1", "-update", "1"]).arg(&tmp);
    let result = media::run(cmd)
        .map_err(|e| format!("Could not read this picture: {e}"))
        .and_then(|_| image::open(&tmp).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&tmp);
    result
}

fn flatten_on_white(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (x, y, p) in rgba.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        let mix = |c: u8| (c as f32 * a + 255.0 * (1.0 - a)).round() as u8;
        out.put_pixel(x, y, image::Rgb([mix(p[0]), mix(p[1]), mix(p[2])]));
    }
    out
}

/// Icons are square and at most 256 px: scale down and centre on a transparent square.
fn icon_canvas(img: &DynamicImage) -> RgbaImage {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let side = w.max(h).min(256);
    let scaled = if w.max(h) > 256 {
        img.resize(side, side, image::imageops::FilterType::Lanczos3).to_rgba8()
    } else {
        img.to_rgba8()
    };
    let mut canvas = RgbaImage::new(side, side);
    let x = (side - scaled.width()) / 2;
    let y = (side - scaled.height()) / 2;
    image::imageops::overlay(&mut canvas, &scaled, x as i64, y as i64);
    canvas
}

fn save_picture(img: &DynamicImage, fmt: Format, out: &Path) -> Result<(), String> {
    let err = |e: image::ImageError| format!("Could not save the picture: {e}");
    match fmt {
        Format::Png => img.save_with_format(out, ImageFormat::Png).map_err(err),
        Format::Tiff => img
            .save_with_format(out, ImageFormat::Tiff)
            .or_else(|_| DynamicImage::ImageRgba8(img.to_rgba8()).save_with_format(out, ImageFormat::Tiff))
            .map_err(err),
        Format::Bmp => DynamicImage::ImageRgba8(img.to_rgba8()).save_with_format(out, ImageFormat::Bmp).map_err(err),
        Format::Webp => DynamicImage::ImageRgba8(img.to_rgba8()).save_with_format(out, ImageFormat::WebP).map_err(err),
        Format::Gif => DynamicImage::ImageRgba8(img.to_rgba8()).save_with_format(out, ImageFormat::Gif).map_err(err),
        Format::Ico => DynamicImage::ImageRgba8(icon_canvas(img)).save_with_format(out, ImageFormat::Ico).map_err(err),
        Format::Jpg => {
            let rgb = flatten_on_white(img);
            let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 92);
            enc.encode_image(&rgb).map_err(err)
        }
        _ => Err("Not an image format.".into()),
    }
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
    let info = probe_any(input)?;
    let dir = input.parent().ok_or("Bad file path")?;
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "converted".into());

    let input_kind = if info.is_image {
        Kind::Image
    } else if info.has_video {
        Kind::Video
    } else {
        Kind::Audio
    };
    // A still image can become a still GIF; a video can become any format.
    let image_route = fmt.kind() == Kind::Image || (fmt == Format::Gif && input_kind == Kind::Image);
    match (input_kind, fmt.kind()) {
        (Kind::Audio, Kind::Video) | (Kind::Audio, Kind::Image) => {
            return Err("Audio files can only become audio formats.".into());
        }
        (Kind::Image, Kind::Audio) => return Err("Pictures can only become image formats.".into()),
        (Kind::Image, Kind::Video) if fmt != Format::Gif => {
            return Err("Pictures can only become image formats.".into());
        }
        _ => {}
    }

    let out = media::unique_path(dir, &stem, fmt.ext());

    if image_route {
        progress(10.0);
        let img = load_picture(input, &info)?;
        progress(60.0);
        save_picture(&img, fmt, &out).inspect_err(|_| {
            let _ = std::fs::remove_file(&out);
        })?;
        return Ok(out.to_string_lossy().into_owned());
    }

    // A fast copy can't hit a size limit, so a limit means a real encode.
    let fmt = if fmt == Format::Mp4Fast && limit_mb.is_some() { Format::Mp4 } else { fmt };

    // Hardware encoders treat the bitrate as a target, not a ceiling. If a size-limited
    // file comes out too big, encode again with the budget scaled down to fit.
    let mut scale = 1.0;
    for attempt in 0..3 {
        let first = run_ffmpeg(progress, input, &info, &build_args(&info, fmt, limit_mb, scale)?, &out);
        if let Err(e) = first {
            match fallback(fmt) {
                Some(next) if !CANCEL.load(Ordering::SeqCst) => {
                    run_ffmpeg(progress, input, &info, &build_args(&info, next, limit_mb, scale)?, &out)?
                }
                _ => return Err(e),
            }
        }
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
