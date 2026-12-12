//! History, persisted to a private JSON file.
//!
//! Memory stays small whatever gets copied: texts over [`INLINE_MAX`] bytes
//! live in their own file under `texts/` and only a short preview is kept in
//! memory and in `history.json`. The full text is read back only when it is
//! pasted or asked for.

use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::config;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Image,
    /// Copied files: `text` holds their paths, one per line. Only the
    /// pointers are kept – the files themselves are never copied.
    Files,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ImageInfo {
    /// File name inside `config::images_dir()`.
    pub file: String,
    pub w: u32,
    pub h: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub id: u64,
    pub kind: Kind,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageInfo>,
    /// Last copied / used, unix millis.
    pub ts: u64,
    #[serde(default)]
    pub pinned: bool,
    /// Full size in bytes (text may be truncated over IPC).
    #[serde(default)]
    pub size: usize,
    /// Full text lives in `texts/<this file>`; `text` is just its preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(skip)]
    pub hash: u64,
}

/// Texts longer than this are kept on disk, not in memory.
pub const INLINE_MAX: usize = 4096;

fn texts_dir() -> PathBuf {
    config::texts_dir()
}

/// Move files older versions kept permanently into the temp files dir.
fn migrate_legacy_files() {
    for (old, new) in config::legacy_files_dirs() {
        let Ok(list) = std::fs::read_dir(&old) else { continue };
        config::ensure_private_dir(&new);
        for f in list.flatten() {
            let to = new.join(f.file_name());
            // different filesystems (/tmp is tmpfs): copy, then remove
            if std::fs::rename(f.path(), &to).is_err() && std::fs::copy(f.path(), &to).is_ok() {
                let _ = std::fs::remove_file(f.path());
            }
        }
        let _ = std::fs::remove_dir(&old);
    }
}

/// The file a clip owns, if any.
fn owned_file(e: &Entry) -> Option<PathBuf> {
    match (&e.image, &e.blob) {
        (Some(img), _) => Some(config::images_dir().join(&img.file)),
        (None, Some(b)) => Some(texts_dir().join(b)),
        _ => None,
    }
}

/// The longest prefix of `s` that is at most `max` bytes, on a char boundary.
pub fn prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}

fn write_private(path: &std::path::Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .is_ok()
}

/// Move a long text out to its own file; keep a preview in the entry.
fn spill(e: &mut Entry, hash: u64) {
    if e.kind != Kind::Text || e.blob.is_some() || e.text.len() <= INLINE_MAX {
        return;
    }
    config::ensure_private_dir(&texts_dir());
    let file = format!("{hash:016x}.txt");
    if write_private(&texts_dir().join(&file), e.text.as_bytes()) {
        e.size = e.text.len();
        e.text = prefix(&e.text, INLINE_MAX).to_string();
        e.text.shrink_to_fit();
        e.blob = Some(file);
    }
}

