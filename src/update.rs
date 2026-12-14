//! Version info, update checks and self-upgrade.
//!
//! Releases are looked up on GitHub (`releases/latest` of [`repo()`]) with the
//! system `curl` (or `wget`), so Clippy carries no HTTP/TLS stack of its own.
//! The answer is cached for a few hours; a check never blocks the UI.
//!
//! Upgrading follows how Clippy was installed: the AppImage replaces itself,
//! the .deb is installed through `pkexec apt-get`, the macOS app is swapped
//! from the new DMG, and a plain binary (install script) is replaced in place.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `owner/name` of the GitHub repository that publishes releases. Set at
/// build time with `CLIPPY_UPDATE_REPO` (e.g. a public releases-only repo).
pub fn repo() -> &'static str {
    option_env!("CLIPPY_UPDATE_REPO").filter(|s| !s.is_empty()).unwrap_or("rohith-rajeev/clippy")
}

/// How often the automatic check may hit the network.
const CHECK_EVERY_MS: u64 = 6 * 3600 * 1000;
/// "Later" hides the prompt for this long.
const SNOOZE_MS: u64 = 24 * 3600 * 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Release {
    /// e.g. "1.1.0" (no leading v)
    pub version: String,
    /// Release page.
    pub url: String,
    pub notes: String,
    /// (file name, download URL, "sha256:…" digest if GitHub gave one)
    pub assets: Vec<(String, String, String)>,
}

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    checked: u64,
    latest: Option<Release>,
    skipped: Option<String>,
    snooze_until: u64,
}

fn cache_path() -> PathBuf {
    config::data_dir().join("update.json")
}

fn load_cache() -> Cache {
    std::fs::read(cache_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_cache(c: &Cache) {
    config::ensure_private_dir(&config::data_dir());
    if let Ok(b) = serde_json::to_vec(c) {
        let _ = std::fs::write(cache_path(), b);
    }
}

/// Numeric compare of dotted versions ("1.10.0" > "1.9.2"); a leading `v` is ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim().trim_start_matches(['v', 'V']).split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect()
    };
    let (a, b) = (parse(candidate), parse(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

// ------------------------------------------------------------------ network

fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let ua = format!("Clippy/{VERSION}");
    let out = crate::sys::quiet(&mut Command::new("curl"))
        .args(["-fsSL", "--max-time", "20", "-H", "Accept: application/vnd.github+json", "-A", &ua, url])
        .output()
        .or_else(|_| Command::new("wget").args(["-qO-", "--timeout=20", "-U", &ua, url]).output())
        .map_err(|_| "neither curl nor wget is installed".to_string())?;
    if !out.status.success() {
        return Err(if out.stderr.windows(3).any(|w| w == b"404") { NOT_FOUND.into() } else { "could not reach GitHub".into() });
    }
    Ok(out.stdout)
}

const NOT_FOUND: &str = "not found";

fn download(url: &str, dest: &Path) -> Result<(), String> {
    let d = dest.display().to_string();
    let ok = crate::sys::quiet(&mut Command::new("curl"))
        .args(["-fL", "--max-time", "600", "-s", "-o", &d, url])
        .status()
        .or_else(|_| Command::new("wget").args(["-q", "-O", &d, url]).status())
        .map(|s| s.success())
        .unwrap_or(false);
    if ok { Ok(()) } else { Err("download failed".into()) }
}

/// Ask GitHub for the latest release (always hits the network). `None`:
/// nothing published yet – which simply means we are the latest.
pub fn fetch_latest() -> Result<Option<Release>, String> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
        #[serde(default)]
        digest: Option<String>,
    }
    #[derive(Deserialize)]
    struct Gh {
        tag_name: String,
        html_url: String,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        assets: Vec<Asset>,
    }
    let body = match http_get(&format!("https://api.github.com/repos/{}/releases/latest", repo())) {
        Err(e) if e == NOT_FOUND => return Ok(None),
        r => r?,
    };
    let gh: Gh = serde_json::from_slice(&body).map_err(|_| "unexpected answer from GitHub".to_string())?;
    Ok(Some(Release {
        version: gh.tag_name.trim_start_matches(['v', 'V']).to_string(),
        url: gh.html_url,
        notes: gh.body.unwrap_or_default(),
        assets: gh.assets.into_iter().map(|a| (a.name, a.browser_download_url, a.digest.unwrap_or_default())).collect(),
    }))
}

