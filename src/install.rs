//! `clippy install` / `clippy uninstall`: autostart, launcher entry, icon and
//! (on GNOME) a desktop keyboard shortcut.

use std::path::PathBuf;
use std::process::Command;

use crate::brand;
use crate::config::{self, Config};

#[cfg(unix)]
fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn exe() -> String {
    crate::self_exe().display().to_string()
}

/// `exe()` quoted for a desktop entry's Exec= line when it has spaces.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn exec_path() -> String {
    let e = exe();
    if e.contains(' ') { format!("\"{e}\"") } else { e }
}

/// Set up autostart, launcher, icon and shortcuts the first time a packaged
/// Clippy (.deb, AppImage, macOS app) runs – or again after it moved
/// (an AppImage dragged elsewhere). Source builds use `clippy install`.
pub fn first_run_setup() {
    use crate::update::Channel;
    // (Windows: the installer and the portable .exe both set up on first run)
    if matches!(crate::update::channel(), Channel::Source) || (matches!(crate::update::channel(), Channel::Binary(_)) && !cfg!(windows)) {
        return;
    }
    let marker = config::data_dir().join("setup-done");
    if std::fs::read_to_string(&marker).is_ok_and(|s| s.trim() == exe()) {
        return;
    }
    Config::write_default_if_missing();
    let cfg = Config::load();
    brand::set_theme(&cfg.theme);
    if platform_install(&cfg).is_ok() {
        config::ensure_private_dir(&config::data_dir());
        let _ = std::fs::write(&marker, exe());
    }
}

pub fn install() -> Result<(), Box<dyn std::error::Error>> {
    Config::write_default_if_missing();
    let cfg = Config::load();
    brand::set_theme(&cfg.theme);
    println!("Installing {} …", brand::NAME);
    platform_install(&cfg)?;
    // a packaged first launch won't need to repeat this
    config::ensure_private_dir(&config::data_dir());
    let _ = std::fs::write(config::data_dir().join("setup-done"), exe());
    if !crate::ipc::daemon_running() {
        crate::ensure_daemon();
    }
    println!("\n✔ {} is running. Config: {}", brand::NAME, config::config_file().display());
    Ok(())
}

pub fn uninstall() -> Result<(), Box<dyn std::error::Error>> {
    let _ = crate::ipc::request(&crate::ipc::Request::Quit);
    platform_uninstall()?;
    println!("✔ {} removed (history kept in {}).", brand::NAME, config::data_dir().display());
    Ok(())
}

// ------------------------------------------------------------------ Linux

#[cfg(target_os = "linux")]
const GNOME_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
#[cfg(target_os = "linux")]
const GNOME_PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/clippy/";
#[cfg(target_os = "linux")]
const GNOME_WHEEL_PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/clippy-wheel/";

/// Which Clippy shortcut.
#[cfg_attr(target_os = "macos", allow(dead_code))]
#[derive(Clone, Copy, PartialEq)]
pub enum Shortcut {
    Picker,
    Wheel,
}

#[cfg(target_os = "linux")]
fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"))
}

/// The launcher icons, in the current theme's colours.
#[cfg(target_os = "linux")]
fn write_icons() -> std::io::Result<()> {
    let icon_root = data_home().join("icons/hicolor");
    for s in [32u32, 64, 128, 256, 512] {
        let dir = icon_root.join(format!("{s}x{s}/apps"));
        std::fs::create_dir_all(&dir)?;
        image::save_buffer(dir.join("clippy.png"), &brand::pal().logo_rgba(s), s, s, image::ColorType::Rgba8).map_err(std::io::Error::other)?;
    }
    let scalable = icon_root.join("scalable/apps");
    std::fs::create_dir_all(&scalable)?;
    std::fs::write(scalable.join("clippy.svg"), brand::pal().logo_svg())?;
    refresh_icon_cache(&icon_root);
    Ok(())
}

