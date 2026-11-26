mod support;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    InputLevel, LanguageMixing, OutputTiming, ProviderId, Transcript,
};
use pipeline::{DictationPipeline, PipelineDeps, SpeechSplitter};
use support::live::{RecordingInjector, live_request};
use support::stepped::{SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline};
use support::{heard, request, wait_until};

#[test]
fn at_the_end_and_while_speaking_do_not_run_speculative_ahead_while_recording() {
    for timing in [OutputTiming::AtTheEnd, OutputTiming::WhileSpeaking] {
        let mut h = stepped_pipeline(vec![(heard("Final sentence.", "en"), None)]);
        let mut req = request("en", false);
        req.output = timing;
        h.pipeline.start(req).unwrap();

        h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
        h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
        h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
        std::thread::sleep(Duration::from_millis(80));

        assert_eq!(
            *h.calls.lock().unwrap(),
            0,
            "{timing:?} must not trigger speculative ahead recognition before cut or stop"
        );

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("Final sentence.")
        );
        assert_eq!(*h.calls.lock().unwrap(), 1);
    }
}

struct PauseCutSplitter {
    cut_after_trailing_silence: usize,
}

impl SpeechSplitter for PauseCutSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let has_speech = recording
            .samples
            .iter()
            .any(|&sample| sample != SILENCE_SAMPLE);
        Ok(if has_speech {
            vec![recording.clone()]
        } else {
            Vec::new()
        })
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        let Some(last_speech) = pending
            .samples
            .iter()
            .rposition(|&sample| sample != SILENCE_SAMPLE)
        else {
            return Ok(None);
        };
        let trailing_silence = pending.samples.len() - (last_speech + 1);
        if trailing_silence >= self.cut_after_trailing_silence {
            Ok(Some(last_speech + 1 + trailing_silence / 2))
        } else {
            Ok(None)
        }
    }
}

struct ChannelAudio {
    rx: Mutex<Option<mpsc::Receiver<Vec<f32>>>>,
}

struct ChannelSession {
    rx: mpsc::Receiver<Vec<f32>>,
}

impl AudioCaptureSession for ChannelSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        match self.rx.recv_timeout(wait) {
            Ok(samples) => Ok(Some(AudioChunk::new(samples, 16_000, 1))),
            Err(_) => Ok(None),
        }
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let mut left = Vec::new();
        while let Ok(samples) = self.rx.try_recv() {
            left.extend(samples);
        }
        Ok(AudioChunk::new(left, 16_000, 1))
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

impl AudioSource for ChannelAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        let rx = self.rx.lock().unwrap().take().unwrap();
        Ok(Box::new(ChannelSession { rx }))
    }
}

struct CountingEngine {
    calls: Arc<Mutex<usize>>,
    reply: String,
}

impl AsrEngine for CountingEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("counting")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps {
            supports_streaming: false,
            supports_batch: true,
            max_duration_secs: Some(20),
            supports_hotwords: false,
            supported_languages: Vec::new(),
            language_mixing: LanguageMixing::OnePerUtterance,
            supports_per_segment_language: false,
            operates_locally: true,
            sample_rate_hz: 16_000,
        }
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Err(AppError::unsupported("batch only"))
    }

    fn transcribe(&self, _audio: &[f32], _opts: AsrOptions) -> AppResult<Transcript> {
        *self.calls.lock().unwrap() += 1;
        heard(&self.reply, "en")
    }
}

#[test]
fn live_cut_reuses_completed_ahead_when_tail_after_ahead_has_no_new_speech() {
    let (tx, rx) = mpsc::channel();
    let calls = Arc::new(Mutex::new(0usize));
    let (injector, state) = RecordingInjector::new();
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ChannelAudio {
            rx: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(PauseCutSplitter {
            cut_after_trailing_silence: 32,
        }),
        engine: Arc::new(CountingEngine {
            calls: Arc::clone(&calls),
            reply: "Hello world.".to_owned(),
        }),
        injector,
        llm: None,
    });

    pipeline.start(live_request("en", false)).unwrap();

    tx.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    tx.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().screen == "Hello world.");
    assert_eq!(*calls.lock().unwrap(), 1);

    tx.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    std::thread::sleep(Duration::from_millis(80));

    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello world.")
    );
    assert_eq!(state.lock().unwrap().screen, "Hello world.");
    assert_eq!(
        *calls.lock().unwrap(),
        1,
        "cut after pure silence must reuse completed ahead instead of running double inference"
    );
}

#[test]
fn live_cut_earlier_than_ahead_frames_still_reuses_ahead_when_gap_is_silent() {
    let (tx, rx) = mpsc::channel();
    let calls = Arc::new(Mutex::new(0usize));
    let (injector, state) = RecordingInjector::new();
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ChannelAudio {
            rx: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(PauseCutSplitter {
            cut_after_trailing_silence: 48,
        }),
        engine: Arc::new(CountingEngine {
            calls: Arc::clone(&calls),
            reply: "Quiet tail.".to_owned(),
        }),
        injector,
        llm: None,
    });

    pipeline.start(live_request("en", false)).unwrap();

    let mut first = vec![SPEECH_SAMPLE; 16];
    first.extend(vec![SILENCE_SAMPLE; 32]);
    tx.send(first).unwrap();
    wait_until(|| state.lock().unwrap().screen == "Quiet tail.");
    assert_eq!(*calls.lock().unwrap(), 1);

    tx.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    std::thread::sleep(Duration::from_millis(80));

    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Quiet tail.")
    );
    assert_eq!(state.lock().unwrap().screen, "Quiet tail.");
    assert_eq!(*calls.lock().unwrap(), 1);
}

