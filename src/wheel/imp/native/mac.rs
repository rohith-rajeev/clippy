//! macOS: a borderless, transparent, floating window just around the wheel.
//! Its layer shows each frame as a CGImage straight from the CPU rasteriser
//! (no GPU context to set up). The window subclass may become key, so Esc,
//! Enter and the number keys reach the wheel.

use super::{Btn, Input, Mod, Screen, K};
use eframe::egui::{Pos2, Rect, Vec2};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSEvent,
    NSEventMask, NSEventType, NSResponder, NSRunningApplication, NSScreen, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSDefaultRunLoopMode, NSObject, NSPoint, NSRect, NSSize};
use std::ffi::c_void;

/// Top-left of the screen's usable area, in global (bottom-left origin) points.
pub type Origin = (f64, f64);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(cs: *mut c_void);
    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *mut c_void;
    fn CGDataProviderRelease(p: *mut c_void);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
        provider: *mut c_void,
        decode: *const f64,
        should_interpolate: bool,
        intent: i32,
    ) -> *mut c_void;
    fn CGImageRelease(image: *mut c_void);
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(alloc: *const c_void, bytes: *const u8, len: isize) -> *const c_void;
    fn CFRelease(p: *const c_void);
}
#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

/// premultiplied, alpha first, 32-bit little endian = BGRA bytes
const BGRA_PREMULTIPLIED: u32 = 2 | (2 << 12);

define_class!(
    // SAFETY: NSWindow may be subclassed; we only answer two questions.
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClippyWheelWindow"]
    struct WheelWindow;

    impl WheelWindow {
        // borderless windows normally can't take the keyboard
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }
        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }
    }
);

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("the clip wheel runs on the main thread")
}

pub fn probe() -> Screen {
    let mtm = mtm();
    let app = NSApplication::sharedApplication(mtm);
    // no Dock icon or menu bar for the wheel
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let m = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let inside = |r: NSRect| m.x >= r.origin.x && m.x <= r.origin.x + r.size.width && m.y >= r.origin.y && m.y <= r.origin.y + r.size.height;
    let screen = screens.iter().find(|s| inside(s.frame())).or_else(|| screens.iter().next());
    let (vf, scale) = match &screen {
        Some(s) => (s.visibleFrame(), s.backingScaleFactor()),
        None => (NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)), 2.0),
    };
    let top = vf.origin.y + vf.size.height;
    Screen {
        cursor: Pos2::new((m.x - vf.origin.x) as f32, (top - m.y) as f32),
        area: Vec2::new(vf.size.width as f32, vf.size.height as f32),
        scale: scale.max(1.0) as f32,
        origin: (vf.origin.x, top),
    }
}

/// Are all of these modifiers physically held right now (focus or not)?
pub fn held(mods: &[Mod]) -> bool {
    let flags = NSEvent::modifierFlags_class().0;
    !mods.is_empty()
        && mods.iter().all(|m| {
            let bit = match m {
                Mod::Shift => 1 << 17,
                Mod::Ctrl => 1 << 18,
                Mod::Alt => 1 << 19,
                Mod::Super => 1 << 20,
            };
            flags & bit != 0
        })
}

pub struct Window {
    win: Retained<WheelWindow>,
    layer: *mut AnyObject,
    /// The app that was in front: it gets the focus back for the paste.
    prev: Option<Retained<NSRunningApplication>>,
    frame: NSRect,
    pw: usize,
    ph: usize,
    shown: bool,
    was_key: bool,
    last_mouse: NSPoint,
    scroll_acc: f64,
    mouse_was_down: bool,
}

