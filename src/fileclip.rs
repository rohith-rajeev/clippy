//! "Real file" clips: copied files are remembered as pointers to the files
//! themselves (never copied), and served back on the clipboard in every
//! format apps understand:
//!
//! * `text/uri-list` – chat apps and browsers attach the file,
//! * `x-special/gnome-copied-files` – file managers paste a real copy,
//! * plain text – editors and terminals get the path.
//!
//! On Linux a tiny X11 selection owner serves these (GNOME/KDE mirror it to
//! Wayland apps); it holds only the list of paths, a few bytes.

use std::path::{Path, PathBuf};

/// Percent-encode a path into a `file://` URI.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn to_uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

/// Total size in bytes of files (folders count their direct files only, to stay fast).
pub fn total_size(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| if m.is_dir() { 0 } else { m.len() })
        .sum()
}

pub fn human_size(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.0} KB", n as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.0),
    }
}

/// The paths of a file clip (its text is one path per line).
pub fn paths_of(text: &str) -> Vec<PathBuf> {
    text.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}

/// Short display name: "report.pdf", "report.pdf + 2 more".
pub fn label(paths: &[PathBuf]) -> String {
    let first = paths
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    match paths.len() {
        0 | 1 => first,
        n => format!("{first} + {} more", n - 1),
    }
}

/// What the clip is: "file", "folder", "3 files".
pub fn kind_word(paths: &[PathBuf]) -> String {
    match paths.len() {
        1 if paths[0].is_dir() => "folder".into(),
        0 | 1 => "file".into(),
        n => format!("{n} files"),
    }
}

/// Details line: "2 files · 3.4 MB · ~/Downloads", or "… · moved or deleted".
pub fn describe(paths: &[PathBuf]) -> String {
    format!("{} · {}", kind_word(paths), details(paths))
}

/// `describe` without the leading kind: "3.4 MB · ~/Downloads".
pub fn details(paths: &[PathBuf]) -> String {
    let missing = paths.iter().filter(|p| !p.exists()).count();
    let n = paths.len();
    if missing == n {
        return "moved or deleted".into();
    }
    let dir = paths
        .first()
        .and_then(|p| p.parent())
        .map(|d| {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            match home.as_deref().and_then(|h| d.strip_prefix(h).ok()) {
                Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
                Some(rest) => format!("~/{}", rest.display()),
                None => d.display().to_string(),
            }
        })
        .unwrap_or_default();
    let size = total_size(paths);
    let mut parts = Vec::new();
    if size > 0 {
        parts.push(human_size(size));
    }
    if missing > 0 {
        parts.push(format!("{missing} missing"));
    }
    if !dir.is_empty() {
        parts.push(dir);
    }
    parts.join(" · ")
}

#[cfg(target_os = "linux")]
pub use linux::Server;

#[cfg(target_os = "linux")]
mod linux {
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SelectionNotifyEvent,
        SelectionRequestEvent, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    /// Owns CLIPBOARD (and PRIMARY) while a file clip is on the clipboard.
    pub struct Server {
        tx: Sender<Vec<PathBuf>>,
    }

    impl Server {
        pub fn start() -> Option<Self> {
            let (tx, rx) = channel();
            let (conn, screen) = x11rb::connect(None).ok()?;
            std::thread::Builder::new().name("files".into()).spawn(move || {
                if let Err(e) = serve(conn, screen, rx) {
                    eprintln!("clippy: file clipboard server stopped: {e}");
                }
            }).ok()?;
            Some(Self { tx })
        }

        /// Put these files on the clipboard.
        pub fn set(&self, paths: Vec<PathBuf>) -> Result<(), String> {
            self.tx.send(paths).map_err(|_| "file clipboard unavailable".to_string())
        }
    }

    struct Atoms {
        clipboard: Atom,
        primary: Atom,
        targets: Atom,
        utf8: Atom,
        text_plain: Atom,
        text_plain_utf8: Atom,
        uri_list: Atom,
        gnome: Atom,
        string: Atom,
        text: Atom,
    }

