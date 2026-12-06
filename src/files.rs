//! WAV files in and out, and the sample saved with the session (ADR 0006).

use crate::engine::Shared;
use crate::sample::{Marker, Sample, MAX_CHANNELS};
use nice_plug::params::persist::PersistentField;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

/// The most audio a session saves, in bytes of 32-bit float. A longer sample is left out of
/// the session and only the markers are kept; save it as a file instead.
pub const MAX_SESSION_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pcm16,
    Pcm24,
    Float32,
}

pub fn load_wav(path: &Path) -> Result<Sample, String> {
    let mut reader = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = reader.spec();
    let n = (spec.channels as usize).max(1);
    let interleaved: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, _) => reader.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?,
        (hound::SampleFormat::Int, bits) if (1..=32).contains(&bits) => {
            let scale = 1.0 / (1u64 << (bits - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        }
        (_, bits) => return Err(format!("{bits}-bit samples aren't supported")),
    };
    let out_channels = n.min(MAX_CHANNELS);
    let mut sample = Sample::new(spec.sample_rate, out_channels);
    for frame in interleaved.chunks_exact(n) {
        sample.append_frame(&frame[..out_channels]);
    }
    if sample.channels.len() == 1 {
        sample.to_stereo();
    }
    Ok(sample)
}

/// Writes the range of the sample as a WAV file.
pub fn save_wav(path: &Path, sample: &Sample, range: std::ops::Range<usize>, format: Format) -> Result<(), String> {
    let range = sample.clamp_range(range);
    let (bits, fmt) = match format {
        Format::Pcm16 => (16, hound::SampleFormat::Int),
        Format::Pcm24 => (24, hound::SampleFormat::Int),
        Format::Float32 => (32, hound::SampleFormat::Float),
    };
    let spec = hound::WavSpec { channels: sample.channels.len() as u16, sample_rate: sample.rate, bits_per_sample: bits, sample_format: fmt };
    let mut writer = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for i in range {
        for c in &sample.channels {
            let v = c[i];
            match format {
                Format::Float32 => writer.write_sample(v),
                Format::Pcm16 => writer.write_sample((v.clamp(-1.0, 1.0) * 32767.0).round() as i16),
                Format::Pcm24 => writer.write_sample((v.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32),
            }
            .map_err(|e| e.to_string())?;
        }
    }
    writer.finalize().map_err(|e| e.to_string())
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for ch in text.bytes() {
        if ch == b'=' {
            break;
        }
        let v = ALPHABET.iter().position(|&a| a == ch)? as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// What's saved in the host's session: the audio as base64 of little-endian 32-bit floats,
/// channel after channel, and the markers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedProject {
    pub rate: u32,
    pub channels: usize,
    pub frames: usize,
    pub data: String,
    pub markers: Vec<Marker>,
}

impl SavedProject {
    pub fn capture(shared: &Shared) -> Self {
        let p = shared.lock();
        let s = &p.sample;
        let keep = s.len() * s.channels.len() * 4 <= MAX_SESSION_BYTES;
        let mut saved = Self { rate: s.rate, channels: s.channels.len(), frames: 0, data: String::new(), markers: p.markers.clone() };
        if keep && !s.is_empty() {
            let mut bytes = Vec::with_capacity(s.len() * s.channels.len() * 4);
            for c in &s.channels {
                for v in c {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
            saved.frames = s.len();
            saved.data = base64_encode(&bytes);
        }
        saved
    }

    pub fn restore(&self, shared: &Shared) {
        let mut p = shared.lock();
        let channels = self.channels.clamp(1, MAX_CHANNELS);
        let mut sample = Sample::new(self.rate.max(1), channels);
        if let Some(bytes) = base64_decode(&self.data) {
            if bytes.len() >= self.frames * channels * 4 {
                for (ch, c) in sample.channels.iter_mut().enumerate() {
                    let base = ch * self.frames * 4;
                    c.extend((0..self.frames).map(|i| {
                        let o = base + i * 4;
                        f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
                    }));
                }
            }
        }
        p.sample = sample;
        p.markers = self.markers.iter().filter(|m| m.pos <= p.sample.len()).cloned().collect();
        p.history.clear();
        drop(p);
        shared.touch();
    }
}

/// The persisted field: the session saves and restores the shared project through it.
#[derive(Clone, Default)]
pub struct Store(pub Arc<Shared>);

impl<'a> PersistentField<'a, SavedProject> for Store {
    fn set(&self, new_value: SavedProject) {
        new_value.restore(&self.0);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&SavedProject) -> R,
    {
        f(&SavedProject::capture(&self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("open-wave-editor-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn base64_round_trips_every_length() {
        for n in 0..40usize {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(base64_decode(&base64_encode(&bytes)).unwrap(), bytes);
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
    }

    #[test]
    fn the_session_keeps_the_audio_and_markers() {
        let shared = Shared::with_ring(10);
        {
            let mut p = shared.lock();
            p.sample = Sample { rate: 44_100, channels: vec![vec![0.5, -0.25, 1.0], vec![0.0, 0.125, -1.0]] };
            p.markers.push(Marker { pos: 2, name: "A".into() });
        }
        let saved = SavedProject::capture(&shared);
        let json = serde_json::to_string(&saved).unwrap();
        let back: SavedProject = serde_json::from_str(&json).unwrap();
        let other = Shared::with_ring(10);
        back.restore(&other);
        assert_eq!(other.lock().sample, shared.lock().sample);
        assert_eq!(other.lock().markers.len(), 1);
    }

    #[test]
    fn an_empty_session_restores_to_an_empty_sample() {
        let shared = Shared::with_ring(10);
        SavedProject::default().restore(&shared);
        assert!(shared.lock().sample.is_empty());
    }

    #[test]
    fn a_truncated_save_does_not_panic() {
        let shared = Shared::with_ring(10);
        SavedProject { rate: 48_000, channels: 2, frames: 1000, data: "AAAA".into(), markers: vec![] }.restore(&shared);
        assert!(shared.lock().sample.is_empty());
    }

    #[test]
    fn wav_files_round_trip_in_each_format() {
        let data: Vec<f32> = (0..500).map(|i| (i as f32 * 0.05).sin() * 0.8).collect();
        let s = Sample { rate: 44_100, channels: vec![data.clone(), data.iter().map(|v| -v).collect()] };
        for (format, tolerance) in [(Format::Float32, 0.0), (Format::Pcm24, 1e-6), (Format::Pcm16, 1e-4)] {
            let path = temp(&format!("{format:?}.wav"));
            save_wav(&path, &s, 0..500, format).unwrap();
            let back = load_wav(&path).unwrap();
            std::fs::remove_file(&path).ok();
            assert_eq!(back.rate, 44_100);
            assert_eq!(back.len(), 500);
            for (a, b) in back.channels[1].iter().zip(&s.channels[1]) {
                assert!((a - b).abs() <= tolerance, "{format:?}: {a} {b}");
            }
        }
    }

    #[test]
    fn saving_a_selection_writes_only_it() {
        let s = Sample { rate: 48_000, channels: vec![vec![0.1; 100]; 2] };
        let path = temp("part.wav");
        save_wav(&path, &s, 10..30, Format::Pcm16).unwrap();
        let back = load_wav(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.len(), 20);
    }

    #[test]
    fn mono_files_load_as_stereo() {
        let s = Sample { rate: 48_000, channels: vec![vec![0.5; 10]] };
        let path = temp("mono.wav");
        save_wav(&path, &s, 0..10, Format::Float32).unwrap();
        let back = load_wav(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(back.channels.len(), 2);
        assert_eq!(back.channels[1][0], 0.5);
    }
}
