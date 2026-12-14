//! Captions: word-level speech-to-text with whisper.cpp, Minecraft head lookup, and export.
//!
//! Transcription runs the whisper.cpp CLI (`whisper-cli`) on a 16 kHz mono copy of the
//! audio, one word per segment, which gives word timings without extra tooling. The
//! binary is found as a bundled sidecar or on PATH; the ggml model is chosen by the user
//! or picked up from the usual folders.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::caption_render::{self, CaptionJob};
use crate::media;
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub speaker: usize,
}

fn whisper_binary() -> Option<PathBuf> {
    ["whisper-cli", "whisper-cpp"].iter().find_map(|n| media::find_tool(n))
}

fn model_dirs(state: &AppState) -> Vec<PathBuf> {
    let mut dirs = vec![state.data_dir.join("models")];
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/share/whisper-models"));
        dirs.push(home.join(".cache/whisper"));
    }
    dirs
}

fn find_model(state: &AppState) -> Option<PathBuf> {
    if let Some(p) = state.setting("whisper_model").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let mut found: Vec<PathBuf> = model_dirs(state)
        .into_iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            n.starts_with("ggml-") && n.ends_with(".bin")
        })
        .collect();
    // Prefer a balanced model: base, then small, then the rest.
    let rank = |p: &PathBuf| {
        let n = p.to_string_lossy();
        if n.contains("base") { 0 } else if n.contains("small") { 1 } else if n.contains("medium") { 2 } else if n.contains("tiny") { 3 } else { 4 }
    };
    found.sort_by_key(rank);
    found.into_iter().next()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub engine: Option<String>,
    pub model: Option<String>,
}

#[tauri::command]
pub fn captions_engine(state: State<'_, AppState>) -> EngineStatus {
    EngineStatus {
        engine: whisper_binary().map(|p| p.to_string_lossy().into_owned()),
        model: find_model(&state).map(|p| p.to_string_lossy().into_owned()),
    }
}

#[tauri::command]
pub fn set_whisper_model(state: State<'_, AppState>, path: String) -> Result<(), String> {
    if !Path::new(&path).is_file() {
        return Err("That model file does not exist.".into());
    }
    state.set_setting("whisper_model", &path)
}

/// Let the preview <video> element read the chosen file through the asset protocol.
#[tauri::command]
pub fn allow_media(app: AppHandle, path: String) -> Result<(), String> {
    app.asset_protocol_scope().allow_file(&path).map_err(|e| e.to_string())
}

#[derive(Clone, Serialize)]
struct Progress {
    progress: f64,
}

#[tauri::command]
pub async fn transcribe(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<Vec<Word>, String> {
    let engine = whisper_binary().ok_or("Speech-to-text engine (whisper.cpp) is not installed.")?;
    let model = find_model(&state).ok_or("No speech model chosen yet.")?;
    let work = state.cache_dir.join("transcribe");
    tauri::async_runtime::spawn_blocking(move || run_whisper(&|p| { let _ = app.emit("transcribe-progress", Progress { progress: p }); }, &engine, &model, &work, Path::new(&path)))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) fn run_whisper(progress: &dyn Fn(f64), engine: &Path, model: &Path, work: &Path, input: &Path) -> Result<Vec<Word>, String> {
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let wav = work.join("audio16k.wav");
    let out_base = work.join("transcript");
    let _ = std::fs::remove_file(out_base.with_extension("json"));

    let mut cmd = media::ffmpeg_cmd()?;
    cmd.args(["-v", "error", "-i"])
        .arg(input)
        .args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(&wav);
    media::run(cmd).map_err(|e| format!("Could not read the audio: {e}"))?;

    let english_only = model.to_string_lossy().contains(".en");
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    let mut cmd = std::process::Command::new(engine);
    media::hide_window(&mut cmd);
    cmd.arg("-m")
        .arg(model)
        .arg("-f")
        .arg(&wav)
        .args(["-ojf", "-pp", "-t", &threads.to_string()])
        .args(["-l", if english_only { "en" } else { "auto" }])
        .arg("-of")
        .arg(&out_base)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start whisper.cpp: {e}"))?;
    let mut tail: Vec<String> = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(idx) = line.find("progress =") {
                let pct: f64 = line[idx + 10..].trim().trim_end_matches('%').trim().parse().unwrap_or(0.0);
                progress(pct * 0.95);
            }
            tail.push(line);
            if tail.len() > 6 {
                tail.remove(0);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("Transcription failed: {}", tail.join(" ")));
    }
    let json = std::fs::read_to_string(out_base.with_extension("json")).map_err(|e| e.to_string())?;
    let segments = parse_segments(&json)?;
    let samples = media::decode_mono_f32(&wav, 16_000)?;
    let words = align(&segments, &speech_intervals(&samples, 16_000));
    progress(100.0);
    Ok(words)
}

