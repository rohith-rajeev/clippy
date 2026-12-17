//! Clippy brand: palette + the logo, rasterised from code so the window icon,
//! in-app mark and exported PNGs are always pixel-identical.
//!
//! The mark (flat, 2D): a violet squircle holding a white clipboard – the
//! current clip – over an offset teal card – the history behind it.

pub const NAME: &str = "Clippy";
pub const TAGLINE: &str = "clipboard history at the speed of thought";

/// Where the heart button in the window header goes. One link for every way to
/// chip in: add Buy Me a Coffee later as a button on this page, not as a second icon.
pub const SPONSOR_URL: &str = "https://github.com/sponsors/rohith-rajeev";

/// RGB triples – keep in sync with assets/logo.svg and README.
pub mod color {
    pub const VIOLET: [u8; 3] = [0x7C, 0x5C, 0xFF]; // primary
    pub const TEAL: [u8; 3] = [0x22, 0xD3, 0xC5]; // accent
    pub const SPARK: [u8; 3] = [0xFF, 0xC5, 0x3D]; // highlight / pins
    pub const INK: [u8; 3] = [0x14, 0x12, 0x2B]; // background
    pub const SURFACE: [u8; 3] = [0x1D, 0x1A, 0x3A];
    pub const SURFACE_HI: [u8; 3] = [0x29, 0x24, 0x55];
    pub const TEXT: [u8; 3] = [0xEC, 0xEA, 0xFF];
    pub const MUTED: [u8; 3] = [0x9C, 0x97, 0xC9];
    pub const CORAL: [u8; 3] = [0xF2, 0x5C, 0x7A]; // deleting
    pub const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];
}

/// A colour theme: what the Clippy window and the clip wheel are painted with.
pub struct Theme {
    /// Saved in the config (`theme = "…"`).
    pub id: &'static str,
    pub name: &'static str,
    /// Light themes start from egui's light visuals.
    pub dark: bool,
    /// Selection, active chips, primary buttons.
    pub primary: [u8; 3],
    /// Focus marks, highlights, the selected row's edge, toasts.
    pub accent: [u8; 3],
    /// Starred clips.
    pub star: [u8; 3],
    pub bg: [u8; 3],
    pub surface: [u8; 3],
    pub surface_hi: [u8; 3],
    pub text: [u8; 3],
    pub muted: [u8; 3],
    /// Deleting / clearing.
    pub danger: [u8; 3],
    pub danger_soft: [u8; 3],
    /// Text and icons on `primary` / `accent` fills.
    pub on_primary: [u8; 3],
    pub on_accent: [u8; 3],
    /// The in-app logo: squircle (and the lines on the card), back card,
    /// front card, clip.
    pub logo: [[u8; 3]; 4],
}

