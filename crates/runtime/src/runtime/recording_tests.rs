use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AudioCaptureSession, AudioSource, Clock, HistoryStore, HotkeySource, ModelStore, TextInjector,
};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioDevice, AudioFormat, HistoryEntry, HistoryId,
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
    RecordingInjector, StubBackend, TempDir,
};
use super::{
    DictationRuntime, DictationSetup, MS_PER_SECOND, RuntimeEvent, SECONDS_PER_DAY, TestOverrides,
};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-recording-test";

struct SteppingClock(AtomicU64);

impl SteppingClock {
    fn new(start_ms: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(start_ms)))
    }

    fn advance_ms(&self, delta_ms: u64) {
        self.0.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl Clock for SteppingClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// In-memory history store that deletes recording files on disk just like `storage::HistoryFile`,
/// without coupling `runtime` to `storage`.
#[derive(Default)]
struct MemoryHistory {
    entries: Mutex<Vec<HistoryEntry>>,
    prune_entry_calls: AtomicUsize,
}

impl MemoryHistory {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn all(&self) -> Vec<HistoryEntry> {
        self.entries.lock().unwrap().clone()
    }

    fn prune_entry_call_count(&self) -> usize {
        self.prune_entry_calls.load(Ordering::SeqCst)
    }
}

impl HistoryStore for MemoryHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|existing| existing.id != entry.id);
        entries.push(entry);
        Ok(())
    }

    fn get(&self, id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| &entry.id == id)
            .cloned())
    }

    fn update_final_text(
        &self,
        id: &HistoryId,
        final_text: &str,
    ) -> AppResult<Option<HistoryEntry>> {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.iter_mut().find(|entry| &entry.id == id) else {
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
        let mut entries = self.entries.lock().unwrap();
        let Some(pos) = entries.iter().position(|entry| &entry.id == id) else {
            return Ok(false);
        };
        let removed = entries.remove(pos);
        if let Some(path) = removed.audio_path {
            let _ = fs::remove_file(path);
        }
        Ok(true)
    }

    fn clear(&self) -> AppResult<()> {
        let mut entries = self.entries.lock().unwrap();
        for entry in entries.drain(..) {
            if let Some(path) = entry.audio_path {
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }

    fn prune_expired_audio(&self, cutoff_timestamp_ms: u64) -> AppResult<usize> {
        let mut entries = self.entries.lock().unwrap();
        let mut pruned = 0;
        for entry in entries.iter_mut() {
            if entry.created_at_ms < cutoff_timestamp_ms
                && let Some(path) = entry.audio_path.take()
            {
                let _ = fs::remove_file(path);
                pruned += 1;
            }
        }
        Ok(pruned)
    }

    fn prune_expired_entries(&self, cutoff_timestamp_ms: u64) -> AppResult<usize> {
        self.prune_entry_calls.fetch_add(1, Ordering::SeqCst);
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|entry| {
            if entry.created_at_ms < cutoff_timestamp_ms {
                if let Some(path) = &entry.audio_path {
                    let _ = fs::remove_file(path);
                }
                false
            } else {
                true
            }
        });
        Ok(before - entries.len())
    }
}

struct FailingAudio;

impl AudioSource for FailingAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Err(AppError::audio("microphone unavailable"))
    }
}

