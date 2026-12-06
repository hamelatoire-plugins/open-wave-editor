---
status: accepted (built)
---

# The sample lives in RAM, edits are pure functions, undo keeps snapshots

The plugin is modelled on the wave editor in FL Studio, Edison: record or load audio, edit it, play it back. The audio is a `Sample` (`src/sample.rs`): one `Vec<f32>` per channel, at most two, with its sample rate. Every edit (cut, delete, trim, paste, fades, normalize, reverse, gate, resample, slicing) is a plain function on a `Sample`, so the tests cover them without a host. Everything is 32-bit float in RAM, so processing never loses precision.

Undo keeps up to ten full copies of the sample and its markers (`History`). Above 16 million frames (about 5.5 minutes of stereo at 48 kHz) it keeps none, as Edison does for large samples, because ten copies would exhaust memory.

## Considered Options

- **Edit lists or piece tables:** cheap undo for big files, but every effect would have to work on pieces, and the audio thread would walk them. Snapshots are simple and exact.
- **Disk-backed samples:** would allow hours of audio, but a plugin shouldn't own scratch files, and a session couldn't carry the audio.

## Consequences

- Long recordings have no undo. The README says so.
- Mono input is recorded as stereo (both channels equal). *Convert to mono* mixes the channels and copies the result into both.
- Pasting resamples the clipboard to the sample's rate with linear interpolation, and a mono clip fills both channels.
