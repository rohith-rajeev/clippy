#!/usr/bin/env bash
# Build the universal macOS app, DMG and tarball from the two release builds:
#   cargo build --release --target x86_64-apple-darwin
#   cargo build --release --target aarch64-apple-darwin
#   packaging/build-macos.sh [outdir]
# Produces Clippy-macos.dmg (drag Clippy.app to Applications) and
# clippy-macos-universal.tar.gz (the bare binary, for the install script).
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-dist}"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"

lipo -create -output "$WORK/clippy" \
    target/x86_64-apple-darwin/release/clippy \
    target/aarch64-apple-darwin/release/clippy

APP="$WORK/dmg/Clippy.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$WORK/clippy" "$APP/Contents/MacOS/clippy"
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"

# icon: the logo is drawn by the binary itself
"$WORK/clippy" logo "$WORK/png" >/dev/null
ICONSET="$WORK/clippy.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
    cp "$WORK/png/clippy-$s.png" "$ICONSET/icon_${s}x${s}.png"
    cp "$WORK/png/clippy-$((s * 2)).png" "$ICONSET/icon_${s}x${s}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/clippy.icns"

# ad-hoc signature (required on Apple Silicon; not notarized)
codesign --force --deep --sign - "$APP"

ln -s /Applications "$WORK/dmg/Applications"
hdiutil create -quiet -volname "Clippy" -srcfolder "$WORK/dmg" -ov -format UDZO "$OUT/Clippy-macos.dmg"
tar -czf "$OUT/clippy-macos-universal.tar.gz" -C "$WORK" clippy
echo "built $OUT/Clippy-macos.dmg and $OUT/clippy-macos-universal.tar.gz"
