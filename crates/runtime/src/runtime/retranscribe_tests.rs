use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::{AudioConfig, AudioStager, STAGING_PREFIX, STAGING_SUFFIX, decode_audio};
use dictation_api::{Clock, HistoryStore, HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, AudioFormat, CancelToken, HistoryEntry, HistoryId,
    HistoryQuery, HistoryStats, HotkeyBinding, HotkeyTriggerMode, InsertMethod, KeyCode, Language,
    Languages, ModelDescriptor, ModelId, ModelKind, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector, TempDir,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-retranscribe-test";

struct FixedClock(AtomicU64);

impl FixedClock {
    fn new(ms: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(ms)))
    }
}

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(10, Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct MemoryHistory(Mutex<Vec<HistoryEntry>>);

impl MemoryHistory {
    fn all(&self) -> Vec<HistoryEntry> {
        self.0.lock().unwrap().clone()
    }
}

impl HistoryStore for MemoryHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|existing| existing.id != entry.id);
        entries.push(entry);
        Ok(())
    }

    fn get(&self, id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(self.0.lock().unwrap().iter().find(|e| &e.id == id).cloned())
    }

    fn update_final_text(
        &self,
        id: &HistoryId,
        final_text: &str,
    ) -> AppResult<Option<HistoryEntry>> {
        let mut entries = self.0.lock().unwrap();
        let Some(entry) = entries.iter_mut().find(|e| &e.id == id) else {
            return Ok(None);
        };
        entry.transcript.final_text = Some(final_text.to_owned());
        entry.character_count = final_text.chars().count();
        Ok(Some(entry.clone()))
    }

    fn search(&self, _query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        Ok(self.all())
    }

    fn delete(&self, id: &HistoryId) -> AppResult<bool> {
        let mut entries = self.0.lock().unwrap();
        let before = entries.len();
        entries.retain(|e| &e.id != id);
        Ok(entries.len() < before)
    }

    fn clear(&self) -> AppResult<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }

    fn prune_expired_audio(&self, _cutoff: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn prune_expired_entries(&self, _cutoff: u64) -> AppResult<usize> {
        Ok(0)
    }
}

struct ToggleModel {
    fail: Arc<AtomicBool>,
    reply: String,
}

impl SpeechModel for ToggleModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppError::asr("transient engine failure"));
        }
        Ok(self.reply.clone())
    }
}

struct ToggleBackend {
    fail: Arc<AtomicBool>,
    reply: String,
}

impl BackendSpec for ToggleBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for ToggleBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        Ok(Box::new(ToggleModel {
            fail: Arc::clone(&self.fail),
            reply: self.reply.clone(),
        }))
    }
}

