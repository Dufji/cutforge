# Sidecar binaries

Release builds ship static `ffmpeg` and `ffprobe` next to the app. They are not
committed; `scripts/fetch-ffmpeg.sh <target-triple>` downloads them here with the
`-<target-triple>` suffix Tauri expects (e.g. `ffmpeg-aarch64-apple-darwin`).

Development builds don't need them: CutForge falls back to an `ffmpeg` on your PATH
(or in `/opt/homebrew/bin`, `/usr/local/bin`).

The downloaded builds are GPL-licensed FFmpeg programs, shipped as separate
executables. Sources: <https://ffmpeg.martin-riedl.de> (macOS) and
<https://github.com/BtbN/FFmpeg-Builds> (Windows, Linux).
