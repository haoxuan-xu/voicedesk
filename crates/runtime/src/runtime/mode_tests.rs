mod prompt_and_capability;
pub(super) mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::{HistoryStore, LlmEngine};
use dictation_types::{
    AppError, ErrorKind, HistoryQuery, HotkeyTriggerMode, InsertMethod, ModeId, ModelId,
    OutputTiming, ShortcutState,
};
use pipeline::{PipelineConfig, PipelineEvent};

use self::support::{
    CLOUD_LLM_ID, CORRECTION_LLM_ID, DualSetupOptions, EmptySecretStore, ScriptedBehavior,
    ScriptedLlm, TRANSLATE_MODE_ID, TRANSLATE_SHORTCUT_ID, TRANSLATION_LLM_ID, dual_shortcut_setup,
    start_harness, toggle_shortcut, wait_for,
};
use super::llm_tests::fakes::DICTATE_SHORTCUT_ID;
use super::{ModeNotReadyReason, RuntimeEvent};
use crate::LlmUnavailableKind;

#[test]
fn translate_and_dictate_route_to_separate_models_and_distinguish_history() {
    let correction_llm = ScriptedLlm::new(ScriptedBehavior::Reply("Good morning.".to_owned()));
    let translation_llm =
        ScriptedLlm::new(ScriptedBehavior::Reply("おはようございます。".to_owned()));
    let c_ref = Arc::clone(&correction_llm);
    let t_ref = Arc::clone(&translation_llm);

    let (_dir, runtime, hotkeys, injector, history, rx) = start_harness(
        "mode-routing-and-history",
        "good morning",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |id| {
            if id.as_str() == CORRECTION_LLM_ID {
                Some(Arc::clone(&c_ref) as Arc<dyn LlmEngine>)
            } else if id.as_str() == TRANSLATION_LLM_ID {
                Some(Arc::clone(&t_ref) as Arc<dyn LlmEngine>)
            } else {
                None
            }
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: Some(CORRECTION_LLM_ID),
        correction_prompt: Some("Fix capitalization."),
        translate_target: Some("ja"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: Some(InsertMethod::SimulatedTyping),
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 1);
    let translate_outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("translation failed unexpectedly: {error}")
        }
        _ => None,
    });
    assert!(translate_outcome.mode_applied);
    assert!(!translate_outcome.corrected);
    assert_eq!(
        translate_outcome.insert.as_ref().map(|i| i.method_used),
        Some(InsertMethod::SimulatedTyping)
    );
    assert_eq!(injector.take(), ["おはようございます。"]);
    assert!(correction_llm.calls().is_empty());
    let t_calls = translation_llm.calls();
    assert_eq!(t_calls.len(), 1);
    assert_eq!(t_calls[0].model_id, Some(ModelId::new(TRANSLATION_LLM_ID)));
    assert!(t_calls[0].messages[0].content.contains("ja"));
    assert_eq!(t_calls[0].messages[1].content, "good morning");

    toggle_shortcut(&hotkeys, DICTATE_SHORTCUT_ID, &rx, 6);
    let dictate_outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("dictation failed unexpectedly: {error}")
        }
        _ => None,
    });
    assert!(!dictate_outcome.mode_applied);
    assert!(dictate_outcome.corrected);
    assert_eq!(
        dictate_outcome.insert.as_ref().map(|i| i.method_used),
        Some(InsertMethod::CopyOnly)
    );
    assert_eq!(injector.take(), ["Good morning."]);
    assert_eq!(correction_llm.calls().len(), 1);
    assert_eq!(translation_llm.calls().len(), 1);

    let saved = history.snapshot();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].mode_id, ModeId::new(TRANSLATE_MODE_ID));
    assert_eq!(saved[0].transcript.raw_text, "good morning");
    assert_eq!(
        saved[0].transcript.final_text.as_deref(),
        Some("おはようございます。")
    );
    assert_eq!(saved[1].mode_id, ModeId::new("dictation"));
    assert_eq!(saved[1].transcript.raw_text, "good morning");
    assert_eq!(
        saved[1].transcript.final_text.as_deref(),
        Some("Good morning.")
    );

    let only_translations = history
        .search(&HistoryQuery {
            mode_id: Some(ModeId::new(TRANSLATE_MODE_ID)),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(only_translations.len(), 1);
    assert_eq!(only_translations[0].transcript.raw_text, "good morning");
}

#[test]
fn translate_runs_with_correction_off_forces_at_the_end_and_reuses_shared_llm() {
    let shared_llm = ScriptedLlm::new(ScriptedBehavior::Reply("Bom dia.".to_owned()));
    let resolved_count = Arc::new(AtomicUsize::new(0));
    let llm_ref = Arc::clone(&shared_llm);
    let count_ref = Arc::clone(&resolved_count);

    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-shared-llm",
        "good morning",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            count_ref.fetch_add(1, Ordering::SeqCst);
            Some(Arc::clone(&llm_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::Live,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("pt-BR"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 1);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["Bom dia."]);
    assert!(shared_llm.calls()[0].messages[0].content.contains("pt-BR"));
    assert_eq!(resolved_count.load(Ordering::SeqCst), 1);

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: Some(TRANSLATION_LLM_ID),
        correction_prompt: Some("Fix typos."),
        translate_target: Some("pt-BR"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    toggle_shortcut(&hotkeys, DICTATE_SHORTCUT_ID, &rx, 6);
    wait_for(&rx, |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
        )
        .then_some(())
    });
    assert_eq!(resolved_count.load(Ordering::SeqCst), 1);
}

#[test]
fn translate_failures_do_not_insert_original_text_and_return_recoverable_text() {
    let short_timeout = PipelineConfig::from_json(
        r#"{"correction":{"timeoutMs":5000,"maxChangeRatio":0.35,"skipUnderChars":4,"maxChunkChars":220},"mode":{"timeoutMs":40,"streamIdleTimeoutMs":40,"streamMaxDurationMs":80,"maxChunkChars":220},"partial":{"minIntervalMs":100,"pollIntervalMs":50,"aheadIntervalMs":750},"continuation":{"spaceWindowMs":30000}}"#,
    )
    .unwrap();
    let failing_llm = ScriptedLlm::new(ScriptedBehavior::Fail(AppError::llm("provider error")));
    let llm_ref = Arc::clone(&failing_llm);

    let (_dir, runtime, hotkeys, injector, history, rx) = start_harness(
        "mode-failures",
        "original dictated phrase",
        short_timeout,
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("de"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    for (index, (behavior, expected_kind)) in [
        (
            ScriptedBehavior::Fail(AppError::llm("upstream failure")),
            ErrorKind::LlmEngine,
        ),
        (ScriptedBehavior::Empty, ErrorKind::LlmEngine),
        (ScriptedBehavior::HangUntilInterrupt, ErrorKind::Timeout),
    ]
    .into_iter()
    .enumerate()
    {
        failing_llm.set_behavior(behavior);
        let base_ms = (index as u64 + 1) * 6;
        toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, base_ms);
        let (error, text) = wait_for(&rx, |event| match event {
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, text, .. }) => {
                Some((error, text))
            }
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => {
                panic!("failed translation must never complete or insert original text")
            }
            _ => None,
        });
        assert_eq!(error.kind, expected_kind);
        assert_eq!(text.as_deref(), Some("original dictated phrase"));
        assert!(injector.take().is_empty());
        let saved = history.snapshot();
        assert_eq!(saved.len(), index + 1);
        let latest = &saved[index];
        assert_eq!(latest.mode_id, ModeId::new(TRANSLATE_MODE_ID));
        assert_eq!(
            latest.transcript.effective_text(),
            "original dictated phrase"
        );
        assert!(
            !latest.inserted,
            "failed translation keeping original text must be marked not inserted"
        );
    }
}