/// One whisper segment (roughly a sentence) and its words, before alignment.
#[derive(Debug, Clone)]
struct Segment {
    start: f64,
    end: f64,
    words: Vec<String>,
}

fn is_annotation(t: &str) -> bool {
    (t.starts_with('[') && t.ends_with(']')) || (t.starts_with('(') && t.ends_with(')')) || (t.starts_with('*') && t.ends_with('*'))
}

/// Read whisper.cpp's full JSON: segment times plus the words rebuilt from its tokens.
fn parse_segments(json: &str) -> Result<Vec<Segment>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let segs = v.get("transcription").and_then(|t| t.as_array()).ok_or("Empty transcript")?;
    let mut out = Vec::new();
    for s in segs {
        let text = s.get("text").and_then(|t| t.as_str()).unwrap_or("").trim();
        if text.is_empty() || is_annotation(text) {
            continue;
        }
        let start = s.pointer("/offsets/from").and_then(|o| o.as_f64()).unwrap_or(0.0) / 1000.0;
        let end = s.pointer("/offsets/to").and_then(|o| o.as_f64()).unwrap_or(0.0) / 1000.0;

        let mut words: Vec<String> = Vec::new();
        match s.get("tokens").and_then(|t| t.as_array()) {
            Some(tokens) => {
                for t in tokens {
                    let piece = t.get("text").and_then(|x| x.as_str()).unwrap_or("");
                    if piece.starts_with("[_") || piece.is_empty() {
                        continue; // timestamps and special tokens
                    }
                    if piece.starts_with(' ') || words.is_empty() {
                        words.push(piece.trim().to_string());
                    } else if let Some(last) = words.last_mut() {
                        last.push_str(piece);
                    }
                }
            }
            None => words.extend(text.split_whitespace().map(String::from)),
        }
        // Lone punctuation sticks to the word before it; drop [annotations].
        let mut merged: Vec<String> = Vec::new();
        for w in words.into_iter().filter(|w| !w.is_empty() && !is_annotation(w)) {
            if w.chars().all(|c| !c.is_alphanumeric()) {
                if let Some(last) = merged.last_mut() {
                    last.push_str(&w);
                }
            } else {
                merged.push(w);
            }
        }
        if !merged.is_empty() {
            out.push(Segment { start, end: end.max(start + 0.05), words: merged });
        }
    }
    Ok(out)
}

