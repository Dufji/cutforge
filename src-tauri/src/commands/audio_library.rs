//! Categorized sound & music library.
//!
//! Four sources feed one list:
//! * the synthesized CutForge Starter Pack (CC0, always available),
//! * the curated open index (`catalog/index.json` in the GitHub repo),
//! * an endless online feed from Openverse (Freesound, Wikimedia Commons, Jamendo and more),
//!   restricted to CC0, public domain and CC BY, with no account or key,
//! * folders the user links on disk, indexed into SQLite and auto-categorized.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::media;
use crate::starter_pack;
use crate::state::AppState;

pub const CATEGORIES: [&str; 6] = [
    "Minecraft / Gaming",
    "SFX",
    "Music",
    "Transitions",
    "UI & Clicks",
    "Ambience",
];

const OPEN_INDEX_URL: &str = "https://raw.githubusercontent.com/Dufji/cutforge/main/catalog/index.json";
const BUNDLED_INDEX: &str = include_str!("../../../catalog/index.json");
const OPENVERSE_AUDIO: &str = "https://api.openverse.org/v1/audio/";

const AUDIO_EXTENSIONS: [&str; 12] = [
    "wav", "mp3", "ogg", "oga", "flac", "m4a", "aac", "aif", "aiff", "opus", "caf", "webm",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub title: String,
    pub category: String,
    pub tags: Vec<String>,
    /// "CC0", "CC-BY" or "Own" (a file from the user's own folder).
    pub license: String,
    pub author: String,
    /// "Starter Pack", "Open Index", "Freesound", "Wikimedia Commons" or "Your Folder".
    pub source: String,
    pub duration: f64,
    pub path: Option<String>,
    pub url: Option<String>,
    pub source_url: Option<String>,
    pub credit: Option<String>,
}

// ---------------------------------------------------------------------------
// Auto-categorizing by keywords
// ---------------------------------------------------------------------------

const CATEGORY_KEYWORDS: [(&str, &[&str]); 5] = [
    (
        "Minecraft / Gaming",
        &[
            "minecraft", "mc", "game", "games", "gaming", "videogame", "8bit", "16bit", "chiptune", "chip",
            "arcade", "retro", "pixel", "xp", "levelup", "powerup", "pickup", "coin", "nes", "rpg", "boss",
        ],
    ),
    (
        "Transitions",
        &["whoosh", "whooshes", "swoosh", "swish", "woosh", "transition", "transitions", "riser", "risers", "swipe", "sweep", "reverse"],
    ),
    (
        "UI & Clicks",
        &["click", "clicks", "ui", "button", "buttons", "tap", "beep", "notification", "notify", "menu", "interface", "blip", "select", "hover"],
    ),
    (
        "Ambience",
        &[
            "ambience", "ambiences", "ambient", "atmosphere", "atmos", "roomtone", "wind", "rain", "forest", "cave",
            "nature", "birds", "city", "drone", "soundscape", "night", "ocean", "water",
        ],
    ),
    (
        "Music",
        &["music", "song", "songs", "bgm", "soundtrack", "ost", "beat", "beats", "instrumental", "lofi", "theme", "melody", "loop", "loops"],
    ),
];

const TAG_KEYWORDS: [(&str, &[&str]); 8] = [
    ("Whoosh", &["whoosh", "swoosh", "swish", "woosh", "swipe", "swing", "air", "pass", "transition"]),
    ("Impact", &["impact", "hit", "hits", "boom", "punch", "slam", "thud", "crash", "smash", "bonk", "explosion", "explode", "bang"]),
    ("Pop", &["pop", "pops", "bubble", "pluck", "blip", "pickup", "coin", "plop"]),
    ("Chill", &["chill", "lofi", "relax", "relaxing", "calm", "soft", "mellow", "peaceful"]),
    ("Tension", &["tension", "suspense", "horror", "dark", "creepy", "scary", "riser", "drone", "chase", "thriller"]),
    ("Retro", &["retro", "8bit", "16bit", "chiptune", "chip", "arcade", "pixel", "nes", "bit"]),
    ("Sub Bass", &["sub", "bass", "808", "drop", "rumble"]),
    ("Foley", &["foley", "footstep", "footsteps", "step", "cloth", "door", "paper", "hand", "hands", "grab"]),
];

