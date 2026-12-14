//! Clipboard change detection.
//!
//! * Linux: event driven via the X11 XFixes extension – zero CPU while idle.
//!   Works on X11 and on Wayland desktops through XWayland (GNOME, KDE, …),
//!   which mirror the Wayland clipboard into the X11 CLIPBOARD selection.
//! * macOS: polls `NSPasteboard.changeCount` (an integer read; this is how
//!   every macOS clipboard manager works – there is no change notification).
//! * Windows: polls `GetClipboardSequenceNumber` (also a plain integer read,
//!   no clipboard access until something actually changed).

/// Facts about the clipboard's current offer, gathered before reading it.
#[derive(Default, Debug)]
pub struct Offer {
    pub secret: bool,
    pub has_text: bool,
    pub has_image: bool,
    /// Files copied in a file manager (`text/uri-list` & co).
    pub has_files: bool,
}

pub enum Event {
    /// Clipboard content changed – read it.
    Changed(Offer),
    /// The owning app went away and the clipboard is now empty.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Lost,
}

#[cfg(target_os = "linux")]
pub use linux::watch;
#[cfg(target_os = "macos")]
pub use macos::watch;
#[cfg(windows)]
pub use windows::watch;

#[cfg(windows)]
mod windows {
    use super::{Event, Offer};
    use std::time::Duration;
    use windows_sys::Win32::System::DataExchange::{
        GetClipboardSequenceNumber, IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };

    fn format(name: &str) -> u32 {
        let w: Vec<u16> = name.encode_utf16().chain([0]).collect();
        unsafe { RegisterClipboardFormatW(w.as_ptr()) }
    }

    pub fn watch(mut on_event: impl FnMut(Event)) -> Result<(), Box<dyn std::error::Error>> {
        const CF_UNICODETEXT: u32 = 13;
        const CF_TEXT: u32 = 1;
        const CF_DIB: u32 = 8;
        const CF_DIBV5: u32 = 17;
        const CF_HDROP: u32 = 15;
        // Password managers mark secrets with these (KeePass, 1Password, Bitwarden…).
        let secret = [
            format("ExcludeClipboardContentFromMonitorProcessing"),
            format("Clipboard Viewer Ignore"),
        ];
        let png = format("PNG");
        let has = |f: u32| f != 0 && unsafe { IsClipboardFormatAvailable(f) } != 0;
        let mut last = u32::MAX;
        loop {
            let seq = unsafe { GetClipboardSequenceNumber() };
            if seq != last {
                // let the copying app finish writing all its formats
                std::thread::sleep(Duration::from_millis(40));
                let offer = Offer {
                    secret: secret.iter().any(|&f| has(f)),
                    has_text: has(CF_UNICODETEXT) || has(CF_TEXT),
                    has_image: has(CF_DIB) || has(CF_DIBV5) || has(png),
                    has_files: has(CF_HDROP),
                };
                if offer.has_text || offer.has_image || offer.has_files {
                    on_event(Event::Changed(offer));
                }
                last = unsafe { GetClipboardSequenceNumber() };
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Event, Offer};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::xfixes::{self, ConnectionExt as _, SelectionEventMask};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, WindowClass};
    use x11rb::protocol::Event as XEvent;
    use x11rb::rust_connection::RustConnection;

    struct Ctx {
        conn: RustConnection,
        win: u32,
        clipboard: u32,
        targets: u32,
        prop: u32,
        names: HashMap<u32, String>,
    }

    fn atom(conn: &RustConnection, name: &str) -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    impl Ctx {
        fn atom_name(&mut self, a: u32) -> String {
            if let Some(n) = self.names.get(&a) {
                return n.clone();
            }
            let n = self
                .conn
                .get_atom_name(a)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                .unwrap_or_default();
            self.names.insert(a, n.clone());
            n
        }

        /// Ask the owner for its TARGETS list. Returns None on timeout.
        fn offer(&mut self) -> Option<Offer> {
            self.conn
                .convert_selection(self.win, self.clipboard, self.targets, self.prop, x11rb::CURRENT_TIME)
                .ok()?;
            self.conn.flush().ok()?;
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                match self.conn.poll_for_event().ok()? {
                    Some(XEvent::SelectionNotify(e)) if e.requestor == self.win => {
                        if e.property == x11rb::NONE {
                            return Some(Offer::default());
                        }
                        break;
                    }
                    Some(_) => continue,
                    None => {
                        if Instant::now() > deadline {
                            return None;
                        }
                        std::thread::sleep(Duration::from_millis(3));
                    }
                }
            }
            let reply = self
                .conn
                .get_property(true, self.win, self.prop, AtomEnum::ATOM, 0, 4096)
                .ok()?
                .reply()
                .ok()?;
            let atoms: Vec<u32> = reply.value32()?.collect();
            let mut offer = Offer::default();
            for a in atoms {
                let n = self.atom_name(a);
                match n.as_str() {
                    "x-kde-passwordManagerHint" => offer.secret = true,
                    "UTF8_STRING" | "STRING" | "TEXT" => offer.has_text = true,
                    n if n.starts_with("text/plain") => offer.has_text = true,
                    n if n.starts_with("image/") => offer.has_image = true,
                    "text/uri-list" | "x-special/gnome-copied-files" => offer.has_files = true,
                    _ => {}
                }
            }
            Some(offer)
        }
    }

