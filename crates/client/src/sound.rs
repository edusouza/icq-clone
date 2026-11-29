//! Notification sounds.
//!
//! The sounds are synthesized here (original tones, no bundled samples) and
//! written once as WAV files to the temp directory, then played with whatever
//! command-line player the OS offers. This avoids linking native audio
//! libraries; if no player exists, sounds are silently skipped.

use std::f32::consts::PI;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundKind {
    /// A new message arrived: two falling notes.
    Message,
    /// A contact came online: rising chime.
    ContactOnline,
    /// Authorization request or reply.
    Auth,
    /// Incoming file offer.
    FileOffer,
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

const RATE: u32 = 22_050;

/// (frequency Hz, end frequency Hz, duration s, gap after s)
fn notes(kind: SoundKind) -> &'static [(f32, f32, f32, f32)] {
    match kind {
        SoundKind::Message => &[(620.0, 600.0, 0.13, 0.05), (470.0, 430.0, 0.22, 0.0)],
        SoundKind::ContactOnline => &[(523.0, 523.0, 0.09, 0.02), (659.0, 659.0, 0.09, 0.02), (784.0, 784.0, 0.18, 0.0)],
        SoundKind::Auth => &[(880.0, 880.0, 0.08, 0.06), (880.0, 880.0, 0.08, 0.0)],
        SoundKind::FileOffer => &[(392.0, 523.0, 0.25, 0.0)],
    }
}

/// Renders `kind` as 16-bit mono PCM samples.
pub fn synthesize(kind: SoundKind) -> Vec<i16> {
    let mut out = Vec::new();
    for &(f0, f1, dur, gap) in notes(kind) {
        let n = (dur * RATE as f32) as usize;
        let mut phase = 0.0f32;
        for i in 0..n {
            let t = i as f32 / n as f32;
            let f = f0 + (f1 - f0) * t;
            phase += 2.0 * PI * f / RATE as f32;
            // Soft attack/release envelope and a couple of harmonics for a
            // rounder, "voice-like" timbre.
            let env = (t * 25.0).min(1.0) * (1.0 - t).powf(1.5);
            let s = phase.sin() + 0.35 * (2.0 * phase).sin() + 0.12 * (3.0 * phase).sin();
            out.push((s / 1.47 * env * 0.6 * i16::MAX as f32) as i16);
        }
        out.extend(std::iter::repeat(0).take((gap * RATE as f32) as usize));
    }
    out
}

/// Encodes samples as a WAV file.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

fn wav_path(kind: SoundKind) -> std::io::Result<PathBuf> {
    let name = match kind {
        SoundKind::Message => "message",
        SoundKind::ContactOnline => "online",
        SoundKind::Auth => "auth",
        SoundKind::FileOffer => "file",
    };
    let path = std::env::temp_dir().join(format!("icq-clone-{name}-v1.wav"));
    if !path.exists() {
        std::fs::write(&path, wav_bytes(&synthesize(kind)))?;
    }
    Ok(path)
}

fn players(path: &str) -> Vec<Vec<String>> {
    let p = path.to_string();
    if cfg!(target_os = "macos") {
        vec![vec!["afplay".into(), p]]
    } else if cfg!(windows) {
        vec![vec![
            "powershell".into(),
            "-NoProfile".into(),
            "-Command".into(),
            format!("(New-Object Media.SoundPlayer '{}').PlaySync()", p.replace('\'', "''")),
        ]]
    } else {
        vec![
            vec!["paplay".into(), p.clone()],
            vec!["pw-play".into(), p.clone()],
            vec!["aplay".into(), "-q".into(), p.clone()],
            vec!["ffplay".into(), "-nodisp".into(), "-autoexit".into(), "-loglevel".into(), "quiet".into(), p],
        ]
    }
}

/// Plays `kind` in the background (no-op when sounds are disabled).
pub fn play(kind: SoundKind) {
    if !enabled() {
        return;
    }
    std::thread::spawn(move || {
        let Ok(path) = wav_path(kind) else { return };
        let path = path.to_string_lossy().into_owned();
        for cmd in players(&path) {
            let status = Command::new(&cmd[0])
                .args(&cmd[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if matches!(status, Ok(s) if s.success()) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_is_well_formed() {
        let samples = synthesize(SoundKind::Message);
        assert!(samples.len() > RATE as usize / 4);
        let wav = wav_bytes(&samples);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
    }
}
