//! Clippy – a tiny, fast clipboard history for Linux, macOS and Windows.

// Windows: a GUI program (no console window from the Start menu or a hotkey);
// CLI commands attach to the terminal they were started from.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod brand;
mod config;
mod daemon;
mod fileclip;
mod fonts;
mod hotkey;
mod install;
mod ipc;
mod paste;
mod sound;
mod store;
mod sys;
mod update;
mod ui;
mod watch;
mod wheel;

use ipc::Request;
use std::io::Write;
use std::time::Duration;

const HELP: &str = "\
Clippy – clipboard history at the speed of thought

USAGE
  clippy                  open the Clippy app window (stays open; Dock / taskbar icon)
  clippy open             same as `clippy`
  clippy show             open the quick picker, closes after a paste (bind this to a hotkey)
  clippy wheel            open the clip wheel at the cursor (default: hold Alt, tap `)
  clippy install          autostart at login, add icon, launcher and hotkey
  clippy uninstall        undo `install` (history is kept)
  clippy update           check for a new version and install it
  clippy version          print the version

  clippy list [-n N]      print history: <index> <tab> <one-line preview>
  clippy get N            print item N in full (1 = newest)
  clippy copy N           put item N on the clipboard
  clippy pin N | unpin N  keep an item forever / release it
  clippy delete N         remove an item
  clippy clear [--all]    clear history (--all also removes pinned)

  clippy daemon           run the background service in the foreground
  clippy status | stop | restart
  clippy logo DIR         export the logo as PNGs

Tip: clippy list | fzf | cut -f1 | xargs clippy get
";

pub static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn main() {
    START.get_or_init(std::time::Instant::now);
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("open");
    if !matches!(cmd, "show" | "pick" | "open" | "wheel" | "daemon") {
        sys::attach_console();
    }
    // Packaged installs (.deb, AppImage, macOS app) set themselves up on first launch.
    if matches!(cmd, "show" | "pick" | "open") || (cmd == "daemon" && !cfg!(target_os = "macos")) {
        install::first_run_setup();
    }
    let res: Result<(), Box<dyn std::error::Error>> = match cmd {
        "show" | "pick" => ui::run(false),
        "open" => ui::run(true),
        "wheel" => wheel::run(),
        "daemon" => daemon::run(),
        "install" => install::install(),
        "version" | "--version" | "-V" => {
            println!("Clippy {}", update::VERSION);
            Ok(())
        }
        "update" | "upgrade" => update_cli(),
        "uninstall" => install::uninstall(),
        "list" | "ls" => list(&args[1..]),
        "get" => with_index(&args, |e| {
            let r = ipc::request(&Request::Get { id: e.id })?;
            let full = r.entries.and_then(|v| v.into_iter().next()).ok_or("not found")?;
            match full.kind {
                store::Kind::Text | store::Kind::Files => print!("{}", full.text),
                store::Kind::Image => {
                    let f = config::images_dir().join(&full.image.ok_or("image missing")?.file);
                    println!("{}", f.display());
                }
            }
            Ok(())
        }),
        "copy" => with_index(&args, |e| ok(ipc::request(&Request::Copy { id: e.id, paste: false })?)),
        "pin" => with_index(&args, |e| ok(ipc::request(&Request::Pin { id: e.id, pinned: true })?)),
        "unpin" => with_index(&args, |e| ok(ipc::request(&Request::Pin { id: e.id, pinned: false })?)),
        "delete" | "rm" => with_index(&args, |e| ok(ipc::request(&Request::Delete { id: e.id })?)),
        "clear" => {
            ensure_daemon();
            let all = args.iter().any(|a| a == "--all");
            ipc::request(&Request::Clear { all }).map_err(Into::into).and_then(ok)
        }
        "status" => {
            match ipc::request(&Request::Ping) {
                Ok(r) => println!("Clippy daemon running ({})", r.info.unwrap_or_default()),
                Err(_) => println!("Clippy daemon not running"),
            }
            Ok(())
        }
        "stop" => {
            let _ = ipc::request(&Request::Quit);
            Ok(())
        }
        "restart" => {
            let _ = ipc::request(&Request::Quit);
            std::thread::sleep(Duration::from_millis(200));
            ensure_daemon();
            Ok(())
        }
        "logo" => {
            let dir = std::path::PathBuf::from(args.get(1).map(String::as_str).unwrap_or("."));
            brand::export_pngs(&dir, &[16, 32, 64, 128, 256, 512, 1024]).map(|files| {
                files.iter().for_each(|f| println!("{}", f.display()));
            }).map_err(Into::into)
        }
        "-h" | "--help" | "help" => {
            print!("{HELP}");
            Ok(())
        }
        other => Err(format!("unknown command '{other}'\n\n{HELP}").into()),
    };
    if let Err(e) = res {
        eprintln!("clippy: {e}");
        std::process::exit(1);
    }
}

fn ok(r: ipc::Response) -> Result<(), Box<dyn std::error::Error>> {
    if r.ok { Ok(()) } else { Err(r.error.unwrap_or_else(|| "failed".into()).into()) }
}

fn fetch(preview: Option<usize>) -> Result<Vec<store::Entry>, Box<dyn std::error::Error>> {
    ensure_daemon();
    let r = ipc::request(&Request::List { preview_bytes: preview })?;
    if !r.ok {
        return Err(r.error.unwrap_or_default().into());
    }
    Ok(r.entries.unwrap_or_default())
}

fn list(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let n = args
        .iter()
        .position(|a| a == "-n")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(usize::MAX);
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for (i, e) in fetch(Some(512))?.iter().take(n).enumerate() {
        let line = match e.kind {
            store::Kind::Text => e.text.split_whitespace().collect::<Vec<_>>().join(" "),
            store::Kind::Files => format!("[file] {}", e.text.lines().collect::<Vec<_>>().join("  ")),
            store::Kind::Image => {
                let (w, h) = e.image.as_ref().map(|i| (i.w, i.h)).unwrap_or_default();
                format!("[image {w}x{h}]")
            }
        };
        let pin = if e.pinned { "★ " } else { "" };
        if writeln!(out, "{}\t{pin}{}", i + 1, line.chars().take(200).collect::<String>()).is_err() {
            break; // e.g. piped into `head`
        }
    }
    Ok(())
}

/// Resolve the 1-based index argument (as printed by `clippy list`).
fn with_index(
    args: &[String],
    f: impl FnOnce(&store::Entry) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let n: usize = args
        .get(1)
        .and_then(|s| s.split('\t').next())
        .and_then(|s| s.trim().parse().ok())
        .filter(|&n| n >= 1)
        .ok_or("expected an item number (1 = newest)")?;
    let entries = fetch(Some(0))?;
    let e = entries.get(n - 1).ok_or_else(|| format!("no item {n}"))?;
    f(e)
}

/// Start the daemon in the background if it isn't running yet.
/// This program's path for launching itself later: the AppImage file rather
/// than its temporary mount, which disappears when this process exits.
pub fn self_exe() -> std::path::PathBuf {
    std::env::var_os("APPIMAGE")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        // resolved: `clippy` may be a link into Clippy.app (macOS install script)
        .or_else(|| std::env::current_exe().ok().map(|p| p.canonicalize().unwrap_or(p)))
        .unwrap_or_else(|| "clippy".into())
}

fn update_cli() -> Result<(), Box<dyn std::error::Error>> {
    println!("Clippy {} ({}) – checking github.com/{} …", update::VERSION, update::channel().describe(), update::repo());
    let r = match update::check(true) {
        Ok(r) => r,
        Err(e) => {
            println!("Couldn't check for updates right now ({e}). Try again later.");
            return Ok(());
        }
    };
    let Some(r) = r else {
        println!("You're on the latest version ({}).", update::VERSION);
        return Ok(());
    };
    println!("Clippy {} is available: {}", r.version, r.url);
    print!("Upgrade now? [Y/n] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if answer.trim().is_empty() || answer.trim().eq_ignore_ascii_case("y") {
        println!("{}", update::upgrade(&r)?);
    }
    Ok(())
}

pub fn ensure_daemon() {
    if ipc::daemon_running() {
        return;
    }
    let exe = self_exe();
    config::ensure_private_dir(&config::data_dir());
    let log = std::fs::OpenOptions::new().create(true).append(true).open(config::log_path());
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("daemon").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    match log {
        Ok(f) => cmd.stderr(f),
        Err(_) => cmd.stderr(std::process::Stdio::null()),
    };
    sys::detach(&mut cmd);
    if cmd.spawn().is_err() {
        return;
    }
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(25));
        if ipc::daemon_running() {
            return;
        }
    }
}
