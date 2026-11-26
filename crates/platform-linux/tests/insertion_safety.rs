mod insertion_support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InsertMethod, PasteRead};
use insertion_support::*;

#[test]
fn a_failed_offer_restores_the_saved_clipboard_and_fails() {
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
    assert_eq!(
        fake.steps(),
        [Step::Read, Step::Restore(image_and_text())],
        "nothing was pasted"
    );
}

#[test]
fn an_unreadable_clipboard_is_never_overwritten_with_empty_contents() {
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
fn a_failed_paste_over_an_unreadable_clipboard_does_not_empty_it() {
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
fn a_partial_clipboard_restores_safe_entries_with_diagnostic() {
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
fn two_concurrent_pastes_each_restore_the_original_clipboard() {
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
fn a_read_paste_ends_quiet_wait_immediately_when_another_paste_queues() {
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let quiet_ms = 3_000;
    let inserter = Arc::new(fake.inserter_with(tuning(quiet_ms, 5_000, 0)));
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
    assert_eq!(second.paste_read, None);
    assert_eq!(fake.contents(), text_contents("second"));
}

#[test]
fn an_unread_paste_keeps_the_next_one_waiting_until_read() {
    let read_after_ms = 250;
    let fake = Fake::with(|w| {
        w.contents = text_contents("before");
        w.nobody_reads = true;
        w.later_reads_ms = vec![read_after_ms];
    });
    let inserter = Arc::new(fake.inserter_with(tuning(2_000, 5_000, 0)));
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
    let first_pasted = fake.0.lock().unwrap().pasted_at.expect("keys sent");
    inserter
        .insert("second", InsertMethod::PasteKeepingText)
        .unwrap();
    let first = first.join().unwrap();

    let waited = fake.0.lock().unwrap().restored_at.expect("put back") - first_pasted;
    assert!(
        waited >= Duration::from_millis(read_after_ms - 10),
        "{waited:?}"
    );
    assert!(waited < Duration::from_millis(1_500), "{waited:?}");
    assert_eq!(first.paste_read, Some(PasteRead::Read));
    assert_eq!(fake.contents(), text_contents("second"));
}

#[test]
fn pastes_execute_in_fifo_order() {
    let fake = Fake::with(|w| w.paste_takes = Duration::from_millis(200));
    let inserter = Arc::new(fake.inserter());
    let texts: Vec<String> = (0..4).map(|n| format!("part {n}")).collect();
    let pastes: Vec<_> = texts
        .iter()
        .map(|text| {
            let inserter = Arc::clone(&inserter);
            let text = text.clone();
            let handle = std::thread::spawn(move || {
                inserter
                    .insert(&text, InsertMethod::PasteKeepingText)
                    .unwrap();
            });
            std::thread::sleep(Duration::from_millis(60));
            handle
        })
        .collect();
    for handle in pastes {
        handle.join().unwrap();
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