/// After a theme change: recolour the app icon where Clippy installed one –
/// the launcher icons on Linux, the Start menu shortcut on Windows. (macOS:
/// the Dock shows the window's icon while Clippy is open; Clippy.app's own
/// icon stays, as changing it would break the app's signature.)
pub fn apply_theme_icons() {
    #[cfg(target_os = "linux")]
    if data_home().join("icons/hicolor/128x128/apps/clippy.png").exists() {
        if let Err(e) = write_icons() {
            eprintln!("clippy: couldn't update the icon: {e}");
        }
    }
    #[cfg(windows)]
    if start_menu_link().exists() {
        set_link_icon();
    }
}

/// Point the Start menu shortcut at the theme's icon (a file per theme, so
/// Explorer's icon cache can't show a stale one).
#[cfg(windows)]
fn set_link_icon() {
    let dir = config::data_dir();
    config::ensure_private_dir(&dir);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.starts_with("icon-") && name.ends_with(".ico") {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    let t = brand::pal();
    let location = if t.id == brand::THEMES[0].id {
        format!("{},0", exe()) // the icon built into clippy.exe
    } else {
        let ico = dir.join(format!("icon-{}.ico", t.id));
        if std::fs::write(&ico, t.logo_ico()).is_err() {
            return;
        }
        format!("{},0", ico.display())
    };
    let q = |s: &str| s.replace('\'', "''");
    let ps = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.IconLocation='{}'; $s.Save()",
        q(&start_menu_link().display().to_string()),
        q(&location)
    );
    let _ = crate::sys::quiet(&mut Command::new("powershell")).args(["-NoProfile", "-NonInteractive", "-Command", &ps]).output();
}

/// Make GTK / GNOME Shell see newly added icons.
///
/// If the user's icon dir already contains an `icon-theme.cache` (left by
/// another app), GTK trusts it as long as it is not older than the theme
/// directory itself. Adding files to existing size subdirectories does not
/// change the top-level directory's mtime, so the stale cache "hides" our
/// icon. Rebuild the cache and bump the directory mtime.
#[cfg(target_os = "linux")]
fn refresh_icon_cache(icon_root: &std::path::Path) {
    let dir = icon_root.display().to_string();
    let rebuilt = ["gtk-update-icon-cache", "gtk4-update-icon-cache"].iter().any(|tool| {
        Command::new(tool)
            .args(["-f", "-t", "-q", &dir])
            .status()
            .is_ok_and(|s| s.success())
    });
    if !rebuilt {
        // No cache tool: remove a stale cache so GTK scans the directories.
        let _ = std::fs::remove_file(icon_root.join("icon-theme.cache"));
    }
    let _ = Command::new("touch").arg(&dir).status();
}