const fn hex(v: u32) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Every theme, the default first.
pub static THEMES: [Theme; 8] = [
    Theme {
        id: "violet",
        name: "Violet",
        dark: true,
        primary: color::VIOLET,
        accent: color::TEAL,
        star: color::SPARK,
        bg: color::INK,
        surface: color::SURFACE,
        surface_hi: color::SURFACE_HI,
        text: color::TEXT,
        muted: color::MUTED,
        danger: color::CORAL,
        danger_soft: hex(0xFF9AAE),
        on_primary: color::WHITE,
        on_accent: color::INK,
        logo: [color::VIOLET, color::TEAL, color::WHITE, color::INK],
    },
    Theme {
        id: "graphite",
        name: "Graphite",
        dark: true,
        primary: hex(0x4C7FE0),
        accent: hex(0x6FB2F2),
        star: hex(0xE9B949),
        bg: hex(0x17181B),
        surface: hex(0x202125),
        surface_hi: hex(0x2C2E34),
        text: hex(0xE7E8EB),
        muted: hex(0x8D9099),
        danger: hex(0xE5534B),
        danger_soft: hex(0xF2938C),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0x0E1A2B),
        logo: [hex(0x4C7FE0), hex(0x6FB2F2), hex(0xFFFFFF), hex(0x17181B)],
    },
    Theme {
        id: "midnight",
        name: "Midnight",
        dark: true,
        primary: hex(0x1A9DB5),
        accent: hex(0x4FD1A5),
        star: hex(0xF4C152),
        bg: hex(0x0D1526),
        surface: hex(0x131D33),
        surface_hi: hex(0x1C2A48),
        text: hex(0xE4EAF6),
        muted: hex(0x8899B8),
        danger: hex(0xEF5D6F),
        danger_soft: hex(0xF7A0AA),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0x08261C),
        logo: [hex(0x1A9DB5), hex(0x4FD1A5), hex(0xFFFFFF), hex(0x0D1526)],
    },
    Theme {
        id: "sage",
        name: "Sage",
        dark: true,
        primary: hex(0x4E9A6B),
        accent: hex(0xA7C97F),
        star: hex(0xE5C35C),
        bg: hex(0x131A16),
        surface: hex(0x1A231E),
        surface_hi: hex(0x25322B),
        text: hex(0xE6EDE8),
        muted: hex(0x8FA397),
        danger: hex(0xE06A5A),
        danger_soft: hex(0xF0A89E),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0x17240F),
        logo: [hex(0x4E9A6B), hex(0xA7C97F), hex(0xFFFFFF), hex(0x131A16)],
    },
    Theme {
        id: "ember",
        name: "Ember",
        dark: true,
        primary: hex(0xD9683A),
        accent: hex(0xF2B25C),
        star: hex(0xFFD166),
        bg: hex(0x1A1514),
        surface: hex(0x241D1B),
        surface_hi: hex(0x332926),
        text: hex(0xF2EAE6),
        muted: hex(0xA8968F),
        danger: hex(0xE5484D),
        danger_soft: hex(0xF29A9C),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0x2A1A08),
        logo: [hex(0xD9683A), hex(0xF2B25C), hex(0xFFFFFF), hex(0x1A1514)],
    },
    Theme {
        id: "paper",
        name: "Paper",
        dark: false,
        primary: hex(0x2F63D8),
        accent: hex(0x0E8F7E),
        star: hex(0xC98A00),
        bg: hex(0xF6F6F4),
        surface: hex(0xFFFFFF),
        surface_hi: hex(0xE8E8E5),
        text: hex(0x1C1C1E),
        muted: hex(0x6E6E73),
        danger: hex(0xD33B4B),
        danger_soft: hex(0xE98A95),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0xFFFFFF),
        logo: [hex(0x2F63D8), hex(0x0E8F7E), hex(0xFFFFFF), hex(0x1C1C1E)],
    },
    Theme {
        id: "mono",
        name: "Monochrome",
        dark: true,
        primary: hex(0xEDEDED),
        accent: hex(0xA8A8A8),
        star: hex(0xEDEDED),
        bg: hex(0x101010),
        surface: hex(0x191919),
        surface_hi: hex(0x282828),
        text: hex(0xEDEDED),
        muted: hex(0x8C8C8C),
        danger: hex(0x5E5E5E),
        danger_soft: hex(0x9A9A9A),
        on_primary: hex(0x101010),
        on_accent: hex(0x101010),
        logo: [hex(0xEDEDED), hex(0x7A7A7A), hex(0x101010), hex(0x101010)],
    },
    Theme {
        id: "mono-light",
        name: "Mono Light",
        dark: false,
        primary: hex(0x161616),
        accent: hex(0x4A4A4A),
        star: hex(0x161616),
        bg: hex(0xFFFFFF),
        surface: hex(0xF3F3F3),
        surface_hi: hex(0xE4E4E4),
        text: hex(0x161616),
        muted: hex(0x6B6B6B),
        danger: hex(0x3A3A3A),
        danger_soft: hex(0x8A8A8A),
        on_primary: hex(0xFFFFFF),
        on_accent: hex(0xFFFFFF),
        logo: [hex(0x161616), hex(0x8A8A8A), hex(0xFFFFFF), hex(0xFFFFFF)],
    },
];

static CURRENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The theme in use.
pub fn pal() -> &'static Theme {
    &THEMES[CURRENT.load(std::sync::atomic::Ordering::Relaxed)]
}

/// Switch themes by id (unknown ids: the default).
pub fn set_theme(id: &str) {
    let i = THEMES.iter().position(|t| t.id == id).unwrap_or(0);
    CURRENT.store(i, std::sync::atomic::Ordering::Relaxed);
}

