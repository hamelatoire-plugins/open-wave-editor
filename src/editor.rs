use crate::engine::{gain_to_db, Project, Shared, FLOOR_DB};
use crate::files::{load_wav, save_wav, Format};
use crate::sample::{Marker, Range, Sample};
use crate::spectro;
use crate::{StartParam, WaveEditorParams};
use egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape as Path, Stroke, TextureHandle, TextureOptions, Vec2};
use nice_plug::{context::gui::GuiContext, editor::dpi::LogicalSize, prelude::*};
use nice_plug_egui::{
    create_egui_editor, resizable_window::ResizableWindow, EguiEditor, EguiEditorState, EguiNiceSettings,
    NiceEguiApp, RepaintNotifier,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const BACKGROUND: Color32 = Color32::from_rgb(18, 22, 28);
const PANEL: Color32 = Color32::from_rgb(28, 35, 45);
const PANEL_HI: Color32 = Color32::from_rgb(42, 52, 66);
const GUTTER: f32 = 46.0;
const GRAPH: Color32 = Color32::from_rgb(13, 17, 23);
const GRID: Color32 = Color32::from_rgb(44, 53, 66);
const LABEL: Color32 = Color32::from_rgb(130, 142, 158);
const TEXT: Color32 = Color32::from_gray(220);
const WAVE: Color32 = Color32::from_rgb(120, 200, 150);
const ACCENT: Color32 = Color32::from_rgb(240, 150, 110);
const MARKER: Color32 = Color32::from_rgb(110, 170, 230);
const HOT: Color32 = Color32::from_rgb(235, 80, 70);
const LEVEL: Color32 = Color32::from_rgb(90, 200, 130);

const WINDOW_SIZE: LogicalSize<f32> = LogicalSize::new(1060.0, 620.0);
const MIN_SIZE: LogicalSize<f32> = LogicalSize::new(900.0, 520.0);
const METER_MIN: f32 = -60.0;
const METER_MAX: f32 = 6.0;
const FALL_DB_PER_SECOND: f32 = 30.0;
const FFT_SIZE: usize = 1024;

pub type Editor = EguiEditor<WaveEditor>;

pub fn default_state() -> Arc<EguiEditorState> {
    EguiEditorState::from_size(WINDOW_SIZE, 1.0)
}

pub fn create(editor_state: Arc<EguiEditorState>, params: Arc<WaveEditorParams>, shared: Arc<Shared>) -> Option<Editor> {
    create_egui_editor(
        editor_state,
        RepaintNotifier::new(),
        EguiNiceSettings::new().with_resize_hint(ResizeHint::resizable().with_min_logical_size(MIN_SIZE)),
        WaveEditor::new(params, shared),
    )
}

/// The clipboard, shared by every instance in the process so audio can be copied between them.
fn clipboard() -> &'static Mutex<Option<Sample>> {
    static CLIPBOARD: OnceLock<Mutex<Option<Sample>>> = OnceLock::new();
    CLIPBOARD.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Wave,
    Spectrum,
    Dual,
}

/// Everything a menu item, button or key can ask for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cmd {
    New,
    Load,
    Save(Format, bool),
    ExportRegions,
    Undo,
    Cut,
    Copy,
    PasteInsert,
    PasteReplace,
    PasteMix,
    Delete,
    Clear,
    Trim,
    InsertSilence,
    SelectAll,
    Deselect,
    Reverse,
    Normalize,
    FadeIn,
    FadeOut,
    Invert,
    Center,
    Gain,
    Speed,
    SwapChannels,
    ToMono,
    Gate,
    TrimNoise,
    AddMarker,
    ClearMarkers,
    AutoSlice,
    SelectRegionAtHead,
    ZoomFull,
    ZoomSelection,
    ZoomIn,
    ZoomOut,
    PlayStop,
    Stop,
    Record,
}

/// What a file dialog on its own thread hands back.
enum Pending {
    Load(PathBuf),
    Save(PathBuf, Format, bool),
    Folder(PathBuf),
}

enum Drag {
    /// Dragging out a new selection from this frame.
    New(usize),
    /// Dragging one edge of the selection; the other stays here.
    Edge(usize),
}

#[derive(Default)]
struct WaveCache {
    key: (u64, u64, u64, usize),
    lanes: Vec<Vec<(f32, f32)>>,
}

struct SpecCache {
    key: (u64, u64, u64, usize, usize, bool),
    texture: Option<TextureHandle>,
    built: Option<Instant>,
}

pub struct WaveEditor {
    params: Arc<WaveEditorParams>,
    shared: Arc<Shared>,
    gui: Option<GuiContext>,
    mode: ViewMode,
    /// The visible part: start frame and length. `None` is the whole sample.
    view: Option<(f64, f64)>,
    natural: bool,
    snap_zero: bool,
    snap_regions: bool,
    drag: Option<Drag>,
    context_pos: Option<usize>,
    wave: WaveCache,
    overview: WaveCache,
    spec: SpecCache,
    meters: [[f32; 2]; 2],
    last_frame: Option<Instant>,
    gain_db: f32,
    speed_semitones: f32,
    silence_ms: f32,
    noise_db: f32,
    slice_sensitivity: f32,
    status: String,
    pending: Arc<Mutex<Vec<Pending>>>,
    dialog_open: Arc<AtomicBool>,
    /// The play head's frame when the user last clicked, so Stop returns there.
    anchor: usize,
}

impl WaveEditor {
    fn new(params: Arc<WaveEditorParams>, shared: Arc<Shared>) -> Self {
        let me = Self {
            params,
            shared,
            gui: None,
            mode: ViewMode::Wave,
            view: None,
            natural: true,
            snap_zero: false,
            snap_regions: false,
            drag: None,
            context_pos: None,
            wave: WaveCache::default(),
            overview: WaveCache::default(),
            spec: SpecCache { key: (0, 0, 0, 0, 0, false), texture: None, built: None },
            meters: [[FLOOR_DB; 2]; 2],
            last_frame: None,
            gain_db: 3.0,
            speed_semitones: 12.0,
            silence_ms: 500.0,
            noise_db: -50.0,
            slice_sensitivity: 0.6,
            status: "Record, or load a WAV file".to_owned(),
            pending: Arc::new(Mutex::new(Vec::new())),
            dialog_open: Arc::new(AtomicBool::new(false)),
            anchor: 0,
        };
        me
    }

    fn len(&self) -> usize {
        self.shared.lock().sample.len()
    }

    // ---- The view ---------------------------------------------------------------------------

    fn view_of(&self, len: usize) -> (f64, f64) {
        let total = len.max(1) as f64;
        match self.view {
            Some((s, l)) => {
                let l = l.clamp(16.0f64.min(total), total);
                (s.clamp(0.0, (total - l).max(0.0)), l)
            }
            None => (0.0, total),
        }
    }

    fn zoom(&mut self, factor: f64, anchor: f64, len: usize) {
        let (s, l) = self.view_of(len);
        let nl = (l * factor).clamp(16.0f64.min(len.max(1) as f64), len.max(1) as f64);
        if nl >= len as f64 {
            self.view = None;
            return;
        }
        let ns = anchor - (anchor - s) * (nl / l);
        self.view = Some((ns.clamp(0.0, len as f64 - nl), nl));
    }

    // ---- Commands ---------------------------------------------------------------------------

