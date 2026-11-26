mod insertion_support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, PasteRead};
use insertion_support::*;

#[test]
fn failed_offer_restores_the_saved_clipboard_and_fails() {
    let fake = Fake::with(|w| {
        w.contents = image_and_text();
        w.fail_write = true;
    });
    let err = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert_eq!(fake.contents(), image_and_text());
    assert_eq!(fake.steps(), [Step::Read, Step::Restore(image_and_text())]);
}

#[test]
fn unreadable_clipboard_is_pasted_over_but_never_restored_as_empty() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("kept from us");
        w.unreadable = true;
    });
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(
        fake.steps(),
        [Step::Read, Step::Offer("dictated".to_owned()), Step::Paste]
    );
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert!(outcome.diagnostic.unwrap().contains("could not be read"));
}

#[test]
fn failed_paste_over_unreadable_clipboard_does_not_empty_it() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("kept from us");
        w.unreadable = true;
        w.fail_paste = true;
    });
    let err = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap_err();
    assert!(err.message.contains("not put back"), "{}", err.message);
    assert!(
        !fake
            .steps()
            .iter()
            .any(|step| matches!(step, Step::Restore(_)))
    );
    assert_eq!(fake.contents(), text_contents("dictated"));
}

#[test]
fn partly_unreadable_clipboard_restores_readable_formats_and_reports_diagnostic() {
    let fake = Fake::with(|w| {
        w.contents = image_and_text();
        w.partly_unreadable = true;
    });
    let outcome = fake
        .inserter()
        .insert("dictated", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(fake.contents(), image_and_text());
    assert_eq!(fake.steps().last(), Some(&Step::Restore(image_and_text())));
    assert!(outcome.clipboard_restored);
    assert!(outcome.diagnostic.unwrap().contains("could not be read"));
}

#[test]
fn concurrent_pastes_each_restore_the_original_clipboard() {
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.paste_takes = Duration::from_millis(50);
    });
    let inserter = Arc::new(fake.inserter());
    let pastes: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|text| {
            let inserter = Arc::clone(&inserter);
            std::thread::spawn(move || {
                inserter
                    .insert(text, InsertMethod::PasteWithClipboardRestore)
                    .unwrap()
            })
        })
        .collect();
    for paste in pastes {
        assert!(paste.join().unwrap().clipboard_restored);
    }
    assert_eq!(fake.contents(), text_contents("before"));
    let restored: Vec<_> = fake
        .steps()
        .into_iter()
        .filter_map(|step| match step {
            Step::Restore(contents) => Some(contents),
            _ => None,
        })
        .collect();
    assert_eq!(restored, [text_contents("before"), text_contents("before")]);
}

#[test]
fn read_paste_ends_quiet_wait_immediately_when_next_paste_arrives() {
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let quiet_ms = 3_000;
    let inserter = Arc::new(fake.inserter_with(tuning(quiet_ms, 5_000, 1)));
    let first = {
        let inserter = Arc::clone(&inserter);
        std::thread::spawn(move || {
            let outcome = inserter
                .insert("first", InsertMethod::PasteWithClipboardRestore)
                .unwrap();
            (outcome, Instant::now())
        })
    };
    while !fake.steps().contains(&Step::Paste) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let second_started = Instant::now();
    let second = inserter
        .insert("second", InsertMethod::PasteKeepingText)
        .unwrap();
    let (first, first_done) = first.join().unwrap();

    let held_back = first_done.saturating_duration_since(second_started);
    assert!(
        held_back < Duration::from_millis(quiet_ms / 2),
        "{held_back:?}"
    );
    assert!(first.clipboard_restored);
    assert_eq!(first.paste_read, Some(PasteRead::Read));
    assert_eq!(first.diagnostic, None);
    assert_eq!(second.paste_read, None);
    assert_eq!(second.diagnostic, None);
    assert_eq!(fake.contents(), text_contents("second"));
    let steps = fake.steps();
    let restored = steps
        .iter()
        .position(|step| *step == Step::Restore(text_contents("before")))
        .expect("the first paste restored the clipboard");
    let written = steps
        .iter()
        .position(|step| matches!(step, Step::Write { text, .. } if text == "second"))
        .expect("the second paste wrote its text");
    assert!(restored < written);
}

#[test]
fn unread_paste_holds_next_paste_until_read_arrives() {
    let read_after_ms = 250;
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
        w.later_reads_ms = vec![read_after_ms];
    });
    let inserter = Arc::new(fake.inserter_with(tuning(2_000, 5_000, 1)));
    let first = {
        let inserter = Arc::clone(&inserter);
        std::thread::spawn(move || {
            inserter
                .insert("first", InsertMethod::PasteWithClipboardRestore)
                .unwrap()
        })
    };
    while !fake.steps().contains(&Step::Paste) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let first_pasted = fake.0.lock().unwrap().pasted_at.expect("pasted");
    inserter
        .insert("second", InsertMethod::PasteKeepingText)
        .unwrap();
    let first = first.join().unwrap();

    let waited = fake.0.lock().unwrap().restored_at.expect("restored") - first_pasted;
    assert!(waited >= Duration::from_millis(read_after_ms), "{waited:?}");
    assert!(waited < Duration::from_millis(1_500), "{waited:?}");
    assert_eq!(first.paste_read, Some(PasteRead::Read));
    assert_eq!(fake.contents(), text_contents("second"));
}

#[test]
fn queued_pastes_execute_in_fifo_order() {
    let fake = Fake::with(|w| w.paste_takes = Duration::from_millis(400));
    let inserter = Arc::new(fake.inserter());
    let texts: Vec<String> = (0..4).map(|n| format!("part {n}")).collect();
    let pastes: Vec<_> = texts
        .iter()
        .map(|text| {
            let inserter = Arc::clone(&inserter);
            let text = text.clone();
            let paste = std::thread::spawn(move || {
                inserter
                    .insert(&text, InsertMethod::PasteKeepingText)
                    .unwrap();
            });
            std::thread::sleep(Duration::from_millis(80));
            paste
        })
        .collect();
    for paste in pastes {
        paste.join().unwrap();
    }
    let written: Vec<String> = fake
        .steps()
        .into_iter()
        .filter_map(|step| match step {
            Step::Write { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(written, texts);
}

#[test]
fn snapshot_timeout_falls_back_to_copy_only_without_pasting() {
    let fake = Fake::with(|w| {
        w.contents = image_and_text();
        w.timeout_snapshot = true;
        w.elevated_blocked = true;
    });
    let outcome = fake
        .inserter()
        .insert("dictated text", InsertMethod::PasteWithClipboardRestore)
        .unwrap();

    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert_eq!(outcome.warning, Some(InjectionWarning::ElevatedAdminWindow));
    assert!(
        outcome
            .diagnostic
            .as_deref()
            .is_some_and(|d| d.contains("timed out")),
        "{:?}",
        outcome.diagnostic
    );
    assert_eq!(
        fake.steps(),
        vec![
            Step::Read,
            Step::Write {
                text: "dictated text".to_owned(),
                transient: false,
            }
        ]
    );
    assert_eq!(fake.contents(), text_contents("dictated text"));
    assert!(fake.paste_shortcuts().is_empty());
}