type Rgba = [f32; 4];

fn c(rgb: [u8; 3], a: f32) -> Rgba {
    [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0, a]
}

fn in_rrect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// Colour of the logo at unit coordinates (x, y), front-most layer wins.
/// Flat 2D: three solid colours, no gradients or transparency.
fn sample(x: f32, y: f32, [squircle, back, front, clip]: [[u8; 3]; 4]) -> Rgba {
    let (bx, by) = (x, y);
    // optical centring of the card group inside the squircle
    let (x, y) = (x + 0.02, y + 0.03);
    // clip: ink bar straddling the top edge of the card
    if in_rrect(x, y, 0.385, 0.205, 0.565, 0.305, 0.05) {
        return c(clip, 1.0);
    }
    // front card: the current clip
    if in_rrect(x, y, 0.255, 0.255, 0.695, 0.775, 0.07) {
        for (ly, lx1) in [(0.465, 0.595), (0.585, 0.515)] {
            if in_rrect(x, y, 0.345, ly - 0.028, lx1, ly + 0.028, 0.028) {
                return c(squircle, 1.0);
            }
        }
        return c(front, 1.0);
    }
    // offset card behind: the history
    if in_rrect(x, y, 0.345, 0.335, 0.785, 0.855, 0.07) {
        return c(back, 1.0);
    }
    // squircle background
    if in_rrect(bx, by, 0.0, 0.0, 1.0, 1.0, 0.24) {
        return c(squircle, 1.0);
    }
    [0.0; 4]
}

/// Render the logo (brand colours) as straight-alpha RGBA8, `size`×`size`.
pub fn logo_rgba(size: u32) -> Vec<u8> {
    THEMES[0].logo_rgba(size)
}

impl Theme {
    /// The logo in this theme's colours.
    pub fn logo_rgba(&self, size: u32) -> Vec<u8> {
        logo_with(size, self.logo)
    }

    /// assets/logo.svg in this theme's colours.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn logo_svg(&self) -> String {
        let hex = |c: [u8; 3]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        // one pass per colour, through placeholders so no swap is undone
        let brand = ["#7C5CFF", "#22D3C5", "#FFFFFF", "#14122B"];
        let mut svg = include_str!("../assets/logo.svg").to_string();
        for (i, b) in brand.iter().enumerate() {
            svg = svg.replace(&format!("fill=\"{b}\""), &format!("fill=\"@{i}@\""));
        }
        for (i, c) in self.logo.iter().enumerate() {
            svg = svg.replace(&format!("@{i}@"), &hex(*c));
        }
        svg
    }

    /// The logo as a Windows .ico (PNG frames, 16–256 px).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn logo_ico(&self) -> Vec<u8> {
        use image::ImageEncoder;
        let sizes = [16u32, 24, 32, 48, 64, 128, 256];
        let pngs: Vec<Vec<u8>> = sizes
            .iter()
            .map(|&s| {
                let mut png = Vec::new();
                let _ = image::codecs::png::PngEncoder::new(&mut png).write_image(&self.logo_rgba(s), s, s, image::ExtendedColorType::Rgba8);
                png
            })
            .collect();
        let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
        let mut offset = 6 + 16 * sizes.len() as u32;
        for (s, png) in sizes.iter().zip(&pngs) {
            let d = if *s >= 256 { 0 } else { *s as u8 };
            ico.extend_from_slice(&[d, d, 0, 0, 1, 0, 32, 0]);
            ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
            ico.extend_from_slice(&offset.to_le_bytes());
            offset += png.len() as u32;
        }
        for png in &pngs {
            ico.extend_from_slice(png);
        }
        ico
    }
}

/// Render the logo as straight-alpha RGBA8, `size`×`size`, 4×4 supersampled.
fn logo_with(size: u32, colors: [[u8; 3]; 4]) -> Vec<u8> {
    const SS: u32 = 4;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let n = (SS * SS) as f32;
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    let s = sample(x, y, colors);
                    // premultiply while accumulating
                    acc[0] += s[0] * s[3];
                    acc[1] += s[1] * s[3];
                    acc[2] += s[2] * s[3];
                    acc[3] += s[3];
                }
            }
            let a = acc[3] / n;
            let un = |v: f32| if a > 0.0 { (v / n / a * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 };
            out.extend_from_slice(&[un(acc[0]), un(acc[1]), un(acc[2]), (a * 255.0).round() as u8]);
        }
    }
    out
}

