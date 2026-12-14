//! Cut Pauses: find dead air with a PCM RMS analysis, keep a little breath space around
//! speech, and export either an editable timeline (FCPXML / FCP7 XML) or a trimmed file.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::media::{self, ProbeInfo};
use crate::state::AppState;

const ANALYSIS_RATE: u32 = 16_000;
/// 10 ms analysis windows.
const WINDOW: f64 = 0.01;
const DISPLAY_BUCKETS: usize = 1_600;

#[derive(Clone)]
pub struct Analysis {
    pub info: ProbeInfo,
    /// Loudness per 10 ms window, in dBFS.
    pub db: Vec<f32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeResult {
    pub duration: f64,
    pub has_video: bool,
    /// Loudest window (dBFS) per display bucket.
    pub envelope: Vec<f32>,
}

#[tauri::command]
pub async fn pacing_analyze(state: State<'_, AppState>, path: String) -> Result<AnalyzeResult, String> {
    let p = path.clone();
    let analysis = tauri::async_runtime::spawn_blocking(move || analyze(Path::new(&p)))
        .await
        .map_err(|e| e.to_string())??;

    let per = (analysis.db.len() as f64 / DISPLAY_BUCKETS as f64).max(1.0);
    let buckets = (analysis.db.len() as f64 / per).ceil() as usize;
    let envelope = (0..buckets)
        .map(|b| {
            let s = (b as f64 * per) as usize;
            let e = (((b + 1) as f64 * per) as usize).min(analysis.db.len());
            analysis.db[s.min(e)..e].iter().cloned().fold(-100.0f32, f32::max)
        })
        .collect();
    let result = AnalyzeResult {
        duration: analysis.info.duration,
        has_video: analysis.info.has_video,
        envelope,
    };
    state.analyses.lock().map_err(|e| e.to_string())?.insert(path, analysis);
    Ok(result)
}

pub(crate) fn analyze(path: &Path) -> Result<Analysis, String> {
    let info = media::probe(path)?;
    if !info.has_audio {
        return Err("This file has no audio track.".into());
    }
    let samples = media::decode_mono_f32(path, ANALYSIS_RATE)?;
    let win = (ANALYSIS_RATE as f64 * WINDOW) as usize;
    let db = samples
        .chunks(win)
        .map(|c| {
            let mean_sq = c.iter().map(|s| s * s).sum::<f32>() / c.len().max(1) as f32;
            let rms = mean_sq.sqrt();
            if rms <= 1e-6 { -120.0 } else { 20.0 * rms.log10() }
        })
        .collect();
    Ok(Analysis { info, db })
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PauseParams {
    /// Anything quieter than this (dBFS) counts as a pause.
    pub threshold_db: f32,
    /// Pauses shorter than this (seconds) are left alone.
    pub min_pause: f64,
    /// Seconds of the pause kept on each side of speech.
    pub keep_space: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectResult {
    pub cuts: Vec<[f64; 2]>,
    pub kept_duration: f64,
}

/// Seconds ranges to remove.
pub fn detect_cuts(a: &Analysis, p: PauseParams) -> Vec<[f64; 2]> {
    let duration = a.info.duration;
    let n = a.db.len();
    let mut silent: Vec<bool> = a.db.iter().map(|d| *d < p.threshold_db).collect();

    // A lone click or breath blip shorter than 50 ms should not split a pause in two.
    let blip = (0.05 / WINDOW) as usize;
    let mut i = 0;
    while i < n {
        if !silent[i] {
            let start = i;
            while i < n && !silent[i] {
                i += 1;
            }
            let bounded = start > 0 && i < n;
            if bounded && i - start <= blip {
                silent[start..i].iter_mut().for_each(|s| *s = true);
            }
        } else {
            i += 1;
        }
    }

    let mut cuts = Vec::new();
    let mut i = 0;
    while i < n {
        if silent[i] {
            let start = i;
            while i < n && silent[i] {
                i += 1;
            }
            let s = start as f64 * WINDOW;
            let e = (i as f64 * WINDOW).min(duration);
            if e - s >= p.min_pause {
                // Keep breath space next to speech, but not before the first word or after the last.
                let cs = if start == 0 { 0.0 } else { s + p.keep_space };
                let ce = if i >= n { duration } else { e - p.keep_space };
                if ce - cs >= 0.05 {
                    cuts.push([cs, ce]);
                }
            }
        } else {
            i += 1;
        }
    }
    cuts
}

/// The parts that stay, in order.
pub fn kept_segments(duration: f64, cuts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut keep = Vec::new();
    let mut pos = 0.0;
    for c in cuts {
        if c[0] > pos + 1e-6 {
            keep.push([pos, c[0]]);
        }
        pos = c[1];
    }
    if duration > pos + 1e-6 {
        keep.push([pos, duration]);
    }
    keep
}

fn get_analysis(state: &State<'_, AppState>, path: &str) -> Result<Analysis, String> {
    state
        .analyses
        .lock()
        .map_err(|e| e.to_string())?
        .get(path)
        .cloned()
        .ok_or_else(|| "Analyze the file first.".into())
}

#[tauri::command]
pub fn pacing_detect(state: State<'_, AppState>, path: String, params: PauseParams) -> Result<DetectResult, String> {
    let a = get_analysis(&state, &path)?;
    let cuts = detect_cuts(&a, params);
    let removed: f64 = cuts.iter().map(|c| c[1] - c[0]).sum();
    Ok(DetectResult { kept_duration: (a.info.duration - removed).max(0.0), cuts })
}

// ---------------------------------------------------------------------------
// Timeline export
// ---------------------------------------------------------------------------

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `file:///...` URL with everything outside the unreserved set percent-encoded.
fn file_url(path: &Path, localhost: bool) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if localhost { "file://localhost" } else { "file://" });
    if !raw.starts_with('/') {
        out.push('/'); // Windows drive letters: file:///C:/...
    }
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => out.push(b as char),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

struct Timebase {
    num: u32,
    den: u32,
}

impl Timebase {
    fn of(info: &ProbeInfo) -> Self {
        if info.has_video && info.fps_num > 0 && info.fps_den > 0 {
            Timebase { num: info.fps_num, den: info.fps_den }
        } else {
            Timebase { num: 30, den: 1 }
        }
    }
    fn frames(&self, secs: f64) -> u64 {
        media::secs_to_frames(secs, self.num, self.den)
    }
    /// FCPXML rational time for a frame count.
    fn t(&self, frames: u64) -> String {
        if frames == 0 {
            "0s".into()
        } else if self.num % self.den == 0 {
            let fps = (self.num / self.den) as u64;
            if frames % fps == 0 { format!("{}s", frames / fps) } else { format!("{}/{}s", frames, fps) }
        } else {
            format!("{}/{}s", frames * self.den as u64, self.num)
        }
    }
    fn frame_duration(&self) -> String {
        format!("{}/{}s", self.den, self.num)
    }
    /// (timebase, ntsc) for FCP7 XML.
    fn xmeml_rate(&self) -> (u32, bool) {
        let fps = self.num as f64 / self.den as f64;
        if self.den == 1001 {
            ((fps.round()) as u32, true)
        } else {
            (fps.round().max(1.0) as u32, false)
        }
    }
}

/// Keep-segments as (source in, source out) frame pairs, dropping any that round to nothing.
fn frame_segments(tb: &Timebase, keep: &[[f64; 2]]) -> Vec<(u64, u64)> {
    keep.iter()
        .map(|k| (tb.frames(k[0]), tb.frames(k[1])))
        .filter(|(a, b)| b > a)
        .collect()
}

pub fn build_fcpxml(path: &Path, info: &ProbeInfo, keep: &[[f64; 2]]) -> String {
    let tb = Timebase::of(info);
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let segs = frame_segments(&tb, keep);
    let total_src = tb.frames(info.duration);
    let total_out: u64 = segs.iter().map(|(a, b)| b - a).sum();
    let (w, h) = if info.has_video { (info.width.max(16), info.height.max(16)) } else { (1920, 1080) };
    let channels = info.audio_channels.max(1);

    let mut x = String::new();
    let _ = writeln!(x, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(x, "<!DOCTYPE fcpxml>");
    let _ = writeln!(x, r#"<fcpxml version="1.9">"#);
    let _ = writeln!(x, "  <resources>");
    let _ = writeln!(
        x,
        r#"    <format id="r1" frameDuration="{}" width="{w}" height="{h}"/>"#,
        tb.frame_duration()
    );
    let _ = writeln!(
        x,
        r#"    <asset id="r2" name="{}" start="0s" duration="{}" hasVideo="{}" format="r1" hasAudio="1" audioSources="1" audioChannels="{channels}" audioRate="{}">"#,
        xml_escape(&name),
        tb.t(total_src),
        if info.has_video { 1 } else { 0 },
        info.audio_rate.max(8000)
    );
    let _ = writeln!(
        x,
        r#"      <media-rep kind="original-media" src="{}"/>"#,
        xml_escape(&file_url(path, false))
    );
    let _ = writeln!(x, "    </asset>");
    let _ = writeln!(x, "  </resources>");
    let _ = writeln!(x, "  <library>");
    let _ = writeln!(x, r#"    <event name="CutForge">"#);
    let _ = writeln!(x, r#"      <project name="{} (pauses cut)">"#, xml_escape(&name));
    let _ = writeln!(
        x,
        r#"        <sequence format="r1" duration="{}" tcStart="0s" tcFormat="NDF" audioLayout="stereo" audioRate="48k">"#,
        tb.t(total_out)
    );
    let _ = writeln!(x, "          <spine>");
    let mut offset = 0u64;
    for (i, (a, b)) in segs.iter().enumerate() {
        let _ = writeln!(
            x,
            r#"            <asset-clip ref="r2" name="{} {}" offset="{}" start="{}" duration="{}" format="r1" tcFormat="NDF"/>"#,
            xml_escape(&name),
            i + 1,
            tb.t(offset),
            tb.t(*a),
            tb.t(b - a)
        );
        offset += b - a;
    }
    let _ = writeln!(x, "          </spine>");
    let _ = writeln!(x, "        </sequence>");
    let _ = writeln!(x, "      </project>");
    let _ = writeln!(x, "    </event>");
    let _ = writeln!(x, "  </library>");
    let _ = writeln!(x, "</fcpxml>");
    x
}

/// Final Cut Pro 7 XML (xmeml v4), the timeline format Premiere Pro imports natively.
pub fn build_xmeml(path: &Path, info: &ProbeInfo, keep: &[[f64; 2]]) -> String {
    let tb = Timebase::of(info);
    let (timebase, ntsc) = tb.xmeml_rate();
    let ntsc = if ntsc { "TRUE" } else { "FALSE" };
    let rate = format!("<rate><timebase>{timebase}</timebase><ntsc>{ntsc}</ntsc></rate>");
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let segs = frame_segments(&tb, keep);
    let total_src = tb.frames(info.duration);
    let total_out: u64 = segs.iter().map(|(a, b)| b - a).sum();
    let (w, h) = if info.has_video { (info.width.max(16), info.height.max(16)) } else { (1920, 1080) };
    let channels = info.audio_channels.clamp(1, 2);
    let sample_rate = info.audio_rate.max(8000);

    let file_full = format!(
        "<file id=\"file-1\"><name>{}</name><pathurl>{}</pathurl>{rate}<duration>{total_src}</duration>\
         <media>{}<audio><samplecharacteristics><depth>16</depth><samplerate>{sample_rate}</samplerate></samplecharacteristics>\
         <channelcount>{channels}</channelcount></audio></media></file>",
        xml_escape(&name),
        xml_escape(&file_url(path, true)),
        if info.has_video {
            format!("<video><samplecharacteristics>{rate}<width>{w}</width><height>{h}</height><pixelaspectratio>square</pixelaspectratio></samplecharacteristics></video>")
        } else {
            String::new()
        }
    );

    let mut x = String::new();
    let _ = writeln!(x, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(x, "<!DOCTYPE xmeml>");
    let _ = writeln!(x, r#"<xmeml version="4">"#);
    let _ = writeln!(x, r#"  <sequence id="sequence-1">"#);
    let _ = writeln!(x, "    <name>{} (pauses cut)</name>", xml_escape(&name));
    let _ = writeln!(x, "    <duration>{total_out}</duration>");
    let _ = writeln!(x, "    {rate}");
    let _ = writeln!(x, "    <media>");
    let _ = writeln!(x, "      <video>");
    let _ = writeln!(
        x,
        "        <format><samplecharacteristics>{rate}<width>{w}</width><height>{h}</height><pixelaspectratio>square</pixelaspectratio></samplecharacteristics></format>"
    );

    let mut first_file = true;
    let mut file_ref = || {
        if first_file {
            first_file = false;
            file_full.clone()
        } else {
            "<file id=\"file-1\"/>".to_string()
        }
    };

    let clip = |id: &str, idx: usize, start: u64, a: u64, b: u64, file: String, extra: &str| {
        format!(
            "          <clipitem id=\"{id}-{idx}\"><name>{}</name><enabled>TRUE</enabled><duration>{total_src}</duration>{rate}\
             <start>{start}</start><end>{}</end><in>{a}</in><out>{b}</out>{file}{extra}</clipitem>",
            xml_escape(&name),
            start + (b - a)
        )
    };

    if info.has_video {
        let _ = writeln!(x, "        <track>");
        let mut pos = 0u64;
        for (i, (a, b)) in segs.iter().enumerate() {
            let _ = writeln!(x, "{}", clip("video", i + 1, pos, *a, *b, file_ref(), ""));
            pos += b - a;
        }
        let _ = writeln!(x, "        </track>");
    }
    let _ = writeln!(x, "      </video>");
    let _ = writeln!(x, "      <audio>");
    let _ = writeln!(x, "        <numOutputChannels>2</numOutputChannels>");
    for track in 1..=channels {
        let _ = writeln!(x, "        <track>");
        let mut pos = 0u64;
        for (i, (a, b)) in segs.iter().enumerate() {
            let extra = format!(
                "<sourcetrack><mediatype>audio</mediatype><trackindex>{track}</trackindex></sourcetrack>"
            );
            let id = format!("audio{track}");
            let _ = writeln!(x, "{}", clip(&id, i + 1, pos, *a, *b, file_ref(), &extra));
            pos += b - a;
        }
        let _ = writeln!(x, "        </track>");
    }
    let _ = writeln!(x, "      </audio>");
    let _ = writeln!(x, "    </media>");
    let _ = writeln!(x, "  </sequence>");
    let _ = writeln!(x, "</xmeml>");
    x
}

#[tauri::command]
pub fn pacing_export_timeline(
    state: State<'_, AppState>,
    path: String,
    params: PauseParams,
    flavor: String,
    dest: String,
) -> Result<(), String> {
    let a = get_analysis(&state, &path)?;
    let keep = kept_segments(a.info.duration, &detect_cuts(&a, params));
    let xml = match flavor.as_str() {
        "xmeml" => build_xmeml(Path::new(&path), &a.info, &keep),
        _ => build_fcpxml(Path::new(&path), &a.info, &keep),
    };
    std::fs::write(&dest, xml).map_err(|e| format!("Could not save: {e}"))
}

// ---------------------------------------------------------------------------
// Trimmed media export
// ---------------------------------------------------------------------------

fn ffmpeg_major() -> u32 {
    let Ok(mut cmd) = media::ffmpeg_cmd() else { return 0 };
    cmd.arg("-version");
    media::run(cmd)
        .ok()
        .and_then(|out| {
            let s = String::from_utf8_lossy(&out).to_string();
            let v = s.split_whitespace().nth(2)?.trim_start_matches('n').to_string();
            v.split('.').next()?.parse().ok()
        })
        .unwrap_or(0)
}

#[derive(Clone, Serialize)]
struct ExportProgress {
    progress: f64,
}

#[tauri::command]
pub async fn pacing_export_media(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    params: PauseParams,
    dest: String,
) -> Result<(), String> {
    let a = get_analysis(&state, &path)?;
    let keep = kept_segments(a.info.duration, &detect_cuts(&a, params));
    if keep.is_empty() {
        return Err("Nothing would be left after cutting.".into());
    }
    let script_path: PathBuf = state.cache_dir.join("pacing-filter.txt");
    tauri::async_runtime::spawn_blocking(move || export_media(&|p| { let _ = app.emit("pacing-export-progress", ExportProgress { progress: p }); }, &path, &a.info, &keep, &script_path, &dest))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn export_media(progress: &dyn Fn(f64), input: &str, info: &ProbeInfo, keep: &[[f64; 2]], script: &Path, dest: &str) -> Result<(), String> {
    let expr = keep
        .iter()
        .map(|k| format!("between(t,{:.4},{:.4})", k[0], k[1]))
        .collect::<Vec<_>>()
        .join("+");
    let mut graph = format!("[0:a:0]aselect='{expr}',asetpts=N/SR/TB[a]");
    if info.has_video {
        graph = format!("[0:v:0]select='{expr}',setpts=N/FRAME_RATE/TB[v];{graph}");
    }
    std::fs::write(script, &graph).map_err(|e| e.to_string())?;
    let kept: f64 = keep.iter().map(|k| k[1] - k[0]).sum();

    let mut cmd = media::ffmpeg_cmd()?;
    cmd.args(["-v", "error", "-progress", "pipe:1", "-nostats", "-i", input]);
    if ffmpeg_major() >= 7 {
        cmd.arg("-/filter_complex").arg(script);
    } else {
        cmd.arg("-filter_complex_script").arg(script);
    }
    if info.has_video {
        let enc = crate::commands::convert::h264_encoder_name();
        cmd.args(["-map", "[v]", "-map", "[a]", "-c:v", enc, "-pix_fmt", "yuv420p"]);
        if enc == "libx264" {
            cmd.args(["-crf", "19", "-preset", "fast"]);
        } else {
            let fps = if info.fps() > 0.0 { info.fps() } else { 30.0 };
            let bps = (info.width.max(640) as f64 * info.height.max(360) as f64 * fps * 0.12) as u64;
            cmd.args(["-b:v", &bps.clamp(2_000_000, 80_000_000).to_string()]);
        }
        cmd.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
    } else {
        cmd.args(["-map", "[a]", "-c:a", "pcm_s16le"]);
    }
    cmd.arg(dest).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
    let stdout = child.stdout.take().ok_or("no ffmpeg output")?;
    let mut stderr = child.stderr.take();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = std::io::Read::read_to_string(e, &mut s);
        }
        s
    });
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<f64>() {
                let pct = (us / 1_000_000.0 / kept * 100.0).clamp(0.0, 99.0);
                progress(pct.floor());
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = err_thread.join().unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(dest);
        return Err(errors.lines().last().unwrap_or("Export failed.").to_string());
    }
    progress(100.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analysis(pattern: &[(f64, f32)]) -> Analysis {
        let mut db = Vec::new();
        for (secs, level) in pattern {
            db.extend(std::iter::repeat(*level).take((secs / WINDOW).round() as usize));
        }
        let info = ProbeInfo {
            duration: db.len() as f64 * WINDOW,
            has_audio: true,
            fps_num: 30,
            fps_den: 1,
            audio_rate: 48000,
            audio_channels: 2,
            ..Default::default()
        };
        Analysis { info, db }
    }

    const P: PauseParams = PauseParams { threshold_db: -40.0, min_pause: 0.5, keep_space: 0.1 };

    #[test]
    fn cuts_long_pauses_and_keeps_breath_space() {
        let a = analysis(&[(2.0, -10.0), (1.0, -60.0), (2.0, -10.0)]);
        let cuts = detect_cuts(&a, P);
        assert_eq!(cuts.len(), 1);
        assert!((cuts[0][0] - 2.1).abs() < 1e-6 && (cuts[0][1] - 2.9).abs() < 1e-6);
        let keep = kept_segments(a.info.duration, &cuts);
        assert_eq!(keep.len(), 2);
    }

    #[test]
    fn ignores_short_pauses_and_trims_edges_fully() {
        let a = analysis(&[(1.0, -60.0), (2.0, -10.0), (0.3, -60.0), (2.0, -10.0), (1.0, -60.0)]);
        let cuts = detect_cuts(&a, P);
        assert_eq!(cuts.len(), 2);
        assert_eq!(cuts[0][0], 0.0);
        assert!((cuts[1][1] - a.info.duration).abs() < 1e-6);
    }

    #[test]
    fn short_blip_does_not_split_a_pause() {
        let a = analysis(&[(2.0, -10.0), (0.4, -60.0), (0.03, -20.0), (0.4, -60.0), (2.0, -10.0)]);
        assert_eq!(detect_cuts(&a, P).len(), 1);
    }

    #[test]
    fn timelines_are_well_formed() {
        let a = analysis(&[(2.0, -10.0), (1.0, -60.0), (2.0, -10.0)]);
        let keep = kept_segments(a.info.duration, &detect_cuts(&a, P));
        let f = build_fcpxml(Path::new("/tmp/My Show & Co.wav"), &a.info, &keep);
        assert!(f.contains("file:///tmp/My%20Show%20%26%20Co.wav"));
        assert_eq!(f.matches("<asset-clip").count(), 2);
        let x = build_xmeml(Path::new("/tmp/show.wav"), &a.info, &keep);
        assert_eq!(x.matches("<clipitem").count(), 4); // 2 segments x 2 audio channels
        assert_eq!(x.matches("<pathurl>").count(), 1);
    }
}
