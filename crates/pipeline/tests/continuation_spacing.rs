mod support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::fakes::FakeClock;
use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    ErrorKind, InputLevel, InsertMethod, InsertOutcome, Mode, ModeId, ModeOutput, OutputTiming,
    PasteRead, PermissionKind, ProviderId, Transcript,
};
use pipeline::{DictationPipeline, ModeRequest, PipelineConfig, PipelineDeps, SpeechSplitter};
use support::{heard, request, wait_until};

struct FixedMic;

struct FixedRecording {
    sent: bool,
}

impl AudioCaptureSession for FixedRecording {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if !self.sent {
            self.sent = true;
            return Ok(Some(AudioChunk::new(vec![0.1; 16], 16_000, 1)));
        }
        std::thread::sleep(wait);
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let samples = if self.sent {
            Vec::new()
        } else {
            self.sent = true;
            vec![0.1; 16]
        };
        Ok(AudioChunk::new(samples, 16_000, 1))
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

impl AudioSource for FixedMic {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }
    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(FixedRecording { sent: false }))
    }
}

struct SinglePiece {
    cut_immediately: bool,
}

impl SpeechSplitter for SinglePiece {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        Ok(if recording.samples.is_empty() {
            Vec::new()
        } else {
            vec![recording.clone()]
        })
    }
    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok((self.cut_immediately && !pending.samples.is_empty()).then_some(pending.samples.len()))
    }
}

struct ScriptedEngine(Mutex<VecDeque<AppResult<Transcript>>>);

struct ScriptedSession(Option<AppResult<Transcript>>);

impl AsrSession for ScriptedSession {
    fn push_audio(&mut self, _samples: &[f32]) -> AppResult<Option<Transcript>> {
        Ok(None)
    }
    fn finish(&mut self) -> AppResult<Transcript> {
        self.0.take().expect("one scripted transcript per session")
    }
}

impl AsrEngine for ScriptedEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("scripted")
    }
    fn capabilities(&self) -> AsrCaps {
        AsrCaps::new(Vec::new(), 16_000, true)
    }
    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(ScriptedSession(
            self.0.lock().unwrap().pop_front(),
        )))
    }
}

enum InsertBehavior {
    Succeed,
    Unread,
    Fail(AppError),
}

#[derive(Default)]
struct ScriptedInjector {
    inserted: Mutex<Vec<String>>,
    copied: Mutex<Vec<String>>,
    screen: Mutex<String>,
    behaviors: Mutex<VecDeque<InsertBehavior>>,
}

impl ScriptedInjector {
    fn push_behavior(&self, behavior: InsertBehavior) {
        self.behaviors.lock().unwrap().push_back(behavior);
    }

    fn inserted(&self) -> Vec<String> {
        self.inserted.lock().unwrap().clone()
    }

    fn copied(&self) -> Vec<String> {
        self.copied.lock().unwrap().clone()
    }

    fn screen(&self) -> String {
        self.screen.lock().unwrap().clone()
    }
}

impl TextInjector for ScriptedInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        if method == InsertMethod::CopyOnly {
            self.copied.lock().unwrap().push(text.to_owned());
            return Ok(InsertOutcome::success(method));
        }
        let behavior = self
            .behaviors
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(InsertBehavior::Succeed);
        match behavior {
            InsertBehavior::Succeed => {
                self.inserted.lock().unwrap().push(text.to_owned());
                self.screen.lock().unwrap().push_str(text);
                Ok(InsertOutcome::success(method))
            }
            InsertBehavior::Unread => {
                self.inserted.lock().unwrap().push(text.to_owned());
                let mut outcome = InsertOutcome::success(method);
                outcome.paste_read = Some(PasteRead::Unread);
                Ok(outcome)
            }
            InsertBehavior::Fail(error) => Err(error),
        }
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        let mut screen = self.screen.lock().unwrap();
        assert!(
            screen.ends_with(previous),
            "expected screen {screen:?} to end with {previous:?}"
        );
        let prefix = screen.len() - previous.len();
        screen.truncate(prefix);
        screen.push_str(next);
        Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
    }
}

