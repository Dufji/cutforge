//! End-to-end checks against real media files. Ignored by default; run with
//!   CUTFORGE_TEST_MEDIA=/path/to/folder cargo test -- --ignored --nocapture
//! The folder needs `clip.mp4` (any short video with audio), `speech.wav` (speech with
//! long pauses) and `talk.mp4` (a video of that speech). Outputs go to a temp folder.

use std::path::{Path, PathBuf};

use crate::caption_render::{self, CaptionJob, SpeakerStyle};
use crate::commands::{convert, pacing, transcribe};
use crate::media;

fn media_dir() -> Option<PathBuf> {
    std::env::var_os("CUTFORGE_TEST_MEDIA").map(PathBuf::from)
}

fn work_copy(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("cutforge-e2e");
    std::fs::create_dir_all(&dir).unwrap();
    let dst = dir.join(name);
    std::fs::copy(media_dir().unwrap().join(name), &dst).unwrap();
    dst
}

#[test]
#[ignore]
fn convert_every_format() {
    if media_dir().is_none() {
        return;
    }
    let cases: &[(&str, &[&str])] = &[
        ("clip.mp4", &[
            "mp4", "mp4_fast", "mp4_hevc", "mov", "mov_alpha", "webm", "mkv", "avi", "gif",
            "mp3", "wav", "m4a", "flac", "ogg", "opus", "aiff", "png", "jpg", "webp",
        ]),
        ("speech.wav", &["mp3", "m4a", "flac", "ogg", "opus", "aiff", "wav"]),
        ("alpha.png", &["png", "jpg", "webp", "gif_still", "bmp", "tiff", "ico"]),
        ("photo.heic", &["jpg", "png", "webp"]),
    ];
    for (name, formats) in cases {
        let src = work_copy(name);
        for fmt in *formats {
            let started = std::time::Instant::now();
            let out = convert::convert_one(&|_| {}, src.to_str().unwrap(), convert::Format::parse(fmt).unwrap(), None)
                .unwrap_or_else(|e| panic!("{name} -> {fmt}: {e}"));
            let size = std::fs::metadata(&out).unwrap().len();
            let what = media::probe(Path::new(&out))
                .map(|i| format!("{} {}x{} {:.1}s {}", i.video_codec, i.width, i.height, i.duration, i.audio_codec))
                .unwrap_or_else(|_| "(not probed)".into());
            println!("{name:>11} -> {fmt:<9} {size:>10} B  {what}  [{:.1}s]", started.elapsed().as_secs_f64());
            assert!(size > 0);
        }
    }
    // Wrong-way conversions fail with a readable message instead of a broken file.
    let audio = work_copy("speech.wav");
    let err = convert::convert_one(&|_| {}, audio.to_str().unwrap(), convert::Format::Mp4, None).unwrap_err();
    assert!(err.contains("audio"), "{err}");
    let png = work_copy("alpha.png");
    let err = convert::convert_one(&|_| {}, png.to_str().unwrap(), convert::Format::Mp3, None).unwrap_err();
    assert!(err.contains("image"), "{err}");

    // Size limits still hold.
    let src = work_copy("clip.mp4");
    for (fmt, mb) in [("mp4", 2u32), ("mp4_hevc", 2), ("mp4_fast", 3), ("m4a", 1)] {
        let out = convert::convert_one(&|_| {}, src.to_str().unwrap(), convert::Format::parse(fmt).unwrap(), Some(mb)).unwrap();
        let size = std::fs::metadata(&out).unwrap().len();
        println!("limit {mb} MB {fmt:<9} -> {size} B");
        assert!(size <= mb as u64 * 1024 * 1024, "{fmt} over {mb} MB");
    }
    println!("h264: {}", convert::h264_encoder_name());
}

fn params() -> pacing::PauseParams {
    pacing::PauseParams { threshold_db: -38.0, min_pause: 0.45, keep_space: 0.14 }
}

