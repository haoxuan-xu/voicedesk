mod insertion_support;

use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{InjectionWarning, InsertMethod, PasteRead};
use insertion_support::{Fake, Step, image_and_text, text_contents};
use platform_macos::PlatformConfig;

#[test]
fn paste_copies_immediately_without_waiting_when_foreground_is_self() {
    let fake = Fake::with(|world| {
        world.contents = image_and_text();
        world.foreground_is_self = true;
        world.nobody_reads = true;
    });
    let bundled = PlatformConfig::bundled().unwrap().insertion;
    let inserter = fake.inserter_with(bundled);

    let started = Instant::now();
    let outcome = inserter
        .insert("dictated text", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "must not wait for unread paste timeout when foreground is self"
    );

    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert!(outcome.diagnostic.is_some());
    assert_eq!(
        fake.steps(),
        vec![Step::Write {
            text: "dictated text".to_owned(),
            transient: false,
        }]
    );
    assert_eq!(fake.contents(), text_contents("dictated text"));
    assert!(fake.paste_shortcuts().is_empty());
}

#[test]
fn paste_keeping_text_and_typing_copy_directly_when_foreground_is_self() {
    for method in [
        InsertMethod::PasteKeepingText,
        InsertMethod::SimulatedTyping,
    ] {
        let fake = Fake::with(|world| {
            world.foreground_is_self = true;
            world.keys_dropped = true;
            world.secure = true;
        });
        let outcome = fake.inserter().insert("dictated", method).unwrap();
        assert_eq!(outcome.method_used, InsertMethod::CopyOnly, "{method:?}");
        assert!(outcome.fallback_to_clipboard, "{method:?}");
        assert!(!outcome.clipboard_restored, "{method:?}");
        assert_eq!(outcome.paste_read, None, "{method:?}");
        assert_eq!(
            outcome.warning,
            Some(InjectionWarning::SecureInputActive),
            "{method:?}"
        );
        assert!(outcome.diagnostic.is_some(), "{method:?}");
        assert_eq!(
            fake.steps(),
            vec![Step::Write {
                text: "dictated".to_owned(),
                transient: false,
            }],
            "{method:?}"
        );
    }

    let fake = Fake::with(|world| {
        world.foreground_is_self = true;
    });
    let outcome = fake
        .inserter()
        .insert("explicit copy", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(!outcome.fallback_to_clipboard);
    assert_eq!(outcome.diagnostic, None);
}

#[test]
fn self_foreground_pastes_normally_when_self_accepts_input_and_other_apps_paste_normally() {
    let fake = Fake::with(|world| {
        world.contents = image_and_text();
        world.foreground_is_self = true;
    });
    let inserter = fake.inserter();
    inserter.set_self_accepts_input(|| true);
    let outcome = inserter
        .insert("hello try-it", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert!(!outcome.fallback_to_clipboard);
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert_eq!(
        fake.steps(),
        vec![
            Step::Read,
            Step::Offer("hello try-it".to_owned()),
            Step::Paste,
            Step::Restore(image_and_text()),
        ]
    );

    let fake = Fake::with(|world| {
        world.foreground_is_self = true;
    });
    let inserter = fake.inserter();
    inserter.set_self_accepts_input(|| true);
    let outcome = inserter
        .insert("typed", InsertMethod::SimulatedTyping)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
    assert!(!outcome.fallback_to_clipboard);
    assert_eq!(fake.steps(), vec![Step::Type("typed".to_owned())]);

    let fake = Fake::with(|world| {
        world.contents = image_and_text();
        world.foreground_is_self = false;
    });
    let inserter = fake.inserter();
    inserter.set_self_accepts_input(|| false);
    let outcome = inserter
        .insert("external app", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert!(!outcome.fallback_to_clipboard);
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert_eq!(
        fake.steps(),
        vec![
            Step::Read,
            Step::Offer("external app".to_owned()),
            Step::Paste,
            Step::Restore(image_and_text()),
        ]
    );
}

#[test]
fn foreground_self_check_runs_on_main_thread_for_paste_and_typing() {
    for foreground_is_self in [true, false] {
        for method in [
            InsertMethod::PasteWithClipboardRestore,
            InsertMethod::PasteKeepingText,
            InsertMethod::SimulatedTyping,
        ] {
            let fake = Fake::with(|world| {
                world.foreground_is_self = foreground_is_self;
            });
            let _ = fake.inserter().insert("hello", method).unwrap();
            let world = fake.0.lock().unwrap();
            assert_eq!(
                world.goes_to_self_on_main,
                vec![true],
                "goes_to_self must run via MainThread::run for {method:?} (foreground_is_self={foreground_is_self})"
            );
            assert_eq!(world.on_main, 0);
        }
    }
}
