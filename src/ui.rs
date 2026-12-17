//! The Clippy window. Three modes:
//!
//! * app (`clippy open`, what the launcher / Dock / Start menu start): an
//!   ordinary window with a Dock / taskbar icon that stays open until you close
//!   it; clicking a clip copies it. Meant to be pinned to the Dock or taskbar.
//!
//! * popup (default): launched by the hotkey, pick an item → it is pasted into
//!   the app you came from and the window closes. Being a fresh process is what
//!   lets it take focus on Wayland, and it costs zero memory while closed.
//! * pinned: stays open and on top as a live reference; clicking an item copies
//!   it to the clipboard. GNOME/Wayland won't let apps keep themselves on top,
//!   so a pinned window runs through XWayland, where "always on top" works.

use eframe::egui::{
    self, text::LayoutJob, Align2, Color32, CornerRadius, FontId, Key, Margin, Modifiers, Pos2, Rect,
    Sense, Stroke, StrokeKind, TextFormat, TextureHandle, TextureOptions, Vec2,
};
use std::io::Read;
use crate::sys::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::brand::{self, pal};
use crate::config::{self, Config};
use crate::hotkey;
use crate::ipc::{self, Request};
use crate::store::{self, Entry, Kind};
use crate::update;

const W: f32 = 700.0;
const H: f32 = 500.0;
const ROW_H: f32 = 34.0;
const PREVIEW_BYTES: usize = 16 * 1024;

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
fn rgba(c: [u8; 3], a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a)
}

/// `app`: the launcher window (stays open, has a Dock / taskbar entry) rather
/// than the hotkey popup.
pub fn run(app: bool) -> Result<(), Box<dyn std::error::Error>> {
    // Toggle: if a picker is already open, tell it to close and exit.
    // The hotkey popup toggles (a second press closes it). The app window has
    // its own socket: launching it again while it is open does nothing, and the
    // hotkey never closes it.
    let psock = if app { config::app_socket_path() } else { config::popup_socket_path() };
    if UnixStream::connect(&psock).is_ok() {
        return Ok(());
    }
    let listener = crate::sys::bind_private(&psock).ok();

    crate::ensure_daemon();
    let entries = match ipc::request(&Request::List { preview_bytes: Some(PREVIEW_BYTES) }) {
        Ok(r) if r.ok => r.entries.unwrap_or_default(),
        Ok(r) => return Err(r.error.unwrap_or_default().into()),
        Err(e) => return Err(format!("cannot reach the Clippy daemon: {e}").into()),
    };

    let cfg = Config::load();
    brand::set_theme(&cfg.theme);
    let pinned = cfg.always_on_top;
    // Remember the real Wayland display so a relaunch can switch back to it.
    let wayland = std::env::var_os("CLIPPY_WAYLAND_DISPLAY").or_else(|| std::env::var_os("WAYLAND_DISPLAY"));
    let on_wayland = cfg!(target_os = "linux") && wayland.is_some();
    if on_wayland {
        // SAFETY: single-threaded at this point (no threads spawned yet).
        unsafe {
            std::env::set_var("CLIPPY_WAYLAND_DISPLAY", wayland.as_ref().unwrap());
            if pinned {
                std::env::remove_var("WAYLAND_DISPLAY"); // → X11 backend (XWayland)
            } else {
                std::env::set_var("WAYLAND_DISPLAY", wayland.as_ref().unwrap());
            }
        }
    }
    let relaunch = Arc::new(AtomicBool::new(false));

    let icon = window_icon();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(brand::NAME)
            .with_app_id("clippy")
            .with_inner_size([W, H])
            .with_resizable(false)
            .with_decorations(false)
            .with_window_level(if app && !pinned { egui::WindowLevel::Normal } else { egui::WindowLevel::AlwaysOnTop })
            .with_active(true)
            .with_icon(icon),
        centered: true,
        persist_window: false,
        // Windows without OpenGL 2 (VMs, remote desktop, missing GPU
        // drivers): Direct3D, with Windows' software renderer as a fallback.
        #[cfg(windows)]
        renderer: if wgpu_marker().exists() { eframe::Renderer::Wgpu } else { eframe::Renderer::Glow },
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(move |b| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            // the app window is a regular app (Dock icon, can be kept in the
            // Dock); the hotkey popup stays out of the Dock
            b.with_activation_policy(if app { ActivationPolicy::Regular } else { ActivationPolicy::Accessory });
        })),
        ..Default::default()
    };

    if std::env::var_os("CLIPPY_DEBUG").is_some() {
        eprintln!("clippy: history loaded after {:?}", crate::START.get().map(|t| t.elapsed()));
    }
    let relaunch_flag = relaunch.clone();
    let result = eframe::run_native(
        brand::NAME,
        options,
        Box::new(move |cc| {
            crate::fonts::install(&cc.egui_ctx);
            apply_theme(&cc.egui_ctx);
            if let Some(listener) = listener {
                let ctx = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    for mut conn in listener.incoming().flatten() {
                        let _ = conn.read(&mut [0u8; 1]);
                        if !app {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        ctx.request_repaint();
                    }
                });
            }
            // Live refresh: poll the (cheap) history revision, refetch on change.
            let incoming: Arc<Mutex<Option<Vec<Entry>>>> = Arc::default();
            {
                let (ctx, slot) = (cc.egui_ctx.clone(), incoming.clone());
                std::thread::spawn(move || {
                    let mut last: Option<String> = None;
                    loop {
                        if let Ok(r) = ipc::request(&Request::Rev) {
                            if last.is_some() && r.info != last {
                                if let Ok(l) = ipc::request(&Request::List { preview_bytes: Some(PREVIEW_BYTES) }) {
                                    *slot.lock().unwrap() = l.entries;
                                    ctx.request_repaint();
                                }
                            }
                            last = r.info;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                });
            }
            Ok(Box::new(Picker::new(&cc.egui_ctx, entries, pinned, app, on_wayland, relaunch_flag, incoming)))
        }),
    );
    let _ = std::fs::remove_file(&psock);
    #[cfg(windows)]
    if result.is_err() && !wgpu_marker().exists() {
        eprintln!("clippy: OpenGL failed ({}) – switching to Direct3D", result.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        config::ensure_private_dir(&config::data_dir());
        let _ = std::fs::write(wgpu_marker(), "wgpu");
        let _ = std::process::Command::new(crate::self_exe()).arg(if app { "open" } else { "show" }).spawn();
        return Ok(());
    }
    if relaunch.load(Ordering::SeqCst) {
        // Pin toggled on Wayland: reopen on the other backend.
        if let Ok(exe) = Ok::<_, ()>(crate::self_exe()) {
            let _ = std::process::Command::new(exe).arg(if app { "open" } else { "show" }).spawn();
        }
    }
    result.map_err(|e| e.to_string().into())
}

/// The window's icon (taskbar, Dock, Alt+Tab), in the current theme's colours.
fn window_icon() -> egui::IconData {
    egui::IconData { rgba: pal().logo_rgba(128), width: 128, height: 128 }
}

/// The in-app logo, in the current theme's colours.
fn themed_logo(ctx: &egui::Context) -> TextureHandle {
    let px = 64;
    ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([px, px], &pal().logo_rgba(px as u32)), TextureOptions::LINEAR)
}

fn apply_theme(ctx: &egui::Context) {
    ctx.set_visuals(if pal().dark { egui::Visuals::dark() } else { egui::Visuals::light() });
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = rgb(pal().bg);
        v.window_fill = rgb(pal().bg);
        v.extreme_bg_color = rgb(pal().surface);
        v.override_text_color = Some(rgb(pal().text));
        v.selection.bg_fill = rgba(pal().primary, 140);
        v.selection.stroke = Stroke::new(1.0, rgb(pal().text));
        v.text_cursor.stroke = Stroke::new(2.0, rgb(pal().accent));
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, rgba(pal().primary, 120));
        v.widgets.active.bg_stroke = Stroke::new(1.0, rgb(pal().primary));
        s.spacing.item_spacing = Vec2::new(8.0, 0.0);
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
    });
}

struct Item {
    entry: Entry,
    /// Lowercased text for searching.
    haystack: String,
    /// Single-line preview.
    line: String,
    lines: usize,
    /// Real-file clip: (all files missing, tag such as "FILE" / "3 FILES").
    file: Option<(bool, String)>,
}

struct Picker {
    items: Vec<Item>,
    filtered: Vec<usize>,
    query: String,
    last_query: Option<String>,
    sel: usize,
    pinned_only: bool,
    scroll_to_sel: bool,
    logo: TextureHandle,
    image_tex: Option<(u64, TextureHandle)>,
    frames: u32,
    /// Kept open until exit: the daemon pastes once it closes.
    paste_conn: Option<UnixStream>,
    toast: Option<(String, Instant)>,
    /// Pinned window: stays open & on top, click copies.
    pinned: bool,
    /// App window: stays open after a pick and copies instead of pasting.
    stay: bool,
    /// Toggling the pin needs a relaunch (Wayland ↔ XWayland).
    on_wayland: bool,
    relaunch: Arc<AtomicBool>,
    incoming: Arc<Mutex<Option<Vec<Entry>>>>,
    /// Row flash after copying: (entry id, when).
    flash: Option<(u64, Instant)>,
    settings: Option<Settings>,
    shot_taken: bool,
    /// Update check / upgrade progress, shared with background threads.
    update: Arc<Mutex<UpdateUi>>,
    /// The "new version" prompt is showing (hidden by Later / Skip).
    update_banner: bool,
    /// An upgrade was started from that prompt: it shows the progress too.
    banner_upgrading: bool,
    /// "Clear history?" is waiting for a yes or no.
    confirm_clear: bool,
}

