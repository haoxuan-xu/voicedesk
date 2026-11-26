use std::sync::Arc;
use std::time::{Duration, Instant};

use dictation_api::{BoxStream, HotkeySource, LlmEngine};
use dictation_types::{
    AppError, AppResult, ErrorKind, HotkeyBinding, HotkeyTriggerMode, KeyCode, Languages,
    LlmCapability, LlmCaps, LlmChunk, LlmRequest, Mode, ModeId, ModeOutput, ModelId, ModifierKey,
    OutputTiming, ProviderId, RecordingSource, ShortcutId, ShortcutState, UserSettings,
};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{DICTATE_SHORTCUT_ID, LLM_ENGINE_ID};
use super::mode_tests::support::{
    ASR_MODEL_ID, CLOUD_LLM_ID, CORRECTION_LLM_ID, EmptySecretStore, TRANSLATE_ONLY_LABELED_LLM_ID,
    start_harness, toggle_shortcut, wait_for,
};
use super::{DictationSetup, ModeNotReadyReason, ModeSetup, RuntimeEvent};

const ASK_SHORTCUT_ID: &str = "ask";
const ASK_MODE_ID: &str = "ask";

enum StreamReply {
    Chunks(Vec<LlmChunk>),
    Fail(AppError),
}

struct AskTestLlm {
    reply: StreamReply,
}

impl LlmEngine for AskTestLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new(LLM_ENGINE_ID)
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        match &self.reply {
            StreamReply::Chunks(chunks) => Ok(Box::new(chunks.clone().into_iter().map(Ok))),
            StreamReply::Fail(error) => Err(error.clone()),
        }
    }
}

fn ask_setup(ask_llm: Option<&str>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = None;
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![
        HotkeyBinding::standalone_modifier(
            ShortcutId::new(DICTATE_SHORTCUT_ID),
            ModifierKey::Fn,
            HotkeyTriggerMode::ToggleOnPress,
        ),
        HotkeyBinding::combination(
            ShortcutId::new(ASK_SHORTCUT_ID),
            vec![ModifierKey::Fn],
            KeyCode::Space,
            HotkeyTriggerMode::ToggleOnPress,
        )
        .with_mode(ModeId::new(ASK_MODE_ID)),
    ];
    let ask_mode = Mode::with_llm(
        ModeId::new(ASK_MODE_ID),
        "Ask",
        "Answer clearly in the same language.",
    )
    .with_output(ModeOutput::DisplayOnly);
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: vec![ModeSetup {
            mode: ask_mode,
            dictionary_template: None,
            llm_model_id: ask_llm.map(ModelId::new),
            required_capability: Some(LlmCapability::Ask),
        }],
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

#[test]
fn ask_mode_streams_answer_without_inserting_and_records_history() {
    let llm: Arc<dyn LlmEngine> = Arc::new(AskTestLlm {
        reply: StreamReply::Chunks(vec![
            LlmChunk::text("Paris "),
            LlmChunk {
                delta: "is the capital.".to_owned(),
                is_final: true,
                usage: None,
                truncated: true,
            },
        ]),
    });
    let (_dir, runtime, hotkeys, injector, history, rx) = start_harness(
        "ask-stream-ok",
        "What is the capital of France?",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| Some(Arc::clone(&llm)))),
        None,
    );
    runtime.configure(ask_setup(Some(CORRECTION_LLM_ID)));
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    toggle_shortcut(&hotkeys, ASK_SHORTCUT_ID, &rx, 100);

    let mut saw_question = None;
    let mut deltas = Vec::new();
    let outcome = wait_for(&rx, |ev| match ev {
        RuntimeEvent::Dictation(PipelineEvent::ModeInputReady { mode, text, .. }) => {
            assert_eq!(mode.as_str(), ASK_MODE_ID);
            saw_question = Some(text);
            None
        }
        RuntimeEvent::Dictation(PipelineEvent::ModeOutputDelta { mode, delta, .. }) => {
            assert_eq!(mode.as_str(), ASK_MODE_ID);
            deltas.push(delta);
            None
        }
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
        _ => None,
    });

    assert_eq!(
        saw_question.as_deref(),
        Some("What is the capital of France?")
    );
    assert_eq!(deltas, vec!["Paris ", "is the capital."]);
    assert!(outcome.mode_applied);
    assert!(outcome.truncated);
    assert_eq!(outcome.insert, None);
    assert_eq!(outcome.mode_id, Some(ModeId::new(ASK_MODE_ID)));
    assert!(injector.take().is_empty());

    let entries = history.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].mode_id.as_str(), ASK_MODE_ID);
    assert!(entries[0].inserted);
    assert_eq!(
        entries[0].transcript.raw_text,
        "What is the capital of France?"
    );
    assert_eq!(
        entries[0].transcript.final_text.as_deref(),
        Some("Paris is the capital.")
    );
}

