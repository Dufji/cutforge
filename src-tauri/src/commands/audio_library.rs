//! Categorized sound & music library.
//!
//! Four sources feed one list:
//! * the synthesized CutForge Starter Pack (CC0, always available),
//! * the curated open index (`catalog/index.json` in the GitHub repo),
//! * Wikimedia Commons search (no account or key), restricted to CC0, public domain and CC BY,
//! * Freesound search with the app's own key baked in at build time (users never need one),
//!   restricted to CC0 and CC-BY,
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
const FREESOUND_SEARCH: &str = "https://freesound.org/apiv2/search/";
const COMMONS_API: &str = "https://commons.wikimedia.org/w/api.php";

/// CutForge's own Freesound key, supplied by the release build (`FREESOUND_API_KEY`).
/// Builds without it simply skip Freesound.
fn freesound_key() -> Option<&'static str> {
    option_env!("FREESOUND_API_KEY").map(str::trim).filter(|k| !k.is_empty())
}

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
// Freesound
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct FsResponse {
    #[serde(default)]
    results: Vec<FsSound>,
}

#[derive(Deserialize)]
struct FsSound {
    id: u64,
    name: String,
    #[serde(default)]
    tags: Vec<String>,
    username: String,
    license: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    previews: HashMap<String, String>,
}

/// Map an app category onto a Freesound tag filter.
fn freesound_tag_filter(category: &str) -> Option<&'static str> {
    Some(match category {
        "Minecraft / Gaming" => "tag:(game OR videogame OR 8bit OR 8-bit OR retro OR arcade OR chiptune)",
        "SFX" => "tag:(sfx OR effect OR impact OR hit OR foley OR explosion)",
        "Music" => "tag:(music OR loop OR song OR melody OR soundtrack)",
        "Transitions" => "tag:(whoosh OR swoosh OR transition OR riser OR swish)",
        "UI & Clicks" => "tag:(click OR ui OR button OR interface OR notification OR beep)",
        "Ambience" => "tag:(ambience OR ambient OR atmosphere OR soundscape OR field-recording)",
        _ => return None,
    })
}

