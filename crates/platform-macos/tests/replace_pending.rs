mod insertion_support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, PermissionKind};
use insertion_support::*;
use platform_macos::insertion::MAX_TYPED_UNITS;
use unicode_segmentation::UnicodeSegmentation;

/// Simulates a target text field whose backspace deletes one extended grapheme cluster.
fn apply_steps(screen: &str, steps: &[Step]) -> String {
    let mut text = screen.to_owned();
    for step in steps {
        match step {
            Step::Backspace => {
                let mut clusters: Vec<&str> = text.graphemes(true).collect();
                clusters.pop().expect("backspace on empty buffer");
                text = clusters.concat();
            }
            Step::Type(chunk) => text.push_str(chunk),
            other => panic!("replace_pending must only backspace or type, got {other:?}"),
        }
    }
    text
}

#[test]
fn replace_pending_sends_minimal_backspaces_then_typed_suffix_without_touching_clipboard() {
    let fake = Fake::with(|w| w.contents = text_contents("before"));
    let outcome = fake
        .inserter()
        .replace_pending("你好时候", "你好世界")
        .unwrap();

    assert_eq!(
        fake.steps(),
        [
            Step::Backspace,
            Step::Backspace,
            Step::Type("世界".to_owned()),
        ]
    );
    assert_eq!(apply_steps("你好时候", &fake.steps()), "你好世界");
    assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert!(!outcome.fallback_to_clipboard);
    assert_eq!(outcome.warning, None);
    assert_eq!(outcome.diagnostic, None);
    assert_eq!(fake.contents(), text_contents("before"));
}

#[test]
fn replace_pending_handles_extensions_deletions_empty_and_unchanged_inputs() {
    let fake = Fake::default();
    fake.inserter()
        .replace_pending("hello", "hello world")
        .unwrap();
    assert_eq!(fake.steps(), [Step::Type(" world".to_owned())]);

    let fake = Fake::default();
    fake.inserter().replace_pending("", "你好").unwrap();
    assert_eq!(fake.steps(), [Step::Type("你好".to_owned())]);

    let fake = Fake::default();
    fake.inserter()
        .replace_pending("a👨‍👩‍👧‍👦e\u{0301}\n", "")
        .unwrap();
    assert_eq!(fake.steps(), vec![Step::Backspace; 4]);

    let fake = Fake::default();
    fake.inserter().replace_pending("abc", "xy").unwrap();
    assert_eq!(
        fake.steps(),
        [
            Step::Backspace,
            Step::Backspace,
            Step::Backspace,
            Step::Type("xy".to_owned()),
        ]
    );

    for (prev, next) in [("", ""), ("same 👋🏽", "same 👋🏽")] {
        let fake = Fake::with(|w| w.contents = text_contents("kept"));
        let outcome = fake.inserter().replace_pending(prev, next).unwrap();
        assert_eq!(fake.steps(), [], "prev={prev:?} next={next:?}");
        assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
        assert_eq!(fake.contents(), text_contents("kept"));
    }
}

#[test]
fn streaming_partial_updates_only_rewrite_uncommitted_tail_and_never_delete_stable_text() {
    let updates: &[(&str, &str)] = &[
        ("", "你"),
        ("", "你好世"),
        ("你好", "时候"),
        ("你好", "世界 👨\u{200D}👩\u{200D}👧\u{200D}👦"),
        ("你好世界 ", "cafe\u{0301}"),
        ("你好世界 ", "café\nline 2"),
        ("你好世界 café\nline 2", ""),
    ];

    let fake = Fake::default();
    let inserter = fake.inserter();
    let mut screen = String::new();
    let mut committed = String::new();
    let mut shown_tail = String::new();

    for &(stable, pending) in updates {
        let before_len = fake.steps().len();
        let newly_committed = stable.strip_prefix(&committed).expect("stable only grows");
        let next_tail = format!("{newly_committed}{pending}");

        inserter.replace_pending(&shown_tail, &next_tail).unwrap();

        let new_steps = &fake.steps()[before_len..];
        let backspaces = new_steps
            .iter()
            .filter(|step| matches!(step, Step::Backspace))
            .count();
        assert!(
            backspaces <= shown_tail.graphemes(true).count(),
            "backspaced {backspaces} times when only {} pending clusters existed",
            shown_tail.graphemes(true).count()
        );

        screen = apply_steps(&screen, new_steps);
        assert_eq!(screen, format!("{stable}{pending}"));
        assert!(screen.starts_with(stable));

        committed = stable.to_owned();
        shown_tail = pending.to_owned();
    }

    assert_eq!(screen, "你好世界 café\nline 2");
}

#[test]
fn without_permission_replace_pending_fails_before_touching_anything() {
    for (prev, next) in [("old", "new"), ("same", "same"), ("", "")] {
        let fake = Fake::with(|w| {
            w.contents = text_contents("before");
            w.keys_dropped = true;
        });
        let err = fake.inserter().replace_pending(prev, next).unwrap_err();
        assert_eq!(
            err.kind,
            ErrorKind::PermissionDenied(Some(PermissionKind::Accessibility)),
            "prev={prev:?} next={next:?}"
        );
        assert_eq!(fake.steps(), []);
        assert_eq!(fake.contents(), text_contents("before"));
    }
}