/// Where someone is (probably) talking, from loudness in 10 ms windows with a threshold
/// that adapts to the recording's noise floor.
fn speech_intervals(samples: &[f32], rate: usize) -> Vec<(f64, f64)> {
    let win = rate / 100;
    let db: Vec<f32> = samples
        .chunks(win)
        .map(|c| {
            let ms = c.iter().map(|s| s * s).sum::<f32>() / c.len().max(1) as f32;
            10.0 * ms.max(1e-12).log10()
        })
        .collect();
    if db.is_empty() {
        return Vec::new();
    }
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pct = |p: f32| sorted[((sorted.len() - 1) as f32 * p) as usize];
    let (floor, loud) = (pct(0.15), pct(0.95));
    let thr = (floor + 0.35 * (loud - floor)).max(floor + 6.0);

    let mut on: Vec<bool> = db.iter().map(|d| *d > thr).collect();
    // Close gaps shorter than 150 ms (inside words), then drop blips shorter than 60 ms.
    let fill = |on: &mut Vec<bool>, value: bool, max_len: usize| {
        let n = on.len();
        let mut i = 0;
        while i < n {
            if on[i] == value {
                i += 1;
                continue;
            }
            let s = i;
            while i < n && on[i] != value {
                i += 1;
            }
            if s > 0 && i < n && i - s <= max_len {
                on[s..i].iter_mut().for_each(|x| *x = value);
            }
        }
    };
    fill(&mut on, true, 15);
    fill(&mut on, false, 6);

    let mut out = Vec::new();
    let mut i = 0;
    while i < on.len() {
        if on[i] {
            let s = i;
            while i < on.len() && on[i] {
                i += 1;
            }
            out.push((s as f64 * 0.01, i as f64 * 0.01));
        } else {
            i += 1;
        }
    }
    out
}

/// Spread each segment's words over the speech that actually happens inside it.
/// whisper.cpp's own word times drift into pauses; its sentence boundaries are close
/// enough to say which stretch of speech belongs to which sentence.
fn align(segments: &[Segment], speech: &[(f64, f64)]) -> Vec<Word> {
    // 1. Cut speech at the midpoints between sentences, unless a piece would be tiny
    //    (then whisper's boundary is just a little off and the piece joins its neighbour).
    const MIN_PIECE: f64 = 0.5;
    let cuts: Vec<f64> = segments.windows(2).map(|w| (w[0].end + w[1].start) / 2.0).collect();
    let mut pieces: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in speech {
        let mut bits = vec![a];
        bits.extend(cuts.iter().copied().filter(|c| *c > a && *c < b));
        bits.push(b);
        let mut run: Vec<(f64, f64)> = bits.windows(2).map(|w| (w[0], w[1])).collect();
        let mut i = 0;
        while run.len() > 1 && i < run.len() {
            if run[i].1 - run[i].0 < MIN_PIECE {
                let left = i.checked_sub(1).map(|j| run[j].1 - run[j].0).unwrap_or(-1.0);
                let right = run.get(i + 1).map(|r| r.1 - r.0).unwrap_or(-1.0);
                if right >= left {
                    run[i + 1].0 = run[i].0;
                } else {
                    run[i - 1].1 = run[i].1;
                }
                run.remove(i);
                i = 0;
            } else {
                i += 1;
            }
        }
        pieces.extend(run);
    }

    // 2. Give each piece to the sentence its middle is closest to.
    let mut owned: Vec<Vec<(f64, f64)>> = vec![Vec::new(); segments.len()];
    for p in pieces {
        let mid = (p.0 + p.1) / 2.0;
        let dist = |s: &Segment| if mid < s.start { s.start - mid } else if mid > s.end { mid - s.end } else { 0.0 };
        if let Some((i, d)) = segments
            .iter()
            .enumerate()
            .map(|(i, s)| (i, dist(s)))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            if d < 1.0 {
                owned[i].push(p);
            }
        }
    }

    // 3. Lay the words over their sentence's speech, proportional to word length.
    let mut words = Vec::new();
    let mut last_end = 0.0f64;
    for (seg, mut parts) in segments.iter().zip(owned) {
        parts.retain(|p| p.1 > last_end);
        parts.iter_mut().for_each(|p| p.0 = p.0.max(last_end));
        if parts.is_empty() {
            let a = seg.start.max(last_end);
            parts.push((a, seg.end.max(a + 0.05)));
        }
        let total: f64 = parts.iter().map(|(a, b)| b - a).sum();
        let weights: Vec<f64> = seg
            .words
            .iter()
            .map(|w| w.chars().filter(|c| c.is_alphanumeric()).count() as f64 + 1.5)
            .collect();
        let sum: f64 = weights.iter().sum();

        // "Seconds of speech" to clock time, skipping the pauses between parts.
        let map = |t: f64, prefer_end: bool| {
            let mut acc = 0.0;
            for &(a, b) in &parts {
                let len = b - a;
                if t < acc + len || (prefer_end && t <= acc + len + 1e-9) {
                    return a + (t - acc);
                }
                acc += len;
            }
            parts.last().map(|p| p.1).unwrap_or(seg.end)
        };

        let mut cum = 0.0;
        for (text, wt) in seg.words.iter().zip(&weights) {
            let s = map(cum / sum * total, false);
            cum += wt;
            let e = map(cum / sum * total, true);
            words.push(Word { text: text.clone(), start: s, end: e.max(s + 0.05), speaker: 0 });
        }
        last_end = parts.last().map(|p| p.1).unwrap_or(last_end);
    }
    words
}

