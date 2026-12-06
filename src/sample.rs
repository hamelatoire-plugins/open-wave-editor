//! The audio being edited and the edits that change it (ADR 0003). Everything here is plain
//! data and pure functions, so the tests cover it without a host.

use serde::{Deserialize, Serialize};

pub const MAX_CHANNELS: usize = 2;
/// Undo is skipped above this many frames, as Edison does for large samples.
pub const UNDO_LIMIT_FRAMES: usize = 16_000_000;
/// How many undo steps are kept.
pub const UNDO_DEPTH: usize = 10;

/// A marker in the sample. A region runs from one marker to the next.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub pos: usize,
    pub name: String,
}

/// The audio: one `Vec` per channel, all the same length.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl Default for Sample {
    fn default() -> Self {
        Self { rate: 48_000, channels: vec![Vec::new(), Vec::new()] }
    }
}

/// A selection: `start..end` in frames.
pub type Range = std::ops::Range<usize>;

impl Sample {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self { rate, channels: vec![Vec::new(); channels.clamp(1, MAX_CHANNELS)] }
    }

    pub fn len(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn seconds(&self) -> f32 {
        self.len() as f32 / self.rate.max(1) as f32
    }

    /// The range clamped to the sample, and ordered.
    pub fn clamp_range(&self, r: Range) -> Range {
        let len = self.len();
        r.start.min(len)..r.end.min(len).max(r.start.min(len))
    }

    pub fn peak(&self, r: Range) -> f32 {
        let r = self.clamp_range(r);
        self.channels.iter().flat_map(|c| c[r.clone()].iter()).fold(0.0f32, |m, v| m.max(v.abs()))
    }

    /// The smallest and largest value across channels in a range, for drawing.
    pub fn min_max(&self, r: Range, channel: Option<usize>) -> (f32, f32) {
        let r = self.clamp_range(r);
        let mut lo = 0.0f32;
        let mut hi = 0.0f32;
        for (i, c) in self.channels.iter().enumerate() {
            if channel.is_some_and(|ch| ch != i) {
                continue;
            }
            for &v in &c[r.clone()] {
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
        (lo, hi)
    }

    pub fn append_frame(&mut self, frame: &[f32]) {
        for (i, c) in self.channels.iter_mut().enumerate() {
            c.push(frame.get(i).copied().unwrap_or_else(|| frame.first().copied().unwrap_or(0.0)));
        }
    }

    /// The mono mix of a frame, for analysis.
    pub fn mono_at(&self, i: usize) -> f32 {
        let n = self.channels.len() as f32;
        self.channels.iter().map(|c| c.get(i).copied().unwrap_or(0.0)).sum::<f32>() / n
    }

    /// Reads the sample at a fractional frame with linear interpolation.
    pub fn read(&self, pos: f64, channel: usize) -> f32 {
        let c = &self.channels[channel.min(self.channels.len() - 1)];
        let i = pos.floor() as usize;
        if i >= c.len() {
            return 0.0;
        }
        let f = (pos - i as f64) as f32;
        let b = c.get(i + 1).copied().unwrap_or(c[i]);
        c[i] + (b - c[i]) * f
    }

    // ---- Clipboard-style edits ------------------------------------------------------------

    pub fn copy(&self, r: Range) -> Sample {
        let r = self.clamp_range(r);
        Sample { rate: self.rate, channels: self.channels.iter().map(|c| c[r.clone()].to_vec()).collect() }
    }

    /// Removes the range, shortening the sample. Returns where markers after it should move.
    pub fn delete(&mut self, r: Range) {
        let r = self.clamp_range(r);
        for c in &mut self.channels {
            c.drain(r.clone());
        }
    }

    /// Silences the range, keeping the length.
    pub fn clear(&mut self, r: Range) {
        let r = self.clamp_range(r);
        for c in &mut self.channels {
            c[r.clone()].fill(0.0);
        }
    }

    /// Keeps only the range.
    pub fn trim(&mut self, r: Range) {
        let r = self.clamp_range(r);
        for c in &mut self.channels {
            *c = c[r.clone()].to_vec();
        }
    }

    pub fn insert_silence(&mut self, at: usize, frames: usize) {
        let at = at.min(self.len());
        for c in &mut self.channels {
            c.splice(at..at, std::iter::repeat(0.0).take(frames));
        }
    }

    /// Fits clip's channels to this sample's: mono clips go to every channel, extra channels
    /// are dropped, and a different sample rate is resampled.
    fn fit(&self, clip: &Sample) -> Vec<Vec<f32>> {
        let ratio = clip.rate as f64 / self.rate.max(1) as f64;
        let frames = ((clip.len() as f64) / ratio).round() as usize;
        (0..self.channels.len())
            .map(|ch| {
                let src = clip.channels.get(ch).or_else(|| clip.channels.first());
                (0..frames)
                    .map(|i| match src {
                        Some(_) => {
                            let tmp = Sample { rate: clip.rate, channels: vec![src.unwrap().clone()] };
                            tmp.read(i as f64 * ratio, 0)
                        }
                        None => 0.0,
                    })
                    .collect()
            })
            .collect()
    }

    fn fit_fast(&self, clip: &Sample) -> Vec<Vec<f32>> {
        if clip.rate == self.rate {
            (0..self.channels.len())
                .map(|ch| clip.channels.get(ch).or_else(|| clip.channels.first()).cloned().unwrap_or_default())
                .collect()
        } else {
            self.fit(clip)
        }
    }

    /// Inserts the clip at a frame.
    pub fn paste_insert(&mut self, at: usize, clip: &Sample) {
        let at = at.min(self.len());
        let data = self.fit_fast(clip);
        for (c, d) in self.channels.iter_mut().zip(data) {
            c.splice(at..at, d);
        }
    }

    /// Overwrites from a frame on, growing the sample if the clip runs past the end.
    pub fn paste_replace(&mut self, at: usize, clip: &Sample) {
        let at = at.min(self.len());
        let data = self.fit_fast(clip);
        for (c, d) in self.channels.iter_mut().zip(data) {
            for (i, v) in d.into_iter().enumerate() {
                match c.get_mut(at + i) {
                    Some(slot) => *slot = v,
                    None => c.push(v),
                }
            }
        }
    }

    /// Adds the clip to what's there from a frame on.
    pub fn paste_mix(&mut self, at: usize, clip: &Sample) {
        let at = at.min(self.len());
        let data = self.fit_fast(clip);
        for (c, d) in self.channels.iter_mut().zip(data) {
            for (i, v) in d.into_iter().enumerate() {
                match c.get_mut(at + i) {
                    Some(slot) => *slot += v,
                    None => c.push(v),
                }
            }
        }
    }

    // ---- Processing -----------------------------------------------------------------------

    pub fn reverse(&mut self, r: Range) {
        let r = self.clamp_range(r);
        for c in &mut self.channels {
            c[r.clone()].reverse();
        }
    }

    pub fn gain(&mut self, r: Range, gain: f32) {
        let r = self.clamp_range(r);
        for c in &mut self.channels {
            for v in &mut c[r.clone()] {
                *v *= gain;
            }
        }
    }

    pub fn invert(&mut self, r: Range) {
        self.gain(r, -1.0);
    }

    /// Scales the range so its peak reaches `target` (linear). Returns the gain used.
    pub fn normalize(&mut self, r: Range, target: f32) -> f32 {
        let peak = self.peak(r.clone());
        if peak <= 1e-9 {
            return 1.0;
        }
        let g = target / peak;
        self.gain(r, g);
        g
    }

    /// A fade from silence to full over the range, logarithmic like Edison's: the gain follows
    /// a curve that is steeper at the start.
    pub fn fade_in(&mut self, r: Range) {
        let r = self.clamp_range(r);
        let n = r.len().max(1) as f32;
        for c in &mut self.channels {
            for (i, v) in c[r.clone()].iter_mut().enumerate() {
                *v *= fade_curve(i as f32 / n);
            }
        }
    }

    pub fn fade_out(&mut self, r: Range) {
        let r = self.clamp_range(r);
        let n = r.len().max(1) as f32;
        for c in &mut self.channels {
            for (i, v) in c[r.clone()].iter_mut().enumerate() {
                *v *= fade_curve(1.0 - (i as f32 + 1.0) / n);
            }
        }
    }

    /// Removes the DC offset of the range.
    pub fn center(&mut self, r: Range) {
        let r = self.clamp_range(r);
        if r.is_empty() {
            return;
        }
        for c in &mut self.channels {
            let mean = c[r.clone()].iter().map(|&v| v as f64).sum::<f64>() / r.len() as f64;
            for v in &mut c[r.clone()] {
                *v -= mean as f32;
            }
        }
    }

    pub fn swap_channels(&mut self) {
        if self.channels.len() == 2 {
            self.channels.swap(0, 1);
        }
    }

    /// Mixes the channels into one and copies it to all of them.
    pub fn to_mono(&mut self) {
        let len = self.len();
        let mono: Vec<f32> = (0..len).map(|i| self.mono_at(i)).collect();
        for c in &mut self.channels {
            c.clone_from(&mono);
        }
    }

    /// Mono-to-stereo: a one-channel sample becomes two identical ones.
    pub fn to_stereo(&mut self) {
        if self.channels.len() == 1 {
            let c = self.channels[0].clone();
            self.channels.push(c);
        }
    }

    /// Silences everything under the threshold (linear), with a short release so it doesn't
    /// click.
    pub fn gate(&mut self, r: Range, threshold: f32) {
        let r = self.clamp_range(r);
        let release = (self.rate as f32 * 0.01).max(1.0);
        let decay = (-1.0 / release).exp();
        for c in &mut self.channels {
            let mut env = 0.0f32;
            for v in &mut c[r.clone()] {
                env = if v.abs() > threshold { 1.0 } else { env * decay };
                *v *= env;
            }
        }
    }

    /// Removes the silent stretches at both ends of the range, under the threshold (linear).
    /// Returns the kept range.
    pub fn trim_noise(&mut self, threshold: f32) -> Range {
        let len = self.len();
        let loud = |i: usize| self.channels.iter().any(|c| c[i].abs() > threshold);
        let start = (0..len).find(|&i| loud(i)).unwrap_or(len);
        let end = (0..len).rev().find(|&i| loud(i)).map_or(start, |i| i + 1);
        self.trim(start..end);
        start..end
    }

    /// Changes speed and pitch together by resampling the range. `ratio` above 1 makes it
    /// shorter and higher. Returns the new length of the range.
    pub fn resample_range(&mut self, r: Range, ratio: f64) -> usize {
        let r = self.clamp_range(r);
        if r.is_empty() || ratio <= 0.0 {
            return r.len();
        }
        let out = ((r.len() as f64) / ratio).round().max(1.0) as usize;
        for c in &mut self.channels {
            let src = Sample { rate: self.rate, channels: vec![c[r.clone()].to_vec()] };
            let new: Vec<f32> = (0..out).map(|i| src.read(i as f64 * ratio, 0)).collect();
            c.splice(r.clone(), new);
        }
        out
    }

    /// A short crossfade across a cut so removing a range doesn't click.
    pub fn smooth_at(&mut self, at: usize, frames: usize) {
        let at = at.min(self.len());
        let n = frames.min(at).min(self.len() - at);
        for c in &mut self.channels {
            for i in 0..n {
                let t = (i as f32 + 0.5) / n as f32;
                let a = c[at - n + i];
                let b = c[at + i];
                // Blend the tail before the cut towards the audio after it.
                c[at - n + i] = a * (1.0 - t) + b * t;
            }
        }
    }

    /// The nearest frame at or around `pos` where the mix crosses zero, within a window.
    pub fn snap_to_zero(&self, pos: usize, window: usize) -> usize {
        let len = self.len();
        if len < 2 {
            return pos.min(len);
        }
        let pos = pos.min(len - 1);
        for d in 0..=window {
            for p in [pos.checked_sub(d), pos.checked_add(d)].into_iter().flatten() {
                if p + 1 < len && (self.mono_at(p) <= 0.0) != (self.mono_at(p + 1) <= 0.0) {
                    return p;
                }
            }
        }
        pos
    }

    /// Finds onsets as frames where short-term energy jumps. `sensitivity` is from 0 (only the
    /// biggest jumps) to 1 (many slices). Always includes frame 0 only if it's an onset.
    pub fn detect_onsets(&self, sensitivity: f32) -> Vec<usize> {
        let hop = (self.rate as usize / 200).max(32); // 5 ms
        let n = self.len() / hop;
        if n < 3 {
            return Vec::new();
        }
        let env: Vec<f32> = (0..n)
            .map(|b| {
                let s = b * hop;
                (s..s + hop).map(|i| self.mono_at(i).powi(2)).sum::<f32>() / hop as f32
            })
            .collect();
        let global = env.iter().cloned().fold(0.0f32, f32::max);
        if global <= 1e-12 {
            return Vec::new();
        }
        let ratio = 1.5 + (1.0 - sensitivity.clamp(0.0, 1.0)) * 10.0;
        let min_gap = (self.rate as usize / 10) / hop; // 100 ms
        let mut out: Vec<usize> = Vec::new();
        let mut last = usize::MAX;
        for b in 1..n {
            let before = env[b.saturating_sub(8)..b].iter().sum::<f32>() / b.min(8) as f32;
            if env[b] > before * ratio + global * 1e-4 && env[b] > global * 0.01 && (last == usize::MAX || b - last >= min_gap)
            {
                out.push(b * hop);
                last = b;
            }
        }
        out
    }
}

fn fade_curve(t: f32) -> f32 {
    // 0 at t = 0, 1 at t = 1, steeper at the start: a log-like curve without a singularity.
    let t = t.clamp(0.0, 1.0);
    (1.0 + 9.0 * t).log10()
}

/// Edits one at a time with an undo history of full copies.
#[derive(Debug, Default)]
pub struct History {
    steps: Vec<(String, Sample, Vec<Marker>)>,
}

impl History {
    pub fn push(&mut self, label: &str, sample: &Sample, markers: &[Marker]) {
        if sample.len() > UNDO_LIMIT_FRAMES {
            self.steps.clear();
            return;
        }
        if self.steps.len() == UNDO_DEPTH {
            self.steps.remove(0);
        }
        self.steps.push((label.to_owned(), sample.clone(), markers.to_vec()));
    }

    pub fn pop(&mut self) -> Option<(String, Sample, Vec<Marker>)> {
        self.steps.pop()
    }

    pub fn last_label(&self) -> Option<&str> {
        self.steps.last().map(|s| s.0.as_str())
    }

    pub fn clear(&mut self) {
        self.steps.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Sample {
        let c: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
        Sample { rate: 48_000, channels: vec![c.clone(), c] }
    }

    #[test]
    fn delete_shortens_and_clear_keeps_length() {
        let mut s = ramp(100);
        s.delete(10..20);
        assert_eq!(s.len(), 90);
        s.clear(0..10);
        assert_eq!(s.len(), 90);
        assert!(s.channels[0][..10].iter().all(|&v| v == 0.0));
    }

    #[test]
    fn trim_keeps_only_the_selection() {
        let mut s = ramp(100);
        s.trim(25..50);
        assert_eq!(s.len(), 25);
        assert!((s.channels[0][0] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn copy_then_paste_insert_grows_by_the_clip() {
        let mut s = ramp(100);
        let clip = s.copy(0..10);
        s.paste_insert(50, &clip);
        assert_eq!(s.len(), 110);
        assert_eq!(s.channels[0][50], 0.0);
    }

    #[test]
    fn paste_replace_overwrites_and_grows_past_the_end() {
        let mut s = ramp(100);
        let clip = s.copy(0..20);
        s.paste_replace(90, &clip);
        assert_eq!(s.len(), 110);
        assert_eq!(s.channels[0][90], 0.0);
    }

    #[test]
    fn paste_mix_adds() {
        let mut s = ramp(10);
        let clip = s.copy(5..10);
        s.paste_mix(0, &clip);
        assert!((s.channels[0][0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn paste_resamples_to_this_rate() {
        let mut s = ramp(100);
        let mut clip = ramp(100);
        clip.rate = 24_000;
        s.paste_insert(0, &clip);
        assert_eq!(s.len(), 300);
    }

    #[test]
    fn mono_clip_pastes_into_both_channels() {
        let mut s = ramp(10);
        let clip = Sample { rate: 48_000, channels: vec![vec![1.0; 4]] };
        s.paste_insert(0, &clip);
        assert_eq!(s.channels[1][..4], [1.0; 4]);
    }

    #[test]
    fn normalize_hits_the_target() {
        let mut s = ramp(100);
        s.gain(0..100, 0.25);
        s.normalize(0..100, 1.0);
        assert!((s.peak(0..100) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn normalizing_silence_does_nothing() {
        let mut s = Sample { rate: 48_000, channels: vec![vec![0.0; 10]; 2] };
        assert_eq!(s.normalize(0..10, 1.0), 1.0);
    }

    #[test]
    fn fades_reach_silence_and_full() {
        let mut s = Sample { rate: 48_000, channels: vec![vec![1.0; 1000]; 2] };
        s.fade_in(0..1000);
        assert!(s.channels[0][0] < 0.01);
        assert!(s.channels[0][999] > 0.99);
        let mut s = Sample { rate: 48_000, channels: vec![vec![1.0; 1000]; 2] };
        s.fade_out(0..1000);
        assert!(s.channels[0][999] < 0.01);
        assert!(s.channels[0][0] > 0.99);
    }

    #[test]
    fn center_removes_dc() {
        let mut s = Sample { rate: 48_000, channels: vec![vec![0.5; 100]; 2] };
        s.center(0..100);
        assert!(s.channels[0].iter().all(|v| v.abs() < 1e-6));
    }

    #[test]
    fn reverse_twice_is_identity() {
        let mut s = ramp(64);
        let orig = s.clone();
        s.reverse(10..50);
        assert_ne!(s, orig);
        s.reverse(10..50);
        assert_eq!(s, orig);
    }

    #[test]
    fn swap_and_mono() {
        let mut s = Sample { rate: 48_000, channels: vec![vec![1.0; 4], vec![0.0; 4]] };
        s.swap_channels();
        assert_eq!(s.channels[0][0], 0.0);
        s.to_mono();
        assert_eq!(s.channels[0], s.channels[1]);
        assert_eq!(s.channels[0][0], 0.5);
    }

    #[test]
    fn insert_silence_adds_frames() {
        let mut s = ramp(10);
        s.insert_silence(5, 7);
        assert_eq!(s.len(), 17);
        assert_eq!(s.channels[0][5], 0.0);
    }

    #[test]
    fn trim_noise_cuts_the_quiet_ends() {
        let mut data = vec![0.0; 100];
        data[40..60].fill(0.8);
        let mut s = Sample { rate: 48_000, channels: vec![data.clone(), data] };
        assert_eq!(s.trim_noise(0.1), 40..60);
        assert_eq!(s.len(), 20);
    }

    #[test]
    fn gate_silences_quiet_parts() {
        let mut data = vec![0.01; 48_000];
        data[..100].fill(0.9);
        let mut s = Sample { rate: 48_000, channels: vec![data.clone(), data] };
        s.gate(0..48_000, 0.1);
        assert!(s.channels[0][47_000].abs() < 1e-6);
        assert!(s.channels[0][50] > 0.8);
    }

    #[test]
    fn resample_range_changes_length_by_the_ratio() {
        let mut s = ramp(1000);
        let n = s.resample_range(0..1000, 2.0);
        assert_eq!(n, 500);
        assert_eq!(s.len(), 500);
    }

    #[test]
    fn snapping_finds_a_zero_crossing() {
        let data: Vec<f32> = (0..200).map(|i| (i as f32 * 0.1).sin()).collect();
        let s = Sample { rate: 48_000, channels: vec![data] };
        let p = s.snap_to_zero(50, 40);
        assert!(s.mono_at(p).abs() < 0.12);
    }

    #[test]
    fn onsets_are_found_at_the_hits() {
        let rate = 48_000usize;
        let mut data = vec![0.0f32; rate * 2];
        for hit in [0, 24_000 + 12_000, 72_000] {
            for i in 0..2_000 {
                data[hit + i] = (i as f32 * 0.3).sin() * (1.0 - i as f32 / 2_000.0);
            }
        }
        let s = Sample { rate: rate as u32, channels: vec![data] };
        let onsets = s.detect_onsets(0.7);
        assert!(onsets.len() >= 2, "{onsets:?}");
        assert!(onsets.iter().any(|&o| (o as i64 - 36_000).abs() < 800), "{onsets:?}");
    }

    #[test]
    fn history_keeps_ten_steps_and_pops_the_newest() {
        let mut h = History::default();
        let s = ramp(10);
        for i in 0..15 {
            h.push(&format!("step {i}"), &s, &[]);
        }
        assert_eq!(h.last_label(), Some("step 14"));
        let mut n = 0;
        while h.pop().is_some() {
            n += 1;
        }
        assert_eq!(n, UNDO_DEPTH);
    }

    #[test]
    fn history_skips_huge_samples() {
        let mut h = History::default();
        h.push("a", &ramp(10), &[]);
        let big = Sample { rate: 48_000, channels: vec![vec![0.0; UNDO_LIMIT_FRAMES + 1]] };
        h.push("b", &big, &[]);
        assert!(h.pop().is_none());
    }
}
