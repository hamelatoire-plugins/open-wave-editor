---
status: accepted (built)
---

# The spectrogram is computed from the visible range only

*Spectrum* and *Dual* views draw a spectrogram of what's on screen, like Edison's spectrum view. The editor runs a 1024-point Hann-windowed FFT (`src/spectro.rs`, a small radix-2 FFT, no dependency) of the mono mix once for every two pixels across, maps the bins to rows (log-spaced with *Natural scale*, linear without it) and uploads one texture. It is rebuilt only when the sample, the view or the window size changes, and at most every 250 ms while recording.

The scale is 0 dB for a full-scale sine down to −100 dB, drawn with a dark-to-bright furnace gradient.

## Considered Options

- **Cache a spectrogram of the whole sample:** large for long samples and stale after every edit.
- **A live analyser only:** the plugin family already has one (Open Spectrum Analyzer); here you want to see the recorded audio.

## Consequences

- At 1024 points the frequency resolution is about 47 Hz at 48 kHz, so low notes smear. A resolution setting could come later.
- Zooming a long sample re-runs the FFTs under the project lock, which can drop one playback block (ADR 0004).
