//! Waveform peaks, region trimming to WAV and the native drag-out helpers.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use crate::media;
use crate::state::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Waveform {
    pub duration: f64,
    pub peaks: Vec<f32>,
}

/// Peak amplitude per bucket (0..1), for drawing the trimmer waveform.
#[tauri::command]
pub async fn waveform_peaks(path: String, buckets: usize) -> Result<Waveform, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let rate = 8_000;
        let samples = media::decode_mono_f32(Path::new(&path), rate)?;
        if samples.is_empty() {
            return Err("This file has no audio.".to_string());
        }
        let buckets = buckets.clamp(16, 4_000);
        let per = (samples.len() as f64 / buckets as f64).max(1.0);
        let mut peaks: Vec<f32> = (0..buckets)
            .map(|b| {
                let start = (b as f64 * per) as usize;
                let end = (((b + 1) as f64 * per) as usize).min(samples.len());
                samples[start.min(end)..end].iter().fold(0.0f32, |m, v| m.max(v.abs()))
            })
            .collect();
        let max = peaks.iter().cloned().fold(0.0f32, f32::max);
        if max > 0.0 {
            peaks.iter_mut().for_each(|p| *p /= max);
        }
        Ok(Waveform { duration: samples.len() as f64 / rate as f64, peaks })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Render `start..end` seconds of a file into a 48 kHz WAV in the cache and return its path.
/// The file name carries the track title so it reads well once dropped on a timeline.
#[tauri::command]
pub async fn render_region(
    state: State<'_, AppState>,
    path: String,
    title: String,
    start: f64,
    end: f64,
    duration: f64,
) -> Result<String, String> {
    let dir = state.cache_dir.join("clips");
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let start = start.max(0.0);
        let end = if duration > 0.0 { end.min(duration) } else { end };
        let span = end - start;
        if span < 0.01 {
            return Err("Select a longer region.".to_string());
        }
        let trimmed = start > 0.005 || (duration > 0.0 && end < duration - 0.005);
        let stem = media::safe_file_stem(&title);
        let name = if trimmed {
            format!("{stem} ({:.2}-{:.2}s).wav", start, end)
        } else {
            format!("{stem}.wav")
        };
        let out = dir.join(name);
        if out.is_file() {
            return Ok(out.to_string_lossy().into_owned());
        }

        let mut cmd = media::ffmpeg_cmd()?;
        cmd.args(["-v", "error", "-ss"])
            .arg(format!("{start:.4}"))
            .arg("-i")
            .arg(&path)
            .arg("-t")
            .arg(format!("{span:.4}"))
            .args(["-vn", "-map_metadata", "-1", "-ar", "48000", "-c:a", "pcm_s16le"]);
        if trimmed {
            // 3 ms fades so the cut points never click.
            let fade = 0.003f64.min(span / 4.0);
            cmd.arg("-af").arg(format!(
                "afade=t=in:st=0:d={fade:.4},afade=t=out:st={:.4}:d={fade:.4}",
                span - fade
            ));
        }
        let tmp = out.with_extension("part.wav");
        cmd.arg(&tmp);
        media::run(cmd)?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
        Ok(out.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Copy a rendered clip to where the user chose to save it.
#[tauri::command]
pub fn save_clip(from: String, to: String) -> Result<(), String> {
    std::fs::copy(&from, &to).map(|_| ()).map_err(|e| format!("Could not save: {e}"))
}

/// Path of the small image the OS shows under the cursor while dragging a clip out.
#[tauri::command]
pub fn drag_icon(state: State<'_, AppState>) -> Result<String, String> {
    let path: PathBuf = state.cache_dir.join("drag-icon.png");
    if !path.is_file() {
        std::fs::write(&path, include_bytes!("../../icons/32x32.png")).map_err(|e| e.to_string())?;
    }
    Ok(path.to_string_lossy().into_owned())
}
