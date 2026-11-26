use crate::{
    AudioFormat, DeviceId, HotkeyBinding, InsertMethod, Language, Languages, ModeId, ModelId,
    PasteRestoreWaits, PasteShortcut, ProviderId,
};

/// High-level speech recognition engine tier. Cloud providers and individual models live beneath
/// their respective engine rather than alongside engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AsrEngineKind {
    System,
    Local,
    Cloud,
}

named_values!(AsrEngineKind, "ASR engine", {
    System => "system",
    Local => "local",
    Cloud => "cloud",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecordingSource {
    Microphone,
    SystemAudio,
}

named_values!(RecordingSource, "recording source", {
    Microphone => "microphone",
    SystemAudio => "system-audio",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputTiming {
    Live,
    WhileSpeaking,
    AtTheEnd,
}

named_values!(OutputTiming, "output timing", {
    Live => "live",
    WhileSpeaking => "while-speaking",
    AtTheEnd => "at-the-end",
});

/// How recognised Chinese is written. The two traditional ones take a region's standard forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChineseScript {
    Simplified,
    TraditionalTaiwan,
    TraditionalHongKong,
}

named_values!(ChineseScript, "Chinese script", {
    Simplified => "simplified",
    TraditionalTaiwan => "traditional-taiwan",
    TraditionalHongKong => "traditional-hong-kong",
});

/// Only what the dictation flow needs. Nothing is pre-decided: every choice starts `None`,
/// off or empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSettings {
    /// In order of preference.
    pub languages: Languages,
    pub active_mode_id: Option<ModeId>,
    pub asr_provider_id: Option<ProviderId>,
    pub asr_model_id: Option<ModelId>,
    /// Backup ASR models tried in order after `asr_model_id` on retryable failures.
    pub asr_fallback_model_ids: Vec<ModelId>,
    pub llm_provider_id: Option<ProviderId>,
    pub llm_model_id: Option<ModelId>,
    /// `None` means not chosen yet.
    pub recording_source: Option<RecordingSource>,
    pub preferred_device_id: Option<DeviceId>,
    /// The microphone to use while a laptop lid is closed.
    pub clamshell_device_id: Option<DeviceId>,
    pub mute_other_audio_while_recording: bool,
    pub sound_cue_enabled: bool,
    /// `None` plays cues on the system default output device.
    pub output_device_id: Option<DeviceId>,
    /// Sound cue volume percentage in `0..=100`; `None` means not chosen yet.
    pub sound_cue_volume: Option<u8>,
    /// `None` means not chosen yet.
    pub insert_method: Option<InsertMethod>,
    /// `None` means not chosen yet.
    pub paste_shortcut: Option<PasteShortcut>,
    pub paste_restore_waits: PasteRestoreWaits,
    /// `None` means not chosen yet.
    pub output_timing: Option<OutputTiming>,
    /// `None` leaves Chinese as the model wrote it.
    pub chinese_script: Option<ChineseScript>,
    pub hotkeys: Vec<HotkeyBinding>,
    /// `None` never unloads; `Some(0)` unloads right after each dictation ends.
    pub model_idle_unload_secs: Option<u64>,
    /// Whether completed dictations and recordings are kept in local history.
    pub history_enabled: bool,
    /// `None` keeps history text until the user deletes it; `Some(days)` drops older entries.
    pub history_retention_days: Option<u32>,
    /// `None` keeps them until the user deletes them; `Some(0)` disables saving recordings.
    pub audio_retention_days: Option<u32>,
    /// `None` means no recording file format has been chosen yet.
    pub audio_format: Option<AudioFormat>,
    /// `None` uses the recording package's limit. Not tied to any model: longer audio is cut
    /// into pieces.
    pub max_recording_secs: Option<u32>,
    pub ui_language: Option<Language>,
}

impl UserSettings {
    pub fn new(languages: Languages) -> Self {
        Self {
            languages,
            active_mode_id: None,
            asr_provider_id: None,
            asr_model_id: None,
            asr_fallback_model_ids: Vec::new(),
            llm_provider_id: None,
            llm_model_id: None,
            recording_source: None,
            preferred_device_id: None,
            clamshell_device_id: None,
            mute_other_audio_while_recording: false,
            sound_cue_enabled: false,
            output_device_id: None,
            sound_cue_volume: None,
            insert_method: None,
            paste_shortcut: None,
            paste_restore_waits: PasteRestoreWaits::default(),
            output_timing: None,
            chinese_script: None,
            hotkeys: Vec::new(),
            model_idle_unload_secs: None,
            history_enabled: false,
            history_retention_days: None,
            audio_retention_days: None,
            audio_format: None,
            max_recording_secs: None,
            ui_language: None,
        }
    }

    /// Selected ASR models in preference order: primary followed by any fallbacks, deduplicated
    /// while preserving user order.
    pub fn asr_model_order(&self) -> Vec<ModelId> {
        let mut order = Vec::new();
        if let Some(primary) = &self.asr_model_id {
            order.push(primary.clone());
        }
        for fallback in &self.asr_fallback_model_ids {
            if !order.contains(fallback) {
                order.push(fallback.clone());
            }
        }
        order
    }
}