#[test]
fn ask_mode_rejects_missing_incapable_or_unauthenticated_models_before_recording() {
    let llm: Arc<dyn LlmEngine> = Arc::new(AskTestLlm {
        reply: StreamReply::Chunks(vec![LlmChunk::text("Unused")]),
    });
    let (_dir, runtime, hotkeys, _injector, _history, rx) = start_harness(
        "ask-not-ready",
        "Hello?",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |id| {
            (id.as_str() == TRANSLATE_ONLY_LABELED_LLM_ID).then(|| Arc::clone(&llm))
        })),
        Some(Arc::new(EmptySecretStore)),
    );

    runtime.configure(ask_setup(None));
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    hotkeys.press_id(
        ASK_SHORTCUT_ID,
        dictation_types::ShortcutState::Pressed,
        100,
    );
    let reason = wait_for(&rx, |ev| match ev {
        RuntimeEvent::ModeNotReady { mode, reason, .. } if mode.as_str() == ASK_MODE_ID => {
            Some(reason)
        }
        RuntimeEvent::Listening(_) => panic!("must not start recording without ask model"),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelMissing);

    runtime.configure(ask_setup(Some(TRANSLATE_ONLY_LABELED_LLM_ID)));
    hotkeys.press_id(
        ASK_SHORTCUT_ID,
        dictation_types::ShortcutState::Pressed,
        200,
    );
    let reason = wait_for(&rx, |ev| match ev {
        RuntimeEvent::ModeNotReady { mode, reason, .. } if mode.as_str() == ASK_MODE_ID => {
            Some(reason)
        }
        RuntimeEvent::Listening(_) => panic!("must not start recording with translate-only model"),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelUnavailable);

    runtime.configure(ask_setup(Some(CLOUD_LLM_ID)));
    hotkeys.press_id(
        ASK_SHORTCUT_ID,
        dictation_types::ShortcutState::Pressed,
        300,
    );
    let error = wait_for(&rx, |ev| match ev {
        RuntimeEvent::StartFailed(error) => Some(error),
        RuntimeEvent::Listening(_) => panic!("must not start recording without cloud secret"),
        _ => None,
    });
    assert_eq!(error.kind, ErrorKind::SecretMissing);
}

#[test]
fn ask_mode_failure_keeps_question_in_history_marked_not_inserted() {
    let failing: Arc<dyn LlmEngine> = Arc::new(AskTestLlm {
        reply: StreamReply::Fail(AppError::network("upstream unreachable")),
    });
    let (_dir, runtime, hotkeys, injector, history, rx) = start_harness(
        "ask-fail",
        "Why is the sky blue?",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| Some(Arc::clone(&failing)))),
        None,
    );
    runtime.configure(ask_setup(Some(CORRECTION_LLM_ID)));
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    toggle_shortcut(&hotkeys, ASK_SHORTCUT_ID, &rx, 100);

    let (error, mode_id, text) = wait_for(&rx, |ev| match ev {
        RuntimeEvent::Dictation(PipelineEvent::Failed {
            error,
            mode_id,
            text,
            ..
        }) => Some((error, mode_id, text)),
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => panic!("expected failure"),
        _ => None,
    });
    assert_eq!(error.kind, ErrorKind::Network);
    assert_eq!(mode_id, Some(ModeId::new(ASK_MODE_ID)));
    assert_eq!(text.as_deref(), Some("Why is the sky blue?"));
    assert!(injector.take().is_empty());

    let entries = history.snapshot();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].mode_id.as_str(), ASK_MODE_ID);
    assert!(!entries[0].inserted);
    assert_eq!(entries[0].transcript.raw_text, "Why is the sky blue?");
}

fn wait_escape_registered(hotkeys: &dyn HotkeySource, expected: bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let has_escape = hotkeys
            .list_bindings()
            .unwrap()
            .iter()
            .any(|b| b.id.as_str() == "cancel-dictation" && b.key == Some(KeyCode::Escape));
        if has_escape == expected {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for escape registered={expected}");
}

#[test]
fn overlay_escape_registers_dismisses_on_escape_and_any_shortcut_then_unregisters() {
    let llm: Arc<dyn LlmEngine> = Arc::new(AskTestLlm {
        reply: StreamReply::Chunks(vec![LlmChunk::text("Answer")]),
    });
    let (_dir, runtime, hotkeys, _injector, _history, rx) = start_harness(
        "ask-dismiss-escape",
        "Question?",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| Some(Arc::clone(&llm)))),
        None,
    );
    runtime.configure(ask_setup(Some(CORRECTION_LLM_ID)));
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    wait_escape_registered(&*hotkeys, false);

    runtime.set_dismiss_escape(true);
    wait_escape_registered(&*hotkeys, true);
    hotkeys.press_id("cancel-dictation", ShortcutState::Pressed, 10);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::DismissRequested).then_some(())
    });

    runtime.set_dismiss_escape(false);
    wait_escape_registered(&*hotkeys, false);

    runtime.configure(ask_setup(None));
    runtime.set_dismiss_escape(true);
    wait_escape_registered(&*hotkeys, true);
    hotkeys.press_id(ASK_SHORTCUT_ID, ShortcutState::Pressed, 20);
    let mut saw_dismiss = false;
    wait_for(&rx, |ev| match ev {
        RuntimeEvent::DismissRequested => {
            saw_dismiss = true;
            None
        }
        RuntimeEvent::ModeNotReady { mode, .. } if mode.as_str() == ASK_MODE_ID => Some(()),
        _ => None,
    });
    assert!(
        saw_dismiss,
        "pressing another shortcut must dismiss an open card first"
    );

    runtime.set_dismiss_escape(false);
    wait_escape_registered(&*hotkeys, false);
}