    fn say(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    /// Runs an edit on the selection (or the whole sample) with undo.
    fn edit(&mut self, label: &str, f: impl FnOnce(&mut Sample, &mut Vec<Marker>, Range)) {
        let shared = self.shared.clone();
        {
            let mut p = shared.lock();
            let range = shared.selection().unwrap_or(0..p.sample.len());
            p.edit(label, |s, m| f(s, m, range));
            if let Some(sel) = shared.selection() {
                let len = p.sample.len();
                shared.set_selection(Some(sel.start.min(len)..sel.end.min(len)).filter(|r| r.end > r.start));
            }
        }
        shared.touch();
        self.say(label.to_owned());
    }

    fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        let shared = self.shared.clone();
        let sel = shared.selection();
        let len = self.len();
        match cmd {
            Cmd::New => {
                shared.stop_recording();
                shared.playing.store(false, Ordering::Relaxed);
                let rate = shared.sample_rate.load(Ordering::Relaxed) as u32;
                let mut p = shared.lock();
                let Project { sample, markers, history } = &mut *p;
                history.push("New", sample, markers);
                *sample = Sample::new(rate, 2);
                markers.clear();
                drop(p);
                shared.set_selection(None);
                shared.play_pos.store(0, Ordering::Relaxed);
                shared.touch();
                self.view = None;
                self.say("New sample");
            }
            Cmd::Load => self.open_dialog(DialogKind::Load),
            Cmd::Save(format, selection) => self.open_dialog(DialogKind::Save(format, selection)),
            Cmd::ExportRegions => self.open_dialog(DialogKind::Folder),
            Cmd::Undo => {
                let label = shared.lock().undo();
                shared.set_selection(None);
                shared.touch();
                self.say(label.map_or("Nothing to undo".to_owned(), |l| format!("Undid {l}")));
            }
            Cmd::Cut | Cmd::Copy => {
                let Some(r) = sel else {
                    self.say("Select something first");
                    return;
                };
                let clip = shared.lock().sample.copy(r.clone());
                *clipboard().lock().unwrap() = Some(clip);
                if cmd == Cmd::Cut {
                    self.run(Cmd::Delete, ctx);
                } else {
                    self.say(format!("Copied {} frames", r.len()));
                }
            }
            Cmd::PasteInsert | Cmd::PasteReplace | Cmd::PasteMix => {
                let Some(clip) = clipboard().lock().unwrap().clone() else {
                    self.say("The clipboard is empty");
                    return;
                };
                let at = sel.as_ref().map_or_else(|| shared.play_pos.load(Ordering::Relaxed), |r| r.start);
                let label = match cmd {
                    Cmd::PasteInsert => "Paste insert",
                    Cmd::PasteReplace => "Paste replace",
                    _ => "Paste mix",
                };
                let mut added = 0;
                self.edit(label, |s, m, _| {
                    let before = s.len();
                    match cmd {
                        Cmd::PasteInsert => {
                            s.paste_insert(at, &clip);
                            added = s.len() - before;
                            for mk in m.iter_mut().filter(|mk| mk.pos > at) {
                                mk.pos += added;
                            }
                        }
                        Cmd::PasteReplace => s.paste_replace(at, &clip),
                        _ => s.paste_mix(at, &clip),
                    }
                });
                shared.set_selection(None);
            }
            Cmd::Delete => {
                let Some(r) = sel else {
                    self.say("Select something first");
                    return;
                };
                self.edit("Delete", |s, m, r| {
                    s.delete(r.clone());
                    remove_range_from_markers(m, &r);
                    s.smooth_at(r.start.min(s.len()), 32);
                });
                shared.set_selection(None);
                shared.play_pos.store(r.start, Ordering::Relaxed);
            }
            Cmd::Clear => self.edit("Clear", |s, _, r| s.clear(r)),
            Cmd::Trim => {
                if sel.is_none() {
                    self.say("Select what to keep");
                    return;
                }
                self.edit("Trim", |s, m, r| {
                    s.trim(r.clone());
                    m.retain(|mk| mk.pos >= r.start && mk.pos < r.end);
                    for mk in m.iter_mut() {
                        mk.pos -= r.start;
                    }
                });
                shared.set_selection(None);
                self.view = None;
            }
            Cmd::InsertSilence => {
                let at = sel.as_ref().map_or_else(|| shared.play_pos.load(Ordering::Relaxed), |r| r.start);
                let frames = (self.silence_ms / 1000.0 * shared.lock().sample.rate as f32) as usize;
                self.edit("Insert silence", |s, m, _| {
                    s.insert_silence(at, frames);
                    for mk in m.iter_mut().filter(|mk| mk.pos > at) {
                        mk.pos += frames;
                    }
                });
            }
            Cmd::SelectAll => shared.set_selection(Some(0..len)),
            Cmd::Deselect => shared.set_selection(None),
            Cmd::Reverse => self.edit("Reverse", |s, _, r| s.reverse(r)),
            Cmd::Normalize => self.edit("Normalize", |s, _, r| {
                s.normalize(r, 1.0);
            }),
            Cmd::FadeIn => self.edit("Fade in", |s, _, r| s.fade_in(r)),
            Cmd::FadeOut => self.edit("Fade out", |s, _, r| s.fade_out(r)),
            Cmd::Invert => self.edit("Reverse polarity", |s, _, r| s.invert(r)),
            Cmd::Center => self.edit("Remove DC offset", |s, _, r| s.center(r)),
            Cmd::Gain => {
                let g = util::db_to_gain(self.gain_db);
                self.edit("Gain", |s, _, r| s.gain(r, g));
            }
            Cmd::Speed => {
                let ratio = 2f64.powf(self.speed_semitones as f64 / 12.0);
                self.edit("Change speed", |s, m, r| {
                    let new_len = s.resample_range(r.clone(), ratio);
                    let delta = new_len as i64 - r.len() as i64;
                    for mk in m.iter_mut() {
                        if mk.pos >= r.end {
                            mk.pos = (mk.pos as i64 + delta).max(0) as usize;
                        } else if mk.pos > r.start {
                            mk.pos = r.start + ((mk.pos - r.start) as f64 / ratio) as usize;
                        }
                    }
                });
                shared.set_selection(None);
            }
            Cmd::SwapChannels => self.edit("Swap channels", |s, _, _| s.swap_channels()),
            Cmd::ToMono => self.edit("Convert to mono", |s, _, _| s.to_mono()),
            Cmd::Gate => {
                let t = util::db_to_gain(self.noise_db);
                self.edit("Gate noise", |s, _, r| s.gate(r, t));
            }
            Cmd::TrimNoise => {
                let t = util::db_to_gain(self.noise_db);
                self.edit("Trim side noise", |s, m, _| {
                    let kept = s.trim_noise(t);
                    m.retain(|mk| mk.pos >= kept.start && mk.pos < kept.end);
                    for mk in m.iter_mut() {
                        mk.pos -= kept.start;
                    }
                });
                shared.set_selection(None);
                self.view = None;
            }
            Cmd::AddMarker => {
                let at = sel.as_ref().map_or_else(|| shared.play_pos.load(Ordering::Relaxed), |r| r.start);
                let mut p = shared.lock();
                let Project { sample, markers, history } = &mut *p;
                history.push("Add marker", sample, markers);
                add_marker(markers, at.min(sample.len()));
                drop(p);
                shared.touch();
                self.say("Marker added");
            }
            Cmd::ClearMarkers => {
                let mut p = shared.lock();
                let Project { sample, markers, history } = &mut *p;
                history.push("Clear markers", sample, markers);
                markers.clear();
                drop(p);
                shared.touch();
                self.say("Markers cleared");
            }
            Cmd::AutoSlice => {
                let sens = self.slice_sensitivity;
                let mut found = 0;
                self.edit("Auto slice", |s, m, _| {
                    let onsets = s.detect_onsets(sens);
                    found = onsets.len();
                    for o in onsets {
                        let o = s.snap_to_zero(o, 256);
                        add_marker(m, o);
                    }
                });
                self.say(format!("Auto slice: {found} markers"));
            }
            Cmd::SelectRegionAtHead => {
                let at = shared.play_pos.load(Ordering::Relaxed);
                let p = shared.lock();
                let r = region_at(&p.markers, at, p.sample.len());
                drop(p);
                shared.set_selection(Some(r));
            }
            Cmd::ZoomFull => self.view = None,
            Cmd::ZoomSelection => {
                if let Some(r) = sel {
                    self.view = Some((r.start as f64, r.len().max(16) as f64));
                }
            }
            Cmd::ZoomIn | Cmd::ZoomOut => {
                let (s, l) = self.view_of(len);
                let f = if cmd == Cmd::ZoomIn { 0.5 } else { 2.0 };
                self.zoom(f, s + l * 0.5, len);
            }
            Cmd::PlayStop => {
                if shared.playing.load(Ordering::Relaxed) {
                    shared.playing.store(false, Ordering::Relaxed);
                } else {
                    shared.playing.store(true, Ordering::Relaxed);
                }
            }
            Cmd::Stop => {
                shared.playing.store(false, Ordering::Relaxed);
                if shared.armed.load(Ordering::Relaxed) {
                    shared.stop_recording();
                    self.say("Recording stopped");
                }
                let home = sel.map_or(self.anchor, |r| r.start);
                shared.play_pos.store(home, Ordering::Relaxed);
            }
            Cmd::Record => {
                if shared.armed.load(Ordering::Relaxed) {
                    shared.stop_recording();
                    self.say("Recording stopped");
                } else {
                    shared.playing.store(false, Ordering::Relaxed);
                    shared.start_recording(self.params.append.value());
                    self.view = None;
                    self.say("Recording armed");
                }
            }
        }
    }

    fn open_dialog(&mut self, kind: DialogKind) {
        if self.dialog_open.swap(true, Ordering::AcqRel) {
            return;
        }
        let pending = self.pending.clone();
        let open = self.dialog_open.clone();
        std::thread::spawn(move || {
            let wav = ("WAV audio", &["wav", "wave"][..]);
            let result = match kind {
                DialogKind::Load => rfd::FileDialog::new()
                    .set_title("Load a sample")
                    .add_filter(wav.0, wav.1)
                    .pick_file()
                    .map(Pending::Load),
                DialogKind::Save(format, sel) => rfd::FileDialog::new()
                    .set_title("Save sample as")
                    .add_filter(wav.0, wav.1)
                    .set_file_name("sample.wav")
                    .save_file()
                    .map(|p| Pending::Save(p, format, sel)),
                DialogKind::Folder => rfd::FileDialog::new().set_title("Export regions to a folder").pick_folder().map(Pending::Folder),
            };
            if let (Some(result), Ok(mut queue)) = (result, pending.lock()) {
                queue.push(result);
            }
            open.store(false, Ordering::Release);
        });
    }

