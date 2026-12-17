#!/usr/bin/env sh
# Install Clippy on Linux (x86_64 / arm64) or macOS (Intel / Apple Silicon).
#
#   curl -fsSL https://raw.githubusercontent.com/rohith-rajeev/clippy/main/install.sh | sh
#
# Linux: downloads the latest release binary into ~/.local/bin (override with
# CLIPPY_BIN_DIR). macOS: installs Clippy.app into /Applications (or
# ~/Applications) and links `clippy` in ~/.local/bin to it. Then registers
# autostart, launcher, icon and hotkeys.
# Run from a source checkout (./install.sh) it builds from source instead,
# unless CLIPPY_PREBUILT=1. Updates later: `clippy update` or the Clippy window.
set -eu

REPO="${CLIPPY_REPO:-rohith-rajeev/clippy}"
BIN_DIR="${CLIPPY_BIN_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
die() { printf 'clippy install: %s\n' "$*" >&2; exit 1; }

fetch() { # url dest
    if command -v curl >/dev/null 2>&1; then
        curl -fL --progress-bar -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --show-progress -O "$2" "$1"
    else
        die "curl or wget is required"
    fi
}

finish() { # path to the new binary
    mkdir -p "$BIN_DIR"
    install -m 755 "$1" "$BIN_DIR/clippy"
    say "Installed $("$BIN_DIR/clippy" version) to $BIN_DIR/clippy"
    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *) say "Note: add $BIN_DIR to your PATH to use the clippy command." ;;
    esac
    "$BIN_DIR/clippy" install
    # show the app once, so it doesn't look like nothing happened
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
        (nohup "$BIN_DIR/clippy" open >/dev/null 2>&1 &) || true
    fi
}

# ---- from a source checkout: build it
SRC_DIR=""
if [ -f "$0" ]; then SRC_DIR="$(cd "$(dirname "$0")" && pwd)"; fi
if [ -n "$SRC_DIR" ] && [ -f "$SRC_DIR/Cargo.toml" ] && [ -f "$SRC_DIR/src/main.rs" ] && [ "${CLIPPY_PREBUILT:-0}" != 1 ]; then
    command -v cargo >/dev/null 2>&1 || die "Rust is required to build from source: https://rustup.rs (or run with CLIPPY_PREBUILT=1)"
    (cd "$SRC_DIR" && cargo build --release)
    finish "$SRC_DIR/target/release/clippy"
    exit 0
fi

# ---- otherwise: the latest release for this machine
case "$(uname -s)" in
    Linux)
        case "$(uname -m)" in
            x86_64 | amd64) ASSET=clippy-linux-x86_64.tar.gz ;;
            aarch64 | arm64) ASSET=clippy-linux-aarch64.tar.gz ;;
            *) die "no prebuilt Clippy for $(uname -m); build from source: https://github.com/$REPO" ;;
        esac ;;
    Darwin) ASSET=Clippy-macos.dmg ;;
    *) die "Clippy runs on Linux and macOS" ;;
esac

TMP="$(mktemp -d)"
trap 'hdiutil detach -quiet "$TMP/mnt" 2>/dev/null; rm -rf "$TMP"' EXIT
say "Downloading Clippy ($ASSET) …"
fetch "https://github.com/$REPO/releases/latest/download/$ASSET" "$TMP/$ASSET" ||
    die "download failed – is https://github.com/$REPO/releases public?"
if [ "$ASSET" = Clippy-macos.dmg ]; then
    # a real app bundle: Launchpad, Spotlight and the Dock know it
    if [ -w /Applications ]; then APPS=/Applications; else APPS="$HOME/Applications"; mkdir -p "$APPS"; fi
    hdiutil attach -nobrowse -readonly -quiet -mountpoint "$TMP/mnt" "$TMP/$ASSET" || die "could not open the disk image"
    rm -rf "$APPS/Clippy.app"
    ditto "$TMP/mnt/Clippy.app" "$APPS/Clippy.app"
    hdiutil detach -quiet "$TMP/mnt" || true
    # no "unidentified developer" prompt: this install was started by you, from Terminal
    xattr -cr "$APPS/Clippy.app" 2>/dev/null || true
    APP_BIN="$APPS/Clippy.app/Contents/MacOS/clippy"
    mkdir -p "$BIN_DIR"
    rm -f "$BIN_DIR/clippy"
    ln -s "$APP_BIN" "$BIN_DIR/clippy"
    say "Installed $("$APP_BIN" version) to $APPS/Clippy.app (command: $BIN_DIR/clippy)"
    "$APP_BIN" install
    say ""
    open "$APPS/Clippy.app" >/dev/null 2>&1 || true
    say "Clippy is open. To keep it in the Dock: right-click its Dock icon → Options → Keep in Dock."
    say "Next time: Launchpad or Spotlight → Clippy."
    say "Auto-paste: allow Clippy in System Settings → Privacy & Security → Accessibility."
    exit 0
fi
tar -xzf "$TMP/$ASSET" -C "$TMP"
finish "$TMP/clippy"
