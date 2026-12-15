//! Fonts: Clippy's bundled UI fonts, then system fallbacks so any clip
//! renders properly: colour emoji (🥺, 👍🏽, 👨‍👩‍👧, 🇮🇳), CJK, Indic scripts,
//! and a broad-coverage font for everything else (Greek, Cyrillic, Arabic,
//! Hebrew, symbols…).
//!
//! Fallbacks come after the text font, so ordinary text keeps Clippy's look
//! and only characters the UI font lacks come from them. System fonts are
//! memory-mapped, not read: only the pages for glyphs actually drawn are ever
//! loaded, so a 20 MB CJK font costs nothing until a CJK clip shows up.

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Fallback roles, in priority order. Each takes the first file that exists.
const FALLBACKS: &[(&str, &[&str])] = &[
    (
        "emoji",
        &[
            "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", // Debian / Ubuntu
            "/usr/share/fonts/google-noto-color-emoji-fonts/Noto-COLRv1.ttf", // Fedora
            "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto/NotoColorEmoji.ttf", // Arch
            "/usr/share/fonts/truetype/NotoColorEmoji.ttf",
            "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf",
            "/usr/share/fonts/truetype/twemoji/TwitterColorEmoji-SVGinOT.ttf",
            "/usr/share/fonts/joypixels/JoyPixels.ttf",
            "/System/Library/Fonts/Apple Color Emoji.ttc", // macOS
            "C:\\Windows\\Fonts\\seguiemj.ttf", // Windows
        ],
    ),
    (
        "cjk",
        &[
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJKjp-Regular.otf",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "C:\\Windows\\Fonts\\msyh.ttc",
            "C:\\Windows\\Fonts\\YuGothR.ttc",
            "C:\\Windows\\Fonts\\malgun.ttf",
        ],
    ),
    ("malayalam", &["/usr/share/fonts/truetype/noto/NotoSansMalayalam-Regular.ttf", "/usr/share/fonts/opentype/malayalam/Manjari-Regular.otf", "/usr/share/fonts/truetype/lohit-malayalam/Lohit-Malayalam.ttf", "/usr/share/fonts/google-noto/NotoSansMalayalam-Regular.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    ("devanagari", &["/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf", "/usr/share/fonts/truetype/lohit-devanagari/Lohit-Devanagari.ttf", "/usr/share/fonts/google-noto/NotoSansDevanagari-Regular.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    ("tamil", &["/usr/share/fonts/truetype/noto/NotoSansTamil-Regular.ttf", "/usr/share/fonts/truetype/lohit-tamil/Lohit-Tamil.ttf", "/usr/share/fonts/google-noto/NotoSansTamil-Regular.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    ("telugu", &["/usr/share/fonts/truetype/noto/NotoSansTelugu-Regular.ttf", "/usr/share/fonts/truetype/lohit-telugu/Lohit-Telugu.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    ("kannada", &["/usr/share/fonts/truetype/noto/NotoSansKannada-Regular.ttf", "/usr/share/fonts/truetype/lohit-kannada/Lohit-Kannada.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    ("bengali", &["/usr/share/fonts/truetype/noto/NotoSansBengali-Regular.ttf", "/usr/share/fonts/truetype/lohit-bengali/Lohit-Bengali.ttf", "C:\\Windows\\Fonts\\Nirmala.ttc", "C:\\Windows\\Fonts\\Nirmala.ttf"]),
    (
        "broad",
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "C:\\Windows\\Fonts\\segoeui.ttf",
        ],
    ),
];

/// A read-only memory map of a font file, alive for as long as egui needs it.
struct Mapped {
    ptr: *const u8,
    len: usize,
}

// SAFETY: the mapping is read-only and never mutated; it is unmapped only on drop.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: ptr/len describe a live PROT_READ mapping owned by self.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: unmapping exactly the region mmap / MapViewOfFile returned.
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len)
        };
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::Memory::UnmapViewOfFile(windows_sys::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr as *mut _,
            })
        };
    }
}

#[cfg(windows)]
fn map(path: &Path) -> Option<Mapped> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }
    // SAFETY: a read-only view of a regular file; handles checked and closed
    // (the view keeps the mapping alive until UnmapViewOfFile).
    unsafe {
        let m = CreateFileMappingW(file.as_raw_handle() as _, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
        if m.is_null() {
            return None;
        }
        let view = MapViewOfFile(m, FILE_MAP_READ, 0, 0, 0);
        CloseHandle(m);
        (!view.Value.is_null()).then_some(Mapped { ptr: view.Value as *const u8, len })
    }
}

#[cfg(unix)]
fn map(path: &Path) -> Option<Mapped> {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    if len == 0 {
        return None;
    }
    // SAFETY: mapping a regular file read-only and private; checked for failure.
    let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0) };
    (ptr != libc::MAP_FAILED).then_some(Mapped { ptr: ptr as *const u8, len })
}

/// The fallback files to use, in order (`CLIPPY_EMOJI_FONT` overrides the emoji one).
fn fallback_files() -> Vec<(&'static str, PathBuf)> {
    FALLBACKS
        .iter()
        .filter_map(|(role, paths)| {
            if *role == "emoji" {
                if let Some(p) = std::env::var_os("CLIPPY_EMOJI_FONT") {
                    return Some((*role, PathBuf::from(p)));
                }
            }
            paths.iter().map(PathBuf::from).find(|p| p.is_file()).map(|p| (*role, p))
        })
        .collect()
}

