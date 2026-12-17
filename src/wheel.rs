//! The clip wheel: hold Alt, tap ` – a ring of your latest clips (10 by default, up to 20) appears at
//! the mouse cursor. Scroll (or move the mouse) to choose, release Alt to paste
//! into the app you were in. Like switching weapons in a game.
//!
//! Built for instant appearance: no GPU context. Shapes and text are laid out
//! with egui (same fonts/style as the Clippy window), rasterised on the CPU by a
//! tiny triangle rasteriser below, and pushed straight into a transparent X11
//! window (XWayland on Wayland desktops, which also lets it sit under the
//! cursor and catch the scroll wheel).

pub use imp::run;

/// Shared by every platform: the clips, layout, drawing and the CPU
/// rasteriser. Only the window and its input differ (`x11`, `native`).
mod imp {
    use eframe::egui::{
        self, epaint::{ClippedPrimitive, Mesh, PathShape, Primitive}, Align2, Color32, FontId, Pos2, Rect,
        Shape, Stroke, TextureId, Vec2,
    };
    use std::collections::HashMap;
    use std::f32::consts::{FRAC_PI_2, TAU};
    use std::time::{Duration, Instant};

    use crate::brand::pal;
    use crate::config::{self, Config};
    use crate::ipc::{self, Request};
    use crate::store::{self, Entry, Kind};

    /// The most slices the wheel can ever have; the setting (`wheel_items`) picks how many it shows.
    const MAX_ITEMS: usize = config::WHEEL_MAX;
    /// Above this many slices, labels run along the spokes instead of across.
    const ACROSS_MAX: usize = 10;
    // Canvas (the only region we ever repaint) and wheel geometry, in pixels.
    const R_OUT: f32 = 168.0;
    /// Wheel radius including the selected slice's pop and rim accent.
    const R_REACH: f32 = R_OUT + 20.0; // pop 12 + rim arc 5 + stroke
    const CARD: Vec2 = Vec2::new(460.0, 128.0);
    /// Card plus the hint line under it.
    const BLOCK: Vec2 = Vec2::new(CARD.x, CARD.y + 26.0);
    const GAP: f32 = 14.0;
    const MARGIN: f32 = 6.0;
    const R_IN: f32 = 64.0;
    const OPEN_MS: f32 = 170.0;
    const CLOSE_MS: f32 = 120.0;

    fn rgb(c: [u8; 3]) -> Color32 {
        Color32::from_rgb(c[0], c[1], c[2])
    }
    fn rgba(c: [u8; 3], a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(c[0], c[1], c[2], a)
    }

    fn ease_out_back(t: f32) -> f32 {
        let (c1, c3) = (1.70158, 2.70158);
        1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    }
    fn ease_in(t: f32) -> f32 {
        t * t * t
    }

    // ------------------------------------------------------------------ model

    struct Clip {
        id: u64,
        label: String,
        /// `label` shortened to fit its slice, measured with the real fonts,
        /// with the room (px) it was fitted to.
        fitted: Option<(f32, String)>,
        preview: String,
        meta: String,
        image: Option<store::ImageInfo>,
        /// A "real file" clip: `Some(missing)`.
        file: Option<bool>,
        /// Its tag: "FILE", "FOLDER", "3 FILES".
        tag: String,
    }

    fn clips(entries: Vec<Entry>) -> Vec<Clip> {
        entries
            .into_iter()
            .take(Config::load().wheel_items.clamp(config::WHEEL_MIN, MAX_ITEMS))
            .map(|e| {
                let ago = {
                    let s = store::now_ms().saturating_sub(e.ts) / 1000;
                    match s {
                        0..=59 => "now".to_string(),
                        60..=3599 => format!("{}m ago", s / 60),
                        3600..=86_399 => format!("{}h ago", s / 3600),
                        _ => format!("{}d ago", s / 86_400),
                    }
                };
                match e.kind {
                    Kind::Text => {
                        let flat: String = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
                        let label = crate::fonts::truncate(&flat, 40);
                        let lines = e.text.lines().count().max(1);
                        Clip {
                            id: e.id,
                            label,
                            fitted: None,
                            preview: e.text.lines().take(4).collect::<Vec<_>>().join("\n"),
                            meta: format!("{} chars · {} line{} · {ago}", e.size, lines, if lines == 1 { "" } else { "s" }),
                            image: None,
                            file: None,
                            tag: String::new(),
                        }
                    }
                    Kind::Files => {
                        let paths = crate::fileclip::paths_of(&e.text);
                        let missing = paths.iter().all(|p| !p.exists());
                        let names: Vec<String> = paths
                            .iter()
                            .take(4)
                            .map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                            .collect();
                        Clip {
                            id: e.id,
                            label: crate::fonts::truncate(&crate::fileclip::label(&paths), 40),
                            fitted: None,
                            preview: names.join("\n"),
                            meta: format!("{} · {ago}", crate::fileclip::details(&paths)),
                            image: None,
                            file: Some(missing),
                            tag: crate::fileclip::kind_word(&paths).to_uppercase(),
                        }
                    }
                    Kind::Image => {
                        let (w, h) = e.image.as_ref().map(|i| (i.w, i.h)).unwrap_or_default();
                        Clip {
                            id: e.id,
                            label: "Image".into(),
                            fitted: None,
                            preview: String::new(),
                            meta: format!("image · {w}×{h} · {ago}"),
                            image: e.image,
                            file: None,
                            tag: String::new(),
                        }
                    }
                }
            })
            .collect()
    }