/// Write PNG icons into `dir` (used by `clippy logo` and the installer).
pub fn export_pngs(dir: &std::path::Path, sizes: &[u32]) -> std::io::Result<Vec<std::path::PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    for &s in sizes {
        let path = dir.join(format!("clippy-{s}.png"));
        image::save_buffer(&path, &logo_rgba(s), s, s, image::ColorType::Rgba8)
            .map_err(std::io::Error::other)?;
        written.push(path);
    }
    Ok(written)
}

/// A paperclip outline (the "real file" mark), as a polyline of points
/// centred on (cx, cy), `h` tall, tilted by `angle` radians. Draw it as an
/// open line with a round-ish stroke of about h/9.
pub fn paperclip(cx: f32, cy: f32, h: f32, angle: f32) -> Vec<[f32; 2]> {
    use std::f32::consts::PI;
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(64);
    let line = |pts: &mut Vec<[f32; 2]>, x: f32, y0: f32, y1: f32| {
        pts.push([x, y0]);
        pts.push([x, y1]);
    };
    let arc = |pts: &mut Vec<[f32; 2]>, ox: f32, oy: f32, r: f32, a0: f32, a1: f32| {
        for k in 0..=10 {
            let a = a0 + (a1 - a0) * k as f32 / 10.0;
            pts.push([ox + r * a.cos(), oy + r * a.sin()]);
        }
    };
    // unit clip, y down: inner wire, bottom turn, long right side,
    // top turn, outer left side, big bottom turn, short right end
    // (wires 0.16 apart so it stays a clip, not a blob, at icon sizes)
    line(&mut pts, -0.08, -0.10, 0.22);
    arc(&mut pts, 0.0, 0.22, 0.08, PI, 0.0);
    line(&mut pts, 0.08, 0.22, -0.26);
    arc(&mut pts, -0.08, -0.26, 0.16, 0.0, -PI);
    line(&mut pts, -0.24, -0.26, 0.26);
    arc(&mut pts, 0.0, 0.26, 0.24, PI, 0.0);
    line(&mut pts, 0.24, 0.26, -0.12);
    let (s, c) = angle.sin_cos();
    pts.iter().map(|[x, y]| [cx + (x * c - y * s) * h, cy + (x * s + y * c) * h]).collect()
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    fn luminance(c: [u8; 3]) -> f32 {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
    }

    fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn themes_are_readable() {
        for t in &THEMES {
            assert!(contrast(t.text, t.bg) >= 7.0, "{}: text on background", t.id);
            assert!(contrast(t.text, t.surface_hi) >= 4.5, "{}: text on the selected row", t.id);
            assert!(contrast(t.muted, t.bg) >= 3.0, "{}: muted text", t.id);
            assert!(contrast(t.on_primary, t.primary) >= 3.0, "{}: text on primary", t.id);
            assert!(contrast(t.on_accent, t.accent) >= 2.5, "{}: text on accent", t.id);
            assert_eq!(t.dark, luminance(t.bg) < 0.2, "{}: dark flag", t.id);
        }
        let mut ids: Vec<_> = THEMES.iter().map(|t| t.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), THEMES.len());
    }

    #[test]
    fn themed_icons() {
        let mono = THEMES.iter().find(|t| t.id == "mono").unwrap();
        let svg = mono.logo_svg();
        for brand in ["#7C5CFF", "#22D3C5"] {
            assert!(!svg.contains(brand), "{brand} left in the mono logo");
        }
        assert!(svg.contains("#EDEDED") && svg.contains("#101010"));
        assert_eq!(THEMES[0].logo_svg(), include_str!("../assets/logo.svg").replace("#FFFFFF", "#FFFFFF"));

        let ico = mono.logo_ico();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        let n = ico[4] as usize;
        for i in 0..n {
            let e = &ico[6 + 16 * i..6 + 16 * (i + 1)];
            let len = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
            let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
            assert_eq!(&ico[off..off + 8], b"\x89PNG\r\n\x1a\n");
            assert!(off + len <= ico.len());
        }
    }
}