/// Lower-case words from a path or title, splitting on punctuation and camelCase.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && prev_lower && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
            cur.extend(c.to_lowercase());
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn categorize(text: &str, duration: f64) -> (String, Vec<String>) {
    let toks = tokens(text);
    let has = |kw: &&str| toks.iter().any(|t| t == kw);

    let category = CATEGORY_KEYWORDS
        .iter()
        .find(|(_, kws)| kws.iter().any(|k| has(k)))
        .map(|(c, _)| c.to_string())
        .unwrap_or_else(|| if duration >= 45.0 { "Music".into() } else { "SFX".into() });

    let tags = TAG_KEYWORDS
        .iter()
        .filter(|(_, kws)| kws.iter().any(|k| has(k)))
        .map(|(t, _)| t.to_string())
        .collect();

    (category, tags)
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn mtime(path: &Path) -> i64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Starter pack + local folders
// ---------------------------------------------------------------------------

fn starter_tracks(dir: &Path) -> Vec<Track> {
    starter_pack::sounds()
        .into_iter()
        .map(|s| {
            let path = dir.join(format!("{}.wav", s.file));
            Track {
                id: format!("pack:{}", s.file),
                title: s.title.to_string(),
                category: s.category.to_string(),
                tags: s.tags.iter().map(|t| t.to_string()).collect(),
                license: "CC0".into(),
                author: "CutForge Starter Pack".into(),
                source: "Starter Pack".into(),
                duration: starter_pack::wav_duration(&path),
                path: Some(path.to_string_lossy().into_owned()),
                url: None,
                source_url: None,
                credit: None,
            }
        })
        .collect()
}

/// Starter pack sounds plus every indexed file from the user's folders.
#[tauri::command]
pub fn library_local_tracks(state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    let mut tracks = starter_tracks(&state.starter_dir);
    let db = state.db.lock().map_err(|e| e.to_string())?;
    let mut stmt = db
        .prepare("SELECT id, path, title, category, tags, duration FROM local_tracks ORDER BY title COLLATE NOCASE")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            let tags: String = r.get(4)?;
            Ok(Track {
                id: format!("local:{}", r.get::<_, i64>(0)?),
                path: Some(r.get(1)?),
                title: r.get(2)?,
                category: r.get(3)?,
                tags: tags.split(',').filter(|t| !t.is_empty()).map(String::from).collect(),
                duration: r.get(5)?,
                license: "Own".into(),
                author: "Your file".into(),
                source: "Your Folder".into(),
                url: None,
                source_url: None,
                credit: None,
            })
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        tracks.push(row.map_err(|e| e.to_string())?);
    }
    Ok(tracks)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub count: i64,
}

