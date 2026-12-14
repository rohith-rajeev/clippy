//! Windows: a layered (per-pixel alpha), topmost tool window just around the
//! wheel, painted with `UpdateLayeredWindow`. No GPU context, so it is on
//! screen within a frame of starting.

use super::{Btn, Input, Mod, Screen, K};
use eframe::egui::{Pos2, Rect, Vec2};
use std::cell::{Cell, RefCell};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, MonitorFromPoint, ReleaseDC,
    SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow, LoadCursorW,
    PeekMessageW, RegisterClassExW, SetForegroundWindow, ShowWindow, UpdateLayeredWindow, IDC_ARROW, MA_ACTIVATE, MSG,
    PM_REMOVE, SC_KEYMENU, SW_SHOW, ULW_ALPHA, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

/// Top-left of the monitor's work area, in device pixels.
pub type Origin = (i32, i32);

thread_local! {
    static EVENTS: RefCell<Vec<Input>> = const { RefCell::new(Vec::new()) };
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static WHEEL_ACC: Cell<i32> = const { Cell::new(0) };
    static FOCUSED: Cell<bool> = const { Cell::new(false) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn probe() -> Screen {
    unsafe {
        // device pixels everywhere, whatever each monitor's scaling
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = (dx as f32 / 96.0).max(1.0);
        let w: RECT = mi.rcWork;
        Screen {
            cursor: Pos2::new((pt.x - w.left) as f32 / scale, (pt.y - w.top) as f32 / scale),
            area: Vec2::new((w.right - w.left) as f32 / scale, (w.bottom - w.top) as f32 / scale),
            scale,
            origin: (w.left, w.top),
        }
    }
}

fn vk_down(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

/// Are all of these modifiers physically held right now (focus or not)?
pub fn held(mods: &[Mod]) -> bool {
    !mods.is_empty()
        && mods.iter().all(|m| match m {
            Mod::Alt => vk_down(0x12),
            Mod::Ctrl => vk_down(0x11),
            Mod::Shift => vk_down(0x10),
            Mod::Super => vk_down(0x5B) || vk_down(0x5C),
        })
}

pub struct Window {
    hwnd: HWND,
    /// The window that was in front: it gets the focus back for the paste.
    prev: HWND,
    pos: POINT,
    size: SIZE,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    shown: bool,
    mouse_was_down: bool,
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let s = SCALE.with(Cell::get);
    let at = || Pos2::new((lp & 0xffff) as i16 as f32 / s, ((lp >> 16) & 0xffff) as i16 as f32 / s);
    let push = |i: Input| EVENTS.with(|e| e.borrow_mut().push(i));
    match msg {
        WM_MOUSEMOVE => push(Input::Move(at())),
        WM_MOUSEWHEEL => {
            // 120 per notch; precision touchpads send smaller steps
            let d = ((wp >> 16) & 0xffff) as i16 as i32;
            let mut acc = WHEEL_ACC.with(Cell::get) + d;
            while acc >= 120 {
                push(Input::Scroll(-1));
                acc -= 120;
            }
            while acc <= -120 {
                push(Input::Scroll(1));
                acc += 120;
            }
            WHEEL_ACC.with(|c| c.set(acc));
            return 0;
        }
        WM_LBUTTONDOWN => push(Input::Down(Btn::Left, at())),
        WM_LBUTTONUP => push(Input::Up(Btn::Left, at())),
        WM_RBUTTONDOWN => push(Input::Down(Btn::Right, at())),
        WM_RBUTTONUP => push(Input::Up(Btn::Right, at())),
        WM_MBUTTONDOWN => push(Input::Down(Btn::Middle, at())),
        WM_MBUTTONUP => push(Input::Up(Btn::Middle, at())),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let k = match wp as u32 {
                0x1B => Some(K::Esc),
                0x0D | 0x20 => Some(K::Commit),     // Enter, Space
                0x09 | 0x27 | 0x28 => Some(K::Next), // Tab, Right, Down
                0x25 | 0x26 => Some(K::Prev),        // Left, Up
                v @ 0x31..=0x39 => Some(K::Slot((v - 0x31) as usize)),
                0x30 => Some(K::Slot(9)),
                v @ 0x61..=0x69 => Some(K::Slot((v - 0x61) as usize)), // numpad 1-9
                0x60 => Some(K::Slot(9)),
                _ => None,
            };
            if let Some(k) = k {
                push(Input::Key(k));
            }
            return 0; // never let Alt open a window menu
        }
        WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => return 0,
        WM_SYSCOMMAND if (wp & 0xfff0) as u32 == SC_KEYMENU => return 0,
        WM_MOUSEACTIVATE => return MA_ACTIVATE as LRESULT,
        WM_ACTIVATE => {
            if (wp & 0xffff) as u32 == WA_INACTIVE {
                if FOCUSED.with(Cell::get) {
                    push(Input::FocusLost);
                }
            } else {
                FOCUSED.with(|f| f.set(true));
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

impl Window {
    /// A window over `canvas` (points, relative to the work area), `pw`×`ph`
    /// device pixels. Shown with its first frame.
    pub fn open(screen: &Screen, canvas: Rect, pw: usize, ph: usize) -> Result<Self, Box<dyn std::error::Error>> {
        SCALE.with(|c| c.set(screen.scale));
        unsafe {
            let inst = GetModuleHandleW(std::ptr::null());
            let class = wide("ClippyWheel");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: inst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
            let pos = POINT {
                x: screen.origin.0 + (canvas.min.x * screen.scale).round() as i32,
                y: screen.origin.1 + (canvas.min.y * screen.scale).round() as i32,
            };
            let size = SIZE { cx: pw as i32, cy: ph as i32 };
            let prev = GetForegroundWindow();
            let title = wide("Clippy wheel");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                pos.x,
                pos.y,
                size.cx,
                size.cy,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                inst,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err("could not create the wheel window".into());
            }
            // a top-down 32-bit BGRA bitmap the size of the window, reused every frame
            let screen_dc = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pw as i32,
                biHeight: -(ph as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DestroyWindow(hwnd);
                return Err("could not create the wheel bitmap".into());
            }
            let old = SelectObject(dc, bmp as HGDIOBJ);
            Ok(Window { hwnd, prev, pos, size, dc, bmp, old, bits: bits as *mut u8, shown: false, mouse_was_down: true })
        }
    }

    /// Show premultiplied BGRA pixels (the full window).
    pub fn present(&mut self, bgra: &[u8]) {
        let n = (self.size.cx * self.size.cy * 4) as usize;
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.bits, n.min(bgra.len()));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let src = POINT { x: 0, y: 0 };
            let screen_dc = GetDC(std::ptr::null_mut());
            UpdateLayeredWindow(self.hwnd, screen_dc, &self.pos, &self.size, self.dc, &src, 0, &blend, ULW_ALPHA);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            if !self.shown {
                self.shown = true;
                ShowWindow(self.hwnd, SW_SHOW);
                // the hotkey handler (the daemon) let us take the foreground
                SetForegroundWindow(self.hwnd);
                SetFocus(self.hwnd);
            }
        }
    }

    pub fn poll(&mut self, out: &mut Vec<Input>) {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        EVENTS.with(|e| out.append(&mut e.borrow_mut()));
    }

    /// A mouse button went down outside the wheel's window (even if the
    /// wheel never got the focus).
    pub fn clicked_outside(&mut self) -> bool {
        let down = vk_down(0x01) || vk_down(0x02) || vk_down(0x04);
        let fresh = down && !self.mouse_was_down;
        self.mouse_was_down = down;
        if !fresh {
            return false;
        }
        let mut pt = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut pt) };
        let inside = pt.x >= self.pos.x && pt.y >= self.pos.y && pt.x < self.pos.x + self.size.cx && pt.y < self.pos.y + self.size.cy;
        !inside
    }

    pub fn close(self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp as HGDIOBJ);
            DeleteDC(self.dc);
            DestroyWindow(self.hwnd);
            if !self.prev.is_null() {
                SetForegroundWindow(self.prev);
            }
        }
    }
}
