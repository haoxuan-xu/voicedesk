mod insertion_support;

use std::time::Duration;

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, PasteRead};
use insertion_support::*;
use platform_windows::ClipboardContents;

#[test]
fn pasting_saves_the_clipboard_offers_delayed_text_pastes_then_restores() {
    let fake = Fake::with(|w| w.contents = image_and_text());
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(
        fake.steps(),
        [
            Step::Read,
            Step::Offer("dictated".to_owned()),
            Step::Paste,
            Step::Restore(image_and_text()),
        ]
    );
    assert_eq!(fake.contents(), image_and_text());
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert!(!outcome.fallback_to_clipboard);
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn paste_reports_unread_and_taken_before_keys() {
    let unread = Fake::with(|w| w.nobody_reads = true);
    let outcome = unread
        .inserter_with(tuning(1, 30, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.paste_read, Some(PasteRead::Unread));
    assert_eq!(outcome.diagnostic, None);

    let taken = Fake::with(|w| w.read_before_keys = true);
    let outcome = taken
        .inserter_with(tuning(1, 30, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.paste_read, Some(PasteRead::TakenBeforeKeys));
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn methods_without_delayed_rendering_report_no_paste_read() {
    for method in [
        InsertMethod::PasteKeepingText,
        InsertMethod::SimulatedTyping,
        InsertMethod::CopyOnly,
    ] {
        let outcome = Fake::default()
            .inserter()
            .insert("dictated", method)
            .unwrap();
        assert_eq!(outcome.paste_read, None, "{method}");
    }
}

#[test]
fn empty_clipboard_is_restored_empty() {
    let fake = Fake::default();
    fake.inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(fake.contents(), ClipboardContents::default());
}

#[test]
fn clipboard_replaced_by_another_app_while_pasting_is_left_alone() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.other_writer = true;
    });
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(fake.contents(), text_contents("copied by the user"));
    assert!(!outcome.clipboard_restored);
    assert!(outcome.diagnostic.unwrap().contains("left as it is"));
}

#[test]
fn failed_paste_restores_the_clipboard_and_fails() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.fail_paste = true;
    });
    let err = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert_eq!(fake.contents(), text_contents("before"));
}

#[test]
fn restore_failure_still_succeeds_paste_and_reports_diagnostic() {
    let fake = Fake::with(|w| w.fail_restore = true);
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!outcome.clipboard_restored);
    assert!(
        outcome
            .diagnostic
            .unwrap()
            .contains("the clipboard is locked")
    );
}

#[test]
fn simulated_typing_sends_multilingual_text_in_chunks_without_touching_clipboard() {
    for text in [
        "Grüße, 你好世界！🎙️ مرحبا — this sentence spans multiple UTF-16 batches.",
        "x😀😀😀😀😀😀😀😀😀😀",
    ] {
        let fake = Fake::with(|w| w.contents = text_contents("before"));
        let outcome = fake
            .inserter()
            .insert(text, InsertMethod::SimulatedTyping)
            .unwrap();
        let steps = fake.steps();
        let typed: String = steps
            .iter()
            .map(|step| match step {
                Step::Type(chunk) => chunk.as_str(),
                other => panic!("typing touched the clipboard: {other:?}"),
            })
            .collect();
        assert_eq!(typed, text);
        assert!(steps.len() > 1);
        assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
        assert!(!outcome.clipboard_restored);
        assert_eq!(fake.contents(), text_contents("before"));
    }
}

#[test]
fn simulated_typing_stops_at_the_first_failing_batch() {
    let fake = Fake::with(|w| w.fail_typing_after = Some(1));
    let text = "a".repeat(60);
    assert!(
        fake.inserter()
            .insert(&text, InsertMethod::SimulatedTyping)
            .is_err()
    );
    assert_eq!(fake.steps().len(), 1);
}

#[test]
fn elevated_admin_window_raises_warning_while_still_attempting_insertion() {
    let fake = Fake::default();
    assert_eq!(fake.inserter().check_injection_warning(), None);
    for method in InsertMethod::ALL {
        assert_eq!(
            fake.inserter().insert("text", method).unwrap().warning,
            None
        );
    }

    fake.0.lock().unwrap().elevated_blocked = true;
    assert_eq!(
        fake.inserter().check_injection_warning(),
        Some(InjectionWarning::ElevatedAdminWindow)
    );
    for method in [
        InsertMethod::PasteWithClipboardRestore,
        InsertMethod::PasteKeepingText,
        InsertMethod::SimulatedTyping,
    ] {
        let elevated = Fake::with(|w| w.elevated_blocked = true);
        let outcome = elevated.inserter().insert("text", method).unwrap();
        assert_eq!(
            outcome.warning,
            Some(InjectionWarning::ElevatedAdminWindow),
            "{method}"
        );
        assert!(
            elevated
                .steps()
                .iter()
                .any(|step| matches!(step, Step::Paste | Step::Type(_))),
            "{method}"
        );
    }

    let elevated = Fake::with(|w| w.elevated_blocked = true);
    let outcome = elevated
        .inserter()
        .insert("text", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(outcome.warning, None);
}

#[test]
fn copying_only_writes_non_transient_text() {
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(
        fake.steps(),
        [Step::Write {
            text: "dictated".to_owned(),
            transient: false,
        }]
    );
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(!outcome.clipboard_restored);
}

#[test]
fn paste_keeping_text_writes_for_keeps_and_never_restores() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
    });
    let outcome = fake
        .inserter()
        .insert("Olá, мир, 世界", InsertMethod::PasteKeepingText)
        .unwrap();
    assert_eq!(
        fake.steps(),
        [
            Step::Write {
                text: "Olá, мир, 世界".to_owned(),
                transient: false,
            },
            Step::Paste,
        ]
    );
    assert_eq!(fake.contents(), text_contents("Olá, мир, 世界"));
    assert_eq!(outcome.method_used, InsertMethod::PasteKeepingText);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn failed_paste_keeping_text_leaves_dictated_text_on_clipboard() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.fail_paste = true;
    });
    let err = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteKeepingText)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert_eq!(fake.contents(), text_contents("dictated"));
}

