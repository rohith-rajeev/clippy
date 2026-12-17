#!/usr/bin/env bash
# Build dist/Clippy-<arch>.AppImage from an already built release binary.
#   packaging/build-appimage.sh [arch] [outdir]
set -euo pipefail
cd "$(dirname "$0")/.."
ARCH="${1:-$(uname -m)}"
OUT="${2:-dist}"
BIN="${CLIPPY_BIN:-target/release/clippy}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
APPDIR="$WORK/Clippy.AppDir"

mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
install -m 755 "$BIN" "$APPDIR/usr/bin/clippy"
cp assets/clippy-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/clippy.png"
cp assets/clippy-256.png "$APPDIR/clippy.png"
# launched without arguments the binary opens the picker
sed 's/^Exec=clippy open$/Exec=clippy/' packaging/linux/clippy.desktop > "$APPDIR/clippy.desktop"
cp "$APPDIR/clippy.desktop" "$APPDIR/usr/share/applications/clippy.desktop"
ln -s usr/bin/clippy "$APPDIR/AppRun"

TOOL="${APPIMAGETOOL:-}"
if [ -z "$TOOL" ]; then
    TOOL="$WORK/appimagetool"
    curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
    chmod +x "$TOOL"
fi
mkdir -p "$OUT"
ARCH="$ARCH" "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUT/Clippy-$ARCH.AppImage"
echo "built $OUT/Clippy-$ARCH.AppImage"
