//! Simulating the paste keystroke in whatever window has focus.
//!
//! * Linux/X11 session: XTest (no permissions needed).
//! * Linux/Wayland session: a virtual keyboard through /dev/uinput. Works on
//!   every compositor; needs write access to /dev/uinput (see README).
//! * macOS: CGEvent (needs the Accessibility permission).
//! * Windows: SendInput (no permission needed).

/// Parse `ctrl+shift+v`-style key combos into (modifiers, key) names.
fn parse(keys: &str) -> (Vec<String>, String) {
    let mut parts: Vec<String> = keys.split('+').map(|s| s.trim().to_lowercase()).collect();
    let key = parts.pop().unwrap_or_else(|| "v".into());
    (parts, key)
}

#[cfg(target_os = "linux")]
pub use linux::Paster;
#[cfg(target_os = "macos")]
pub use macos::Paster;
#[cfg(windows)]
pub use windows::Paster;

#[cfg(windows)]
mod windows {
    use super::parse;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };

    fn vk(name: &str) -> Option<VIRTUAL_KEY> {
        Some(match name {
            "shift" => 0x10,
            "ctrl" | "control" => 0x11,
            "alt" => 0x12,
            "super" | "meta" | "cmd" | "win" => 0x5B,
            "insert" | "ins" => 0x2D,
            "v" => 0x56,
            _ => return None,
        })
    }

    pub struct Paster {
        dry: bool,
    }

    impl Paster {
        pub fn new() -> Self {
            Paster { dry: std::env::var_os("CLIPPY_DRY_PASTE").is_some() }
        }

        pub fn describe(&self) -> String {
            if self.dry { "disabled: dry run".into() } else { "SendInput".into() }
        }

        pub fn paste(&mut self, keys: &str) {
            if self.dry {
                eprintln!("clippy: [dry run] paste {keys}");
                return;
            }
            let (mods, key) = parse(keys);
            let mut seq: Vec<VIRTUAL_KEY> = mods.iter().filter_map(|m| vk(m)).collect();
            let Some(k) = vk(&key) else {
                eprintln!("clippy: unsupported paste key '{key}'");
                return;
            };
            seq.push(k);
            let ev = |k: VIRTUAL_KEY, up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: k,
                        wScan: 0,
                        // Insert and Win are "extended" keys
                        dwFlags: if up { KEYEVENTF_KEYUP } else { 0 } | if matches!(k, 0x2D | 0x5B) { KEYEVENTF_EXTENDEDKEY } else { 0 },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let inputs: Vec<INPUT> = seq.iter().map(|&k| ev(k, false)).chain(seq.iter().rev().map(|&k| ev(k, true))).collect();
            unsafe {
                SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::parse;
    use std::time::Duration;

    /// Linux evdev key codes.
    fn code(name: &str) -> Option<u16> {
        Some(match name {
            "shift" => 42,
            "ctrl" | "control" => 29,
            "alt" => 56,
            "super" | "meta" | "cmd" => 125,
            "insert" | "ins" => 110,
            "v" => 47,
            _ => return None,
        })
    }

    pub enum Paster {
        XTest(x11rb::rust_connection::RustConnection),
        Uinput(uinput::Device),
        Disabled(String),
    }

    impl Paster {
        pub fn new() -> Self {
            // tests: log pastes instead of typing into whatever has focus
            if std::env::var_os("CLIPPY_DRY_PASTE").is_some() {
                return Paster::Disabled("dry run".into());
            }
            let wayland = std::env::var("XDG_SESSION_TYPE").map(|s| s == "wayland").unwrap_or(false)
                || std::env::var_os("WAYLAND_DISPLAY").is_some();
            if !wayland {
                match x11rb::connect(None) {
                    Ok((conn, _)) => return Paster::XTest(conn),
                    Err(e) => return Paster::Disabled(format!("X11 connect failed: {e}")),
                }
            }
            match uinput::Device::create() {
                Ok(d) => Paster::Uinput(d),
                Err(e) => Paster::Disabled(format!(
                    "auto-paste needs write access to /dev/uinput on Wayland ({e}); see README"
                )),
            }
        }

        pub fn describe(&self) -> String {
            match self {
                Paster::XTest(_) => "XTest".into(),
                Paster::Uinput(_) => "uinput virtual keyboard".into(),
                Paster::Disabled(why) => format!("disabled: {why}"),
            }
        }

        pub fn paste(&mut self, keys: &str) {
            let (mods, key) = parse(keys);
            let mut seq: Vec<u16> = mods.iter().filter_map(|m| code(m)).collect();
            let Some(k) = code(&key) else {
                eprintln!("clippy: unsupported paste key '{key}'");
                return;
            };
            seq.push(k);
            match self {
                Paster::XTest(conn) => {
                    use x11rb::connection::Connection;
                    use x11rb::protocol::xtest::ConnectionExt as _;
                    // X keycodes are evdev codes + 8 on all modern servers.
                    let send = |down: bool, c: u16| {
                        let t = if down { 2 } else { 3 }; // KeyPress / KeyRelease
                        let _ = conn.xtest_fake_input(t, (c + 8) as u8, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0);
                    };
                    for &c in &seq {
                        send(true, c);
                    }
                    for &c in seq.iter().rev() {
                        send(false, c);
                    }
                    let _ = conn.flush();
                }
                Paster::Uinput(dev) => {
                    for &c in &seq {
                        dev.key(c, true);
                    }
                    std::thread::sleep(Duration::from_millis(8));
                    for &c in seq.iter().rev() {
                        dev.key(c, false);
                    }
                }
                Paster::Disabled(_) => {
                    if std::env::var_os("CLIPPY_DRY_PASTE").is_some() {
                        eprintln!("clippy: [dry run] paste {keys}");
                    }
                }
            }
        }
    }

    pub mod uinput {
        use std::fs::{File, OpenOptions};
        use std::io::Write;
        use std::os::unix::io::AsRawFd;

        const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
        const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
        const UI_DEV_SETUP: libc::c_ulong = 0x405c_5503;
        const UI_DEV_CREATE: libc::c_ulong = 0x5501;
        const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
        const EV_SYN: u16 = 0;
        const EV_KEY: u16 = 1;

        #[repr(C)]
        struct InputId {
            bustype: u16,
            vendor: u16,
            product: u16,
            version: u16,
        }
        #[repr(C)]
        struct UinputSetup {
            id: InputId,
            name: [u8; 80],
            ff_effects_max: u32,
        }
        #[repr(C)]
        struct InputEvent {
            time: libc::timeval,
            kind: u16,
            code: u16,
            value: i32,
        }

        pub struct Device {
            file: File,
        }

        impl Device {
            pub fn create() -> std::io::Result<Self> {
                let file = OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open("/dev/uinput")?;
                let fd = file.as_raw_fd();
                let check = |r: libc::c_int| if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
                unsafe {
                    check(libc::ioctl(fd, UI_SET_EVBIT, EV_KEY as libc::c_int))?;
                    for k in [29, 42, 56, 125, 110, 47] {
                        check(libc::ioctl(fd, UI_SET_KEYBIT, k as libc::c_int))?;
                    }
                    let mut setup = UinputSetup {
                        id: InputId { bustype: 0x06 /* BUS_VIRTUAL */, vendor: 0xc11b, product: 0x0001, version: 1 },
                        name: [0; 80],
                        ff_effects_max: 0,
                    };
                    let name = b"Clippy virtual keyboard";
                    setup.name[..name.len()].copy_from_slice(name);
                    check(libc::ioctl(fd, UI_DEV_SETUP, &setup as *const UinputSetup))?;
                    check(libc::ioctl(fd, UI_DEV_CREATE))?;
                }
                Ok(Self { file })
            }

            fn emit(&mut self, kind: u16, code: u16, value: i32) {
                let ev = InputEvent { time: libc::timeval { tv_sec: 0, tv_usec: 0 }, kind, code, value };
                let bytes = unsafe {
                    std::slice::from_raw_parts(&ev as *const InputEvent as *const u8, std::mem::size_of::<InputEvent>())
                };
                let _ = self.file.write_all(bytes);
            }

            pub fn key(&mut self, code: u16, down: bool) {
                self.emit(EV_KEY, code, down as i32);
                self.emit(EV_SYN, 0, 0);
            }
        }

        impl Drop for Device {
            fn drop(&mut self) {
                unsafe {
                    libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
                }
            }
        }

        use std::os::unix::fs::OpenOptionsExt;
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::parse;
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceCreate(state: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(src: *mut c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(ev: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, ev: *mut c_void);
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(p: *const c_void);
    }

    pub struct Paster;

    impl Paster {
        pub fn new() -> Self {
            Paster
        }

        pub fn describe(&self) -> String {
            if unsafe { AXIsProcessTrusted() } {
                "CGEvent".into()
            } else {
                "waiting for Accessibility permission (System Settings → Privacy & Security → Accessibility)".into()
            }
        }

        /// Show the system "allow accessibility" prompt if not yet trusted.
        pub fn request_permission() {
            use objc2_foundation::{NSDictionary, NSNumber, NSString};
            let key = NSString::from_str("AXTrustedCheckOptionPrompt");
            let val = NSNumber::new_bool(true);
            let dict = NSDictionary::from_slices(&[&*key], &[&*val]);
            unsafe {
                AXIsProcessTrustedWithOptions(&*dict as *const _ as *const c_void);
            }
        }

        pub fn paste(&mut self, keys: &str) {
            let (mods, key) = parse(keys);
            let mut flags = 0u64;
            for m in &mods {
                flags |= match m.as_str() {
                    "cmd" | "super" | "meta" => 0x0010_0000,
                    "shift" => 0x0002_0000,
                    "ctrl" | "control" => 0x0004_0000,
                    "alt" | "option" => 0x0008_0000,
                    _ => 0,
                };
            }
            let code: u16 = match key.as_str() {
                "v" => 9,
                "insert" => 114, // kVK_Help (Insert on PC keyboards)
                _ => 9,
            };
            unsafe {
                let src = CGEventSourceCreate(1); // HIDSystemState
                for down in [true, false] {
                    let ev = CGEventCreateKeyboardEvent(src, code, down);
                    if !ev.is_null() {
                        CGEventSetFlags(ev, flags);
                        CGEventPost(0, ev); // kCGHIDEventTap
                        CFRelease(ev);
                    }
                }
                if !src.is_null() {
                    CFRelease(src);
                }
            }
        }
    }
}