impl Window {
    pub fn open(screen: &Screen, canvas: Rect, pw: usize, ph: usize) -> Result<Self, Box<dyn std::error::Error>> {
        let mtm = mtm();
        let (ox, top) = screen.origin;
        let frame = NSRect::new(
            NSPoint::new(ox + canvas.min.x as f64, top - canvas.max.y as f64),
            NSSize::new(canvas.width() as f64, canvas.height() as f64),
        );
        let prev = NSWorkspace::sharedWorkspace().frontmostApplication();
        let win: Retained<WheelWindow> = unsafe {
            msg_send![
                WheelWindow::alloc(mtm),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false
            ]
        };
        unsafe { win.setReleasedWhenClosed(false) };
        win.setOpaque(false);
        win.setBackgroundColor(Some(&NSColor::clearColor()));
        win.setHasShadow(false);
        win.setLevel(101); // NSPopUpMenuWindowLevel: above other apps' windows
        win.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Transient,
        );
        win.setAcceptsMouseMovedEvents(true);
        let view = win.contentView().ok_or("the wheel window has no view")?;
        view.setWantsLayer(true);
        let layer: *mut AnyObject = unsafe { msg_send![&*view, layer] };
        if layer.is_null() {
            return Err("the wheel window has no layer".into());
        }
        unsafe {
            let _: () = msg_send![layer, setContentsScale: screen.scale as f64];
        }
        let last_mouse = NSEvent::mouseLocation();
        Ok(Window {
            win,
            layer,
            prev,
            frame,
            pw,
            ph,
            shown: false,
            was_key: false,
            last_mouse,
            scroll_acc: 0.0,
            mouse_was_down: true,
        })
    }

    /// Show premultiplied BGRA pixels (the full window).
    pub fn present(&mut self, bgra: &[u8]) {
        unsafe {
            let data = CFDataCreate(std::ptr::null(), bgra.as_ptr(), (self.pw * self.ph * 4).min(bgra.len()) as isize);
            let provider = CGDataProviderCreateWithCFData(data);
            let cs = CGColorSpaceCreateDeviceRGB();
            let img = CGImageCreate(self.pw, self.ph, 8, 32, self.pw * 4, cs, BGRA_PREMULTIPLIED, provider, std::ptr::null(), false, 0);
            // swap the picture without Core Animation's default cross-fade
            let ca: &AnyClass = AnyClass::get(c"CATransaction").expect("QuartzCore");
            let _: () = msg_send![ca, begin];
            let _: () = msg_send![ca, setDisableActions: true];
            let _: () = msg_send![self.layer, setContents: img as *mut AnyObject];
            let _: () = msg_send![ca, commit];
            CGImageRelease(img);
            CGColorSpaceRelease(cs);
            CGDataProviderRelease(provider);
            CFRelease(data);
        }
        if !self.shown {
            self.shown = true;
            let app = NSApplication::sharedApplication(mtm());
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
            self.win.makeKeyAndOrderFront(None);
        }
    }

    /// Canvas-local point (top-left origin) of a global screen point.
    fn local(&self, p: NSPoint) -> Pos2 {
        Pos2::new((p.x - self.frame.origin.x) as f32, (self.frame.origin.y + self.frame.size.height - p.y) as f32)
    }

    pub fn poll(&mut self, out: &mut Vec<Input>) {
        let app = NSApplication::sharedApplication(mtm());
        loop {
            let ev = unsafe { app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, None, NSDefaultRunLoopMode, true) };
            let Some(ev) = ev else { break };
            let ty = ev.r#type();
            let at = || {
                let p = ev.locationInWindow(); // window points, bottom-left origin
                Pos2::new(p.x as f32, (self.frame.size.height - p.y) as f32)
            };
            let mut forward = true;
            match ty {
                NSEventType::LeftMouseDown => out.push(Input::Down(Btn::Left, at())),
                NSEventType::LeftMouseUp => out.push(Input::Up(Btn::Left, at())),
                NSEventType::RightMouseDown => out.push(Input::Down(Btn::Right, at())),
                NSEventType::RightMouseUp => out.push(Input::Up(Btn::Right, at())),
                NSEventType::OtherMouseDown if ev.buttonNumber() == 2 => out.push(Input::Down(Btn::Middle, at())),
                NSEventType::OtherMouseUp if ev.buttonNumber() == 2 => out.push(Input::Up(Btn::Middle, at())),
                NSEventType::ScrollWheel => {
                    // trackpads: many small, precise steps; mice: whole lines
                    let step = if ev.hasPreciseScrollingDeltas() { 24.0 } else { 0.9 };
                    self.scroll_acc += ev.scrollingDeltaY();
                    while self.scroll_acc >= step {
                        out.push(Input::Scroll(-1));
                        self.scroll_acc -= step;
                    }
                    while self.scroll_acc <= -step {
                        out.push(Input::Scroll(1));
                        self.scroll_acc += step;
                    }
                }
                NSEventType::KeyDown => {
                    forward = false; // no "unhandled key" beep
                    let k = match ev.keyCode() {
                        53 => Some(K::Esc),
                        36 | 76 | 49 => Some(K::Commit),       // Return, keypad Enter, Space
                        48 | 124 | 125 => Some(K::Next),       // Tab, Right, Down
                        123 | 126 => Some(K::Prev),            // Left, Up
                        18 => Some(K::Slot(0)),
                        19 => Some(K::Slot(1)),
                        20 => Some(K::Slot(2)),
                        21 => Some(K::Slot(3)),
                        23 => Some(K::Slot(4)),
                        22 => Some(K::Slot(5)),
                        26 => Some(K::Slot(6)),
                        28 => Some(K::Slot(7)),
                        25 => Some(K::Slot(8)),
                        29 => Some(K::Slot(9)),
                        _ => None,
                    };
                    if let Some(k) = k {
                        out.push(Input::Key(k));
                    }
                }
                NSEventType::KeyUp => forward = false,
                _ => {}
            }
            if forward {
                app.sendEvent(&ev);
            }
        }
        // the pointer, wherever it is (no focus or tracking area needed)
        let m = NSEvent::mouseLocation();
        if m.x != self.last_mouse.x || m.y != self.last_mouse.y {
            self.last_mouse = m;
            out.push(Input::Move(self.local(m)));
        }
        let key = self.win.isKeyWindow();
        if self.was_key && !key {
            out.push(Input::FocusLost);
        }
        self.was_key |= key;
    }

    /// A mouse button went down outside the wheel's window.
    pub fn clicked_outside(&mut self) -> bool {
        let down = NSEvent::pressedMouseButtons() != 0;
        let fresh = down && !self.mouse_was_down;
        self.mouse_was_down = down;
        if !fresh {
            return false;
        }
        let p = self.local(NSEvent::mouseLocation());
        !(p.x >= 0.0 && p.y >= 0.0 && p.x < self.frame.size.width as f32 && p.y < self.frame.size.height as f32)
    }

    pub fn close(self) {
        self.win.orderOut(None);
        self.win.close();
        if let Some(prev) = &self.prev {
            prev.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}
