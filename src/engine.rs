//! What the audio thread and the editor share, and the audio thread's side of it: recording
//! into a lock-free ring the editor drains, and playing the sample back (ADR 0004, 0005).

use crate::sample::{History, Marker, Sample};
use nice_plug::prelude::AtomicF32;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

/// How many seconds of recording the ring holds between two editor frames. The editor drains
/// it every frame, so this only matters if the window is closed while recording.
pub const RING_SECONDS: usize = 30;
/// The audio kept from before the threshold was crossed, in seconds.
pub const PRE_ROLL_SECONDS: f32 = 0.25;

/// The audio, its markers and its undo history, behind one lock. The editor takes the lock
/// to edit; the audio thread only ever `try_lock`s it (ADR 0004).
#[derive(Debug, Default)]
pub struct Project {
    pub sample: Sample,
    pub markers: Vec<Marker>,
    pub history: History,
}

impl Project {
    /// Runs an edit with undo. The closure gets the sample and the markers.
    pub fn edit<R>(&mut self, label: &str, f: impl FnOnce(&mut Sample, &mut Vec<Marker>) -> R) -> R {
        self.history.push(label, &self.sample, &self.markers);
        f(&mut self.sample, &mut self.markers)
    }

    pub fn undo(&mut self) -> Option<String> {
        let (label, sample, markers) = self.history.pop()?;
        self.sample = sample;
        self.markers = markers;
        Some(label)
    }
}

/// A single-producer single-consumer ring of stereo frames.
pub struct Ring {
    data: Vec<AtomicU32>,
    frames: usize,
    /// Counts frames ever written and ever read; the difference is what's queued.
    write: AtomicUsize,
    read: AtomicUsize,
    pub dropped: AtomicUsize,
}

impl Ring {
    pub fn new(frames: usize) -> Self {
        Self {
            data: (0..frames * 2).map(|_| AtomicU32::new(0)).collect(),
            frames,
            write: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
        }
    }

    /// Audio thread: queues a frame, or counts it as dropped if the ring is full.
    pub fn push(&self, l: f32, r: f32) {
        let w = self.write.load(Ordering::Relaxed);
        let rd = self.read.load(Ordering::Acquire);
        if w.wrapping_sub(rd) >= self.frames {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let i = (w % self.frames) * 2;
        self.data[i].store(l.to_bits(), Ordering::Relaxed);
        self.data[i + 1].store(r.to_bits(), Ordering::Relaxed);
        self.write.store(w.wrapping_add(1), Ordering::Release);
    }

    /// Editor: moves everything queued into the sample.
    pub fn drain_into(&self, sample: &mut Sample) -> usize {
        let w = self.write.load(Ordering::Acquire);
        let mut rd = self.read.load(Ordering::Relaxed);
        let mut n = 0;
        while rd != w {
            let i = (rd % self.frames) * 2;
            let l = f32::from_bits(self.data[i].load(Ordering::Relaxed));
            let r = f32::from_bits(self.data[i + 1].load(Ordering::Relaxed));
            sample.append_frame(&[l, r]);
            rd = rd.wrapping_add(1);
            n += 1;
        }
        self.read.store(rd, Ordering::Release);
        n
    }

    pub fn clear(&self) {
        self.read.store(self.write.load(Ordering::Acquire), Ordering::Release);
    }
}

/// Where a recording starts (the manual's "Start recording").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    /// As soon as Record is armed.
    Now,
    /// When the input crosses the threshold, with a little audio from before it.
    OnInput,
    /// While the host plays.
    OnPlay,
}

pub struct Shared {
    pub project: Mutex<Project>,
    pub ring: Ring,
    /// Record is armed.
    pub armed: AtomicBool,
    /// Armed, and capturing right now (it isn't while waiting for input or the host).
    pub capturing: AtomicBool,
    pub playing: AtomicBool,
    /// The play head, in frames of the sample.
    pub play_pos: AtomicUsize,
    /// The selection, in frames. Equal means none.
    pub sel_start: AtomicUsize,
    pub sel_end: AtomicUsize,
    /// Bumped by every edit so the editor knows to redraw caches.
    pub version: AtomicU64,
    pub in_peak: [AtomicF32; 2],
    pub out_peak: [AtomicF32; 2],
    pub sample_rate: AtomicF32,
    pub host_playing: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Self::with_ring(48_000 * RING_SECONDS)
    }
}

