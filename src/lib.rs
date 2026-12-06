use nice_plug::prelude::*;
use nice_plug_egui::EguiEditorState;
use std::sync::Arc;

mod editor;
pub mod engine;
pub mod files;
pub mod sample;
pub mod spectro;

use engine::{Config, Engine, Shared, StartMode};
use files::Store;

#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartParam {
    #[id = "now"]
    #[name = "Now"]
    Now,
    #[id = "input"]
    #[name = "On input"]
    OnInput,
    #[id = "play"]
    #[name = "On play"]
    OnPlay,
}

impl StartParam {
    pub fn mode(self) -> StartMode {
        match self {
            Self::Now => StartMode::Now,
            Self::OnInput => StartMode::OnInput,
            Self::OnPlay => StartMode::OnPlay,
        }
    }
}

#[derive(Params)]
pub struct WaveEditorParams {
    /// The audio and markers, saved with the session (ADR 0006). Not a parameter.
    #[persist = "sample"]
    pub store: Store,
    /// Whether the input is heard while it is recorded.
    #[id = "monitor"]
    pub monitor: BoolParam,
    /// Where a recording starts: at once, when the input crosses the threshold, or when the
    /// host plays.
    #[id = "start"]
    pub start: EnumParam<StartParam>,
    /// The level On input waits for.
    #[id = "threshold"]
    pub threshold: FloatParam,
    /// Whether playback loops the selection, or the whole sample without one.
    #[id = "loop"]
    pub looping: BoolParam,
    /// Whether the host's transport plays and stops the sample.
    #[id = "follow"]
    pub follow: BoolParam,
    /// Whether a new recording is added to the end instead of replacing the sample.
    #[id = "append"]
    pub append: BoolParam,
    #[id = "output"]
    pub output: FloatParam,
}

impl Default for WaveEditorParams {
    fn default() -> Self {
        Self {
            store: Store::default(),
            monitor: BoolParam::new("Monitor", true),
            start: EnumParam::new("Start recording", StartParam::Now),
            threshold: FloatParam::new("Threshold", -40.0, FloatRange::Linear { min: -80.0, max: 0.0 })
                .with_step_size(0.1)
                .with_unit(" dB"),
            looping: BoolParam::new("Loop", false),
            follow: BoolParam::new("Follow host", false),
            append: BoolParam::new("Append", false),
            output: FloatParam::new("Output", 0.0, FloatRange::Linear { min: -24.0, max: 12.0 })
                .with_smoother(SmoothingStyle::Linear(30.0))
                .with_step_size(0.1)
                .with_unit(" dB"),
        }
    }
}

impl WaveEditorParams {
    pub fn shared(&self) -> Arc<Shared> {
        self.store.0.clone()
    }

    pub fn config(&self, host_playing: bool) -> Config {
        Config {
            monitor: self.monitor.value(),
            start: self.start.value().mode(),
            threshold: util::db_to_gain(self.threshold.value()),
            looping: self.looping.value(),
            follow_host: self.follow.value(),
            output_gain: util::db_to_gain(self.output.value()),
            host_playing,
        }
    }
}

pub struct OpenWaveEditor {
    params: Arc<WaveEditorParams>,
    editor_state: Arc<EguiEditorState>,
    shared: Arc<Shared>,
    /// Created in `activate()`, once the sample rate is known.
    engine: Option<Engine>,
}

impl Default for OpenWaveEditor {
    fn default() -> Self {
        let params = Arc::new(WaveEditorParams::default());
        let shared = params.shared();
        Self { params, editor_state: editor::default_state(), shared, engine: None }
    }
}

const fn layout(channels: u32) -> AudioIOLayout {
    AudioIOLayout {
        main_input_channels: NonZeroU32::new(channels),
        main_output_channels: NonZeroU32::new(channels),
        names: PortNames { layout: None, main_input: Some("Input"), main_output: Some("Output"), aux_inputs: &[], aux_outputs: &[] },
        ..AudioIOLayout::const_default()
    }
}

impl Plugin for OpenWaveEditor {
    const NAME: &'static str = "Open Wave Editor";
    const VENDOR: &'static str = "hamelatoire";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[layout(2), layout(1)];

    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type Editor = editor::Editor;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        editor::create(self.editor_state.clone(), self.params.clone(), self.shared.clone())
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        context.set_latency_samples(0);
        self.engine = Some(Engine::new(buffer_config.sample_rate));
        self.shared.sample_rate.store(buffer_config.sample_rate, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn reset(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Some(engine) = self.engine.as_mut() else {
            return ProcessStatus::Normal;
        };
        let cfg = self.params.config(context.transport().playing);
        engine.process(&self.shared, &cfg, buffer.as_slice());
        ProcessStatus::Normal
    }
}

impl ClapPlugin for OpenWaveEditor {
    const CLAP_ID: &'static str = "com.hamelatoire.wave-editor";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("A wave editor and recorder: record, edit, slice and play back audio inside the plugin");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Utility, ClapFeature::Mono, ClapFeature::Stereo];
}

impl Vst3Plugin for OpenWaveEditor {
    const VST3_CLASS_ID: [u8; 16] = *b"HamelatoireWved_";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nice_export_clap!(OpenWaveEditor);
nice_export_vst3!(OpenWaveEditor);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let p = WaveEditorParams::default();
        let c = p.config(false);
        assert!(c.monitor && !c.looping && !c.follow_host);
        assert_eq!(c.start, StartMode::Now);
        assert_eq!(c.output_gain, 1.0);
        assert!((c.threshold - 0.01).abs() < 1e-4);
    }

    #[test]
    fn the_audio_is_saved_with_the_session() {
        let p = WaveEditorParams::default();
        p.store.0.lock().sample = sample::Sample { rate: 48_000, channels: vec![vec![0.5; 100]; 2] };
        let saved = p.serialize_fields();
        let loaded = WaveEditorParams::default();
        assert!(loaded.store.0.lock().sample.is_empty());
        loaded.deserialize_fields(&saved);
        assert_eq!(loaded.store.0.lock().sample.len(), 100);
        assert_eq!(loaded.store.0.lock().sample.channels[1][99], 0.5);
    }
}
