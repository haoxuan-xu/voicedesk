use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::fakes::FakeClock;
use dictation_api::{HistoryStore, HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AudioChunk, AudioFormat, ErrorKind, HistoryEntry, HistoryId, HistoryQuery,
    HistoryStats, HotkeyBinding, HotkeyTriggerMode, InsertMethod, InsertOutcome, KeyCode, Language,
    Languages, ModelDescriptor, ModelId, ModelKind, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, Transcript, TranscriptId, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::history::{RecordingPolicy, keep, safe_stem};
use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    StubBackend, TempDir,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

#[derive(Default)]
pub(super) struct MemoryHistory(Mutex<Vec<HistoryEntry>>);

impl MemoryHistory {
    pub(super) fn entries(&self) -> Vec<HistoryEntry> {
        self.0.lock().unwrap().clone()
    }
}

impl HistoryStore for MemoryHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        self.0.lock().unwrap().push(entry);
        Ok(())
    }

    fn get(&self, id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(self.0.lock().unwrap().iter().find(|e| &e.id == id).cloned())
    }

    fn update_final_text(&self, _: &HistoryId, _: &str) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }

    fn search(&self, _query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn delete(&self, _id: &HistoryId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }

    fn prune_expired_audio(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn prune_expired_entries(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }
}

struct AlwaysFailingInjector;

impl TextInjector for AlwaysFailingInjector {
    fn insert(&self, _text: &str, _method: InsertMethod) -> AppResult<InsertOutcome> {
        Err(AppError::injection("insert and copy both failed"))
    }
}

pub(super) fn local_model() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new("local-history-model"),
        name: "Local History".to_owned(),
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
    model.validate().unwrap();
    model
}

pub(super) fn setup() -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new("local-history-model"));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::PasteWithClipboardRestore);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![HotkeyBinding {
        id: ShortcutId::new(DICTATE_SHORTCUT_ID),
        modifiers: Vec::new(),
        key: Some(KeyCode::Function(1)),
        trigger_mode: HotkeyTriggerMode::ToggleOnPress,
        mode_id: None,
    }];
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

#[test]
fn failed_insertion_and_copy_still_saves_text_to_history() {
    let dir = TempDir::new("failed-history");
    let catalog = ModelCatalog::new(vec![local_model()]).unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let hotkeys = DrivenHotkeys::new();
    let history = Arc::new(MemoryHistory::default());
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Saved even when paste and copy fail".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::new(AlwaysFailingInjector),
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
            config: RuntimeConfig::bundled().unwrap(),
            history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    const EVENT_WAIT: Duration = Duration::from_secs(4);
    runtime.configure(setup());
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }

    hotkeys.press(ShortcutState::Pressed, 1);
    hotkeys.press(ShortcutState::Released, 2);
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::Listening(_)
        ) {
            break;
        }
    }
    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 2);
    let failed_text = loop {
        if let RuntimeEvent::Dictation(PipelineEvent::Failed { error, text, .. }) =
            rx.recv_timeout(EVENT_WAIT).unwrap()
        {
            assert_eq!(error.kind, ErrorKind::TextInjection);
            break text;
        }
    };
    assert_eq!(
        failed_text.as_deref(),
        Some("Saved even when paste and copy fail")
    );

    let entries = history.entries();
    assert_eq!(
        entries.len(),
        1,
        "text from failed insertion/copy must still be stored in history"
    );
    assert_eq!(
        entries[0].transcript.effective_text(),
        "Saved even when paste and copy fail"
    );
    assert!(
        !entries[0].inserted,
        "failed insertion/copy entry must be marked as not inserted"
    );
    assert_eq!(entries[0].engine.as_deref(), Some(ASR_ENGINE_ID));
    assert_eq!(entries[0].model.as_deref(), Some("local-history-model"));
    assert_eq!(entries[0].used_fallback, Some(false));
    assert_eq!(entries[0].primary_failure_kind, None);
    assert_eq!(entries[0].insert_method.as_deref(), Some("failed"));
    assert!(entries[0].transcript.timings.get("asr").is_some());
    assert!(entries[0].transcript.timings.get("clean").is_some());
    assert!(entries[0].transcript.timings.get("insert").is_some());
    assert!(entries[0].transcript.timings.total_ms.is_some());
}

struct FailingAppendHistory {
    seen_audio_paths: Mutex<Vec<Option<String>>>,
}

impl FailingAppendHistory {
    fn new() -> Self {
        Self {
            seen_audio_paths: Mutex::new(Vec::new()),
        }
    }
}

impl HistoryStore for FailingAppendHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        self.seen_audio_paths.lock().unwrap().push(entry.audio_path);
        Err(AppError::storage("simulated history write failure"))
    }

    fn get(&self, _: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }

    fn update_final_text(&self, _: &HistoryId, _: &str) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }

    fn search(&self, _: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        Ok(Vec::new())
    }

    fn delete(&self, _: &HistoryId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }

    fn prune_expired_audio(&self, _: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn prune_expired_entries(&self, _: u64) -> AppResult<usize> {
        Ok(0)
    }
}

fn sample_transcript(id: &str, text: &str) -> Transcript {
    Transcript::new(TranscriptId::new(id), text, Languages::parse("en").unwrap())
}

