# Open Wave Editor

A wave editor and recorder plugin (VST3 and CLAP, plus an Audio Unit on macOS) in Rust, built with nice-plug and egui, modelled on FL Studio's Edison: it records its input into a sample in RAM, edits it with undo, shows a waveform and spectrogram, slices it and plays it back. `README.md` covers the features, how to build it and the release process. `docs/adr/` records why things are the way they are: read the ADR before changing what it covers. An ADR marked `proposed` isn't built on `main`.

## Commands

```sh
cargo test --lib                              # edits, engine, files, spectrogram and editor helper tests
cargo xtask bundle wave-editor --release      # target/bundled/OpenWaveEditor.vst3 and .clap
cargo run --release --bin wave-editor-standalone -- --input-device ""
```

Check changes to the editor in the standalone or a host, since the tests only cover the logic. Record real material (a voice, a loop) and edit it while it plays.

## Where things are

- `src/sample.rs`: the `Sample`, every edit as a pure function, onset detection and the undo `History` (ADR 0003).
- `src/engine.rs`: `Shared` (what the audio thread and editor share), the `Ring`, the `Project` and the audio thread's `Engine` for recording and playback (ADRs 0004, 0005).
- `src/files.rs`: WAV files in and out, and `Store`/`SavedProject`, the sample saved with the session (ADR 0006).
- `src/spectro.rs`: the FFT and the spectrogram (ADR 0007).
- `src/lib.rs`: parameters and the plugin. `src/editor.rs`: the window, laid out as rows (ADR 0014), the commands (`Cmd`) that menus, buttons and keys all send (ADR 0013), and the helpers for markers and regions (ADR 0015).

## Rules the code depends on

- **Real-time safe `process`:** allocate nothing in `process` and never block. The audio thread only `try_lock`s the project (ADR 0004); don't add a blocking `lock()` there. `assert_process_allocs` fails debug builds that allocate in `process`.
- **The editor keeps lock sections short:** it never holds the project lock across a dialog, a long loop or a redraw it could cache. Drawing reads caches keyed by the sample's version, the view and the size.
- **Edits go through `Project::edit`/`WaveEditor::edit`:** that pushes undo and keeps markers in step. A structural change (delete, paste insert, trim, speed) must move the markers.
- **No NaNs out:** non-finite input is recorded and played as silence.
- **Saved identities are permanent:** hosts save the parameter `#[id]`s, the enum variant `#[id]`s, the `sample` persist key and the layout of `SavedProject` (ADR 0006), `CLAP_ID`, `VST3_CLASS_ID`, the AU's manufacturer and subtype codes (`Hmlt`, `Wved`) in `au/CMakeLists.txt` (ADR 0011), the installer's `AppId` (ADR 0010) and the macOS package identifiers (ADR 0012). Renaming one breaks every saved session or install, so add new ones beside the old ones.
- **GPL-3.0-or-later:** the project's licence (ADR 0002). A new dependency needs a GPL-compatible licence.

## Pull requests

- `main` only accepts pull requests, and a ruleset requires the checks `Build windows`, `Build linux` and `Build macos-universal` by name. Renaming the build job in `.github/workflows/build.yml` means updating the ruleset. Auto-merge is on, so a pull request can be set to merge once those checks pass.
- A merged pull request publishes a release only when it has a `release:patch`, `release:minor` or `release:major` label (ADR 0009). Leave the label to the user unless they name one.
- Commit with the GitHub noreply address. The repository is public, so personal email addresses, local paths and credentials stay out of commits.
- Stage files by exact path.
- Show visible changes with screenshots in the pull request description. For changes with nothing visible, say so instead.
- After a release, `/update-website` brings `site/` up to date with it.