fn build_pipeline(
    pieces: Vec<AppResult<Transcript>>,
    clock: FakeClock,
    cut_immediately: bool,
) -> (DictationPipeline, Arc<ScriptedInjector>) {
    let injector = Arc::new(ScriptedInjector::default());
    let pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(FixedMic),
        splitter: Arc::new(SinglePiece { cut_immediately }),
        engine: Arc::new(ScriptedEngine(Mutex::new(pieces.into()))),
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        llm: None,
    })
    .with_clock(Arc::new(clock));
    (pipeline, injector)
}

fn dictate(pipeline: &mut DictationPipeline, lang: &str, remove_fillers: bool) -> String {
    pipeline.start(request(lang, remove_fillers)).unwrap();
    pipeline.finish().unwrap().transcript.final_text.unwrap()
}

#[test]
fn consecutive_english_dictations_insert_a_leading_space_between_utterances() {
    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("Hello.", "en"),
            heard("World", "en"),
            heard("2026!", "en"),
            heard("Great", "en"),
        ],
        clock.clone(),
        false,
    );

    let mut final_texts = Vec::new();
    for _ in 0..4 {
        final_texts.push(dictate(&mut pipeline, "en", true));
        clock.advance_ms(1_000);
    }

    assert_eq!(
        injector.inserted(),
        ["Hello.", " World", " 2026!", " Great"]
    );
    assert_eq!(injector.screen(), "Hello. World 2026! Great");
    assert_eq!(final_texts, ["Hello.", "World", "2026!", "Great"]);
}

#[test]
fn chinese_and_japanese_boundaries_never_insert_a_leading_space() {
    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("你好", "zh"),
            heard("World", "en"),
            heard("世界", "zh"),
            heard("Hello.", "en"),
            heard("こんにちは", "ja"),
            heard("again", "en"),
            heard("你好。", "zh"),
            heard("Next", "en"),
        ],
        clock,
        false,
    );

    for lang in ["zh", "en", "zh", "en", "ja", "en", "zh", "en"] {
        dictate(&mut pipeline, lang, false);
    }

    assert_eq!(
        injector.inserted(),
        [
            "你好",
            "World",
            "世界",
            "Hello.",
            "こんにちは",
            "again",
            "你好。",
            "Next",
        ]
    );
}

#[test]
fn utterances_beyond_the_configured_window_or_with_zero_window_do_not_prepend_space() {
    let window_ms = PipelineConfig::bundled()
        .unwrap()
        .continuation
        .space_window_ms;
    let clock = FakeClock::new(10_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("First.", "en"),
            heard("AtBoundary.", "en"),
            heard("Expired.", "en"),
            heard("Disabled.", "en"),
        ],
        clock.clone(),
        false,
    );

    dictate(&mut pipeline, "en", true);

    clock.advance_ms(window_ms);
    dictate(&mut pipeline, "en", true);

    clock.advance_ms(window_ms + 1);
    dictate(&mut pipeline, "en", true);

    let mut disabled = request("en", true);
    disabled.continuation.space_window_ms = 0;
    pipeline.start(disabled).unwrap();
    pipeline.finish().unwrap();

    assert_eq!(
        injector.inserted(),
        ["First.", " AtBoundary.", "Expired.", "Disabled."]
    );
}

