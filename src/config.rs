//! Paths + a tiny `key = value` config file (no TOML dependency needed).

use std::path::PathBuf;

/// The clip wheel shows this many clips unless told otherwise, at least
/// `WHEEL_MIN` and at most `WHEEL_MAX` (the ring gets crowded past that).
pub const WHEEL_DEFAULT: usize = 10;
pub const WHEEL_MIN: usize = 3;
pub const WHEEL_MAX: usize = 20;

#[derive(Debug, Clone)]
pub struct Config {
    /// Global hotkey, e.g. `super+shift+v` / `cmd+shift+v`.
    pub hotkey: String,
    /// Clip wheel: hold the modifier, tap the key, scroll, release to paste.
    pub wheel_hotkey: String,
    /// History length (pinned items are never evicted).
    pub max_items: usize,
    /// How many of the latest clips the clip wheel shows (`WHEEL_MIN..=WHEEL_MAX`).
    pub wheel_items: usize,
    /// Simulate the paste keystroke after picking an item.
    pub auto_paste: bool,
    /// Keystroke used to paste: `shift+insert`, `ctrl+v`, `ctrl+shift+v`, `cmd+v`.
    pub paste_keys: String,
    /// Wait for focus to return to the previous window before pasting.
    pub paste_delay_ms: u64,
    /// Ignore text clips bigger than this.
    pub max_text_bytes: usize,
    /// Record images.
    pub images: bool,
    /// Skip clips marked as secrets by password managers.
    pub ignore_secrets: bool,
    /// Pinned window: stays open and on top; clicking an item copies it.
    pub always_on_top: bool,
    /// Soft tick sound as the clip wheel's selection changes.
    pub wheel_sound: bool,
    /// Separator for "paste all" (middle-click the wheel's logo), written
    /// with escapes: `\n` new line, `\t` tab, `\s` or a plain space, `\\`.
    pub bulk_delimiter: String,
    /// Look for new versions in the background (at most every few hours).
    pub check_updates: bool,
    /// Colour theme: violet, graphite, midnight, sage, ember, paper, mono, mono-light.
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: if cfg!(target_os = "macos") {
                "cmd+shift+v"
            } else if cfg!(windows) {
                "ctrl+alt+v" // Win+V/Win+Shift+V belong to Windows itself
            } else {
                "super+shift+v"
            }
            .into(),
            wheel_hotkey: "alt+backquote".into(),
            max_items: 300,
            wheel_items: WHEEL_DEFAULT,
            auto_paste: true,
            paste_keys: if cfg!(target_os = "macos") {
                "cmd+v"
            } else if cfg!(windows) {
                "ctrl+v"
            } else {
                "shift+insert"
            }
            .into(),
            paste_delay_ms: 120,
            max_text_bytes: 2 * 1024 * 1024,
            images: true,
            ignore_secrets: true,
            always_on_top: false,
            wheel_sound: true,
            check_updates: true,
            bulk_delimiter: "\\n".into(),
            theme: "violet".into(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        let Ok(text) = std::fs::read_to_string(config_file()) else { return cfg };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim().trim_matches('"'));
            let b = || matches!(v, "true" | "yes" | "on" | "1");
            match k {
                "hotkey" => cfg.hotkey = v.to_lowercase(),
                "wheel_hotkey" => cfg.wheel_hotkey = v.to_lowercase(),
                "max_items" => cfg.max_items = v.parse().unwrap_or(cfg.max_items).max(1),
                "wheel_items" => cfg.wheel_items = v.parse().unwrap_or(cfg.wheel_items).clamp(WHEEL_MIN, WHEEL_MAX),
                "auto_paste" => cfg.auto_paste = b(),
                "paste_keys" => cfg.paste_keys = v.to_lowercase(),
                "paste_delay_ms" => cfg.paste_delay_ms = v.parse().unwrap_or(cfg.paste_delay_ms),
                "max_text_bytes" => cfg.max_text_bytes = v.parse().unwrap_or(cfg.max_text_bytes),
                "images" => cfg.images = b(),
                "ignore_secrets" => cfg.ignore_secrets = b(),
                "always_on_top" => cfg.always_on_top = b(),
                "wheel_sound" => cfg.wheel_sound = b(),
                "check_updates" => cfg.check_updates = b(),
                "bulk_delimiter" => cfg.bulk_delimiter = v.to_string(),
                "theme" => cfg.theme = v.to_lowercase(),
                _ => eprintln!("clippy: unknown config key '{k}'"),
            }
        }
        cfg
    }

    /// Human name for the "paste all" separator, for hints and previews.
    pub fn bulk_separator_name(&self) -> String {
        match self.bulk_separator().as_str() {
            "\n" => "new line".into(),
            "\n\n" => "blank line".into(),
            "\t" => "tab".into(),
            " " => "space".into(),
            "," => "comma".into(),
            ", " => "comma + space".into(),
            "" => "nothing".into(),
            _ => format!("\u{201c}{}\u{201d}", self.bulk_delimiter),
        }
    }

    /// The "paste all" separator as actual text.
    pub fn bulk_separator(&self) -> String {
        unescape(&self.bulk_delimiter)
    }

    pub fn write_default_if_missing() {
        if !config_file().exists() {
            let _ = Self::default().save();
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let body = format!(
            "# Clippy configuration. The hotkey and pin can also be changed in the Clippy window (gear icon).\n\
             # Run `clippy restart` after editing other settings by hand.\n\
             hotkey = {}\n\
             # colours: violet, graphite, midnight, sage, ember, paper, mono, mono-light\n\
             theme = {}\n\
             # clip wheel: hold the modifier, tap the key, scroll, release to paste\n\
             wheel_hotkey = {}\n\
             wheel_sound = {}\n\
             # how many of your latest clips the wheel shows ({}-{})\n\
             wheel_items = {}\n\
             # \"paste all\" separator: \\n new line, \\t tab, or any text (quoted)\n\
             bulk_delimiter = \"{}\"\n\
             always_on_top = {}\n\
             max_items = {}\n\
             auto_paste = {}\n\
             # shift+insert works in terminals and GUI apps alike on Linux\n\
             paste_keys = {}\n\
             paste_delay_ms = {}\n\
             max_text_bytes = {}\n\
             images = {}\n\
             ignore_secrets = {}\n\
             check_updates = {}\n",
            self.hotkey, self.theme, self.wheel_hotkey, self.wheel_sound, WHEEL_MIN, WHEEL_MAX, self.wheel_items.clamp(WHEEL_MIN, WHEEL_MAX), self.bulk_delimiter, self.always_on_top, self.max_items, self.auto_paste, self.paste_keys,
            self.paste_delay_ms, self.max_text_bytes, self.images, self.ignore_secrets, self.check_updates
        );
        std::fs::create_dir_all(config_dir())?;
        let tmp = config_file().with_extension("tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(tmp, config_file())
    }
}

fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// A per-user Windows folder (%APPDATA% / %LOCALAPPDATA%).
#[cfg_attr(not(windows), allow(dead_code))]
fn win_dir(var: &str) -> PathBuf {
    std::env::var_os(var).filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join("AppData").join("Local"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => home().join(fallback),
    }
}

pub fn config_dir() -> PathBuf {
    if cfg!(windows) {
        win_dir("APPDATA").join("Clippy")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Clippy")
    } else {
        xdg("XDG_CONFIG_HOME", ".config").join("clippy")
    }
}

pub fn config_file() -> PathBuf {
    config_dir().join("config")
}

pub fn data_dir() -> PathBuf {
    if cfg!(windows) {
        win_dir("LOCALAPPDATA").join("Clippy")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Clippy")
    } else {
        xdg("XDG_DATA_HOME", ".local/share").join("clippy")
    }
}

/// Where bulky clip contents (images, texts over 4 KB) live: a private
/// folder in the system temp dir (`/tmp/clippy-<uid>`), so they are never kept
/// forever – the OS clears it on reboot and prunes old files. Falls back to
/// the session runtime dir if the temp folder is not safely ours.
pub fn files_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        // Screenshot sessions isolate bulky clips so they never touch the real history files.
        if let Some(p) = std::env::var_os("CLIPPY_FILES_DIR").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        // Windows: %TEMP% is already per-user and private.
        #[cfg(windows)]
        return std::env::temp_dir().join("Clippy");
        // SAFETY: getuid has no preconditions.
        #[cfg(unix)]
        {
            let uid = unsafe { libc::getuid() };
            let dir = std::env::temp_dir().join(format!("clippy-{uid}"));
            if owned_private_dir(&dir, uid) { dir } else { runtime_dir().join("clippy-files") }
        }
    })
    .clone()
}

