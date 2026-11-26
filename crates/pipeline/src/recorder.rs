use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_api::AudioCaptureSession;
use dictation_types::{AppError, AppResult, AudioChunk, InputLevel};

use crate::SpeechSplitter;
use crate::recognizer::Recognizer;

const MS_PER_SECOND: u64 = 1_000;

/// Reads the recording while it goes on, as the session only follows a changed or restarted
/// device while it is being read, and hands over the speech where the splitter cuts it.
pub(crate) struct Recorder {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Recorded>,
    level: InputLevel,
}

struct Recorded {
    session: Box<dyn AudioCaptureSession>,
    /// Heard since the last stretch handed over.
    pending: Vec<f32>,
    /// Every sample captured from start to finish when keeping the recording.
    recorded: Option<Vec<f32>>,
    /// Every frame heard, handed over or not.
    heard: usize,
    sample_rate_hz: u32,
    channels: u16,
    failure: Option<AppError>,
}

/// What is left when recording stops, and how long the whole recording was.
pub(crate) struct Stopped {
    pub rest: AudioChunk,
    pub duration_ms: u64,
    pub recorded_audio: Option<AudioChunk>,
    /// Non-fatal capture or splitting error that ended recording early after some audio was heard.
    pub failure: Option<AppError>,
}

/// How the recording is cut while it goes on.
pub(crate) struct Cutting {
    pub splitter: Arc<dyn SpeechSplitter>,
    /// How much new audio, in frames, is heard before looking for a pause again.
    pub check_every: usize,
    pub sample_rate_hz: u32,
    /// When true, chunks are streamed straight to the recogniser instead of buffered for
    /// pause-based splitting.
    pub stream_audio: bool,
    /// When true, batch engines schedule speculative ahead previews during short pauses (live
    /// cursor output only). Other output timings skip ahead previews so batch engines never
    /// burn CPU on unseen drafts or queue-block finalization.
    pub speculative_ahead: bool,
    /// Minimum interval between consecutive speculative ahead previews; zero disables throttling.
    pub ahead_interval: Duration,
}