#[test]
fn keep_saves_text_entry_even_when_writing_recording_fails() {
    let dir = TempDir::new("keep-audio-write-failure");
    let clock = FakeClock::new(1_700_000_000_000);
    let policy = RecordingPolicy {
        history_enabled: true,
        retention_days: Some(7),
        audio_format: Some(AudioFormat::WavPcm16),
    };

    let blocked_dir = dir.0.join("not-a-directory");
    fs::write(&blocked_dir, b"file-blocking-dir").unwrap();
    let history = MemoryHistory::default();
    let valid_audio = AudioChunk::new(vec![0.1, -0.1, 0.2, -0.2], 16_000, 1);
    let encoding = AudioConfig::bundled().unwrap().encoding;
    let err = keep(
        &history,
        &clock,
        &sample_transcript("rec-blocked", "Text survives recording dir failure"),
        None,
        true,
        None,
        Some(&valid_audio),
        Some(&blocked_dir),
        policy,
        &encoding,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);
    let entries = history.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].transcript.effective_text(),
        "Text survives recording dir failure"
    );
    assert_eq!(entries[0].audio_path, None);

    let recordings_dir = dir.0.join("recordings");
    let history = MemoryHistory::default();
    let invalid_audio = AudioChunk::new(vec![0.25, -0.25], 0, 1);
    let err = keep(
        &history,
        &clock,
        &sample_transcript("rec-encode-fail", "Text survives encode failure"),
        None,
        true,
        None,
        Some(&invalid_audio),
        Some(&recordings_dir),
        policy,
        &encoding,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    let entries = history.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].transcript.effective_text(),
        "Text survives encode failure"
    );
    assert_eq!(entries[0].audio_path, None);
    let leftover: Vec<PathBuf> = fs::read_dir(&recordings_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        leftover.is_empty(),
        "failed audio encode must not leave files behind: {leftover:?}"
    );
}

#[test]
fn keep_deletes_orphan_recording_file_when_history_append_fails() {
    let dir = TempDir::new("keep-orphan-cleanup");
    let recordings_dir = dir.0.join("recordings");
    let clock = FakeClock::new(1_700_000_000_000);
    let history = FailingAppendHistory::new();
    let audio = AudioChunk::new(vec![0.1, -0.1, 0.2, -0.2], 16_000, 1);
    let policy = RecordingPolicy {
        history_enabled: true,
        retention_days: Some(7),
        audio_format: Some(AudioFormat::WavPcm16),
    };

    let encoding = AudioConfig::bundled().unwrap().encoding;
    let err = keep(
        &history,
        &clock,
        &sample_transcript("rec-orphan", "History write fails"),
        None,
        true,
        None,
        Some(&audio),
        Some(&recordings_dir),
        policy,
        &encoding,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);

    let seen = history.seen_audio_paths.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let written_path = PathBuf::from(seen[0].as_deref().expect("audio path passed to append"));
    assert!(
        !written_path.exists(),
        "orphan recording file must be deleted when history append fails: {}",
        written_path.display()
    );
    let remaining: Vec<PathBuf> = fs::read_dir(&recordings_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        remaining.is_empty(),
        "recordings directory must have no leftover files after failed append: {remaining:?}"
    );
}

#[test]
fn safe_stem_neutralizes_path_traversal_and_keeps_recordings_inside_recordings_dir() {
    for raw in [
        "../../etc/passwd",
        "..\\..\\windows\\system32",
        "dir/sub/file:name*?.wav",
        "hello 世界/测试",
    ] {
        let stem = safe_stem(&HistoryId::new(raw));
        assert!(!stem.is_empty());
        assert!(
            stem.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'),
            "unsafe character survived in stem '{stem}' from '{raw}'"
        );
        assert!(!stem.contains(".."), "dot sequence survived in '{stem}'");
    }

    let dir = TempDir::new("keep-safe-stem");
    let recordings_dir = dir.0.join("nested").join("recordings");
    let history = MemoryHistory::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let audio = AudioChunk::new(vec![0.1, -0.1, 0.2, -0.2], 16_000, 1);
    let policy = RecordingPolicy {
        history_enabled: true,
        retention_days: Some(7),
        audio_format: Some(AudioFormat::WavPcm16),
    };

    let encoding = AudioConfig::bundled().unwrap().encoding;
    keep(
        &history,
        &clock,
        &sample_transcript("../../escaped/evil", "Safe path test"),
        None,
        true,
        None,
        Some(&audio),
        Some(&recordings_dir),
        policy,
        &encoding,
    )
    .unwrap();

    let entries = history.entries();
    assert_eq!(entries.len(), 1);
    let audio_path = PathBuf::from(entries[0].audio_path.as_deref().expect("saved audio path"));
    assert!(audio_path.is_file());
    assert_eq!(
        audio_path.parent(),
        Some(recordings_dir.as_path()),
        "recording escaped recordings_dir: {}",
        audio_path.display()
    );
    assert!(!dir.0.join("escaped").exists());
    assert!(!dir.0.join("nested").join("escaped").exists());
}

#[test]
fn failed_insertion_does_not_write_history_when_history_saving_is_disabled() {
    let dir = TempDir::new("failed-history-disabled");
    let catalog = ModelCatalog::new(vec![local_model()]).unwrap();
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
    let history = Arc::new(MemoryHistory::default());
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Do not keep when disabled".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::new(AlwaysFailingInjector),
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
            config: RuntimeConfig::bundled().unwrap(),
            history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut disabled = setup();
    disabled.settings.history_enabled = false;
    runtime.configure(disabled);
    loop {
        if matches!(
            rx.recv_timeout(Duration::from_secs(4)).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }
    hotkeys.press(ShortcutState::Pressed, 1);
    hotkeys.press(ShortcutState::Released, 2);
    loop {
        match rx.recv_timeout(Duration::from_secs(4)).unwrap() {
            RuntimeEvent::Listening(_) => {
                hotkeys.press(ShortcutState::Pressed, 100);
                hotkeys.press(ShortcutState::Released, 101);
            }
            RuntimeEvent::Dictation(PipelineEvent::Failed { .. }) => break,
            _ => {}
        }
    }
    assert!(
        history.entries().is_empty(),
        "failed dictation must not be saved when history saving is turned off"
    );
}