#[test]
#[ignore]
fn cut_pauses_timeline_and_media() {
    if media_dir().is_none() {
        return;
    }
    for name in ["speech.wav", "talk.mp4"] {
        let src = work_copy(name);
        let a = pacing::analyze(&src).unwrap();
        let cuts = pacing::detect_cuts(&a, params());
        let keep = pacing::kept_segments(a.info.duration, &cuts);
        let kept: f64 = keep.iter().map(|k| k[1] - k[0]).sum();
        println!("{name}: {:.2}s -> {:.2}s, {} cuts {:?}", a.info.duration, kept, cuts.len(), cuts);
        assert!(cuts.len() >= 3, "expected the scripted pauses to be found");

        let dir = src.parent().unwrap();
        let fcp = dir.join(format!("{name}.fcpxml"));
        std::fs::write(&fcp, pacing::build_fcpxml(&src, &a.info, &keep)).unwrap();
        let xml = dir.join(format!("{name}.xml"));
        std::fs::write(&xml, pacing::build_xmeml(&src, &a.info, &keep)).unwrap();
        for f in [&fcp, &xml] {
            let ok = std::process::Command::new("xmllint").arg("--noout").arg(f).status().map(|s| s.success()).unwrap_or(true);
            assert!(ok, "{} is not well-formed XML", f.display());
        }

        let ext = if a.info.has_video { "mp4" } else { "wav" };
        let out = dir.join(format!("{name}.trimmed.{ext}"));
        let script = dir.join("filter.txt");
        pacing::export_media(&|_| {}, src.to_str().unwrap(), &a.info, &keep, &script, out.to_str().unwrap()).unwrap();
        let got = media::probe(&out).unwrap().duration;
        println!("  trimmed file: {got:.2}s (expected {kept:.2}s) -> {}", out.display());
        assert!((got - kept).abs() < 0.25, "trimmed length {got} vs {kept}");
    }
}

#[test]
#[ignore]
fn transcribe_and_export_captions() {
    if media_dir().is_none() {
        return;
    }
    let Some(engine) = ["whisper-cli", "whisper-cpp"].iter().find_map(|n| media::find_tool(n)) else {
        println!("whisper.cpp not installed; skipping");
        return;
    };
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let model = home.join(".local/share/whisper-models/ggml-base.en.bin");
    if !model.is_file() {
        println!("no model at {}; skipping", model.display());
        return;
    }
    let src = work_copy("talk.mp4");
    let dir = src.parent().unwrap().to_path_buf();
    let mut words = transcribe::run_whisper(&|_| {}, &engine, &model, &dir.join("whisper"), &src).unwrap();
    println!("{} words: {}", words.len(), words.iter().map(|w| format!("{}@{:.2}", w.text, w.start)).collect::<Vec<_>>().join(" "));
    assert!(words.len() >= 10);
    // Second sentence onward to speaker 2, to exercise the per-speaker badge.
    let split = words.iter().position(|w| w.text.ends_with('?')).map(|i| i + 1).unwrap_or(3);
    for w in &mut words[split..] {
        w.speaker = 1;
    }

    for (mode, ext) in [("overlay", "mov"), ("burn", "mp4")] {
        let dest = dir.join(format!("captions.{ext}"));
        let job = CaptionJob {
            source: Some(src.to_string_lossy().into_owned()),
            words: words.clone(),
            speakers: vec![
                SpeakerStyle { name: "Steve".into(), color: "#38BDF8".into(), head_path: None },
                SpeakerStyle { name: "Alex".into(), color: "#F472B6".into(), head_path: None },
            ],
            motion: "pop".into(),
            smoothness: 65.0,
            uppercase: false,
            show_heads: true,
            vertical: false,
            mode: mode.into(),
            dest: dest.to_string_lossy().into_owned(),
        };
        let started = std::time::Instant::now();
        caption_render::export(&|_| {}, job).unwrap_or_else(|e| panic!("{mode}: {e}"));
        let info = media::probe(&dest).unwrap();
        println!("{mode}: {} {}x{} {:.2}s {} in {:.1}s", dest.display(), info.width, info.height, info.duration, info.video_codec, started.elapsed().as_secs_f64());
        assert!(info.has_video);
    }
}

#[test]
#[ignore]
fn index_a_real_folder() {
    let Some(dir) = std::env::var_os("CUTFORGE_TEST_FOLDER").map(PathBuf::from) else { return };
    let db_path = std::env::temp_dir().join("cutforge-e2e-index.sqlite3");
    let _ = std::fs::remove_file(&db_path);
    let db = std::sync::Mutex::new(crate::state::open_db(&db_path).unwrap());
    db.lock().unwrap().execute("INSERT INTO folders (id, path, added_at) VALUES (1, ?1, 0)", [dir.to_string_lossy()]).unwrap();
    let started = std::time::Instant::now();
    crate::commands::audio_library::index_folder(&db, &|_| {}, 1, &dir).unwrap();
    let first = started.elapsed();
    crate::commands::audio_library::index_folder(&db, &|_| {}, 1, &dir).unwrap();
    let conn = db.lock().unwrap();
    let mut stmt = conn.prepare("SELECT category, COUNT(*) FROM local_tracks GROUP BY category ORDER BY 2 DESC").unwrap();
    let rows: Vec<(String, i64)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    println!("indexed in {:.1}s (rescan {:.1}s): {rows:?}", first.as_secs_f64(), (started.elapsed() - first).as_secs_f64());
    let mut stmt = conn.prepare("SELECT title, category, tags, duration FROM local_tracks ORDER BY RANDOM() LIMIT 8").unwrap();
    for r in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?))).unwrap() {
        println!("  {:?}", r.unwrap());
    }
    assert!(rows.iter().map(|r| r.1).sum::<i64>() > 0);
}
