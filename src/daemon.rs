//! The background service: watches the clipboard, keeps history, serves the
//! picker/CLI over a local socket and (where possible) owns the global hotkey.

use std::io::{BufRead, BufReader, Read, Write};
use crate::sys::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::config::{self, Config};
use crate::ipc::{Request, Response};
use crate::paste::Paster;
use crate::store::{self, Entry, Kind, Store};
use crate::watch;

struct State {
    cfg: Config,
    store: Mutex<Store>,
    paster: Mutex<Paster>,
    /// What we put on the clipboard ourselves that must not become a clip
    /// (the joined "paste all" text, or its group of files as their paths).
    ignore_text: Mutex<Vec<String>>,
    /// Serves file clips on the clipboard (Linux).
    #[cfg(target_os = "linux")]
    files: Option<crate::fileclip::Server>,
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    if crate::ipc::daemon_running() {
        println!("Clippy daemon is already running.");
        return Ok(());
    }
    // Single instance, even if two daemons start at the same moment.
    config::ensure_private_dir(&config::data_dir());
    let Some(lock) = crate::sys::try_lock(&config::data_dir().join("daemon.lock")) else {
        println!("Clippy daemon is already running.");
        return Ok(());
    };
    std::mem::forget(lock);
    #[cfg(windows)]
    prune_temp_files();
    crate::update::cleanup_old_exe();
    Config::write_default_if_missing();
    let cfg = Config::load();
    let sock = config::socket_path();
    let listener = crate::sys::bind_private(&sock)?;

    // Keep one clipboard handle alive for the daemon's lifetime: on X11 this
    // keeps arboard's selection-serving thread (and our ownership) alive.
    #[cfg(target_os = "linux")]
    std::mem::forget(arboard::Clipboard::new()?);

    let paster = Paster::new();
    eprintln!("clippy: daemon started (pid {}), auto-paste: {}", std::process::id(), paster.describe());
    #[cfg(target_os = "macos")]
    if cfg.auto_paste {
        Paster::request_permission();
    }

    let state = Arc::new(State { store: Mutex::new(Store::load(cfg.max_items)), paster: Mutex::new(paster),
        ignore_text: Mutex::new(Vec::new()),
        #[cfg(target_os = "linux")]
        files: crate::fileclip::Server::start(),
        cfg,
    });

    // Tests and screenshot sessions set CLIPPY_NO_WATCH on their own daemon so
    // it never reads or claims the real clipboard. Only that process's own
    // environment counts: nothing global may switch off a user's Clippy.
    let watch_clipboard = std::env::var_os("CLIPPY_NO_WATCH").is_none();
    if !watch_clipboard {
        eprintln!("clippy: CLIPPY_NO_WATCH is set – not watching the clipboard");
    }

    // After a restart/login the clipboard may be empty: offer the last clip again.
    #[cfg(target_os = "linux")]
    if watch_clipboard {
        let empty = arboard::Clipboard::new().map(|mut c| c.get_text().is_err() && c.get_image().is_err()).unwrap_or(false);
        let first = state.store.lock().unwrap().entries.first().map(|e| e.id);
        if let (true, Some(id)) = (empty, first) {
            let _ = set_clipboard(&state, id);
        }
    }

    // Clipboard watcher.
    if watch_clipboard {
        let state = state.clone();
        std::thread::Builder::new().name("watch".into()).spawn(move || {
            let res = watch::watch(|ev| on_clipboard_event(&state, ev));
            if let Err(e) = res {
                eprintln!("clippy: clipboard watcher stopped: {e}");
                std::process::exit(1);
            }
        })?;
    }

    // IPC server.
    {
        let state = state.clone();
        std::thread::Builder::new().name("ipc".into()).spawn(move || {
            for conn in listener.incoming().flatten() {
                let state = state.clone();
                std::thread::spawn(move || handle_conn(&state, conn));
            }
        })?;
    }

    run_hotkey_loop(&state.cfg);
    Ok(())
}

