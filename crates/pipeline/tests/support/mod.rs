#![allow(dead_code)]

pub mod live;
pub mod llm;
pub mod stepped;
pub mod streaming;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::{
    AsrEngine, AsrSession, AudioCaptureSession, AudioSource, LlmEngine, TextInjector,
};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    InputLevel, InsertMethod, InsertOutcome, Language, Languages, OutputTiming, PasteRead,
    ProviderId, Transcript, TranscriptId, TranscriptSegment,
};
use pipeline::{
    ContinuationTuning, DictationPipeline, DictationRequest, FillerLists, PartialTuning,
    PipelineDeps, PipelineEvent, SpeechSplitter,
};

pub fn langs(spec: &str) -> Languages {
    Languages::parse(spec).unwrap()
}

/// A recognised piece, `language` the one the engine found or empty.
pub fn heard(text: &str, language: &str) -> AppResult<Transcript> {
    let mut segment = TranscriptSegment::new(text, 0, 1).unwrap();
    segment.language = (!language.is_empty()).then(|| Language::parse(language).unwrap());
    let mut transcript = Transcript::new(TranscriptId::new("piece"), text, langs("en"));
    transcript.segments.push(segment);
    Ok(transcript)
}

#[derive(Default)]
pub struct Log {
    pub capture_cancelled: bool,
    /// Chunks the recording has handed out.
    pub read: usize,
    pub recognised: usize,
    /// The audio each recognition was given, in order.
    pub transcribed: Vec<Vec<f32>>,
    pub inserted: Vec<(String, InsertMethod)>,
    pub copied: Vec<String>,
    pub events: Vec<PipelineEvent>,
}

pub type Shared = Arc<Mutex<Log>>;

/// Hands out `chunks`, then goes on recording, or ends by itself when `ends`.
struct Microphone {
    log: Shared,
    ends: bool,
    chunks: Vec<Vec<f32>>,
}

struct Recording {
    log: Shared,
    ends: bool,
    left: VecDeque<Vec<f32>>,
}

impl AudioCaptureSession for Recording {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if let Some(samples) = self.left.pop_front() {
            self.log.lock().unwrap().read += 1;
            return Ok(Some(AudioChunk::new(samples, 16_000, 1)));
        }
        if !self.ends {
            std::thread::sleep(wait);
        }
        Ok(None)
    }
    /// The chunks not read yet, as the session hands them over when stopped.
    fn stop(&mut self) -> AppResult<AudioChunk> {
        let left: Vec<f32> = std::mem::take(&mut self.left)
            .into_iter()
            .flatten()
            .collect();
        Ok(AudioChunk::new(left, 16_000, 1))
    }
    fn cancel(&mut self) -> AppResult<()> {
        self.log.lock().unwrap().capture_cancelled = true;
        Ok(())
    }
    fn is_active(&self) -> bool {
        !(self.ends && self.left.is_empty())
    }
    fn interruption(&self) -> Option<AppError> {
        (!self.is_active()).then(|| AppError::audio("the microphone went away"))
    }
    fn dropouts(&self) -> u32 {
        0
    }
    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

impl AudioSource for Microphone {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }
    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(Recording {
            log: Arc::clone(&self.log),
            ends: self.ends,
            left: self.chunks.clone().into(),
        }))
    }
}

/// Hands out one piece per recognised result when recording stops; `streaming`, one piece per
/// chunk as soon as it is heard instead.
struct Pieces {
    count: usize,
    streaming: bool,
}

impl SpeechSplitter for Pieces {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        Ok(if !self.streaming {
            vec![recording.clone(); self.count]
        } else if recording.samples.is_empty() {
            Vec::new()
        } else {
            vec![recording.clone()]
        })
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok((self.streaming && !pending.samples.is_empty()).then_some(pending.samples.len()))
    }
}

/// Takes samples of 0 as silence and any other as speech. Speech goes whole; silence alone is
/// cut while recording once `KEPT_SILENCE` is exceeded twice over, keeping that much at the end.
struct Silence;

pub const KEPT_SILENCE: usize = 8;

impl SpeechSplitter for Silence {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let speech = recording.samples.iter().any(|&sample| sample != 0.0);
        Ok(if speech {
            vec![recording.clone()]
        } else {
            Vec::new()
        })
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        let total = pending.samples.len();
        let silent = pending.samples.iter().all(|&sample| sample == 0.0);
        Ok((silent && total >= 4 * KEPT_SILENCE).then(|| total - KEPT_SILENCE))
    }
}

/// Answers each recognition with the next result in order.
struct Engine(Mutex<VecDeque<AppResult<Transcript>>>, Shared);

struct Session(Option<AppResult<Transcript>>, Shared);

impl AsrSession for Session {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.1.lock().unwrap().transcribed.push(samples.to_vec());
        Ok(None)
    }
    fn finish(&mut self) -> AppResult<Transcript> {
        self.1.lock().unwrap().recognised += 1;
        self.0.take().expect("one result per session")
    }
}

