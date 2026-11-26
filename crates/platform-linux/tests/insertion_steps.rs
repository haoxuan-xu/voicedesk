mod insertion_support;

use std::time::Duration;

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, PasteRead};
use insertion_support::*;
use platform_linux::ClipboardContents;

#[test]
fn pasting_saves_the_clipboard_offers_transient_text_then_restores_all_safe_targets() {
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
        .inserter_with(tuning(0, 30, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.paste_read, Some(PasteRead::Unread));
    assert_eq!(outcome.diagnostic, None);

    let taken = Fake::with(|w| w.read_before_keys = true);
    let outcome = taken
        .inserter_with(tuning(0, 30, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.paste_read, Some(PasteRead::TakenBeforeKeys));
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn methods_that_do_not_watch_the_clipboard_report_no_paste_read() {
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
fn an_empty_clipboard_is_restored_empty() {
    let fake = Fake::default();
    fake.inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(fake.contents(), ClipboardContents::empty());
}

#[test]
fn a_clipboard_changed_by_another_client_while_pasting_is_left_alone() {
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
fn a_failed_paste_restores_the_clipboard_and_returns_error() {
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
fn a_paste_whose_restore_fails_still_succeeds_with_diagnostic() {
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
fn simulated_typing_leaves_clipboard_untouched_and_preserves_newlines() {
    let text = "Grüße, 你好世界！\nline 2 😀";
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let outcome = fake
        .inserter()
        .insert(text, InsertMethod::SimulatedTyping)
        .unwrap();
    assert_eq!(fake.steps(), [Step::Type(text.to_owned())]);
    assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
    assert!(!outcome.clipboard_restored);
    assert_eq!(fake.contents(), text_contents("before"));
}

#[test]
fn keyboard_grab_warning_is_reported_without_blocking_insertion() {
    let fake = Fake::default();
    assert_eq!(fake.inserter().check_injection_warning(), None);
    for method in InsertMethod::ALL {
        assert_eq!(
            fake.inserter().insert("text", method).unwrap().warning,
            None
        );
    }

    fake.0.lock().unwrap().grabbed = true;
    assert_eq!(
        fake.inserter().check_injection_warning(),
        Some(InjectionWarning::SecureInputActive)
    );
    for method in [
        InsertMethod::PasteWithClipboardRestore,
        InsertMethod::PasteKeepingText,
        InsertMethod::SimulatedTyping,
    ] {
        let grabbed = Fake::with(|w| w.grabbed = true);
        let outcome = grabbed.inserter().insert("text", method).unwrap();
        assert_eq!(
            outcome.warning,
            Some(InjectionWarning::SecureInputActive),
            "{method}"
        );
        assert!(
            grabbed
                .steps()
                .iter()
                .any(|step| matches!(step, Step::Paste | Step::Type(_))),
            "{method}"
        );
    }
}

#[test]
fn copy_only_and_paste_keeping_text_leave_text_on_clipboard() {
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(
        fake.steps(),
        [Step::Write {
            text: "dictated".to_owned(),
            transient: false
        }]
    );
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(!outcome.clipboard_restored);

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
                transient: false
            },
            Step::Paste,
        ]
    );
    assert_eq!(fake.contents(), text_contents("Olá, мир, 世界"));
    assert_eq!(outcome.method_used, InsertMethod::PasteKeepingText);
    assert!(!outcome.clipboard_restored);
}

#[test]
fn copy_fallback_records_diagnostic_and_warning_after_unread_paste() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
        w.grabbed = true;
    });
    let inserter = fake.inserter_with(tuning(0, 30, 0));
    let first = inserter
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(first.paste_read, Some(PasteRead::Unread));
    assert!(first.clipboard_restored);
    assert_eq!(fake.contents(), text_contents("before"));

    let fallback = inserter
        .copy_fallback(
            "dictated",
            "nothing took the pasted text",
            inserter.check_injection_warning(),
        )
        .unwrap();
    assert_eq!(fallback.method_used, InsertMethod::CopyOnly);
    assert!(fallback.fallback_to_clipboard);
    assert_eq!(fallback.warning, Some(InjectionWarning::SecureInputActive));
    assert_eq!(
        fallback.diagnostic.as_deref(),
        Some("nothing took the pasted text")
    );
    assert_eq!(fake.contents(), text_contents("dictated"));
}

fn restored_after(fake: &Fake) -> Duration {
    let world = fake.0.lock().unwrap();
    world.restored_at.expect("put back") - world.pasted_at.expect("keys sent")
}

#[test]
fn restore_waits_for_quiet_period_and_caps_at_longest_wait() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.later_reads_ms = vec![80, 160];
    });
    let outcome = fake
        .inserter_with(tuning(200, 5_000, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(
        waited >= Duration::from_millis(340),
        "waited only {waited:?}"
    );
    assert!(waited < Duration::from_millis(2_500), "waited {waited:?}");
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));

    let capped = Fake::with(|w| w.later_reads_ms = (1..30).map(|n| n * 10).collect());
    capped
        .inserter_with(tuning(100, 120, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&capped);
    assert!(
        waited >= Duration::from_millis(120),
        "waited only {waited:?}"
    );
    assert!(waited < Duration::from_millis(400), "waited {waited:?}");
}

#[test]
fn failed_paste_uses_short_wait_and_set_tuning_applies_to_next_paste() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.fail_paste = true;
    });
    let err = fake
        .inserter_with(tuning(0, 5_000, 80))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(75), "{waited:?}");
    assert!(waited < Duration::from_millis(2_000), "{waited:?}");
    assert_eq!(fake.contents(), text_contents("before"));

    let fake = Fake::with(|w| w.nobody_reads = true);
    let inserter = fake.inserter_with(tuning(0, 5_000, 0));
    inserter.set_tuning(tuning(0, 80, 0));
    inserter
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    let waited = restored_after(&fake);
    assert!(waited >= Duration::from_millis(75), "{waited:?}");
    assert!(waited < Duration::from_millis(2_000), "{waited:?}");
}

#[test]
fn clipboard_replaced_during_wait_ends_immediately_and_silent_ownership_loss_skips_restore() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
        w.replaced_after_ms = Some(30);
    });
    let started = std::time::Instant::now();
    let outcome = fake
        .inserter_with(tuning(0, 5_000, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(2_000));
    assert_eq!(fake.contents(), text_contents("copied by the user"));
    assert!(!outcome.clipboard_restored);
    assert!(
        !fake
            .steps()
            .iter()
            .any(|step| matches!(step, Step::Restore(_)))
    );

    let silent = Fake::with(|w| {
        w.contents = text_contents("before");
        w.later_reads_ms = vec![20];
        w.owner_lost_silently_after_ms = Some(40);
    });
    let outcome = silent
        .inserter_with(tuning(120, 5_000, 0))
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!outcome.clipboard_restored);
    assert!(
        !silent
            .steps()
            .iter()
            .any(|step| matches!(step, Step::Restore(_)))
    );
}

#[test]
fn paste_shortcut_selection_forwards_and_updates_across_paste_methods() {
    use dictation_types::PasteShortcut;

    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let inserter = fake.inserter_with_shortcut(tuning(0, 100, 0), PasteShortcut::CtrlShiftV);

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