#[tauri::command]
pub fn library_folders(state: State<'_, AppState>) -> Result<Vec<Folder>, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    let mut stmt = db
        .prepare(
            "SELECT f.id, f.path, (SELECT COUNT(*) FROM local_tracks t WHERE t.folder_id = f.id)
             FROM folders f ORDER BY f.added_at",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok(Folder { id: r.get(0)?, path: r.get(1)?, count: r.get(2)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IndexProgress {
    folder_id: i64,
    done: usize,
    total: usize,
    finished: bool,
}

#[tauri::command]
pub fn library_add_folder(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<i64, String> {
    let p = PathBuf::from(&path);
    if !p.is_dir() {
        return Err("That folder does not exist.".into());
    }
    let id = {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        db.execute(
            "INSERT INTO folders (path, added_at) VALUES (?1, ?2) ON CONFLICT(path) DO NOTHING",
            rusqlite::params![path, now],
        )
        .map_err(|e| e.to_string())?;
        db.query_row("SELECT id FROM folders WHERE path = ?1", [&path], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?
    };
    allow_folder_playback(&app, &p);
    spawn_index(app, id, p);
    Ok(id)
}

#[tauri::command]
pub fn library_remove_folder(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    db.execute("DELETE FROM local_tracks WHERE folder_id = ?1", [id])
        .and_then(|_| db.execute("DELETE FROM folders WHERE id = ?1", [id]))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Let the webview play audio straight from a linked folder (asset protocol).
pub fn allow_folder_playback(app: &AppHandle, dir: &Path) {
    let _ = app.asset_protocol_scope().allow_directory(dir, true);
}

/// Re-scan every linked folder in the background (called once at startup).
pub fn rescan_all(app: &AppHandle) {
    let state = app.state::<AppState>();
    let folders: Vec<(i64, String)> = match state.db.lock() {
        Ok(db) => db
            .prepare("SELECT id, path FROM folders")
            .and_then(|mut s| {
                s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap_or_default(),
        Err(_) => return,
    };
    for (id, path) in folders {
        let p = PathBuf::from(path);
        if p.is_dir() {
            allow_folder_playback(app, &p);
            spawn_index(app.clone(), id, p);
        }
    }
}

fn spawn_index(app: AppHandle, folder_id: i64, dir: PathBuf) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let emit = |p: IndexProgress| {
            let _ = app.emit("library-index-progress", p);
        };
        if let Err(e) = index_folder(&state.db, &emit, folder_id, &dir) {
            eprintln!("indexing {} failed: {e}", dir.display());
        }
        let _ = app.emit("library-changed", ());
    });
}

/// Incremental index: probe only new or modified files, drop files that disappeared.
pub(crate) fn index_folder(
    db: &Mutex<rusqlite::Connection>,
    progress: &(dyn Fn(IndexProgress) + Sync),
    folder_id: i64,
    dir: &Path,
) -> Result<(), String> {
    let known: HashMap<String, i64> = {
        let db = db.lock().map_err(|e| e.to_string())?;
        let mut stmt = db
            .prepare("SELECT path, mtime FROM local_tracks WHERE folder_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([folder_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.filter_map(Result::ok).collect()
    };

    let files: Vec<PathBuf> = walkdir::WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && is_audio(e.path()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with("._"))
        .map(|e| e.into_path())
        .collect();

    let present: std::collections::HashSet<String> =
        files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let todo: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| known.get(p.to_string_lossy().as_ref()) != Some(&mtime(p)))
        .collect();

    let total = todo.len();
    let emit = |done: usize, finished: bool| progress(IndexProgress { folder_id, done, total, finished });
    emit(0, total == 0);

    // Probe in parallel; ffprobe is the slow part.
    let queue = Mutex::new(todo.into_iter());
    let results: Mutex<Vec<(PathBuf, f64)>> = Mutex::new(Vec::with_capacity(total));
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let next = queue.lock().ok().and_then(|mut q| q.next());
                let Some(path) = next else { break };
                let duration = media::probe(&path).map(|p| p.duration).unwrap_or(-1.0);
                let mut r = results.lock().unwrap();
                r.push((path, duration));
                let done = r.len();
                drop(r);
                if done % 20 == 0 {
                    emit(done, false);
                }
            });
        }
    });

    let results = results.into_inner().map_err(|e| e.to_string())?;
    let mut db = db.lock().map_err(|e| e.to_string())?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    for (path, duration) in results {
        if duration <= 0.0 {
            continue; // unreadable or empty file
        }
        let rel = path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().into_owned();
        let title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel.clone());
        let (category, tags) = categorize(&rel, duration);
        tx.execute(
            "INSERT INTO local_tracks (folder_id, path, title, category, tags, duration, mtime)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(path) DO UPDATE SET title = excluded.title, category = excluded.category,
               tags = excluded.tags, duration = excluded.duration, mtime = excluded.mtime",
            rusqlite::params![
                folder_id,
                path.to_string_lossy(),
                title,
                category,
                tags.join(","),
                duration,
                mtime(&path)
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    for gone in known.keys().filter(|k| !present.contains(*k)) {
        tx.execute("DELETE FROM local_tracks WHERE path = ?1", [gone])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    drop(db);
    emit(total, true);
    Ok(())
}

// ---------------------------------------------------------------------------
// Curated open index
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct IndexFile {
    #[serde(default)]
    tracks: Vec<IndexEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexEntry {
    id: String,
    title: String,
    category: String,
    #[serde(default)]
    tags: Vec<String>,
    license: String,
    author: String,
    url: String,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    credit: Option<String>,
}

fn parse_index(text: &str) -> Vec<Track> {
    let Ok(file) = serde_json::from_str::<IndexFile>(text) else {
        return Vec::new();
    };
    file.tracks
        .into_iter()
        // Only licenses that are safe for monetized videos make it into the app.
        .filter(|e| e.license == "CC0" || e.license == "CC-BY")
        .filter(|e| e.url.starts_with("https://"))
        .map(|e| {
            let category = if CATEGORIES.contains(&e.category.as_str()) { e.category } else { "SFX".into() };
            let credit = if e.license == "CC-BY" {
                e.credit.or_else(|| {
                    Some(format!(
                        "\"{}\" by {}{} — CC BY",
                        e.title,
                        e.author,
                        e.source_url.as_deref().map(|u| format!(" ({u})")).unwrap_or_default()
                    ))
                })
            } else {
                None
            };
            Track {
                id: format!("index:{}", e.id),
                title: e.title,
                category,
                tags: e.tags,
                license: e.license,
                author: e.author,
                source: "Open Index".into(),
                duration: e.duration,
                path: None,
                url: Some(e.url),
                source_url: e.source_url,
                credit,
            }
        })
        .collect()
}

#[tauri::command]
pub async fn library_open_index(state: State<'_, AppState>) -> Result<Vec<Track>, String> {
    let cache = state.data_dir.join("open-index.json");
    let fetched = async {
        let resp = state
            .http
            .get(OPEN_INDEX_URL)
            .timeout(Duration::from_secs(8))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        resp.text().await.ok()
    }
    .await;

    if let Some(text) = fetched.filter(|t| serde_json::from_str::<IndexFile>(t).is_ok()) {
        let _ = std::fs::write(&cache, &text);
        return Ok(parse_index(&text));
    }
    if let Ok(text) = std::fs::read_to_string(&cache) {
        return Ok(parse_index(&text));
    }
    Ok(parse_index(BUNDLED_INDEX))
}

// ---------------------------------------------------------------------------
// Online feed: Openverse (no account, no key)
// ---------------------------------------------------------------------------
//
// Openverse indexes openly licensed audio from Freesound, Wikimedia Commons, Jamendo,
// ccMixter and others. Anonymous use is limited per user (not per app): 20 results a page,
// 240 per query, 100 requests a minute. To give an endless list, every search or category
// becomes a chain of related queries ("streams"); the app walks through their pages as the
// user scrolls and drops duplicates.

/// A query Openverse runs for one part of the feed.
#[derive(Debug, Clone, PartialEq)]
struct Stream {
    q: String,
    music_only: bool,
    sfx_only: bool,
}

const PAGE_SIZE: u32 = 20;
const MAX_PAGES: u32 = 12; // 240 results, the anonymous limit per query
/// When browsing (no search text), take this many pages from each query per round, so the
/// list mixes topics instead of showing 240 "impact" sounds before anything else.
const PAGES_PER_VISIT: u32 = 2;

/// Where the feed goes after `cur`. Searches read their best query to the end first;
/// browsing goes round-robin over the queries, a little deeper each round.
fn next_cursor(browse: bool, cur: Cursor, last_page: u32, got_results: bool, streams: usize) -> Option<Cursor> {
    let more_here = got_results && cur.page < last_page;
    if !browse {
        return if more_here {
            Some(Cursor { stream: cur.stream, page: cur.page + 1 })
        } else if cur.stream + 1 < streams {
            Some(Cursor { stream: cur.stream + 1, page: 1 })
        } else {
            None
        };
    }
    let round = (cur.page - 1) / PAGES_PER_VISIT;
    let first_of_round = round * PAGES_PER_VISIT + 1;
    if more_here && cur.page < first_of_round + PAGES_PER_VISIT - 1 {
        return Some(Cursor { stream: cur.stream, page: cur.page + 1 });
    }
    if cur.stream + 1 < streams {
        return Some(Cursor { stream: cur.stream + 1, page: first_of_round });
    }
    let next_round = first_of_round + PAGES_PER_VISIT;
    (next_round <= MAX_PAGES).then_some(Cursor { stream: 0, page: next_round })
}

const SEEDS_GAMING: &[&str] = &[
    "8-bit", "chiptune", "retro game", "arcade", "coin", "power up", "level up", "game over", "jump", "pickup", "blip",
    "laser", "pixel", "rpg", "fantasy", "dungeon", "cave", "mining", "pickaxe", "anvil", "zombie", "monster", "victory",
    "fanfare", "boss", "spell", "potion", "chest", "sword", "bow", "footsteps gravel", "block", "explosion retro",
];
const SEEDS_SFX: &[&str] = &[
    "impact", "hit", "explosion", "punch", "glass", "door", "footsteps", "laser", "zap", "boing", "pop", "splash", "fire",
    "thunder", "crash", "slam", "swing", "metal", "wood", "scream", "laugh", "applause", "alarm", "gunshot", "sword",
    "magic", "water", "wind", "engine", "car", "dog", "cat", "bird", "bell", "drum hit", "cartoon", "comedy", "fail",
    "boom", "bonk", "squeak", "rip", "paper", "keyboard typing", "camera shutter", "cash register", "heartbeat", "sneeze",
];
const SEEDS_MUSIC: &[&str] = &[
    "", "epic", "chill", "lofi", "happy", "sad", "cinematic", "electronic", "rock", "piano", "ambient", "jazz", "hip hop",
    "orchestral", "funk", "acoustic", "upbeat", "dark", "suspense", "comedy", "funny", "retro", "synthwave", "background",
    "dance", "guitar", "trailer", "adventure", "horror", "calm", "corporate", "inspiring", "game", "dubstep", "folk",
];
const SEEDS_TRANSITIONS: &[&str] = &[
    "whoosh", "swoosh", "swish", "riser", "transition", "sweep", "reverse", "woosh", "swipe", "zoom", "pass by", "flyby",
    "rise", "build up", "drop", "stinger", "braam", "glitch",
];
const SEEDS_UI: &[&str] = &[
    "click", "button", "ui", "notification", "beep", "blip", "tap", "interface", "menu", "select", "toggle", "error",
    "success", "alert", "message", "chime", "ding", "pop click", "switch", "typing",
];
const SEEDS_AMBIENCE: &[&str] = &[
    "ambience", "ambient", "atmosphere", "forest", "rain", "wind", "city", "crowd", "night", "ocean", "river", "birds",
    "cave", "room tone", "office", "cafe", "traffic", "storm", "fire crackling", "jungle", "desert", "space", "drone",
    "underwater", "market", "school", "park", "subway", "snow", "insects",
];
/// Extra words appended to a typed search, to reach past the first 240 results.
const MODIFIERS: &[&str] = &["sound", "effect", "sfx", "loop", "short", "long", "hit", "music", "ambience", "funny"];

fn seeds_for(category: &str) -> Vec<Stream> {
    let make = |seeds: &[&str], music_only: bool, sfx_only: bool| -> Vec<Stream> {
        seeds.iter().map(|q| Stream { q: q.to_string(), music_only, sfx_only }).collect()
    };
    match category {
        "Minecraft / Gaming" => make(SEEDS_GAMING, false, false),
        "SFX" => make(SEEDS_SFX, false, true),
        "Music" => make(SEEDS_MUSIC, true, false),
        "Transitions" => make(SEEDS_TRANSITIONS, false, true),
        "UI & Clicks" => make(SEEDS_UI, false, true),
        "Ambience" => make(SEEDS_AMBIENCE, false, true),
        _ => {
            // "All": take turns between the categories so the feed stays varied.
            let lists = [
                make(SEEDS_SFX, false, true),
                make(SEEDS_MUSIC, true, false),
                make(SEEDS_GAMING, false, false),
                make(SEEDS_TRANSITIONS, false, true),
                make(SEEDS_AMBIENCE, false, true),
                make(SEEDS_UI, false, true),
            ];
            let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
            (0..longest).flat_map(|i| lists.iter().filter_map(move |l| l.get(i).cloned())).collect()
        }
    }
}

/// The chain of queries behind one search box + category combination.
fn streams_for(query: &str, category: &str) -> Vec<Stream> {
    let q = query.trim();
    if q.is_empty() {
        return seeds_for(category);
    }
    let music_only = category == "Music";
    let sfx_only = matches!(category, "SFX" | "Transitions" | "UI & Clicks" | "Ambience");
    let mut out = vec![Stream { q: q.to_string(), music_only, sfx_only }];
    out.extend(
        MODIFIERS
            .iter()
            .filter(|m| !q.to_lowercase().contains(*m))
            .filter(|m| !(music_only && matches!(**m, "sfx" | "effect" | "hit" | "ambience")))
            .map(|m| Stream { q: format!("{q} {m}"), music_only, sfx_only }),
    );
    out
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Cursor {
    pub stream: usize,
    pub page: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlinePage {
    pub tracks: Vec<Track>,
    /// Where to continue; None when the feed has nothing more.
    pub next: Option<Cursor>,
}

#[derive(Deserialize)]
struct OvResponse {
    #[serde(default)]
    page_count: u32,
    #[serde(default)]
    results: Vec<OvAudio>,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Deserialize)]
struct OvTag {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct OvAudio {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    creator: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    foreign_landing_url: Option<String>,
    #[serde(default)]
    license: String,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    attribution: Option<String>,
    #[serde(default)]
    mature: bool,
    #[serde(default)]
    tags: Option<Vec<OvTag>>,
}

/// Spoken-word recordings (spoken Wikipedia articles, audiobooks, lectures) aren't sound
/// effects or music, and they crowd the results.
fn is_spoken_word(title: &str) -> bool {
    let t = title.to_lowercase();
    ["wikipedia", "spoken", "article", "audiobook", "librivox", "chapter", "lecture", "interview", "podcast", "speech", "pronunciation", "reading of", "poem"]
        .iter()
        .any(|w| t.contains(w))
}

/// Pronunciation clips (Lingua Libre, "En-us-word.ogg") swamp Commons results.
fn is_pronunciation(title: &str) -> bool {
    let name = title.trim_start_matches("File:");
    if name.starts_with("LL-") {
        return true;
    }
    let mut parts = name.splitn(3, '-');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(rest)) => {
            a.len() <= 3 && a.chars().all(|c| c.is_ascii_alphabetic()) && b.len() <= 4 && !rest.contains(' ')
        }
        (Some(a), Some(rest), None) => a.len() <= 3 && a.chars().all(|c| c.is_ascii_alphabetic()) && !rest.contains(' ') && rest.len() < 24,
        _ => false,
    }
}

fn source_name(s: &str) -> String {
    match s {
        "freesound" => "Freesound".into(),
        "wikimedia_audio" => "Wikimedia Commons".into(),
        "jamendo" => "Jamendo".into(),
        "ccmixter" => "ccMixter".into(),
        other => {
            let spaced = other.replace('_', " ");
            let mut c = spaced.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

fn openverse_tracks(body: OvResponse, stream: &Stream, category: &str, cc0_only: bool) -> Vec<Track> {
    body.results
        .into_iter()
        .filter_map(|a| {
            // Licenses are filtered by the request too; check again on our side.
            let license = match a.license.as_str() {
                "cc0" | "pdm" => "CC0",
                "by" if !cc0_only => "CC-BY",
                _ => return None,
            };
            let url = a.url.filter(|u| u.starts_with("https://"))?;
            let title = a.title.unwrap_or_default().trim().to_string();
            if title.is_empty() || a.mature || is_spoken_word(&title) || is_pronunciation(&title) {
                return None;
            }
            if matches!(a.category.as_deref(), Some("audiobook" | "podcast" | "news" | "pronunciation")) {
                return None;
            }
            let duration = a.duration.unwrap_or(0.0) / 1000.0;
            if duration > 900.0 {
                return None;
            }
            let source = a.source.as_deref().map(source_name).unwrap_or_else(|| "Openverse".into());
            let is_music = stream.music_only || a.category.as_deref() == Some("music") || matches!(a.source.as_deref(), Some("jamendo" | "ccmixter"));
            let tag_words: Vec<String> = a.tags.unwrap_or_default().into_iter().map(|t| t.name).collect();
            let (auto_cat, tags) = categorize(&format!("{title} {}", tag_words.join(" ")), 0.0);
            let category = if is_music {
                "Music".to_string()
            } else if CATEGORIES.contains(&category) {
                category.to_string()
            } else {
                auto_cat
            };
            let lower = title.to_lowercase();
            let clean_title = [".wav", ".mp3", ".ogg", ".flac", ".aiff", ".aif", ".m4a"]
                .iter()
                .find(|ext| lower.ends_with(*ext))
                .map(|ext| title[..title.len() - ext.len()].to_string())
                .unwrap_or_else(|| title.clone());
            let author = a.creator.filter(|c| !c.trim().is_empty()).unwrap_or_else(|| format!("{source} contributor"));
            Some(Track {
                id: format!("ov:{}", a.id),
                title: clean_title,
                category,
                tags,
                license: license.into(),
                credit: (license == "CC-BY").then(|| {
                    a.attribution.clone().unwrap_or_else(|| format!("\"{title}\" by {author} — CC BY"))
                }),
                author,
                source,
                duration,
                path: None,
                url: Some(url),
                source_url: a.foreign_landing_url,
            })
        })
        .collect()
}

async fn fetch_stream_page(http: &reqwest::Client, stream: &Stream, page: u32, cc0_only: bool) -> Result<OvResponse, String> {
    let mut params: Vec<(&str, String)> = vec![
        ("license", if cc0_only { "cc0,pdm".into() } else { "cc0,pdm,by".into() }),
        ("page_size", PAGE_SIZE.to_string()),
        ("page", page.to_string()),
        ("mature", "false".into()),
    ];
    if !stream.q.is_empty() {
        params.push(("q", stream.q.clone()));
    }
    if stream.music_only {
        params.push(("category", "music".into()));
    }
    if stream.sfx_only {
        params.push(("source", "freesound,wikimedia_audio".into()));
    }
    let resp = http
        .get(OPENVERSE_AUDIO)
        .query(&params)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the online library: {e}"))?;
    match resp.status().as_u16() {
        429 => return Err("You've hit the online library's limit for now (100 pages a minute, 1,000 a day). Give it a minute.".into()),
        s if s >= 500 => return Err("The online library is having trouble right now. Try again in a moment.".into()),
        _ => {}
    }
    let status = resp.status();
    let body: OvResponse = resp.json().await.map_err(|e| format!("Unexpected reply from the online library: {e}"))?;
    if !status.is_success() {
        // 400 here means "past the last page" for this query; treat it as the end.
        if status.as_u16() == 400 {
            return Ok(OvResponse { page_count: 0, results: Vec::new(), detail: body.detail });
        }
        return Err(body.detail.unwrap_or_else(|| format!("Online search failed ({status}).")));
    }
    Ok(body)
}

/// One page of the endless online feed for a search + category.
#[tauri::command]
pub async fn online_page(
    state: State<'_, AppState>,
    query: String,
    category: String,
    cc0_only: bool,
    cursor: Cursor,
) -> Result<OnlinePage, String> {
    let streams = streams_for(&query, &category);
    let browse = query.trim().is_empty();
    let mut cur = cursor;
    // Skip over queries that have run dry, but don't burn through the rate limit doing it.
    for _ in 0..4 {
        let Some(stream) = streams.get(cur.stream) else {
            return Ok(OnlinePage { tracks: Vec::new(), next: None });
        };
        let body = fetch_stream_page(&state.http, stream, cur.page, cc0_only).await?;
        let last_page = body.page_count.min(MAX_PAGES);
        let got_results = !body.results.is_empty();
        let tracks = openverse_tracks(body, stream, &category, cc0_only);
        let next = next_cursor(browse, cur, last_page, got_results, streams.len());
        if !tracks.is_empty() || next.is_none() {
            return Ok(OnlinePage { tracks, next });
        }
        cur = next.unwrap();
    }
    Ok(OnlinePage { tracks: Vec::new(), next: Some(cur) })
}

// ---------------------------------------------------------------------------
// Getting a playable local copy
// ---------------------------------------------------------------------------

/// Return a local file path for a track, downloading remote previews into the cache.
#[tauri::command]
pub async fn library_ensure_local(state: State<'_, AppState>, track: Track) -> Result<String, String> {
    if let Some(p) = &track.path {
        if Path::new(p).is_file() {
            return Ok(p.clone());
        }
        return Err("This file is no longer on disk.".into());
    }
    let url = track.url.as_deref().ok_or("This track has no file.")?;
    if !url.starts_with("https://") {
        return Err("Refusing to download from a non-HTTPS address.".into());
    }
    let ext = url
        .rsplit('/')
        .next()
        .and_then(|last| last.split('?').next())
        .and_then(|name| name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
        .filter(|e| AUDIO_EXTENSIONS.contains(&e.as_str()))
        .unwrap_or_else(|| "mp3".into());
    let dir = state.cache_dir.join("downloads");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("{}.{ext}", media::safe_file_stem(&track.id.replace(':', "_"))));
    if file.is_file() {
        return Ok(file.to_string_lossy().into_owned());
    }

    let resp = state.http.get(url).timeout(Duration::from_secs(60)).send().await.map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download failed ({}).", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("Download failed: {e}"))?;
    let tmp = file.with_extension("part");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorizes_by_keywords() {
        assert_eq!(categorize("SFX/Whooshes/fast_whoosh_01.wav", 1.0).0, "Transitions");
        assert_eq!(categorize("Minecraft/xp_pickup.ogg", 0.5).0, "Minecraft / Gaming");
        assert_eq!(categorize("ui/ButtonClick.wav", 0.2).0, "UI & Clicks");
        assert_eq!(categorize("field/forest_morning.flac", 60.0).0, "Ambience");
        assert_eq!(categorize("random_take_04.wav", 2.0).0, "SFX");
        assert_eq!(categorize("random_take_04.wav", 120.0).0, "Music");
    }

    #[test]
    fn tags_from_camel_case() {
        let (_, tags) = categorize("HeavyImpactSubDrop.wav", 2.0);
        assert!(tags.contains(&"Impact".to_string()));
        assert!(tags.contains(&"Sub Bass".to_string()));
    }

    #[test]
    fn feeds_reach_past_one_query() {
        let all = streams_for("", "All");
        assert!(all.len() > 100, "browsing All should chain many queries");
        assert_eq!(all[0].q, "impact");
        assert!(all[1].music_only);
        let typed = streams_for("laser", "SFX");
        assert_eq!(typed[0].q, "laser");
        assert!(typed.len() > 5 && typed.iter().all(|s| s.sfx_only));
        assert!(streams_for("epic", "Music").iter().all(|s| s.music_only && !s.q.ends_with(" sfx")));
    }

    #[test]
    fn browsing_takes_turns_between_queries() {
        let c = |stream, page| Cursor { stream, page };
        // Two pages from a query, then the next query, then round two of the first.
        assert_eq!(next_cursor(true, c(0, 1), 12, true, 3), Some(c(0, 2)));
        assert_eq!(next_cursor(true, c(0, 2), 12, true, 3), Some(c(1, 1)));
        assert_eq!(next_cursor(true, c(2, 2), 12, true, 3), Some(c(0, 3)));
        assert_eq!(next_cursor(true, c(1, 3), 3, true, 3), Some(c(2, 3))); // query ran out early
        assert_eq!(next_cursor(true, c(2, 12), 12, true, 3), None);
        // Searching reads the best query to its end first.
        assert_eq!(next_cursor(false, c(0, 2), 12, true, 3), Some(c(0, 3)));
        assert_eq!(next_cursor(false, c(0, 12), 12, true, 3), Some(c(1, 1)));
    }

    #[test]
    fn openverse_results_are_filtered() {
        let json = r#"{"page_count": 3, "results": [
            {"id":"a","title":"Deep Whoosh.wav","creator":"x","url":"https://cdn.freesound.org/a.mp3","license":"cc0","source":"freesound","duration":3155},
            {"id":"b","title":"Big Hit","creator":"y","url":"https://cdn.freesound.org/b.mp3","license":"by","source":"freesound","duration":800,"attribution":"\"Big Hit\" by y is licensed under CC BY 4.0."},
            {"id":"c","title":"Song","creator":"z","url":"https://cdn.freesound.org/c.mp3","license":"by-sa","source":"jamendo"},
            {"id":"d","title":"Spoken article wikipedia","url":"https://u/d.ogg","license":"cc0","source":"wikimedia_audio"},
            {"id":"e","title":"Insecure","url":"http://x/e.mp3","license":"cc0","source":"freesound"},
            {"id":"f","title":"Tune","creator":"q","url":"https://prod-1.storage.jamendo.com/?trackid=1","license":"by","source":"jamendo","category":"music"}
        ]}"#;
        let body: OvResponse = serde_json::from_str(json).unwrap();
        let s = Stream { q: "whoosh".into(), music_only: false, sfx_only: false };
        let t = openverse_tracks(body, &s, "All", false);
        assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["ov:a", "ov:b", "ov:f"]);
        assert_eq!(t[0].title, "Deep Whoosh");
        assert!((t[0].duration - 3.155).abs() < 1e-9);
        assert!(t[1].credit.as_deref().unwrap().contains("CC BY 4.0"));
        assert_eq!(t[2].category, "Music");
        assert_eq!(t[2].source, "Jamendo");

        let body: OvResponse = serde_json::from_str(json).unwrap();
        assert!(openverse_tracks(body, &s, "All", true).iter().all(|t| t.license == "CC0"));
    }

    #[test]
    fn pronunciation_clips_are_skipped() {
        assert!(is_pronunciation("File:LL-Q1860 (eng)-Arlo Barnes-whoosh.wav"));
        assert!(is_pronunciation("File:En-us-whoosh.ogg"));
        assert!(is_pronunciation("File:De-Haus.ogg"));
        assert!(!is_pronunciation("File:Stomping machine.ogg"));
        assert!(!is_pronunciation("File:Alien technology scanning device.ogg"));
        assert!(is_spoken_word("File:Big bang introduction article wikipedia spanish.ogg"));
        assert!(!is_spoken_word("File:Explosion 10.ogg"));
    }

    #[test]
    fn index_rejects_unsafe_licenses() {
        let json = r#"{"tracks":[
            {"id":"a","title":"A","category":"SFX","license":"CC0","author":"x","url":"https://e.org/a.wav"},
            {"id":"b","title":"B","category":"SFX","license":"CC-BY-NC","author":"x","url":"https://e.org/b.wav"},
            {"id":"c","title":"C","category":"Nope","license":"CC-BY","author":"y","url":"https://e.org/c.wav"},
            {"id":"d","title":"D","category":"SFX","license":"CC0","author":"x","url":"http://e.org/d.wav"}
        ]}"#;
        let t = parse_index(json);
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].category, "SFX");
        assert!(t[1].credit.as_deref().unwrap().contains("CC BY"));
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Walks the real Openverse feed: `cargo test openverse_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn openverse_live() {
        let http = reqwest::Client::builder().user_agent("CutForge-test (https://github.com/Dufji/cutforge)").build().unwrap();
        for (q, cat) in [("", "SFX"), ("", "Music"), ("whoosh", "All"), ("", "Minecraft / Gaming")] {
            let streams = streams_for(q, cat);
            let mut seen = std::collections::HashSet::new();
            let mut cur = Cursor { stream: 0, page: 1 };
            for _ in 0..3 {
                let s = &streams[cur.stream];
                let body = tauri::async_runtime::block_on(fetch_stream_page(&http, s, cur.page, false)).unwrap();
                let last = body.page_count.min(MAX_PAGES);
                let tracks = openverse_tracks(body, s, cat, false);
                for t in &tracks {
                    seen.insert(t.id.clone());
                }
                cur = if cur.page < last { Cursor { stream: cur.stream, page: cur.page + 1 } } else { Cursor { stream: cur.stream + 1, page: 1 } };
            }
            println!("{q:?} / {cat}: {} distinct tracks in 3 pages, {} queries in the feed", seen.len(), streams.len());
            assert!(seen.len() >= 30);
        }
    }
}
