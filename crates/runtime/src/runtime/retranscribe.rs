//! Re-transcribes a previously saved recording through the currently configured speech engine,
//! splitter, text cleaner, and optional chunked language-model step without blocking global
//! shortcut handling on the runtime worker thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Instant;

use audio::resample_to_mono;
use dictation_types::{
    AppError, AppResult, AudioChunk, CancelToken, ErrorKind, Languages, ModeId, SkippedFallback,
    StageTiming, StageTimings, TranscriptId,
};
use pipeline::process_for_retranscribe;

use super::trace::DictationTrace;
use super::{Command, RuntimeEvent, Worker};

struct RetranscribeGuard {
    active: Arc<AtomicBool>,
    commands: Sender<Command>,
}

impl Drop for RetranscribeGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        let _ = self.commands.send(Command::PreloadFinished);
    }
}

fn slice_for_max_duration(audio: AudioChunk, max_duration_secs: Option<u32>) -> Vec<AudioChunk> {
    if audio.samples.is_empty() {
        return Vec::new();
    }
    let Some(max_secs) = max_duration_secs.filter(|&secs| secs > 0) else {
        return vec![audio];
    };
    let max_samples = (max_secs as usize)
        .saturating_mul(audio.sample_rate_hz as usize)
        .max(1);
    if audio.samples.len() <= max_samples {
        return vec![audio];
    }
    audio
        .samples
        .chunks(max_samples)
        .map(|slice| AudioChunk::new(slice.to_vec(), audio.sample_rate_hz, audio.channels))
        .collect()
}

/// Outcome of re-transcribing a saved recording offline.
#[derive(Debug, Clone)]
pub struct RetranscribeResult {
    pub raw_text: String,
    pub final_text: String,
    pub languages: Languages,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub used_fallback: Option<bool>,
    pub primary_failure_kind: Option<String>,
    pub skipped_fallbacks: Vec<SkippedFallback>,
    pub timings: StageTimings,
}

impl Worker {
    pub(super) fn retranscribe(
        &mut self,
        audio: AudioChunk,
        mode_id: Option<ModeId>,
        reply: Sender<AppResult<RetranscribeResult>>,
    ) {
        if self.recording()
            || self.processing.load(Ordering::SeqCst)
            || self.retranscribing.load(Ordering::SeqCst)
        {
            let _ = reply.send(Err(AppError::validation(
                "cannot re-transcribe while a dictation or another re-transcription is in progress",
            )));
            return;
        }
        self.sync_pipeline_llm_if_dirty();
        if let Some(event) = self.ensure_primary_ready() {
            let err = match event {
                RuntimeEvent::ModelMissing => AppError::new(
                    ErrorKind::ModelStore,
                    "no speech recognition model is configured",
                ),
                RuntimeEvent::ModelUnavailable(error) | RuntimeEvent::StartFailed(error) => error,
                _ => AppError::asr("speech recognition model is not ready"),
            };
            let _ = reply.send(Err(err));
            return;
        }
        let active_mode_id = mode_id.filter(|id| {
            self.setup
                .as_ref()
                .is_some_and(|setup| setup.modes.iter().any(|entry| &entry.mode.id == id))
        });
        if let Some(id) = &active_mode_id {
            if let Some(event) = self.ensure_mode_ready(id) {
                let err = match event {
                    RuntimeEvent::StartFailed(error) => error,
                    RuntimeEvent::ModeNotReady { detail, .. } => AppError::llm(
                        detail.unwrap_or_else(|| "the selected mode is not ready".to_owned()),
                    ),
                    _ => AppError::llm("the selected mode is not ready"),
                };
                let _ = reply.send(Err(err));
                return;
            }
        } else {
            self.try_reconnect_failed_correction_llm();
        }
        let request = match self.request_for_retranscribe(active_mode_id.as_ref()) {
            Ok(built) => built,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        let Some(current) = &self.current else {
            let _ = reply.send(Err(AppError::new(
                ErrorKind::ModelStore,
                "no speech recognition model is configured",
            )));
            return;
        };
        let engine = Arc::clone(&current.engine);
        let sample_rate_hz = current.sample_rate_hz;
        let max_duration_secs = engine.capabilities().max_duration_secs;
        let splitter = match self.splitter(max_duration_secs) {
            Ok(splitter) => splitter,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        let llm = self.pipeline_llm();
        let resampling = self.deps.audio_config.resampling.clone();
        self.retranscribing.store(true, Ordering::SeqCst);
        let guard = RetranscribeGuard {
            active: Arc::clone(&self.retranscribing),
            commands: self.commands.clone(),
        };

        thread::spawn(move || {
            let _guard = guard;
            let started = Instant::now();
            let outcome = (|| -> AppResult<RetranscribeResult> {
                let prepared = if audio.sample_rate_hz == sample_rate_hz && audio.channels == 1 {
                    audio
                } else {
                    resample_to_mono(&audio, sample_rate_hz, &resampling)?
                };

                let mut pieces = splitter.split(&prepared)?;
                if pieces.is_empty() && !prepared.samples.is_empty() {
                    pieces = slice_for_max_duration(prepared, max_duration_secs);
                }

                let mut segments = Vec::new();
                let mut combined_transcript = dictation_types::Transcript::new(
                    TranscriptId::new("retranscribe"),
                    String::new(),
                    request.recognition.languages.clone(),
                );
                let mut asr_ms = 0u64;
                for piece in pieces {
                    let piece_started = Instant::now();
                    let transcript =
                        engine.transcribe(&piece.samples, request.recognition.clone())?;
                    asr_ms = asr_ms.saturating_add(
                        u64::try_from(piece_started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    );
                    segments.extend(transcript.segments);
                    combined_transcript
                        .request_routes
                        .extend(transcript.request_routes);
                    if transcript.used_fallback {
                        combined_transcript.used_fallback = true;
                        if combined_transcript.primary_failure_kind.is_none() {
                            combined_transcript.primary_failure_kind =
                                transcript.primary_failure_kind;
                        }
                    }
                }

                let processed = process_for_retranscribe(
                    &segments,
                    &request.recognition,
                    request.fillers.as_ref(),
                    request.chinese_script,
                    &request.terms,
                    llm.as_ref(),
                    request.correction.as_ref(),
                    request.mode.as_ref(),
                    &CancelToken::new(),
                )?;
                if processed.final_text.trim().is_empty() {
                    return Err(AppError::asr(
                        "re-transcription produced no recognisable speech",
                    ));
                }

                let trace = DictationTrace::from_failed(&combined_transcript);
                let mut stages = vec![
                    StageTiming {
                        stage: "asr".to_owned(),
                        ms: asr_ms,
                    },
                    StageTiming {
                        stage: "clean".to_owned(),
                        ms: processed.clean_ms,
                    },
                ];
                if let Some(llm_ms) = processed.llm_ms {
                    stages.push(StageTiming {
                        stage: "llm".to_owned(),
                        ms: llm_ms,
                    });
                }
                let timings = StageTimings {
                    stages,
                    total_ms: Some(
                        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ),
                };

                Ok(RetranscribeResult {
                    raw_text: processed.raw_text,
                    final_text: processed.final_text,
                    languages: request.recognition.languages,
                    engine: trace.engine,
                    model: trace.model,
                    used_fallback: Some(trace.used_fallback),
                    primary_failure_kind: trace.primary_failure_kind,
                    skipped_fallbacks: trace.skipped_fallbacks,
                    timings,
                })
            })();
            let _ = reply.send(outcome);
        });
    }
}