/// Which fallback role a character needs, if the bundled fonts lack it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn role_of(c: char) -> Option<&'static str> {
    let u = c as u32;
    Some(match u {
        0..=0x024F => return None, // Latin: bundled fonts
        0x0900..=0x097F | 0xA8E0..=0xA8FF => "devanagari",
        0x0980..=0x09FF => "bengali",
        0x0B80..=0x0BFF => "tamil",
        0x0C00..=0x0C7F => "telugu",
        0x0C80..=0x0CFF => "kannada",
        0x0D00..=0x0D7F => "malayalam",
        0x1100..=0x11FF | 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F
        | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF => "cjk",
        0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF
        | 0xFE0F | 0x20E3 | 0x1F000..=0x1FAFF => "emoji",
        _ => "broad",
    })
}

/// Install Clippy's fonts with every system fallback (the picker: clips keep
/// arriving while it is open).
pub fn install(ctx: &egui::Context) {
    install_with(ctx, |_| true);
}

/// Install only the fallbacks `text` needs (the wheel: its clips are known
/// up front, and every font skipped is startup time saved).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn install_for(ctx: &egui::Context, text: &str) {
    let needed: std::collections::HashSet<&str> = text.chars().filter_map(role_of).collect();
    install_with(ctx, |role| needed.contains(role));
}

/// The font family of the "Clippy" wordmark (Bricolage Grotesque SemiBold,
/// SIL Open Font License – assets/fonts/OFL.txt; Latin subset).
pub const WORDMARK: &str = "wordmark";

fn install_with(ctx: &egui::Context, wanted: impl Fn(&str) -> bool) {
    let mut defs = FontDefinitions::default();
    defs.font_data.insert(
        WORDMARK.into(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/BricolageGrotesque-SemiBold.ttf"))),
    );
    let mut names = Vec::new();
    for (role, path) in fallback_files().into_iter().filter(|(role, _)| wanted(role)) {
        if let Some(m) = map(&path) {
            let name = format!("system-{role}");
            defs.font_data.insert(name.clone(), Arc::new(FontData::from_blob(Arc::new(m), 0)));
            names.push(name);
        }
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let list = defs.families.entry(family).or_default();
        // right after the main text font, ahead of egui's small bundled
        // monochrome emoji/symbol fonts
        let at = 1.min(list.len());
        for (i, n) in names.iter().enumerate() {
            list.insert(at + i, n.clone());
        }
    }
    let mut wordmark = vec![WORDMARK.to_string()];
    wordmark.extend(defs.families[&FontFamily::Proportional].iter().cloned());
    defs.families.insert(FontFamily::Name(WORDMARK.into()), wordmark);
    ctx.set_fonts(defs);
}

/// Does a char continue the previous visible symbol (so text must never be
/// cut right before it)?
pub fn joins_previous(c: char) -> bool {
    matches!(c,
        '\u{200D}'                    // zero-width joiner
        | '\u{FE00}'..='\u{FE0F}'     // variation selectors (emoji presentation)
        | '\u{1F3FB}'..='\u{1F3FF}'   // skin tones
        | '\u{20E3}'                  // keycap
        | '\u{E0020}'..='\u{E007F}'   // tag sequences (subdivision flags)
        | '\u{0300}'..='\u{036F}'     // combining accents
    )
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn regional(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Split text into visible symbols: emoji sequences (👨‍👩‍👧, 👍🏽, 🇮🇳, 1️⃣)
/// and accented letters stay whole.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn symbols(s: &str) -> Vec<String> {
    let mut symbols: Vec<String> = Vec::new();
    let mut after_zwj = false;
    for c in s.chars() {
        let pair_flag = regional(c)
            && symbols.last().is_some_and(|l| {
                let n = l.chars().filter(|&c| regional(c)).count();
                n == 1 && l.chars().all(regional)
            });
        match symbols.last_mut() {
            Some(last) if after_zwj || joins_previous(c) || pair_flag => last.push(c),
            _ => symbols.push(c.to_string()),
        }
        after_zwj = c == '\u{200D}';
    }
    symbols
}

/// Shorten `s` to at most `max` visible symbols, adding `…` when cut; never
/// splits an emoji sequence.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn truncate(s: &str, max: usize) -> String {
    let symbols = symbols(s);
    if symbols.len() <= max {
        return s.to_string();
    }
    let mut out: String = symbols[..max.saturating_sub(1)].concat();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn never_splits_emoji() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("abcdefghijkl", 10), "abcdefghi…");
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(truncate(&format!("{family}{family}{family}"), 2), format!("{family}…"));
        assert_eq!(truncate("👍🏽👍🏽👍🏽", 2), "👍🏽…");
        assert_eq!(truncate("🇮🇳🇮🇳🇮🇳", 2), "🇮🇳…");
        assert_eq!(truncate("🥺🥺🥺🥺🥺🥺", 10), "🥺🥺🥺🥺🥺🥺");
        assert_eq!(truncate("1\u{FE0F}\u{20E3}x y", 2), "1\u{FE0F}\u{20E3}…");
    }
}