/// Fetch (and cache for a week) a player's 2D head from mc-heads.net. Returns a local PNG path.
#[tauri::command]
pub async fn mc_head(state: State<'_, AppState>, username: String) -> Result<String, String> {
    let name = username.trim();
    if name.is_empty() || name.len() > 16 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Not a valid Minecraft username.".into());
    }
    let dir = state.cache_dir.join("heads");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{}.png", name.to_ascii_lowercase()));
    let fresh = file
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|age| age < Duration::from_secs(7 * 24 * 3600))
        .unwrap_or(false);
    if fresh {
        return Ok(file.to_string_lossy().into_owned());
    }
    let resp = state
        .http
        .get(format!("https://mc-heads.net/avatar/{name}/64"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Could not reach mc-heads.net: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("No skin found ({}).", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if !bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Err("mc-heads.net did not return an image.".into());
    }
    std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn export_captions(app: AppHandle, job: CaptionJob) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || caption_render::export(&|p| { let _ = app.emit("caption-export-progress", Progress { progress: p }); }, job))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilds_words_from_tokens() {
        let json = r#"{"transcription":[
            {"offsets":{"from":0,"to":4000},"text":" Hey, did you miss it?","tokens":[
                {"text":"[_BEG_]"},{"text":" Hey"},{"text":","},{"text":" did"},{"text":" you"},
                {"text":" mis"},{"text":"s"},{"text":" it"},{"text":"?"},{"text":"[_TT_200]"}]},
            {"offsets":{"from":4000,"to":5000},"text":" [BLANK_AUDIO]","tokens":[]}
        ]}"#;
        let segs = parse_segments(json).unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].words, vec!["Hey,", "did", "you", "miss", "it?"]);
    }

    #[test]
    fn aligns_words_to_speech_not_pauses() {
        // whisper says 0-4 s, but speech is only 0.1-2.5 s; the next sentence really starts
        // at 3.6 s, a little before whisper's 4.0 s boundary.
        let segs = vec![
            Segment { start: 0.0, end: 4.0, words: vec!["one".into(), "two".into(), "three".into()] },
            Segment { start: 4.0, end: 7.0, words: vec!["four".into(), "five".into()] },
        ];
        let speech = vec![(0.1, 2.5), (3.6, 5.0)];
        let w = align(&segs, &speech);
        assert!(w[2].end <= 2.5 + 1e-9, "first sentence ends with its speech: {:?}", w[2]);
        assert!((w[3].start - 3.6).abs() < 1e-9, "second starts with its speech: {:?}", w[3]);
        assert!(w[4].end <= 5.0 + 1e-9);
        assert!(w.windows(2).all(|p| p[1].start >= p[0].start));

        // Speech 6.67-8.0 belongs to the sentence whisper put at 7-10 s, not the one before.
        let segs = vec![
            Segment { start: 4.0, end: 7.0, words: vec!["sticks".into()] },
            Segment { start: 7.0, end: 10.0, words: vec!["stop".into(), "laughing".into()] },
        ];
        let w = align(&segs, &[(4.14, 5.57), (6.67, 8.0)]);
        assert!((w[0].end - 5.57).abs() < 1e-9 && (w[1].start - 6.67).abs() < 1e-9, "{w:?}");
    }
}