/// True if `dir` is (or was just made) a real directory owned by `uid`,
#[cfg(unix)]
/// not a symlink or someone else's folder planted in /tmp.
fn owned_private_dir(dir: &std::path::Path, uid: u32) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if std::fs::symlink_metadata(dir).is_err() {
        let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    }
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && m.uid() == uid => {
            if m.mode() & 0o077 != 0 {
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
            true
        }
        _ => false,
    }
}

pub fn images_dir() -> PathBuf {
    files_dir().join("images")
}

pub fn texts_dir() -> PathBuf {
    files_dir().join("texts")
}

/// Where older versions kept images / long texts permanently.
pub fn legacy_files_dirs() -> [(PathBuf, PathBuf); 2] {
    [(data_dir().join("images"), images_dir()), (data_dir().join("texts"), texts_dir())]
}

#[cfg(windows)]
fn runtime_dir() -> PathBuf {
    let dir = data_dir().join("run");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(unix)]
fn runtime_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("XDG_RUNTIME_DIR").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    if cfg!(target_os = "macos") {
        if let Some(p) = std::env::var_os("TMPDIR") {
            return PathBuf::from(p);
        }
    }
    let uid = unsafe { libc::getuid() };
    let dir = PathBuf::from(format!("/tmp/clippy-{uid}"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn runtime_path(name: &str) -> PathBuf {
    runtime_dir().join(name)
}

pub fn socket_path() -> PathBuf {
    runtime_dir().join("clippy.sock")
}

pub fn popup_socket_path() -> PathBuf {
    runtime_dir().join("clippy-popup.sock")
}

pub fn app_socket_path() -> PathBuf {
    runtime_dir().join("clippy-app.sock")
}

pub fn log_path() -> PathBuf {
    data_dir().join("clippy.log")
}

/// Create a private (0700) directory.
pub fn ensure_private_dir(p: &std::path::Path) {
    crate::sys::private_dir(p);
}

/// `\n` → new line, `\t` → tab, `\r` → carriage return, `\s` → space,
/// `\\` → backslash; anything else is taken literally.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('s') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::unescape;

    #[test]
    fn wheel_size_defaults_to_ten_and_stays_in_range() {
        use super::{Config, WHEEL_DEFAULT, WHEEL_MAX, WHEEL_MIN};
        assert_eq!(Config::default().wheel_items, 10);
        assert!((WHEEL_MIN..=WHEEL_MAX).contains(&WHEEL_DEFAULT));
        assert_eq!(WHEEL_MAX, 20);
        // out-of-range values (a hand-edited config) are pulled back in
        assert_eq!(0usize.clamp(WHEEL_MIN, WHEEL_MAX), WHEEL_MIN);
        assert_eq!(99usize.clamp(WHEEL_MIN, WHEEL_MAX), 20);
    }

    #[test]
    fn delimiters() {
        assert_eq!(unescape("\\n"), "\n");
        assert_eq!(unescape("\\t"), "\t");
        assert_eq!(unescape(", "), ", ");
        assert_eq!(unescape("\\s|\\s"), " | ");
        assert_eq!(unescape("\\n---\\n"), "\n---\n");
        assert_eq!(unescape("a\\\\b"), "a\\b");
        assert_eq!(unescape("\\x"), "\\x");
    }
}