fn test_catalog() -> ModelCatalog {
    let descriptor = ModelDescriptor {
        id: ModelId::new(ASR_MODEL_ID),
        name: "Recording Test ASR".to_owned(),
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

fn setup(retention_days: Option<u32>, audio_format: Option<AudioFormat>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.history_enabled = true;
    settings.audio_retention_days = retention_days;
    settings.audio_format = audio_format;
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

fn wait_for<T>(
    rx: &Receiver<RuntimeEvent>,
    mut predicate: impl FnMut(&RuntimeEvent) -> Option<T>,
) -> T {
    let timeout = Duration::from_secs(2);
    loop {
        let event = rx
            .recv_timeout(timeout)
            .expect("timed out waiting for runtime event");
        if let Some(found) = predicate(&event) {
            return found;
        }
    }
}

fn tap(hotkeys: &DrivenHotkeys, at_ms: u64) {
    hotkeys.press(ShortcutState::Pressed, at_ms);
    hotkeys.press(ShortcutState::Released, at_ms + 1);
}

fn complete_dictation(hotkeys: &DrivenHotkeys, rx: &Receiver<RuntimeEvent>, ts: &mut u64) {
    tap(hotkeys, *ts);
    *ts += 2;
    wait_for(rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
    tap(hotkeys, *ts);
    *ts += 2;
    wait_for(rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("unexpected pipeline failure: {error}")
        }
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
}

struct Harness {
    _dir: TempDir,
    recordings_dir: std::path::PathBuf,
    runtime: DictationRuntime,
    hotkeys: Arc<DrivenHotkeys>,
    history: Arc<MemoryHistory>,
    clock: Arc<SteppingClock>,
    rx: Receiver<RuntimeEvent>,
}

fn start_harness(label: &str, audio: Arc<dyn AudioSource>) -> Harness {
    let dir = TempDir::new(label);
    let recordings_dir = dir.0.join("recordings");
    let catalog = test_catalog();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let history = MemoryHistory::new();
    let day_ms = SECONDS_PER_DAY * MS_PER_SECOND;
    let clock = SteppingClock::new(day_ms * 2);
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Recorded dictation".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let mut config = RuntimeConfig::bundled().unwrap();
    config.idle_check_ms = 50;
    config.retention_prune_interval_ms = 1_000;
    let deps = RuntimeDeps {
        audio,
        system_audio: None,
        injector: injector as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets: None,
        catalog,
        workers: BTreeMap::new(),
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition: RecognitionTuning::bundled().unwrap(),
        config,
        history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
        recordings_dir: Some(recordings_dir.clone()),
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            specs: None,
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: None,
            cloud_engine_factory: None,
            clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    Harness {
        _dir: dir,
        recordings_dir,
        runtime,
        hotkeys,
        history,
        clock,
        rx,
    }
}

fn recording_files_in(dir: &Path) -> Vec<std::path::PathBuf> {
    if !dir.exists() {
        return Vec::new();
    }
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

#[test]
fn saves_recording_when_retention_allows_and_prunes_after_expiry() {
    let h = start_harness("save-and-prune", Arc::new(FixedAudio));
    let mut ts = 1;
    let day_ms = SECONDS_PER_DAY * MS_PER_SECOND;

    h.runtime
        .configure(setup(Some(1), Some(AudioFormat::WavPcm16)));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert_eq!(entries.len(), 1);
    let saved_path = entries[0]
        .audio_path
        .as_deref()
        .expect("recording path must be stored");
    let path = Path::new(saved_path);
    assert!(path.starts_with(&h.recordings_dir));
    assert!(path.exists());
    let bytes = fs::read(path).unwrap();
    assert!(bytes.starts_with(b"RIFF"));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("wav"));

    h.clock.advance_ms(day_ms + 1);
    h.runtime
        .configure(setup(Some(1), Some(AudioFormat::WavPcm16)));
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].audio_path, None);
    assert!(!path.exists(), "expired audio file must be deleted");
    let newer = entries[1]
        .audio_path
        .as_deref()
        .expect("newer recording must be kept");
    assert!(Path::new(newer).exists());
}

#[test]
fn retention_none_keeps_recordings_without_pruning_and_retention_zero_disables_and_prunes() {
    let h = start_harness("retention-none-and-zero", Arc::new(FixedAudio));
    let mut ts = 1;
    let day_ms = SECONDS_PER_DAY * MS_PER_SECOND;

    h.runtime
        .configure(setup(None, Some(AudioFormat::WavPcm16)));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let kept_path = h.history.all()[0]
        .audio_path
        .clone()
        .expect("open retention must save recording");
    assert!(Path::new(&kept_path).exists());

    h.clock.advance_ms(day_ms * 2);
    h.runtime
        .configure(setup(None, Some(AudioFormat::WavPcm16)));
    h.runtime.configure(setup(None, None));
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert_eq!(entries.len(), 2);
    assert!(Path::new(&kept_path).exists());
    assert_eq!(entries[1].audio_path, None);

    h.runtime
        .configure(setup(Some(0), Some(AudioFormat::WavPcm16)));
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert!(!Path::new(&kept_path).exists());
    assert!(entries.iter().all(|entry| entry.audio_path.is_none()));
    assert!(recording_files_in(&h.recordings_dir).is_empty());
}

#[test]
fn cancelled_or_failed_dictations_never_save_recordings() {
    let h = start_harness("cancel-no-save", Arc::new(FixedAudio));
    let mut ts = 1;

    h.runtime
        .configure(setup(Some(1), Some(AudioFormat::WavPcm16)));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap(&h.hotkeys, ts);
    ts += 2;
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    h.runtime.cancel();
    wait_for(&h.rx, |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. })
        )
        .then_some(())
    });
    assert!(h.history.all().is_empty());
    assert!(recording_files_in(&h.recordings_dir).is_empty());

    let failing = start_harness("fail-no-save", Arc::new(FailingAudio));
    failing
        .runtime
        .configure(setup(Some(1), Some(AudioFormat::WavPcm16)));
    wait_for(&failing.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    tap(&failing.hotkeys, ts);
    wait_for(&failing.rx, |event| {
        matches!(event, RuntimeEvent::StartFailed(_)).then_some(())
    });
    assert!(failing.history.all().is_empty());
    assert!(recording_files_in(&failing.recordings_dir).is_empty());
}