#[test]
fn translate_reports_missing_target_model_unavailable_and_cloud_secret_before_recording() {
    let (_dir, runtime, hotkeys, _injector, _history, rx) = start_harness(
        "mode-not-ready",
        "spoken text",
        PipelineConfig::bundled().unwrap(),
        None,
        Some(Arc::new(EmptySecretStore)),
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: None,
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 1);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 2);
    let reason = wait_for(&rx, |event| match event {
        RuntimeEvent::ModeNotReady { mode, reason, .. } if mode.as_str() == TRANSLATE_MODE_ID => {
            Some(reason)
        }
        RuntimeEvent::Listening(_) => panic!("must not start recording without target language"),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::TargetLanguageMissing);

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("fr"),
        translate_llm: None,
        translate_insert: None,
    }));
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 4);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 5);
    let reason = wait_for(&rx, |event| match event {
        RuntimeEvent::ModeNotReady { mode, reason, .. } if mode.as_str() == TRANSLATE_MODE_ID => {
            Some(reason)
        }
        RuntimeEvent::Listening(_) => panic!("must not start recording without LLM model"),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelMissing);

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("fr"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 6);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 7);
    let (reason, unavailable, detail) = wait_for(&rx, |event| match event {
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            detail,
        } if mode.as_str() == TRANSLATE_MODE_ID => Some((reason, unavailable, detail)),
        RuntimeEvent::Listening(_) => panic!("must not start recording with unavailable LLM"),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelUnavailable);
    assert_eq!(unavailable, Some(LlmUnavailableKind::HelperMissing));
    assert!(
        detail
            .as_deref()
            .is_some_and(|msg| msg.contains("not present")),
        "{detail:?}"
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("fr"),
        translate_llm: Some(CLOUD_LLM_ID),
        translate_insert: None,
    }));
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 8);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 9);
    let error = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        RuntimeEvent::Listening(_) => panic!("must not start recording without cloud LLM secret"),
        _ => None,
    });
    assert_eq!(error.kind, ErrorKind::SecretMissing);
}

#[test]
fn shortcuts_keep_independent_press_readers_and_ignore_other_shortcut_during_recording() {
    let llm = ScriptedLlm::new(ScriptedBehavior::Reply("Bonjour".to_owned()));
    let llm_ref = Arc::clone(&llm);

    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-shortcut-isolation",
        "hello",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::DoubleTapToggle,
        translate_trigger: HotkeyTriggerMode::HoldToTalk,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("fr"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Pressed, 1);
    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Released, 2);

    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 3);
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });

    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Pressed, 4);
    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Released, 5);
    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Pressed, 6);
    hotkeys.press_id(DICTATE_SHORTCUT_ID, ShortcutState::Released, 7);

    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 8);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => {
            panic!("other shortcut must not cancel active translate recording")
        }
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["Bonjour"]);
}

#[test]
fn translate_shortcut_reconnects_once_when_llm_was_unavailable_during_configure() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_ref = Arc::clone(&attempts);
    let llm = ScriptedLlm::new(ScriptedBehavior::Reply("Hola".to_owned()));
    let llm_ref = Arc::clone(&llm);

    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-reconnect-on-shortcut",
        "hello",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            let call = attempts_ref.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                None
            } else {
                Some(Arc::clone(&llm_ref) as Arc<dyn LlmEngine>)
            }
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("es"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 10);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["Hola"]);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}