#[test]
fn updated_tuning_applies_to_next_paste_and_clipboard_retry() {
    let fake = Fake::with(|w| w.nobody_reads = true);
    let inserter = fake.inserter_with(tuning(1, 5_000, 1));
    let mut next = tuning(1, 90, 1);
    next.clipboard_open_attempts = 4;
    next.clipboard_open_retry_interval_ms = 25;
    next.clipboard_read_timeout_ms = 750;
    inserter.set_tuning(next);
    assert_eq!(fake.0.lock().unwrap().open_retry, (4, 25));
    assert_eq!(fake.0.lock().unwrap().read_timeout_ms, 750);

    inserter
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(90), "{waited:?}");
    assert!(waited < Duration::from_millis(2_000), "{waited:?}");
}

fn restored_after(fake: &Fake) -> Duration {
    let world = fake.0.lock().unwrap();
    world.restored_at.expect("restored") - world.pasted_at.expect("pasted")
}

#[test]
fn clipboard_is_restored_after_quiet_period_following_reads() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.later_reads_ms = vec![100, 200];
    });
    let outcome = fake
        .inserter_with(tuning(300, 5_000, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(500), "waited {waited:?}");
    assert!(waited < Duration::from_millis(3_000), "waited {waited:?}");
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.diagnostic, None);
    assert_eq!(fake.contents(), text_contents("before"));
}

#[test]
fn reads_never_hold_clipboard_past_unread_timeout() {
    let fake = Fake::with(|w| w.later_reads_ms = (1..40).map(|n| n * 10).collect());
    fake.inserter_with(tuning(100, 120, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(120), "waited {waited:?}");
    assert!(waited < Duration::from_millis(300), "waited {waited:?}");
}

#[test]
fn unread_paste_restores_after_timeout_and_reports_unread() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
    });
    let outcome = fake
        .inserter_with(tuning(1, 150, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(150), "waited {waited:?}");
    assert_eq!(fake.contents(), text_contents("before"));
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Unread));
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn failed_paste_keys_wait_for_short_failed_paste_timeout_before_restore() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.fail_paste = true;
    });
    let err = fake
        .inserter_with(tuning(1, 5_000, 80))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(80), "waited {waited:?}");
    assert!(waited < Duration::from_millis(2_000), "waited {waited:?}");
    assert_eq!(fake.contents(), text_contents("before"));
}

#[test]
fn clipboard_taken_by_another_app_during_wait_ends_wait_immediately() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
        w.replaced_after_ms = Some(30);
    });
    let started = std::time::Instant::now();
    let outcome = fake
        .inserter_with(tuning(1, 5_000, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(2_000));
    assert_eq!(fake.contents(), text_contents("copied by the user"));
    assert!(
        !fake
            .steps()
            .iter()
            .any(|step| matches!(step, Step::Restore(_)))
    );
    assert!(!outcome.clipboard_restored);
    assert!(outcome.diagnostic.unwrap().contains("left as it is"));
}

#[test]
fn ownership_check_on_restore_leaves_clipboard_alone_even_without_destroy_notification() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.later_reads_ms = vec![20];
        w.owner_lost_silently_after_ms = Some(40);
    });
    let outcome = fake
        .inserter_with(tuning(150, 5_000, 1))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!outcome.clipboard_restored);
    assert_eq!(fake.contents(), text_contents("taken without notification"));
    assert!(
        !fake
            .steps()
            .iter()
            .any(|step| matches!(step, Step::Restore(_)))
    );
}

#[test]
fn paste_shortcut_selection_forwards_and_updates_across_paste_methods() {
    use dictation_types::PasteShortcut;

    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let inserter = fake.inserter_with_shortcut(tuning(1, 50, 1), PasteShortcut::CtrlShiftV);

    let first = inserter
        .insert("one", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(first.clipboard_restored);
    assert_eq!(first.paste_read, Some(PasteRead::Read));

    inserter.set_paste_shortcut(PasteShortcut::ShiftInsert);
    inserter
        .insert("two", InsertMethod::PasteKeepingText)
        .unwrap();

    inserter.set_paste_shortcut(PasteShortcut::Standard);
    inserter
        .insert("three", InsertMethod::PasteWithClipboardRestore)
        .unwrap();

    assert_eq!(
        fake.paste_shortcuts(),
        [
            PasteShortcut::CtrlShiftV,
            PasteShortcut::ShiftInsert,
            PasteShortcut::Standard,
        ]
    );
}
