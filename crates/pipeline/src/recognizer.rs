use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_api::{AsrEngine, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, AudioChunk, ChineseScript, InsertMethod, InsertOutcome,
    OutputTiming, Term, TranscriptId, TranscriptSegment,
};

use crate::cancel::CancelHandle;
use crate::clean::clean_segments;
use crate::incremental_llm::IncrementalLlmSender;
use crate::live::LiveOutput;
use crate::trace::{RecognizedTrace, elapsed_ms};
use crate::{DictationRequest, FillerLists, PipelineListener, SpeechSplitter};

#[path = "recognizer_output.rs"]
mod output;
#[path = "recognizer_stream.rs"]
mod stream;

pub(crate) use output::insert;
use stream::ActiveStream;

/// Recognises speech while recording goes on: streaming engines receive live chunks through an
/// open [`AsrSession`](dictation_api::AsrSession) and report incremental partials; batch engines
/// recognise pieces cut at pauses plus ahead previews.
pub(crate) struct Recognizer {
    jobs: Sender<Job>,
    /// Jobs sent and not yet done.
    waiting: Arc<AtomicUsize>,
    thread: JoinHandle<Recognized>,
}

enum Job {
    /// Live audio chunk forwarded directly to a streaming engine session.
    Audio(AudioChunk),
    /// A pause cut `heard` at `cut_at` frames, producing `pieces` of speech. Reuses a completed
    /// `Ahead` preview when no speech lies between `ahead.frames` and `cut_at`.
    CutAndCommit {
        heard: AudioChunk,
        cut_at: usize,
        pieces: Vec<AudioChunk>,
    },
    /// What has been heard since the last piece, while the speaker is quiet for a moment: it
    /// is recognised ahead in live mode so tentative text appears before a cut.
    Ahead(AudioChunk),
    /// Pure-silence cut: drops any stale ahead preview with no speech to commit.
    Cut,
    /// What was heard after the last piece when recording stopped.
    Rest(AudioChunk),
}

/// The recognition ahead of the audio after the last piece, and how much of it it covered.
struct Ahead {
    frames: usize,
    segments: Vec<TranscriptSegment>,
    trace: RecognizedTrace,
}

pub(crate) struct Recognized {
    pub segments: Vec<TranscriptSegment>,
    /// The text inserted while speaking, and how many of the segments it holds.
    pub inserted: String,
    pub inserted_segments: usize,
    /// How the last insertion while speaking went.
    pub insert: Option<InsertOutcome>,
    /// Cumulative milliseconds spent inserting while speaking or updating live text.
    pub insert_ms: u64,
    /// True once at least one insertion call ran while speaking.
    pub insert_ran: bool,
    /// Engine routes, fallback status, and timings collected during recognition.
    pub trace: RecognizedTrace,
    /// Tracks tentative text typed in live mode and whether live mode is still active.
    pub live: LiveOutput,
    /// The first error recognising; it stops there.
    pub failure: Option<AppError>,
    /// Why inserting while speaking stopped; the rest of the text is inserted at the end.
    pub insert_failure: Option<AppError>,
}

pub(crate) struct Inserting {
    pub injector: Arc<dyn TextInjector>,
    pub method: InsertMethod,
}

struct Worker {
    id: TranscriptId,
    engine: Arc<dyn AsrEngine>,
    splitter: Arc<dyn SpeechSplitter>,
    inserting: Inserting,
    cancel: CancelHandle,
    listener: Option<Arc<PipelineListener>>,
    recognition: AsrOptions,
    fillers: Option<FillerLists>,
    chinese_script: Option<ChineseScript>,
    terms: Vec<Term>,
    output: OutputTiming,
    preceding_char: Option<char>,
    streaming_engine: bool,
    max_session_samples: Option<usize>,
    partial_min_interval: Duration,
    last_partial_sent: Option<Instant>,
    throttled_pending: bool,
    ahead: Option<Ahead>,
    stream: Option<ActiveStream>,
    /// Cleaned segments paired with `recognized.segments` so partial text matches `clean`
    /// without re-cleaning earlier pieces.
    cleaned: Vec<TranscriptSegment>,
    last_stable: String,
    last_pending: String,
    incremental_llm: Option<IncrementalLlmSender>,
    recognized: Recognized,
}

