use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use dictation_api::{
    AudioCaptureSession, AudioSource, BoxStream, HotkeySource, LlmEngine, ShortcutListener,
    TextInjector,
};
use dictation_types::{
    AppError, AppResult, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice, CancelToken,
    HotkeyBinding, HotkeyNotice, InputLevel, InsertMethod, InsertOutcome, LlmCaps, LlmChunk,
    LlmRequest, ModelDescriptor, ProviderId, ShortcutEvent, ShortcutId, ShortcutState,
};
use pipeline::SpeechSplitter;

pub(in crate::runtime) const ASR_ENGINE_ID: &str = "asr-engine-test";
pub(in crate::runtime) const LLM_ENGINE_ID: &str = "llm-engine-test";
pub(in crate::runtime) const DICTATE_SHORTCUT_ID: &str = "dictate";

pub(in crate::runtime) struct TempDir(pub(in crate::runtime) PathBuf);

impl TempDir {
    pub(in crate::runtime) fn new(label: &str) -> Self {
        let path = env::temp_dir().join(format!("runtime-llm-{label}-{}", std::process::id()));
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

struct StubSpeechModel {
    text: String,
}

impl SpeechModel for StubSpeechModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        Ok(self.text.clone())
    }
}

pub(in crate::runtime) struct StubBackend {
    pub(in crate::runtime) text: String,
    pub(in crate::runtime) loads: Arc<AtomicUsize>,
}

impl BackendSpec for StubBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for StubBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(StubSpeechModel {
            text: self.text.clone(),
        }))
    }
}

struct FixedAudioSession {
    sample_rate_hz: u32,
    active: bool,
    delivered: bool,
    level: InputLevel,
}

impl AudioCaptureSession for FixedAudioSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        thread::sleep(wait);
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        self.active = false;
        let samples = if self.delivered {
            Vec::new()
        } else {
            self.delivered = true;
            vec![1.0; (self.sample_rate_hz / 2) as usize]
        };
        Ok(AudioChunk::new(samples, self.sample_rate_hz, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.active = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        self.level.clone()
    }
}

pub(in crate::runtime) struct FixedAudio;

impl AudioSource for FixedAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(&self, config: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(FixedAudioSession {
            sample_rate_hz: config.sample_rate_hz,
            active: true,
            delivered: false,
            level: InputLevel::new(),
        }))
    }
}

pub(in crate::runtime) struct PassThroughSplitter;

impl SpeechSplitter for PassThroughSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        if recording.samples.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![recording.clone()])
        }
    }

    fn finished_until(&self, _pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(None)
    }
}

pub(in crate::runtime) struct RecordingInjector {
    inserted: Mutex<Vec<String>>,
}

impl RecordingInjector {
    pub(in crate::runtime) fn new() -> Arc<Self> {
        Arc::new(Self {
            inserted: Mutex::new(Vec::new()),
        })
    }

    pub(in crate::runtime) fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.inserted.lock().unwrap())
    }
}

impl TextInjector for RecordingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        self.inserted.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

pub(in crate::runtime) struct DrivenHotkeys {
    listener: Mutex<Option<ShortcutListener>>,
    bindings: Mutex<Vec<HotkeyBinding>>,
}

impl DrivenHotkeys {
    pub(in crate::runtime) fn new() -> Arc<Self> {
        Arc::new(Self {
            listener: Mutex::new(None),
            bindings: Mutex::new(Vec::new()),
        })
    }

    pub(in crate::runtime) fn press(&self, state: ShortcutState, timestamp_ms: u64) {
        self.press_id(DICTATE_SHORTCUT_ID, state, timestamp_ms);
    }

    pub(in crate::runtime) fn press_id(
        &self,
        binding_id: &str,
        state: ShortcutState,
        timestamp_ms: u64,
    ) {
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new(binding_id),
                state,
                timestamp_ms,
            }));
        }
    }
}

impl HotkeySource for DrivenHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        let mut guard = self.bindings.lock().unwrap();
        guard.retain(|existing| existing.id != binding.id);
        guard.push(binding);
        Ok(())
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        let mut guard = self.bindings.lock().unwrap();
        let before = guard.len();
        guard.retain(|existing| &existing.id != id);
        Ok(guard.len() != before)
    }

    fn clear(&self) -> AppResult<()> {
        self.bindings.lock().unwrap().clear();
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(self.bindings.lock().unwrap().clone())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        Ok(())
    }
}

pub(in crate::runtime) struct RecordingLlm {
    reply: String,
    calls: Mutex<Vec<LlmRequest>>,
}

impl RecordingLlm {
    pub(in crate::runtime) fn replying(reply: impl Into<String>) -> Arc<Self> {
        Arc::new(Self {
            reply: reply.into(),
            calls: Mutex::new(Vec::new()),
        })
    }

    pub(in crate::runtime) fn calls(&self) -> Vec<LlmRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl LlmEngine for RecordingLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new(LLM_ENGINE_ID)
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        self.calls.lock().unwrap().push(req);
        Ok(Box::new(std::iter::once(Ok(LlmChunk::text(
            self.reply.clone(),
        )))))
    }
}
