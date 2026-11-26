use std::env;
use std::fs;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use asr_local::{BackendSpec, SherpaOnnxSpec};
use dictation_api::{AudioCaptureSession, AudioSource, HotkeySource, SecretStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioChunk, AudioDevice, HotkeyBinding, HotkeyNotice,
    InjectionWarning, InputLevel, InsertMethod, InsertOutcome, Language, ModelDescriptor, ModelId,
    ModelKind, PlatformTarget, SecretString, ShortcutEvent, ShortcutId, ShortcutState,
};

pub const CHILD_ENV: &str = "RUNTIME_DICTATION_LOGGING_WORKER";
pub const SECRET_TRANSCRIPT: &str = "CONFIDENTIAL_TRANSCRIPT_DO_NOT_LOG_9182";
pub const SECRET_DICT_TERM: &str = "PRIVATE_DICTIONARY_TERM_7364";
pub const SECRET_DICT_ALIAS: &str = "private_alias_5544";
pub const SECRET_API_KEY: &str = "sk-LIVE-SECRET-KEY-NEVER-LOG-0099";
pub const WORKER_STDERR_LINE: &str = "runtime-e2e-worker-stderr: model initialized cleanly";

pub struct RecordingLogger {
    records: Mutex<Vec<(log::Level, String, String)>>,
}

impl RecordingLogger {
    pub fn global() -> &'static Self {
        static LOGGER: OnceLock<RecordingLogger> = OnceLock::new();
        LOGGER.get_or_init(|| RecordingLogger {
            records: Mutex::new(Vec::new()),
        })
    }

    pub fn snapshot(&self) -> Vec<(log::Level, String, String)> {
        self.records.lock().unwrap().clone()
    }
}

impl log::Log for RecordingLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.records.lock().unwrap().push((
            record.level(),
            record.target().to_owned(),
            record.args().to_string(),
        ));
    }

    fn flush(&self) {}
}

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "runtime-log-test-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Minimal fake worker implementing `load` and `recognise` over stdin/stdout while emitting
/// a stderr diagnostic line.
pub fn run_fake_worker() -> ExitCode {
    eprintln!("{WORKER_STDERR_LINE}");
    let _ = std::io::stderr().flush();
    let stdin = std::io::stdin();
    let mut input = std::io::BufReader::new(stdin.lock());
    let mut stdout = std::io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return ExitCode::SUCCESS,
            Ok(_) => {}
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
            return ExitCode::FAILURE;
        };
        if value.get("load").is_some() {
            let _ = writeln!(stdout, "engine-worker-reply \"loaded\"");
            let _ = stdout.flush();
        } else if let Some(recognise) = value.get("recognise") {
            let samples = recognise
                .get("samples")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let mut raw = vec![0u8; samples * 4];
            let _ = std::io::Read::read_exact(&mut input, &mut raw);
            let reply = serde_json::json!({ "text": SECRET_TRANSCRIPT });
            let _ = writeln!(stdout, "engine-worker-reply {reply}");
            let _ = stdout.flush();
        }
    }
}

pub struct ToneAudio;

struct ToneSession {
    sent: bool,
}

impl AudioCaptureSession for ToneSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if !self.sent {
            self.sent = true;
            let samples: Vec<f32> = (0..9_600)
                .map(|i| (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 16_000.0).sin() * 0.4)
                .collect();
            return Ok(Some(AudioChunk::new(samples, 16_000, 1)));
        }
        std::thread::sleep(wait);
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        Ok(AudioChunk::new(Vec::new(), 16_000, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }

    fn is_active(&self) -> bool {
        true
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

impl AudioSource for ToneAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(ToneSession { sent: false }))
    }
}

type NoticeCallback = Box<dyn FnMut(HotkeyNotice) + Send>;

pub struct DrivenHotkeys {
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<NoticeCallback>>,
    fail_once: Mutex<bool>,
}

impl DrivenHotkeys {
    pub fn new() -> Self {
        Self {
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            fail_once: Mutex::new(true),
        }
    }

    pub fn press(&self, state: ShortcutState, timestamp_ms: u64) {
        let mut guard = self.listener.lock().unwrap();
        if let Some(listener) = guard.as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new("dictate"),
                state,
                timestamp_ms,
            }));
        }
    }
}

impl HotkeySource for DrivenHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        let mut fail = self.fail_once.lock().unwrap();
        if *fail && binding.id.as_str() == "conflict" {
            *fail = false;
            return Err(AppError::hotkey("simulated shortcut conflict"));
        }
        self.bindings.lock().unwrap().push(binding);
        Ok(())
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        let mut guard = self.bindings.lock().unwrap();
        let before = guard.len();
        guard.retain(|b| &b.id != id);
        Ok(guard.len() < before)
    }

    fn clear(&self) -> AppResult<()> {
        self.bindings.lock().unwrap().clear();
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(self.bindings.lock().unwrap().clone())
    }

    fn listen(&self, listener: NoticeCallback) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        Ok(())
    }
}

pub struct FallbackCopyInjector;

impl TextInjector for FallbackCopyInjector {
    fn insert(&self, _text: &str, _method: InsertMethod) -> AppResult<InsertOutcome> {
        Err(AppError::injection("focused window refused paste"))
    }

    fn copy_fallback(
        &self,
        _text: &str,
        diagnostic: &str,
        warning: Option<InjectionWarning>,
    ) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::fallback_copied(diagnostic, warning))
    }
}

pub struct StubSecretStore;

impl SecretStore for StubSecretStore {
    fn get_secret(&self, _key: &str) -> AppResult<Option<SecretString>> {
        Ok(Some(SecretString::new(SECRET_API_KEY)))
    }

    fn set_secret(&self, _key: &str, _secret: SecretString) -> AppResult<()> {
        Ok(())
    }

    fn delete_secret(&self, _key: &str) -> AppResult<bool> {
        Ok(false)
    }
}

pub fn local_model() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new("sherpa-log-test"),
        name: "Sherpa Log Test".to_owned(),
        kind: ModelKind::Asr,
        engine: SherpaOnnxSpec::new().engine_id(),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: vec![
            ("model".to_owned(), "model.onnx".to_owned()),
            ("tokens".to_owned(), "tokens.txt".to_owned()),
        ],
        engine_settings: vec![
            ("family".to_owned(), "sense-voice".to_owned()),
            ("useItn".to_owned(), "true".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "auto-detect-one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    SherpaOnnxSpec::new().check(&model).unwrap();
    model
}