impl AsrEngine for Engine {
    fn id(&self) -> ProviderId {
        ProviderId::new("engine")
    }
    fn capabilities(&self) -> AsrCaps {
        AsrCaps::new(Vec::new(), 16_000, true)
    }
    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(Session(
            self.0.lock().unwrap().pop_front(),
            Arc::clone(&self.1),
        )))
    }
}

/// Inserting and copying succeed or fail as told; a paste nobody takes is `Unread`.
struct Injector {
    log: Shared,
    inserts: bool,
    insert_error: Option<AppError>,
    copies: bool,
    copy_error: Option<AppError>,
    taken: bool,
    self_foreground_copied: bool,
}

impl TextInjector for Injector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        let mut log = self.log.lock().unwrap();
        if method == InsertMethod::CopyOnly {
            if let Some(err) = &self.copy_error {
                return Err(err.clone());
            }
            if !self.copies {
                return Err(AppError::injection("the clipboard is locked"));
            }
            log.copied.push(text.to_owned());
        } else {
            if let Some(err) = &self.insert_error {
                return Err(err.clone());
            }
            if !self.inserts {
                return Err(AppError::injection("the target refused the paste"));
            }
            log.inserted.push((text.to_owned(), method));
            if self.self_foreground_copied {
                return Ok(InsertOutcome::fallback_copied(
                    "foreground window is this application",
                    None,
                ));
            }
            if !self.taken {
                let mut outcome = InsertOutcome::success(method);
                outcome.paste_read = Some(PasteRead::Unread);
                return Ok(outcome);
            }
        }
        Ok(InsertOutcome::success(method))
    }
}

pub struct Setup {
    pub pieces: Vec<AppResult<Transcript>>,
    pub inserts: bool,
    pub insert_error: Option<AppError>,
    pub copies: bool,
    pub copy_error: Option<AppError>,
    pub taken: bool,
    pub self_foreground_copied: bool,
    pub recording_ends: bool,
    /// Each piece is cut and recognised while recording, one chunk of audio each.
    pub streaming: bool,
    /// The chunks the microphone hands out, cut where they are silent, in place of silent
    /// chunks cut as `streaming` says.
    pub heard: Option<Vec<Vec<f32>>>,
    pub llm: Option<Arc<dyn LlmEngine>>,
}

impl Setup {
    pub fn saying(pieces: Vec<AppResult<Transcript>>) -> Self {
        Self {
            pieces,
            inserts: true,
            insert_error: None,
            copies: true,
            copy_error: None,
            taken: true,
            self_foreground_copied: false,
            recording_ends: false,
            streaming: false,
            heard: None,
            llm: None,
        }
    }

    pub fn build(self) -> (DictationPipeline, Shared) {
        let log = Shared::default();
        let silent = vec![vec![0.0; 16]; if self.streaming { self.pieces.len() } else { 1 }];
        let splitter: Arc<dyn SpeechSplitter> = match self.heard {
            Some(_) => Arc::new(Silence),
            None => Arc::new(Pieces {
                count: self.pieces.len(),
                streaming: self.streaming,
            }),
        };
        let mut pipeline = DictationPipeline::new(PipelineDeps {
            audio: Arc::new(Microphone {
                log: Arc::clone(&log),
                ends: self.recording_ends,
                chunks: self.heard.unwrap_or(silent),
            }),
            splitter,
            engine: Arc::new(Engine(Mutex::new(self.pieces.into()), Arc::clone(&log))),
            injector: Arc::new(Injector {
                log: Arc::clone(&log),
                inserts: self.inserts,
                insert_error: self.insert_error,
                copies: self.copies,
                copy_error: self.copy_error,
                taken: self.taken,
                self_foreground_copied: self.self_foreground_copied,
            }),
            llm: self.llm,
        });
        let events = Arc::clone(&log);
        pipeline.set_listener(Arc::new(move |event: &PipelineEvent| {
            events.lock().unwrap().events.push(event.clone());
        }));
        (pipeline, log)
    }
}

/// Speaks `spec`, with the built-in style lists: `uh` everywhere, `um` in English only.
/// Waits until `done` holds, at most a few seconds.
pub fn wait_until(done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
}

pub fn request(spec: &str, remove_fillers: bool) -> DictationRequest {
    DictationRequest {
        capture: AudioCaptureConfig::new(16_000, 20),
        recognition: AsrOptions::new(langs(spec)),
        insert_method: InsertMethod::PasteWithClipboardRestore,
        output: OutputTiming::AtTheEnd,
        pause_check_ms: 1,
        partial: PartialTuning {
            min_interval_ms: 0,
            poll_interval_ms: 10,
            ahead_interval_ms: 0,
        },
        continuation: ContinuationTuning {
            space_window_ms: 30_000,
        },
        fillers: remove_fillers.then(|| FillerLists {
            universal: vec!["uh".to_owned()],
            words: vec![
                dictation_types::FillerWord::new("um", Language::parse("en").unwrap(), true)
                    .with_ordinary_in([
                        Language::parse("de").unwrap(),
                        Language::parse("pt").unwrap(),
                    ]),
            ],
        }),
        chinese_script: None,
        terms: Vec::new(),
        correction: None,
        mode: None,
        keep_audio: false,
    }
}