/// Check for a newer release. `force` skips the cache (the "Check now"
/// button, `clippy update`). Returns the release if it is newer than us.
/// A release only counts once the file this install upgrades from is
/// attached: right after publishing, the downloads are still being built.
fn ready(r: &Release) -> bool {
    is_newer(&r.version, VERSION)
        && match channel().asset_name() {
            Some(name) => r.assets.iter().any(|(n, _, _)| *n == name),
            None => true, // source builds: just say there is a new version
        }
}

pub fn check(force: bool) -> Result<Option<Release>, String> {
    let mut c = load_cache();
    let now = crate::store::now_ms();
    // tests: CLIPPY_UPDATE_OFFLINE=1 answers from the cache only
    let offline = std::env::var_os("CLIPPY_UPDATE_OFFLINE").is_some();
    if offline || (!force && now.saturating_sub(c.checked) < CHECK_EVERY_MS) {
        return Ok(c.latest.filter(ready));
    }
    let r = fetch_latest();
    c.checked = now; // also after a failure: don't retry on every open
    if let Ok(latest) = &r {
        c.latest = latest.clone();
    }
    save_cache(&c);
    r.map(|latest| latest.filter(ready))
}

/// The update to offer right now, if any (from the cache – no network):
/// newer than us, not skipped, not snoozed.
pub fn pending() -> Option<Release> {
    let c = load_cache();
    let r = c.latest?;
    (ready(&r) && c.skipped.as_deref() != Some(r.version.as_str()) && crate::store::now_ms() >= c.snooze_until)
        .then_some(r)
}

/// "Later": ask again tomorrow.
pub fn snooze() {
    let mut c = load_cache();
    c.snooze_until = crate::store::now_ms() + SNOOZE_MS;
    save_cache(&c);
}

/// "Skip this version".
pub fn skip(version: &str) {
    let mut c = load_cache();
    c.skipped = Some(version.to_string());
    save_cache(&c);
}

// ------------------------------------------------------------------ install kind

/// How this copy of Clippy was installed – decides how it upgrades.
#[derive(Debug, Clone, PartialEq)]
pub enum Channel {
    /// Linux AppImage at this path.
    AppImage(PathBuf),
    /// Debian package (/usr/bin/clippy).
    Deb,
    /// macOS app bundle at this path (…/Clippy.app).
    MacApp(PathBuf),
    /// Plain binary from the install script, at this path.
    Binary(PathBuf),
    /// Built from source (cargo target dir).
    Source,
}

pub fn channel() -> Channel {
    if let Some(p) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
        return Channel::AppImage(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).unwrap_or_default();
    if let Some(app) = exe.ancestors().find(|a| a.extension().is_some_and(|e| e == "app")) {
        return Channel::MacApp(app.to_path_buf());
    }
    if exe.starts_with("/usr/") {
        return Channel::Deb;
    }
    if exe.components().any(|c| c.as_os_str() == "target") {
        return Channel::Source;
    }
    Channel::Binary(exe)
}

impl Channel {
    pub fn describe(&self) -> &'static str {
        match self {
            Channel::AppImage(_) => "AppImage",
            Channel::Deb => "Debian package",
            Channel::MacApp(_) => "macOS app",
            Channel::Binary(_) if cfg!(windows) => "Windows",
            Channel::Binary(_) => "install script",
            Channel::Source => "source build",
        }
    }

    /// The release file this install upgrades from.
    fn asset_name(&self) -> Option<String> {
        let arch = std::env::consts::ARCH; // x86_64 | aarch64
        Some(match self {
            Channel::AppImage(_) => format!("Clippy-{arch}.AppImage"),
            Channel::Deb => format!("clippy_{}.deb", if arch == "aarch64" { "arm64" } else { "amd64" }),
            Channel::MacApp(_) => "Clippy-macos.dmg".into(),
            // a bare binary on macOS moves into a proper Clippy.app (Launchpad, Dock)
            Channel::Binary(_) if cfg!(target_os = "macos") => "Clippy-macos.dmg".into(),
            // Windows: the installer and the portable download are the same program
            Channel::Binary(_) if cfg!(windows) => format!("clippy-windows-{arch}.exe"),
            Channel::Binary(_) => format!("clippy-linux-{arch}.tar.gz"),
            Channel::Source => return None,
        })
    }
}

