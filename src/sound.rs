//! Soft audio cues for the clip wheel: a short sine "pulse" on every selection
//! change (pitch rises around the wheel on a pentatonic scale, so you can hear
//! where you are), and a gentle two-note chirp when a clip is pasted.
//!
//! Samples are synthesised here and played on a background thread, so sound
//! can never slow down or block the wheel: streamed to the system's audio
//! player on Linux (`pw-cat`, `pacat` or `aplay`), played from memory with
//! `PlaySound` on Windows, and with `afplay` on macOS.

#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

const RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug)]
pub enum Cue {
    /// Selection moved to slice `index` (0-based) of `count`.
    Tick(usize, usize),
    /// A clip was chosen.
    Confirm,
    /// A clip was deleted: a soft falling "pop".
    Delete,
}

pub struct Sound {
    tx: Option<Sender<Option<Cue>>>,
    thread: Option<JoinHandle<()>>,
}

impl Sound {
    /// Start the audio thread (no-op when disabled).
    pub fn start(enabled: bool) -> Self {
        if !enabled {
            return Self { tx: None, thread: None };
        }
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("sound".into()).spawn(move || player(rx)).ok();
        Self { tx: Some(tx), thread }
    }

    pub fn play(&self, cue: Cue) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Some(cue));
        }
    }

    /// Let queued cues finish (bounded), then release the player.
    pub fn finish(mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(None);
        }
        if let Some(t) = self.thread.take() {
            let deadline = std::time::Instant::now() + Duration::from_millis(400);
            while !t.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// A mono 16-bit WAV file of `samples`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn wav(samples: &[f32]) -> Vec<u8> {
    let data = to_bytes(samples);
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

/// The latest cue wins (scrolling fast); `None` when told to stop.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn next_cue(rx: &Receiver<Option<Cue>>) -> Option<(Cue, bool)> {
    let mut cue = rx.recv().ok()??;
    let mut quit = false;
    while let Ok(next) = rx.try_recv() {
        match next {
            Some(c) => cue = c,
            None => quit = true,
        }
    }
    Some((cue, quit))
}

#[cfg(windows)]
fn player(rx: Receiver<Option<Cue>>) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
    // the sound being played must stay in memory until the next one replaces it
    let mut playing: Option<(Vec<u8>, std::time::Instant, Duration)> = None;
    while let Some((cue, quit)) = next_cue(&rx) {
        let samples = synth(cue);
        let len = Duration::from_secs_f32(samples.len() as f32 / RATE as f32);
        let w = wav(&samples);
        unsafe { PlaySoundW(w.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
        playing = Some((w, std::time::Instant::now(), len));
        if quit {
            break;
        }
    }
    // let the last cue finish before its memory goes
    if let Some((_w, at, len)) = &playing {
        if let Some(left) = len.checked_sub(at.elapsed()) {
            std::thread::sleep(left.min(Duration::from_millis(400)));
        }
    }
    unsafe { PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0) };
    drop(playing);
}

#[cfg(target_os = "macos")]
fn player(rx: Receiver<Option<Cue>>) {
    let dir = std::env::temp_dir();
    let mut child: Option<Child> = None;
    let mut n = 0u32;
    while let Some((cue, quit)) = next_cue(&rx) {
        n += 1;
        let file = dir.join(format!("clippy-cue-{}-{n}.wav", std::process::id()));
        if std::fs::write(&file, wav(&synth(cue))).is_err() {
            break;
        }
        if let Some(mut c) = child.take() {
            let _ = c.kill(); // only the latest tick matters
            let _ = c.wait();
        }
        child = Command::new("afplay").arg(&file).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
        // afplay has opened it once it is running; the name can go
        let f = file.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let _ = std::fs::remove_file(f);
        });
        if quit {
            break;
        }
    }
    if let Some(mut c) = child {
        let _ = c.wait(); // the last cue plays out (it is short)
    }
}