#[derive(Clone)]
enum UpdateUi {
    Idle,
    Checking,
    UpToDate,
    Available(update::Release),
    Working(String),
    Done(String),
    /// The upgrade itself went wrong.
    Failed(String),
    /// A manual check couldn't reach GitHub (offline…): not alarming.
    CheckFailed,
}

/// Look for a new version without blocking. `manual`: the user asked
/// (Settings), so report "up to date" and errors, and ignore skip/snooze.
fn start_update_check(ctx: &egui::Context, state: &Arc<Mutex<UpdateUi>>, manual: bool) {
    if manual {
        *state.lock().unwrap() = UpdateUi::Checking;
    }
    let (ctx, state) = (ctx.clone(), state.clone());
    std::thread::spawn(move || {
        let next = match update::check(manual) {
            Ok(Some(r)) if manual => Some(UpdateUi::Available(r)),
            Ok(Some(_)) => update::pending().map(UpdateUi::Available),
            Ok(None) => manual.then_some(UpdateUi::UpToDate),
            Err(_) => manual.then_some(UpdateUi::CheckFailed),
        };
        if let Some(n) = next {
            let mut s = state.lock().unwrap();
            // never interrupt an upgrade in progress
            if !matches!(*s, UpdateUi::Working(_)) {
                *s = n;
            }
            ctx.request_repaint();
        }
    });
}

fn start_upgrade(ctx: &egui::Context, state: &Arc<Mutex<UpdateUi>>, r: update::Release) {
    *state.lock().unwrap() = UpdateUi::Working(format!("Downloading Clippy {} …", r.version));
    let (ctx, state) = (ctx.clone(), state.clone());
    std::thread::spawn(move || {
        let res = update::upgrade(&r);
        *state.lock().unwrap() = match res {
            Ok(msg) => UpdateUi::Done(msg),
            Err(e) => UpdateUi::Failed(e),
        };
        ctx.request_repaint();
    });
}

/// Present (Windows): OpenGL didn't work here, use Direct3D (wgpu).
#[cfg(windows)]
fn wgpu_marker() -> std::path::PathBuf {
    config::data_dir().join("renderer-wgpu")
}

/// Open a URL in the default browser.
fn open_url(url: &str) {
    crate::sys::open(url);
}

/// One shortcut editor in the settings panel.
struct Editor {
    mods: [bool; 4],
    key: String,
    recording: bool,
    status: Option<(bool, String)>,
}

impl Editor {
    fn new(spec: &str) -> Self {
        let (mods, key) = hotkey::parse(spec);
        Self { mods, key, recording: false, status: None }
    }
}

/// State of the settings panel: [picker, wheel] shortcut editors.
struct Settings {
    editors: [Editor; 2],
    wheel_sound: bool,
    /// How many clips the clip wheel shows.
    wheel_items: usize,
    /// "Paste all" separator, in config notation (`\n`, `\t`, `, `…).
    bulk: String,
    check_updates: bool,
}

impl Settings {
    fn load() -> Self {
        let cfg = Config::load();
        Self { editors: [Editor::new(&cfg.hotkey), Editor::new(&cfg.wheel_hotkey)], wheel_sound: cfg.wheel_sound, wheel_items: cfg.wheel_items, bulk: cfg.bulk_delimiter, check_updates: cfg.check_updates }
    }
}

/// Five-point star drawn as triangles (the default fonts lack ★).
fn star(p: &egui::Painter, c: Pos2, r: f32, col: Color32) {
    let pt = |i: usize, rad: f32| {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        Pos2::new(c.x + rad * a.cos(), c.y + rad * a.sin())
    };
    let inner: Vec<Pos2> = (0..5).map(|i| pt(2 * i + 1, r * 0.45)).collect();
    p.add(egui::Shape::convex_polygon(inner.clone(), col, Stroke::NONE));
    for i in 0..5 {
        let tip = pt(2 * i, r);
        let l = inner[(i + 4) % 5];
        let rr = inner[i];
        p.add(egui::Shape::convex_polygon(vec![tip, rr, l], col, Stroke::NONE));
    }
}

fn make_items(entries: Vec<Entry>) -> Vec<Item> {
    entries
        .into_iter()
        .map(|e| {
            let mut file = None;
            let (haystack, line, lines) = match e.kind {
                Kind::Files => {
                    let paths = crate::fileclip::paths_of(&e.text);
                    let missing = paths.iter().all(|p| !p.exists());
                    let tag = match paths.len() {
                        1 if paths[0].is_dir() => "FOLDER".to_string(),
                        1 => "FILE".to_string(),
                        n => format!("{n} FILES"),
                    };
                    file = Some((missing, tag));
                    (format!("{} file attachment", e.text.to_lowercase()), crate::fileclip::label(&paths), 1)
                }
                Kind::Text => (e.text.to_lowercase(), one_line(&e.text), e.text.lines().count().max(1)),
                Kind::Image => {
                    let (w, h) = e.image.as_ref().map(|i| (i.w, i.h)).unwrap_or_default();
                    ("image picture screenshot".into(), format!("Image  {w}×{h}"), 1)
                }
            };
            Item { entry: e, haystack, line, lines, file }
        })
        .collect()
}

/// Paperclip mark (a "real file" clip).
fn paperclip(p: &egui::Painter, at: Pos2, h: f32, col: Color32) {
    let pts = brand::paperclip(at.x, at.y, h, 0.6).into_iter().map(|[x, y]| Pos2::new(x, y)).collect();
    p.add(egui::Shape::line(pts, Stroke::new((h / 11.0).clamp(1.1, 2.5), col)));
}

/// Push-pin icon (window pin).
fn thumbtack(p: &egui::Painter, c: Pos2, col: Color32) {
    let x = c.x;
    p.line_segment([Pos2::new(x - 3.5, c.y - 7.0), Pos2::new(x + 3.5, c.y - 7.0)], Stroke::new(2.2, col));
    p.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(x - 2.2, c.y - 7.0),
            Pos2::new(x + 2.2, c.y - 7.0),
            Pos2::new(x + 3.0, c.y - 1.0),
            Pos2::new(x - 3.0, c.y - 1.0),
        ],
        col,
        Stroke::NONE,
    ));
    p.line_segment([Pos2::new(x - 5.5, c.y - 0.5), Pos2::new(x + 5.5, c.y - 0.5)], Stroke::new(2.2, col));
    p.line_segment([Pos2::new(x, c.y), Pos2::new(x, c.y + 7.5)], Stroke::new(1.6, col));
}

/// Trash can icon.
fn trash_can(p: &egui::Painter, c: Pos2, col: Color32) {
    let st = Stroke::new(1.8, col);
    p.line_segment([c + Vec2::new(-6.5, -4.5), c + Vec2::new(6.5, -4.5)], st);
    p.line_segment([c + Vec2::new(-2.2, -7.0), c + Vec2::new(2.2, -7.0)], st);
    p.line_segment([c + Vec2::new(-5.0, -4.5), c + Vec2::new(-4.0, 7.0)], st);
    p.line_segment([c + Vec2::new(5.0, -4.5), c + Vec2::new(4.0, 7.0)], st);
    p.line_segment([c + Vec2::new(-4.0, 7.0), c + Vec2::new(4.0, 7.0)], st);
    p.line_segment([c + Vec2::new(-1.6, -1.5), c + Vec2::new(-1.4, 4.0)], Stroke::new(1.3, col));
    p.line_segment([c + Vec2::new(1.6, -1.5), c + Vec2::new(1.4, 4.0)], Stroke::new(1.3, col));
}

/// Heart with a little coin at its corner: "support Clippy".
fn heart_coin(p: &egui::Painter, c: Pos2, col: Color32) {
    // heart outline from the classic parametric curve, centred a bit up-left to leave room for the coin
    let h = c + Vec2::new(-1.2, -1.0);
    let pts: Vec<Pos2> = (0..40)
        .map(|i| {
            let t = i as f32 * std::f32::consts::TAU / 40.0;
            let x = 16.0 * t.sin().powi(3);
            let y = -(13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos());
            h + Vec2::new(x, y) * 0.5
        })
        .collect();
    // separate segments, not one closed path: the path joiner spikes at the heart's sharp tip and cusp
    for i in 0..pts.len() {
        p.line_segment([pts[i], pts[(i + 1) % pts.len()]], Stroke::new(1.8, col));
    }
    // coin: gap ring in the window colour, gold disc, small rim
    let k = c + Vec2::new(5.2, 5.0);
    p.circle_filled(k, 6.0, rgb(pal().bg));
    p.circle_filled(k, 4.8, rgb(pal().star));
    p.circle_stroke(k, 2.7, Stroke::new(1.0, rgba(pal().bg, 150)));
}

