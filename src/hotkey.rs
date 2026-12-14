//! Global shortcut: formatting and applying a new one at runtime (from the
//! settings panel in the Clippy window).

use crate::config::Config;

/// Modifier names in display order.
pub const MODIFIERS: [&str; 4] = ["super", "ctrl", "alt", "shift"];

/// `super+shift+v` → `Super+Shift+V` (macOS: `⌘⇧V`).
pub fn display(spec: &str) -> String {
    let parts: Vec<String> = spec
        .split('+')
        .map(|p| match p {
            "super" | "cmd" | "meta" if cfg!(target_os = "macos") => "⌘".into(),
            "shift" if cfg!(target_os = "macos") => "⇧".into(),
            "alt" | "option" if cfg!(target_os = "macos") => "⌥".into(),
            "ctrl" | "control" if cfg!(target_os = "macos") => "⌃".into(),
            "super" | "cmd" | "meta" if cfg!(windows) => "Win".into(),
            "super" | "cmd" | "meta" => "Super".into(),
            "ctrl" | "control" => "Ctrl".into(),
            "backquote" => "`".into(),
            p => {
                let mut c = p.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().chain(c).collect(),
                    None => String::new(),
                }
            }
        })
        .collect();
    if cfg!(target_os = "macos") { parts.concat() } else { parts.join("+") }
}

/// Build a spec from chosen modifiers + key name (lowercase).
pub fn build(mods: &[bool; 4], key: &str) -> String {
    let mut parts: Vec<&str> = MODIFIERS.iter().zip(mods).filter(|(_, on)| **on).map(|(m, _)| *m).collect();
    parts.push(key);
    parts.join("+")
}

/// Split a spec into modifier flags + key.
pub fn parse(spec: &str) -> ([bool; 4], String) {
    let mut mods = [false; 4];
    let mut key = String::from("v");
    for p in spec.split('+') {
        match p {
            "super" | "cmd" | "meta" => mods[0] = true,
            "ctrl" | "control" => mods[1] = true,
            "alt" | "option" => mods[2] = true,
            "shift" => mods[3] = true,
            k => key = k.to_string(),
        }
    }
    (mods, key)
}

/// Validate a shortcut before saving it.
pub fn validate(spec: &str) -> Result<(), String> {
    let (mods, key) = parse(spec);
    if !mods.iter().any(|m| *m) {
        return Err("Add at least one modifier (Super, Ctrl or Alt) so normal typing isn't hijacked.".into());
    }
    if mods == [false, false, false, true] {
        return Err("Shift alone isn't enough – add Super, Ctrl or Alt.".into());
    }
    spec.parse::<global_hotkey::hotkey::HotKey>().map_err(|e| format!("Unsupported key '{key}': {e}"))?;
    Ok(())
}

pub use crate::install::Shortcut;

/// Save the shortcut and make it live. Returns a human-readable status.
pub fn apply(which: Shortcut, spec: &str) -> Result<String, String> {
    validate(spec)?;
    let mut cfg = Config::load();
    let other = match which {
        Shortcut::Picker => &cfg.wheel_hotkey,
        Shortcut::Wheel => &cfg.hotkey,
    };
    if other == spec {
        return Err("That shortcut is already used by the other Clippy action.".into());
    }
    match which {
        Shortcut::Picker => cfg.hotkey = spec.to_string(),
        Shortcut::Wheel => cfg.wheel_hotkey = spec.to_string(),
    }
    cfg.save().map_err(|e| format!("Could not save config: {e}"))?;

    if crate::daemon::builtin_hotkey_supported() {
        // The daemon owns the key grab: restart it to re-register.
        let _ = crate::ipc::request(&crate::ipc::Request::Quit);
        std::thread::sleep(std::time::Duration::from_millis(150));
        crate::ensure_daemon();
        return Ok(format!("{} is now your Clippy shortcut.", display(spec)));
    }
    #[cfg(target_os = "linux")]
    if crate::install::is_gnome_like() {
        return if crate::install::set_gnome_shortcut(which, spec) {
            Ok(format!("{} is now your Clippy shortcut (registered with GNOME).", display(spec)))
        } else {
            Err("GNOME refused the shortcut (is gsettings available?).".into())
        };
    }
    Err(format!(
        "Saved. Your desktop doesn't let apps register global shortcuts – bind `clippy show` to {} in its keyboard settings.",
        display(spec)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let (mods, key) = parse("super+shift+v");
        assert_eq!(mods, [true, false, false, true]);
        assert_eq!(build(&mods, &key), "super+shift+v");
        assert_eq!(build(&[false, true, true, false], "f5"), "ctrl+alt+f5");
    }

    #[test]
    fn validation() {
        assert!(validate("super+shift+v").is_ok());
        assert!(validate("ctrl+alt+space").is_ok());
        assert!(validate("ctrl+alt+f5").is_ok());
        assert!(validate("v").is_err(), "no modifier");
        assert!(validate("shift+v").is_err(), "shift only");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn display_linux() {
        assert_eq!(display("super+shift+v"), "Super+Shift+V");
        assert_eq!(display("ctrl+alt+f5"), "Ctrl+Alt+F5");
        assert_eq!(display("alt+backquote"), "Alt+`");
    }
}
