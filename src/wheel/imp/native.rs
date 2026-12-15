//! The clip wheel on Windows and macOS. Same wheel, same drawing and the
//! same CPU rasteriser as on Linux; only the window differs: a small
//! borderless, transparent, always-on-top window just around the wheel
//! (`win` / `mac`), fed premultiplied BGRA pixels.
//!
//! The wheel's modifier (Alt / Option) is read from the system's live key
//! state every frame, so letting go of it is noticed even if the wheel never
//! got keyboard focus.

use super::*;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
use mac as os;
#[cfg(windows)]
use win as os;

/// Pointer and key input, in canvas-local points.
#[derive(Debug, Clone, Copy)]
pub(super) enum Input {
    Move(Pos2),
    /// One notch: +1 = down / towards the user (next clip), -1 = up.
    Scroll(i32),
    Down(Btn, Pos2),
    #[allow(dead_code)]
    Up(Btn, Pos2),
    Key(K),
    /// Another window took the focus away (a click elsewhere, Alt+Tab…).
    FocusLost,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Btn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum K {
    Esc,
    Commit,
    Next,
    Prev,
    /// 1..9 → 0..8, 0 → 9
    Slot(usize),
}

/// The pointer and the usable part of the monitor it is on.
pub(super) struct Screen {
    /// Pointer, in points from the top-left of `area`.
    pub cursor: Pos2,
    /// Size of the usable area (without taskbar / menu bar / Dock), in points.
    pub area: Vec2,
    /// Device pixels per point.
    pub scale: f32,
    /// Platform data to place the window.
    pub origin: os::Origin,
}

/// Modifiers of a shortcut spec (`alt+backquote` → [Alt]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mod {
    Alt,
    Ctrl,
    Shift,
    Super,
}

