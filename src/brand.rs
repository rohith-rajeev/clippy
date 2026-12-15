//! Clippy brand: palette + the logo, rasterised from code so the window icon,
//! in-app mark and exported PNGs are always pixel-identical.
//!
//! The mark (flat, 2D): a violet squircle holding a white clipboard – the
//! current clip – over an offset teal card – the history behind it.

pub const NAME: &str = "Clippy";
pub const TAGLINE: &str = "clipboard history at the speed of thought";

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
fn sample(x: f32, y: f32) -> Rgba {
    let (bx, by) = (x, y);
    // optical centring of the card group inside the squircle
    let (x, y) = (x + 0.02, y + 0.03);
    // clip: ink bar straddling the top edge of the card
    if in_rrect(x, y, 0.385, 0.205, 0.565, 0.305, 0.05) {
        return c(color::INK, 1.0);
    }
    // front card: the current clip
    if in_rrect(x, y, 0.255, 0.255, 0.695, 0.775, 0.07) {
        for (ly, lx1) in [(0.465, 0.595), (0.585, 0.515)] {
            if in_rrect(x, y, 0.345, ly - 0.028, lx1, ly + 0.028, 0.028) {
                return c(color::VIOLET, 1.0);
            }
        }
        return c(color::WHITE, 1.0);
    }
    // offset card behind: the history
    if in_rrect(x, y, 0.345, 0.335, 0.785, 0.855, 0.07) {
        return c(color::TEAL, 1.0);
    }
    // squircle background
    if in_rrect(bx, by, 0.0, 0.0, 1.0, 1.0, 0.24) {
        return c(color::VIOLET, 1.0);
    }
    [0.0; 4]
}

/// Render the logo as straight-alpha RGBA8, `size`×`size`, 4×4 supersampled.
pub fn logo_rgba(size: u32) -> Vec<u8> {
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
                    let s = sample(x, y);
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