#[test]
fn secure_input_reports_warning_while_still_replacing_text() {
    let fake = Fake::with(|w| w.secure = true);
    let outcome = fake.inserter().replace_pending("ab", "ac").unwrap();
    assert_eq!(outcome.warning, Some(InjectionWarning::SecureInputActive));
    assert_eq!(fake.steps(), [Step::Backspace, Step::Type("c".to_owned())]);

    let no_op = Fake::with(|w| w.secure = true);
    let outcome = no_op.inserter().replace_pending("ok", "ok").unwrap();
    assert_eq!(outcome.warning, Some(InjectionWarning::SecureInputActive));
    assert_eq!(no_op.steps(), []);
}

#[test]
fn replace_pending_stops_immediately_when_backspace_or_typing_fails() {
    let fake = Fake::with(|w| w.fail_backspace_after = Some(1));
    let err = fake.inserter().replace_pending("abc", "xyz").unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert_eq!(fake.steps(), [Step::Backspace]);

    let fake = Fake::with(|w| w.fail_typing_after = Some(1));
    let long = "a".repeat(MAX_TYPED_UNITS * 2);
    let err = fake.inserter().replace_pending("x", &long).unwrap_err();
    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert_eq!(
        fake.steps(),
        [Step::Backspace, Step::Type("a".repeat(MAX_TYPED_UNITS))]
    );
}

#[test]
fn grapheme_clusters_are_kept_whole_across_the_typed_event_unit_limit() {
    let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦";
    let text = format!("{}{family}!", "a".repeat(15));
    let fake = Fake::default();
    fake.inserter().replace_pending("", &text).unwrap();
    assert_eq!(
        fake.steps(),
        [Step::Type("a".repeat(15)), Step::Type(format!("{family}!")),]
    );

    let accented = format!("{}e\u{0301}", "b".repeat(19));
    let fake = Fake::default();
    fake.inserter().replace_pending("", &accented).unwrap();
    assert_eq!(
        fake.steps(),
        [
            Step::Type("b".repeat(19)),
            Step::Type("e\u{0301}".to_owned()),
        ]
    );

    let oversized = format!("e{}", "\u{0301}".repeat(MAX_TYPED_UNITS + 5));
    let fake = Fake::default();
    fake.inserter().replace_pending("", &oversized).unwrap();
    let typed: String = fake
        .steps()
        .into_iter()
        .map(|step| match step {
            Step::Type(chunk) => chunk,
            other => panic!("unexpected step: {other:?}"),
        })
        .collect();
    assert_eq!(typed, oversized);
    assert!(fake.steps().len() >= 2);
}

#[test]
fn replace_key_interval_pauses_only_between_consecutive_key_events() {
    let fake = Fake::default();
    let long_interval_inserter = fake.inserter_with(tuning_with_replace_interval(2_000));
    let started = Instant::now();
    long_interval_inserter
        .replace_pending("same", "same")
        .unwrap();
    long_interval_inserter.replace_pending("", "hi").unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "single-action and empty edits must not wait: {:?}",
        started.elapsed()
    );

    let fake = Fake::default();
    let inserter = fake.inserter_with(tuning_with_replace_interval(30));
    let started = Instant::now();
    inserter.replace_pending("ab", "cd").unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(55), "waited {elapsed:?}");
    let times = fake.0.lock().unwrap().key_times.clone();
    assert_eq!(times.len(), 3);
    assert!(times[1] - times[0] >= Duration::from_millis(25));
    assert!(times[2] - times[1] >= Duration::from_millis(25));

    long_interval_inserter.set_tuning(tuning_with_replace_interval(0));
    let started = Instant::now();
    long_interval_inserter.replace_pending("cd", "ef").unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "zero interval waited {:?}",
        started.elapsed()
    );
}

#[test]
fn replace_pending_can_run_on_the_main_thread() {
    let fake = Fake::with(|w| w.caller_is_main = true);
    fake.inserter().replace_pending("hi", "hello").unwrap();
    assert_eq!(
        fake.steps(),
        [Step::Backspace, Step::Type("ello".to_owned())]
    );
}

#[test]
fn concurrent_replace_pending_calls_do_not_interleave_key_events() {
    let fake = Fake::with(|w| w.key_takes = Duration::from_millis(15));
    let inserter = Arc::new(fake.inserter());

    let first = {
        let inserter = Arc::clone(&inserter);
        std::thread::spawn(move || inserter.replace_pending("aa", "11").unwrap())
    };
    let second = {
        let inserter = Arc::clone(&inserter);
        std::thread::spawn(move || inserter.replace_pending("bb", "22").unwrap())
    };
    first.join().unwrap();
    second.join().unwrap();

    let steps = fake.steps();
    let first_then_second = [
        Step::Backspace,
        Step::Backspace,
        Step::Type("11".to_owned()),
        Step::Backspace,
        Step::Backspace,
        Step::Type("22".to_owned()),
    ];
    let second_then_first = [
        Step::Backspace,
        Step::Backspace,
        Step::Type("22".to_owned()),
        Step::Backspace,
        Step::Backspace,
        Step::Type("11".to_owned()),
    ];
    assert!(
        steps == first_then_second || steps == second_then_first,
        "key events interleaved across concurrent calls: {steps:?}"
    );
}