#[test]
fn disabling_history_stops_new_entries_and_recordings_without_deleting_existing_ones() {
    let h = start_harness("history-toggle", Arc::new(FixedAudio));
    let mut ts = 1;

    let mut initial = setup(Some(7), Some(AudioFormat::WavPcm16));
    initial.settings.history_retention_days = Some(7);
    h.runtime.configure(initial);
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert_eq!(entries.len(), 1);
    let kept_path = entries[0].audio_path.clone().expect("initial wav saved");
    assert!(Path::new(&kept_path).is_file());

    let mut disabled = setup(Some(1), Some(AudioFormat::WavPcm16));
    disabled.settings.history_enabled = false;
    disabled.settings.history_retention_days = Some(1);
    h.clock.advance_ms(SECONDS_PER_DAY * MS_PER_SECOND * 10);
    h.runtime.configure(disabled);
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);

    let after_disabled = h.history.all();
    assert_eq!(after_disabled.len(), 1);
    assert_eq!(
        after_disabled[0].audio_path.as_deref(),
        Some(kept_path.as_str())
    );
    assert!(Path::new(&kept_path).is_file());
    assert_eq!(recording_files_in(&h.recordings_dir).len(), 1);

    let mut reenabled = setup(None, Some(AudioFormat::WavPcm16));
    reenabled.settings.history_retention_days = None;
    h.runtime.configure(reenabled);
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.history.all().len(), 2);
    assert_eq!(recording_files_in(&h.recordings_dir).len(), 2);
}

#[test]
fn history_retention_prunes_expired_entries_and_respects_configured_prune_interval() {
    let h = start_harness("history-retention-interval", Arc::new(FixedAudio));
    let mut ts = 1;

    let mut config = setup(None, Some(AudioFormat::WavPcm16));
    config.settings.history_retention_days = Some(1);
    h.runtime.configure(config);
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    let entries = h.history.all();
    assert_eq!(entries.len(), 1);
    let old_audio = entries[0].audio_path.clone().expect("recording saved");
    assert!(Path::new(&old_audio).is_file());
    let calls_after_configure = h.history.prune_entry_call_count();
    assert_eq!(calls_after_configure, 1);

    std::thread::sleep(Duration::from_millis(160));
    assert_eq!(h.history.prune_entry_call_count(), calls_after_configure);

    h.clock
        .advance_ms(SECONDS_PER_DAY * MS_PER_SECOND + MS_PER_SECOND);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !h.history.all().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        h.history.all().is_empty(),
        "expired text history should be pruned on periodic tick"
    );
    assert!(!Path::new(&old_audio).exists());
    assert!(h.history.prune_entry_call_count() > calls_after_configure);
}

#[test]
fn mp3_audio_format_persists_mp3_recordings_alongside_existing_wav_files() {
    let h = start_harness("mp3-recording", Arc::new(FixedAudio));
    let mut ts = 1;

    h.runtime
        .configure(setup(None, Some(AudioFormat::WavPcm16)));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);

    h.runtime.configure(setup(None, Some(AudioFormat::Mp3)));
    complete_dictation(&h.hotkeys, &h.rx, &mut ts);

    let entries = h.history.all();
    assert_eq!(entries.len(), 2);
    let wav_path = Path::new(entries[0].audio_path.as_deref().expect("wav path"));
    let mp3_path = Path::new(entries[1].audio_path.as_deref().expect("mp3 path"));
    assert_eq!(wav_path.extension().and_then(|e| e.to_str()), Some("wav"));
    assert_eq!(mp3_path.extension().and_then(|e| e.to_str()), Some("mp3"));
    let wav_bytes = fs::read(wav_path).unwrap();
    let mp3_bytes = fs::read(mp3_path).unwrap();
    assert_eq!(&wav_bytes[0..4], b"RIFF");
    assert!(mp3_bytes.len() >= 4);
    assert_eq!(mp3_bytes[0], 0xFF);
    assert_eq!(mp3_bytes[1] & 0xE0, 0xE0);
}