    pub fn watch(mut on_event: impl FnMut(Event)) -> Result<(), Box<dyn std::error::Error>> {
        let (conn, screen_num) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen_num].root;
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
            &CreateWindowAux::new(),
        )?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let clipboard = atom(&conn, "CLIPBOARD")?;
        let targets = atom(&conn, "TARGETS")?;
        let prop = atom(&conn, "CLIPPY_TARGETS")?;
        conn.xfixes_select_selection_input(
            win,
            clipboard,
            SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?;
        conn.flush()?;
        let mut ctx = Ctx { conn, win, clipboard, targets, prop, names: HashMap::new() };

        // Pick up whatever is already on the clipboard at startup.
        if let Some(o) = ctx.offer() {
            on_event(Event::Changed(o));
        }

        loop {
            let ev = ctx.conn.wait_for_event()?;
            let XEvent::XfixesSelectionNotify(mut e) = ev else { continue };
            // Coalesce bursts (apps often re-assert ownership several times).
            std::thread::sleep(Duration::from_millis(30));
            while let Some(next) = ctx.conn.poll_for_event()? {
                if let XEvent::XfixesSelectionNotify(n) = next {
                    e = n;
                }
            }
            if e.subtype == xfixes::SelectionEvent::SET_SELECTION_OWNER && e.owner != x11rb::NONE {
                if let Some(o) = ctx.offer() {
                    on_event(Event::Changed(o));
                }
            } else {
                on_event(Event::Lost);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{Event, Offer};
    use objc2_app_kit::NSPasteboard;
    use std::time::Duration;

    pub fn watch(mut on_event: impl FnMut(Event)) -> Result<(), Box<dyn std::error::Error>> {
        let pb = NSPasteboard::generalPasteboard();
        let mut last = -1isize;
        loop {
            let count = pb.changeCount();
            if count != last {
                last = count;
                let mut offer = Offer::default();
                if let Some(types) = pb.types() {
                    for t in types.iter() {
                        let t = t.to_string();
                        match t.as_str() {
                            // nspasteboard.org conventions used by password managers
                            "org.nspasteboard.ConcealedType" | "org.nspasteboard.TransientType"
                            | "org.nspasteboard.AutoGeneratedType" => offer.secret = true,
                            "public.utf8-plain-text" | "NSStringPboardType" | "public.plain-text" => {
                                offer.has_text = true
                            }
                            "public.png" | "public.tiff" | "public.jpeg" => offer.has_image = true,
                            "public.file-url" | "NSFilenamesPboardType" => offer.has_files = true,
                            _ => {}
                        }
                    }
                }
                on_event(Event::Changed(offer));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}