    /// Where everything goes for this opening. `canvas` is in window
    /// coordinates (the only region we repaint); the rest is canvas-local.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct Layout {
        pub canvas: Rect,
        pub center: Pos2,
        pub cursor: Pos2,
        pub card: Rect,
    }

    /// Keep the wheel and its detail card fully inside `area` (the usable part
    /// of the monitor under the cursor, in window coordinates). The wheel is
    /// centred on the cursor and slides only as far as needed to stay on
    /// screen; the card goes below, above, right or left – whichever fits.
    pub(super) fn layout(cursor: Pos2, area: Rect, window: Rect) -> Layout {
        let area = area.intersect(window).shrink(MARGIN);
        let fit = |v: f32, lo: f32, hi: f32| if lo > hi { (lo + hi) / 2.0 } else { v.clamp(lo, hi) };
        let c = Pos2::new(
            fit(cursor.x, area.left() + R_REACH, area.right() - R_REACH),
            fit(cursor.y, area.top() + R_REACH, area.bottom() - R_REACH),
        );
        let clamp_x = |r: Rect| r.translate(Vec2::new(fit(r.left(), area.left(), area.right() - r.width()) - r.left(), 0.0));
        let clamp_y = |r: Rect| r.translate(Vec2::new(0.0, fit(r.top(), area.top(), area.bottom() - r.height()) - r.top()));
        let candidates = [
            clamp_x(Rect::from_min_size(Pos2::new(c.x - BLOCK.x / 2.0, c.y + R_REACH + GAP), BLOCK)),
            clamp_x(Rect::from_min_size(Pos2::new(c.x - BLOCK.x / 2.0, c.y - R_REACH - GAP - BLOCK.y), BLOCK)),
            clamp_y(Rect::from_min_size(Pos2::new(c.x + R_REACH + GAP, c.y - BLOCK.y / 2.0), BLOCK)),
            clamp_y(Rect::from_min_size(Pos2::new(c.x - R_REACH - GAP - BLOCK.x, c.y - BLOCK.y / 2.0), BLOCK)),
        ];
        let visible = |r: &Rect| {
            let i = r.intersect(area);
            if i.is_positive() { i.area() } else { 0.0 }
        };
        let block = candidates.iter().copied().find(|r| area.contains_rect(*r)).unwrap_or_else(|| {
            // Nowhere fits cleanly (e.g. a corner of a small screen): take the
            // side with the most room and keep the card fully on-screen, even
            // if it then overlaps the wheel a little.
            let best = candidates.iter().copied().max_by(|a, b| visible(a).total_cmp(&visible(b))).unwrap();
            clamp_y(clamp_x(best))
        });
        let wheel = Rect::from_center_size(c, Vec2::splat(2.0 * R_REACH));
        let canvas = wheel.union(block).union(Rect::from_min_max(cursor, cursor)).expand(2.0);
        let canvas = Rect::from_min_max(canvas.min.floor(), canvas.max.ceil()).intersect(window);
        let o = canvas.min.to_vec2();
        Layout { canvas, center: c - o, cursor: cursor - o, card: Rect::from_min_size(block.min - o, CARD) }
    }

    /// What the wheel closed with.
    #[derive(Debug)]
    enum Outcome {
        One(u64),
        /// "Paste all": these clips, oldest first.
        All(Vec<u64>),
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Phase {
        Opening,
        Open,
        Closing { commit: bool },
        /// Gone from the screen, but a paste is pending until the modifier
        /// is let go: pasting while Alt is still down would send Alt+Shift+Insert.
        Waiting,
    }

    struct Wheel {
        clips: Vec<Clip>,
        sel: usize,
        phase: Phase,
        phase_start: Instant,
        /// Visual rotation offset that eases toward the selection.
        spin: f32,
        /// Release-to-paste (modifier held) vs click-to-paste.
        sticky: bool,
        /// Right button held: the slice under the pointer (if any) gets the
        /// trash badge, and is deleted when the button is released over it.
        trash_held: bool,
        trash: Option<(usize, Instant)>,
        /// Middle button held (pressed on the logo): `Some(over_logo)`.
        bulk: Option<bool>,
        /// The wheel is closing to paste everything.
        bulk_commit: bool,
        /// "Paste all" separator (actual text) and its name.
        sep: (String, String),
        logo: Option<egui::TextureHandle>,
        thumb: Option<(u64, egui::TextureHandle)>,
        lay: Layout,
    }

    impl Wheel {
        fn n(&self) -> usize {
            self.clips.len().max(1)
        }
        fn step(&self) -> f32 {
            TAU / self.n() as f32
        }
        fn select(&mut self, i: usize) {
            if !self.clips.is_empty() {
                self.sel = i % self.clips.len();
            }
        }
        fn rotate(&mut self, d: isize) {
            if !self.clips.is_empty() {
                let n = self.clips.len() as isize;
                self.sel = ((self.sel as isize + d).rem_euclid(n)) as usize;
            }
        }
        /// Slice under a canvas-local point, only when actually on the ring.
        fn ring_hit(&self, p: Pos2) -> Option<usize> {
            let d = (p - self.lay.center).length();
            (d > R_IN + 6.0 && d < R_OUT + 20.0).then(|| self.hit(p)).flatten()
        }
        /// What a right-press at `p` aims at: a slice, the hub (clear all), or nothing.
        fn trash_target(&self, p: Pos2) -> Option<usize> {
            if self.clips.is_empty() {
                return None;
            }
            if (p - self.lay.center).length() <= R_IN {
                return Some(HUB);
            }
            self.ring_hit(p)
        }
        /// Text clips in copy order (oldest first) – what "paste all" pastes.
        fn bulk_ids(&self) -> Vec<u64> {
            // text and real files (not images, not files that are gone)
            self.clips.iter().rev().filter(|c| c.image.is_none() && c.file != Some(true)).map(|c| c.id).collect()
        }
        /// Clear the history (starred clips stay, as with `clippy clear`) and
        /// show what is left.
        fn clear_all(&mut self) {
            if let Err(e) = ipc::request(&Request::Clear { all: false }) {
                eprintln!("clippy wheel: clear failed: {e}");
                return;
            }
            let left = ipc::request(&Request::List { preview_bytes: Some(2048) }).ok().and_then(|r| r.entries).unwrap_or_default();
            self.clips = clips(left);
            self.sel = 0;
            self.thumb = None;
        }
        fn aim_trash(&mut self, target: Option<usize>) {
            if self.trash.map(|(i, _)| i) != target {
                self.trash = target.map(|i| (i, Instant::now()));
            }
        }
        /// Remove clip `i` from history (and the wheel). If it was the newest –
        /// the one on the clipboard – the next clip takes its place there.
        fn delete(&mut self, i: usize) {
            let Some(clip) = self.clips.get(i) else { return };
            let id = clip.id;
            if let Err(e) = ipc::request(&Request::Delete { id }) {
                eprintln!("clippy wheel: delete failed: {e}");
                return;
            }
            if i == 0 {
                if let Some(next) = self.clips.get(1) {
                    let _ = ipc::request(&Request::Copy { id: next.id, paste: false });
                }
            }
            self.clips.remove(i);
            if self.sel > i || self.sel >= self.clips.len() {
                self.sel = self.sel.saturating_sub(1);
            }
            // slices just got wider: refit every label
            for c in &mut self.clips {
                c.fitted = None;
            }
        }
        /// Segment index under a point (if outside the hub).
        fn hit(&self, p: Pos2) -> Option<usize> {
            let v = p - self.lay.center;
            if v.length() < R_IN || self.clips.is_empty() {
                return None;
            }
            let a = (v.y.atan2(v.x) + FRAC_PI_2).rem_euclid(TAU);
            Some(((a / self.step() + 0.5).floor() as usize) % self.clips.len())
        }

        /// Animation progress: (scale, alpha, twist).
        fn anim(&self) -> (f32, f32, f32) {
            let ms = self.phase_start.elapsed().as_secs_f32() * 1000.0;
            match self.phase {
                Phase::Opening => {
                    let t = (ms / OPEN_MS).min(1.0);
                    (0.25 + 0.75 * ease_out_back(t), t.min(1.0).sqrt(), (1.0 - t) * -0.5)
                }
                Phase::Open => (1.0, 1.0, 0.0),
                Phase::Closing { .. } => {
                    let t = (ms / CLOSE_MS).min(1.0);
                    (1.0 - 0.8 * ease_in(t), 1.0 - t, t * 0.35)
                }
                Phase::Waiting => (0.2, 0.0, 0.0),
            }
        }

        fn draw(&mut self, ui: &mut egui::Ui) {
            let ctx = ui.ctx().clone();
            if self.logo.is_none() {
                // drawn at the screen's real resolution (crisp on 2x screens)
                let px = (48.0 * ctx.pixels_per_point()).round() as u32;
                self.logo = Some(ctx.load_texture(
                    "logo",
                    egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], &pal().logo_rgba(px)),
                    egui::TextureOptions::LINEAR,
                ));
            }
            let (s, alpha, twist) = self.anim();
            let p = ui.painter();
            let fade = |c: Color32| c.gamma_multiply(alpha);
            let n = self.n();
            let step = self.step();
            let gap = 0.035;
            // Genie: grow out of the cursor point and glide to the (possibly
            // nudged) wheel position; shrink back into the cursor on close.
            let k = ((s - 0.2) / 0.8).clamp(0.0, 1.0);
            let center = self.lay.cursor + (self.lay.center - self.lay.cursor) * k;
            let (r_out, r_in) = (R_OUT * s, R_IN * s);

            // soft shadow / halo
            p.circle_filled(center, r_out + 8.0 * s, fade(rgba(pal().bg, 215)));
            p.circle_stroke(center, r_out + 6.0 * s, Stroke::new(2.0, fade(rgba(pal().primary, 90))));

            // Fit each label to the room its own slice really has (the slice's
            // shape, not a fixed width), by measured width: CJK and emoji are
            // much wider than Latin letters, so a character count won't do.
            let radial = n > ACROSS_MAX;
            let size = |selected: bool| match (radial, selected) {
                (false, true) => 13.5,
                (false, false) => 12.5,
                (true, true) => 12.5,
                (true, false) => 11.5,
            };
            // text scales with the ring while it opens / closes – never spills out
            let fs = s.clamp(0.3, 1.0);
            let label_font = |selected: bool| FontId::proportional(size(selected) * fs);
            // default label centre at full size (badges sit here); the ring's
            // inner part holds the slot number
            let label_at = if radial { (R_IN + 24.0 + R_OUT - 6.0) / 2.0 } else { (R_IN + R_OUT) / 2.0 + 14.0 };
            let places = label_places(n, step, gap, size(true) * 1.15, radial);
            for i in 0..self.clips.len().min(n) {
                let (room, _) = places[i];
                let c = &mut self.clips[i];
                if c.fitted.as_ref().is_none_or(|(r, _)| (r - room).abs() > 0.5) {
                    c.fitted = Some((room, fit_label(p, &c.label, FontId::proportional(size(true)), room)));
                }
            }
            // where a slice's label (or trash badge) sits
            let label_r = |pop: f32| label_at * s + pop * 0.5;
            for i in 0..n {
                let trashing = self.trash.filter(|(t, _)| *t == i && !self.clips.is_empty());
                let selected = (i == self.sel || trashing.is_some()) && !self.clips.is_empty();
                let mid = -FRAC_PI_2 + i as f32 * step + twist;
                let pop = if selected { 12.0 * s } else { 0.0 };
                let (a0, a1) = (mid - step / 2.0 + gap, mid + step / 2.0 - gap);
                let pts = sector(center, r_in + 4.0 * s, r_out + pop, a0, a1);
                let fill = if trashing.is_some() { rgb(pal().danger) } else if selected { rgb(pal().primary) } else { rgba(pal().surface, 238) };
                fill_polygon(p, &pts, fade(fill));
                let edge = if trashing.is_some() { rgb(pal().danger_soft) } else if selected { rgb(pal().accent) } else { rgba(pal().primary, 80) };
                p.add(Shape::Path(PathShape::closed_line(pts, Stroke::new(if selected { 2.0 } else { 1.0 }, fade(edge)))));
                if selected {
                    // accent arc on the outer rim
                    let arc = arc_points(center, r_out + pop + 5.0 * s, a0 + 0.04, a1 - 0.04);
                    let rim = if trashing.is_some() { pal().danger_soft } else { pal().accent };
                    p.add(Shape::line(arc, Stroke::new(3.0, fade(rgb(rim)))));
                }
                if s > 0.8 {
                    let ta = ((s - 0.8) / 0.2).min(1.0) * alpha;
                    let dir = Vec2::angled(mid);
                    let num = if i == 9 && !radial { "0".to_string() } else { format!("{}", i + 1) };
                    p.text(
                        center + dir * (r_in + if radial { 14.0 } else { 20.0 }),
                        Align2::CENTER_CENTER,
                        num,
                        FontId::monospace(if radial { 9.5 } else { 11.0 } * fs),
                        (if trashing.is_some() { Color32::WHITE } else if selected { rgba(pal().on_primary, 190) } else { rgb(pal().muted) }).gamma_multiply(ta),
                    );
                    if let Some((_, since)) = trashing {
                        let at = center + dir * label_r(pop);
                        trash_badge(p, at, since.elapsed().as_secs_f32() * 1000.0, ta, 1.0);
                    } else if let Some(c) = self.clips.get(i) {
                        let col = if selected { rgb(pal().on_primary) } else { rgb(pal().text) };
                        let col = if c.image.is_some() { if selected { rgb(pal().on_primary) } else { rgb(pal().accent) } } else { col };
                        let text = c.fitted.as_ref().map(|(_, t)| t.clone()).unwrap_or_else(|| c.label.clone());
                        let at = center + dir * (places[i].1 * s + pop * 0.5);
                        if radial {
                            // along the spoke, flipped on the left so it never reads upside down
                            let angle = if dir.x < -0.01 { mid + std::f32::consts::PI } else { mid };
                            let galley = p.layout_no_wrap(text, label_font(selected), col.gamma_multiply(ta));
                            let pos = at - galley.size() / 2.0;
                            p.add(egui::epaint::TextShape::new(pos, galley, col.gamma_multiply(ta)).with_angle_and_anchor(angle, Align2::CENTER_CENTER));
                        } else {
                            p.text(at, Align2::CENTER_CENTER, text, label_font(selected), col.gamma_multiply(ta));
                        }
                        if let Some(missing) = c.file {
                            // "real file" tag hanging on the rim
                            let at = center + dir * (r_out + 4.0 * s + pop * 0.6);
                            file_badge(p, at, 10.0 * s, missing, ta);
                        }
                    }
                }
            }

            // hub: logo + position – or, aimed at with the right button, "clear all"
            if let Some((_, since)) = self.trash.filter(|(t, _)| *t == HUB) {
                p.circle_filled(center, r_in, fade(rgb(pal().danger)));
                p.circle_stroke(center, r_in, Stroke::new(2.0, fade(rgb(pal().danger_soft))));
                p.circle_stroke(center, r_in + 5.0 * s, Stroke::new(3.0, fade(rgb(pal().danger_soft))));
                trash_badge(p, center - Vec2::new(0.0, 8.0 * s), since.elapsed().as_secs_f32() * 1000.0, alpha, 1.35);
                p.text(center + Vec2::new(0.0, 27.0 * s), Align2::CENTER_CENTER, "clear all", FontId::proportional(11.5 * s.max(0.5)), fade(Color32::WHITE));
                return self.draw_card(ui, s, alpha);
            }
            if self.bulk == Some(true) {
                // middle button held on the logo: "paste all"
                p.circle_filled(center, r_in, fade(rgb(pal().accent)));
                p.circle_stroke(center, r_in + 5.0 * s, Stroke::new(3.0, fade(rgb(pal().accent).gamma_multiply(0.6))));
                stack_icon(p, center - Vec2::new(0.0, 9.0 * s), s, fade(rgb(pal().bg)));
                p.text(center + Vec2::new(0.0, 25.0 * s), Align2::CENTER_CENTER, "paste all", FontId::proportional(12.0 * s.max(0.5)), fade(rgb(pal().bg)));
                return self.draw_card(ui, s, alpha);
            }
            p.circle_filled(center, r_in, fade(rgb(pal().bg)));
            p.circle_stroke(center, r_in, Stroke::new(2.0, fade(rgb(pal().primary))));
            if let Some(logo) = &self.logo {
                let sz = 40.0 * s;
                let r = Rect::from_center_size(center - Vec2::new(0.0, 10.0 * s), Vec2::splat(sz));
                p.image(logo.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), fade(Color32::WHITE));
            }
            let pos = if self.clips.is_empty() { "empty".to_string() } else { format!("{} / {}", self.sel + 1, self.clips.len()) };
            p.text(center + Vec2::new(0.0, 24.0 * s), Align2::CENTER_CENTER, pos, FontId::monospace(11.0 * s.max(0.5)), fade(rgb(pal().accent)));
            self.draw_card(ui, s, alpha);
        }

        /// The detail card (and hint line) for the selection.
        fn draw_card(&mut self, ui: &mut egui::Ui, s: f32, alpha: f32) {
            let ctx = ui.ctx().clone();
            let p = ui.painter();
            if s > 0.6 {
                let ca = ((s - 0.6) / 0.4).min(1.0) * alpha;
                let card = self.lay.card;
                p.rect_filled(card, 12, rgba(pal().bg, 245).gamma_multiply(ca));
                p.rect_stroke(card, 12, Stroke::new(1.0, rgba(pal().primary, 140).gamma_multiply(ca)), egui::StrokeKind::Inside);
                let inner = card.shrink(14.0);
                let shown = self.trash.map(|(t, _)| t).unwrap_or(self.sel);
                if self.bulk == Some(true) {
                    let n = self.bulk_ids().len();
                    let files = self.clips.iter().filter(|c| c.file == Some(false)).count();
                    let head = if files == 0 {
                        format!("paste all · {n} clip{} · oldest first · separated by {}", if n == 1 { "" } else { "s" }, self.sep.1)
                    } else if files == n {
                        format!("paste all · {n} file clip{} attached together", if n == 1 { "" } else { "s" })
                    } else {
                        format!("paste all · {n} clips, oldest first · {files} with real files attached · text separated by {}", self.sep.1)
                    };
                    p.text(inner.left_top(), Align2::LEFT_TOP, head, FontId::proportional(11.5), rgb(pal().accent).gamma_multiply(ca));
                    let body = Rect::from_min_max(inner.left_top() + Vec2::new(0.0, 20.0), inner.right_bottom());
                    // first line of each clip, joined the way it will be pasted (tabs made visible)
                    let joined = self
                        .clips
                        .iter()
                        .rev()
                        .filter(|c| c.image.is_none() && c.file != Some(true))
                        .map(|c| match c.file {
                            Some(_) => format!("[file: {}]", c.label),
                            None => c.preview.lines().next().unwrap_or("").to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(&self.sep.0)
                        .replace('\t', " ⇥ ");
                    let mut job = egui::text::LayoutJob::single_section(
                        joined,
                        egui::TextFormat { font_id: FontId::monospace(12.5), color: rgb(pal().text).gamma_multiply(ca), ..Default::default() },
                    );
                    job.wrap.max_width = body.width();
                    job.wrap.max_rows = 4;
                    job.wrap.break_anywhere = true;
                    job.wrap.overflow_character = Some('…');
                    let g = p.layout_job(job);
                    p.galley(body.left_top(), g, rgb(pal().text));
                } else if shown == HUB {
                    p.text(inner.left_top(), Align2::LEFT_TOP, "clear history", FontId::proportional(11.5), rgb(pal().muted).gamma_multiply(ca));
                    p.text(
                        inner.left_top() + Vec2::new(0.0, 22.0),
                        Align2::LEFT_TOP,
                        "Release to clear every clip from your history.",
                        FontId::proportional(14.0),
                        rgb(pal().text).gamma_multiply(ca),
                    );
                    p.text(
                        inner.left_top() + Vec2::new(0.0, 44.0),
                        Align2::LEFT_TOP,
                        "Starred clips stay.",
                        FontId::proportional(13.0),
                        rgb(pal().accent).gamma_multiply(ca),
                    );
                } else {
                match self.clips.get(shown) {
                    None => {
                        p.text(inner.center(), Align2::CENTER_CENTER, "Nothing copied yet", FontId::proportional(14.0), rgb(pal().muted).gamma_multiply(ca));
                    }
                    Some(c) => {
                        let mut meta_at = inner.left_top();
                        if let Some(missing) = c.file {
                            // "📎 FILE" pill, then the details
                            let tag = if missing { format!("{} · MISSING", c.tag) } else { c.tag.clone() };
                            let col = if missing { pal().danger_soft } else { pal().accent };
                            let g = p.layout_no_wrap(tag, FontId::proportional(10.0), rgb(pal().bg));
                            let pill = Rect::from_min_size(meta_at + Vec2::new(0.0, -2.0), Vec2::new(g.size().x + 28.0, 18.0));
                            p.rect_filled(pill, 9, rgb(col).gamma_multiply(ca));
                            clip_icon(p, Pos2::new(pill.left() + 10.5, pill.center().y), 15.0, rgb(pal().bg).gamma_multiply(ca));
                            p.galley(Pos2::new(pill.left() + 20.0, pill.center().y - g.size().y / 2.0), g, rgb(pal().bg).gamma_multiply(ca));
                            meta_at.x = pill.right() + 8.0;
                        }
                        // one line, elided – long folder paths never spill off the card
                        let mut job = egui::text::LayoutJob::single_section(
                            c.meta.clone(),
                            egui::TextFormat { font_id: FontId::proportional(11.5), color: rgb(pal().muted).gamma_multiply(ca), ..Default::default() },
                        );
                        job.wrap.max_width = (inner.right() - meta_at.x).max(10.0);
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        job.wrap.overflow_character = Some('…');
                        let g = p.layout_job(job);
                        p.galley(meta_at, g, rgb(pal().muted));
                        let body = Rect::from_min_max(inner.left_top() + Vec2::new(0.0, 20.0), inner.right_bottom());
                        if let Some(info) = &c.image {
                            if self.thumb.as_ref().map(|(id, _)| *id) != Some(c.id) {
                                self.thumb = store::load_image(info).map(|(w, h, px)| {
                                    let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
                                    (c.id, ctx.load_texture("thumb", img, egui::TextureOptions::LINEAR))
                                });
                            }
                            if let Some((_, tex)) = &self.thumb {
                                let [w, h] = tex.resolution();
                                let k = (body.width() / w as f32).min(body.height() / h as f32).min(1.0);
                                let r = Rect::from_min_size(body.left_top(), Vec2::new(w as f32 * k, h as f32 * k));
                                p.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE.gamma_multiply(ca));
                            }
                        } else {
                            let mut job = egui::text::LayoutJob::single_section(
                                c.preview.clone(),
                                egui::TextFormat { font_id: FontId::monospace(12.5), color: rgb(pal().text).gamma_multiply(ca), ..Default::default() },
                            );
                            job.wrap.max_width = body.width();
                            job.wrap.max_rows = 4;
                            job.wrap.break_anywhere = true;
                            job.wrap.overflow_character = Some('…');
                            let g = p.layout_job(job);
                            p.galley(body.left_top(), g, rgb(pal().text));
                        }
                    }
                }
                }
                let (hint, hint_col) = if self.bulk == Some(true) {
                    ("release to paste them all · move off the logo to cancel", pal().accent)
                } else if self.bulk == Some(false) {
                    ("release on the logo to paste all", pal().muted)
                } else if self.trash.is_some_and(|(t, _)| t == HUB) {
                    ("release to clear the history · move off the logo to keep it", pal().danger_soft)
                } else if self.trash.is_some() {
                    ("release to delete this clip · move off the ring to keep it", pal().danger_soft)
                } else if self.trash_held {
                    ("release here to keep it", pal().muted)
                } else if self.sticky {
                    ("click or Enter to paste · right-click deletes · middle-click the logo pastes all", pal().muted)
                } else {
                    ("release Alt to paste · right-click deletes · middle-click the logo pastes all", pal().muted)
                };
                p.text(Pos2::new(card.center().x, card.bottom() + 16.0), Align2::CENTER_CENTER, hint, FontId::proportional(11.5), rgb(hint_col).gamma_multiply(ca));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
            Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
        }

        /// Wheel and card are fully visible, apart, and the wheel is as close to the cursor as possible.
        fn check(cursor: Pos2, area: Rect, window: Rect) -> Layout {
            let l = layout(cursor, area, window);
            let o = l.canvas.min.to_vec2();
            let c = l.center + o;
            let wheel = Rect::from_center_size(c, Vec2::splat(2.0 * R_REACH));
            assert!(area.contains_rect(wheel), "wheel {wheel:?} outside {area:?} (cursor {cursor:?})");
            // as close to the cursor as the screen allows
            let inner = area.shrink(MARGIN + R_REACH);
            assert_eq!(c, cursor.clamp(inner.min, inner.max), "wheel moved more than needed");
            let block = Rect::from_min_size(l.card.min + o, BLOCK);
            assert!(area.contains_rect(block), "card {block:?} outside {area:?} (cursor {cursor:?})");
            assert!(!block.intersects(wheel.shrink(1.0)), "card overlaps wheel (cursor {cursor:?})");
            l
        }

        #[test]
        fn labels_have_room_in_every_slice() {
            use std::f32::consts::TAU;
            for n in 1..=MAX_ITEMS {
                let radial = n > ACROSS_MAX;
                let step = TAU / n as f32;
                let places = label_places(n, step, 0.035, 15.0, radial);
                for (i, &(room, at)) in places.iter().enumerate() {
                    // enough for a few characters, and never past the ring
                    assert!(room >= 40.0, "n={n} slice {i}: only {room} px");
                    assert!(at > R_IN && at < R_OUT, "n={n} slice {i}: label at {at}");
                    // the box it promises really is inside the slice
                    let mid = -std::f32::consts::FRAC_PI_2 + i as f32 * step;
                    assert!(label_room(mid, step / 2.0 - 0.035, at, 15.0, radial) >= room - 0.5);
                }
            }
        }

        #[test]
        fn card_goes_where_it_fits() {
            // the real setup: right monitor 1920x1080 at x=1920, top bar 32px, root 3840x1195
            let window = r(0.0, 0.0, 3840.0, 1195.0);
            let area = r(1920.0, 32.0, 1920.0, 1048.0);
            let mid = check(Pos2::new(2800.0, 400.0), area, window);
            assert!(mid.card.top() > mid.center.y, "card below in open space");
            let low = check(Pos2::new(2800.0, 1075.0), area, window);
            assert!(low.card.bottom() < low.center.y, "card above near the bottom");
            let top = check(Pos2::new(2800.0, 40.0), area, window);
            assert!(top.card.top() > top.center.y, "card below near the top");
            check(Pos2::new(1925.0, 35.0), area, window); // top-left corner
            check(Pos2::new(3835.0, 1078.0), area, window); // bottom-right corner
            check(Pos2::new(1925.0, 1078.0), area, window); // bottom-left corner
            // short screen: the card moves beside the wheel
            let side = check(Pos2::new(600.0, 300.0), r(0.0, 0.0, 1280.0, 600.0), r(0.0, 0.0, 1280.0, 600.0));
            assert!(side.card.left() > side.center.x || side.card.right() < side.center.x);
        }
    }

    /// Trash target meaning the hub: clear the whole history.
    const HUB: usize = usize::MAX;

    /// Three stacked cards: "all your clips".
    fn stack_icon(p: &egui::Painter, c: Pos2, s: f32, col: Color32) {
        for (k, a) in [(1.0f32, 0.4f32), (0.0, 0.7), (-1.0, 1.0)] {
            let r = Rect::from_center_size(c + Vec2::new(k * 5.0, -k * 5.0) * s, Vec2::new(26.0, 19.0) * s);
            p.rect_filled(r, 4, col.gamma_multiply(a));
        }
    }

    /// A round trash badge that pops in and gives a short wiggle.
    /// Paperclip mark (the "real file" sign).
    fn clip_icon(p: &egui::Painter, at: Pos2, h: f32, col: Color32) {
        let pts = crate::brand::paperclip(at.x, at.y, h, 0.6).into_iter().map(|[x, y]| Pos2::new(x, y)).collect();
        p.add(Shape::line(pts, Stroke::new((h / 11.0).clamp(1.1, 2.5), col)));
    }

    /// Round tag with a paperclip, marking a slice that holds real files.
    fn file_badge(p: &egui::Painter, at: Pos2, r: f32, missing: bool, alpha: f32) {
        let fill = if missing { rgb(pal().muted) } else { rgb(pal().accent) };
        p.circle_filled(at, r, fill.gamma_multiply(alpha));
        p.circle_stroke(at, r, Stroke::new(1.5, rgb(pal().bg).gamma_multiply(alpha)));
        clip_icon(p, at, r * 1.55, rgb(pal().bg).gamma_multiply(alpha));
    }

    /// A frame (premultiplied BGRA) as straight-alpha RGBA, for saving as PNG.
    pub(super) fn straight_rgba(bgra: &[u8]) -> Vec<u8> {
        bgra.chunks(4)
            .flat_map(|p| {
                let a = p[3] as u32;
                let un = |v: u8| if a == 0 { 0 } else { ((v as u32 * 255 + a / 2) / a).min(255) as u8 };
                [un(p[2]), un(p[1]), un(p[0]), p[3]]
            })
            .collect()
    }

    fn trash_badge(p: &egui::Painter, at: Pos2, ms: f32, alpha: f32, size: f32) {
        let k = ease_out_back((ms / 160.0).min(1.0)).max(0.0) * size;
        let wiggle = if ms < 480.0 { (ms / 1000.0 * 28.0).sin() * 0.22 * (1.0 - ms / 480.0) } else { 0.0 };
        let r = 15.0 * k;
        p.circle_filled(at + Vec2::new(0.0, 1.5), r, Color32::from_black_alpha((70.0 * alpha) as u8));
        p.circle_filled(at, r, Color32::WHITE.gamma_multiply(alpha));
        let (sin, cos) = wiggle.sin_cos();
        let pt = |x: f32, y: f32| at + Vec2::new(x * cos - y * sin, x * sin + y * cos) * k;
        let ink = rgb(pal().danger).gamma_multiply(alpha);
        // lid + handle
        p.line_segment([pt(-6.5, -4.5), pt(6.5, -4.5)], Stroke::new(2.0 * k, ink));
        p.line_segment([pt(-2.2, -7.0), pt(2.2, -7.0)], Stroke::new(2.0 * k, ink));
        // can
        p.add(Shape::convex_polygon(vec![pt(-5.0, -2.5), pt(5.0, -2.5), pt(4.0, 7.5), pt(-4.0, 7.5)], ink, Stroke::NONE));
        // ribs
        let rib = Color32::WHITE.gamma_multiply(alpha * 0.9);
        p.line_segment([pt(-1.7, -0.5), pt(-1.4, 5.5)], Stroke::new(1.2 * k, rib));
        p.line_segment([pt(1.7, -0.5), pt(1.4, 5.5)], Stroke::new(1.2 * k, rib));
    }

    /// For each of `n` slices: the room a label has and the distance from the
    /// hub where it gets the most (full-size px). Cached per slice count.
    fn label_places(n: usize, step: f32, gap: f32, h: f32, radial: bool) -> std::sync::Arc<Vec<(f32, f32)>> {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<HashMap<(usize, u32), Arc<Vec<(f32, f32)>>>>> = OnceLock::new();
        let key = (n, (h * 100.0) as u32);
        let cache = CACHE.get_or_init(Default::default);
        if let Some(v) = cache.lock().unwrap().get(&key) {
            return v.clone();
        }
        let r_lo = if radial { R_IN + 24.0 } else { R_IN + 30.0 };
        let v: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                let mid = -FRAC_PI_2 + i as f32 * step;
                // slide the label along its slice to where it fits widest
                (0..=12)
                    .map(|k| {
                        let at = r_lo + (R_OUT - r_lo) * k as f32 / 12.0;
                        (label_room(mid, step / 2.0 - gap, at, h, radial), at)
                    })
                    .fold((0.0, (r_lo + R_OUT) / 2.0), |best, c| if c.0 > best.0 + 0.5 { c } else { best })
            })
            .collect();
        let v = Arc::new(v);
        cache.lock().unwrap().insert(key, v.clone());
        v
    }

    /// The widest label (px, at full size) that fits inside slice `mid` (±`half`
    /// radians) with its centre `at` px from the hub: a box `h` tall, laid
    /// horizontally – or along the spoke when `radial` – that stays clear of the
    /// slice's edges, its slot number and its rim.
    fn label_room(mid: f32, half: f32, at: f32, h: f32, radial: bool) -> f32 {
        const PAD: f32 = 4.0;
        let (r_lo, r_hi) = (if radial { R_IN + 24.0 } else { R_IN + 30.0 }, R_OUT - PAD);
        let dir = Vec2::angled(mid);
        let (along, across) = if radial { (dir, dir.rot90()) } else { (Vec2::X, Vec2::Y) };
        let centre = dir * at;
        let inside = |q: Vec2| {
            let r = q.length();
            let off = (q.y.atan2(q.x) - mid + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            // distance from the nearer slice edge, measured across the edge
            r >= r_lo && r <= r_hi && off.abs() < half && r * (half - off.abs()).sin() >= PAD
        };
        let fits = |w: f32| {
            (0..=8).all(|k| {
                let t = -w / 2.0 + w * k as f32 / 8.0;
                [-h / 2.0, 0.0, h / 2.0].iter().all(|&u| inside(centre + along * t + across * u))
            })
        };
        let (mut lo, mut hi) = (0.0f32, 2.0 * R_OUT);
        for _ in 0..14 {
            let m = (lo + hi) / 2.0;
            if fits(m) { lo = m } else { hi = m }
        }
        lo
    }

    /// The longest prefix of `text` (whole symbols, plus `…` if cut) that fits in `max_w`.
    fn fit_label(p: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
        let width = |s: &str| p.layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
        if width(text) <= max_w {
            return text.to_string();
        }
        let mut out = String::new();
        for sym in crate::fonts::symbols(text) {
            let next = format!("{out}{sym}");
            if width(&format!("{}…", next.trim_end())) > max_w {
                break;
            }
            out = next;
        }
        format!("{}…", out.trim_end())
    }

    fn arc_points(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
        let segs = (((a1 - a0).abs() * r / 6.0).ceil() as usize).clamp(4, 64);
        (0..=segs).map(|k| c + Vec2::angled(a0 + (a1 - a0) * k as f32 / segs as f32) * r).collect()
    }

    /// Outline of an annular sector (outer arc, then inner arc back).
    fn sector(c: Pos2, r0: f32, r1: f32, a0: f32, a1: f32) -> Vec<Pos2> {
        let mut pts = arc_points(c, r1, a0, a1);
        let mut inner = arc_points(c, r0, a0, a1);
        inner.reverse();
        pts.extend(inner);
        pts
    }

    /// Fill a sector outline (outer arc + reversed inner arc of equal length) as a strip.
    fn fill_polygon(p: &egui::Painter, pts: &[Pos2], color: Color32) {
        let half = pts.len() / 2;
        let mut mesh = Mesh::default();
        for (k, q) in pts.iter().enumerate() {
            let _ = k;
            mesh.colored_vertex(*q, color);
        }
        for k in 0..half - 1 {
            let (o0, o1) = (k as u32, k as u32 + 1);
            let (i0, i1) = ((pts.len() - 1 - k) as u32, (pts.len() - 2 - k) as u32);
            mesh.add_triangle(o0, o1, i0);
            mesh.add_triangle(o1, i1, i0);
        }
        p.add(Shape::mesh(mesh));
    }

    // ------------------------------------------------------- CPU rasteriser

    struct Texture {
        w: usize,
        h: usize,
        px: Vec<Color32>, // premultiplied
    }

    impl Texture {
        fn sample(&self, u: f32, v: f32) -> [f32; 4] {
            let x = (u * self.w as f32 - 0.5).clamp(0.0, self.w as f32 - 1.0);
            let y = (v * self.h as f32 - 0.5).clamp(0.0, self.h as f32 - 1.0);
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let at = |xx: usize, yy: usize| self.px[yy * self.w + xx].to_array();
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            let mut out = [0.0; 4];
            for i in 0..4 {
                let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
                let bot = c[i] as f32 * (1.0 - fx) + d[i] as f32 * fx;
                out[i] = (top * (1.0 - fy) + bot * fy) / 255.0;
            }
            out
        }
    }

    struct Raster {
        w: usize,
        h: usize,
        /// Premultiplied RGBA, 0..1.
        buf: Vec<[f32; 4]>,
        textures: HashMap<TextureId, Texture>,
        /// Device pixels per egui point (HiDPI screens: 1.25, 1.5, 2…).
        scale: f32,
    }

    impl Raster {
        /// A canvas of `w`×`h` device pixels.
        #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
        fn new(w: usize, h: usize) -> Self {
            Self::scaled(w, h, 1.0)
        }
        fn scaled(w: usize, h: usize, scale: f32) -> Self {
            Self { w, h, buf: vec![[0.0; 4]; w * h], textures: HashMap::new(), scale }
        }

        fn apply_textures(&mut self, delta: &egui::TexturesDelta) {
            for (id, deltas) in &delta.set {
                for d in deltas {
                    let egui::ImageData::Color(img) = &d.image;
                    let [w, h] = img.resolution();
                    let src = img.pixels();
                    match d.pos {
                        None => {
                            self.textures.insert(*id, Texture { w, h, px: src.to_vec() });
                        }
                        Some([x0, y0]) => {
                            if let Some(t) = self.textures.get_mut(id) {
                                for y in 0..h {
                                    for x in 0..w {
                                        if x0 + x < t.w && y0 + y < t.h {
                                            t.px[(y0 + y) * t.w + x0 + x] = src[y * w + x];
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        fn free_textures(&mut self, delta: &egui::TexturesDelta) {
            for id in &delta.free {
                self.textures.remove(id);
            }
        }

        fn clear(&mut self) {
            self.buf.iter_mut().for_each(|p| *p = [0.0; 4]);
        }

        fn draw(&mut self, prims: &[ClippedPrimitive]) {
            for cp in prims {
                let Primitive::Mesh(mesh) = &cp.primitive else { continue };
                let s = self.scale;
                let clip = Rect::from_min_max(Pos2::new(cp.clip_rect.min.x * s, cp.clip_rect.min.y * s), Pos2::new(cp.clip_rect.max.x * s, cp.clip_rect.max.y * s))
                    .intersect(Rect::from_min_size(Pos2::ZERO, Vec2::new(self.w as f32, self.h as f32)));
                if clip.is_negative() {
                    continue;
                }
                let tex = self.textures.get(&mesh.texture_id).map(|t| t as *const Texture);
                for tri in mesh.indices.chunks_exact(3) {
                    let v = [&mesh.vertices[tri[0] as usize], &mesh.vertices[tri[1] as usize], &mesh.vertices[tri[2] as usize]];
                    // SAFETY: textures are not mutated while rasterising.
                    self.triangle(v, tex.map(|t| unsafe { &*t }), clip);
                }
            }
        }

        fn triangle(&mut self, v: [&egui::epaint::Vertex; 3], tex: Option<&Texture>, clip: Rect) {
            let s = self.scale;
            let (p0, p1, p2) = (v[0].pos * s, v[1].pos * s, v[2].pos * s);
            let area = (p1.x - p0.x) * (p2.y - p0.y) - (p2.x - p0.x) * (p1.y - p0.y);
            if area.abs() < 1e-6 {
                return;
            }
            let inv = 1.0 / area;
            let minx = p0.x.min(p1.x).min(p2.x).max(clip.min.x).floor().max(0.0) as usize;
            let maxx = (p0.x.max(p1.x).max(p2.x).min(clip.max.x).ceil() as usize).min(self.w);
            let miny = p0.y.min(p1.y).min(p2.y).max(clip.min.y).floor().max(0.0) as usize;
            let maxy = (p0.y.max(p1.y).max(p2.y).min(clip.max.y).ceil() as usize).min(self.h);
            let cols: [[f32; 4]; 3] = [0, 1, 2].map(|i| v[i].color.to_array().map(|c| c as f32 / 255.0));
            let solid = tex.is_none() || (v.iter().all(|q| q.uv == egui::epaint::WHITE_UV));
            for y in miny..maxy {
                let py = y as f32 + 0.5;
                for x in minx..maxx {
                    let px = x as f32 + 0.5;
                    let w0 = ((p1.x - px) * (p2.y - py) - (p2.x - px) * (p1.y - py)) * inv;
                    let w1 = ((p2.x - px) * (p0.y - py) - (p0.x - px) * (p2.y - py)) * inv;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let mut c = [0.0f32; 4];
                    for i in 0..4 {
                        c[i] = cols[0][i] * w0 + cols[1][i] * w1 + cols[2][i] * w2;
                    }
                    if !solid {
                        if let Some(t) = tex {
                            let u = v[0].uv.x * w0 + v[1].uv.x * w1 + v[2].uv.x * w2;
                            let vv = v[0].uv.y * w0 + v[1].uv.y * w1 + v[2].uv.y * w2;
                            let s = t.sample(u, vv);
                            for i in 0..4 {
                                c[i] *= s[i];
                            }
                        }
                    }
                    if c[3] <= 0.0 {
                        continue;
                    }
                    let d = &mut self.buf[y * self.w + x];
                    let k = 1.0 - c[3];
                    for i in 0..4 {
                        d[i] = c[i] + d[i] * k;
                    }
                }
            }
        }

        /// Premultiplied BGRA bytes for an ARGB32 X11 visual.
        fn to_bgra(&self) -> Vec<u8> {
            let mut out = Vec::with_capacity(self.w * self.h * 4);
            for p in &self.buf {
                let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                out.extend_from_slice(&[b(p[2]), b(p[1]), b(p[0]), b(p[3])]);
            }
            out
        }
    }

    #[cfg(target_os = "linux")]
    pub use x11::run;
    #[cfg(not(target_os = "linux"))]
    pub use native::run;

    #[cfg(not(target_os = "linux"))]
    mod native;

    #[cfg(target_os = "linux")]
    mod x11 {
    use super::*;
    use x11rb::connection::{Connection, RequestConnection as _};
    use x11rb::protocol::xproto::{
        self, AtomEnum, ColormapAlloc, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ImageFormat,
        PropMode, VisualClass, WindowClass,
    };
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    // ------------------------------------------------------------- X11 glue

    struct Win {
        conn: RustConnection,
        win: u32,
        root: u32,
        gc: u32,
        w: i32,
        h: i32,
        ts_atom: u32,
        active_atom: u32,
        /// Usable area of each monitor (minus panels), in root coordinates.
        areas: Vec<Rect>,
    }

    fn atom(conn: &RustConnection, name: &str) -> Result<u32, Box<dyn std::error::Error>> {
        Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    /// Each monitor's rectangle, trimmed by the desktop's work area (top bar,
    /// docks). Monitors may differ in size and be offset, so the root window's
    /// bounding box is not good enough.
    fn usable_areas(conn: &RustConnection, root: u32) -> Vec<Rect> {
        use x11rb::protocol::randr::ConnectionExt as _;
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
        let monitors: Vec<Rect> = conn
            .randr_get_monitors(root, true)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.monitors.iter().map(|m| rect(m.x as f32, m.y as f32, m.width as f32, m.height as f32)).collect())
            .unwrap_or_default();
        let workarea = atom(conn, "_NET_WORKAREA")
            .ok()
            .and_then(|a| conn.get_property(false, root, a, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok())
            .and_then(|p| {
                let v: Vec<u32> = p.value32()?.collect();
                (v.len() == 4).then(|| rect(v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32))
            });
        monitors
            .into_iter()
            .map(|m| match workarea {
                Some(w) if m.intersects(w) && m.intersect(w).height() > 200.0 => m.intersect(w),
                _ => m,
            })
            .collect()
    }

    fn open_window() -> Result<Win, Box<dyn std::error::Error>> {
        let (conn, sn) = x11rb::connect(None)?;
        let screen = conn.setup().roots[sn].clone();
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|d| d.depth == 32)
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.class == VisualClass::TRUE_COLOR)
            .map(|v| v.visual_id)
            .ok_or("no 32-bit visual (is a compositor running?)")?;
        let cmap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, cmap, screen.root, visual)?;
        let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
        let win = conn.generate_id()?;
        conn.create_window(
            32,
            win,
            screen.root,
            0,
            0,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .colormap(cmap)
                .event_mask(
                    EventMask::KEY_PRESS
                        | EventMask::KEY_RELEASE
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::POINTER_MOTION
                        | EventMask::ENTER_WINDOW
                        | EventMask::FOCUS_CHANGE
                        | EventMask::EXPOSURE
                        | EventMask::STRUCTURE_NOTIFY
                        | EventMask::PROPERTY_CHANGE,
                ),
        )?;
        let utf8 = atom(&conn, "UTF8_STRING")?;
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"clippy-wheel\0clippy\0")?;
        conn.change_property8(PropMode::REPLACE, win, atom(&conn, "_NET_WM_NAME")?, utf8, b"Clippy wheel")?;
        // no decorations
        let motif = atom(&conn, "_MOTIF_WM_HINTS")?;
        conn.change_property32(PropMode::REPLACE, win, motif, motif, &[2, 0, 0, 0, 0])?;
        // utility windows skip GNOME's open/close animations (we do our own)
        let wtype = atom(&conn, "_NET_WM_WINDOW_TYPE_UTILITY")?;
        conn.change_property32(PropMode::REPLACE, win, atom(&conn, "_NET_WM_WINDOW_TYPE")?, AtomEnum::ATOM, &[wtype])?;
        let state: Vec<u32> = ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_SKIP_TASKBAR", "_NET_WM_STATE_SKIP_PAGER"]
            .iter()
            .map(|a| atom(&conn, a))
            .collect::<Result<_, _>>()?;
        conn.change_property32(PropMode::REPLACE, win, atom(&conn, "_NET_WM_STATE")?, AtomEnum::ATOM, &state)?;
        conn.change_property32(PropMode::REPLACE, win, atom(&conn, "_NET_WM_BYPASS_COMPOSITOR")?, AtomEnum::CARDINAL, &[2])?;
        // WM_HINTS: we accept keyboard focus (needed to see Alt released)
        conn.change_property32(PropMode::REPLACE, win, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1, 1, 0, 0, 0, 0, 0, 0, 0])?;
        if let Ok(id) = std::env::var("DESKTOP_STARTUP_ID") {
            conn.change_property8(PropMode::REPLACE, win, atom(&conn, "_NET_STARTUP_ID")?, utf8, id.as_bytes())?;
        }
        let gc = conn.generate_id()?;
        conn.create_gc(gc, win, &CreateGCAux::new())?;
        conn.map_window(win)?;
        conn.flush()?;
        let ts_atom = atom(&conn, "_CLIPPY_TIMESTAMP")?;
        let active_atom = atom(&conn, "_NET_ACTIVE_WINDOW")?;
        let areas = usable_areas(&conn, screen.root);
        Ok(Win { conn, win, root: screen.root, gc, w: w as i32, h: h as i32, ts_atom, active_atom, areas })
    }

    impl Win {
        fn put(&self, x: i32, y: i32, w: usize, h: usize, bgra: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
            let max = self.conn.maximum_request_bytes().saturating_sub(64);
            let rows = (max / (w * 4)).clamp(1, h);
            let mut y0 = 0;
            while y0 < h {
                let n = rows.min(h - y0);
                self.conn.put_image(
                    ImageFormat::Z_PIXMAP,
                    self.win,
                    self.gc,
                    w as u16,
                    n as u16,
                    x as i16,
                    (y + y0 as i32) as i16,
                    0,
                    32,
                    &bgra[y0 * w * 4..(y0 + n) * w * 4],
                )?;
                y0 += n;
            }
            self.conn.flush()?;
            Ok(())
        }

        /// Touch a property to learn the current server time (PropertyNotify).
        fn request_timestamp(&self) {
            let _ = self.conn.change_property8(PropMode::REPLACE, self.win, self.ts_atom, AtomEnum::STRING, b"");
            let _ = self.conn.flush();
        }

        /// Ask the window manager to focus us, as a pager would (GNOME honours
        /// these even under focus-stealing prevention). We need keyboard focus
        /// to see the modifier being released.
        fn activate(&self, time: u32) {
            let ev = xproto::ClientMessageEvent::new(32, self.win, self.active_atom, [2u32, time, 0, 0, 0]);
            let _ = self.conn.send_event(
                false,
                self.root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                ev,
            );
            let _ = self.conn.flush();
        }

        fn keymap_has(&self, keycodes: &[u8]) -> bool {
            self.conn
                .query_keymap()
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|r| keycodes.iter().any(|&k| r.keys[(k / 8) as usize] & (1 << (k % 8)) != 0))
        }
    }

    /// X keycodes (evdev + 8) of the modifiers in the wheel shortcut.
    fn modifier_keycodes(spec: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for p in spec.split('+') {
            out.extend_from_slice(match p {
                "alt" | "option" => &[64, 108][..],
                "ctrl" | "control" => &[37, 105][..],
                "shift" => &[50, 62][..],
                "super" | "cmd" | "meta" => &[133, 134][..],
                _ => &[][..],
            });
        }
        out
    }

    // ---------------------------------------------------------------- main

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        // Single instance: a second trigger while the wheel is up is ignored.
        let sock = config::runtime_path("clippy-wheel.sock");
        if std::os::unix::net::UnixStream::connect(&sock).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&sock);
        let _guard = std::os::unix::net::UnixListener::bind(&sock).ok();

        crate::ensure_daemon();
        let entries = ipc::request(&Request::List { preview_bytes: Some(2048) })?.entries.unwrap_or_default();
        let cfg = Config::load();
        crate::brand::set_theme(&cfg.theme);
        let mods = modifier_keycodes(&cfg.wheel_hotkey);

        let sound = crate::sound::Sound::start(cfg.wheel_sound);
        let x = open_window()?;
        let mut wheel = Wheel {
            clips: clips(entries),
            sel: 0,
            phase: Phase::Opening,
            phase_start: Instant::now(),
            spin: 0.0,
            sticky: mods.is_empty(),
            trash_held: false,
            trash: None,
            bulk: None,
            bulk_commit: false,
            sep: (cfg.bulk_separator(), cfg.bulk_separator_name()),
            logo: None,
            thumb: None,
            lay: Layout { canvas: Rect::NOTHING, center: Pos2::ZERO, cursor: Pos2::ZERO, card: Rect::NOTHING },
        };
        // Render tests: CLIPPY_DEBUG_BULK=1 shows the "paste all" state.
        if std::env::var_os("CLIPPY_DEBUG_BULK").is_some() {
            wheel.bulk = Some(true);
        }
        // Render tests: CLIPPY_DEBUG_TRASH=<slice> shows the trash badge on that slice.
        if let Some(i) = std::env::var("CLIPPY_DEBUG_TRASH").ok().and_then(|v| if v == "hub" { Some(HUB) } else { v.parse().ok() }) {
            wheel.trash = Some((i, Instant::now())); // not "held": pointer moves won't re-aim it
        }
        // Start on the previous clip (item 2): the newest is already on the clipboard.
        if wheel.clips.len() > 1 {
            wheel.sel = 1;
        }
        if let Ok(i) = std::env::var("CLIPPY_DEBUG_WHEEL_SEL").unwrap_or_default().parse::<usize>() {
            if !wheel.clips.is_empty() {
                wheel.sel = i.min(wheel.clips.len() - 1);
            }
        }

        let ctx = egui::Context::default();
        let sample: String = wheel.clips.iter().map(|c| format!("{}{}", c.label, c.preview)).collect();
        crate::fonts::install_for(&ctx, &sample);
        ctx.set_visuals(if pal().dark { egui::Visuals::dark() } else { egui::Visuals::light() });
        let mut raster: Option<Raster> = None;

        // Pointer position in (window, root) coordinates, known once our window is under it.
        let mut origin: Option<(Pos2, Pos2)> = None;
        // Under Wayland, XWayland only learns the pointer position while the
        // pointer is over an X window, so asking for it (QueryPointer) can
        // return a stale spot – often where the previous wheel was, maybe on
        // the other monitor. The enter/motion events the compositor sends
        // once our window is under the pointer are the truth; wait for them,
        // and if we had to guess, move to the real position when it arrives.
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland");
        let guess_after = Duration::from_millis(
            std::env::var("CLIPPY_DEBUG_GUESS_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(if wayland { 150 } else { 0 }),
        );
        let mut trusted = false;
        let mut stale_canvas: Option<Rect> = None;
        let mut win_size = Vec2::new(x.w as f32, x.h as f32);
        let started = Instant::now();
        let mut focused = false;
        let mut dirty = true;
        let dump = std::env::var_os("CLIPPY_WHEEL_DUMP");
        let mut first_paint_logged = false;
        let mut last_sel = wheel.sel;

        // Is the wheel's modifier (Alt) physically held right now?
        let mut mod_down = !wheel.sticky;
        let mut pending: Option<Outcome> = None;
        let debug = std::env::var_os("CLIPPY_DEBUG").is_some();

        let result: Option<Outcome> = loop {
            // ---- events (never block: poll + short sleep)
            while let Some(ev) = x.conn.poll_for_event()? {
                if wheel.phase == Phase::Waiting {
                    // Invisible; only listening for the modifier to be let go.
                    match ev {
                        Event::KeyRelease(e) if mods.contains(&e.detail) => mod_down = false,
                        Event::FocusOut(_) => mod_down = false,
                        Event::KeyPress(e) if e.detail == 9 => {
                            pending = None; // Esc: never mind
                            mod_down = false;
                        }
                        _ => {}
                    }
                    continue;
                }
                match ev {
                    Event::EnterNotify(e) if !trusted => {
                        trusted = true;
                        if raster.is_some() {
                            stale_canvas = Some(wheel.lay.canvas); // we guessed: move to the real spot
                        }
                        origin = Some((Pos2::new(e.event_x as f32, e.event_y as f32), Pos2::new(e.root_x as f32, e.root_y as f32)))
                    }
                    Event::ConfigureNotify(e) => win_size = Vec2::new(e.width as f32, e.height as f32),
                    Event::FocusIn(_) => {
                        if !focused {
                            focused = true;
                            if !mods.is_empty() && !x.keymap_has(&mods) {
                                wheel.sticky = true; // modifier already released: click-to-paste
                                mod_down = false;
                                dirty = true;
                            }
                        }
                    }
                    Event::FocusOut(_) | Event::KeyPress(_) | Event::KeyRelease(_) | Event::ButtonPress(_) | Event::ButtonRelease(_)
                        if dump.is_some() => {}
                    Event::FocusOut(e) if e.mode == xproto::NotifyMode::NORMAL && focused => {
                        if std::env::var_os("CLIPPY_DEBUG").is_some() {
                            eprintln!("clippy wheel: lost focus (detail {:?}) – cancelling", e.detail);
                        }
                        wheel.phase = Phase::Closing { commit: false };
                        wheel.phase_start = Instant::now();
                    }
                    Event::KeyRelease(e) if mods.contains(&e.detail) => {
                        mod_down = false;
                        if !wheel.sticky && matches!(wheel.phase, Phase::Opening | Phase::Open) {
                            wheel.phase = Phase::Closing { commit: !wheel.clips.is_empty() };
                            wheel.phase_start = Instant::now();
                        }
                    }
                    Event::KeyPress(e) => {
                        let commit = |w: &mut Wheel| {
                            w.phase = Phase::Closing { commit: !w.clips.is_empty() };
                            w.phase_start = Instant::now();
                        };
                        if std::env::var_os("CLIPPY_DEBUG").is_some() {
                            eprintln!("clippy wheel: key {} pressed", e.detail);
                        }
                        match e.detail {
                            9 => {
                                wheel.phase = Phase::Closing { commit: false };
                                wheel.phase_start = Instant::now();
                            }
                            36 | 104 | 65 => commit(&mut wheel), // Enter, KP_Enter, Space
                            23 | 114 | 116 => wheel.rotate(1),   // Tab, Right, Down
                            113 | 111 => wheel.rotate(-1),       // Left, Up
                            10..=19 => {
                                wheel.select((e.detail - 10) as usize); // 1..9, 0
                                commit(&mut wheel);
                            }
                            _ => {}
                        }
                        dirty = true;
                    }
                    Event::ButtonPress(e) => {
                        if std::env::var_os("CLIPPY_DEBUG").is_some() {
                            eprintln!("clippy wheel: button {} at {:?} (t={:?})", e.detail, (e.event_x, e.event_y), started.elapsed());
                        }
                        match e.detail {
                            4 => wheel.rotate(-1),
                            5 => wheel.rotate(1),
                            2 => {
                                // middle button: "paste all" if released on the logo
                                let local = raster.is_some().then(|| Pos2::new(e.event_x as f32, e.event_y as f32) - wheel.lay.canvas.min.to_vec2());
                                let on_logo = local.is_some_and(|p| (p - wheel.lay.center).length() <= R_IN);
                                if !wheel.bulk_ids().is_empty() {
                                    wheel.bulk = Some(on_logo);
                                }
                            }
                            3 => {
                                // right button: aim the trash at the slice under the pointer
                                let local = raster.is_some().then(|| Pos2::new(e.event_x as f32, e.event_y as f32) - wheel.lay.canvas.min.to_vec2());
                                wheel.trash_held = true;
                                let target = local.and_then(|p| wheel.trash_target(p));
                                wheel.aim_trash(target);
                            }
                            1 => {
                                let c = wheel.lay.center;
                                let local = raster.is_some().then(|| Pos2::new(e.event_x as f32, e.event_y as f32) - wheel.lay.canvas.min.to_vec2());
                                let hit = local.and_then(|p| wheel.hit(p).filter(|_| (p - c).length() < R_OUT + 20.0));
                                let on_hub = local.is_some_and(|p| (p - c).length() < R_IN);
                                let commit = hit.is_some() || on_hub;
                                if let Some(i) = hit {
                                    wheel.select(i);
                                }
                                // a click anywhere else cancels – never trap the user
                                wheel.phase = Phase::Closing { commit: commit && !wheel.clips.is_empty() };
                                wheel.phase_start = Instant::now();
                            }
                            _ => {}
                        }
                        dirty = true;
                    }
                    Event::MotionNotify(e) => {
                        if !trusted {
                            trusted = true;
                            if raster.is_some() {
                                stale_canvas = Some(wheel.lay.canvas);
                            }
                            origin = Some((Pos2::new(e.event_x as f32, e.event_y as f32), Pos2::new(e.root_x as f32, e.root_y as f32)));
                        } else if raster.is_some() {
                            let p = Pos2::new(e.event_x as f32, e.event_y as f32) - wheel.lay.canvas.min.to_vec2();
                            if let Some(over) = wheel.bulk {
                                let now = (p - wheel.lay.center).length() <= R_IN;
                                if now != over {
                                    wheel.bulk = Some(now);
                                    dirty = true;
                                }
                            }
                            if wheel.trash_held {
                                let target = wheel.trash_target(p);
                                if target != wheel.trash.map(|(i, _)| i) {
                                    wheel.aim_trash(target);
                                    dirty = true;
                                }
                            }
                            if (p - wheel.lay.center).length() > R_IN + 6.0 {
                                if let Some(i) = wheel.hit(p) {
                                    if i != wheel.sel {
                                        wheel.select(i);
                                        dirty = true;
                                    }
                                }
                            }
                        }
                    }
                    Event::ButtonRelease(e) if e.detail == 2 && wheel.bulk.is_some() => {
                        if wheel.bulk.take() == Some(true) && matches!(wheel.phase, Phase::Opening | Phase::Open) {
                            wheel.bulk_commit = true;
                            wheel.phase = Phase::Closing { commit: true };
                            wheel.phase_start = Instant::now();
                        }
                        dirty = true;
                    }
                    Event::ButtonRelease(e) if e.detail == 3 && wheel.trash_held => {
                        wheel.trash_held = false;
                        if let Some((i, _)) = wheel.trash.take() {
                            if matches!(wheel.phase, Phase::Opening | Phase::Open) {
                                if i == HUB {
                                    wheel.clear_all();
                                } else {
                                    wheel.delete(i);
                                }
                                last_sel = wheel.sel; // no tick for the shuffle
                                sound.play(crate::sound::Cue::Delete);
                            }
                        }
                        dirty = true;
                    }
                    Event::Expose(_) => dirty = true,
                    Event::MapNotify(_) => x.request_timestamp(),
                    Event::PropertyNotify(e) if e.atom == x.ts_atom && !focused => x.activate(e.time),
                    _ => {}
                }
            }

            // Pointer position fallback (no enter event yet).
            if origin.is_none() && started.elapsed() >= guess_after {
                if let Ok(Ok(r)) = x.conn.query_pointer(x.win).map(|c| c.reply()) {
                    trusted = !wayland; // on X11 the server always knows
                    if std::env::var_os("CLIPPY_DEBUG").is_some() {
                        eprintln!("clippy wheel: no pointer event after {:?}, asking X: ({}, {})", started.elapsed(), r.root_x, r.root_y);
                    }
                    origin = Some((Pos2::new(r.win_x as f32, r.win_y as f32), Pos2::new(r.root_x as f32, r.root_y as f32)));
                }
            }
            // Never linger: focus never arrived / user walked away.
            if !focused && started.elapsed() > Duration::from_millis(600) && !wheel.sticky {
                wheel.sticky = true;
                mod_down = false; // can't see the keyboard without focus
                dirty = true;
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
                        if wheel.bulk_commit {
                            Outcome::All(wheel.bulk_ids())
                        } else {
                            Outcome::One(wheel.clips[wheel.sel].id)
                        }
                    });
                    if outcome.is_some() && mod_down {
                        // Committed with Alt still held (middle-click "paste all",
                        // a click, Enter…): vanish now, paste once Alt is up.
                        if debug {
                            eprintln!("clippy wheel: waiting for the modifier to be released before pasting");
                        }
                        if raster.is_some() {
                            let c = wheel.lay.canvas;
                            let (w, h) = (c.width() as usize, c.height() as usize);
                            x.put(c.min.x as i32, c.min.y as i32, w, h, &vec![0u8; w * h * 4])?;
                        }
                        pending = outcome;
                        wheel.phase = Phase::Waiting;
                        wheel.phase_start = Instant::now();
                    } else {
                        break outcome;
                    }
                }
                Phase::Waiting if !mod_down || elapsed >= 2500.0 => {
                    if debug {
                        eprintln!("clippy wheel: modifier {} after {elapsed:.0} ms", if mod_down { "still held – pasting anyway" } else { "released" });
                    }
                    break pending.take();
                }
                _ => {}
            }
            // the trash badge pops and wiggles for its first half second
            let badge_moving = wheel.trash.is_some_and(|(_, t)| t.elapsed() < Duration::from_millis(500));
            let animating = !matches!(wheel.phase, Phase::Open) || badge_moving;
            let _ = wheel.spin;

            // ---- paint (only the canvas region around the pointer)
            if let Some(old) = stale_canvas.take() {
                // erase the guessed wheel, then lay out again below
                let (w, h) = (old.width() as usize, old.height() as usize);
                x.put(old.min.x as i32, old.min.y as i32, w, h, &vec![0u8; w * h * 4])?;
                raster = None;
            }
            if let (Some((win_p, root_p)), true) = (origin, raster.is_none()) {
                // Lay out once, against the monitor actually under the pointer.
                // CLIPPY_WHEEL_AT=x,y (root coords): render-test placement without moving the pointer.
                let (win_p, root_p) = match std::env::var("CLIPPY_WHEEL_AT").ok().and_then(|v| {
                    let (a, b) = v.split_once(',')?;
                    Some(Pos2::new(a.trim().parse().ok()?, b.trim().parse().ok()?))
                }) {
                    Some(at) => (at - (root_p - win_p), at),
                    None => (win_p, root_p),
                };
                let offset = root_p - win_p; // window position on the root
                let window = Rect::from_min_size(Pos2::ZERO, win_size);
                let area = x.areas.iter().find(|a| a.contains(root_p)).or(x.areas.first()).map(|a| a.translate(-offset)).unwrap_or(window);
                wheel.lay = layout(win_p, area, window);
                raster = Some(Raster::new(wheel.lay.canvas.width() as usize, wheel.lay.canvas.height() as usize));
                // the genie starts now, from the cursor – not from when the process started
                if !matches!(wheel.phase, Phase::Closing { .. }) {
                    wheel.phase = Phase::Opening;
                    wheel.phase_start = Instant::now();
                }
                dirty = true;
                if std::env::var_os("CLIPPY_DEBUG").is_some() {
                    eprintln!(
                        "clippy wheel: placed at {root_p:?} ({}) after {:?}, area {area:?}, canvas {:?}",
                        if trusted { "pointer event" } else { "guess" },
                        started.elapsed(),
                        wheel.lay.canvas
                    );
                }
            }
            // a pending test capture keeps frames coming until it is taken
            dirty |= dump.is_some();
            if let (Some(raster), true) = (raster.as_mut(), (dirty || animating) && wheel.phase != Phase::Waiting) {
                dirty = false;
                let (cw, ch) = (wheel.lay.canvas.width() as usize, wheel.lay.canvas.height() as usize);
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(cw as f32, ch as f32))),
                    max_texture_side: Some(4096),
                    ..Default::default()
                };
                let out = ctx.run_ui(raw, |ui| wheel.draw(ui));
                raster.apply_textures(&out.textures_delta);
                let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
                raster.clear();
                raster.draw(&prims);
                raster.free_textures(&out.textures_delta);
                let bgra = raster.to_bgra();
                x.put(wheel.lay.canvas.min.x as i32, wheel.lay.canvas.min.y as i32, cw, ch, &bgra)?;
                if !first_paint_logged && std::env::var_os("CLIPPY_DEBUG").is_some() {
                    first_paint_logged = true;
                    eprintln!("clippy wheel: first frame on screen after {:?} (focus: {focused})", crate::START.get().map(|t| t.elapsed()));
                }
                if let Some(path) = &dump {
                    // Wait until the open animation and the font atlas have settled, then
                    // save once and leave without pasting.
                    // (CLIPPY_WHEEL_DUMP_OPENING_MS=n: a frame n ms into the opening animation)
                    let mid_open = std::env::var("CLIPPY_WHEEL_DUMP_OPENING_MS").ok().and_then(|v| v.parse::<u64>().ok());
                    let due = match mid_open {
                        Some(ms) => matches!(wheel.phase, Phase::Opening) && wheel.phase_start.elapsed() >= Duration::from_millis(ms),
                        None => matches!(wheel.phase, Phase::Open) && wheel.phase_start.elapsed() >= Duration::from_millis(650),
                    };
                    if due {
                        let rgba = straight_rgba(&bgra);
                        let _ = image::save_buffer(path, &rgba, cw as u32, ch as u32, image::ColorType::Rgba8);
                        break None;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(if animating { 7 } else { 12 }));
        };

        // Gone first, so focus returns to the app we're pasting into.
        let _ = x.conn.destroy_window(x.win);
        let _ = x.conn.flush();
        drop(x);
        let _ = std::fs::remove_file(&sock);
        sound.finish();
        if std::env::var_os("CLIPPY_DEBUG").is_some() {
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
    }
}