#[cfg(target_os = "linux")]
fn spawn_player() -> Option<Child> {
    let rate = RATE.to_string();
    let candidates: [(&str, Vec<String>); 3] = [
        (
            "pw-cat",
            vec!["--playback", "--raw", "--format=s16", &format!("--rate={rate}"), "--channels=1", "--latency=15ms", "--volume=0.9", "-"]
                .into_iter()
                .map(String::from)
                .collect(),
        ),
        (
            "pacat",
            vec!["--raw", "--format=s16le", &format!("--rate={rate}"), "--channels=1", "--latency-msec=15"]
                .into_iter()
                .map(String::from)
                .collect(),
        ),
        (
            "aplay",
            vec!["-q", "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", "1", "--buffer-time=40000", "-"]
                .into_iter()
                .map(String::from)
                .collect(),
        ),
    ];
    for (bin, args) in candidates {
        if let Ok(child) = Command::new(bin).args(&args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            return Some(child);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn player(rx: Receiver<Option<Cue>>) {
    let Some(mut child) = spawn_player() else { return };
    let Some(mut stdin) = child.stdin.take() else { return };
    // Prime the stream with a little silence so the first tick isn't clipped.
    let _ = stdin.write_all(&to_bytes(&vec![0.0; (RATE / 100) as usize]));
    while let Ok(msg) = rx.recv() {
        let Some(mut cue) = msg else { break };
        // Scrolling fast? Only the latest tick matters.
        let mut quit = false;
        while let Ok(next) = rx.try_recv() {
            match next {
                Some(c) => cue = c,
                None => quit = true,
            }
        }
        if stdin.write_all(&to_bytes(&synth(cue))).is_err() {
            break;
        }
        let _ = stdin.flush();
        if quit {
            break;
        }
    }
    drop(stdin); // EOF: the player drains its buffer and exits by itself
}

fn to_bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect()
}

/// Major-pentatonic steps: pleasant whatever the order.
const SCALE: [f32; 10] = [0.0, 2.0, 4.0, 7.0, 9.0, 12.0, 14.0, 16.0, 19.0, 21.0];

fn note(freq: f32, ms: f32, amp: f32, decay_ms: f32) -> Vec<f32> {
    let n = (RATE as f32 * ms / 1000.0) as usize;
    let tau = decay_ms / 1000.0;
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let attack = (t / 0.0025).min(1.0); // 2.5 ms: no click
            let env = attack * (-t / tau).exp();
            let w = std::f32::consts::TAU * freq * t;
            amp * env * (w.sin() + 0.18 * (2.0 * w).sin())
        })
        .collect()
}

pub fn synth(cue: Cue) -> Vec<f32> {
    let base = 620.0;
    match cue {
        Cue::Tick(i, n) => {
            // Up to 10 slices: pentatonic steps. More: the same range, finer
            // (chromatic) steps, so pitch still rises steadily around the wheel.
            let semi = if n <= SCALE.len() {
                SCALE[i % SCALE.len()]
            } else {
                (i as f32 * SCALE[SCALE.len() - 1] / (n - 1) as f32).round()
            };
            note(base * 2f32.powf(semi / 12.0), 55.0, 0.13, 13.0)
        }
        Cue::Confirm => {
            // two quick rising notes, slightly overlapped
            let a = note(base * 2f32.powf(12.0 / 12.0), 70.0, 0.10, 22.0);
            let b = note(base * 2f32.powf(19.0 / 12.0), 120.0, 0.11, 35.0);
            let offset = (RATE as f32 * 0.045) as usize;
            let mut out = vec![0.0; (offset + b.len()).max(a.len())];
            for (i, s) in a.iter().enumerate() {
                out[i] += s;
            }
            for (i, s) in b.iter().enumerate() {
                out[offset + i] += s;
            }
            out
        }
        Cue::Delete => {
            // two quick falling notes – the inverse of Confirm, a little softer
            let a = note(base * 2f32.powf(14.0 / 12.0), 60.0, 0.09, 18.0);
            let b = note(base * 2f32.powf(5.0 / 12.0), 110.0, 0.10, 30.0);
            let offset = (RATE as f32 * 0.040) as usize;
            let mut out = vec![0.0; (offset + b.len()).max(a.len())];
            for (i, s) in a.iter().enumerate() {
                out[i] += s;
            }
            for (i, s) in b.iter().enumerate() {
                out[offset + i] += s;
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cues_are_short_and_quiet() {
        for cue in [Cue::Tick(0, 10), Cue::Tick(9, 10), Cue::Tick(19, 20), Cue::Confirm, Cue::Delete] {
            let s = synth(cue);
            let secs = s.len() as f32 / RATE as f32;
            let peak = s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(secs <= 0.2, "{cue:?} lasts {secs}s");
            assert!(peak > 0.02 && peak < 0.3, "{cue:?} peak {peak}");
            // starts silent (no click)
            assert!(s[0].abs() < 0.001);
        }
    }
}