#[cfg(target_os = "linux")]
fn desktop_entry(exec_args: &str, extra: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={tag}\nExec={exe} {exec_args}\nIcon=clippy\n\
         Terminal=false\nCategories=Utility;\nStartupWMClass=clippy\n{extra}",
        name = brand::NAME,
        tag = brand::TAGLINE,
        exe = exec_path(),
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn is_gnome_like() -> bool {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    desktop.contains("gnome") || desktop.contains("unity") || desktop.contains("budgie")
}

/// Register (or update) a GNOME custom shortcut for `clippy show` / `clippy wheel`.
#[cfg(target_os = "linux")]
pub(crate) fn set_gnome_shortcut(which: Shortcut, spec: &str) -> bool {
    let (path, name, cmd) = match which {
        Shortcut::Picker => (GNOME_PATH, brand::NAME.to_string(), "show"),
        Shortcut::Wheel => (GNOME_WHEEL_PATH, format!("{} wheel", brand::NAME), "wheel"),
    };
    let mut list = gnome_bindings().unwrap_or_default();
    if !list.iter().any(|p| p == path) {
        list.push(path.into());
        set_gnome_bindings(&list);
    }
    let accel = gnome_accel(spec);
    if which == Shortcut::Wheel {
        free_gnome_accel(&accel);
    }
    let schema = format!("{GNOME_SCHEMA}.custom-keybinding:{path}");
    gsettings(&["set", &schema, "name", &name]).is_some()
        && gsettings(&["set", &schema, "command", &format!("{} {cmd}", exec_path())]).is_some()
        && gsettings(&["set", &schema, "binding", &accel]).is_some()
}

/// The wheel needs two GNOME window-manager bindings for itself:
/// - Alt+` (`Above_Tab`), which GNOME uses for "switch windows of an app";
///   the same action stays on Super+`.
/// - Alt+Esc, which GNOME uses for "cycle windows"; the wheel uses it as
///   "cancel without pasting" while Alt is held. Alt+Tab is untouched.
/// (Alt means whatever modifier the wheel shortcut uses.) Only those exact
/// bindings are removed, and each one is recorded so `clippy uninstall` can
/// put it back.
#[cfg(target_os = "linux")]
fn free_gnome_accel(accel: &str) {
    let mods = accel.rfind('>').map(|i| &accel[..=i]).unwrap_or("");
    let above_tab = accel.replace("grave", "Above_Tab");
    let wanted = [accel.to_string(), above_tab.clone(), format!("<Shift>{above_tab}"), format!("{mods}Escape")];
    let Some(keys) = gsettings(&["list-keys", WM_SCHEMA]) else { return };
    for key in keys.lines().map(str::trim).filter(|k| !k.is_empty()) {
        let Some(raw) = gsettings(&["get", WM_SCHEMA, key]) else { continue };
        let list = parse_strv(&raw);
        let (taken, kept): (Vec<String>, Vec<String>) = list.into_iter().partition(|b| wanted.contains(b));
        if taken.is_empty() {
            continue;
        }
        gsettings(&["set", WM_SCHEMA, key, &to_strv(&kept)]);
        let marker = freed_marker(key);
        let mut freed: Vec<String> = std::fs::read_to_string(&marker).unwrap_or_default().lines().map(String::from).collect();
        for t in &taken {
            if !freed.contains(t) {
                freed.push(t.clone());
            }
            println!("  • took {t} over from GNOME's {key}; `clippy uninstall` gives it back");
        }
        let _ = std::fs::write(&marker, freed.join("\n"));
    }
}

#[cfg(target_os = "linux")]
const WM_SCHEMA: &str = "org.gnome.desktop.wm.keybindings";

#[cfg(target_os = "linux")]
fn freed_marker(key: &str) -> PathBuf {
    config::data_dir().join(format!("gnome-freed-{key}"))
}

#[cfg(target_os = "linux")]
fn parse_strv(raw: &str) -> Vec<String> {
    let inner = raw.trim_start_matches("@as").trim().trim_start_matches('[').trim_end_matches(']');
    inner.split(',').map(|s| s.trim().trim_matches('\'').to_string()).filter(|s| !s.is_empty()).collect()
}

#[cfg(target_os = "linux")]
fn to_strv(list: &[String]) -> String {
    format!("[{}]", list.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", "))
}

/// `super+shift+v` → `<Super><Shift>v`, `ctrl+alt+f5` → `<Control><Alt>F5`
#[cfg(target_os = "linux")]
fn gnome_accel(spec: &str) -> String {
    let mut parts: Vec<&str> = spec.split('+').collect();
    let key = parts.pop().unwrap_or("v");
    let mut out = String::new();
    for m in parts {
        out.push_str(match m {
            "super" | "cmd" | "meta" => "<Super>",
            "shift" => "<Shift>",
            "ctrl" | "control" => "<Control>",
            "alt" | "option" => "<Alt>",
            _ => "",
        });
    }
    if key == "backquote" || key == "`" {
        out.push_str("grave");
    } else if key.len() > 1 && key.starts_with('f') && key[1..].chars().all(|c| c.is_ascii_digit()) {
        out.push_str(&key.to_uppercase());
    } else {
        out.push_str(key);
    }
    out
}

#[cfg(target_os = "linux")]
fn gsettings(args: &[&str]) -> Option<String> {
    let out = Command::new("gsettings").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(target_os = "linux")]
fn gnome_bindings() -> Option<Vec<String>> {
    let raw = gsettings(&["get", GNOME_SCHEMA, "custom-keybindings"])?;
    Some(parse_strv(&raw))
}

#[cfg(target_os = "linux")]
fn set_gnome_bindings(list: &[String]) {
    gsettings(&["set", GNOME_SCHEMA, "custom-keybindings", &to_strv(list)]);
}