/// The entry's complete text (read from the temp files dir for long texts).
/// `None` if that file has been cleared away – never hand out half a clip.
pub fn full_text(e: &Entry) -> Option<String> {
    match &e.blob {
        Some(file) => std::fs::read_to_string(texts_dir().join(file)).ok(),
        None => Some(e.text.clone()),
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn hash_bytes(kind: Kind, b: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    kind.hash(&mut h);
    b.hash(&mut h);
    h.finish()
}

#[derive(Deserialize, Default)]
struct OnDisk {
    next_id: u64,
    entries: Vec<Entry>,
}

/// Borrowing twin of [`OnDisk`]: saving serialises in place, no copy.
#[derive(Serialize)]
struct OnDiskRef<'a> {
    next_id: u64,
    entries: &'a [Entry],
}

pub struct Store {
    /// Newest first.
    pub entries: Vec<Entry>,
    next_id: u64,
    path: PathBuf,
    max_items: usize,
    /// Bumped on every saved change; lets open windows refresh cheaply.
    pub rev: u64,
}

impl Store {
    pub fn load(max_items: usize) -> Self {
        config::ensure_private_dir(&config::data_dir());
        let path = config::data_dir().join("history.json");
        let disk: OnDisk = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut s = Self { entries: disk.entries, next_id: disk.next_id.max(1), path, max_items, rev: 1 };
        let mut migrated = false;
        for e in &mut s.entries {
            e.hash = match e.kind {
                Kind::Text => match &e.blob {
                    // long-text hash is encoded in its file name
                    Some(f) => u64::from_str_radix(f.trim_end_matches(".txt"), 16).unwrap_or(e.id),
                    None => hash_bytes(Kind::Text, e.text.as_bytes()),
                },
                // image hash is encoded in its file name
                Kind::Files => hash_bytes(Kind::Files, e.text.as_bytes()),
                Kind::Image => e
                    .image
                    .as_ref()
                    .and_then(|i| u64::from_str_radix(i.file.trim_end_matches(".png"), 16).ok())
                    .unwrap_or(e.id),
            };
            if e.size == 0 {
                e.size = e.text.len();
            }
            // older histories kept long texts inline: move them out once
            if e.kind == Kind::Text && e.blob.is_none() && e.text.len() > INLINE_MAX {
                spill(e, e.hash);
                migrated = true;
            }
        }
        s.entries.retain(|e| e.kind != Kind::Image || e.image.is_some());
        migrate_legacy_files();
        // Long texts and images live in the temp dir: after a reboot (or the
        // OS's periodic temp clean-up) they are gone, and so are their clips.
        let before = s.entries.len();
        s.entries.retain(|e| owned_file(e).is_none_or(|f| f.exists()));
        // …and files no clip points to any more are removed.
        let keep: std::collections::HashSet<PathBuf> = s.entries.iter().filter_map(owned_file).collect();
        for dir in [config::images_dir(), texts_dir()] {
            for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if !keep.contains(&f.path()) {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
        if migrated || s.entries.len() != before {
            s.save();
        }
        s
    }

    pub fn save(&mut self) {
        self.rev += 1;
        let disk = OnDiskRef { next_id: self.next_id, entries: &self.entries };
        let Ok(json) = serde_json::to_vec(&disk) else { return };
        let tmp = self.path.with_extension("json.tmp");
        if write_private(&tmp, &json) {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    /// Move an existing entry with this hash to the front. Returns true if found.
    fn bump(&mut self, hash: u64) -> bool {
        if let Some(pos) = self.entries.iter().position(|e| e.hash == hash) {
            let mut e = self.entries.remove(pos);
            e.ts = now_ms();
            self.entries.insert(0, e);
            true
        } else {
            false
        }
    }

    fn push(&mut self, mut e: Entry) {
        e.id = self.next_id;
        self.next_id += 1;
        self.entries.insert(0, e);
        self.evict();
    }

    fn evict(&mut self) {
        while self.entries.len() > self.max_items {
            let Some(pos) = self.entries.iter().rposition(|e| !e.pinned) else { break };
            let e = self.entries.remove(pos);
            remove_image_file(&e);
        }
    }

    /// Record a text clip. Returns true if the history changed.
    pub fn add_text(&mut self, text: String) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let hash = hash_bytes(Kind::Text, text.as_bytes());
        if self.entries.first().is_some_and(|e| e.hash == hash) {
            return false;
        }
        if !self.bump(hash) {
            let size = text.len();
            let mut e = Entry { id: 0, kind: Kind::Text, text, image: None, ts: now_ms(), pinned: false, size, blob: None, hash };
            spill(&mut e, hash);
            self.push(e);
        }
        true
    }

    /// Record copied files (as pointers). Returns true if the history changed.
    pub fn add_files(&mut self, paths: &[std::path::PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        let text = paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
        let hash = hash_bytes(Kind::Files, text.as_bytes());
        if self.entries.first().is_some_and(|e| e.hash == hash) {
            return false;
        }
        if !self.bump(hash) {
            let size = crate::fileclip::total_size(paths) as usize;
            self.push(Entry { id: 0, kind: Kind::Files, text, image: None, ts: now_ms(), pinned: false, size, blob: None, hash });
        }
        true
    }

    /// Record an image clip (RGBA8). Returns true if the history changed.
    pub fn add_image(&mut self, w: u32, h: u32, rgba: &[u8]) -> bool {
        let hash = hash_bytes(Kind::Image, rgba);
        if self.entries.first().is_some_and(|e| e.hash == hash) {
            return false;
        }
        if self.bump(hash) {
            return true;
        }
        config::ensure_private_dir(&config::images_dir());
        let file = format!("{hash:016x}.png");
        let path = config::images_dir().join(&file);
        if let Err(e) = image::save_buffer(&path, rgba, w, h, image::ColorType::Rgba8) {
            eprintln!("clippy: could not save image: {e}");
            return false;
        }
        let size = std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0);
        self.push(Entry {
            id: 0,
            kind: Kind::Image,
            text: String::new(),
            blob: None,
            image: Some(ImageInfo { file, w, h }),
            ts: now_ms(),
            pinned: false,
            size,
            hash,
        });
        true
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn touch(&mut self, id: u64) {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let mut e = self.entries.remove(pos);
            e.ts = now_ms();
            self.entries.insert(0, e);
        }
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        match self.entries.iter_mut().find(|e| e.id == id) {
            Some(e) => {
                e.pinned = pinned;
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, id: u64) -> bool {
        match self.entries.iter().position(|e| e.id == id) {
            Some(pos) => {
                let e = self.entries.remove(pos);
                remove_image_file(&e);
                true
            }
            None => false,
        }
    }

    pub fn clear(&mut self, include_pinned: bool) {
        let (keep, drop): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.entries).into_iter().partition(|e| e.pinned && !include_pinned);
        drop.iter().for_each(remove_image_file);
        self.entries = keep;
    }
}

/// Delete the files an entry owns (image PNG or long-text file).
fn remove_image_file(e: &Entry) {
    if let Some(img) = &e.image {
        let _ = std::fs::remove_file(config::images_dir().join(&img.file));
    }
    if let Some(file) = &e.blob {
        let _ = std::fs::remove_file(texts_dir().join(file));
    }
}

/// Load a stored image as RGBA8.
pub fn load_image(info: &ImageInfo) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::open(config::images_dir().join(&info.file)).ok()?.to_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}
