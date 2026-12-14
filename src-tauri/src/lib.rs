mod caption_render;
#[cfg(test)]
mod media_tests;
mod commands;
mod media;
mod starter_pack;
mod state;

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::Manager;

use commands::{audio_library, audio_slice, convert, pacing, transcribe};
use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_process::init());

    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let cache_dir = app.path().app_cache_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            std::fs::create_dir_all(&cache_dir)?;

            let starter_dir = starter_pack::ensure(&data_dir)?;
            let db = state::open_db(&data_dir.join("library.sqlite3"))?;
            let http = reqwest::Client::builder()
                .user_agent(concat!("CutForge/", env!("CARGO_PKG_VERSION"), " (https://github.com/Dufji/cutforge)"))
                .build()?;

            app.manage(AppState {
                db: Mutex::new(db),
                data_dir,
                cache_dir,
                starter_dir,
                http,
                analyses: Mutex::new(HashMap::new()),
            });

            audio_library::rescan_all(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            audio_library::library_local_tracks,
            audio_library::library_folders,
            audio_library::library_add_folder,
            audio_library::library_remove_folder,
            audio_library::library_open_index,
            audio_library::library_settings,
            audio_library::freesound_search,
            audio_library::commons_search,
            audio_library::library_ensure_local,
            audio_slice::waveform_peaks,
            audio_slice::render_region,
            audio_slice::save_clip,
            audio_slice::drag_icon,
            convert::probe_file,
            convert::convert_files,
            convert::convert_cancel,
            pacing::pacing_analyze,
            pacing::pacing_detect,
            pacing::pacing_export_timeline,
            pacing::pacing_export_media,
            transcribe::captions_engine,
            transcribe::set_whisper_model,
            transcribe::allow_media,
            transcribe::transcribe,
            transcribe::mc_head,
            transcribe::export_captions,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CutForge");
}
