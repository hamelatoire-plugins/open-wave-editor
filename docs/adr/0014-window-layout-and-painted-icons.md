---
status: accepted (built)
---

# The window is a stack of rows, with icons painted rather than typed

The window reads top to bottom as: menus and view switches, the transport (record, play, stop, loop, a large position readout, the start mode and the Monitor, Append and Follow switches), the edit and process buttons with their values, then the waveform and spectrogram with a time ruler, an overview strip showing which part is visible, the input meters, and a status line. Each row is laid out from the window's rectangle, so the window can be resized down to 900 x 520 without the rows wrapping.

The transport icons (record dot, play triangle, stop square, loop arrows) are painted with the painter, because egui's bundled font lacks glyphs for them and a missing glyph draws as an empty box.

The waveform has a gutter with per-channel labels and dB marks, markers drawn as numbered flags, selection handles, and a hover readout of the time and frame under the pointer. The spectrogram has a frequency axis and a loud-to-quiet legend ([ADR 0007](0007-spectrogram-from-the-visible-range.md)).

## Considered Options

- **egui panels and `horizontal_wrapped`:** simpler, but the toolbar rewrapped at different widths and pushed the waveform around. Fixed rows keep the editing area stable.
- **A font with icon glyphs:** an extra asset to bundle and license for a handful of shapes.

## Consequences

- A new control goes in the row it belongs to; a row that would not fit at the minimum size has to move its less used items into a menu.
- The look is tuned by the palette constants at the top of `src/editor.rs`; the spectrogram's colours are in `src/spectro.rs`.
- Anything drawn from the sample (waveform columns, spectrogram texture, overview) reads a cache keyed by the sample's version, the view and the size, and never scans the audio each frame.
