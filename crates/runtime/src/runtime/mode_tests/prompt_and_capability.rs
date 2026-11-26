use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::LlmEngine;
use dictation_types::{HotkeyTriggerMode, ModelId, OutputTiming, ShortcutState};
use pipeline::{PipelineConfig, PipelineEvent};

use super::support::{
    CORRECT_ONLY_LLM_ID, DualSetupOptions, ScriptedBehavior, ScriptedLlm, TRANSLATE_MODE_ID,
    TRANSLATE_ONLY_LABELED_LLM_ID, TRANSLATE_SHORTCUT_ID, TRANSLATION_LLM_ID, dual_shortcut_setup,
    start_harness, toggle_shortcut, wait_for,
};
use crate::LlmUnavailableKind;
use crate::runtime::{ModeNotReadyReason, RuntimeEvent};

#[test]
fn translate_forwards_dictionary_template_and_terms_to_mode_llm() {
    let translation_llm = ScriptedLlm::new(ScriptedBehavior::Reply(
        "We deploy VoiceDeck daily.".to_owned(),
    ));
    let t_ref = Arc::clone(&translation_llm);

    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-dictionary-template",
        "我们每天用赛索部署。",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |id| {
            (id.as_str() == TRANSLATION_LLM_ID).then(|| Arc::clone(&t_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    let mut setup = dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("en"),
        translate_llm: Some(TRANSLATION_LLM_ID),
        translate_insert: None,
    });
    setup.terms = vec![
        dictation_types::Term::new(
            dictation_types::TermId::new("1"),
            "VoiceDeck",
            dictation_types::TermKind::ProperNoun,
            None,
        )
        .unwrap()
        .with_aliases(["赛索"]),
    ];
    setup.modes[0].dictionary_template = Some("Dictionary terms: {terms}".to_owned());
    runtime.configure(setup);
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 1);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("translation failed unexpectedly: {error}")
        }
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["We deploy VoiceDeck daily."]);

    let calls = translation_llm.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].messages[0]
            .content
            .ends_with("\n\nDictionary terms: VoiceDeck (赛索)"),
        "expected mode dictionary template in system message: {:?}",
        calls[0].messages[0].content
    );
}

#[test]
fn translation_mode_uses_catalog_language_name_and_blocks_models_without_translate_capability() {
    let translation_llm = ScriptedLlm::new(ScriptedBehavior::Reply(
        "Translated into Japanese.".to_owned(),
    ));
    let t_ref = Arc::clone(&translation_llm);
    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-capabilities-and-language-name",
        "Good morning.",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            Some(Arc::clone(&t_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("ja"),
        translate_llm: Some(CORRECT_ONLY_LLM_ID),
        translate_insert: None,
    }));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 100);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 101);
    let not_ready = wait_for(&rx, |event| match event {
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            ..
        } => Some((mode, reason, unavailable)),
        _ => None,
    });
    assert_eq!(not_ready.0.as_str(), TRANSLATE_MODE_ID);
    assert_eq!(not_ready.1, ModeNotReadyReason::LlmModelUnavailable);
    assert_eq!(not_ready.2, None);
    assert!(translation_llm.calls().is_empty());

    runtime.configure(dual_shortcut_setup(DualSetupOptions {
        dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
        translate_trigger: HotkeyTriggerMode::ToggleOnPress,
        output_timing: OutputTiming::AtTheEnd,
        correction_llm: None,
        correction_prompt: None,
        translate_target: Some("ja"),
        translate_llm: Some(TRANSLATE_ONLY_LABELED_LLM_ID),
        translate_insert: None,
    }));
    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 200);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("translation failed unexpectedly: {error}")
        }
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["Translated into Japanese."]);

    let calls = translation_llm.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].messages[0].content.contains("Japanese (ja)"),
        "expected catalog language name in translation prompt: {:?}",
        calls[0].messages[0].content
    );
}

#[test]
fn unload_llm_blocks_mode_shortcut_reconnect_until_reconfigured() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_ref = Arc::clone(&attempts);
    let llm = ScriptedLlm::new(ScriptedBehavior::Reply("Bonjour.".to_owned()));
    let llm_ref = Arc::clone(&llm);

    let (_dir, runtime, hotkeys, injector, _history, rx) = start_harness(
        "mode-unload-blocks-reconnect",
        "Good morning.",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            attempts_ref.fetch_add(1, Ordering::SeqCst);
            Some(Arc::clone(&llm_ref) as Arc<dyn LlmEngine>)
        })),
        None,
    );

    let cfg = || {
        dual_shortcut_setup(DualSetupOptions {
            dictate_trigger: HotkeyTriggerMode::ToggleOnPress,
            translate_trigger: HotkeyTriggerMode::ToggleOnPress,
            output_timing: OutputTiming::AtTheEnd,
            correction_llm: None,
            correction_prompt: None,
            translate_target: Some("fr"),
            translate_llm: Some(TRANSLATION_LLM_ID),
            translate_insert: None,
        })
    };
    runtime.configure(cfg());
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);

    runtime.unload_llm(&ModelId::new(TRANSLATION_LLM_ID));
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Pressed, 10);
    hotkeys.press_id(TRANSLATE_SHORTCUT_ID, ShortcutState::Released, 11);
    let (reason, unavailable) = wait_for(&rx, |event| match event {
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            ..
        } if mode.as_str() == TRANSLATE_MODE_ID => Some((reason, unavailable)),
        RuntimeEvent::Listening(_) => {
            panic!("mode shortcut must not reconnect an explicitly unloaded model")
        }
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelUnavailable);
    assert_eq!(unavailable, Some(LlmUnavailableKind::ModelNotReady));
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "unload_llm must stop mode shortcut from re-invoking LLM connection"
    );

    runtime.configure(cfg());
    toggle_shortcut(&hotkeys, TRANSLATE_SHORTCUT_ID, &rx, 20);
    let outcome = wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => Some(outcome),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
        _ => None,
    });
    assert!(outcome.mode_applied);
    assert_eq!(injector.take(), ["Bonjour."]);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}