struct ScriptedCountingEngine {
    calls: Arc<Mutex<usize>>,
    replies: Mutex<std::collections::VecDeque<String>>,
}

impl AsrEngine for ScriptedCountingEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("scripted-counting")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps {
            supports_streaming: false,
            supports_batch: true,
            max_duration_secs: Some(20),
            supports_hotwords: false,
            supported_languages: Vec::new(),
            language_mixing: LanguageMixing::OnePerUtterance,
            supports_per_segment_language: false,
            operates_locally: true,
            sample_rate_hz: 16_000,
        }
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Err(AppError::unsupported("batch only"))
    }

    fn transcribe(&self, _audio: &[f32], _opts: AsrOptions) -> AppResult<Transcript> {
        *self.calls.lock().unwrap() += 1;
        let text = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted reply for call");
        heard(&text, "en")
    }
}

/// Cuts at a fixed frame offset once `pending` reaches `trigger_len`, modelling a cut point that
/// falls earlier than an existing `Ahead` preview whose tail crossed into subsequent speech.
struct FixedEarlierCutSplitter {
    trigger_len: usize,
    cut_at: usize,
}

impl SpeechSplitter for FixedEarlierCutSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let has_speech = recording
            .samples
            .iter()
            .any(|&sample| sample != SILENCE_SAMPLE);
        Ok(if has_speech {
            vec![recording.clone()]
        } else {
            Vec::new()
        })
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok((pending.samples.len() >= self.trigger_len).then_some(self.cut_at))
    }
}

#[test]
fn live_cut_after_ahead_retranscribes_when_new_speech_arrived_before_cut() {
    let (tx, rx) = mpsc::channel();
    let calls = Arc::new(Mutex::new(0usize));
    let (injector, state) = RecordingInjector::new();
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ChannelAudio {
            rx: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(PauseCutSplitter {
            cut_after_trailing_silence: 32,
        }),
        engine: Arc::new(ScriptedCountingEngine {
            calls: Arc::clone(&calls),
            replies: Mutex::new(["Hello".to_owned(), "Hello world.".to_owned()].into()),
        }),
        injector,
        llm: None,
    });

    let mut req = live_request("en", false);
    req.partial.ahead_interval_ms = 5_000;
    pipeline.start(req).unwrap();

    tx.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    tx.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().screen == "Hello");
    assert_eq!(*calls.lock().unwrap(), 1);

    let mut more = vec![SPEECH_SAMPLE; 16];
    more.extend(vec![SILENCE_SAMPLE; 32]);
    tx.send(more).unwrap();
    wait_until(|| *calls.lock().unwrap() == 2);

    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello world.")
    );
    assert_eq!(state.lock().unwrap().screen, "Hello world.");
    assert_eq!(
        *calls.lock().unwrap(),
        2,
        "cut with new speech between ahead.frames and cut_at must re-transcribe"
    );
}

#[test]
fn live_cut_before_ahead_retranscribes_when_ahead_crossed_into_next_speech() {
    let (tx, rx) = mpsc::channel();
    let calls = Arc::new(Mutex::new(0usize));
    let (injector, state) = RecordingInjector::new();
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ChannelAudio {
            rx: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(FixedEarlierCutSplitter {
            trigger_len: 64,
            cut_at: 16,
        }),
        engine: Arc::new(ScriptedCountingEngine {
            calls: Arc::clone(&calls),
            replies: Mutex::new(
                [
                    "First and second".to_owned(),
                    "First.".to_owned(),
                    "Second.".to_owned(),
                ]
                .into(),
            ),
        }),
        injector,
        llm: None,
    });

    let mut req = live_request("en", false);
    req.partial.ahead_interval_ms = 5_000;
    pipeline.start(req).unwrap();

    let mut first = vec![SPEECH_SAMPLE; 32];
    first.extend(vec![SILENCE_SAMPLE; 16]);
    tx.send(first).unwrap();
    wait_until(|| state.lock().unwrap().screen == "First and second");
    assert_eq!(*calls.lock().unwrap(), 1);

    tx.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *calls.lock().unwrap() == 2);

    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First. Second.")
    );
    assert_eq!(state.lock().unwrap().screen, "First. Second.");
    assert_eq!(
        *calls.lock().unwrap(),
        3,
        "cut earlier than ahead.frames with speech in between must re-transcribe"
    );
}

#[test]
fn live_ahead_respects_configured_ahead_interval_throttle() {
    let mut h = stepped_pipeline(vec![
        (heard("one", "en"), None),
        (heard("one two", "en"), None),
        (heard("one two three", "en"), None),
    ]);
    let mut req = live_request("en", false);
    req.partial.ahead_interval_ms = 200;
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(
        *h.calls.lock().unwrap(),
        1,
        "ahead preview must stay throttled inside ahead_interval_ms"
    );

    std::thread::sleep(Duration::from_millis(160));
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("one two"));
}
