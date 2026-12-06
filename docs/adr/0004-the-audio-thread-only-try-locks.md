---
status: accepted (built)
---

# The audio thread only ever try-locks the project

The editor edits the sample while the audio thread may be playing it. `Shared` (`src/engine.rs`) holds the `Project` (sample, markers, history) behind one `Mutex`. The editor takes the lock to edit, draw caches and save. The audio thread uses `try_lock` once per block: if the editor holds it, that block plays silence and the play head doesn't move, instead of waiting. It never allocates and never blocks.

Everything else the two sides share is atomics: the play head and selection, the armed, capturing and playing flags, the meters' peaks, a version counter the editor uses to know when to redraw.

## Considered Options

- **A lock-free double buffer of the whole sample:** no dropouts, but an edit would copy the audio on every change.
- **Blocking lock on the audio thread:** a long edit on a long sample would stall the host's audio.

## Consequences

- A very long edit or a full-width redraw of a huge sample can drop one block of playback. The editor only redraws its waveform and spectrogram when the version, the view or the size changes, so it is a rare, short gap.
- The editor must keep lock sections short and never hold the lock across a file dialog.