    fn finish_dialogs(&mut self) {
        let items: Vec<Pending> = self.pending.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default();
        let shared = self.shared.clone();
        for item in items {
            match item {
                Pending::Load(path) => match load_wav(&path) {
                    Ok(sample) => {
                        shared.stop_recording();
                        let mut p = shared.lock();
                        let Project { sample: cur, markers, history } = &mut *p;
                        history.push("Load", cur, markers);
                        *cur = sample;
                        markers.clear();
                        let frames = cur.len();
                        drop(p);
                        shared.set_selection(None);
                        shared.play_pos.store(0, Ordering::Relaxed);
                        shared.touch();
                        self.view = None;
                        self.say(format!("Loaded {frames} frames"));
                    }
                    Err(e) => self.say(format!("Couldn't load: {e}")),
                },
                Pending::Save(path, format, selection) => {
                    let p = shared.lock();
                    let range = if selection { shared.selection().unwrap_or(0..p.sample.len()) } else { 0..p.sample.len() };
                    let result = save_wav(&path, &p.sample, range, format);
                    drop(p);
                    self.say(match result {
                        Ok(()) => format!("Saved {}", path.display()),
                        Err(e) => format!("Couldn't save: {e}"),
                    });
                }
                Pending::Folder(dir) => {
                    let p = shared.lock();
                    let n = p.markers.len() + 1;
                    let mut written = 0;
                    let mut error = None;
                    for i in 0..n {
                        let r = region_by_index(&p.markers, i, p.sample.len());
                        if r.is_empty() {
                            continue;
                        }
                        let path = dir.join(format!("region_{:02}.wav", i + 1));
                        match save_wav(&path, &p.sample, r, Format::Pcm24) {
                            Ok(()) => written += 1,
                            Err(e) => error = Some(e),
                        }
                    }
                    drop(p);
                    self.say(match error {
                        None => format!("Exported {written} regions"),
                        Some(e) => format!("Exported {written} regions, then: {e}"),
                    });
                }
            }
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context, cmds: &mut Vec<Cmd>) {
        use egui::Key;
        ctx.input(|i| {
            let cmd = i.modifiers.command;
            let shift = i.modifiers.shift;
            let pressed = |k: Key| i.key_pressed(k);
            let event = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            if pressed(Key::Space) {
                cmds.push(Cmd::PlayStop);
            }
            if cmd && pressed(Key::Z) {
                cmds.push(Cmd::Undo);
            }
            if cmd && pressed(Key::A) {
                cmds.push(Cmd::SelectAll);
            }
            if event(|e| matches!(e, egui::Event::Cut)) || (cmd && pressed(Key::X)) {
                cmds.push(Cmd::Cut);
            }
            if event(|e| matches!(e, egui::Event::Copy)) || (cmd && pressed(Key::C)) {
                cmds.push(Cmd::Copy);
            }
            if event(|e| matches!(e, egui::Event::Paste(_))) || (cmd && pressed(Key::V)) {
                cmds.push(if shift { Cmd::PasteMix } else { Cmd::PasteInsert });
            }
            if pressed(Key::Delete) || pressed(Key::Backspace) {
                cmds.push(if shift { Cmd::Clear } else { Cmd::Delete });
            }
            if pressed(Key::M) {
                cmds.push(Cmd::AddMarker);
            }
            if pressed(Key::Home) {
                cmds.push(Cmd::ZoomFull);
            }
            if pressed(Key::End) {
                cmds.push(Cmd::ZoomSelection);
            }
            if pressed(Key::PageUp) {
                cmds.push(Cmd::ZoomIn);
            }
            if pressed(Key::PageDown) {
                cmds.push(Cmd::ZoomOut);
            }
            if pressed(Key::Escape) {
                cmds.push(Cmd::Deselect);
            }
        });
    }
}

#[derive(Clone, Copy)]
enum DialogKind {
    Load,
    Save(Format, bool),
    Folder,
}

// ---- Markers and regions (pure helpers, tested below) -----------------------------------------

fn add_marker(markers: &mut Vec<Marker>, pos: usize) {
    if markers.iter().any(|m| m.pos == pos) {
        return;
    }
    markers.push(Marker { pos, name: String::new() });
    markers.sort_by_key(|m| m.pos);
    for (i, m) in markers.iter_mut().enumerate() {
        m.name = format!("{}", i + 1);
    }
}

/// Markers inside a deleted range go, and the ones after it move down.
fn remove_range_from_markers(markers: &mut Vec<Marker>, r: &Range) {
    markers.retain(|m| m.pos < r.start || m.pos >= r.end);
    for m in markers.iter_mut().filter(|m| m.pos >= r.end) {
        m.pos -= r.len();
    }
}

/// The region `i` of `markers.len() + 1`: from the previous marker (or the start) to the next
/// (or the end).
fn region_by_index(markers: &[Marker], i: usize, len: usize) -> Range {
    let start = if i == 0 { 0 } else { markers[i - 1].pos };
    let end = markers.get(i).map_or(len, |m| m.pos);
    start.min(len)..end.min(len)
}

fn region_at(markers: &[Marker], pos: usize, len: usize) -> Range {
    let i = markers.iter().filter(|m| m.pos <= pos).count();
    region_by_index(markers, i, len)
}

fn fmt_time(frames: usize, rate: u32) -> String {
    let secs = frames as f64 / rate.max(1) as f64;
    format!("{}:{:06.3}", (secs / 60.0).floor() as u32, secs % 60.0)
}

fn build_lanes(sample: &Sample, start: f64, len: f64, cols: usize) -> Vec<Vec<(f32, f32)>> {
    let per_col = len / cols.max(1) as f64;
    (0..sample.channels.len())
        .map(|ch| {
            (0..cols)
                .map(|col| {
                    let a = start + col as f64 * per_col;
                    if per_col < 1.0 {
                        let v = sample.read(a, ch);
                        (v, v)
                    } else {
                        sample.min_max(a as usize..(a + per_col).ceil() as usize, Some(ch))
                    }
                })
                .collect()
        })
        .collect()
}

// ---- Pure layout helpers (tested below) --------------------------------------------------------

/// The visible window as fractions (0..1) of the whole sample, for the overview strip.
fn window_fractions(start: f64, vlen: f64, len: usize) -> (f32, f32) {
    let total = len.max(1) as f64;
    ((start / total).clamp(0.0, 1.0) as f32, ((start + vlen) / total).clamp(0.0, 1.0) as f32)
}

/// Where the view starts when the overview is clicked at `centre` (a frame): the window is
/// centred there and kept inside the sample.
fn view_start_for_centre(centre: f64, vlen: f64, len: usize) -> f64 {
    (centre - vlen * 0.5).clamp(0.0, (len as f64 - vlen).max(0.0))
}

/// Amplitude of a dB level, for the grid lines of a waveform lane.
fn db_amp(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn fmt_hz(hz: f32) -> String {
    if hz >= 1000.0 {
        format!("{} kHz", hz / 1000.0)
    } else {
        format!("{hz} Hz")
    }
}

/// Frequency axis ticks between `lo` and `hi` Hz: (position from the bottom, 0 to 1, label).
fn freq_ticks(natural: bool, lo: f32, hi: f32) -> Vec<(f32, String)> {
    [50.0f32, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 20_000.0]
        .into_iter()
        .filter(|&hz| hz > lo && hz < hi * 0.97)
        .map(|hz| {
            let t = if natural { (hz / lo).ln() / (hi / lo).ln() } else { hz / hi };
            (t, fmt_hz(hz))
        })
        .collect()
}

// ---- Drawing helpers -----------------------------------------------------------------------------

fn lerp_colour(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

fn card_frame() -> egui::Frame {
    egui::Frame::new().fill(PANEL).corner_radius(7.0).inner_margin(egui::Margin::symmetric(5, 3))
}

fn chip_ui(ui: &mut egui::Ui, text: &str, selected: bool, accent: Color32) -> egui::Response {
    let colour = if selected { accent } else { Color32::from_gray(205) };
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(12.0), colour);
    let size = Vec2::new((galley.size().x + 16.0).max(26.0), 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if selected {
        accent.gamma_multiply(0.20)
    } else if resp.is_pointer_button_down_on() {
        PANEL_HI.gamma_multiply(1.3)
    } else if resp.hovered() {
        PANEL_HI
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 5.0, fill);
    if selected {
        painter.rect_stroke(rect, 5.0, Stroke::new(1.0, accent.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    painter.galley(Pos2::new(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5), galley, colour);
    resp
}

/// A command button: a chip that sends `cmd`.
fn quick(ui: &mut egui::Ui, cmds: &mut Vec<Cmd>, text: &str, cmd: Cmd, hover: &str) {
    if chip_ui(ui, text, false, ACCENT).on_hover_text(hover).clicked() {
        cmds.push(cmd);
    }
}

/// A square button with an icon drawn by `paint(painter, centre, colour)`.
fn icon_button(
    ui: &mut egui::Ui,
    size: Vec2,
    active: Option<Color32>,
    hover: &str,
    paint: impl FnOnce(&egui::Painter, Pos2, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    let fill = match active {
        Some(c) => c.gamma_multiply(if resp.hovered() { 0.38 } else { 0.28 }),
        None if resp.is_pointer_button_down_on() => PANEL_HI.gamma_multiply(1.4),
        None if resp.hovered() => PANEL_HI,
        None => PANEL,
    };
    painter.rect_filled(rect, 8.0, fill);
    if let Some(c) = active {
        painter.rect_stroke(rect, 8.0, Stroke::new(1.0, c.gamma_multiply(0.8)), egui::StrokeKind::Inside);
    }
    paint(painter, rect.center(), active.unwrap_or(Color32::from_gray(215)));
    resp.on_hover_text(hover)
}

fn item(ui: &mut egui::Ui, cmds: &mut Vec<Cmd>, text: &str, cmd: Cmd) {
    if ui.button(text).clicked() {
        cmds.push(cmd);
        ui.close();
    }
}

fn set<P: Param>(setter: &ParamSetter, param: &P, value: P::Plain) {
    setter.begin_set_parameter(param);
    setter.set_parameter(param, value);
    setter.end_set_parameter(param);
}

/// Runs `add` in a left-to-right row with centred contents inside `rect`.
fn row(ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
        add(ui);
    });
}

fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(10.0).color(LABEL));
}

impl NiceEguiApp for WaveEditor {
    fn build(
        &mut self,
        ctx: egui::Context,
        gui: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        let mut style = (*ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BACKGROUND;
        style.visuals.selection.bg_fill = ACCENT.gamma_multiply(0.6);
        style.visuals.window_fill = PANEL;
        style.visuals.extreme_bg_color = GRAPH;
        let w = &mut style.visuals.widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            s.corner_radius = egui::CornerRadius::same(5);
        }
        w.inactive.weak_bg_fill = PANEL;
        w.inactive.bg_fill = PANEL;
        w.hovered.weak_bg_fill = PANEL_HI;
        w.open.weak_bg_fill = PANEL_HI;
        style.spacing.button_padding = Vec2::new(8.0, 3.0);
        ctx.set_global_style(style);
        self.gui = Some(gui);
        Ok(())
    }

    fn editor_closed(&mut self) {
        self.gui = None;
        self.spec.texture = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut nice_plug_egui::Frame) {
        if self.gui.is_none() {
            return;
        }
        let ctx = ui.ctx().clone();
        ctx.request_repaint();
        let shared = self.shared.clone();
        if shared.armed.load(Ordering::Relaxed) {
            shared.drain();
        }
        self.finish_dialogs();
        self.update_meters();

        let mut cmds: Vec<Cmd> = Vec::new();
        self.handle_keys(&ctx, &mut cmds);

        ResizableWindow::new("resize").min_size(Vec2::new(MIN_SIZE.width, MIN_SIZE.height)).show(ui, |ui| {
            egui::Frame::default().inner_margin(8.0).show(ui, |ui| {
                let full = ui.available_rect_before_wrap();
                ui.allocate_rect(full, Sense::hover());
                let gap = 5.0;
                let mut y = full.top();
                let mut next = |h: f32| {
                    let r = Rect::from_min_size(Pos2::new(full.left(), y), Vec2::new(full.width(), h));
                    y += h + gap;
                    r
                };
                let menu_row = next(26.0);
                let transport_row = next(46.0);
                let edit_row = next(30.0);
                let tools_row = next(30.0);
                let status_h = 20.0;
                let overview_h = 30.0;
                let meter_w = 76.0;
                let bottom = full.bottom();
                let status_rect = Rect::from_min_max(Pos2::new(full.left(), bottom - status_h), Pos2::new(full.right(), bottom));
                let overview_rect =
                    Rect::from_min_max(Pos2::new(full.left(), status_rect.top() - gap - overview_h), Pos2::new(full.right() - meter_w - 6.0, status_rect.top() - gap));
                let main = Rect::from_min_max(Pos2::new(full.left(), y), Pos2::new(full.right() - meter_w - 6.0, overview_rect.top() - gap));
                let meter_rect = Rect::from_min_max(Pos2::new(main.right() + 6.0, main.top()), Pos2::new(full.right(), status_rect.top() - gap));

                self.menu_row(ui, menu_row, &mut cmds);
                self.transport_row(ui, transport_row, &mut cmds);
                self.edit_row(ui, edit_row, &mut cmds);
                self.tools_row(ui, tools_row, &mut cmds);
                self.main_view(ui, main, &mut cmds);
                self.overview(ui, overview_rect);
                self.meter_view(ui, meter_rect);
                self.status_bar(ui, status_rect);
            });
        });

        for cmd in cmds {
            self.run(cmd, &ctx);
        }
    }
}

impl WaveEditor {
    fn update_meters(&mut self) {
        let now = Instant::now();
        let fall = self.last_frame.map_or(0.0, |t| (now - t).as_secs_f32()) * FALL_DB_PER_SECOND;
        self.last_frame = Some(now);
        for c in 0..2 {
            self.meters[0][c] = (self.meters[0][c] - fall).max(self.shared.in_peak[c].swap(FLOOR_DB, Ordering::Relaxed));
            self.meters[1][c] = (self.meters[1][c] - fall).max(self.shared.out_peak[c].swap(FLOOR_DB, Ordering::Relaxed));
        }
    }

    /// Title, the four menus, and the view and zoom controls on the right.
    fn menu_row(&mut self, ui: &mut egui::Ui, rect: Rect, cmds: &mut Vec<Cmd>) {
        row(ui, rect, |ui| {
            ui.label(RichText::new("OPEN WAVE EDITOR").size(13.0).strong().color(Color32::from_gray(200)));
            ui.add_space(8.0);
            ui.menu_button("File", |ui| {
                item(ui, cmds, "New", Cmd::New);
                item(ui, cmds, "Load sample…", Cmd::Load);
                ui.separator();
                item(ui, cmds, "Save as 16-bit WAV…", Cmd::Save(Format::Pcm16, false));
                item(ui, cmds, "Save as 24-bit WAV…", Cmd::Save(Format::Pcm24, false));
                item(ui, cmds, "Save as 32-bit float WAV…", Cmd::Save(Format::Float32, false));
                item(ui, cmds, "Save selection as 24-bit WAV…", Cmd::Save(Format::Pcm24, true));
                ui.separator();
                item(ui, cmds, "Export regions to a folder…", Cmd::ExportRegions);
            });
            ui.menu_button("Edit", |ui| {
                item(ui, cmds, "Undo (Ctrl+Z)", Cmd::Undo);
                ui.separator();
                item(ui, cmds, "Cut (Ctrl+X)", Cmd::Cut);
                item(ui, cmds, "Copy (Ctrl+C)", Cmd::Copy);
                item(ui, cmds, "Paste insert (Ctrl+V)", Cmd::PasteInsert);
                item(ui, cmds, "Paste replace", Cmd::PasteReplace);
                item(ui, cmds, "Paste mix (Shift+Ctrl+V)", Cmd::PasteMix);
                ui.separator();
                item(ui, cmds, "Delete (Del)", Cmd::Delete);
                item(ui, cmds, "Clear (Shift+Del)", Cmd::Clear);
                item(ui, cmds, "Trim to selection", Cmd::Trim);
                item(ui, cmds, "Insert silence", Cmd::InsertSilence);
                ui.separator();
                item(ui, cmds, "Select all (Ctrl+A)", Cmd::SelectAll);
                item(ui, cmds, "Deselect (Esc)", Cmd::Deselect);
            });
            ui.menu_button("Process", |ui| {
                item(ui, cmds, "Normalize", Cmd::Normalize);
                item(ui, cmds, "Fade in", Cmd::FadeIn);
                item(ui, cmds, "Fade out", Cmd::FadeOut);
                item(ui, cmds, "Reverse", Cmd::Reverse);
                item(ui, cmds, "Reverse polarity", Cmd::Invert);
                item(ui, cmds, "Remove DC offset", Cmd::Center);
                ui.separator();
                item(ui, cmds, "Gain", Cmd::Gain);
                item(ui, cmds, "Change speed (resample)", Cmd::Speed);
                ui.separator();
                item(ui, cmds, "Gate noise", Cmd::Gate);
                item(ui, cmds, "Trim side noise", Cmd::TrimNoise);
                ui.separator();
                item(ui, cmds, "Swap channels", Cmd::SwapChannels);
                item(ui, cmds, "Convert to mono", Cmd::ToMono);
            });
            ui.menu_button("Regions", |ui| {
                item(ui, cmds, "Add marker (M)", Cmd::AddMarker);
                item(ui, cmds, "Auto slice", Cmd::AutoSlice);
                item(ui, cmds, "Select region at the play head", Cmd::SelectRegionAtHead);
                item(ui, cmds, "Clear all markers", Cmd::ClearMarkers);
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                card_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                    for (text, mode, hover) in [
                        ("Dual", ViewMode::Dual, "Waveform above, spectrogram below"),
                        ("Spectrum", ViewMode::Spectrum, "Spectrogram only"),
                        ("Wave", ViewMode::Wave, "Waveform only"),
                    ] {
                        if chip_ui(ui, text, self.mode == mode, WAVE).on_hover_text(hover).clicked() {
                            self.mode = mode;
                        }
                    }
                });
                ui.add_space(6.0);
                card_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                    quick(ui, cmds, "+", Cmd::ZoomIn, "Zoom in (Page Up, or the mouse wheel)");
                    quick(ui, cmds, "-", Cmd::ZoomOut, "Zoom out (Page Down, or the mouse wheel)");
                    quick(ui, cmds, "Selection", Cmd::ZoomSelection, "Zoom to the selection (End)");
                    quick(ui, cmds, "Fit", Cmd::ZoomFull, "Show the whole sample (Home)");
                });
            });
        });
    }

    /// Record, play, stop, loop with drawn icons; the time readout; Start, Monitor, Append, Follow.
    fn transport_row(&mut self, ui: &mut egui::Ui, rect: Rect, cmds: &mut Vec<Cmd>) {
        let Some(gui) = self.gui.as_ref() else {
            return;
        };
        let setter = &gui.param_setter();
        let params = &*self.params;
        let shared = &*self.shared;
        let armed = shared.armed.load(Ordering::Relaxed);
        let playing = shared.playing.load(Ordering::Relaxed);
        let looping = params.looping.value();
        let (len, rate) = {
            let p = shared.lock();
            (p.sample.len(), p.sample.rate)
        };
        let shown = if armed { len } else { shared.play_pos.load(Ordering::Relaxed) };

        ui.painter().rect_filled(rect, 10.0, PANEL.gamma_multiply(0.7));
        row(ui, rect.shrink2(Vec2::new(8.0, 0.0)), |ui| {
            let size = Vec2::new(38.0, 34.0);
            let rec_colour = if armed { HOT } else { Color32::from_rgb(200, 70, 62) };
            if icon_button(ui, size, armed.then_some(HOT), "Arm recording: the input is captured as set under Start", |p, c, _| {
                p.circle_filled(c, 7.0, rec_colour);
            })
            .clicked()
            {
                cmds.push(Cmd::Record);
            }
            if icon_button(ui, size, playing.then_some(LEVEL), "Play or pause (Space)", |p, c, col| {
                if playing {
                    p.rect_filled(Rect::from_center_size(c + Vec2::new(-3.8, 0.0), Vec2::new(4.0, 13.0)), 1.0, col);
                    p.rect_filled(Rect::from_center_size(c + Vec2::new(3.8, 0.0), Vec2::new(4.0, 13.0)), 1.0, col);
                } else {
                    p.add(Path::convex_polygon(
                        vec![c + Vec2::new(-5.0, -7.0), c + Vec2::new(-5.0, 7.0), c + Vec2::new(7.0, 0.0)],
                        col,
                        Stroke::NONE,
                    ));
                }
            })
            .clicked()
            {
                cmds.push(Cmd::PlayStop);
            }
            if icon_button(ui, size, None, "Stop and return to the start", |p, c, col| {
                p.rect_filled(Rect::from_center_size(c, Vec2::splat(12.0)), 2.0, col);
            })
            .clicked()
            {
                cmds.push(Cmd::Stop);
            }
            if icon_button(ui, size, looping.then_some(ACCENT), "Loop the selection, or everything", |p, c, col| {
                let body = Rect::from_center_size(c + Vec2::new(0.0, 1.0), Vec2::new(16.0, 10.0));
                p.rect_stroke(body, 4.0, Stroke::new(1.8, col), egui::StrokeKind::Middle);
                // A gap in the top edge, closed by an arrow head.
                p.rect_filled(Rect::from_center_size(Pos2::new(c.x + 2.0, body.top()), Vec2::new(6.0, 4.0)), 0.0, p_fill(looping));
                p.add(Path::convex_polygon(
                    vec![Pos2::new(c.x + 6.0, body.top() - 3.5), Pos2::new(c.x + 6.0, body.top() + 3.5), Pos2::new(c.x + 11.0, body.top())],
                    col,
                    Stroke::NONE,
                ));
            })
            .clicked()
            {
                set(setter, &params.looping, !looping);
            }
            ui.add_space(8.0);

            // Time readout.
            let (box_rect, _) = ui.allocate_exact_size(Vec2::new(150.0, 36.0), Sense::hover());
            ui.painter().rect_filled(box_rect, 7.0, GRAPH);
            ui.painter().rect_stroke(box_rect, 7.0, Stroke::new(1.0, GRID), egui::StrokeKind::Inside);
            ui.painter().text(
                box_rect.center() + Vec2::new(0.0, 2.0),
                Align2::CENTER_CENTER,
                fmt_time(shown, rate),
                FontId::monospace(22.0),
                if armed { HOT } else { Color32::from_rgb(235, 238, 242) },
            );
            ui.painter().text(
                box_rect.left_top() + Vec2::new(7.0, 3.0),
                Align2::LEFT_TOP,
                if armed { "REC" } else { "POS" },
                FontId::proportional(8.5),
                LABEL,
            );
            ui.add_space(10.0);

            caption(ui, "START");
            let current = params.start.value();
            egui::ComboBox::from_id_salt("start").width(84.0).selected_text(start_name(current)).show_ui(ui, |ui| {
                for v in [StartParam::Now, StartParam::OnInput, StartParam::OnPlay] {
                    if ui.selectable_label(current == v, start_name(v)).clicked() && current != v {
                        set(setter, &params.start, v);
                    }
                }
            });
            ui.add_space(4.0);
            for (text, value, param, hover) in [
                ("Monitor", params.monitor.value(), &params.monitor, "Hear the input while it passes through"),
                ("Append", params.append.value(), &params.append, "Add a new recording to the end of the sample"),
                ("Follow", params.follow.value(), &params.follow, "The host's transport plays and stops the sample"),
            ] {
                if chip_ui(ui, text, value, LEVEL).on_hover_text(hover).clicked() {
                    set(setter, param, !value);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(3.0, 0.0);
                let mut natural = self.natural;
                if chip_ui(ui, "Natural", natural, MARKER).on_hover_text("Spectrum rows are spaced like pitch, not evenly").clicked() {
                    natural = !natural;
                }
                self.natural = natural;
                let mut snap_regions = self.snap_regions;
                if chip_ui(ui, "Markers", snap_regions, MARKER).on_hover_text("Snap clicks and selections to markers").clicked() {
                    snap_regions = !snap_regions;
                }
                self.snap_regions = snap_regions;
                let mut snap_zero = self.snap_zero;
                if chip_ui(ui, "Zero", snap_zero, MARKER).on_hover_text("Snap clicks and selections to a zero crossing").clicked() {
                    snap_zero = !snap_zero;
                }
                self.snap_zero = snap_zero;
            });
        });
    }

    /// Edit, process and marker buttons in grouped cards.
    fn edit_row(&mut self, ui: &mut egui::Ui, rect: Rect, cmds: &mut Vec<Cmd>) {
        row(ui, rect, |ui| {
            for group in 0..3 {
                card_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(1.0, 0.0);
                    match group {
                        0 => {
                            quick(ui, cmds, "Undo", Cmd::Undo, "Undo the last edit (Ctrl+Z)");
                            quick(ui, cmds, "Cut", Cmd::Cut, "Ctrl+X");
                            quick(ui, cmds, "Copy", Cmd::Copy, "Ctrl+C");
                            quick(ui, cmds, "Paste", Cmd::PasteInsert, "Insert the clipboard at the selection or play head (Ctrl+V)");
                            quick(ui, cmds, "Delete", Cmd::Delete, "Remove the selection and close the gap (Del)");
                            quick(ui, cmds, "Trim", Cmd::Trim, "Keep only the selection");
                        }
                        1 => {
                            quick(ui, cmds, "Normalize", Cmd::Normalize, "Raise the peak to full scale");
                            quick(ui, cmds, "Fade in", Cmd::FadeIn, "Fade the selection in");
                            quick(ui, cmds, "Fade out", Cmd::FadeOut, "Fade the selection out");
                            quick(ui, cmds, "Reverse", Cmd::Reverse, "Play the selection backwards");
                        }
                        _ => {
                            quick(ui, cmds, "+ Marker", Cmd::AddMarker, "Add a marker at the selection start or play head (M)");
                            quick(ui, cmds, "Slice", Cmd::AutoSlice, "Add a marker at every hit");
                        }
                    }
                });
            }
        });
    }

    /// The values the process buttons use, each with its button.
    fn tools_row(&mut self, ui: &mut egui::Ui, rect: Rect, cmds: &mut Vec<Cmd>) {
        row(ui, rect, |ui| {
            let tool = |ui: &mut egui::Ui, title: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                card_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                    caption(ui, title);
                    add(ui);
                });
            };
            tool(ui, "GAIN", &mut |ui| {
                ui.add(egui::DragValue::new(&mut self.gain_db).range(-48.0..=48.0).speed(0.1).suffix(" dB"));
                quick(ui, cmds, "Apply", Cmd::Gain, "Change the level of the selection");
            });
            tool(ui, "SPEED", &mut |ui| {
                ui.add(egui::DragValue::new(&mut self.speed_semitones).range(-48.0..=48.0).speed(0.1).suffix(" st"));
                quick(ui, cmds, "Apply", Cmd::Speed, "Resample: speed and pitch change together");
            });
            tool(ui, "SILENCE", &mut |ui| {
                ui.add(egui::DragValue::new(&mut self.silence_ms).range(1.0..=60_000.0).speed(5.0).suffix(" ms"));
                quick(ui, cmds, "Insert", Cmd::InsertSilence, "Insert silence at the selection start or play head");
            });
            tool(ui, "NOISE", &mut |ui| {
                ui.add(egui::DragValue::new(&mut self.noise_db).range(-90.0..=-6.0).speed(0.2).suffix(" dB"));
                quick(ui, cmds, "Gate", Cmd::Gate, "Silence everything below this level");
                quick(ui, cmds, "Trim ends", Cmd::TrimNoise, "Cut the quiet ends below this level");
            });
            tool(ui, "SLICE", &mut |ui| {
                ui.add(egui::DragValue::new(&mut self.slice_sensitivity).range(0.0..=1.0).speed(0.01).fixed_decimals(2).prefix("sens "));
            });
        });
    }

    fn snap(&self, frame: usize, px_frames: f64) -> usize {
        let p = self.shared.lock();
        let mut f = frame.min(p.sample.len());
        if self.snap_regions {
            let reach = (px_frames * 8.0) as usize;
            if let Some(m) = p.markers.iter().min_by_key(|m| m.pos.abs_diff(f)).filter(|m| m.pos.abs_diff(f) <= reach) {
                return m.pos;
            }
        }
        if self.snap_zero {
            f = p.sample.snap_to_zero(f, (px_frames * 8.0).max(64.0) as usize);
        }
        f
    }

    fn main_view(&mut self, ui: &mut egui::Ui, rect: Rect, cmds: &mut Vec<Cmd>) {
        let shared = self.shared.clone();
        let (len, rate, markers) = {
            let p = shared.lock();
            (p.sample.len(), p.sample.rate, p.markers.iter().map(|m| (m.pos, m.name.clone())).collect::<Vec<_>>())
        };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, GRAPH);

        let (wave_rect, spec_rect) = match self.mode {
            ViewMode::Wave => (Some(rect), None),
            ViewMode::Spectrum => (None, Some(rect)),
            ViewMode::Dual => {
                let mid = rect.top() + rect.height() * 0.5;
                (
                    Some(Rect::from_min_max(rect.min, Pos2::new(rect.right(), mid - 2.0))),
                    Some(Rect::from_min_max(Pos2::new(rect.left(), mid + 2.0), rect.max)),
                )
            }
        };

        let ruler_h = 20.0;
        let plot = Rect::from_min_max(Pos2::new(rect.left() + GUTTER, rect.top() + ruler_h), Pos2::new(rect.right() - 6.0, rect.bottom() - 2.0));
        let (start, vlen) = self.view_of(len);
        let frames_per_px = vlen / plot.width().max(1.0) as f64;
        let x_of = |f: f64| plot.left() + ((f - start) / vlen) as f32 * plot.width();
        let frame_of = |x: f32| (start + ((x - plot.left()) / plot.width().max(1.0)) as f64 * vlen).clamp(0.0, len as f64) as usize;

        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let hover = response.hover_pos();

        if let Some(r) = wave_rect {
            let r = Rect::from_min_max(Pos2::new(plot.left(), r.top() + ruler_h), Pos2::new(plot.right(), r.bottom() - 2.0));
            self.draw_wave(&painter, r, start, vlen, len);
        }
        if let Some(r) = spec_rect {
            let top = if wave_rect.is_some() { r.top() + 3.0 } else { rect.top() + ruler_h };
            let r = Rect::from_min_max(Pos2::new(plot.left(), top), Pos2::new(plot.right(), r.bottom() - 2.0));
            self.draw_spectrum(ui, &painter, r, start, vlen, len);
        }
        if len == 0 {
            let c = plot.center();
            painter.circle_filled(c - Vec2::new(0.0, 22.0), 9.0, HOT.gamma_multiply(0.55));
            painter.text(c + Vec2::new(0.0, 6.0), Align2::CENTER_CENTER, "No audio yet", FontId::proportional(17.0), Color32::from_gray(190));
            painter.text(c + Vec2::new(0.0, 28.0), Align2::CENTER_CENTER, "Press record, or load a WAV file from File", FontId::proportional(12.5), LABEL);
        }

        self.draw_ruler(&painter, Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + ruler_h)), plot, start, vlen, rate);

        let overlay = Rect::from_min_max(Pos2::new(plot.left(), rect.top() + ruler_h), Pos2::new(plot.right(), rect.bottom() - 2.0));
        let near = |x: f32, f: usize| (x_of(f as f64) - x).abs() <= 6.0;

        // Selection with handles.
        if let Some(sel) = shared.selection() {
            let sel_rect = Rect::from_min_max(
                Pos2::new(x_of(sel.start as f64).clamp(plot.left(), plot.right()), overlay.top()),
                Pos2::new(x_of(sel.end as f64).clamp(plot.left(), plot.right()), overlay.bottom()),
            );
            painter.rect_filled(sel_rect, 0.0, ACCENT.gamma_multiply(0.16));
            for f in [sel.start, sel.end] {
                let x = x_of(f as f64);
                if x >= plot.left() - 0.5 && x <= plot.right() + 0.5 {
                    let hot = hover.is_some_and(|h| near(h.x, f) && overlay.contains(h));
                    painter.line_segment([Pos2::new(x, overlay.top()), Pos2::new(x, overlay.bottom())], Stroke::new(if hot { 2.0 } else { 1.0 }, ACCENT));
                    let grip = Rect::from_center_size(Pos2::new(x, overlay.center().y), Vec2::new(if hot { 7.0 } else { 5.0 }, 22.0));
                    painter.rect_filled(grip, 3.0, if hot { Color32::from_rgb(255, 190, 150) } else { ACCENT });
                    painter.line_segment(
                        [Pos2::new(x, grip.top() + 6.0), Pos2::new(x, grip.bottom() - 6.0)],
                        Stroke::new(1.0, Color32::from_rgb(90, 45, 25)),
                    );
                }
            }
            if sel_rect.width() > 70.0 {
                painter.text(
                    Pos2::new(sel_rect.center().x, overlay.bottom() - 4.0),
                    Align2::CENTER_BOTTOM,
                    fmt_time(sel.len(), rate),
                    FontId::monospace(10.5),
                    ACCENT,
                );
            }
        }

        // Marker flags.
        for (pos, name) in &markers {
            let x = x_of(*pos as f64);
            if x >= plot.left() && x <= plot.right() {
                painter.line_segment([Pos2::new(x, overlay.top()), Pos2::new(x, overlay.bottom())], Stroke::new(1.0, MARKER.gamma_multiply(0.75)));
                let galley = painter.layout_no_wrap(name.clone(), FontId::proportional(10.5), Color32::from_rgb(10, 20, 32));
                let flag = Rect::from_min_size(Pos2::new(x, overlay.top()), Vec2::new(galley.size().x + 9.0, 14.0));
                painter.add(Path::convex_polygon(
                    vec![flag.left_top(), flag.right_top(), Pos2::new(flag.right() + 4.0, flag.center().y), flag.right_bottom(), flag.left_bottom()],
                    MARKER,
                    Stroke::NONE,
                ));
                painter.galley(Pos2::new(x + 4.0, flag.center().y - galley.size().y * 0.5), galley, MARKER);
            }
        }

        // Play head with a small cap.
        let head = shared.play_pos.load(Ordering::Relaxed) as f64;
        let hx = x_of(head);
        if hx >= plot.left() && hx <= plot.right() {
            let playing = shared.playing.load(Ordering::Relaxed);
            let colour = if playing { Color32::WHITE } else { Color32::from_gray(165) };
            painter.line_segment([Pos2::new(hx, overlay.top()), Pos2::new(hx, overlay.bottom())], Stroke::new(if playing { 1.5 } else { 1.0 }, colour));
            painter.add(Path::convex_polygon(
                vec![Pos2::new(hx - 5.0, rect.top() + 11.0), Pos2::new(hx + 5.0, rect.top() + 11.0), Pos2::new(hx, rect.top() + ruler_h)],
                colour,
                Stroke::NONE,
            ));
        }
        if shared.armed.load(Ordering::Relaxed) {
            let waiting = !shared.capturing.load(Ordering::Relaxed);
            let label = if waiting { "WAITING FOR INPUT" } else { "RECORDING" };
            let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), Color32::WHITE);
            let pill = Rect::from_min_size(
                Pos2::new(plot.right() - galley.size().x - 34.0, plot.top() + 8.0),
                Vec2::new(galley.size().x + 26.0, 20.0),
            );
            painter.rect_filled(pill, 10.0, HOT.gamma_multiply(if waiting { 0.45 } else { 0.8 }));
            painter.circle_filled(Pos2::new(pill.left() + 10.0, pill.center().y), 4.0, Color32::WHITE);
            painter.galley(Pos2::new(pill.left() + 19.0, pill.center().y - galley.size().y * 0.5), galley, Color32::WHITE);
        }

        // Hover: a cursor line with the time and frame under it.
        if let Some(pos) = hover.filter(|p| plot.contains(*p)) {
            if shared.selection().is_some_and(|s| near(pos.x, s.start) || near(pos.x, s.end)) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if len > 0 && self.drag.is_none() {
                painter.line_segment([Pos2::new(pos.x, overlay.top()), Pos2::new(pos.x, overlay.bottom())], Stroke::new(1.0, Color32::from_white_alpha(70)));
                let f = frame_of(pos.x);
                let text = format!("{}  f {f}", fmt_time(f, rate));
                let galley = painter.layout_no_wrap(text, FontId::monospace(10.5), TEXT);
                let w = galley.size().x + 12.0;
                let x = if pos.x + 10.0 + w > plot.right() { pos.x - 10.0 - w } else { pos.x + 10.0 };
                let tag = Rect::from_min_size(Pos2::new(x, overlay.top() + 20.0), Vec2::new(w, 18.0));
                painter.rect_filled(tag, 5.0, Color32::from_rgba_unmultiplied(8, 10, 14, 220));
                painter.galley(Pos2::new(tag.left() + 6.0, tag.center().y - galley.size().y * 0.5), galley, TEXT);
            }
        }

        // Wheel: zoom around the pointer; with Shift, scroll.
        if let Some(pos) = hover.filter(|p| plot.contains(*p)) {
            let (scroll, shift) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift));
            let amount = if scroll.y != 0.0 { scroll.y } else { scroll.x };
            if amount != 0.0 && len > 0 {
                if shift || scroll.x != 0.0 && scroll.y == 0.0 {
                    let (s, l) = self.view_of(len);
                    if l < len as f64 {
                        let ns = (s - amount as f64 * frames_per_px).clamp(0.0, len as f64 - l);
                        self.view = Some((ns, l));
                    }
                } else {
                    let factor = (-amount as f64 * 0.004).exp();
                    self.zoom(factor, frame_of(pos.x) as f64, len);
                }
            }
        }

        // Clicking and dragging.
        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos().filter(|p| plot.contains(*p)) {
                let edge = shared.selection().and_then(|s| {
                    if near(pos.x, s.start) {
                        Some(s.end)
                    } else if near(pos.x, s.end) {
                        Some(s.start)
                    } else {
                        None
                    }
                });
                self.drag = Some(match edge {
                    Some(fixed) => Drag::Edge(fixed),
                    None => Drag::New(self.snap(frame_of(pos.x), frames_per_px)),
                });
            }
        }
        if response.dragged() {
            if let (Some(pos), Some(drag)) = (response.interact_pointer_pos(), self.drag.as_ref()) {
                let fixed = match drag {
                    Drag::New(a) | Drag::Edge(a) => *a,
                };
                let now = self.snap(frame_of(pos.x.clamp(plot.left(), plot.right())), frames_per_px);
                let (a, b) = (fixed.min(now), fixed.max(now));
                shared.set_selection((b > a).then_some(a..b));
            }
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        if response.clicked() && !response.double_clicked() {
            if let Some(pos) = response.interact_pointer_pos().filter(|p| plot.contains(*p)) {
                let f = self.snap(frame_of(pos.x), frames_per_px);
                shared.set_selection(None);
                shared.play_pos.store(f, Ordering::Relaxed);
                self.anchor = f;
            }
        }
        if response.double_clicked() {
            if let Some(pos) = response.interact_pointer_pos().filter(|p| plot.contains(*p)) {
                let f = frame_of(pos.x);
                let p = shared.lock();
                let r = region_at(&p.markers, f, p.sample.len());
                drop(p);
                shared.set_selection(Some(r));
            }
        }
        if response.secondary_clicked() {
            self.context_pos = response.interact_pointer_pos().map(|p| frame_of(p.x));
        }
        response.context_menu(|ui| {
            let at = self.context_pos.unwrap_or(0);
            if ui.button("Add marker here").clicked() {
                shared.play_pos.store(at, Ordering::Relaxed);
                shared.set_selection(None);
                cmds.push(Cmd::AddMarker);
                ui.close();
            }
            if ui.button("Delete the nearest marker").clicked() {
                let mut p = shared.lock();
                if let Some(i) = (0..p.markers.len()).min_by_key(|&i| p.markers[i].pos.abs_diff(at)) {
                    p.markers.remove(i);
                    for (n, m) in p.markers.iter_mut().enumerate() {
                        m.name = format!("{}", n + 1);
                    }
                }
                drop(p);
                shared.touch();
                ui.close();
            }
            if ui.button("Select this region").clicked() {
                let p = shared.lock();
                let r = region_at(&p.markers, at, p.sample.len());
                drop(p);
                shared.set_selection(Some(r));
                ui.close();
            }
            if ui.button("Play from here").clicked() {
                shared.play_pos.store(at, Ordering::Relaxed);
                shared.set_selection(None);
                shared.playing.store(true, Ordering::Relaxed);
                ui.close();
            }
        });
    }

    fn draw_wave(&mut self, painter: &egui::Painter, rect: Rect, start: f64, vlen: f64, len: usize) {
        painter.rect_filled(rect, 0.0, Color32::from_rgb(10, 13, 18));
        let shared = self.shared.clone();
        let cols = rect.width().max(1.0) as usize;
        let key = (shared.version.load(Ordering::Relaxed), start.to_bits(), vlen.to_bits(), cols);
        if key != self.wave.key || self.wave.lanes.is_empty() {
            let p = shared.lock();
            self.wave.lanes = build_lanes(&p.sample, start, vlen, cols);
            self.wave.key = key;
        }
        let lanes = &self.wave.lanes;
        let n = lanes.len().max(1);
        let lane_h = rect.height() / n as f32;
        let names: &[&str] = if lanes.len() == 1 { &["M"] } else { &["L", "R"] };
        for ch in 0..n {
            let top = rect.top() + ch as f32 * lane_h;
            let mid = top + lane_h * 0.5;
            let half = lane_h * 0.5 - 3.0;
            // dB grid: lines both sides of the centre, labels in the gutter.
            let mut last_label = f32::MAX;
            for db in [0.0f32, -6.0, -12.0, -24.0] {
                let dy = db_amp(db) * half;
                for side in [-1.0f32, 1.0] {
                    let y = mid + side * dy;
                    painter.line_segment(
                        [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                        Stroke::new(1.0, if db == 0.0 { GRID.gamma_multiply(0.9) } else { GRID.gamma_multiply(0.45) }),
                    );
                }
                let y = mid - dy;
                if last_label - y >= 11.0 || last_label == f32::MAX {
                    painter.text(Pos2::new(rect.left() - 5.0, y), Align2::RIGHT_CENTER, format!("{db:.0}"), FontId::proportional(9.5), LABEL);
                    last_label = y;
                }
            }
            painter.line_segment([Pos2::new(rect.left(), mid), Pos2::new(rect.right(), mid)], Stroke::new(1.0, Color32::from_rgb(70, 84, 102)));
            painter.text(Pos2::new(rect.left() - 5.0, mid), Align2::RIGHT_CENTER, "-inf", FontId::proportional(9.0), LABEL.gamma_multiply(0.7));
            if n > 1 || len == 0 {
                painter.text(Pos2::new(rect.left() - 28.0, top + 10.0), Align2::CENTER_CENTER, names.get(ch).copied().unwrap_or("M"), FontId::proportional(12.0), TEXT);
            } else {
                painter.text(Pos2::new(rect.left() - 28.0, top + 10.0), Align2::CENTER_CENTER, names[0], FontId::proportional(12.0), TEXT);
            }
            if ch + 1 < n {
                painter.line_segment([Pos2::new(rect.left() - GUTTER, top + lane_h), Pos2::new(rect.right(), top + lane_h)], Stroke::new(1.0, GRID));
            }
            let Some(lane) = lanes.get(ch).filter(|_| len > 0) else {
                continue;
            };
            let per_col = vlen / cols as f64;
            if per_col < 1.0 {
                let points: Vec<Pos2> =
                    lane.iter().enumerate().map(|(x, &(v, _))| Pos2::new(rect.left() + x as f32, mid - v.clamp(-1.0, 1.0) * half)).collect();
                painter.add(Path::line(points, Stroke::new(1.5, WAVE)));
            } else {
                // A filled envelope, brightest at its tips and darker towards the centre line.
                let deep = lerp_colour(Color32::from_rgb(10, 13, 18), WAVE, 0.38);
                let mut mesh = egui::Mesh::default();
                for (x, &(lo, hi)) in lane.iter().enumerate() {
                    let x0 = rect.left() + x as f32;
                    let (y_hi, y_lo) = (mid - hi.clamp(-1.0, 1.0) * half, mid - lo.clamp(-1.0, 1.0) * half);
                    let y_lo = y_lo.max(y_hi + 1.0);
                    let tip = if hi > 1.0 || lo < -1.0 { HOT } else { WAVE };
                    let c_mid = mid.clamp(y_hi, y_lo);
                    let base = mesh.vertices.len() as u32;
                    for (y, c) in [(y_hi, tip), (c_mid, deep), (y_lo, tip)] {
                        mesh.colored_vertex(Pos2::new(x0, y), c);
                        mesh.colored_vertex(Pos2::new(x0 + 1.0, y), c);
                    }
                    for k in 0..2u32 {
                        let a = base + k * 2;
                        mesh.add_triangle(a, a + 1, a + 2);
                        mesh.add_triangle(a + 1, a + 2, a + 3);
                    }
                }
                painter.add(Path::mesh(mesh));
            }
        }
    }

    fn draw_spectrum(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, start: f64, vlen: f64, len: usize) {
        painter.rect_filled(rect, 0.0, Color32::from_rgb(8, 10, 16));
        if len == 0 || rect.width() < 8.0 || rect.height() < 8.0 {
            return;
        }
        let shared = self.shared.clone();
        let cols = (rect.width() / 2.0).max(1.0) as usize;
        let rows = (rect.height() / 2.0).clamp(16.0, 256.0) as usize;
        let key = (shared.version.load(Ordering::Relaxed), start.to_bits(), vlen.to_bits(), cols, rows, self.natural);
        let recording = shared.armed.load(Ordering::Relaxed);
        let stale = self.spec.built.is_none_or(|t| t.elapsed() > Duration::from_millis(250));
        if (key != self.spec.key || self.spec.texture.is_none()) && (!recording || stale || self.spec.texture.is_none()) {
            let grid = {
                let p = shared.lock();
                spectro::spectrogram(&p.sample, start as usize..(start + vlen) as usize, cols, rows, FFT_SIZE, self.natural)
            };
            let mut rgb = vec![0u8; cols * rows * 3];
            for col in 0..cols {
                for row in 0..rows {
                    let c = spectro::colour(grid[col * rows + row]);
                    let o = (row * cols + col) * 3;
                    rgb[o..o + 3].copy_from_slice(&c);
                }
            }
            let image = egui::ColorImage::from_rgb([cols, rows], &rgb);
            match self.spec.texture.as_mut() {
                Some(t) => t.set(image, TextureOptions::LINEAR),
                None => self.spec.texture = Some(ui.ctx().load_texture("spectrogram", image, TextureOptions::LINEAR)),
            }
            self.spec.key = key;
            self.spec.built = Some(Instant::now());
        }
        if let Some(t) = &self.spec.texture {
            painter.image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        // The frequency axis sits in the gutter, with faint guide lines across the picture.
        let rate = shared.lock().sample.rate as f32;
        let (lo_hz, hi_hz) = (30.0f32, (rate * 0.5).max(60.0));
        for (t, label) in freq_ticks(self.natural, lo_hz, hi_hz) {
            let y = rect.bottom() - t * rect.height();
            painter.line_segment([Pos2::new(rect.left() - 4.0, y), Pos2::new(rect.left(), y)], Stroke::new(1.0, LABEL));
            painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, Color32::from_white_alpha(14)));
            painter.text(Pos2::new(rect.left() - 7.0, y), Align2::RIGHT_CENTER, label, FontId::proportional(9.5), LABEL);
        }
        // The colour legend.
        let h = (rect.height() - 24.0).clamp(0.0, 110.0);
        if h > 30.0 {
            let bar = Rect::from_min_size(Pos2::new(rect.right() - 16.0, rect.top() + 12.0), Vec2::new(8.0, h));
            let mut mesh = egui::Mesh::default();
            let steps = 16;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let y = bar.bottom() - t * bar.height();
                let c = spectro::colour(t);
                let c = Color32::from_rgb(c[0], c[1], c[2]);
                mesh.colored_vertex(Pos2::new(bar.left(), y), c);
                mesh.colored_vertex(Pos2::new(bar.right(), y), c);
            }
            for i in 0..steps as u32 {
                let a = i * 2;
                mesh.add_triangle(a, a + 1, a + 2);
                mesh.add_triangle(a + 1, a + 2, a + 3);
            }
            painter.add(Path::mesh(mesh));
            painter.rect_stroke(bar, 2.0, Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Outside);
            painter.text(Pos2::new(bar.left() - 4.0, bar.top()), Align2::RIGHT_TOP, "loud", FontId::proportional(9.0), Color32::from_gray(200));
            painter.text(Pos2::new(bar.left() - 4.0, bar.bottom()), Align2::RIGHT_BOTTOM, "quiet", FontId::proportional(9.0), Color32::from_gray(200));
        }
    }

    fn draw_ruler(&self, painter: &egui::Painter, bar: Rect, plot: Rect, start: f64, vlen: f64, rate: u32) {
        painter.rect_filled(bar, 8.0, Color32::from_rgb(22, 28, 36));
        painter.rect_filled(Rect::from_min_max(Pos2::new(bar.left(), bar.bottom() - 8.0), bar.max), 0.0, Color32::from_rgb(22, 28, 36));
        let secs_per_px = vlen / rate.max(1) as f64 / plot.width().max(1.0) as f64;
        let steps = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 300.0];
        let step = steps.iter().copied().find(|s| s / secs_per_px >= 90.0).unwrap_or(600.0);
        let x_at = |t: f64| plot.left() + ((t * rate as f64 - start) / vlen) as f32 * plot.width();
        let end = (start + vlen) / rate as f64;
        let mut t = (start / rate as f64 / step).floor() * step;
        while t <= end {
            let x = x_at(t);
            if x >= plot.left() - 0.5 {
                painter.line_segment([Pos2::new(x, bar.bottom() - 7.0), Pos2::new(x, bar.bottom())], Stroke::new(1.0, LABEL));
                painter.text(Pos2::new(x + 4.0, bar.center().y - 2.0), Align2::LEFT_CENTER, fmt_time((t * rate as f64) as usize, rate), FontId::monospace(10.0), LABEL);
            }
            for k in 1..5 {
                let xm = x_at(t + step * k as f64 / 5.0);
                if xm >= plot.left() && xm <= plot.right() {
                    painter.line_segment([Pos2::new(xm, bar.bottom() - 3.0), Pos2::new(xm, bar.bottom())], Stroke::new(1.0, GRID));
                }
            }
            t += step;
        }
    }

    /// The whole sample as a strip, with the visible window on it; click or drag to scroll.
    fn overview(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let shared = self.shared.clone();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 7.0, GRAPH);
        let len = shared.lock().sample.len();
        let inner = rect.shrink2(Vec2::new(GUTTER - 4.0, 3.0));
        let cols = inner.width().max(1.0) as usize;
        let key = (shared.version.load(Ordering::Relaxed), 0, len as u64, cols);
        if key != self.overview.key || self.overview.lanes.is_empty() {
            let p = shared.lock();
            self.overview.lanes = build_lanes(&p.sample, 0.0, len.max(1) as f64, cols);
            self.overview.key = key;
        }
        painter.text(Pos2::new(rect.left() + 8.0, rect.center().y), Align2::LEFT_CENTER, "MAP", FontId::proportional(9.0), LABEL);
        let mid = inner.center().y;
        let half = inner.height() * 0.5;
        painter.line_segment([Pos2::new(inner.left(), mid), Pos2::new(inner.right(), mid)], Stroke::new(1.0, GRID));
        if len > 0 {
            let lanes = &self.overview.lanes;
            for x in 0..cols {
                let (lo, hi) = lanes.iter().filter_map(|l| l.get(x)).fold((0.0f32, 0.0f32), |a, &(l, h)| (a.0.min(l), a.1.max(h)));
                let px = inner.left() + x as f32 + 0.5;
                painter.line_segment(
                    [Pos2::new(px, mid - hi.clamp(0.0, 1.0) * half), Pos2::new(px, (mid - lo.clamp(-1.0, 0.0) * half).max(mid + 1.0))],
                    Stroke::new(1.0, WAVE.gamma_multiply(0.55)),
                );
            }
            let x_frac = |f: f32| inner.left() + f * inner.width();
            if let Some(sel) = shared.selection() {
                let (a, b) = window_fractions(sel.start as f64, sel.len() as f64, len);
                painter.rect_filled(Rect::from_min_max(Pos2::new(x_frac(a), inner.top()), Pos2::new(x_frac(b), inner.bottom())), 0.0, ACCENT.gamma_multiply(0.25));
            }
            let head = (shared.play_pos.load(Ordering::Relaxed) as f32 / len as f32).clamp(0.0, 1.0);
            painter.line_segment([Pos2::new(x_frac(head), inner.top()), Pos2::new(x_frac(head), inner.bottom())], Stroke::new(1.0, Color32::from_gray(190)));
            let (start, vlen) = self.view_of(len);
            let (a, b) = window_fractions(start, vlen, len);
            let win = Rect::from_min_max(Pos2::new(x_frac(a), inner.top() - 2.0), Pos2::new(x_frac(b).max(x_frac(a) + 3.0), inner.bottom() + 2.0));
            let dim = Color32::from_rgba_unmultiplied(0, 0, 0, 120);
            painter.rect_filled(Rect::from_min_max(Pos2::new(inner.left(), inner.top()), Pos2::new(win.left(), inner.bottom())), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(Pos2::new(win.right(), inner.top()), Pos2::new(inner.right(), inner.bottom())), 0.0, dim);
            painter.rect_stroke(win, 3.0, Stroke::new(1.5, Color32::from_rgb(200, 215, 235)), egui::StrokeKind::Inside);

            let r = ui.interact(inner, ui.scope_id().with("overview"), Sense::click_and_drag());
            if let Some(pos) = r.interact_pointer_pos().filter(|_| (r.dragged() || r.clicked()) && vlen < len as f64) {
                let centre = ((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0) as f64 * len as f64;
                self.view = Some((view_start_for_centre(centre, vlen, len), vlen));
            }
            r.on_hover_text("The whole sample: click or drag to move the visible window");
        }
    }

    fn meter_view(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(gui) = self.gui.as_ref() else {
            return;
        };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, GRAPH);
        let params = &*self.params;
        let setter = gui.param_setter();
        let plot = Rect::from_min_max(rect.min + Vec2::new(8.0, 24.0), rect.max - Vec2::new(8.0, 22.0));
        let y_of = |db: f32| plot.bottom() - ((db.clamp(METER_MIN, METER_MAX) - METER_MIN) / (METER_MAX - METER_MIN)) * plot.height();
        painter.text(Pos2::new(rect.center().x, rect.top() + 7.0), Align2::CENTER_TOP, "INPUT", FontId::proportional(10.0), LABEL);
        for (i, peak) in self.meters[0].iter().enumerate() {
            let x = plot.left() + 4.0 + i as f32 * 16.0;
            let bar = Rect::from_min_max(Pos2::new(x, plot.top()), Pos2::new(x + 12.0, plot.bottom()));
            painter.rect_filled(bar, 3.0, Color32::from_rgb(22, 28, 36));
            // Green, then amber above -12 dB, then red above -3 dB.
            for (lo, hi, colour) in [(METER_MIN, -12.0f32, LEVEL), (-12.0, -3.0, Color32::from_rgb(225, 190, 70)), (-3.0, METER_MAX, HOT)] {
                if *peak > lo {
                    let seg = Rect::from_min_max(Pos2::new(x, y_of(peak.min(hi))), Pos2::new(x + 12.0, y_of(lo)));
                    painter.rect_filled(seg, 0.0, colour);
                }
            }
            painter.text(Pos2::new(x + 6.0, rect.bottom() - 6.0), Align2::CENTER_BOTTOM, if i == 0 { "L" } else { "R" }, FontId::proportional(10.0), LABEL);
        }
        for db in [0.0, -12.0, -24.0, -48.0] {
            let y = y_of(db);
            painter.line_segment([Pos2::new(plot.left() + 38.0, y), Pos2::new(plot.right(), y)], Stroke::new(1.0, GRID));
            painter.text(Pos2::new(plot.right(), y - 1.0), Align2::RIGHT_BOTTOM, format!("{db:.0}"), FontId::proportional(9.0), LABEL);
        }
        // The On input threshold: drag its line.
        let threshold = params.threshold.value();
        let ty = y_of(threshold);
        let on_input = params.start.value() == StartParam::OnInput;
        let colour = if on_input { ACCENT } else { Color32::from_gray(95) };
        painter.line_segment([Pos2::new(plot.left(), ty), Pos2::new(plot.right(), ty)], Stroke::new(1.5, colour));
        painter.add(Path::convex_polygon(
            vec![Pos2::new(plot.left() - 7.0, ty - 4.0), Pos2::new(plot.left() - 7.0, ty + 4.0), Pos2::new(plot.left() - 1.0, ty)],
            colour,
            Stroke::NONE,
        ));
        painter.text(Pos2::new(plot.left() + 1.0, ty - 2.0), Align2::LEFT_BOTTOM, format!("{threshold:.0} dB"), FontId::proportional(9.0), colour);
        let grab = Rect::from_min_max(Pos2::new(plot.left(), ty - 6.0), Pos2::new(plot.right(), ty + 6.0));
        let r = ui.interact(plot.union(grab), ui.scope_id().with("threshold"), Sense::click_and_drag());
        r.clone().on_hover_text("Drag to set the level On input waits for");
        if let Some(pos) = r.interact_pointer_pos().filter(|_| r.dragged() || r.clicked()) {
            let db = METER_MIN + (plot.bottom() - pos.y) / plot.height() * (METER_MAX - METER_MIN);
            let db = db.clamp(-80.0, 0.0);
            set(&setter, &params.threshold, (db * 10.0).round() / 10.0);
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        let shared = &*self.shared;
        let (len, rate, peak, channels) = {
            let p = shared.lock();
            (p.sample.len(), p.sample.rate, p.sample.peak(shared.selection().unwrap_or(0..p.sample.len())), p.sample.channels.len())
        };
        let sel = shared.selection().map_or("none".to_owned(), |r| format!("{} - {} ({})", fmt_time(r.start, rate), fmt_time(r.end, rate), fmt_time(r.len(), rate)));
        let fields = [
            ("SEL", sel),
            ("LENGTH", fmt_time(len, rate)),
            ("FORMAT", format!("{} Hz {}", rate, if channels == 1 { "mono" } else { "stereo" })),
            ("PEAK", format!("{:.1} dB", gain_to_db(peak))),
        ];
        let mut x = rect.left() + 4.0;
        for (label, value) in fields {
            let l = painter.layout_no_wrap(label.to_owned(), FontId::proportional(9.0), LABEL);
            let v = painter.layout_no_wrap(value, FontId::monospace(11.0), TEXT);
            let (lw, vw) = (l.size().x, v.size().x);
            painter.galley(Pos2::new(x, rect.center().y - l.size().y * 0.5), l, LABEL);
            painter.galley(Pos2::new(x + lw + 5.0, rect.center().y - v.size().y * 0.5), v, TEXT);
            x += lw + vw + 22.0;
        }
        painter.text(rect.right_center() - Vec2::new(4.0, 0.0), Align2::RIGHT_CENTER, &self.status, FontId::proportional(12.0), ACCENT);
    }
}