#[test]
fn failed_clipboard_fallback_and_cancelled_dictations_do_not_update_last_insertion() {
    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("Hello.", "en"),
            heard("你好", "zh"),
            heard("世界", "zh"),
            heard("World.", "en"),
        ],
        clock.clone(),
        false,
    );

    dictate(&mut pipeline, "en", true);

    clock.advance_ms(100);
    injector.push_behavior(InsertBehavior::Fail(AppError::permission_denied(
        Some(PermissionKind::Accessibility),
        "blocked",
    )));
    pipeline.start(request("zh", false)).unwrap();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::Accessibility))
    );

    clock.advance_ms(100);
    injector.push_behavior(InsertBehavior::Unread);
    pipeline.start(request("zh", false)).unwrap();
    let fallback_outcome = pipeline.finish().unwrap();
    assert!(fallback_outcome.insert.unwrap().fallback_to_clipboard);
    assert_eq!(injector.copied(), ["你好", "世界"]);

    clock.advance_ms(100);
    pipeline.start(request("zh", false)).unwrap();
    pipeline.cancel_recording().unwrap();

    clock.advance_ms(100);
    let cancel = pipeline.cancel_handle();
    pipeline.start(request("ja", false)).unwrap();
    cancel.cancel();
    let cancel_err = pipeline.finish().unwrap_err();
    assert_eq!(cancel_err.kind, ErrorKind::Cancelled);

    clock.advance_ms(100);
    dictate(&mut pipeline, "en", true);

    assert_eq!(injector.screen(), "Hello. World.");

    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("你好", "zh"),
            heard("Failed.", "en"),
            heard("Next", "en"),
        ],
        clock.clone(),
        false,
    );
    dictate(&mut pipeline, "zh", false);

    clock.advance_ms(100);
    injector.push_behavior(InsertBehavior::Fail(AppError::injection("paste blocked")));
    pipeline.start(request("en", true)).unwrap();
    assert!(
        pipeline
            .finish()
            .unwrap()
            .insert
            .unwrap()
            .fallback_to_clipboard
    );

    clock.advance_ms(100);
    pipeline.start(request("en", true)).unwrap();
    pipeline.cancel_recording().unwrap();

    clock.advance_ms(100);
    dictate(&mut pipeline, "en", true);

    assert_eq!(injector.screen(), "你好Next");
}

#[test]
fn fallback_copy_after_failed_spaced_insert_keeps_clipboard_text_unprefixed() {
    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![heard("Hello.", "en"), heard("World.", "en")],
        clock,
        false,
    );

    dictate(&mut pipeline, "en", true);

    injector.push_behavior(InsertBehavior::Unread);
    pipeline.start(request("en", true)).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.insert.unwrap().fallback_to_clipboard);
    assert_eq!(injector.inserted(), ["Hello.", " World."]);
    assert_eq!(injector.copied(), ["World."]);
}

#[test]
fn copy_only_and_display_only_neither_prepend_space_nor_update_last_insertion() {
    let clock = FakeClock::new(1_000);
    let (mut pipeline, injector) = build_pipeline(
        vec![
            heard("Hello.", "en"),
            heard("Copied", "en"),
            heard("Displayed", "en"),
            heard("World.", "en"),
        ],
        clock,
        false,
    );

    dictate(&mut pipeline, "en", true);

    let mut copy_req = request("en", true);
    copy_req.insert_method = InsertMethod::CopyOnly;
    pipeline.start(copy_req).unwrap();
    pipeline.finish().unwrap();
    assert_eq!(injector.copied(), ["Copied"]);

    let mut display_req = request("en", true);
    let mut mode = Mode::without_llm(ModeId::new("ask"), "Ask");
    mode.output = ModeOutput::DisplayOnly;
    display_req.mode = Some(ModeRequest::new(
        mode,
        PipelineConfig::bundled().unwrap().mode,
    ));
    pipeline.start(display_req).unwrap();
    let display_outcome = pipeline.finish().unwrap();
    assert!(display_outcome.insert.is_none());

    dictate(&mut pipeline, "en", true);
    assert_eq!(injector.screen(), "Hello. World.");
}

#[test]
fn while_speaking_and_live_modes_prepend_space_across_consecutive_english_dictations() {
    for output in [OutputTiming::WhileSpeaking, OutputTiming::Live] {
        let clock = FakeClock::new(1_000);
        let (mut pipeline, injector) = build_pipeline(
            vec![heard("First.", "en"), heard("Second.", "en")],
            clock,
            true,
        );

        let mut req1 = request("en", true);
        req1.output = output;
        pipeline.start(req1).unwrap();
        wait_until(|| injector.screen() == "First.");
        let first = pipeline.finish().unwrap();
        assert_eq!(first.transcript.final_text.as_deref(), Some("First."));

        let mut req2 = request("en", true);
        req2.output = output;
        pipeline.start(req2).unwrap();
        wait_until(|| injector.screen() == "First. Second.");
        let second = pipeline.finish().unwrap();
        assert_eq!(second.transcript.final_text.as_deref(), Some("Second."));
        assert_eq!(injector.screen(), "First. Second.");
    }
}
