---
status: accepted (built)
---

# The session carries the audio, up to 64 MB

Edison keeps its sample in the project. The plugin does the same through a `#[persist = "sample"]` field (`Store`, `src/files.rs`): the sample rate, channel count, markers and the audio as base64 of little-endian 32-bit floats, channel after channel. Loading a session restores them and clears undo.

A sample over 64 MB of float data (about 5.8 minutes of stereo at 48 kHz) isn't written to the session, only its markers; hosts struggle with very large plugin states. Save such a sample as a WAV file instead (*File*, *Save as*).

## Considered Options

- **16-bit in the session:** a quarter of the size, but each save would round the audio again.
- **A sidecar file next to the project:** hosts don't give plugins a project folder.

## Consequences

- The persist key `sample` and the layout of `SavedProject` are permanent; a change must still read the old one.
- Hosts that save state often (some do on every edit) write the whole sample each time. Keep long samples out of the session by saving them as files.