fn start_name(s: StartParam) -> &'static str {
    match s {
        StartParam::Now => "Now",
        StartParam::OnInput => "On input",
        StartParam::OnPlay => "On play",
    }
}

fn p_fill(looping: bool) -> Color32 {
    if looping {
        // Matches the active button fill closely enough to read as a gap in the outline.
        lerp_colour(PANEL, ACCENT, 0.2)
    } else {
        PANEL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markers(positions: &[usize]) -> Vec<Marker> {
        let mut m = Vec::new();
        for &p in positions {
            add_marker(&mut m, p);
        }
        m
    }

    #[test]
    fn markers_stay_sorted_unique_and_numbered() {
        let m = markers(&[300, 100, 200, 100]);
        assert_eq!(m.iter().map(|m| m.pos).collect::<Vec<_>>(), [100, 200, 300]);
        assert_eq!(m.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
    }

    #[test]
    fn regions_run_between_markers() {
        let m = markers(&[100, 200]);
        assert_eq!(region_by_index(&m, 0, 500), 0..100);
        assert_eq!(region_by_index(&m, 1, 500), 100..200);
        assert_eq!(region_by_index(&m, 2, 500), 200..500);
        assert_eq!(region_at(&m, 150, 500), 100..200);
        assert_eq!(region_at(&m, 200, 500), 200..500);
        assert_eq!(region_at(&[], 10, 500), 0..500);
    }

    #[test]
    fn deleting_a_range_moves_the_markers_after_it() {
        let mut m = markers(&[50, 120, 300]);
        remove_range_from_markers(&mut m, &(100..200));
        assert_eq!(m.iter().map(|m| m.pos).collect::<Vec<_>>(), [50, 200]);
    }

    #[test]
    fn times_read_minutes_and_seconds() {
        assert_eq!(fmt_time(48_000 * 75 + 24_000, 48_000), "1:15.500");
        assert_eq!(fmt_time(0, 48_000), "0:00.000");
    }

    #[test]
    fn lanes_hold_the_extremes_of_each_column() {
        let mut c = vec![0.0f32; 1000];
        c[250] = 0.9;
        c[750] = -0.8;
        let s = Sample { rate: 48_000, channels: vec![c] };
        let lanes = build_lanes(&s, 0.0, 1000.0, 4);
        assert_eq!(lanes[0][1].1, 0.9);
        assert_eq!(lanes[0][3].0, -0.8);
    }

    #[test]
    fn zoomed_right_in_a_column_is_a_single_interpolated_point() {
        let s = Sample { rate: 48_000, channels: vec![vec![0.0, 1.0, 0.0, 1.0]] };
        let lanes = build_lanes(&s, 0.0, 2.0, 8);
        assert_eq!(lanes[0].len(), 8);
        assert!((lanes[0][2].0 - 0.5).abs() < 1e-6 && lanes[0][2].0 == lanes[0][2].1);
    }

    #[test]
    fn overview_window_fractions_and_centring() {
        assert_eq!(window_fractions(250.0, 500.0, 1000), (0.25, 0.75));
        assert_eq!(window_fractions(0.0, 5000.0, 1000), (0.0, 1.0));
        assert_eq!(view_start_for_centre(500.0, 200.0, 1000), 400.0);
        assert_eq!(view_start_for_centre(10.0, 200.0, 1000), 0.0);
        assert_eq!(view_start_for_centre(990.0, 200.0, 1000), 800.0);
    }

    #[test]
    fn db_grid_amplitudes() {
        assert!((db_amp(0.0) - 1.0).abs() < 1e-6);
        assert!((db_amp(-6.0) - 0.501).abs() < 1e-3);
        assert!((db_amp(-20.0) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn frequency_ticks_rise_and_stay_inside_the_axis() {
        for natural in [true, false] {
            let ticks = freq_ticks(natural, 30.0, 24_000.0);
            assert!(ticks.len() >= 6);
            assert!(ticks.windows(2).all(|w| w[0].0 < w[1].0));
            assert!(ticks.iter().all(|t| t.0 > 0.0 && t.0 < 1.0));
        }
        assert_eq!(fmt_hz(1000.0), "1 kHz");
        assert_eq!(fmt_hz(500.0), "500 Hz");
        assert!(freq_ticks(true, 30.0, 11_025.0).iter().all(|t| t.1 != "20 kHz"));
    }
}
