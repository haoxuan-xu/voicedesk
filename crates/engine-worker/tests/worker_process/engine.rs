//! Test engine that can be told to kill its process, hang, be slow, or print on the reply stream.

use std::io::stdout;
use std::path::Path;
use std::process::abort;
use std::thread;
use std::time::Duration;

use asr_local::{
    BackendSpec, ModelBackend, PartialSpeech, RecognitionTuning, SpeechModel,
    StreamingSpeechSession,
};
use dictation_types::{AppError, AppResult, AsrOptions, CancelToken, ModelDescriptor, ProviderId};

use super::{
    CANCELLABLE, ENGINE, HANG, ON_LOAD, PATIENCE, SLOW, SLOW_FOR, STARTS_FILE, STOP_PROCESS,
};

pub struct TestEngine;

/// Adds a line to the file the tests watch, once the work has reached the engine.
fn note_start() {
    if let Some(path) = std::env::var_os(STARTS_FILE) {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path);
        if let Ok(mut file) = file {
            let _ = std::io::Write::write_all(&mut file, b"begun\n");
        }
    }
}

struct TestModel {
    loaded_from: String,
    thread_share: f32,
    execution_provider: String,
    start_delay_ms: u64,
    hang_on_cancel: bool,
    crash_on_start: bool,
}

impl BackendSpec for TestEngine {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE)
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        match model.engine_setting(ON_LOAD) {
            Some(_) => Ok(()),
            None => Err(AppError::validation("the entry does not say what to do")),
        }
    }
}

impl ModelBackend for TestEngine {
    fn load(
        &self,
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        note_start();
        match model.engine_setting(ON_LOAD) {
            Some("stop-process") => abort(),
            Some("hang") => loop {
                thread::sleep(PATIENCE);
            },
            Some("fail") => return Err(AppError::checksum_mismatch("the weights are damaged")),
            Some("chatter") => {
                println!("{{\"text\":\"not a reply\"}}");
                print!("printed without a line end");
                std::io::Write::flush(&mut stdout()).ok();
            }
            _ => {}
        }
        let execution_provider = tuning.execution_provider_for(&model.engine)?.to_owned();
        let start_delay_ms = model
            .engine_setting("startDelayMs")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let hang_on_cancel = model.engine_setting("hangOnCancel") == Some("true");
        let crash_on_start = model.engine_setting("crashOnStart") == Some("true");
        Ok(Box::new(TestModel {
            loaded_from: dir.display().to_string(),
            thread_share: tuning.thread_share,
            execution_provider,
            start_delay_ms,
            hang_on_cancel,
            crash_on_start,
        }))
    }
}

impl SpeechModel for TestModel {
    fn recognise(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String> {
        note_start();
        match samples.first() {
            Some(first) if *first > STOP_PROCESS => abort(),
            Some(first) if *first < HANG => loop {
                thread::sleep(PATIENCE);
            },
            Some(first) if *first <= CANCELLABLE => {
                while !cancel.is_cancelled() {
                    thread::sleep(Duration::from_millis(10));
                }
                return Err(AppError::cancelled("the recognition was stopped"));
            }
            Some(first) if *first > SLOW => thread::sleep(SLOW_FOR),
            _ => {}
        }
        let sum: f64 = samples.iter().map(|s| f64::from(*s)).sum();
        Ok(format!(
            "pid={} n={} rate={sample_rate_hz} sum={sum:.4} langs={} from={} share={} on={} \
             hot={}",
            std::process::id(),
            samples.len(),
            opts.languages.code(),
            self.loaded_from,
            self.thread_share,
            self.execution_provider,
            opts.hotwords
                .iter()
                .map(|term| term.canonical.as_str())
                .collect::<Vec<_>>()
                .join("|"),
        ))
    }

    fn start_session(
        &self,
        sample_rate_hz: u32,
        opts: &AsrOptions,
        partial_min_interval_ms: u64,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn StreamingSpeechSession>> {
        note_start();
        if self.crash_on_start {
            abort();
        }
        if self.start_delay_ms > 0 {
            thread::sleep(Duration::from_millis(self.start_delay_ms));
        }
        if opts.languages.code() == "sw" {
            return Err(AppError::unsupported("streaming refused for test language"));
        }
        Ok(Box::new(TestStreamingSession {
            sample_rate_hz,
            languages: opts.languages.code(),
            hotwords: opts
                .hotwords
                .iter()
                .map(|term| term.canonical.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            partial_min_interval_ms,
            hang_on_cancel: self.hang_on_cancel,
            pushes: 0,
            total_samples: 0,
            stable: Vec::new(),
        }))
    }
}

struct TestStreamingSession {
    sample_rate_hz: u32,
    languages: String,
    hotwords: String,
    partial_min_interval_ms: u64,
    hang_on_cancel: bool,
    pushes: usize,
    total_samples: usize,
    stable: Vec<String>,
}

impl StreamingSpeechSession for TestStreamingSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<PartialSpeech>> {
        match samples.first() {
            Some(first) if *first > STOP_PROCESS => abort(),
            Some(first) if *first < HANG => loop {
                thread::sleep(PATIENCE);
            },
            _ => {}
        }
        self.pushes += 1;
        self.total_samples += samples.len();
        if self.pushes == 2 {
            self.stable.push(format!(
                "stable pid={} rate={}",
                std::process::id(),
                self.sample_rate_hz
            ));
        }
        Ok(Some(PartialSpeech {
            stable_segments: self.stable.clone(),
            pending: format!(
                "draft-{} n={} min={} langs={} hot={}",
                self.pushes,
                self.total_samples,
                self.partial_min_interval_ms,
                self.languages,
                self.hotwords
            ),
        }))
    }

    fn finish(&mut self) -> AppResult<Vec<String>> {
        let mut segments = self.stable.clone();
        segments.push(format!(
            "final pid={} n={} rate={} langs={} min={} hot={}",
            std::process::id(),
            self.total_samples,
            self.sample_rate_hz,
            self.languages,
            self.partial_min_interval_ms,
            self.hotwords
        ));
        Ok(segments)
    }

    fn cancel(&mut self) -> AppResult<()> {
        if self.hang_on_cancel {
            loop {
                thread::sleep(PATIENCE);
            }
        }
        Ok(())
    }
}