impl Recognizer {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        id: TranscriptId,
        engine: Arc<dyn AsrEngine>,
        splitter: Arc<dyn SpeechSplitter>,
        inserting: Inserting,
        cancel: CancelHandle,
        listener: Option<Arc<PipelineListener>>,
        preceding_char: Option<char>,
        incremental_llm: Option<IncrementalLlmSender>,
        request: &DictationRequest,
    ) -> Self {
        let caps = engine.capabilities();
        let streaming_engine = caps.supports_streaming;
        let max_session_samples = caps
            .max_duration_secs
            .map(|secs| (secs as usize).saturating_mul(request.capture.sample_rate_hz as usize));
        let poll_interval = Duration::from_millis(request.partial.poll_interval_ms);
        let partial_min_interval = Duration::from_millis(request.partial.min_interval_ms);

        let (jobs, received) = channel::<Job>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let mut worker = Worker {
            id,
            engine,
            splitter,
            inserting,
            cancel,
            listener,
            recognition: request.recognition.clone(),
            fillers: request.fillers.clone(),
            chinese_script: request.chinese_script,
            terms: request.terms.clone(),
            output: request.output,
            preceding_char,
            streaming_engine,
            max_session_samples,
            partial_min_interval,
            last_partial_sent: None,
            throttled_pending: false,
            ahead: None,
            stream: None,
            cleaned: Vec::new(),
            last_stable: String::new(),
            last_pending: String::new(),
            incremental_llm,
            recognized: Recognized {
                segments: Vec::new(),
                inserted: String::new(),
                inserted_segments: 0,
                insert: None,
                insert_ms: 0,
                insert_ran: false,
                trace: RecognizedTrace::default(),
                live: LiveOutput::new(request.output == OutputTiming::Live, preceding_char),
                failure: None,
                insert_failure: None,
            },
        };
        let done = Arc::clone(&waiting);
        let thread = thread::spawn(move || {
            loop {
                let job = if worker.has_active_stream() {
                    match received.recv_timeout(poll_interval) {
                        Ok(job) => Some(job),
                        Err(RecvTimeoutError::Timeout) => {
                            if worker.recognized.failure.is_none() && !worker.cancel.is_cancelled()
                            {
                                worker.poll_stream();
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => None,
                    }
                } else {
                    received.recv().ok()
                };
                let Some(job) = job else {
                    break;
                };
                if !worker.cancel.is_cancelled() {
                    worker.run(job);
                }
                done.fetch_sub(1, Ordering::SeqCst);
            }
            worker.cancel_stream();
            if worker.cancel.is_cancelled() {
                worker
                    .recognized
                    .live
                    .clear_pending(&*worker.inserting.injector);
            }
            worker.recognized
        });
        Self {
            jobs,
            waiting,
            thread,
        }
    }

    fn send(&self, job: Job) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        if self.jobs.send(job).is_err() {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn audio(&self, chunk: AudioChunk) {
        self.send(Job::Audio(chunk));
    }

    pub(crate) fn cut_and_commit(&self, heard: AudioChunk, cut_at: usize, pieces: Vec<AudioChunk>) {
        self.send(Job::CutAndCommit {
            heard,
            cut_at,
            pieces,
        });
    }

    pub(crate) fn ahead(&self, heard: AudioChunk) {
        self.send(Job::Ahead(heard));
    }

    pub(crate) fn cut(&self) {
        self.send(Job::Cut);
    }

    pub(crate) fn rest(&self, rest: AudioChunk) {
        self.send(Job::Rest(rest));
    }

    /// Nothing is waiting to be recognised.
    pub(crate) fn is_idle(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) == 0
    }

    /// Waits for the jobs sent so far.
    pub(crate) fn finish(self) -> AppResult<Recognized> {
        drop(self.jobs);
        self.thread
            .join()
            .map_err(|_| AppError::internal("recognising stopped unexpectedly"))
    }
}

impl Worker {
    pub(super) fn record_failure(&mut self, error: AppError) {
        if self.recognized.failure.is_none() {
            self.recognized.failure = Some(error);
        }
    }

    fn run(&mut self, job: Job) {
        match job {
            Job::Audio(chunk) => {
                if self.recognized.failure.is_none()
                    && let Err(error) = self.push_stream_audio(&chunk.samples)
                {
                    self.fail_stream(error);
                }
            }
            Job::CutAndCommit {
                heard,
                cut_at,
                pieces,
            } => self.commit_cut(heard, cut_at, pieces),
            Job::Ahead(heard) => {
                if let Err(error) = self.recognise_ahead(heard) {
                    log::warn!(
                        target: "pipeline",
                        "Ahead recognition preview failed and was discarded (kind={}): {error}",
                        error.kind.code()
                    );
                    self.discard_ahead();
                }
            }
            Job::Cut => {
                self.discard_ahead();
            }
            Job::Rest(rest) => {
                if self.streaming_engine {
                    if self.recognized.failure.is_none()
                        && let Err(error) = self.finish_stream_rest(rest)
                    {
                        self.fail_stream(error);
                    }
                } else {
                    self.finish_rest(rest);
                }
            }
        }
    }

    fn transcribe(
        &self,
        piece: &AudioChunk,
    ) -> AppResult<(Vec<TranscriptSegment>, RecognizedTrace)> {
        let started = Instant::now();
        let transcript = self
            .engine
            .transcribe(&piece.samples, self.recognition.clone())?;
        let trace = RecognizedTrace::from_transcript(&transcript, Some(elapsed_ms(started)));
        Ok((transcript.segments, trace))
    }

    /// Every piece of speech in `heard`, recognised in order, failing at the first error for
    /// speculative previews.
    fn transcribe_speech(
        &self,
        heard: &AudioChunk,
    ) -> AppResult<(Vec<TranscriptSegment>, RecognizedTrace)> {
        let mut segments = Vec::new();
        let mut trace = RecognizedTrace::default();
        for piece in self.splitter.split(heard)? {
            let (piece_segments, piece_trace) = self.transcribe(&piece)?;
            segments.extend(piece_segments);
            trace.merge(piece_trace);
        }
        Ok((segments, trace))
    }

    /// Recognises every piece in `heard`, keeping all pieces that succeed even if one piece fails.
    fn transcribe_speech_best_effort(&mut self, heard: &AudioChunk) -> Vec<TranscriptSegment> {
        let pieces = match self.splitter.split(heard) {
            Ok(pieces) => pieces,
            Err(error) => {
                self.record_failure(error);
                return Vec::new();
            }
        };
        let mut segments = Vec::new();
        for piece in pieces {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.transcribe(&piece) {
                Ok((piece_segments, piece_trace)) => {
                    self.recognized.trace.merge(piece_trace);
                    segments.extend(piece_segments);
                }
                Err(error) => self.record_failure(error),
            }
        }
        segments
    }

    fn discard_ahead(&mut self) {
        if let Some(previous) = self.ahead.take() {
            self.recognized.trace.merge_timings(&previous.trace);
        }
    }

    /// Commits a cut stretch of speech, promoting a completed ahead preview when the difference
    /// between `ahead.frames` and `cut_at` contains no speech.
    fn commit_cut(&mut self, heard: AudioChunk, cut_at: usize, pieces: Vec<AudioChunk>) {
        let reused = match self.ahead.take() {
            Some(ahead) if !ahead.segments.is_empty() && ahead.frames <= heard.samples.len() => {
                let (lo, hi) = if ahead.frames <= cut_at {
                    (ahead.frames, cut_at)
                } else {
                    (cut_at, ahead.frames)
                };
                let delta_is_silent = if lo == hi {
                    true
                } else {
                    let delta = AudioChunk::new(
                        heard.samples[lo..hi].to_vec(),
                        heard.sample_rate_hz,
                        heard.channels,
                    );
                    self.splitter
                        .split(&delta)
                        .is_ok_and(|extra| extra.is_empty())
                };
                if delta_is_silent {
                    Some((ahead.segments, ahead.trace))
                } else {
                    self.recognized.trace.merge_timings(&ahead.trace);
                    None
                }
            }
            Some(ahead) => {
                self.recognized.trace.merge_timings(&ahead.trace);
                None
            }
            None => None,
        };
        if let Some((segments, trace)) = reused {
            self.recognized.trace.merge(trace);
            self.add(segments);
            return;
        }
        for piece in pieces {
            if self.cancel.is_cancelled() {
                break;
            }
            match self.transcribe(&piece) {
                Ok((segments, trace)) => {
                    self.recognized.trace.merge(trace);
                    self.add(segments);
                }
                Err(error) => self.record_failure(error),
            }
        }
    }

    fn recognise_ahead(&mut self, heard: AudioChunk) -> AppResult<()> {
        let (segments, trace) = self.transcribe_speech(&heard)?;
        if let Some(previous) = self.ahead.replace(Ahead {
            frames: heard.samples.len(),
            segments,
            trace,
        }) {
            self.recognized.trace.merge_timings(&previous.trace);
        }
        self.sync_output(false, true);
        Ok(())
    }

    /// The recognition ahead stands for the rest up to where it was taken, a moment the speaker
    /// was quiet, so only what was said after it is left to recognise once recording stops.
    fn finish_rest(&mut self, rest: AudioChunk) {
        let segments = match self.ahead.take() {
            Some(ahead) if ahead.frames <= rest.samples.len() => {
                let after = AudioChunk::new(
                    rest.samples[ahead.frames..].to_vec(),
                    rest.sample_rate_hz,
                    rest.channels,
                );
                self.recognized.trace.merge(ahead.trace);
                let mut segments = ahead.segments;
                segments.extend(self.transcribe_speech_best_effort(&after));
                segments
            }
            Some(ahead) => {
                self.recognized.trace.merge_timings(&ahead.trace);
                self.transcribe_speech_best_effort(&rest)
            }
            None => self.transcribe_speech_best_effort(&rest),
        };
        if !segments.is_empty() {
            self.add(segments);
        }
    }

    /// Keeps `segments` and updates live cursor output or inserts committed segments as asked.
    pub(super) fn add(&mut self, segments: Vec<TranscriptSegment>) {
        let new_cleaned = clean_segments(
            &segments,
            &self.recognition,
            self.fillers.as_ref(),
            self.chinese_script,
            &self.terms,
        );
        if let Some(incremental) = &self.incremental_llm {
            let piece_text = text::join_segment_texts(&new_cleaned).trim().to_owned();
            if !piece_text.is_empty() {
                incremental.push(segments.clone(), piece_text);
            }
        }
        self.recognized.segments.extend(segments);
        self.cleaned.extend(new_cleaned);
        self.sync_output(true, true);
    }
}