impl Recorder {
    /// `wait` is how long one read waits for audio; `recognizer` receives each finished
    /// stretch of speech in order; `ended` hears why the recording ended by itself, if it does;
    /// `on_no_signal` hears non-fatal transitions into and out of strict-zero microphone silence.
    pub(crate) fn start(
        mut session: Box<dyn AudioCaptureSession>,
        wait: Duration,
        cutting: Cutting,
        keep_audio: bool,
        recognizer: Arc<Recognizer>,
        ended: impl FnOnce(AppError) + Send + 'static,
        on_no_signal: impl Fn(bool) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let level = session.level();
        let stopping = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            let mut pending = Vec::new();
            let mut recorded = keep_audio.then(Vec::new);
            let mut heard = 0;
            let mut ahead_of = 0;
            let mut last_ahead: Option<Instant> = None;
            let mut unchecked = 0;
            let mut channels = 1u16;
            let mut failure = None;
            let mut ended = Some(ended);
            let mut no_signal_active = false;
            while !stopping.load(Ordering::SeqCst) && failure.is_none() {
                match session.read_chunk(wait) {
                    Ok(Some(chunk)) => {
                        heard += chunk.samples.len();
                        channels = chunk.channels;
                        if let Some(all) = &mut recorded {
                            all.extend_from_slice(&chunk.samples);
                        }
                        if cutting.stream_audio {
                            recognizer.audio(chunk);
                        } else {
                            unchecked += chunk.samples.len();
                            pending.extend(chunk.samples);
                        }
                    }
                    Ok(None) if !session.is_active() => {
                        if let Some(reason) = session.interruption()
                            && let Some(notify) = ended.take()
                        {
                            notify(reason);
                        }
                        break;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        if let Some(notify) = ended.take() {
                            notify(error.clone());
                        }
                        failure = Some(error);
                        break;
                    }
                }
                let silent = session.no_signal();
                if silent != no_signal_active {
                    no_signal_active = silent;
                    on_no_signal(silent);
                }
                if !cutting.stream_audio && unchecked >= cutting.check_every {
                    unchecked = 0;
                    if let Err(error) = hand_over(
                        &cutting,
                        &mut pending,
                        &recognizer,
                        &mut ahead_of,
                        &mut last_ahead,
                    ) {
                        if let Some(notify) = ended.take() {
                            notify(error.clone());
                        }
                        failure = Some(error);
                        break;
                    }
                }
            }
            Recorded {
                session,
                pending,
                recorded,
                heard,
                sample_rate_hz: cutting.sample_rate_hz,
                channels,
                failure,
            }
        });
        Self {
            stop,
            thread,
            level,
        }
    }

    pub(crate) fn level(&self) -> InputLevel {
        self.level.clone()
    }

    /// What was recorded and not handed over yet, including what was recorded before the
    /// recording ended by itself or ran into a read error.
    pub(crate) fn stop(self) -> AppResult<Stopped> {
        let mut recorded = self.join()?;
        let mut rate = recorded.sample_rate_hz;
        let mut channels = recorded.channels;
        match recorded.session.stop() {
            Ok(rest) => {
                recorded.heard += rest.samples.len();
                if let Some(all) = &mut recorded.recorded {
                    all.extend_from_slice(&rest.samples);
                }
                recorded.pending.extend(rest.samples);
                rate = rest.sample_rate_hz;
                channels = rest.channels;
            }
            Err(stop_err) => {
                if recorded.failure.is_none() {
                    recorded.failure = Some(stop_err);
                }
            }
        }
        if recorded.heard == 0
            && let Some(failure) = recorded.failure
        {
            return Err(failure);
        }
        let duration_ms = recorded.heard as u64 * MS_PER_SECOND / u64::from(rate.max(1));
        let recorded_audio = recorded
            .recorded
            .filter(|all| !all.is_empty())
            .map(|all| AudioChunk::new(all, rate, channels));
        Ok(Stopped {
            duration_ms,
            rest: AudioChunk::new(recorded.pending, rate, channels),
            recorded_audio,
            failure: recorded.failure,
        })
    }

    pub(crate) fn cancel(self) -> AppResult<()> {
        self.join()?.session.cancel()
    }

    fn join(self) -> AppResult<Recorded> {
        self.stop.store(true, Ordering::SeqCst);
        self.thread
            .join()
            .map_err(|_| AppError::audio("reading the recording stopped unexpectedly"))
    }
}

/// Hands over the speech before where the splitter cuts `pending`, keeping what follows. In live
/// output mode, while the speaker is quiet for a moment and nothing waits to be recognised, what
/// is kept is recognised ahead (subject to `cutting.ahead_interval`) so tentative text appears
/// before a cut. `ahead_of` is how much of `pending` was last sent ahead.
fn hand_over(
    cutting: &Cutting,
    pending: &mut Vec<f32>,
    recognizer: &Recognizer,
    ahead_of: &mut usize,
    last_ahead: &mut Option<Instant>,
) -> AppResult<()> {
    let rate = cutting.sample_rate_hz;
    let heard = AudioChunk::new(pending.clone(), rate, 1);
    if let Some(at) = cutting.splitter.finished_until(&heard)? {
        let at = at.min(heard.samples.len());
        let finished = AudioChunk::new(heard.samples[..at].to_vec(), rate, 1);
        let pieces = cutting.splitter.split(&finished)?;
        *pending = heard.samples[at..].to_vec();
        *ahead_of = 0;
        *last_ahead = None;
        if pieces.is_empty() {
            recognizer.cut();
        } else {
            recognizer.cut_and_commit(heard, at, pieces);
        }
        return Ok(());
    }
    if !cutting.speculative_ahead || pending.len() <= *ahead_of || !recognizer.is_idle() {
        return Ok(());
    }
    if !cutting.ahead_interval.is_zero()
        && last_ahead.is_some_and(|at| at.elapsed() < cutting.ahead_interval)
    {
        return Ok(());
    }
    let latest = pending.len().saturating_sub(cutting.check_every);
    let quiet = cutting
        .splitter
        .split(&AudioChunk::new(pending[latest..].to_vec(), rate, 1))?
        .is_empty();
    if quiet {
        *ahead_of = pending.len();
        *last_ahead = Some(Instant::now());
        recognizer.ahead(AudioChunk::new(pending.clone(), rate, 1));
    }
    Ok(())
}
