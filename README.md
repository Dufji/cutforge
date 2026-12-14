# CutForge

A small desktop toolbox for video editors and Minecraft / gaming creators, built with Rust
and Tauri v2. Everything runs on your computer.

- **Audio & SFX** — a categorized library of free sound effects and music you can trim and
  drag straight onto a Premiere Pro, DaVinci Resolve or After Effects timeline.
- **Captions** — word-by-word captions with per-speaker colors and Minecraft skin heads,
  exported as a transparent overlay or burned into the video.
- **Convert** — drop a file, pick a format, convert. Hardware encoding is picked for you.
- **Cut Pauses** — tighten dead air in podcasts and long recordings and get an editable
  timeline back instead of a destructive render.

## What's in v0.1.0

| Tab | Works today | Needs |
| :-- | :-- | :-- |
| **Audio & SFX** | Category tabs (`All`, `Minecraft / Gaming`, `SFX`, `Music`, `Transitions`, `UI & Clicks`, `Ambience`), mood tags, search, **No Credit Needed (CC0)** filter, waveform Start/End trimming, Listen, **Drag to Timeline** (native file drag), Save File (.wav), one-click credit line for CC-BY sounds. | Nothing. Ships with an 18-sound **Starter Pack** that CutForge synthesizes on first launch (CC0). |
| | Your own folders: indexed into SQLite, auto-categorized from folder and file names, rescanned on launch. | — |
| | Online search with **no account and no key**: [Wikimedia Commons](https://commons.wikimedia.org) (CC0, public domain and CC BY only — ShareAlike, NonCommercial and NoDerivatives are filtered out) and, in builds that include CutForge's shared key, [Freesound](https://freesound.org) (CC0 and CC BY only). | Nothing for users. |
| | Curated open index (`catalog/index.json`), fetched from this repo. | Entries — the index starts empty; see [catalog/README.md](catalog/README.md). |
| **Captions** | Local speech-to-text, word timings aligned to the actual speech, click-to-seek transcript, typo fixes, speaker assignment (shift-click a range), per-speaker colors, Minecraft heads from mc-heads.net, Pop / Slide Up / Plain motion with a Smoothness slider, ALL CAPS, live preview over your video. Export **transparent ProRes 4444 .mov** or **burned-in .mp4**. | [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (`brew install whisper-cpp` on macOS) and a ggml model such as `ggml-base.en.bin` from [Hugging Face](https://huggingface.co/ggerganov/whisper.cpp/tree/main). |
| **Convert** | **Video:** MP4 (H.264), MP4 fast copy (no quality loss), MP4 H.265, MOV (ProRes 422), transparent MOV (ProRes 4444), WebM, MKV, AVI, animated GIF. **Audio:** MP3, WAV, M4A, FLAC, OGG, OPUS, AIFF (also pulls the sound out of videos). **Images:** PNG, JPG, WebP, GIF, BMP, TIFF, ICO, from any of those plus HEIC/HEIF and AVIF (or a frame of a video). File size limits (10 / 25 / 50 / 100 MB) with automatic re-encoding if a hardware encoder overshoots. VideoToolbox / NVENC / Quick Sync / AMF are tested and picked automatically. | — |
| **Cut Pauses** | RMS analysis in Rust, Quietness Level / Shortest Pause to Cut / Keep Breath Space sliders, live before/after. Exports **.fcpxml** (DaVinci Resolve, Final Cut Pro) or **FCP7 .xml** (Premiere Pro), both pointing at your original file, or a trimmed .mp4 / .wav. | — |

Not built yet: automatic speaker detection (sherpa-onnx). For now every word starts as
Speaker 1 and you assign the other speakers yourself.

## Download

Get the latest version from **[Releases](https://github.com/Dufji/cutforge/releases/latest)**:

| System | File |
| :-- | :-- |
| Mac with Apple silicon (M1 and newer) | `CutForge_x.y.z_aarch64.dmg` |
| Mac with Intel | `CutForge_x.y.z_x64.dmg` |
| Windows | `CutForge_x.y.z_x64-setup.exe` (or the `.msi`) |
| Linux | `CutForge_x.y.z_amd64.AppImage`, or the `.deb` / `.rpm` |

Everything it needs, including ffmpeg, is inside. CutForge checks this repository for new
versions when it starts (and every few hours while open) and offers a one-click
**Update & Restart**. Updates are signed, so only builds from this repository are accepted.

CutForge isn't signed with a paid Apple or Microsoft certificate yet, so the first launch
needs one extra click:

- **macOS:** open the app once, then go to **System Settings → Privacy & Security** and
  click **Open Anyway**.
- **Windows:** if SmartScreen says "Windows protected your PC", click **More info → Run anyway**.

## Build from source

You need [Rust](https://rustup.rs), Node.js 20+, the
[Tauri prerequisites](https://tauri.app/start/prerequisites/) for your OS, and `ffmpeg` +
`ffprobe` on your PATH (development builds use the system ffmpeg).

```bash
npm install
npm run tauri dev
```

Tests:

```bash
cd src-tauri && cargo test
```

End-to-end checks against real media (convert every format, cut pauses, transcribe and
export captions, index a folder) are ignored by default:

```bash
cd src-tauri
CUTFORGE_TEST_MEDIA=/path/to/media CUTFORGE_TEST_FOLDER=/path/to/sounds \
  cargo test -- --ignored --nocapture
```

See the top of `src-tauri/src/media_tests.rs` for which files the media folder needs.

## Project layout

```text
cutforge/
├── .github/
│   ├── FUNDING.yml
│   └── workflows/            # ci.yml (tests), release.yml (signed builds + latest.json)
├── catalog/index.json        # curated CC0 / CC-BY sound index, loaded by the app
├── scripts/fetch-ffmpeg.sh   # downloads static ffmpeg sidecars for release builds
├── src/                      # React 19 + TypeScript + Tailwind v4 frontend
│   ├── components/           # Titlebar, TopNav, waveform trimmer, shared UI
│   ├── lib/                  # typed command wrappers, caption timing, native drag
│   └── views/                # AudioBrowserView, CaptionsView, ConvertView, PacingView
└── src-tauri/
    ├── binaries/             # ffmpeg / ffprobe sidecars (release builds only)
    ├── src/
    │   ├── commands/
    │   │   ├── audio_library.rs  # taxonomy, Freesound, open index, SQLite folder index
    │   │   ├── audio_slice.rs    # waveform peaks, region trim to WAV, drag icon
    │   │   ├── transcribe.rs     # whisper.cpp, word alignment, MC head cache
    │   │   ├── convert.rs        # format converter with hardware encoder pick
    │   │   └── pacing.rs         # RMS pause detection, FCPXML / xmeml writer
    │   ├── caption_render.rs     # draws caption frames and pipes them to ffmpeg
    │   ├── starter_pack.rs       # synthesizes the CC0 Starter Pack
    │   └── media.rs              # ffmpeg / ffprobe discovery and helpers
    ├── tauri.conf.json
    └── tauri.release.conf.json   # adds sidecars + updater artifacts in CI
```

## Releasing

From an up-to-date `main` with everything committed:

```bash
npm run release 0.1.1
```

That bumps the version everywhere, commits, tags `v0.1.1` and pushes. The **Release**
workflow then builds macOS (Apple silicon + Intel), Windows and Linux, signs the updates and
publishes the GitHub Release once every platform has built. Installed copies pick it up on
their next check. If a build fails, the release stays a draft and nobody is offered it.

Repository secrets the release build uses:

- `TAURI_SIGNING_PRIVATE_KEY` (required): the updater signing key. The public half is in
  `tauri.conf.json`. Keep a backup of the private key: without it, installed copies can't
  accept updates. Add `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if your key has one.
- `FREESOUND_API_KEY` (optional): a key from <https://freesound.org/apiv2/apply>, compiled
  into the app so users can search Freesound without an account. Freesound limits a key to
  about 2,000 searches a day across all users unless they raise it for you. Without this
  secret the app still searches Wikimedia Commons.

## Licenses

CutForge is MIT licensed. Release builds bundle unmodified, GPL-licensed static builds of
FFmpeg as separate programs ([macOS builds](https://ffmpeg.martin-riedl.de),
[Windows / Linux builds](https://github.com/BtbN/FFmpeg-Builds), source at
[ffmpeg.org](https://ffmpeg.org)). Sounds keep their own licenses: the Starter Pack is
CC0, Freesound and open-index sounds are CC0 or CC-BY as shown in the app. CutForge does
not include any Mojang / Minecraft game assets; player heads come from
[mc-heads.net](https://mc-heads.net).

## Support

If CutForge saves you time, you can leave a tip at <https://gatekept.to/dufji>.