fn modifiers(spec: &str) -> Vec<Mod> {
    spec.split('+')
        .filter_map(|p| match p.trim() {
            "alt" | "option" => Some(Mod::Alt),
            "ctrl" | "control" => Some(Mod::Ctrl),
            "shift" => Some(Mod::Shift),
            "super" | "cmd" | "meta" | "win" => Some(Mod::Super),
            _ => None,
        })
        .collect()
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Single instance: a second trigger while the wheel is up is ignored.
    let sock = config::runtime_path("clippy-wheel.sock");
    if crate::sys::UnixStream::connect(&sock).is_ok() {
        return Ok(());
    }
    let _guard = crate::sys::bind_private(&sock).ok();
    let debug = std::env::var_os("CLIPPY_DEBUG").is_some();
    let dump = std::env::var_os("CLIPPY_WHEEL_DUMP");

    crate::ensure_daemon();
    let entries = ipc::request(&Request::List { preview_bytes: Some(2048) })?.entries.unwrap_or_default();
    let cfg = Config::load();
    crate::brand::set_theme(&cfg.theme);
    let mods = modifiers(&cfg.wheel_hotkey);
    // Already let go (or a shortcut without modifiers): click-to-paste.
    let sticky = mods.is_empty() || !os::held(&mods) || dump.is_some();

    let sound = crate::sound::Sound::start(cfg.wheel_sound && dump.is_none());
    let mut wheel = Wheel {
        clips: clips(entries),
        sel: 0,
        phase: Phase::Opening,
        phase_start: Instant::now(),
        spin: 0.0,
        sticky,
        trash_held: false,
        trash: None,
        bulk: None,
        bulk_commit: false,
        sep: (cfg.bulk_separator(), cfg.bulk_separator_name()),
        logo: None,
        thumb: None,
        lay: Layout { canvas: Rect::NOTHING, center: Pos2::ZERO, cursor: Pos2::ZERO, card: Rect::NOTHING },
    };
    // Start on the previous clip (item 2): the newest is already on the clipboard.
    if wheel.clips.len() > 1 {
        wheel.sel = 1;
    }

    let ctx = egui::Context::default();
    let sample: String = wheel.clips.iter().map(|c| format!("{}{}", c.label, c.preview)).collect();
    crate::fonts::install_for(&ctx, &sample);
    ctx.set_visuals(if crate::brand::pal().dark { egui::Visuals::dark() } else { egui::Visuals::light() });

    // Lay out once, against the monitor under the pointer.
    let mut screen = os::probe();
    // render tests: CLIPPY_DEBUG_SCALE=2 draws as on a 2x (Retina / 200%) screen
    if let Some(v) = std::env::var("CLIPPY_DEBUG_SCALE").ok().and_then(|v| v.parse::<f32>().ok()) {
        screen.scale = v.clamp(1.0, 4.0);
    }
    let area = Rect::from_min_size(Pos2::ZERO, screen.area);
    wheel.lay = layout(screen.cursor, area, area);
    let scale = screen.scale;
    let (cw, ch) = (wheel.lay.canvas.width(), wheel.lay.canvas.height());
    let (pw, ph) = ((cw * scale).round() as usize, (ch * scale).round() as usize);
    let mut win = os::Window::open(&screen, wheel.lay.canvas, pw, ph)?;
    let mut raster = Raster::scaled(pw, ph, scale);
    if debug {
        eprintln!(
            "clippy wheel: cursor {:?} in {:?} at {scale}x, canvas {:?}, opened after {:?}",
            screen.cursor,
            screen.area,
            wheel.lay.canvas,
            crate::START.get().map(|t| t.elapsed())
        );
    }

    let mut mod_down = !wheel.sticky;
    let mut pending: Option<Outcome> = None;
    let mut last_sel = wheel.sel;
    let mut dirty = true;
    let started = Instant::now();
    let mut inputs = Vec::new();
    wheel.phase_start = Instant::now();

    let result: Option<Outcome> = loop {
        // ---- input
        inputs.clear();
        win.poll(&mut inputs);
        if dump.is_some() {
            inputs.clear(); // render test: nothing may close it early
        }
        if !wheel.sticky && mod_down && !os::held(&mods) {
            mod_down = false;
            if matches!(wheel.phase, Phase::Opening | Phase::Open) {
                wheel.phase = Phase::Closing { commit: !wheel.clips.is_empty() };
                wheel.phase_start = Instant::now();
            }
        }
        if matches!(wheel.phase, Phase::Opening | Phase::Open) && dump.is_none() && win.clicked_outside() {
            wheel.phase = Phase::Closing { commit: false }; // never trap the user
            wheel.phase_start = Instant::now();
        }
        for &ev in &inputs {
            if wheel.phase == Phase::Waiting {
                if let Input::Key(K::Esc) = ev {
                    pending = None; // never mind
                    mod_down = false;
                }
                continue;
            }
            if matches!(wheel.phase, Phase::Closing { .. }) {
                continue;
            }
            let close = |w: &mut Wheel, commit: bool| {
                w.phase = Phase::Closing { commit: commit && !w.clips.is_empty() };
                w.phase_start = Instant::now();
            };
            dirty = true;
            match ev {
                Input::FocusLost => close(&mut wheel, false),
                Input::Key(K::Esc) => close(&mut wheel, false),
                Input::Key(K::Commit) => close(&mut wheel, true),
                Input::Key(K::Next) => wheel.rotate(1),
                Input::Key(K::Prev) => wheel.rotate(-1),
                Input::Key(K::Slot(i)) => {
                    if i < wheel.clips.len() {
                        wheel.select(i);
                        close(&mut wheel, true);
                    }
                }
                Input::Scroll(d) => wheel.rotate(d as isize),
                Input::Move(p) => {
                    if wheel.bulk.is_some() {
                        wheel.bulk = Some((p - wheel.lay.center).length() <= R_IN);
                    }
                    if wheel.trash_held {
                        let target = wheel.trash_target(p);
                        if target != wheel.trash.map(|(i, _)| i) {
                            wheel.aim_trash(target);
                        }
                    }
                    if (p - wheel.lay.center).length() > R_IN + 6.0 {
                        if let Some(i) = wheel.hit(p) {
                            wheel.select(i);
                        }
                    }
                }
                Input::Down(Btn::Left, p) => {
                    let c = wheel.lay.center;
                    let hit = wheel.hit(p).filter(|_| (p - c).length() < R_OUT + 20.0);
                    let on_hub = (p - c).length() < R_IN;
                    if let Some(i) = hit {
                        wheel.select(i);
                    }
                    // a click anywhere else cancels
                    close(&mut wheel, hit.is_some() || on_hub);
                }
                Input::Down(Btn::Middle, p) => {
                    if !wheel.bulk_ids().is_empty() {
                        wheel.bulk = Some((p - wheel.lay.center).length() <= R_IN);
                    }
                }
                Input::Down(Btn::Right, p) => {
                    wheel.trash_held = true;
                    let target = wheel.trash_target(p);
                    wheel.aim_trash(target);
                }
                Input::Up(Btn::Middle, _) => {
                    if wheel.bulk.take() == Some(true) {
                        wheel.bulk_commit = true;
                        close(&mut wheel, true);
                    }
                }
                Input::Up(Btn::Right, _) => {
                    if wheel.trash_held {
                        wheel.trash_held = false;
                        if let Some((i, _)) = wheel.trash.take() {
                            if i == HUB {
                                wheel.clear_all();
                            } else {
                                wheel.delete(i);
                            }
                            last_sel = wheel.sel; // no tick for the shuffle
                            sound.play(crate::sound::Cue::Delete);
                        }
                    }
                }
                Input::Up(Btn::Left, _) => {}
            }
        }
        if started.elapsed() > Duration::from_secs(45) && !matches!(wheel.phase, Phase::Closing { .. } | Phase::Waiting) {
            wheel.phase = Phase::Closing { commit: false };
            wheel.phase_start = Instant::now();
        }
        if wheel.sel != last_sel {
            last_sel = wheel.sel;
            sound.play(crate::sound::Cue::Tick(wheel.sel, wheel.clips.len()));
        }

        // ---- phase transitions
        let elapsed = wheel.phase_start.elapsed().as_secs_f32() * 1000.0;
        match wheel.phase {
            Phase::Opening if elapsed >= OPEN_MS => {
                wheel.phase = Phase::Open;
                dirty = true;
            }
            Phase::Closing { commit } if elapsed >= CLOSE_MS => {
                if commit {
                    sound.play(crate::sound::Cue::Confirm);
                }
                let outcome = commit.then(|| {
                    if wheel.bulk_commit { Outcome::All(wheel.bulk_ids()) } else { Outcome::One(wheel.clips[wheel.sel].id) }
                });
                if outcome.is_some() && mod_down && os::held(&mods) {
                    // Committed with the modifier still held (a click, Enter…):
                    // vanish now, paste once it is let go – pasting while Alt is
                    // down would send Alt+Ctrl+V.
                    win.present(&vec![0u8; pw * ph * 4]);
                    pending = outcome;
                    wheel.phase = Phase::Waiting;
                    wheel.phase_start = Instant::now();
                } else {
                    break outcome;
                }
            }
            Phase::Waiting if !os::held(&mods) || elapsed >= 2500.0 => break pending.take(),
            _ => {}
        }
        let badge_moving = wheel.trash.is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(500));
        let animating = !matches!(wheel.phase, Phase::Open | Phase::Waiting) || badge_moving;
        let _ = wheel.spin;

        // ---- paint
        dirty |= dump.is_some();
        if (dirty || animating) && wheel.phase != Phase::Waiting {
            dirty = false;
            let mut raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(cw, ch))),
                max_texture_side: Some(4096),
                ..Default::default()
            };
            raw.viewports.entry(raw.viewport_id).or_default().native_pixels_per_point = Some(scale);
            let out = ctx.run_ui(raw, |ui| wheel.draw(ui));
            raster.apply_textures(&out.textures_delta);
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            raster.clear();
            raster.draw(&prims);
            raster.free_textures(&out.textures_delta);
            let bgra = raster.to_bgra();
            win.present(&bgra);
            if let Some(path) = &dump {
                // render test: save one settled frame and leave without pasting
                if matches!(wheel.phase, Phase::Open) && wheel.phase_start.elapsed() >= Duration::from_millis(650) {
                    let rgba = super::straight_rgba(&bgra);
                    let _ = image::save_buffer(path, &rgba, pw as u32, ph as u32, image::ColorType::Rgba8);
                    break None;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if animating { 7 } else { 12 }));
    };

    // Gone first, and the app we came from back in front, before pasting.
    win.close();
    drop(_guard);
    let _ = std::fs::remove_file(&sock);
    sound.finish();
    if debug {
        eprintln!("clippy wheel: commit {:?} (sel {})", result, wheel.sel);
    }
    // The daemon pastes once this connection closes (i.e. we exit).
    match result {
        Some(Outcome::One(id)) => {
            let _ = ipc::request_keep(&Request::Copy { id, paste: true });
        }
        Some(Outcome::All(ids)) => {
            let _ = ipc::request_keep(&Request::BulkPaste { ids, paste: true });
        }
        None => {}
    }
    Ok(())
}