#[cfg(target_os = "linux")]
fn platform_install(cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    // icons, in the theme's colours
    write_icons()?;
    println!("  • icon installed");

    // launcher (opens the picker) + autostart (daemon)
    let apps = data_home().join("applications");
    std::fs::create_dir_all(&apps)?;
    std::fs::write(apps.join("clippy.desktop"), desktop_entry("open", ""))?;
    let autostart = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("autostart");
    std::fs::create_dir_all(&autostart)?;
    std::fs::write(
        autostart.join("clippy-daemon.desktop"),
        desktop_entry("daemon", "NoDisplay=true\nX-GNOME-Autostart-enabled=true\n"),
    )?;
    println!("  • starts automatically at login");

    // hotkey
    if crate::daemon::builtin_hotkey_supported() {
        println!("  • hotkey {} (handled by the daemon)", cfg.hotkey);
    } else if is_gnome_like() {
        set_gnome_shortcut(Shortcut::Picker, &cfg.hotkey);
        println!("  • GNOME shortcut {} → clippy show", gnome_accel(&cfg.hotkey));
        set_gnome_shortcut(Shortcut::Wheel, &cfg.wheel_hotkey);
        println!("  • GNOME shortcut {} → clippy wheel", gnome_accel(&cfg.wheel_hotkey));
    } else {
        println!(
            "  • hotkey: Wayland does not let apps grab global keys. Bind `{} show` to {} in your\n    \
             desktop's keyboard settings (KDE: System Settings → Shortcuts; sway/Hyprland: bindsym/bind).",
            exe(),
            cfg.hotkey
        );
    }

    if std::env::var_os("WAYLAND_DISPLAY").is_some() && cfg.auto_paste {
        let ok = std::fs::OpenOptions::new().write(true).open("/dev/uinput").is_ok();
        if ok {
            println!("  • auto-paste via virtual keyboard: ready");
        } else {
            println!(
                "  • auto-paste needs /dev/uinput access. Run once:\n      \
                 echo 'KERNEL==\"uinput\", TAG+=\"uaccess\"' | sudo tee /etc/udev/rules.d/60-clippy-uinput.rules\n      \
                 sudo udevadm control --reload && sudo udevadm trigger /dev/uinput\n    \
                 (until then Clippy copies the item and you press Ctrl+V yourself)"
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn platform_uninstall() -> Result<(), Box<dyn std::error::Error>> {
    let cfg_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    let _ = std::fs::remove_file(cfg_home.join("autostart/clippy-daemon.desktop"));
    let _ = std::fs::remove_file(data_home().join("applications/clippy.desktop"));
    for s in [32u32, 64, 128, 256, 512] {
        let _ = std::fs::remove_file(data_home().join(format!("icons/hicolor/{s}x{s}/apps/clippy.png")));
    }
    let _ = std::fs::remove_file(data_home().join("icons/hicolor/scalable/apps/clippy.svg"));
    refresh_icon_cache(&data_home().join("icons/hicolor"));
    if let Some(mut list) = gnome_bindings() {
        for path in [GNOME_PATH, GNOME_WHEEL_PATH] {
            if list.iter().any(|p| p == path) {
                list.retain(|p| p != path);
                set_gnome_bindings(&list);
                let schema = format!("{GNOME_SCHEMA}.custom-keybinding:{path}");
                for k in ["name", "command", "binding"] {
                    gsettings(&["reset", &schema, k]);
                }
            }
        }
    }
    // give GNOME back any binding the wheel took over
    let freed: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(config::data_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().to_str()?.strip_prefix("gnome-freed-")?.to_string(), e.path())))
        .collect();
    for (key, path) in freed {
        if let Some(raw) = gsettings(&["get", WM_SCHEMA, &key]) {
            let mut list = parse_strv(&raw);
            for alias in std::fs::read_to_string(&path).unwrap_or_default().lines().filter(|l| !l.is_empty()) {
                if !list.iter().any(|b| b == alias) {
                    list.push(alias.to_string());
                }
            }
            gsettings(&["set", WM_SCHEMA, &key, &to_strv(&list)]);
        }
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

// ------------------------------------------------------------------ macOS

#[cfg(target_os = "macos")]
const LABEL: &str = "dev.clippy.daemon";

#[cfg(target_os = "macos")]
fn plist_path() -> PathBuf {
    home().join(format!("Library/LaunchAgents/{LABEL}.plist"))
}

#[cfg(target_os = "macos")]
fn platform_install(cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let _ = crate::ipc::request(&crate::ipc::Request::Quit);
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{exe}</string><string>daemon</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
        exe = exe(),
        log = config::log_path().display()
    );
    std::fs::create_dir_all(plist_path().parent().unwrap())?;
    std::fs::write(plist_path(), plist)?;
    let _ = Command::new("launchctl").args(["unload", &plist_path().display().to_string()]).output();
    Command::new("launchctl").args(["load", "-w", &plist_path().display().to_string()]).status()?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    println!("  • starts automatically at login (launchd)");
    println!("  • hotkey {}", crate::hotkey::display(&cfg.hotkey));
    println!("  • clip wheel {}", crate::hotkey::display(&cfg.wheel_hotkey));
    if cfg.auto_paste {
        println!(
            "  • auto-paste: allow Clippy in System Settings → Privacy & Security → Accessibility\n    \
             (binary: {})",
            exe()
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn platform_uninstall() -> Result<(), Box<dyn std::error::Error>> {
    let _ = Command::new("launchctl").args(["unload", "-w", &plist_path().display().to_string()]).output();
    let _ = std::fs::remove_file(plist_path());
    Ok(())
}

// ------------------------------------------------------------------ Windows

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
fn start_menu_link() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(r"Microsoft\Windows\Start Menu\Programs\Clippy.lnk")
}

#[cfg(windows)]
fn platform_install(cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let q = |s: &str| s.replace('\'', "''"); // PowerShell single-quoted string
    // start at login
    let run = format!("\"{}\" daemon", exe());
    let ok = crate::sys::quiet(&mut Command::new("reg"))
        .args(["add", RUN_KEY, "/v", brand::NAME, "/t", "REG_SZ", "/d", &run, "/f"])
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        println!("  • starts automatically at login");
    }
    // Start menu entry (opens the picker), with the icon built into clippy.exe
    let link = start_menu_link();
    let ps = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.Arguments='open'; \
         $s.Description='Clippy – clipboard history'; $s.IconLocation='{},0'; $s.Save()",
        q(&link.display().to_string()),
        q(&exe()),
        q(&exe())
    );
    let ok = crate::sys::quiet(&mut Command::new("powershell"))
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        if brand::pal().id != brand::THEMES[0].id {
            set_link_icon();
        }
        println!("  • Start menu: Clippy");
    }
    println!("  • hotkey {}", crate::hotkey::display(&cfg.hotkey));
    println!("  • clip wheel {}", crate::hotkey::display(&cfg.wheel_hotkey));
    // pick up a new hotkey / binary
    let _ = crate::ipc::request(&crate::ipc::Request::Quit);
    std::thread::sleep(std::time::Duration::from_millis(200));
    Ok(())
}

#[cfg(windows)]
fn platform_uninstall() -> Result<(), Box<dyn std::error::Error>> {
    let _ = crate::sys::quiet(&mut Command::new("reg")).args(["delete", RUN_KEY, "/v", brand::NAME, "/f"]).output();
    let _ = std::fs::remove_file(start_menu_link());
    let _ = std::fs::remove_file(config::data_dir().join("setup-done"));
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn gnome_accels() {
        assert_eq!(super::gnome_accel("super+shift+v"), "<Super><Shift>v");
        assert_eq!(super::gnome_accel("ctrl+alt+f5"), "<Control><Alt>F5");
        assert_eq!(super::gnome_accel("ctrl+alt+space"), "<Control><Alt>space");
        assert_eq!(super::gnome_accel("alt+backquote"), "<Alt>grave");
        assert_eq!(super::parse_strv("['<Super>Above_Tab', '<Alt>Above_Tab']"), vec!["<Super>Above_Tab", "<Alt>Above_Tab"]);
        assert!(super::parse_strv("@as []").is_empty());
    }
}