/// Gear icon.
fn gear(p: &egui::Painter, c: Pos2, col: Color32) {
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::TAU / 8.0;
        let v = Vec2::new(a.cos(), a.sin());
        p.line_segment([c + v * 5.0, c + v * 8.0], Stroke::new(2.6, col));
    }
    p.circle_stroke(c, 5.2, Stroke::new(2.2, col));
}

/// Round icon button; returns the response.
fn icon_button(ui: &mut egui::Ui, r: Rect, id: &str, active: bool, draw: impl FnOnce(&egui::Painter, Pos2, Color32)) -> egui::Response {
    let resp = ui.interact(r, ui.scope_id().with(id), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(r, CornerRadius::same(12), rgb(pal().primary));
    } else if resp.hovered() {
        p.rect_filled(r, CornerRadius::same(12), rgb(pal().surface_hi));
    }
    let col = if active { rgb(pal().on_primary) } else if resp.hovered() { rgb(pal().text) } else { rgb(pal().muted) };
    draw(p, r.center(), col);
    resp
}

/// Separator presets, a custom field and a live preview for "paste all".
fn bulk_editor(ui: &mut egui::Ui, bulk: &mut String) {
    const PRESETS: [(&str, &str); 6] =
        [("New line", "\\n"), ("Blank line", "\\n\\n"), ("Tab", "\\t"), ("Space", "\\s"), ("Comma", ","), ("Comma + space", ", ")];
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (name, value) in PRESETS {
            let on = crate::config::unescape(bulk) == crate::config::unescape(value);
            if chip(ui, name, on).clicked() && !on {
                *bulk = value.to_string();
                changed = true;
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Custom").size(13.0).color(rgb(pal().muted)));
        let field = egui::TextEdit::singleline(bulk)
            .font(egui::TextStyle::Monospace)
            .desired_width(140.0)
            .hint_text("e.g. \\n or ; ");
        if ui.add(field).changed() {
            changed = true;
        }
        ui.label(egui::RichText::new("\\n new line · \\t tab · \\s space").size(11.5).color(rgb(pal().muted)));
    });
    // preview: three sample clips joined exactly as they will be pasted
    let sep = crate::config::unescape(bulk).replace('\t', " ⇥ ");
    let sample = ["first", "second", "third"].join(&sep);
    ui.add_space(4.0);
    egui::Frame::NONE.fill(rgb(pal().bg)).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(sample).monospace().size(12.5).color(rgb(pal().text)));
    });
    if changed {
        let mut cfg = Config::load();
        cfg.bulk_delimiter = bulk.clone();
        let _ = cfg.save();
    }
}

/// Modifier chips + key recorder + save button for one shortcut.
fn shortcut_editor(ui: &mut egui::Ui, st: &mut Editor, which: hotkey::Shortcut) {
    ui.horizontal(|ui| {
        let names: [&str; 4] = if cfg!(target_os = "macos") {
            ["⌘ Cmd", "⌃ Ctrl", "⌥ Option", "⇧ Shift"]
        } else if cfg!(windows) {
            ["Win", "Ctrl", "Alt", "Shift"]
        } else {
            ["Super", "Ctrl", "Alt", "Shift"]
        };
        for (i, name) in names.iter().enumerate() {
            if chip(ui, name, st.mods[i]).clicked() {
                st.mods[i] = !st.mods[i];
                st.status = None;
            }
        }
        ui.label(egui::RichText::new("+").size(16.0).color(rgb(pal().muted)));
        let label = if st.recording { "Press a key…".to_string() } else { hotkey::display(&st.key) };
        if keycap_button(ui, &label, st.recording).clicked() {
            st.recording = !st.recording;
            st.status = None;
        }
        let spec = hotkey::build(&st.mods, &st.key);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_button(ui, "Save").clicked() {
                st.status = Some(match hotkey::apply(which, &spec) {
                    Ok(msg) => (true, msg),
                    Err(msg) => (false, msg),
                });
            }
            ui.label(egui::RichText::new(hotkey::display(&spec)).size(13.5).monospace().color(rgb(pal().accent)));
        });
    });
    if let Some((ok, msg)) = &st.status {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(msg).size(12.0).color(if *ok { rgb(pal().accent) } else { rgb(pal().star) }));
    }
}

/// Hotkey key name (lowercase, as used in the config) for an egui key.
fn key_name(key: Key) -> Option<String> {
    let n = key.name();
    let ok = (n.len() == 1 && n.chars().all(|c| c.is_ascii_alphanumeric()))
        || (n.starts_with('F') && n.len() <= 3 && n[1..].parse::<u8>().is_ok_and(|f| (1..=12).contains(&f)))
        || matches!(key, Key::Space | Key::Insert | Key::Backtick);
    if key == Key::Backtick {
        return Some("backquote".into());
    }
    ok.then(|| n.to_lowercase())
}

fn chip(ui: &mut egui::Ui, label: &str, on: bool) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::WHITE);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 22.0, 28.0), Sense::click());
    let p = ui.painter();
    let fill = if on { rgb(pal().primary) } else if resp.hovered() { rgb(pal().surface_hi) } else { rgb(pal().bg) };
    p.rect_filled(r, CornerRadius::same(14), fill);
    if !on {
        p.rect_stroke(r, CornerRadius::same(14), Stroke::new(1.0, rgba(pal().primary, 110)), StrokeKind::Inside);
    }
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(13.0), if on { rgb(pal().on_primary) } else { rgb(pal().muted) });
    resp
}

fn keycap_button(ui: &mut egui::Ui, label: &str, recording: bool) -> egui::Response {
    let w = if recording { 120.0 } else { 56.0f32.max(label.len() as f32 * 10.0 + 24.0) };
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(7), rgb(pal().surface_hi));
    let border = if recording { rgb(pal().accent) } else if resp.hovered() { rgb(pal().primary) } else { rgba(pal().primary, 90) };
    p.rect_stroke(r, CornerRadius::same(7), Stroke::new(1.5, border), StrokeKind::Inside);
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::monospace(13.0), if recording { rgb(pal().accent) } else { rgb(pal().text) });
    resp.on_hover_text("Click, then press the key")
}

/// A button for something that can't be undone.
fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), Color32::WHITE);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 28.0, 30.0), Sense::click());
    let fill = if resp.hovered() { rgb(pal().danger).gamma_multiply(0.85) } else { rgb(pal().danger) };
    ui.painter().rect_filled(r, CornerRadius::same(8), fill);
    ui.painter().galley(Pos2::new(r.left() + 14.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
    resp
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(13.0), rgb(pal().on_primary));
    let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 28.0, 30.0), Sense::click());
    let fill = if resp.hovered() { rgba(pal().primary, 210) } else { rgb(pal().primary) };
    ui.painter().rect_filled(r, CornerRadius::same(8), fill);
    ui.painter().galley(Pos2::new(r.left() + 14.0, r.center().y - g.size().y / 2.0), g, rgb(pal().on_primary));
    resp
}

/// The theme tiles: each a small preview drawn in its own colours. Returns
/// the theme clicked, if any.
fn theme_grid(ui: &mut egui::Ui) -> Option<&'static str> {
    const COLS: usize = 4;
    let gap = 10.0;
    let w = ((ui.available_width() - gap * (COLS as f32 - 1.0)) / COLS as f32).floor();
    let (tile_h, label_h) = (58.0, 22.0);
    let current = pal().id;
    let mut picked = None;
    for row in brand::THEMES.chunks(COLS) {
        let (band, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), tile_h + label_h), Sense::hover());
        for (i, t) in row.iter().enumerate() {
            let r = Rect::from_min_size(band.min + Vec2::new(i as f32 * (w + gap), 0.0), Vec2::new(w, tile_h));
            let resp = ui.interact(r.union(r.translate(Vec2::new(0.0, label_h))), ui.scope_id().with(("theme", t.id)), Sense::click());
            let p = ui.painter();
            let on = t.id == current;
            if on {
                p.rect_stroke(r.expand(3.0), CornerRadius::same(12), Stroke::new(2.0, rgb(pal().accent)), StrokeKind::Outside);
            } else if resp.hovered() {
                p.rect_stroke(r.expand(3.0), CornerRadius::same(12), Stroke::new(1.0, rgba(pal().muted, 140)), StrokeKind::Outside);
            }
            // a miniature Clippy window in the theme's colours
            p.rect_filled(r, CornerRadius::same(9), rgb(t.bg));
            p.rect_stroke(r, CornerRadius::same(9), Stroke::new(1.0, rgba(t.muted, 60)), StrokeKind::Inside);
            let m = r.left_top() + Vec2::new(10.0, 10.0);
            p.rect_filled(Rect::from_min_size(m, Vec2::splat(11.0)), CornerRadius::same(3), rgb(t.logo[0]));
            p.rect_filled(Rect::from_min_size(m + Vec2::new(16.0, 3.0), Vec2::new(26.0, 5.0)), CornerRadius::same(2), rgb(t.text));
            p.circle_filled(Pos2::new(r.right() - 14.0, m.y + 5.5), 4.5, rgb(t.primary));
            p.circle_filled(Pos2::new(r.right() - 26.0, m.y + 5.5), 4.5, rgb(t.accent));
            let row1 = Rect::from_min_size(Pos2::new(r.left() + 8.0, m.y + 18.0), Vec2::new(r.width() - 16.0, 10.0));
            p.rect_filled(row1, CornerRadius::same(3), rgb(t.surface_hi));
            p.rect_filled(Rect::from_min_size(row1.min, Vec2::new(2.5, row1.height())), CornerRadius::same(1), rgb(t.accent));
            p.rect_filled(Rect::from_min_size(row1.min + Vec2::new(8.0, 3.5), Vec2::new(row1.width() * 0.45, 3.0)), CornerRadius::same(1), rgb(t.text));
            let row2 = row1.translate(Vec2::new(0.0, 13.0));
            p.rect_filled(Rect::from_min_size(row2.min + Vec2::new(8.0, 3.5), Vec2::new(row2.width() * 0.3, 3.0)), CornerRadius::same(1), rgba(t.muted, 200));
            p.text(
                Pos2::new(r.center().x, r.bottom() + label_h / 2.0 + 2.0),
                Align2::CENTER_CENTER,
                t.name,
                FontId::proportional(12.5),
                if on { rgb(pal().text) } else { rgb(pal().muted) },
            );
            if resp.clicked() && !on {
                picked = Some(t.id);
            }
            resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        ui.add_space(4.0);
    }
    picked
}