pub const FLOOR_DB: f32 = -120.0;

pub fn gain_to_db(gain: f32) -> f32 {
    if gain > 0.0 {
        (20.0 * gain.log10()).max(FLOOR_DB)
    } else {
        FLOOR_DB
    }
}

impl Shared {
    pub fn with_ring(frames: usize) -> Self {
        Self {
            project: Mutex::new(Project::default()),
            ring: Ring::new(frames),
            armed: AtomicBool::new(false),
            capturing: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            play_pos: AtomicUsize::new(0),
            sel_start: AtomicUsize::new(0),
            sel_end: AtomicUsize::new(0),
            version: AtomicU64::new(0),
            in_peak: std::array::from_fn(|_| AtomicF32::new(FLOOR_DB)),
            out_peak: std::array::from_fn(|_| AtomicF32::new(FLOOR_DB)),
            sample_rate: AtomicF32::new(48_000.0),
            host_playing: AtomicBool::new(false),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Project> {
        self.project.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn touch(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        let (a, b) = (self.sel_start.load(Ordering::Relaxed), self.sel_end.load(Ordering::Relaxed));
        (b > a).then_some(a..b)
    }

    pub fn set_selection(&self, r: Option<std::ops::Range<usize>>) {
        let r = r.unwrap_or(0..0);
        self.sel_start.store(r.start, Ordering::Relaxed);
        self.sel_end.store(r.end, Ordering::Relaxed);
    }

    /// Starts recording. Without `append` the sample is replaced.
    pub fn start_recording(&self, append: bool) {
        {
            let mut p = self.lock();
            let rate = self.sample_rate.load(Ordering::Relaxed).round() as u32;
            if !append || p.sample.is_empty() {
                let Project { sample, markers, history } = &mut *p;
                history.push("Record", sample, markers);
                p.sample = Sample::new(rate, 2);
                p.markers.clear();
                self.set_selection(None);
                self.play_pos.store(0, Ordering::Relaxed);
            }
        }
        self.ring.clear();
        self.armed.store(true, Ordering::Release);
        self.touch();
    }

    pub fn stop_recording(&self) {
        self.armed.store(false, Ordering::Release);
        self.capturing.store(false, Ordering::Release);
        self.drain();
    }

    /// Moves what the audio thread recorded into the sample. Called every editor frame.
    pub fn drain(&self) {
        let mut p = self.lock();
        if self.ring.drain_into(&mut p.sample) > 0 {
            self.touch();
        }
    }
}

/// The settings the audio thread reads each block.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub monitor: bool,
    pub start: StartMode,
    pub threshold: f32,
    pub looping: bool,
    pub follow_host: bool,
    pub output_gain: f32,
    pub host_playing: bool,
}

/// The audio thread's own state.
pub struct Engine {
    sample_rate: f32,
    /// The play head's fractional position, in frames of the sample.
    pos: f64,
    pre_roll: Vec<[f32; 2]>,
    pre_write: usize,
    pre_filled: usize,
    last_host_playing: bool,
    /// Whether the editor has set `playing` since we last looked, to detect a new start.
    was_playing: bool,
}

impl Engine {
    pub fn new(sample_rate: f32) -> Self {
        let n = (sample_rate * PRE_ROLL_SECONDS).ceil().max(1.0) as usize;
        Self {
            sample_rate,
            pos: 0.0,
            pre_roll: vec![[0.0; 2]; n],
            pre_write: 0,
            pre_filled: 0,
            last_host_playing: false,
            was_playing: false,
        }
    }

    pub fn reset(&mut self) {
        self.pre_filled = 0;
        self.pre_write = 0;
    }

    /// Processes a block in place. Real-time safe: no allocation, no blocking.
    pub fn process(&mut self, shared: &Shared, cfg: &Config, channels: &mut [&mut [f32]]) {
        let frames = channels.first().map_or(0, |c| c.len());
        if frames == 0 {
            return;
        }
        let n = channels.len();
        shared.host_playing.store(cfg.host_playing, Ordering::Relaxed);
        shared.sample_rate.store(self.sample_rate, Ordering::Relaxed);

        // Peaks of the input.
        let mut in_peak = [0.0f32; 2];
        for (c, ch) in channels.iter().enumerate().take(2) {
            in_peak[c] = ch.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        }

        self.record(shared, cfg, channels, frames);

        // Host-follow: start playing from the selection or the top when the host starts.
        if cfg.follow_host {
            if cfg.host_playing && !self.last_host_playing {
                let start = shared.selection().map_or(0, |r| r.start);
                shared.play_pos.store(start, Ordering::Relaxed);
                shared.playing.store(true, Ordering::Relaxed);
            } else if !cfg.host_playing && self.last_host_playing {
                shared.playing.store(false, Ordering::Relaxed);
            }
        }
        self.last_host_playing = cfg.host_playing;

        let playing = shared.playing.load(Ordering::Relaxed);
        if playing && !self.was_playing {
            self.pos = shared.play_pos.load(Ordering::Relaxed) as f64;
        }
        self.was_playing = playing;

        // Monitoring: the input passes through unless it's switched off.
        if !cfg.monitor {
            for ch in channels.iter_mut() {
                ch.fill(0.0);
            }
        }

        if playing {
            if let Ok(project) = shared.project.try_lock() {
                self.play(shared, cfg, &project.sample, channels, frames, n);
            }
        }

        let mut out_peak = [0.0f32; 2];
        for (c, ch) in channels.iter_mut().enumerate() {
            for v in ch.iter_mut() {
                *v *= cfg.output_gain;
                if !v.is_finite() {
                    *v = 0.0;
                }
            }
            if c < 2 {
                out_peak[c] = ch.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            }
        }
        for c in 0..2 {
            store_max(&shared.in_peak[c], gain_to_db(in_peak[c.min(n.saturating_sub(1))]));
            store_max(&shared.out_peak[c], gain_to_db(out_peak[c.min(n.saturating_sub(1))]));
        }
    }

    fn record(&mut self, shared: &Shared, cfg: &Config, channels: &[&mut [f32]], frames: usize) {
        let armed = shared.armed.load(Ordering::Acquire);
        if !armed {
            self.pre_filled = 0;
            return;
        }
        let mut capturing = shared.capturing.load(Ordering::Relaxed);
        for i in 0..frames {
            let l = channels[0][i];
            let r = channels.get(1).map_or(l, |c| c[i]);
            let l = if l.is_finite() { l } else { 0.0 };
            let r = if r.is_finite() { r } else { 0.0 };
            match cfg.start {
                StartMode::Now => capturing = true,
                StartMode::OnPlay => capturing = cfg.host_playing,
                StartMode::OnInput => {
                    if !capturing {
                        self.pre_roll[self.pre_write] = [l, r];
                        self.pre_write = (self.pre_write + 1) % self.pre_roll.len();
                        self.pre_filled = (self.pre_filled + 1).min(self.pre_roll.len());
                        if l.abs().max(r.abs()) >= cfg.threshold {
                            capturing = true;
                            // The pre-roll first, oldest to newest, which includes this frame.
                            let len = self.pre_roll.len();
                            let start = (self.pre_write + len - self.pre_filled) % len;
                            for k in 0..self.pre_filled {
                                let f = self.pre_roll[(start + k) % len];
                                shared.ring.push(f[0], f[1]);
                            }
                            self.pre_filled = 0;
                            continue;
                        }
                    }
                }
            }
            if capturing {
                shared.ring.push(l, r);
            }
        }
        shared.capturing.store(capturing, Ordering::Relaxed);
    }

    fn play(&mut self, shared: &Shared, cfg: &Config, sample: &Sample, channels: &mut [&mut [f32]], frames: usize, n: usize) {
        let len = sample.len();
        if len == 0 {
            shared.playing.store(false, Ordering::Relaxed);
            return;
        }
        let step = sample.rate as f64 / self.sample_rate.max(1.0) as f64;
        let (mut lo, mut hi) = match shared.selection() {
            Some(r) => (r.start.min(len), r.end.min(len)),
            None => (0, len),
        };
        if hi <= lo {
            lo = 0;
            hi = len;
        }
        // A play head before the range (or past it) starts the range over.
        if self.pos < lo as f64 || self.pos >= hi as f64 {
            if self.pos >= hi as f64 && !cfg.looping {
                shared.playing.store(false, Ordering::Relaxed);
                return;
            }
            self.pos = lo as f64;
        }
        let mut stopped = false;
        for i in 0..frames {
            for c in 0..n {
                channels[c][i] += sample.read(self.pos, c);
            }
            self.pos += step;
            if self.pos >= hi as f64 {
                if cfg.looping {
                    self.pos = lo as f64 + (self.pos - hi as f64) % (hi - lo) as f64;
                } else {
                    stopped = true;
                    break;
                }
            }
        }
        shared.play_pos.store(self.pos as usize, Ordering::Relaxed);
        if stopped {
            shared.playing.store(false, Ordering::Relaxed);
            shared.play_pos.store(lo, Ordering::Relaxed);
        }
    }
}

fn store_max(atomic: &AtomicF32, value: f32) {
    if value > atomic.load(Ordering::Relaxed) {
        atomic.store(value, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            monitor: true,
            start: StartMode::Now,
            threshold: 0.1,
            looping: false,
            follow_host: false,
            output_gain: 1.0,
            host_playing: false,
        }
    }

    fn run(engine: &mut Engine, shared: &Shared, cfg: &Config, l: &mut [f32], r: &mut [f32]) {
        engine.process(shared, cfg, &mut [l, r]);
    }

    #[test]
    fn the_ring_carries_frames_in_order_and_drops_when_full() {
        let ring = Ring::new(4);
        for i in 0..6 {
            ring.push(i as f32, -(i as f32));
        }
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 2);
        let mut s = Sample::new(48_000, 2);
        assert_eq!(ring.drain_into(&mut s), 4);
        assert_eq!(s.channels[0], [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(s.channels[1], [0.0, -1.0, -2.0, -3.0]);
        ring.push(9.0, 9.0);
        assert_eq!(ring.drain_into(&mut s), 1);
    }

    #[test]
    fn recording_now_captures_the_input_and_passes_it_through() {
        let shared = Shared::with_ring(1000);
        let mut e = Engine::new(48_000.0);
        shared.start_recording(false);
        let (mut l, mut r) = (vec![0.5; 100], vec![-0.5; 100]);
        run(&mut e, &shared, &cfg(), &mut l, &mut r);
        shared.stop_recording();
        let p = shared.lock();
        assert_eq!(p.sample.len(), 100);
        assert_eq!(p.sample.channels[0][0], 0.5);
        assert_eq!(p.sample.channels[1][99], -0.5);
        assert_eq!(l[0], 0.5);
    }

    #[test]
    fn on_input_waits_for_the_threshold_and_keeps_the_pre_roll() {
        let shared = Shared::with_ring(100_000);
        let mut e = Engine::new(48_000.0);
        let c = Config { start: StartMode::OnInput, ..cfg() };
        shared.start_recording(false);
        let mut l = vec![0.0; 1000];
        l[600] = 0.9;
        let mut r = l.clone();
        run(&mut e, &shared, &c, &mut l, &mut r);
        shared.drain();
        let p = shared.lock();
        // The whole block: the 600 quiet frames come from the pre-roll, then recording goes on.
        assert_eq!(p.sample.len(), 1000);
        assert_eq!(p.sample.channels[0][600], 0.9);
        assert!(p.sample.channels[0].iter().any(|&v| v == 0.9));
    }

    #[test]
    fn on_play_records_only_while_the_host_plays() {
        let shared = Shared::with_ring(10_000);
        let mut e = Engine::new(48_000.0);
        shared.start_recording(false);
        let mut c = Config { start: StartMode::OnPlay, ..cfg() };
        let (mut l, mut r) = (vec![0.3; 50], vec![0.3; 50]);
        run(&mut e, &shared, &c, &mut l, &mut r);
        c.host_playing = true;
        run(&mut e, &shared, &c, &mut l, &mut r);
        shared.stop_recording();
        assert_eq!(shared.lock().sample.len(), 50);
    }

    fn loaded(frames: usize) -> Shared {
        let shared = Shared::with_ring(100);
        shared.lock().sample = Sample { rate: 48_000, channels: vec![vec![0.25; frames]; 2] };
        shared
    }

    #[test]
    fn playback_adds_the_sample_and_stops_at_the_end() {
        let shared = loaded(100);
        let mut e = Engine::new(48_000.0);
        shared.playing.store(true, Ordering::Relaxed);
        let (mut l, mut r) = (vec![0.0; 150], vec![0.0; 150]);
        run(&mut e, &shared, &cfg(), &mut l, &mut r);
        assert_eq!(l[0], 0.25);
        assert_eq!(l[99], 0.25);
        assert_eq!(l[100], 0.0);
        assert!(!shared.playing.load(Ordering::Relaxed));
    }

    #[test]
    fn looping_wraps_inside_the_selection() {
        let shared = loaded(1000);
        shared.lock().sample.channels[0][10..20].fill(1.0);
        let mut e = Engine::new(48_000.0);
        shared.set_selection(Some(10..20));
        shared.playing.store(true, Ordering::Relaxed);
        let c = Config { looping: true, ..cfg() };
        let (mut l, mut r) = (vec![0.0; 100], vec![0.0; 100]);
        run(&mut e, &shared, &c, &mut l, &mut r);
        assert!(l.iter().all(|&v| v == 1.0));
        assert!(shared.playing.load(Ordering::Relaxed));
    }

    #[test]
    fn playback_resamples_to_the_host_rate() {
        let shared = loaded(100);
        shared.lock().sample.rate = 24_000;
        let mut e = Engine::new(48_000.0);
        shared.playing.store(true, Ordering::Relaxed);
        let (mut l, mut r) = (vec![0.0; 300], vec![0.0; 300]);
        run(&mut e, &shared, &cfg(), &mut l, &mut r);
        // 100 frames at half the rate fill about 200 host frames.
        let heard = l.iter().filter(|&&v| v != 0.0).count();
        assert!((heard as i32 - 200).abs() <= 2, "{heard}");
    }

    #[test]
    fn monitor_off_mutes_the_input_but_not_playback() {
        let shared = loaded(10);
        let mut e = Engine::new(48_000.0);
        shared.playing.store(true, Ordering::Relaxed);
        let c = Config { monitor: false, ..cfg() };
        let (mut l, mut r) = (vec![0.7; 10], vec![0.7; 10]);
        run(&mut e, &shared, &c, &mut l, &mut r);
        assert_eq!(l[0], 0.25);
    }

    #[test]
    fn following_the_host_starts_and_stops_with_it() {
        let shared = loaded(48_000);
        let mut e = Engine::new(48_000.0);
        let mut c = Config { follow_host: true, ..cfg() };
        let (mut l, mut r) = (vec![0.0; 64], vec![0.0; 64]);
        run(&mut e, &shared, &c, &mut l, &mut r);
        assert!(!shared.playing.load(Ordering::Relaxed));
        c.host_playing = true;
        run(&mut e, &shared, &c, &mut l, &mut r);
        assert!(shared.playing.load(Ordering::Relaxed));
        assert_eq!(l[0], 0.25);
        c.host_playing = false;
        run(&mut e, &shared, &c, &mut l, &mut r);
        assert!(!shared.playing.load(Ordering::Relaxed));
    }

    #[test]
    fn a_locked_project_means_silence_not_a_wait() {
        let shared = loaded(100);
        let mut e = Engine::new(48_000.0);
        shared.playing.store(true, Ordering::Relaxed);
        let guard = shared.lock();
        let (mut l, mut r) = (vec![0.0; 10], vec![0.0; 10]);
        run(&mut e, &shared, &cfg(), &mut l, &mut r);
        drop(guard);
        assert_eq!(l[0], 0.0);
    }

    #[test]
    fn undo_restores_the_sample_and_markers() {
        let mut p = Project::default();
        p.sample = Sample { rate: 48_000, channels: vec![vec![1.0; 10]; 2] };
        p.edit("Clear", |s, _| s.clear(0..10));
        assert_eq!(p.sample.peak(0..10), 0.0);
        assert_eq!(p.undo().as_deref(), Some("Clear"));
        assert_eq!(p.sample.peak(0..10), 1.0);
    }
}
