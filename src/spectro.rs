//! The spectrogram view: a short-time FFT of the visible part of the sample (ADR 0007).

use crate::sample::Sample;
use std::f32::consts::PI;

/// In-place radix-2 FFT. `re` and `im` must have the same power-of-two length.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let nr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = nr;
            }
        }
        len <<= 1;
    }
}

pub const FLOOR_DB: f32 = -100.0;

/// The magnitude spectrum in dB (full scale sine = 0 dB) of `size` frames centred on `centre`.
pub fn spectrum_db(sample: &Sample, centre: usize, size: usize, out: &mut Vec<f32>) {
    let mut re = vec![0.0f32; size];
    let mut im = vec![0.0f32; size];
    let start = centre as i64 - (size / 2) as i64;
    for (i, slot) in re.iter_mut().enumerate() {
        let idx = start + i as i64;
        if idx >= 0 && (idx as usize) < sample.len() {
            let w = 0.5 - 0.5 * (2.0 * PI * i as f32 / size as f32).cos();
            *slot = sample.mono_at(idx as usize) * w;
        }
    }
    fft(&mut re, &mut im);
    out.clear();
    // A Hann window sums to size / 2, and a full-scale sine has amplitude 1: divide by size / 4.
    let norm = 4.0 / size as f32;
    out.extend((0..size / 2).map(|k| {
        let m = (re[k] * re[k] + im[k] * im[k]).sqrt() * norm;
        (20.0 * m.max(1e-9).log10()).max(FLOOR_DB)
    }));
}

/// A grid of `cols` x `rows` values from 0 to 1, row 0 being the highest frequency, for the
/// frames in `range`. `natural` spaces the rows logarithmically.
pub fn spectrogram(sample: &Sample, range: std::ops::Range<usize>, cols: usize, rows: usize, size: usize, natural: bool) -> Vec<f32> {
    let mut grid = vec![0.0f32; cols * rows];
    if sample.is_empty() || cols == 0 || rows == 0 {
        return grid;
    }
    let mut mags = Vec::new();
    let bins = size / 2;
    let rate = sample.rate as f32;
    let (lo_hz, hi_hz) = (30.0f32, (rate * 0.5).max(60.0));
    for col in 0..cols {
        let centre = range.start + ((col as f64 + 0.5) / cols as f64 * range.len() as f64) as usize;
        spectrum_db(sample, centre, size, &mut mags);
        for row in 0..rows {
            let t = 1.0 - (row as f32 + 0.5) / rows as f32;
            let hz = if natural { lo_hz * (hi_hz / lo_hz).powf(t) } else { t * hi_hz };
            let bin = ((hz / (rate * 0.5)) * bins as f32).clamp(0.0, (bins - 1) as f32);
            let (i, f) = (bin.floor() as usize, bin.fract());
            let db = mags[i] * (1.0 - f) + mags[(i + 1).min(bins - 1)] * f;
            grid[col * rows + row] = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
        }
    }
    grid
}

/// A furnace-style colour for a level from 0 to 1.
pub fn colour(level: f32) -> [u8; 3] {
    let t = level.clamp(0.0, 1.0);
    let stops: [(f32, [f32; 3]); 5] = [
        (0.0, [8.0, 10.0, 16.0]),
        (0.3, [60.0, 20.0, 80.0]),
        (0.55, [190.0, 50.0, 60.0]),
        (0.8, [250.0, 170.0, 50.0]),
        (1.0, [255.0, 250.0, 200.0]),
    ];
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let f = (t - w[0].0) / (w[1].0 - w[0].0);
            return std::array::from_fn(|i| (w[0].1[i] + (w[1].1[i] - w[0].1[i]) * f) as u8);
        }
    }
    [255, 250, 200]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32, n: usize, amp: f32) -> Sample {
        let c: Vec<f32> = (0..n).map(|i| (2.0 * PI * hz * i as f32 / rate as f32).sin() * amp).collect();
        Sample { rate, channels: vec![c] }
    }

    #[test]
    fn the_fft_puts_a_sine_in_its_bin() {
        let n = 1024;
        let mut re: Vec<f32> = (0..n).map(|i| (2.0 * PI * 64.0 * i as f32 / n as f32).sin()).collect();
        let mut im = vec![0.0; n];
        fft(&mut re, &mut im);
        let mags: Vec<f32> = (0..n / 2).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect();
        let peak = mags.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert_eq!(peak, 64);
        assert!((mags[64] - n as f32 / 2.0).abs() < 1.0);
    }

    #[test]
    fn a_full_scale_sine_reads_about_zero_db() {
        let s = sine(48_000.0 * 64.0 / 2048.0, 48_000, 8192, 1.0);
        let mut out = Vec::new();
        spectrum_db(&s, 4096, 2048, &mut out);
        let peak = out.iter().cloned().fold(f32::MIN, f32::max);
        assert!(peak > -1.0 && peak < 1.0, "{peak}");
    }

    #[test]
    fn the_spectrogram_lights_the_right_row() {
        let s = sine(4_000.0, 48_000, 48_000, 0.8);
        let (cols, rows) = (8, 64);
        let g = spectrogram(&s, 0..48_000, cols, rows, 1024, false);
        let col = &g[3 * rows..4 * rows];
        let best = col.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        // 4 kHz is a sixth of the way up the 24 kHz range, so row 0 (top) is far from it.
        let expected = ((1.0 - 4_000.0 / 24_000.0) * rows as f32) as usize;
        assert!((best as i32 - expected as i32).abs() <= 2, "{best} vs {expected}");
    }

    #[test]
    fn colours_run_from_dark_to_bright() {
        let (dark, bright) = (colour(0.0), colour(1.0));
        assert!(dark.iter().map(|&v| v as u32).sum::<u32>() < bright.iter().map(|&v| v as u32).sum::<u32>() / 4);
    }

    #[test]
    fn an_empty_sample_gives_a_blank_grid() {
        assert!(spectrogram(&Sample::default(), 0..0, 4, 4, 256, true).iter().all(|&v| v == 0.0));
    }
}