/// iOS-style on/off switch.
fn switch(ui: &mut egui::Ui, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(42.0, 24.0), Sense::click());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(12), if on { rgb(pal().accent) } else { rgb(pal().surface_hi) });
    let x = if on { r.right() - 12.0 } else { r.left() + 12.0 };
    p.circle_filled(Pos2::new(x, r.center().y), 9.0, Color32::WHITE);
    resp
}

/// Magnifier icon.
fn magnifier(p: &egui::Painter, c: Pos2, col: Color32) {
    p.circle_stroke(c - Vec2::new(1.5, 1.5), 5.5, Stroke::new(2.0, col));
    p.line_segment([c + Vec2::new(2.5, 2.5), c + Vec2::new(6.5, 6.5)], Stroke::new(2.2, col));
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(160);
    let mut space = false;
    let mut prev = ' ';
    for ch in text.trim().chars() {
        // stop only between symbols, never inside an emoji sequence
        if out.len() > 300 && prev != '\u{200D}' && !crate::fonts::joins_previous(ch) {
            break;
        }
        prev = ch;
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(ch);
    }
    out
}

fn ago(ts: u64) -> String {
    let s = store::now_ms().saturating_sub(ts) / 1000;
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

impl Picker {
    fn new(
        ctx: &egui::Context,
        entries: Vec<Entry>,
        pinned: bool,
        stay: bool,
        on_wayland: bool,
        relaunch: Arc<AtomicBool>,
        incoming: Arc<Mutex<Option<Vec<Entry>>>>,
    ) -> Self {
        let logo = themed_logo(ctx);
        Self {
            items: make_items(entries),
            filtered: Vec::new(),
            query: std::env::var("CLIPPY_QUERY").unwrap_or_default(),
            last_query: None,
            sel: 0,
            pinned_only: std::env::var_os("CLIPPY_STARRED").is_some(),
            scroll_to_sel: false,
            logo,
            image_tex: None,
            frames: 0,
            paste_conn: None,
            toast: std::env::var("CLIPPY_TOAST").ok().filter(|s| !s.is_empty()).map(|m| (m, Instant::now())),
            pinned,
            stay,
            on_wayland,
            relaunch,
            incoming,
            flash: None,
            shot_taken: false,
            // Debug/README helper: CLIPPY_OPEN=settings opens the settings panel.
            settings: (std::env::var("CLIPPY_OPEN").as_deref() == Ok("settings")).then(Settings::load),
            update: Arc::new(Mutex::new(match update::pending() {
                Some(r) if Config::load().check_updates => UpdateUi::Available(r),
                _ => UpdateUi::Idle,
            })),
            update_banner: true,
            banner_upgrading: false,
            confirm_clear: false,
        }
        .with_auto_update_check(ctx)
    }

    /// Opening Clippy checks for a new version in the background (cached for
    /// a few hours, so usually no network at all).
    fn with_auto_update_check(self, ctx: &egui::Context) -> Self {
        if std::env::var_os("CLIPPY_DEBUG_CHECK").is_some() {
            start_update_check(ctx, &self.update, true); // as if "Check for updates" was pressed
        } else if Config::load().check_updates {
            start_update_check(ctx, &self.update, false);
        }
        self
    }

    /// Slim bar under the header: "Clippy 1.1.0 is available · Upgrade · Later · Skip".
    fn update_bar(&mut self, ui: &mut egui::Ui) {
        let state = self.update.lock().unwrap().clone();
        // Only a real new version (and the upgrade started here) earns a bar;
        // check results live in Settings → Updates.
        let (text, col) = match &state {
            UpdateUi::Available(r) => (format!("Clippy {} is available – you have {}", r.version, update::VERSION), pal().accent),
            UpdateUi::Working(m) | UpdateUi::Done(m) if self.banner_upgrading => (m.clone(), pal().accent),
            UpdateUi::Failed(m) if self.banner_upgrading => (format!("Couldn't upgrade: {m}"), pal().star),
            _ => return,
        };
        if !self.update_banner {
            return;
        }
        let ctx = ui.ctx().clone();
        egui::Frame::NONE
            .fill(rgba(col, 28))
            .stroke(Stroke::new(1.0, rgba(col, 120)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // fixed height: one row, never more
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let mut job = LayoutJob::single_section(text, TextFormat { font_id: FontId::proportional(13.0), color: rgb(pal().text), ..Default::default() });
                    job.wrap.max_rows = 1;
                    job.wrap.max_width = (ui.available_width() - if matches!(state, UpdateUi::Available(_)) { 190.0 } else { 70.0 }).max(60.0);
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    ui.label(job);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &state {
                        UpdateUi::Available(r) => {
                            if chip(ui, "Skip", false).on_hover_text("Don't ask again for this version").clicked() {
                                update::skip(&r.version);
                                self.update_banner = false;
                            }
                            if chip(ui, "Later", false).on_hover_text("Ask again tomorrow").clicked() {
                                update::snooze();
                                self.update_banner = false;
                            }
                            if primary_button(ui, "Upgrade").clicked() {
                                self.banner_upgrading = true;
                                start_upgrade(&ctx, &self.update, r.clone());
                            }
                        }
                        UpdateUi::Working(_) => {
                            ui.add(egui::Spinner::new().size(16.0).color(rgb(pal().accent)));
                        }
                        _ => {
                            if chip(ui, "OK", false).clicked() {
                                self.update_banner = false;
                                self.banner_upgrading = false;
                            }
                        }
                    });
                });
            });
        ui.add_space(8.0);
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    /// Apply a fresh history list from the refresh thread, keeping the selection.
    fn take_incoming(&mut self) {
        let Some(entries) = self.incoming.lock().unwrap().take() else { return };
        let sel_id = self.selected().map(|i| i.entry.id);
        self.items = make_items(entries);
        self.refilter();
        if let Some(id) = sel_id {
            if let Some(pos) = self.filtered.iter().position(|&i| self.items[i].entry.id == id) {
                self.sel = pos;
            }
        }
        self.scroll_to_sel = false;
    }

    fn toggle_window_pin(&mut self, ctx: &egui::Context) {
        let mut cfg = Config::load();
        cfg.always_on_top = !self.pinned;
        if let Err(e) = cfg.save() {
            self.notify(format!("Could not save: {e}"));
            return;
        }
        if self.on_wayland {
            self.relaunch.store(true, Ordering::SeqCst);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.pinned = cfg.always_on_top;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.pinned {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            self.notify(if self.pinned { "Pinned: Clippy stays open – click a clip to copy it" } else { "Unpinned" });
        }
    }

    fn refilter(&mut self) {
        let terms: Vec<String> = self.query.to_lowercase().split_whitespace().map(String::from).collect();
        self.filtered = (0..self.items.len())
            .filter(|&i| {
                let it = &self.items[i];
                (!self.pinned_only || it.entry.pinned) && terms.iter().all(|t| it.haystack.contains(t.as_str()))
            })
            .collect();
        self.sel = 0;
        self.scroll_to_sel = true;
        self.last_query = Some(self.query.clone());
    }

    fn selected(&self) -> Option<&Item> {
        self.filtered.get(self.sel).map(|&i| &self.items[i])
    }

    fn choose(&mut self, ctx: &egui::Context, pos: usize, paste: bool) {
        let Some(&idx) = self.filtered.get(pos) else { return };
        let id = self.items[idx].entry.id;
        if self.pinned || self.stay {
            match ipc::request(&Request::Copy { id, paste: false }) {
                Ok(r) if r.ok => {
                    self.sel = pos;
                    self.flash = Some((id, Instant::now()));
                    self.notify("Copied – paste it anywhere");
                }
                Ok(r) => self.notify(r.error.unwrap_or_default()),
                Err(e) => self.notify(e.to_string()),
            }
            return;
        }
        match ipc::request_keep(&Request::Copy { id, paste }) {
            Ok((r, conn)) if r.ok => {
                self.paste_conn = Some(conn);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Ok((r, _)) => self.notify(r.error.unwrap_or_default()),
            Err(e) => self.notify(e.to_string()),
        }
    }

    fn toggle_pin(&mut self) {
        let Some(&idx) = self.filtered.get(self.sel) else { return };
        let e = &mut self.items[idx].entry;
        if ipc::request(&Request::Pin { id: e.id, pinned: !e.pinned }).is_ok_and(|r| r.ok) {
            e.pinned = !e.pinned;
        }
    }

    fn delete(&mut self) {
        let Some(&idx) = self.filtered.get(self.sel) else { return };
        if ipc::request(&Request::Delete { id: self.items[idx].entry.id }).is_ok_and(|r| r.ok) {
            self.items.remove(idx);
            let sel = self.sel;
            self.refilter();
            self.sel = sel.min(self.filtered.len().saturating_sub(1));
        }
    }

    /// Clips "Clear history" would remove: everything but the starred ones.
    fn clearable(&self) -> usize {
        self.items.iter().filter(|i| !i.entry.pinned).count()
    }

    fn ask_clear(&mut self) {
        if self.clearable() == 0 {
            if self.items.is_empty() {
                self.notify("Your history is already empty.");
            } else {
                // only starred clips are left: ask about those
                self.confirm_clear = true;
            }
        } else {
            self.confirm_clear = true;
        }
    }

    /// Remove every clip except the starred ones (like `clippy clear`), or
    /// with `all` the starred ones too.
    fn clear_history(&mut self, all: bool) {
        self.confirm_clear = false;
        let n = if all { self.items.len() } else { self.clearable() };
        match ipc::request(&Request::Clear { all }) {
            Ok(r) if r.ok => {
                self.items.retain(|i| i.entry.pinned && !all);
                self.refilter();
                self.sel = 0;
                self.image_tex = None;
                let kept = self.items.len();
                self.notify(match kept {
                    0 => format!("Cleared {n} clip{}.", if n == 1 { "" } else { "s" }),
                    _ => format!("Cleared {n} clip{} – {kept} starred kept.", if n == 1 { "" } else { "s" }),
                });
            }
            Ok(r) => self.notify(r.error.unwrap_or_else(|| "Couldn't clear the history.".into())),
            Err(e) => self.notify(format!("Couldn't clear the history: {e}")),
        }
    }

    /// The "Clear history?" question, under the header.
    fn clear_bar(&mut self, ui: &mut egui::Ui) {
        if !self.confirm_clear || self.settings.is_some() {
            return;
        }
        let (n, kept) = (self.clearable(), self.items.len() - self.clearable());
        let text = if n == 0 {
            format!("Only starred clips are left. Remove {}?", if kept == 1 { "it" } else { "them" })
        } else {
            format!("Clear {n} clip{} from your history?{}", if n == 1 { "" } else { "s" }, if kept > 0 { format!(" {kept} starred stay.") } else { String::new() })
        };
        egui::Frame::NONE
            .fill(rgba(pal().danger, 30))
            .stroke(Stroke::new(1.0, rgba(pal().danger, 150)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new(text).size(13.0).color(rgb(pal().text)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if danger_button(ui, if n == 0 { "Remove" } else { "Clear" }).on_hover_text("Enter").clicked() {
                            self.clear_history(n == 0);
                        }
                        if n > 0 && kept > 0 && chip(ui, "Starred too", false).on_hover_text("Also remove the starred clips").clicked() {
                            self.clear_history(true);
                        }
                        if chip(ui, "Cancel", false).on_hover_text("Esc").clicked() {
                            self.confirm_clear = false;
                        }
                    });
                });
            });
        ui.add_space(8.0);
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if self.settings.is_some() {
            self.settings_keys(ctx);
            return;
        }
        if self.confirm_clear {
            let (yes, no) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
            if yes {
                let only_starred = self.clearable() == 0;
                self.clear_history(only_starred);
            } else if no {
                self.confirm_clear = false;
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::D)) {
            self.ask_clear();
            return;
        }
        let n = self.filtered.len();
        let mut action: Option<(usize, bool)> = None;
        let mut close = false;
        // NB: never call other `ctx` methods inside `input_mut` – it holds the
        // context's write lock, and re-locking it deadlocks the UI thread.
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                close = true;
            }
            let mut mv = |d: isize| {
                if n > 0 {
                    self.sel = (self.sel as isize + d).clamp(0, n as isize - 1) as usize;
                    self.scroll_to_sel = true;
                }
            };
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) || i.consume_key(Modifiers::CTRL, Key::N) {
                mv(1);
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) || i.consume_key(Modifiers::CTRL, Key::K) {
                mv(-1);
            }
            if i.consume_key(Modifiers::NONE, Key::PageDown) {
                mv(8);
            }
            if i.consume_key(Modifiers::NONE, Key::PageUp) {
                mv(-8);
            }
            if i.consume_key(Modifiers::SHIFT, Key::Enter) {
                action = Some((self.sel, false));
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                action = Some((self.sel, true));
            }
            let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            for (d, k) in digits.iter().enumerate() {
                if i.consume_key(Modifiers::ALT, *k) || i.consume_key(Modifiers::COMMAND, *k) {
                    action = Some((d, true));
                }
            }
        });
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab)) {
            self.pinned_only = !self.pinned_only;
            self.refilter();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::P)) {
            self.toggle_pin();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::D) || i.consume_key(Modifiers::SHIFT, Key::Delete)) {
            self.delete();
        }
        if let Some((pos, paste)) = action {
            self.choose(ctx, pos, paste);
        }
    }


    // ---------------------------------------------------------------- settings

    fn settings_keys(&mut self, ctx: &egui::Context) {
        let recording = self.settings.as_ref().and_then(|s| s.editors.iter().position(|e| e.recording));
        if let Some(idx) = recording {
            // Capture the next key press (events are read, not consumed under lock).
            let events = ctx.input(|i| i.events.clone());
            for ev in events {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                    let Some(st) = self.settings.as_mut().map(|s| &mut s.editors[idx]) else { return };
                    if key == Key::Escape {
                        st.recording = false;
                        return;
                    }
                    let Some(name) = key_name(key) else {
                        st.status = Some((false, format!("{} can't be used – pick a letter, digit, F-key or Space.", key.name())));
                        continue;
                    };
                    if modifiers.ctrl || modifiers.alt || modifiers.shift || modifiers.mac_cmd {
                        if cfg!(target_os = "macos") {
                            st.mods[0] = modifiers.mac_cmd;
                        }
                        st.mods[1] = modifiers.ctrl;
                        st.mods[2] = modifiers.alt;
                        st.mods[3] = modifiers.shift;
                    }
                    st.key = name;
                    st.recording = false;
                    st.status = None;
                    return;
                }
            }
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.settings = None;
        }
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui, height: f32) {
        let pinned = self.pinned;
        let mut toggle_pin = false;
        let mut pick_theme: Option<&'static str> = None;
        let upd = self.update.clone();
        let ctx = ui.ctx().clone();
        let Some(st) = self.settings.as_mut() else { return };
        let section = |ui: &mut egui::Ui, title: &str, sub: &str| {
            ui.label(egui::RichText::new(title).size(15.0).color(rgb(pal().text)));
            ui.add_space(2.0);
            ui.label(egui::RichText::new(sub).size(12.0).color(rgb(pal().muted)));
            ui.add_space(8.0);
        };
        let card = egui::Frame::NONE
            .fill(rgb(pal().surface))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(16, 12));

        ui.allocate_ui(Vec2::new(ui.available_width(), height), |ui| {
            ui.set_min_height(height);
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 5.0);
            let [picker, wheel] = &mut st.editors;
            let wheel_sound = &mut st.wheel_sound;
            let wheel_items = &mut st.wheel_items;
            let bulk = &mut st.bulk;
            let check_updates = &mut st.check_updates;
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(ui, "Appearance", "Colours for this window and the clip wheel.");
                pick_theme = theme_grid(ui);
            });
            ui.add_space(8.0);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(ui, "Open Clippy", "Global shortcut for this window.");
                shortcut_editor(ui, picker, hotkey::Shortcut::Picker);
            });
            ui.add_space(8.0);
            {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section(
                        ui,
                        "Clip wheel",
                        "Hold the modifier and tap the key: a wheel of your latest clips appears at the cursor. Scroll, then release to paste.",
                    );
                    shortcut_editor(ui, wheel, hotkey::Shortcut::Wheel);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if switch(ui, *wheel_sound).clicked() {
                            *wheel_sound = !*wheel_sound;
                            let mut cfg = Config::load();
                            cfg.wheel_sound = *wheel_sound;
                            let _ = cfg.save();
                            if *wheel_sound {
                                // preview: a little run up the wheel
                                std::thread::spawn(|| {
                                    let s = crate::sound::Sound::start(true);
                                    for i in 0..4 {
                                        s.play(crate::sound::Cue::Tick(i, 10));
                                        std::thread::sleep(Duration::from_millis(90));
                                    }
                                    s.finish();
                                });
                            }
                        }
                        ui.label(egui::RichText::new(if *wheel_sound { "Tick sound as the selection moves" } else { "Silent" }).size(13.0));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let slider = ui.add(egui::Slider::new(wheel_items, crate::config::WHEEL_MIN..=crate::config::WHEEL_MAX).show_value(false));
                        // save once the drag ends (or on a keyboard / click change), not on every frame
                        if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                            let mut cfg = Config::load();
                            cfg.wheel_items = *wheel_items;
                            let _ = cfg.save();
                        }
                        ui.label(egui::RichText::new(format!("Show the latest {} clips on the wheel", *wheel_items)).size(13.0));
                    });
                });
                ui.add_space(8.0);
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    section(
                        ui,
                        "Paste all",
                        "Middle-click the Clippy logo in the clip wheel to paste every clip on the wheel at once, oldest first, with this between them.",
                    );
                    bulk_editor(ui, bulk);
                });
            }
            ui.add_space(8.0);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(
                    ui,
                    "Pin window",
                    "Keep Clippy open and on top of other windows as a live reference. Click any clip to copy it, then paste wherever you are.",
                );
                ui.horizontal(|ui| {
                    if switch(ui, pinned).clicked() {
                        toggle_pin = true;
                    }
                    ui.label(egui::RichText::new(if pinned { "Pinned – stays on top" } else { "Off – closes after you pick a clip" }).size(13.0));
                });
            });
            ui.add_space(8.0);
            card.show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(
                    ui,
                    "Updates",
                    &format!("Clippy {} · {}", update::VERSION, update::channel().describe()),
                );
                ui.horizontal(|ui| {
                    if switch(ui, *check_updates).clicked() {
                        *check_updates = !*check_updates;
                        let mut cfg = Config::load();
                        cfg.check_updates = *check_updates;
                        let _ = cfg.save();
                    }
                    ui.label(egui::RichText::new(if *check_updates { "Check for new versions when Clippy opens" } else { "Don't check automatically" }).size(13.0));
                });
                ui.add_space(6.0);
                let state = upd.lock().unwrap().clone();
                ui.horizontal(|ui| {
                    match &state {
                        UpdateUi::Available(r) => {
                            if primary_button(ui, &format!("Upgrade to {}", r.version)).clicked() {
                                start_upgrade(&ctx, &upd, r.clone());
                            }
                            if chip(ui, "What's new", false).clicked() {
                                open_url(&r.url);
                            }
                        }
                        UpdateUi::Checking | UpdateUi::Working(_) => {
                            ui.add(egui::Spinner::new().size(16.0).color(rgb(pal().accent)));
                        }
                        _ => {
                            if primary_button(ui, "Check for updates").clicked() {
                                start_update_check(&ctx, &upd, true);
                            }
                        }
                    }
                    let (msg, col) = match &state {
                        UpdateUi::Idle | UpdateUi::Available(_) => (String::new(), pal().muted),
                        UpdateUi::Checking => ("Checking…".into(), pal().muted),
                        UpdateUi::UpToDate => (format!("You're on the latest version ({}).", update::VERSION), pal().accent),
                        UpdateUi::CheckFailed => ("Couldn't check right now – try again later.".into(), pal().muted),
                        UpdateUi::Working(m) | UpdateUi::Done(m) => (m.clone(), pal().accent),
                        UpdateUi::Failed(m) => (format!("Couldn't upgrade: {m}"), pal().star),
                    };
                    if !msg.is_empty() {
                        ui.add(egui::Label::new(egui::RichText::new(msg).size(12.5).color(rgb(col))).wrap());
                    }
                });
            });
            if std::env::var_os("CLIPPY_SCROLL_END").is_some() {
                ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
            }
            });
        });
        if toggle_pin {
            self.toggle_window_pin(ui.ctx());
        }
        if let Some(id) = pick_theme {
            self.set_theme(ui.ctx(), id);
        }
    }

    /// Switch themes now, and remember the choice (the wheel reads it when it opens).
    fn set_theme(&mut self, ctx: &egui::Context, id: &str) {
        brand::set_theme(id);
        apply_theme(ctx);
        self.logo = themed_logo(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(Arc::new(window_icon()))));
        let mut cfg = Config::load();
        cfg.theme = id.to_string();
        if let Err(e) = cfg.save() {
            self.notify(format!("Couldn't save the theme: {e}"));
        }
        // the launcher / Start menu icon too (writes files, runs tools: off the UI thread)
        std::thread::spawn(crate::install::apply_theme_icons);
    }

    // ---------------------------------------------------------------- drawing

    fn header(&mut self, ui: &mut egui::Ui) {
        let rect = ui.allocate_space(Vec2::new(ui.available_width(), 34.0)).1;
        // The whole header is a drag handle for moving the (undecorated) window.
        let drag = ui.interact(rect.expand(8.0), ui.scope_id().with("drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        let p = ui.painter();
        let logo_rect = Rect::from_min_size(rect.left_center() - Vec2::new(0.0, 14.0), Vec2::splat(28.0));
        p.image(self.logo.id(), logo_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        // the wordmark: Bricolage Grotesque SemiBold, tracked in a little
        let mut job = LayoutJob::single_section(
            brand::NAME.to_string(),
            TextFormat {
                font_id: FontId::new(22.0, egui::FontFamily::Name(crate::fonts::WORDMARK.into())),
                color: rgb(pal().text),
                extra_letter_spacing: -0.35,
                ..Default::default()
            },
        );
        job.wrap.max_rows = 1;
        let g = p.layout_job(job);
        let wm = Rect::from_min_size(Pos2::new(logo_rect.right() + 9.0, rect.center().y - g.size().y / 2.0 - 1.0), g.size());
        p.galley(wm.min, g, rgb(pal().text));
        p.text(
            Pos2::new(wm.right() + 10.0, rect.center().y + 2.0),
            Align2::LEFT_CENTER,
            brand::TAGLINE,
            FontId::proportional(12.0),
            rgb(pal().muted),
        );
        // segmented All | Pinned chip
        let labels = [("All", !self.pinned_only), ("Starred", self.pinned_only)];
        // window buttons: settings · pin · close
        let btn = |i: f32| Rect::from_center_size(Pos2::new(rect.right() - 12.0 - i * 30.0, rect.center().y), Vec2::splat(26.0));
        let close = icon_button(ui, btn(0.0), "close", false, |p, c, col| {
            let d = 4.5;
            p.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], Stroke::new(1.8, col));
            p.line_segment([c + Vec2::new(-d, d), c + Vec2::new(d, -d)], Stroke::new(1.8, col));
        })
        .on_hover_text("Close (Esc)");
        if close.clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let pin = icon_button(ui, btn(1.0), "pin", self.pinned, thumbtack).on_hover_text(if self.pinned {
            "Unpin: close after picking a clip"
        } else {
            "Pin: keep Clippy open on top – click a clip to copy it"
        });
        if pin.clicked() {
            self.toggle_window_pin(ui.ctx());
        }
        let gear_r = btn(2.0);
        let settings = icon_button(ui, gear_r, "settings", self.settings.is_some(), gear).on_hover_text("Settings");
        if settings.clicked() {
            self.settings = match self.settings {
                Some(_) => None,
                None => Some(Settings::load()),
            };
        }
        let heart = icon_button(ui, btn(3.0), "sponsor", false, heart_coin).on_hover_text("Support Clippy");
        // a small menu under the heart: two ways to chip in, each opens in the browser
        egui::Popup::menu(&heart).align(egui::RectAlign::BOTTOM_END).show(|ui| {
            ui.set_min_width(200.0);
            if ui.button("Buy me a coffee").clicked() {
                open_url(brand::COFFEE_URL);
            }
            if ui.button("Become a GitHub sponsor").clicked() {
                open_url(brand::SPONSOR_URL);
            }
        });
        if self.settings.is_some() {
            return;
        }
        let trash_r = btn(4.0);
        let clear = icon_button(ui, trash_r, "clear", self.confirm_clear, trash_can)
            .on_hover_text(format!("Clear history ({}+Shift+D) – starred clips stay", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" }));
        if clear.clicked() {
            if self.confirm_clear {
                self.confirm_clear = false;
            } else {
                self.ask_clear();
            }
        }
        let mut x = trash_r.left() - 10.0;
        for (label, active) in labels.iter().rev() {
            let pinned_chip = *label == "Starred";
            let w = 22.0 + 7.0 * label.chars().count() as f32 + if pinned_chip { 12.0 } else { 0.0 };
            let r = Rect::from_min_size(Pos2::new(x - w, rect.center().y - 12.0), Vec2::new(w, 24.0));
            x -= w + 4.0;
            let resp = ui.interact(r, ui.scope_id().with(label), Sense::click());
            let p = ui.painter();
            if *active {
                p.rect_filled(r, CornerRadius::same(12), rgb(pal().primary));
            } else if resp.hovered() {
                p.rect_filled(r, CornerRadius::same(12), rgb(pal().surface_hi));
            }
            let fg = if *active { rgb(pal().on_primary) } else { rgb(pal().muted) };
            if pinned_chip {
                star(p, Pos2::new(r.left() + 14.0, r.center().y), 5.5, if *active { rgb(pal().on_primary) } else { rgb(pal().star) });
                p.text(Pos2::new(r.center().x + 6.0, r.center().y), Align2::CENTER_CENTER, label, FontId::proportional(12.5), fg);
            } else {
                p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.5), fg);
            }
            if resp.clicked() && !*active {
                self.pinned_only = !self.pinned_only;
                self.refilter();
            }
        }
    }

    fn search(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::NONE
            .fill(rgb(pal().surface))
            .corner_radius(CornerRadius::same(10))
            .stroke(Stroke::new(1.5, rgba(pal().primary, 200)))
            .inner_margin(Margin::symmetric(12, 9));
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::new(18.0, 20.0), Sense::hover());
                magnifier(ui.painter(), icon.center(), rgb(pal().accent));
                let hint = egui::RichText::new("Type to search your clipboard…").color(rgb(pal().muted));
                let te = egui::TextEdit::singleline(&mut self.query)
                    .hint_text(hint)
                    .frame(egui::Frame::NONE)
                    .font(FontId::proportional(16.0))
                    .desired_width(ui.available_width() - 70.0);
                let resp = ui.add(te);
                if !resp.has_focus() {
                    resp.request_focus();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let n = self.filtered.len();
                    ui.label(egui::RichText::new(format!("{n} clip{}", if n == 1 { "" } else { "s" })).size(12.0).color(rgb(pal().muted)));
                });
            });
        });
    }

    fn list(&mut self, ui: &mut egui::Ui, height: f32) {
        if self.filtered.is_empty() {
            let r = ui.allocate_space(Vec2::new(ui.available_width(), height)).1;
            let p = ui.painter();
            let (title, sub) = if self.items.is_empty() {
                ("Nothing here yet", "Copy something – it will show up here instantly.")
            } else if self.pinned_only {
                ("No starred clips", "Press Ctrl+P on a clip to star it – starred clips are kept forever.")
            } else {
                ("No matches", "Try fewer or different words.")
            };
            p.text(r.center() - Vec2::new(0.0, 12.0), Align2::CENTER_CENTER, title, FontId::proportional(17.0), rgb(pal().text));
            p.text(r.center() + Vec2::new(0.0, 14.0), Align2::CENTER_CENTER, sub, FontId::proportional(13.0), rgb(pal().muted));
            return;
        }
        let mut clicked: Option<(usize, bool)> = None;
        let scroll_to = std::mem::take(&mut self.scroll_to_sel).then_some(self.sel);
        egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_H, self.filtered.len(), |ui, range| {
                for pos in range {
                    let item = &self.items[self.filtered[pos]];
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
                    if scroll_to == Some(pos) {
                        resp.scroll_to_me(None);
                    }
                    if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                        self.sel = pos;
                    }
                    if resp.clicked() {
                        clicked = Some((pos, true));
                    }
                    let p = ui.painter_at(rect);
                    let selected = pos == self.sel;
                    let row = rect.shrink2(Vec2::new(2.0, 2.0));
                    let flashing = self.flash.is_some_and(|(id, t)| id == item.entry.id && t.elapsed() < Duration::from_millis(600));
                    if flashing {
                        p.rect_filled(row, CornerRadius::same(8), rgba(pal().accent, 90));
                    } else if selected {
                        p.rect_filled(row, CornerRadius::same(8), rgb(pal().surface_hi));
                        p.rect_filled(
                            Rect::from_min_size(row.left_top() + Vec2::new(0.0, 7.0), Vec2::new(3.0, row.height() - 14.0)),
                            CornerRadius::same(2),
                            rgb(pal().accent),
                        );
                    }
                    // quick-pick number
                    let mut x = row.left() + 14.0;
                    if pos < 9 {
                        p.text(
                            Pos2::new(x, row.center().y),
                            Align2::LEFT_CENTER,
                            format!("{}", pos + 1),
                            FontId::monospace(12.0),
                            if selected { rgb(pal().accent) } else { rgba(pal().muted, 150) },
                        );
                    }
                    x += 20.0;
                    // real-file tag: [📎 FILE]
                    if let Some((missing, tag)) = &item.file {
                        let col = if *missing { rgba(pal().muted, 200) } else { rgb(pal().accent) };
                        let g = p.layout_no_wrap(tag.clone(), FontId::proportional(10.0), rgb(pal().bg));
                        let pill = Rect::from_min_size(Pos2::new(x, row.center().y - 9.0), Vec2::new(g.size().x + 28.0, 18.0));
                        p.rect_filled(pill, CornerRadius::same(9), col);
                        paperclip(&p, Pos2::new(pill.left() + 10.5, pill.center().y), 15.0, rgb(pal().bg));
                        p.galley(Pos2::new(pill.left() + 20.0, pill.center().y - g.size().y / 2.0), g, rgb(pal().bg));
                        x = pill.right() + 9.0;
                    }
                    // right side: pin + age
                    let mut right = row.right() - 12.0;
                    let age = p.text(Pos2::new(right, row.center().y), Align2::RIGHT_CENTER, ago(item.entry.ts), FontId::proportional(12.0), rgb(pal().muted));
                    right = age.left() - 8.0;
                    if item.entry.pinned {
                        star(&p, Pos2::new(right - 6.0, row.center().y), 6.5, rgb(pal().star));
                        right -= 20.0;
                    }
                    if item.lines > 1 {
                        let r = p.text(Pos2::new(right, row.center().y), Align2::RIGHT_CENTER, format!("{} lines", item.lines), FontId::proportional(11.0), rgba(pal().muted, 170));
                        right = r.left() - 8.0;
                    }
                    // preview text, elided
                    let is_img = item.entry.kind == Kind::Image;
                    let gone = item.file.as_ref().is_some_and(|(m, _)| *m);
                    let mut job = LayoutJob::single_section(
                        item.line.clone(),
                        TextFormat {
                            font_id: if is_img { FontId::proportional(14.0) } else { FontId::monospace(13.0) },
                            color: if gone { rgb(pal().muted) } else if is_img { rgb(pal().accent) } else { rgb(pal().text) },
                            ..Default::default()
                        },
                    );
                    job.wrap.max_width = (right - x).max(10.0);
                    job.wrap.max_rows = 1;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    let galley = p.layout_job(job);
                    let y = row.center().y - galley.size().y / 2.0;
                    p.galley(Pos2::new(x, y), galley, rgb(pal().text));
                }
            });
        if let Some((pos, paste)) = clicked {
            self.choose(ui.ctx(), pos, paste);
        }
    }

    /// Height the preview needs: details line + the text rows it will show
    /// (at least two, at most five), or room for an image thumbnail.
    fn preview_height(&self, text_w: f32) -> f32 {
        // frame margins (20) + the 20 px the caller trims + details line (16) + gap (6)
        const CHROME: f32 = 20.0 + 20.0 + 16.0 + 6.0 - 14.0;
        const ROW: f32 = 16.0;
        let Some(item) = self.selected() else { return CHROME + 2.0 * ROW };
        let rows = match item.entry.kind {
            Kind::Image => return 118.0,
            _ => {
                let per_row = (text_w / 7.6).max(20.0) as usize; // monospace 12.5 px
                item.entry.text.lines().take(5).map(|l| l.chars().count().div_ceil(per_row).max(1)).sum::<usize>()
            }
        };
        CHROME + rows.clamp(2, 5) as f32 * ROW
    }

    fn preview(&mut self, ui: &mut egui::Ui, height: f32) {
        let ctx = ui.ctx().clone();
        let frame = egui::Frame::NONE
            .fill(rgb(pal().surface))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10));
        let item = self.selected().map(|i| (i.entry.clone(), i.lines));
        frame.show(ui, |ui| {
            ui.set_min_size(Vec2::new(ui.available_width(), height - 20.0));
            ui.set_max_height(height - 20.0);
            let Some((e, lines)) = item else { return };
            let meta = match e.kind {
                Kind::Files => format!("{} · {} ago", crate::fileclip::describe(&crate::fileclip::paths_of(&e.text)), ago(e.ts)),
                Kind::Text => format!(
                    "{} chars · {} line{} · {} ago{}",
                    e.text.chars().count(),
                    lines,
                    if lines == 1 { "" } else { "s" },
                    ago(e.ts),
                    if e.size > e.text.len() { " · preview truncated" } else { "" }
                ),
                Kind::Image => {
                    let (w, h) = e.image.as_ref().map(|i| (i.w, i.h)).unwrap_or_default();
                    format!("image · {w}×{h} · {} KB · {} ago", e.size / 1024, ago(e.ts))
                }
            };
            ui.label(egui::RichText::new(meta).size(11.5).color(rgb(pal().muted)));
            ui.add_space(6.0);
            match e.kind {
                Kind::Files => {
                    let text: String = e.text.lines().take(5).collect::<Vec<_>>().join("\n");
                    let mut job = LayoutJob::single_section(
                        text,
                        TextFormat { font_id: FontId::monospace(12.5), color: rgb(pal().text), ..Default::default() },
                    );
                    job.wrap.max_width = ui.available_width();
                    job.wrap.max_rows = 5;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    ui.label(job);
                }
                Kind::Text => {
                    let text: String = e.text.lines().take(5).collect::<Vec<_>>().join("\n");
                    let mut job = LayoutJob::single_section(
                        text,
                        TextFormat { font_id: FontId::monospace(12.5), color: rgb(pal().text), ..Default::default() },
                    );
                    job.wrap.max_width = ui.available_width();
                    job.wrap.max_rows = 5;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    ui.label(job);
                }
                Kind::Image => {
                    if self.image_tex.as_ref().map(|(id, _)| *id) != Some(e.id) {
                        self.image_tex = e.image.as_ref().and_then(store::load_image).map(|(w, h, px)| {
                            (e.id, ctx.load_texture("preview", egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px), TextureOptions::LINEAR))
                        });
                    }
                    if let Some((_, tex)) = &self.image_tex {
                        ui.add(egui::Image::new(tex).max_size(ui.available_size()).corner_radius(6));
                    }
                }
            }
        });
    }

    fn footer(&self, ui: &mut egui::Ui) {
        let rect = ui.allocate_space(Vec2::new(ui.available_width(), 22.0)).1;
        let p = ui.painter();
        let m = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let alt = if cfg!(target_os = "macos") { "⌘" } else { "Alt+" };
        let hints: Vec<(String, &str)> = if self.settings.is_some() {
            vec![("Esc".to_string(), "back to clips")]
        } else if self.pinned || self.stay {
            vec![
                ("Click".to_string(), "copy"),
                ("Enter".to_string(), "copy"),
                (format!("{alt}1-9"), "quick copy"),
                (format!("{m}P"), "star"),
                (format!("{m}D"), "delete"),
                ("Tab".to_string(), "starred"),
            ]
        } else {
            vec![
                ("Enter".to_string(), "paste"),
                ("Shift+Enter".to_string(), "copy"),
                (format!("{alt}1-9"), "quick"),
                (format!("{m}P"), "star"),
                (format!("{m}D"), "delete"),
                ("Tab".to_string(), "starred"),
                ("Esc".to_string(), "close"),
            ]
        };
        // measure first, then spread the hints over the full width so the
        // last one ends on the right margin, mirroring the left one
        let laid: Vec<_> = hints
            .into_iter()
            .map(|(key, what)| {
                let k = p.layout_no_wrap(key, FontId::monospace(11.0), rgb(pal().text));
                let w = p.layout_no_wrap(what.to_string(), FontId::proportional(11.5), rgb(pal().muted));
                (k, w)
            })
            .collect();
        let width = |(k, w): &(std::sync::Arc<egui::Galley>, std::sync::Arc<egui::Galley>)| k.size().x + 10.0 + 5.0 + w.size().x;
        let total: f32 = laid.iter().map(width).sum();
        let gap = if laid.len() > 3 { ((rect.width() - total) / (laid.len() - 1) as f32).clamp(10.0, 24.0) } else { 12.0 };
        let mut x = rect.left();
        for item in laid {
            let w = width(&item);
            let (k, what) = item;
            let cap = Rect::from_min_size(Pos2::new(x, rect.center().y - 9.0), Vec2::new(k.size().x + 10.0, 18.0));
            p.rect_filled(cap, CornerRadius::same(5), rgb(pal().surface_hi));
            p.galley(Pos2::new(cap.left() + 5.0, cap.center().y - k.size().y / 2.0), k, rgb(pal().text));
            p.galley(Pos2::new(cap.right() + 5.0, rect.center().y - what.size().y / 2.0), what, rgb(pal().muted));
            x += w + gap;
        }
        if let Some((msg, at)) = &self.toast {
            if at.elapsed() < Duration::from_millis(2500) {
                // the toast covers the hints on the right with a branded pill
                let g = p.layout_no_wrap(format!("✓  {msg}"), FontId::proportional(12.0), rgb(pal().on_accent));
                let pill = Rect::from_min_size(
                    Pos2::new(rect.right() - g.size().x - 20.0, rect.center().y - 11.0),
                    Vec2::new(g.size().x + 20.0, 22.0),
                );
                p.rect_filled(pill.expand(4.0), CornerRadius::same(13), rgb(pal().bg));
                p.rect_filled(pill, CornerRadius::same(11), rgb(pal().accent));
                p.galley(Pos2::new(pill.left() + 10.0, pill.center().y - g.size().y / 2.0), g, Color32::WHITE);
            }
        }
    }
}

