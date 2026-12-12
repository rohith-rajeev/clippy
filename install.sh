#!/usr/bin/env sh
# Install Clippy on Linux (x86_64 / arm64) or macOS (Intel / Apple Silicon).
#
#   curl -fsSL https://raw.githubusercontent.com/rohith-rajeev/clippy/main/install.sh | sh
#
# Downloads the latest release binary into ~/.local/bin (override with
# CLIPPY_BIN_DIR) and registers autostart, launcher, icon and hotkeys.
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
    Darwin) ASSET=clippy-macos-universal.tar.gz ;;
    *) die "Clippy runs on Linux and macOS" ;;
esac

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
say "Downloading Clippy ($ASSET) …"
fetch "https://github.com/$REPO/releases/latest/download/$ASSET" "$TMP/$ASSET" ||
    die "download failed – is https://github.com/$REPO/releases public?"
tar -xzf "$TMP/$ASSET" -C "$TMP"
finish "$TMP/clippy"