fn on_clipboard_event(state: &State, ev: watch::Event) {
    let cfg = &state.cfg;
    match ev {
        watch::Event::Changed(offer) => {
            if offer.secret && cfg.ignore_secrets {
                return;
            }
            let Ok(mut cb) = arboard::Clipboard::new() else { return };
            if offer.has_files {
                // Copied files: remember where they are, not their contents.
                // (Links some apps also offer as uri-lists aren't local files.)
                if let Ok(paths) = cb.get().file_list() {
                    if !paths.is_empty() && paths.iter().all(|p| p.is_absolute() && p.exists()) {
                        if state.ignore_text.lock().unwrap().contains(&files_key(&paths)) {
                            return; // our own "paste all" files
                        }
                        let mut s = state.store.lock().unwrap();
                        if s.add_files(&paths) {
                            s.save();
                        }
                        return;
                    }
                }
            }
            let try_text = offer.has_text || !offer.has_image;
            if try_text {
                if let Ok(text) = cb.get_text() {
                    if state.ignore_text.lock().unwrap().contains(&text) {
                        return; // our own "paste all" text
                    }
                    // A file copy whose list we couldn't read (owner gone
                    // mid-read): its text is the paths – still a file clip.
                    if offer.has_files {
                        let paths = crate::fileclip::paths_of(&text);
                        if !paths.is_empty() && paths.iter().all(|p| p.is_absolute() && p.exists()) {
                            if state.ignore_text.lock().unwrap().contains(&files_key(&paths)) {
                                return;
                            }
                            let mut s = state.store.lock().unwrap();
                            if s.add_files(&paths) {
                                s.save();
                            }
                            return;
                        }
                    }
                    if text.len() <= cfg.max_text_bytes {
                        let mut s = state.store.lock().unwrap();
                        if s.add_text(text) {
                            s.save();
                        }
                    }
                    return;
                }
            }
            if offer.has_image && cfg.images {
                if let Ok(img) = cb.get_image() {
                    let mut s = state.store.lock().unwrap();
                    if s.add_image(img.width as u32, img.height as u32, &img.bytes) {
                        s.save();
                    }
                }
            }
        }
        watch::Event::Lost => {
            // The owning app quit: keep its last clip available.
            let first = state.store.lock().unwrap().entries.first().map(|e| e.id);
            if let Some(id) = first {
                let _ = set_clipboard(state, id);
            }
        }
    }
}

/// One step of "paste all": a run of text clips joined by the separator, or
/// a run of file clips attached together. Pasted in the order copied.
enum Run {
    Text(String),
    Files(Vec<std::path::PathBuf>),
}

fn files_key(paths: &[std::path::PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
}

/// Group the clips (oldest first) into runs; images and vanished files are skipped.
fn bulk_runs(state: &State, ids: &[u64], sep: &str) -> Vec<Run> {
    let s = state.store.lock().unwrap();
    let mut runs: Vec<Run> = Vec::new();
    for e in ids.iter().filter_map(|id| s.get(*id)) {
        match e.kind {
            Kind::Image => {}
            Kind::Files => {
                let paths: Vec<_> = crate::fileclip::paths_of(&e.text).into_iter().filter(|p| p.exists()).collect();
                if paths.is_empty() {
                    continue;
                }
                match runs.last_mut() {
                    Some(Run::Files(all)) => all.extend(paths.into_iter().filter(|p| !all.contains(p)).collect::<Vec<_>>()),
                    _ => runs.push(Run::Files(paths)),
                }
            }
            Kind::Text => {
                let Some(text) = store::full_text(e) else { continue };
                match runs.last_mut() {
                    Some(Run::Text(all)) => {
                        all.push_str(sep);
                        all.push_str(&text);
                    }
                    _ => runs.push(Run::Text(text)),
                }
            }
        }
    }
    runs
}

/// Put one run on the clipboard (without it becoming a clip of its own).
fn put_run(state: &State, run: &Run) -> Result<(), String> {
    {
        let mut ig = state.ignore_text.lock().unwrap();
        ig.push(match run {
            Run::Text(t) => t.clone(),
            Run::Files(p) => files_key(p),
        });
        let n = ig.len();
        if n > 8 {
            ig.drain(..n - 8);
        }
    }
    match run {
        Run::Text(t) if std::env::var_os("CLIPPY_DRY_PASTE").is_some() => {
            eprintln!("clippy: [dry run] clipboard ← text {:?}", t);
            set_text_clipboard(t)
        }
        Run::Files(p) if std::env::var_os("CLIPPY_DRY_PASTE").is_some() && cfg!(target_os = "linux") => {
            eprintln!("clippy: [dry run] clipboard ← files {:?}", p);
            #[cfg(target_os = "linux")]
            return state.files.as_ref().ok_or("file clipboard unavailable")?.set(p.clone());
            #[allow(unreachable_code)]
            Ok(())
        }
        Run::Text(t) => set_text_clipboard(t),
        #[cfg(target_os = "linux")]
        Run::Files(p) => state.files.as_ref().ok_or("file clipboard unavailable")?.set(p.clone()),
        #[cfg(not(target_os = "linux"))]
        Run::Files(p) => arboard::Clipboard::new().and_then(|mut c| c.set().file_list(p)).map_err(|e| e.to_string()),
    }
}

/// Keys that paste a run: files want Ctrl+V on Linux.
fn run_keys(state: &State, run: &Run) -> String {
    match run {
        Run::Files(_) if cfg!(target_os = "linux") => "ctrl+v".into(),
        _ => state.cfg.paste_keys.clone(),
    }
}

fn set_text_clipboard(text: &str) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text.to_string()).map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    {
        use arboard::{LinuxClipboardKind, SetExtLinux};
        let _ = cb.set().clipboard(LinuxClipboardKind::Primary).text(text.to_string());
    }
    Ok(())
}

