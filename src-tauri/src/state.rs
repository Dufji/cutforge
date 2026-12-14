use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::Connection;

use crate::commands::pacing::Analysis;

pub struct AppState {
    pub db: Mutex<Connection>,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub starter_dir: PathBuf,
    pub http: reqwest::Client,
    /// Loudness analyses for Cut Pauses, keyed by file path.
    pub analyses: Mutex<HashMap<String, Analysis>>,
}

impl AppState {
    pub fn setting(&self, key: &str) -> Option<String> {
        let db = self.db.lock().ok()?;
        db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let db = self.db.lock().map_err(|e| e.to_string())?;
        if value.is_empty() {
            db.execute("DELETE FROM settings WHERE key = ?1", [key])
        } else {
            db.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
        }
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

pub fn open_db(path: &std::path::Path) -> Result<Connection, String> {
    let db = Connection::open(path).map_err(|e| e.to_string())?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS settings (
             key   TEXT PRIMARY KEY,
             value TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS folders (
             id       INTEGER PRIMARY KEY,
             path     TEXT NOT NULL UNIQUE,
             added_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS local_tracks (
             id        INTEGER PRIMARY KEY,
             folder_id INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
             path      TEXT NOT NULL UNIQUE,
             title     TEXT NOT NULL,
             category  TEXT NOT NULL,
             tags      TEXT NOT NULL,
             duration  REAL NOT NULL,
             mtime     INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS local_tracks_folder ON local_tracks(folder_id);",
    )
    .map_err(|e| e.to_string())?;
    Ok(db)
}
