# Open Wave Editor

A wave editor and recorder in VST3 and CLAP formats (plus Audio Unit on macOS), written in Rust
with [nice-plug](https://codeberg.org/RustAudio/nice-plug) and egui, in the spirit of FL
Studio's Edison: record what comes into the plugin, edit it, look at its waveform or
spectrogram, slice it and play it back. Free software under the GPL-3.0-or-later.

<img src="docs/screenshots/dual.png" alt="Open Wave Editor in the dual view: a stereo waveform with two markers and a selection above a spectrogram of the same audio, with the input meters on the right">

<img src="docs/screenshots/wave.png" alt="Open Wave Editor's waveform view with a selection between two markers">

## Features

- **Record** the plugin's input into a sample held in RAM. *Start* picks **Now**, **On input**
  (when the level crosses a threshold you drag on the meter, with a quarter second of
  pre-roll) or **On play** (while the host plays). **Append** adds a take to the end, and
  **Monitor** switches the live input through or off
  ([ADR 0005](docs/adr/0005-recording-through-a-ring-and-three-start-modes.md)).
- **Play** with Space, **Loop** the selection or the whole sample, and **Follow** the host's
  transport so the sample starts and stops with the song. A sample at another rate than the
  host's is resampled on playback.
- **Waveform** with a time ruler. Drag to select, drag a selection edge to change it,
  double-click to select a region, click to move the play head. The wheel zooms around the
  pointer, Shift and the wheel scrolls, and Home, End, Page Up and Page Down zoom to the whole
  sample, the selection, in and out. Snap to **zero crossings** or to **markers**.
- **Spectrum** and **Dual** views: a spectrogram of what's on screen, with a natural
  (logarithmic) frequency scale ([ADR 0007](docs/adr/0007-spectrogram-from-the-visible-range.md)).
- **Edit** with undo: Cut, Copy, Paste insert, Paste replace and Paste mix (Ctrl+X, C, V and
  Shift+Ctrl+V), Delete, Clear, Trim, Insert silence. The clipboard is shared by every
  instance, so audio can be moved between them. Deletes crossfade a few milliseconds so they
  don't click ([ADR 0003](docs/adr/0003-samples-in-ram-with-snapshot-undo.md)).
- **Process** the selection, or the whole sample without one: Normalize, Fade in and out,
  Reverse, Reverse polarity, Remove DC offset, Gain, Change speed (resampling, in
  semitones), Gate noise, Trim side noise, Swap channels, Convert to mono.
- **Regions and slicing:** add markers with M or the right-click menu, **Auto slice** at every
  hit (with a sensitivity), select the region between markers, and **export every region** as a
  24-bit WAV file into a folder.
- **Load and save WAV files** (16-bit, 24-bit, 32-bit float; the whole sample or the selection).
- **The audio is saved with the session** (up to 64 MB of audio, about 5.8 minutes of stereo)
  along with the markers ([ADR 0006](docs/adr/0006-the-session-carries-the-audio.md)).

What it isn't (yet): Edison's time-stretching, convolution, spectral and denoise tools, scripting,
the tune-loop tool, MP3, Ogg and FLAC export, and sending audio to the host's playlist. Undo is
off above about 5.5 minutes of stereo audio.

Keyboard: Space plays and pauses, Ctrl+Z undoes, Ctrl+A selects all, Esc deselects, Del
deletes (Shift+Del clears to silence), M adds a marker.

## How it works

The audio thread records into a lock-free ring that the editor drains into the sample, and
plays the sample back through a `try_lock` on it, so it never waits for the editor
([ADR 0004](docs/adr/0004-the-audio-thread-only-try-locks.md)).
[`src/sample.rs`](src/sample.rs) holds the audio and every edit as pure functions,
[`src/engine.rs`](src/engine.rs) the recording and playback,
[`src/files.rs`](src/files.rs) WAV files and the session, and
[`src/spectro.rs`](src/spectro.rs) the FFT and the spectrogram. Nothing is allocated on the
audio thread.

Decisions behind the design, and the alternatives that were turned down, are recorded in
[`docs/adr/`](docs/adr). Check there before changing how something works. An ADR marked
`proposed` isn't built on `main` yet.

## Building

```sh
cargo xtask bundle wave-editor --release
```

This writes `target/bundled/OpenWaveEditor.vst3` and `OpenWaveEditor.clap`. On Windows, copy them to
`C:\Program Files\Common Files\VST3` and `C:\Program Files\Common Files\CLAP`, or use the
installer below.

Every push to `main` and every pull request is built for Windows, Linux and macOS (universal:
Apple Silicon and Intel) by `.github/workflows/build.yml`. The bundles are attached to each run
as artifacts. A pull request that only changes the website or documentation (`site/`, `docs/`,
`.claude/`, `.github/workflows/pages.yml` or any `.md` file) skips the build steps, so its
required checks pass at once.

The macOS build also has `OpenWaveEditor.component`, an Audio Unit for Logic, GarageBand and other
hosts that only load Audio Units. It's the CLAP wrapped with
[clap-wrapper](https://github.com/free-audio/clap-wrapper), with the CLAP inside it, so it works
on its own. To build it on a Mac, run `./au/build.sh` after
`cargo xtask bundle-universal wave-editor --release`. CI checks it with Apple's `auval`.

The macOS builds aren't signed, so macOS blocks them at first. After copying them to
`~/Library/Audio/Plug-Ins/VST3`, `~/Library/Audio/Plug-Ins/CLAP` and
`~/Library/Audio/Plug-Ins/Components`, clear the quarantine flag with
`xattr -dr com.apple.quarantine` on each bundle.

There's also a standalone app:

```sh
cargo run --release --bin wave-editor-standalone -- --input-device ""
```

An empty `--input-device` lists the available inputs. Pass one of the names to process it. If
WASAPI complains about the buffer size, pass `--sample-rate` and `--period-size` to match the
interface, such as `--sample-rate 44100 --period-size 1024`.

### Installing on Windows with the wizard

Download `open-wave-editor-<version>-windows-setup.exe` from the
[latest release](https://github.com/hamelatoire-plugins/open-wave-editor/releases/latest) and run
it. It asks for administrator rights, then has a checkbox for each format: VST3 goes to
`C:\Program Files\Common Files\VST3` and CLAP to `C:\Program Files\Common Files\CLAP`. Run it
again to update. The installer isn't signed, so SmartScreen may warn about it. Choose
"More info", then "Run anyway".

To build the installer yourself, install [Inno Setup](https://jrsoftware.org/isinfo.php) 6,
bundle the plugin, then run `installer/windows/build.ps1`:

```powershell
cargo xtask bundle wave-editor --release
./installer/windows/build.ps1
```

It writes the installer to `target/installer/`.

### Installing on macOS with the installer

Download `open-wave-editor-<version>-macos.pkg` from the
[latest release](https://github.com/hamelatoire-plugins/open-wave-editor/releases/latest) and open it.
Choose **Customize** to untick formats. The plugin (universal: Apple Silicon and Intel) goes to
`/Library/Audio/Plug-Ins/VST3`, `.../CLAP` and `.../Components` (the Audio Unit),
so the installer asks for an administrator password. Open a newer one to update.

The package isn't signed or notarized yet, so macOS refuses to open it at first:

- **macOS 15 Sequoia and later:** click **Done**, open **System Settings → Privacy & Security**,
  scroll down to the message about the package and click **Open Anyway**, then confirm with your
  password.
- **macOS 14 and earlier:** Control-click (or right-click) the package in Finder, choose
  **Open**, then **Open** again in the dialog.

Plugins installed by the package aren't quarantined, so they load without the `xattr` step the
zip needs. If you copied the plugin to `~/Library/Audio/Plug-Ins` before, delete that copy so
your host doesn't list it twice. macOS has no uninstaller for packages: to remove the plugin,
delete its bundles from the folders above, then forget its receipts:

```sh
pkgutil --pkgs | grep com.hamelatoire.open-wave-editor
sudo pkgutil --forget com.hamelatoire.open-wave-editor.vst3   # and .clap, .au
```

To build the package yourself on a Mac, bundle the plugin and the Audio Unit as above, then run
`./installer/macos/build.sh`. It writes the package to `target/installer/`. See
[ADR 0012](docs/adr/0012-macos-installer-with-pkgbuild.md).

## Tests

```sh
cargo test --lib
```

The tests check every edit (delete, clear, trim, the three pastes, silence, reverse,
normalize, fades, DC removal, channel swap and mono, gate, trimming noise, speed, zero-crossing
snapping, onset detection), the undo history, the recording ring, the three start modes and
the pre-roll, playback, looping, resampling and following the host, that a locked project
means silence rather than a wait, the FFT and the spectrogram, WAV round trips in every
format, the saved session (including truncated data), the markers and regions, and the
waveform's columns.

## Releases

To publish a [release](https://github.com/hamelatoire-plugins/open-wave-editor/releases), add a
label to the pull request before merging it:

| Label           | Example         |
| --------------- | --------------- |
| `release:patch` | 0.1.4 → 0.1.5   |
| `release:minor` | 0.1.4 → 0.2.0   |
| `release:major` | 0.1.4 → 1.0.0   |

A merge without one of these labels publishes nothing. The release has the VST3 and CLAP
bundles for Windows, Linux and macOS attached, the Audio Unit in the macOS zip, and the Windows and macOS
installers. To publish a specific version, push a tag such as `v0.2.0`. See
[ADR 0009](docs/adr/0009-release-label-on-the-pull-request.md).

After a release, run `/update-website` in Claude Code. The skill in
`.claude/skills/update-website/` compares the site in `site/` with what the release contains,
then opens a pull request for whatever is out of date.

## Licence

GPL-3.0-or-later; see `COPYING`.