fn catalog() -> ModelCatalog {
    let descriptor = ModelDescriptor {
        id: ModelId::new(ASR_MODEL_ID),
        name: "Retranscribe Test ASR".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    ModelCatalog::new(vec![descriptor]).unwrap()
}

fn test_setup() -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.history_enabled = true;
    settings.audio_retention_days = Some(7);
    settings.audio_format = Some(AudioFormat::WavPcm16);
    settings.hotkeys = vec![HotkeyBinding::combination(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        Vec::new(),
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    )];
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

fn wait_for<T>(rx: &Receiver<RuntimeEvent>, mut pick: impl FnMut(&RuntimeEvent) -> Option<T>) -> T {
    let deadline = Duration::from_secs(3);
    loop {
        let ev = rx.recv_timeout(deadline).expect("runtime event");
        if let Some(found) = pick(&ev) {
            return found;
        }
    }
}

fn tap(hotkeys: &DrivenHotkeys, at_ms: u64) {
    hotkeys.press(ShortcutState::Pressed, at_ms);
    hotkeys.press(ShortcutState::Released, at_ms + 1);
}

#[test]
fn failed_asr_preserves_audio_in_history_and_retranscribe_recovers_text() {
    let dir = TempDir::new("retranscribe-flow");
    let recordings_dir = dir.0.join("recordings");
    let history = Arc::new(MemoryHistory::default());
    let fail_asr = Arc::new(AtomicBool::new(true));
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let (tx, rx) = channel();
    let cat = catalog();
    let models = Arc::new(
        LocalModelStore::new(
            cat.clone(),
            dir.0.join("models"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let backend: Arc<dyn ModelBackend> = Arc::new(ToggleBackend {
        fail: Arc::clone(&fail_asr),
        reply: "Recovered speech.".to_owned(),
    });

    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: injector as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets: None,
        catalog: cat,
        workers: BTreeMap::new(),
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition: RecognitionTuning::bundled().unwrap(),
        config: RuntimeConfig::bundled().unwrap(),
        history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
        recordings_dir: Some(recordings_dir.clone()),
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            specs: None,
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: None,
            cloud_engine_factory: None,
            clock: Some(FixedClock::new(1_700_000_000_000)),
        },
        Arc::new(move |ev| {
            let _ = tx.send(ev.clone());
        }),
    );

    let staged_path = recordings_dir.join(format!("{STAGING_PREFIX}crash{STAGING_SUFFIX}"));
    let mut stager = AudioStager::create(staged_path.clone(), 16_000, 1).unwrap();
    stager.append(&vec![0.15_f32; 3200]).unwrap();
    stager.close().unwrap();

    runtime.configure(test_setup());
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    assert!(!staged_path.exists());
    let after_startup = history.all();
    assert_eq!(after_startup.len(), 1);
    assert!(!after_startup[0].inserted);
    assert_eq!(
        after_startup[0].primary_failure_kind.as_deref(),
        Some("interrupted")
    );
    assert!(
        after_startup[0]
            .audio_path
            .as_deref()
            .is_some_and(|p| Path::new(p).is_file())
    );

    tap(&hotkeys, 1);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::Listening(_)).then_some(())
    });
    tap(&hotkeys, 10);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Failed { .. })).then_some(())
    });

    let entries = history.all();
    assert_eq!(entries.len(), 2);
    let failed_entry = &entries[1];
    assert!(!failed_entry.inserted);
    assert_eq!(failed_entry.transcript.effective_text(), "");
    assert_eq!(
        failed_entry.primary_failure_kind.as_deref(),
        Some("asr_engine")
    );
    let saved_audio = failed_entry
        .audio_path
        .as_deref()
        .expect("failed dictation must preserve audio");
    assert!(Path::new(saved_audio).is_file());
    assert!(
        fs::read_dir(&recordings_dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().ends_with(STAGING_SUFFIX))
    );

    fail_asr.store(false, Ordering::SeqCst);
    let mut offline_setup = test_setup();
    offline_setup.settings.recording_source = None;
    offline_setup.settings.insert_method = None;
    offline_setup.settings.output_timing = None;
    runtime.configure(offline_setup);
    let bytes = fs::read(saved_audio).unwrap();
    let decoded = decode_audio(&bytes, Some("wav")).unwrap();
    let result = runtime.retranscribe_audio(decoded, None).unwrap();
    assert_eq!(result.raw_text, "Recovered speech.");
    assert_eq!(result.final_text, "Recovered speech.");
    assert!(result.timings.total_ms.is_some());

    let mut silent_transcript = dictation_types::Transcript::new(
        dictation_types::TranscriptId::new("silent-1"),
        String::new(),
        Languages::parse("en").unwrap(),
    );
    silent_transcript.audio_duration_ms = 500;
    let silent_audio = dictation_types::AudioChunk::new(vec![0.0_f32; 8000], 16_000, 1);
    let saved_silent = super::history::keep(
        &*history,
        &*FixedClock::new(1_700_000_050_000),
        &silent_transcript,
        None,
        true,
        None,
        Some(&silent_audio),
        Some(&recordings_dir),
        super::history::RecordingPolicy {
            history_enabled: true,
            retention_days: Some(7),
            audio_format: Some(AudioFormat::WavPcm16),
        },
        &AudioConfig::bundled().unwrap().encoding,
    )
    .unwrap();
    assert!(saved_silent.is_none());
}
