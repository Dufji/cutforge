#!/usr/bin/env bash
# Download static ffmpeg + ffprobe builds into src-tauri/binaries/ with the
# target-triple suffix Tauri expects for sidecars (see tauri.release.conf.json).
#
#   ./scripts/fetch-ffmpeg.sh                       # host target
#   ./scripts/fetch-ffmpeg.sh x86_64-pc-windows-msvc
set -euo pipefail

TRIPLE="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
DIR="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/binaries"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$DIR"

case "$TRIPLE" in
  aarch64-apple-darwin | x86_64-apple-darwin)
    ARCH=arm64
    [ "$TRIPLE" = "x86_64-apple-darwin" ] && ARCH=amd64
    for tool in ffmpeg ffprobe; do
      curl -fsSL -o "$TMP/$tool.zip" "https://ffmpeg.martin-riedl.de/redirect/latest/macos/$ARCH/snapshot/$tool.zip"
      mkdir -p "$TMP/$tool"
      unzip -o -q "$TMP/$tool.zip" -d "$TMP/$tool"
      bin="$(find "$TMP/$tool" -type f -name "$tool" | head -n 1)"
      cp "$bin" "$DIR/$tool-$TRIPLE"
      chmod 755 "$DIR/$tool-$TRIPLE"
    done
    ;;
  x86_64-pc-windows-msvc)
    curl -fsSL -o "$TMP/ff.zip" "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip"
    unzip -q "$TMP/ff.zip" -d "$TMP"
    cp "$TMP"/ffmpeg-*/bin/ffmpeg.exe "$DIR/ffmpeg-$TRIPLE.exe"
    cp "$TMP"/ffmpeg-*/bin/ffprobe.exe "$DIR/ffprobe-$TRIPLE.exe"
    ;;
  x86_64-unknown-linux-gnu)
    curl -fsSL -o "$TMP/ff.tar.xz" "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz"
    tar -xJf "$TMP/ff.tar.xz" -C "$TMP"
    for tool in ffmpeg ffprobe; do
      cp "$TMP"/ffmpeg-*/bin/$tool "$DIR/$tool-$TRIPLE"
      chmod 755 "$DIR/$tool-$TRIPLE"
    done
    ;;
  *)
    echo "No static ffmpeg source configured for $TRIPLE" >&2
    exit 1
    ;;
esac

ls -la "$DIR"