#[tauri::command]
pub async fn freesound_search(
    state: State<'_, AppState>,
    query: String,
    category: String,
    cc0_only: bool,
) -> Result<Vec<Track>, String> {
    let Some(key) = freesound_key() else {
        return Ok(Vec::new());
    };

    // Whitelist only: CC0 and Attribution. Noncommercial and Sampling+ are never requested.
    let mut filter = if cc0_only {
        "license:\"Creative Commons 0\"".to_string()
    } else {
        "license:(\"Creative Commons 0\" OR \"Attribution\")".to_string()
    };
    if let Some(tag_filter) = freesound_tag_filter(&category) {
        filter.push(' ');
        filter.push_str(tag_filter);
    }

    let resp = state
        .http
        .get(FREESOUND_SEARCH)
        .query(&[
            ("query", query.as_str()),
            ("filter", filter.as_str()),
            ("fields", "id,name,tags,username,license,duration,previews"),
            ("page_size", "60"),
            ("sort", "score"),
            ("token", key),
        ])
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Freesound did not respond: {e}"))?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("Freesound search is unavailable right now.".into());
    }
    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("Freesound is busy right now. Try again in a minute.".into());
    }
    if !resp.status().is_success() {
        return Err(format!("Freesound search failed ({}).", resp.status()));
    }
    let body: FsResponse = resp.json().await.map_err(|e| format!("Unexpected Freesound reply: {e}"))?;

    Ok(body
        .results
        .into_iter()
        .filter_map(|s| {
            // Double-check the license on our side too.
            let license = match s.license.as_str() {
                "Creative Commons 0" => "CC0",
                "Attribution" => "CC-BY",
                _ => return None,
            };
            if cc0_only && license != "CC0" {
                return None;
            }
            let preview = s
                .previews
                .get("preview-hq-mp3")
                .or_else(|| s.previews.get("preview-hq-ogg"))?
                .clone();
            let page = format!("https://freesound.org/s/{}/", s.id);
            let (auto_cat, mut tags) = categorize(&format!("{} {}", s.name, s.tags.join(" ")), s.duration);
            let category = if CATEGORIES.contains(&category.as_str()) { category.clone() } else { auto_cat };
            tags.dedup();
            let title = s.name.trim().to_string();
            let credit = (license == "CC-BY")
                .then(|| format!("\"{}\" by {} — {} — CC BY", title, s.username, page));
            Some(Track {
                id: format!("freesound:{}", s.id),
                title,
                category,
                tags,
                license: license.into(),
                author: s.username,
                source: "Freesound".into(),
                duration: s.duration,
                path: None,
                url: Some(preview),
                source_url: Some(page),
                credit,
            })
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySettings {
    /// Online search sources this build can use.
    pub online_sources: Vec<&'static str>,
}

#[tauri::command]
pub fn library_settings() -> LibrarySettings {
    let mut online_sources = vec!["Wikimedia Commons"];
    if freesound_key().is_some() {
        online_sources.push("Freesound");
    }
    LibrarySettings { online_sources }
}

// ---------------------------------------------------------------------------
// Wikimedia Commons (no account, no key)
// ---------------------------------------------------------------------------

/// Licenses that are safe in a monetized video, from Commons' short license names.
/// ShareAlike, NonCommercial, NoDerivatives, GFDL and the like are all refused.
fn commons_license(short: &str) -> Option<&'static str> {
    let l = short.trim().to_ascii_lowercase();
    let unsafe_terms = ["sa", "nc", "nd", "gfdl", "gpl", "fal", "art libre", "copyrighted", "fair use"];
    let words: Vec<&str> = l.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if unsafe_terms.iter().any(|t| if t.contains(' ') { l.contains(t) } else { words.contains(t) }) {
        return None;
    }
    if l == "cc0" || l.starts_with("cc0 ") || l.contains("public domain") || l == "pd" || l.starts_with("pd-") || l.starts_with("pd ") {
        Some("CC0")
    } else if l.starts_with("cc by") || l.starts_with("cc-by") {
        Some("CC-BY")
    } else {
        None
    }
}

/// Spoken-word recordings (spoken Wikipedia articles, audiobooks, lectures) aren't sound
/// effects or music, and they crowd the results.
fn is_spoken_word(title: &str) -> bool {
    let t = title.to_lowercase();
    ["wikipedia", "spoken", "article", "audiobook", "librivox", "chapter", "lecture", "interview", "podcast", "speech", "pronunciation", "reading of", "poem"]
        .iter()
        .any(|w| t.contains(w))
}

/// Spoken-word pronunciation clips (Lingua Libre, "En-us-word.ogg") swamp search results.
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

fn strip_html(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").replace("&amp;", "&").replace("&#039;", "'").replace("&quot;", "\"")
}

fn commons_query(query: &str, category: &str) -> String {
    let hint = match category {
        // Single words: long OR-queries make Commons' search back off with "too busy".
        "Minecraft / Gaming" => "chiptune",
        "SFX" => "sound effect",
        "Music" => "music",
        "Transitions" => "whoosh",
        "UI & Clicks" => "click",
        "Ambience" => "ambient",
        _ => "",
    };
    let q = query.trim();
    let text = match (q.is_empty(), hint.is_empty()) {
        (false, _) => q.to_string(),
        (true, false) => hint.to_string(),
        (true, true) => "sound effect".to_string(),
    };
    format!("{text} filetype:audio")
}

#[derive(Deserialize)]
struct CommonsResponse {
    query: Option<CommonsQuery>,
    error: Option<CommonsError>,
}

#[derive(Deserialize)]
struct CommonsError {
    #[serde(default)]
    code: String,
    #[serde(default)]
    info: String,
}

#[derive(Deserialize)]
struct CommonsQuery {
    #[serde(default)]
    pages: Vec<CommonsPage>,
}

#[derive(Deserialize)]
struct CommonsPage {
    title: String,
    #[serde(default)]
    index: i64,
    #[serde(default)]
    imageinfo: Vec<CommonsInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
struct CommonsInfo {
    url: String,
    descriptionurl: String,
    #[serde(default)]
    mime: String,
    #[serde(default)]
    duration: f64,
    #[serde(default)]
    extmetadata: HashMap<String, CommonsMeta>,
}

#[derive(Deserialize)]
struct CommonsMeta {
    #[serde(default)]
    value: serde_json::Value,
}

fn meta(info: &CommonsInfo, key: &str) -> String {
    info.extmetadata
        .get(key)
        .map(|m| match &m.value {
            serde_json::Value::String(s) => strip_html(s),
            other => other.to_string(),
        })
        .unwrap_or_default()
}

fn commons_tracks(body: CommonsResponse, category: &str, cc0_only: bool) -> Vec<Track> {
    let mut pages = body.query.map(|q| q.pages).unwrap_or_default();
    pages.sort_by_key(|p| p.index);
    pages
        .into_iter()
        .filter_map(|p| {
            let info = p.imageinfo.into_iter().next()?;
            if !(info.mime.starts_with("audio/") || info.mime == "application/ogg") || info.mime.contains("midi") {
                return None;
            }
            if is_pronunciation(&p.title) || is_spoken_word(&p.title) || info.duration <= 0.0 || info.duration > 600.0 {
                return None;
            }
            let license = commons_license(&meta(&info, "LicenseShortName"))?;
            if cc0_only && license != "CC0" {
                return None;
            }
            let title = p
                .title
                .trim_start_matches("File:")
                .rsplit_once('.')
                .map(|(t, _)| t.to_string())
                .unwrap_or_else(|| p.title.clone())
                .replace('_', " ");
            let artist = meta(&info, "Artist");
            let author = if artist.is_empty() { "Wikimedia Commons contributor".to_string() } else { artist.chars().take(60).collect() };
            // Length alone doesn't make a field recording "Music", so only keywords decide here.
            let (auto_cat, tags) = categorize(&title, 0.0);
            let category = if CATEGORIES.contains(&category) { category.to_string() } else { auto_cat };
            let credit = (license == "CC-BY").then(|| {
                format!("\"{}\" by {} — {} — {}", title, author, info.descriptionurl, meta(&info, "LicenseShortName"))
            });
            Some(Track {
                id: format!("commons:{}", p.title.trim_start_matches("File:")),
                title,
                category,
                tags,
                license: license.into(),
                author,
                source: "Wikimedia Commons".into(),
                duration: info.duration,
                path: None,
                url: Some(info.url),
                source_url: Some(info.descriptionurl),
                credit,
            })
        })
        .collect()
}

/// Recent Commons results, so flipping between categories doesn't re-query the API.
static COMMONS_CACHE: Mutex<Vec<(String, Vec<Track>)>> = Mutex::new(Vec::new());

#[tauri::command]
pub async fn commons_search(
    state: State<'_, AppState>,
    query: String,
    category: String,
    cc0_only: bool,
) -> Result<Vec<Track>, String> {
    let key = format!("{}|{}|{}", query.trim().to_lowercase(), category, cc0_only);
    if let Some((_, hit)) = COMMONS_CACHE.lock().ok().and_then(|c| c.iter().find(|(k, _)| *k == key).cloned()) {
        return Ok(hit);
    }
    let search = commons_query(&query, &category);
    for attempt in 0..2 {
        let resp = state
            .http
            .get(COMMONS_API)
            .query(&[
                ("action", "query"),
                ("format", "json"),
                ("formatversion", "2"),
                ("generator", "search"),
                ("gsrsearch", search.as_str()),
                ("gsrnamespace", "6"),
                ("gsrlimit", "50"),
                ("prop", "imageinfo"),
                ("iiprop", "url|size|mime|extmetadata"),
                ("iiextmetadatafilter", "LicenseShortName|Artist"),
            ])
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| format!("Wikimedia Commons did not respond: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Wikimedia Commons search failed ({}).", resp.status()));
        }
        let mut body: CommonsResponse = resp.json().await.map_err(|e| format!("Unexpected Commons reply: {e}"))?;
        if let Some(err) = body.error.take() {
            // Commons sheds load with "too busy"; one quiet retry usually gets through.
            if err.code.contains("too-busy") && attempt == 0 {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                continue;
            }
            return Err(if err.code.contains("too-busy") {
                "Wikimedia Commons is busy right now. Try again in a moment.".into()
            } else {
                format!("Wikimedia Commons: {}", err.info)
            });
        }
        let tracks = commons_tracks(body, &category, cc0_only);
        if let Ok(mut cache) = COMMONS_CACHE.lock() {
            if cache.len() >= 60 {
                cache.remove(0);
            }
            cache.push((key, tracks.clone()));
        }
        return Ok(tracks);
    }
    unreachable!("the loop always returns")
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

    let mut req = state.http.get(url).timeout(Duration::from_secs(60));
    if url.starts_with("https://freesound.org/") {
        if let Some(key) = freesound_key() {
            req = req.header("Authorization", format!("Token {key}"));
        }
    }
    let resp = req.send().await.map_err(|e| format!("Download failed: {e}"))?;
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
    fn commons_licenses_are_whitelisted() {
        for ok in ["CC0", "Public domain", "PD-self", "CC BY 4.0", "CC BY 3.0", "CC-BY-2.0"] {
            assert!(commons_license(ok).is_some(), "{ok}");
        }
        for bad in ["CC BY-SA 4.0", "CC BY-SA 3.0", "CC BY-NC 2.0", "GFDL", "CC BY-ND 4.0", "Copyrighted free use", ""] {
            assert!(commons_license(bad).is_none(), "{bad}");
        }
        assert_eq!(commons_license("Public domain"), Some("CC0"));
        assert_eq!(commons_license("CC BY 4.0"), Some("CC-BY"));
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

    /// Hits the real Commons API: `cargo test commons_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn commons_live() {
        let client = reqwest::Client::builder().user_agent("CutForge-test (https://github.com/Dufji/cutforge)").build().unwrap();
        for (q, cat) in [("whoosh", "All"), ("", "Music"), ("explosion", "SFX"), ("", "Ambience")] {
            let body: CommonsResponse = tauri::async_runtime::block_on(async {
                client
                    .get(COMMONS_API)
                    .query(&[
                        ("action", "query"), ("format", "json"), ("formatversion", "2"), ("generator", "search"),
                        ("gsrsearch", commons_query(q, cat).as_str()), ("gsrnamespace", "6"), ("gsrlimit", "50"),
                        ("prop", "imageinfo"), ("iiprop", "url|size|mime|extmetadata"),
                        ("iiextmetadatafilter", "LicenseShortName|Artist"),
                    ])
                    .send().await.unwrap().json().await.unwrap()
            });
            let tracks = commons_tracks(body, cat, false);
            println!("{q:?} / {cat}: {} tracks", tracks.len());
            for t in tracks.iter().take(4) {
                println!("   {} | {} | {} | {:.1}s | {}", t.title, t.license, t.author, t.duration, t.url.as_deref().unwrap_or(""));
            }
            assert!(tracks.iter().all(|t| t.license == "CC0" || t.license == "CC-BY"));
        }
    }
}
