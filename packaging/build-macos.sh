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

# Signing. With a Developer ID certificate (MACOS_SIGN_IDENTITY) the app is
# signed with the hardened runtime, so it can be notarized and opens with a
# plain double-click. Without one it gets an ad-hoc signature (required on
# Apple Silicon), and macOS asks for an extra "Open Anyway" after a browser
# download (the one-line install script avoids that).
if [ -n "${MACOS_SIGN_IDENTITY:-}" ]; then
    codesign --force --deep --options runtime --timestamp --sign "$MACOS_SIGN_IDENTITY" "$APP"
    codesign --verify --deep --strict --verbose=2 "$APP"
else
    codesign --force --deep --sign - "$APP"
fi

ln -s /Applications "$WORK/dmg/Applications"
hdiutil create -quiet -volname "Clippy" -srcfolder "$WORK/dmg" -ov -format UDZO "$OUT/Clippy-macos.dmg"

# Notarize + staple (needs APPLE_ID, APPLE_TEAM_ID and APPLE_APP_PASSWORD, an
# app-specific password), so Gatekeeper accepts the download without prompts.
if [ -n "${MACOS_SIGN_IDENTITY:-}" ] && [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_PASSWORD:-}" ]; then
    codesign --force --timestamp --sign "$MACOS_SIGN_IDENTITY" "$OUT/Clippy-macos.dmg"
    xcrun notarytool submit "$OUT/Clippy-macos.dmg" --wait \
        --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_PASSWORD"
    xcrun stapler staple "$OUT/Clippy-macos.dmg"
    echo "notarized"
fi
tar -czf "$OUT/clippy-macos-universal.tar.gz" -C "$WORK" clippy
echo "built $OUT/Clippy-macos.dmg and $OUT/clippy-macos-universal.tar.gz"