/// Download and install `r`, then restart the background service.
/// Returns a short message for the user.
pub fn upgrade(r: &Release) -> Result<String, String> {
    let ch = channel();
    let Some(name) = ch.asset_name() else {
        return Err("Clippy was built from source: pull the latest code and run ./install.sh".into());
    };
    let (_, url, digest) = r
        .assets
        .iter()
        .find(|(n, _, _)| *n == name)
        .ok_or_else(|| format!("this release has no {name}; get it from {}", r.url))?;
    let tmp = std::env::temp_dir().join(format!("clippy-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    config::ensure_private_dir(&tmp);
    let file = tmp.join(&name);
    download(url, &file)?;
    verify(&file, digest)?;

    let res = match &ch {
        Channel::AppImage(path) => replace_file(&file, path),
        Channel::Deb => {
            let f = file.display().to_string();
            match Command::new("pkexec").args(["apt-get", "install", "-y", "--allow-downgrades", &f]).status() {
                Ok(s) if s.success() => Ok(()),
                Ok(_) => Err("the package was not installed (password prompt cancelled?)".into()),
                Err(_) => Err(format!("install it with:  sudo apt install {f}")),
            }
        }
        Channel::MacApp(app) => replace_app(&file, app, &tmp),
        Channel::Binary(exe) if cfg!(target_os = "macos") => {
            let app = mac_app_home().join("Clippy.app");
            replace_app(&file, &app, &tmp).and_then(|()| adopt_app(exe, &app))
        }
        Channel::Binary(exe) if cfg!(windows) => replace_running_exe(&file, exe),
        Channel::Binary(exe) => {
            let ok = Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(&tmp).status().is_ok_and(|s| s.success());
            if ok { replace_file(&tmp.join("clippy"), exe) } else { Err("could not unpack the download".into()) }
        }
        Channel::Source => unreachable!(),
    };
    let _ = std::fs::remove_dir_all(&tmp);
    res?;
    if !(cfg!(target_os = "macos") && matches!(ch, Channel::Binary(_))) {
        restart_daemon(&ch); // (adopt_app already restarted it from the app)
    }
    Ok(format!("Updated to Clippy {} – reopen Clippy to use it.", r.version))
}

/// Check a download against GitHub's "sha256:…" digest, when there is one.
fn verify(file: &Path, digest: &str) -> Result<(), String> {
    let Some(want) = digest.strip_prefix("sha256:") else { return Ok(()) };
    if cfg!(windows) {
        // certutil ships with every Windows; its hash line may have spaces
        let out = crate::sys::quiet(&mut Command::new("certutil"))
            .arg("-hashfile")
            .arg(file)
            .arg("SHA256")
            .output()
            .map_err(|_| "cannot verify the download (no certutil)".to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
        let ok = text.lines().map(|l| l.replace(' ', "")).any(|l| l.trim() == want);
        return if ok { Ok(()) } else { Err("the download is corrupt (checksum mismatch)".into()) };
    }
    let out = Command::new("sha256sum")
        .arg(file)
        .output()
        .or_else(|_| Command::new("shasum").args(["-a", "256"]).arg(file).output())
        .map_err(|_| "cannot verify the download (no sha256sum)".to_string())?;
    let got = String::from_utf8_lossy(&out.stdout);
    if got.split_whitespace().next() == Some(want) {
        Ok(())
    } else {
        Err("the download is corrupt (checksum mismatch)".into())
    }
}

/// Atomically swap `new` in for the executable at `dest` (works while it runs).
fn replace_file(new: &Path, dest: &Path) -> Result<(), String> {
    let staged = dest.with_extension("new");
    std::fs::copy(new, &staged).map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    crate::sys::make_executable(&staged);
    std::fs::rename(&staged, dest).map_err(|e| format!("cannot replace {}: {e}", dest.display()))
}

/// Windows won't overwrite a running .exe, but it will rename one: move the
/// old program aside (removed at the next start) and put the new one in place.
#[cfg_attr(not(windows), allow(dead_code))]
fn replace_running_exe(new: &Path, exe: &Path) -> Result<(), String> {
    let old = exe.with_extension("old.exe");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("cannot replace {}: {e}", exe.display()))?;
    if let Err(e) = std::fs::copy(new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(format!("cannot write {}: {e}", exe.display()));
    }
    Ok(())
}

/// Remove what `replace_running_exe` left behind (once nothing runs it).
pub fn cleanup_old_exe() {
    if cfg!(windows) {
        let _ = std::fs::remove_file(crate::self_exe().with_extension("old.exe"));
    }
}

/// Mount the DMG, copy the new Clippy.app over the installed one.
fn replace_app(dmg: &Path, app: &Path, tmp: &Path) -> Result<(), String> {
    let mnt = tmp.join("mnt");
    let attach = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-quiet", "-mountpoint"])
        .arg(&mnt)
        .arg(dmg)
        .status()
        .is_ok_and(|s| s.success());
    if !attach {
        return Err("could not open the downloaded disk image".into());
    }
    let staged = app.with_extension("app-new");
    let _ = std::fs::remove_dir_all(&staged);
    let copied = Command::new("ditto").arg(mnt.join("Clippy.app")).arg(&staged).status().is_ok_and(|s| s.success());
    let _ = Command::new("hdiutil").args(["detach", "-quiet"]).arg(&mnt).status();
    if !copied {
        return Err(format!("cannot write next to {}", app.display()));
    }
    if !app.exists() {
        // first time as an app (moving from a bare binary)
        return std::fs::rename(&staged, app).map_err(|e| format!("cannot create {}: {e}", app.display()));
    }
    let old = app.with_extension("app-old");
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(app, &old).map_err(|e| format!("cannot replace {}: {e}", app.display()))?;
    if let Err(e) = std::fs::rename(&staged, app) {
        let _ = std::fs::rename(&old, app);
        return Err(format!("cannot replace {}: {e}", app.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Where a new Clippy.app goes: /Applications if we may write there
/// (admin users), else ~/Applications – both show up in Launchpad.
pub fn mac_app_home() -> PathBuf {
    let system = PathBuf::from("/Applications");
    let probe = system.join(format!(".clippy-probe-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        return system;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Applications");
    let _ = std::fs::create_dir_all(&home);
    home
}

/// The bare binary at `exe` becomes a link into `app`, and login start-up,
/// hotkeys and the daemon switch over to the app.
fn adopt_app(exe: &Path, app: &Path) -> Result<(), String> {
    let inner = app.join("Contents/MacOS/clippy");
    let _ = std::fs::remove_file(exe);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&inner, exe).map_err(|e| format!("cannot link {}: {e}", exe.display()))?;
    let _ = Command::new(&inner).arg("install").status();
    Ok(())
}

/// Stop the running daemon and start the new one.
fn restart_daemon(ch: &Channel) {
    let exe = match ch {
        Channel::AppImage(p) | Channel::Binary(p) => p.clone(),
        Channel::Deb => PathBuf::from("/usr/bin/clippy"),
        Channel::MacApp(app) => app.join("Contents/MacOS/clippy"),
        Channel::Source => return,
    };
    let _ = crate::sys::quiet(&mut Command::new(exe)).arg("restart").status();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(is_newer("2.0", "1.99.99"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("v1.0", "1.0.0"));
        assert!(!is_newer("0.9.0", "1.0.0"));
    }
}