fn set_clipboard(state: &State, id: u64) -> Result<(), String> {
    let entry = state.store.lock().unwrap().get(id).cloned().ok_or("no such entry")?;
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    match entry.kind {
        Kind::Text => {
            let text = store::full_text(&entry).ok_or("this clip's contents were cleared from the temp folder")?;
            cb.set_text(text.clone()).map_err(|e| e.to_string())?;
            // Mirror into PRIMARY so Shift+Insert / middle-click paste it too.
            #[cfg(target_os = "linux")]
            {
                use arboard::{LinuxClipboardKind, SetExtLinux};
                let _ = cb.set().clipboard(LinuxClipboardKind::Primary).text(text);
            }
        }
        Kind::Files => {
            let paths = crate::fileclip::paths_of(&entry.text);
            if paths.iter().all(|p| !p.exists()) {
                return Err("the file was moved or deleted".into());
            }
            #[cfg(target_os = "linux")]
            state.files.as_ref().ok_or("file clipboard unavailable")?.set(paths)?;
            #[cfg(not(target_os = "linux"))]
            cb.set().file_list(&paths).map_err(|e| e.to_string())?;
        }
        Kind::Image => {
            let info = entry.image.as_ref().ok_or("image missing")?;
            let (w, h, rgba) = store::load_image(info).ok_or("image file missing")?;
            cb.set_image(arboard::ImageData { width: w as usize, height: h as usize, bytes: rgba.into() })
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn handle_conn(state: &State, stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let req: Request = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => return reply(&stream, Response::err(format!("bad request: {e}"))),
    };

    let mut paste_after = false;
    // Files paste with Ctrl+V (what chat apps and file managers listen to);
    // text keeps the configured keys (Shift+Insert also works in terminals).
    let mut paste_keys = state.cfg.paste_keys.clone();
    // "paste all" mixing text and files: the later runs, pasted one by one.
    let mut sequence: Vec<Run> = Vec::new();
    let resp = match req {
        Request::Ping => Response { info: Some(format!("pid {}", std::process::id())), ..Response::ok() },
        Request::Rev => Response { info: Some(state.store.lock().unwrap().rev.to_string()), ..Response::ok() },
        Request::List { preview_bytes } => {
            let max = preview_bytes.unwrap_or(usize::MAX);
            // copy only the preview bytes, never more
            let entries = state
                .store
                .lock()
                .unwrap()
                .entries
                .iter()
                .map(|e| Entry { text: store::prefix(&e.text, max).to_string(), image: e.image.clone(), blob: None, ..*e })
                .collect();
            Response { entries: Some(entries), ..Response::ok() }
        }
        Request::Get { id } => match state.store.lock().unwrap().get(id) {
            Some(e) => match store::full_text(e) {
                Some(text) => Response { entries: Some(vec![Entry { text, image: e.image.clone(), blob: None, ..*e }]), ..Response::ok() },
                None => Response::err("this clip's contents were cleared from the temp folder"),
            },
            None => Response::err("no such entry"),
        },
        Request::Copy { id, paste } => match set_clipboard(state, id) {
            Ok(()) => {
                if cfg!(target_os = "linux") && state.store.lock().unwrap().get(id).is_some_and(|e| e.kind == Kind::Files) {
                    paste_keys = "ctrl+v".into();
                }
                let mut s = state.store.lock().unwrap();
                s.touch(id);
                s.save();
                paste_after = paste && state.cfg.auto_paste;
                Response::ok()
            }
            Err(e) => Response::err(e),
        },
        Request::Pin { id, pinned } => {
            let mut s = state.store.lock().unwrap();
            if s.set_pinned(id, pinned) {
                s.save();
                Response::ok()
            } else {
                Response::err("no such entry")
            }
        }
        Request::BulkPaste { ids, paste } => {
            // Fresh config: the separator may have just been changed in Settings.
            let sep = Config::load().bulk_separator();
            let mut runs = bulk_runs(state, &ids, &sep);
            let pasting = paste && state.cfg.auto_paste;
            if !pasting && runs.len() > 1 {
                // Clipboard only (no auto-paste): one clipboard can't hold text
                // and files together, so offer everything as text, paths included.
                let all = runs
                    .iter()
                    .map(|r| match r {
                        Run::Text(t) => t.clone(),
                        Run::Files(p) => p.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(&sep),
                    })
                    .collect::<Vec<_>>()
                    .join(&sep);
                runs = vec![Run::Text(all)];
            }
            match runs.first() {
                None => Response::err("nothing to paste"),
                Some(first) => match put_run(state, first) {
                    Ok(()) => {
                        paste_after = pasting;
                        paste_keys = run_keys(state, first);
                        sequence = runs;
                        Response::ok()
                    }
                    Err(e) => Response::err(e),
                },
            }
        }
        Request::Delete { id } => {
            let mut s = state.store.lock().unwrap();
            if s.remove(id) {
                s.save();
                Response::ok()
            } else {
                Response::err("no such entry")
            }
        }
        Request::Clear { all } => {
            let mut s = state.store.lock().unwrap();
            s.clear(all);
            s.save();
            Response::ok()
        }
        Request::Quit => {
            reply(&stream, Response::ok());
            let _ = std::fs::remove_file(config::socket_path());
            std::process::exit(0);
        }
    };
    reply(&stream, resp);

    if paste_after {
        // Wait for the picker to exit (connection closes) so focus is back on
        // the target window, then send the paste keystroke.
        let mut sink = [0u8; 64];
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let mut s = &stream;
        while matches!(s.read(&mut sink), Ok(n) if n > 0) {}
        std::thread::sleep(Duration::from_millis(state.cfg.paste_delay_ms));
        state.paster.lock().unwrap().paste(&paste_keys);
        // then each further run: swap the clipboard, give the app time to
        // read the previous paste, paste again
        for run in sequence.iter().skip(1) {
            std::thread::sleep(Duration::from_millis(150));
            if put_run(state, run).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(60));
            state.paster.lock().unwrap().paste(&run_keys(state, run));
        }
    }
}

fn reply(mut stream: &UnixStream, resp: Response) {
    if let Ok(mut b) = serde_json::to_vec(&resp) {
        b.push(b'\n');
        let _ = stream.write_all(&b);
    }
}

fn spawn_picker(cmd: &'static str) {
    // Windows: we just got the hotkey, so we may hand the right to come to
    // the front on to the window we start.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX); // ASFW_ANY
    }
    if let Ok(mut child) = std::process::Command::new(crate::self_exe()).arg(cmd).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// Windows has no tmpfiles cleaner: drop bulky clip files (images, long
/// texts) older than 10 days, as Linux does for /tmp.
#[cfg(windows)]
fn prune_temp_files() {
    let max_age = Duration::from_secs(10 * 24 * 3600);
    for dir in [config::images_dir(), config::texts_dir()] {
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > max_age);
            if old {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

/// Whether the daemon should grab the hotkey itself. On GNOME (and on any
/// Wayland session) apps cannot grab global keys; `clippy install` registers
/// a desktop shortcut that runs `clippy show` instead.
pub fn builtin_hotkey_supported() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    session == "x11" && !desktop.contains("gnome")
}

fn register_hotkey(spec: &str, wheel: &str) -> Option<global_hotkey::GlobalHotKeyManager> {
    use global_hotkey::{hotkey::HotKey, GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    let manager = GlobalHotKeyManager::new().ok()?;
    let register = |spec: &str| -> Option<u32> {
        let hk: HotKey = spec.parse().map_err(|e| eprintln!("clippy: invalid hotkey '{spec}': {e}")).ok()?;
        match manager.register(hk) {
            Ok(()) => {
                eprintln!("clippy: hotkey {spec} registered");
                Some(hk.id())
            }
            Err(e) => {
                eprintln!("clippy: could not register hotkey '{spec}': {e}");
                None
            }
        }
    };
    let picker_id = register(spec);
    let wheel_id = register(wheel);
    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        if ev.state() == HotKeyState::Pressed {
            if Some(ev.id()) == wheel_id {
                spawn_picker("wheel");
            } else if Some(ev.id()) == picker_id {
                spawn_picker("show");
            }
        }
    }));
    Some(manager)
}

#[cfg(target_os = "linux")]
fn run_hotkey_loop(cfg: &Config) {
    let _manager = if builtin_hotkey_supported() { register_hotkey(&cfg.hotkey, &cfg.wheel_hotkey) } else { None };
    loop {
        std::thread::park();
    }
}

#[cfg(windows)]
fn run_hotkey_loop(cfg: &Config) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG};
    // Hotkeys arrive as window messages on the thread that registered them.
    let _manager = register_hotkey(&cfg.hotkey, &cfg.wheel_hotkey);
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(target_os = "macos")]
fn run_hotkey_loop(cfg: &Config) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    let mtm = MainThreadMarker::new().expect("daemon must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let _manager = register_hotkey(&cfg.hotkey, &cfg.wheel_hotkey);
    app.run();
}