    fn serve(conn: RustConnection, screen: usize, rx: Receiver<Vec<PathBuf>>) -> Result<(), Box<dyn std::error::Error>> {
        let root = conn.setup().roots[screen].root;
        let win = conn.generate_id()?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let a = |n: &str| -> Result<Atom, Box<dyn std::error::Error>> { Ok(conn.intern_atom(false, n.as_bytes())?.reply()?.atom) };
        let at = Atoms {
            clipboard: a("CLIPBOARD")?,
            primary: AtomEnum::PRIMARY.into(),
            targets: a("TARGETS")?,
            utf8: a("UTF8_STRING")?,
            text_plain: a("text/plain")?,
            text_plain_utf8: a("text/plain;charset=utf-8")?,
            uri_list: a("text/uri-list")?,
            gnome: a("x-special/gnome-copied-files")?,
            string: AtomEnum::STRING.into(),
            text: a("TEXT")?,
        };
        let prop_ts = a("CLIPPY_TS")?;
        conn.flush()?;

        let mut files: Vec<PathBuf> = Vec::new();
        loop {
            // new content to serve?
            while let Ok(p) = rx.try_recv() {
                files = p;
                // a real timestamp, as ICCCM wants: touch a property, read it back
                conn.change_property8(PropMode::REPLACE, win, prop_ts, AtomEnum::STRING, b"")?;
                conn.flush()?;
                let mut time = x11rb::CURRENT_TIME;
                for _ in 0..100 {
                    if let Some(Event::PropertyNotify(e)) = conn.poll_for_event()? {
                        time = e.time;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                conn.set_selection_owner(win, at.clipboard, time)?;
                conn.set_selection_owner(win, at.primary, time)?;
                conn.flush()?;
            }
            match conn.poll_for_event()? {
                Some(Event::SelectionRequest(e)) => answer(&conn, &at, &e, &files)?,
                Some(Event::SelectionClear(_)) => {} // someone else copied; X stops sending us requests
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    fn answer(conn: &RustConnection, at: &Atoms, e: &SelectionRequestEvent, files: &[PathBuf]) -> Result<(), Box<dyn std::error::Error>> {
        // obsolete clients send property NONE: use the target as the property
        let prop = if e.property == x11rb::NONE { e.target } else { e.property };
        let uris: Vec<String> = files.iter().map(|p| super::to_uri(p)).collect();
        let ok = if files.is_empty() {
            false
        } else if e.target == at.targets {
            let list = [at.targets, at.uri_list, at.gnome, at.utf8, at.text_plain_utf8, at.text_plain, at.string, at.text];
            conn.change_property32(PropMode::REPLACE, e.requestor, prop, AtomEnum::ATOM, &list)?;
            true
        } else if e.target == at.uri_list {
            let body = uris.iter().map(|u| format!("{u}\r\n")).collect::<String>();
            conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, body.as_bytes())?;
            true
        } else if e.target == at.gnome {
            let body = format!("copy\n{}", uris.join("\n"));
            conn.change_property8(PropMode::REPLACE, e.requestor, prop, e.target, body.as_bytes())?;
            true
        } else if [at.utf8, at.text_plain_utf8, at.text_plain, at.string, at.text].contains(&e.target) {
            let body = files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
            let ty = if e.target == at.text { at.utf8 } else { e.target };
            conn.change_property8(PropMode::REPLACE, e.requestor, prop, ty, body.as_bytes())?;
            true
        } else {
            false
        };
        let ev = SelectionNotifyEvent {
            response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if ok { prop } else { x11rb::NONE },
        };
        conn.send_event(false, e.requestor, EventMask::NO_EVENT, ev)?;
        conn.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uris_and_labels() {
        assert_eq!(to_uri(Path::new("/home/a b/ü#1.pdf")), "file:///home/a%20b/%C3%BC%231.pdf");
        let p = paths_of("/x/report.pdf\n/x/b.png\n");
        assert_eq!(label(&p), "report.pdf + 1 more");
        assert_eq!(human_size(2_500_000), "2.4 MB");
    }
}