impl eframe::App for Picker {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if (10..13).contains(&self.frames) && std::env::var_os("CLIPPY_DEBUG").is_some() {
            eprintln!("clippy: frame {} repaint causes: {:?}", self.frames, ctx.repaint_causes());
        }
        if self.frames == 1 && std::env::var_os("CLIPPY_DEBUG").is_some() {
            eprintln!("clippy: first frame after {:?}", crate::START.get().map(|t| t.elapsed()));
        }

        // X11 window managers ignore "keep above" requests sent before the window
        // is mapped (which is when winit sends them) – re-assert once it's up.
        if self.pinned && matches!(self.frames, 2 | 10) {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }
        self.take_incoming();
        self.handle_keys(&ctx);

        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, rgb(pal().bg));
        // brand accent: a thin violet→teal bar along the top edge
        let bar = Rect::from_min_size(full.left_top(), Vec2::new(full.width(), 3.0));
        let half = bar.width() / 2.0;
        ui.painter().rect_filled(Rect::from_min_size(bar.min, Vec2::new(half, 3.0)), CornerRadius::ZERO, rgb(pal().primary));
        ui.painter().rect_filled(Rect::from_min_size(bar.min + Vec2::new(half, 0.0), Vec2::new(half, 3.0)), CornerRadius::ZERO, rgb(pal().accent));
        ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, rgba(pal().primary, 110)), StrokeKind::Inside);

        egui::Frame::NONE.inner_margin(Margin { left: 16, right: 16, top: 14, bottom: 10 }).show(ui, |ui| {
            self.header(ui);
            ui.add_space(10.0);
            self.update_bar(ui);
            self.clear_bar(ui);
            if self.settings.is_some() {
                let h = ui.available_height() - 22.0 - 8.0;
                self.settings_panel(ui, h);
            } else {
                self.search(ui);
                if self.last_query.as_deref() != Some(self.query.as_str()) {
                    self.refilter();
                }
                ui.add_space(8.0);
                // sized to what the selected clip shows (eased, so the list
                // doesn't jump while arrowing through clips)
                let target = self.preview_height(ui.available_width() - 24.0);
                let preview_h = ui.ctx().animate_value_with_time(ui.scope_id().with("preview-h"), target, 0.12);
                let list_h = ui.available_height() - preview_h - 22.0 - 16.0;
                self.list(ui, list_h);
                ui.add_space(8.0);
                self.preview(ui, preview_h);
            }
            ui.add_space(8.0);
            self.footer(ui);
        });

        // Debug/README helper: CLIPPY_SCREENSHOT=/path.png clippy show
        // (CLIPPY_DEBUG_SEL=n selects row n first)
        if self.frames == 1 {
            if let Some(n) = std::env::var("CLIPPY_DEBUG_SEL").ok().and_then(|v| v.parse::<usize>().ok()) {
                self.sel = n.saturating_sub(1).min(self.filtered.len().saturating_sub(1));
            }
            // CLIPPY_DEBUG_THEME=id switches themes the way the Settings tiles do
            if let Ok(id) = std::env::var("CLIPPY_DEBUG_THEME") {
                self.set_theme(&ctx, &id);
            }
            // CLIPPY_DEBUG_CLEAR=ask shows the "Clear history?" bar, =yes clears
            match std::env::var("CLIPPY_DEBUG_CLEAR").as_deref() {
                Ok("ask") => self.ask_clear(),
                Ok("yes") => self.clear_history(false),
                Ok("all") => self.clear_history(true),
                _ => {}
            }
        }
        let shot_after = std::env::var("CLIPPY_SCREENSHOT_AFTER_MS").ok().and_then(|v| v.parse::<u64>().ok());
        let shot_due = match shot_after {
            None => self.frames == 3,
            Some(ms) => crate::START.get().is_some_and(|t| t.elapsed() >= Duration::from_millis(ms)),
        };
        if shot_after.is_some() && !shot_due {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if shot_due && !self.shot_taken {
            self.shot_taken = true;
            if let Some(path) = std::env::var_os("CLIPPY_SCREENSHOT") {
                ctx.request_screenshot(move |img| {
                    let [w, h] = img.resolution();
                    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    let _ = image::save_buffer(&path, &raw, w as u32, h as u32, image::ColorType::Rgba8);
                    std::process::exit(0);
                });
            }
        }
        if self.frames < 5 {
            ctx.request_repaint();
        }
        // keep animating while a toast / flash is visible
        if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(2600))
            || self.flash.is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(700))
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let _ = Duration::ZERO;
    }
}
