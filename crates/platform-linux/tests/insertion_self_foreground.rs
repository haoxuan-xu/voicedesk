mod insertion_support;

use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{InjectionWarning, InsertMethod, PasteRead, PasteShortcut};
use insertion_support::{Fake, Step, image_and_text, text_contents};
use platform_linux::{PlatformConfig, WaylandClipboardSupport, WaylandInserter};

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
            world.grabbed = true;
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
fn wayland_inserter_with_clipboard_copies_immediately_when_foreground_is_self() {
    let fake = Fake::with(|world| {
        world.contents = image_and_text();
        world.foreground_is_self = true;
        world.nobody_reads = true;
    });
    let bundled = PlatformConfig::bundled().unwrap().insertion;
    let inserter = WaylandInserter::with_clipboard(
        WaylandClipboardSupport::ExtDataControl,
        fake.clone(),
        fake.clone(),
        bundled,
        PasteShortcut::Standard,
    );

    let started = Instant::now();
    let outcome = inserter
        .insert("wayland self", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "must not wait for unread paste timeout on Wayland when foreground is self"
    );

    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert!(outcome.diagnostic.is_some());
    assert_eq!(
        fake.steps(),
        vec![Step::Write {
            text: "wayland self".to_owned(),
            transient: false,
        }]
    );

    let fake = Fake::with(|world| {
        world.contents = image_and_text();
        world.foreground_is_self = true;
    });
    let inserter = WaylandInserter::with_clipboard(
        WaylandClipboardSupport::ExtDataControl,
        fake.clone(),
        fake.clone(),
        insertion_support::tuning(0, 100, 0),
        PasteShortcut::Standard,
    );
    inserter.set_self_accepts_input(|| true);
    let outcome = inserter
        .insert("wayland try-it", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert!(!outcome.fallback_to_clipboard);
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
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
fn x11_pid_matches_self_requires_nonzero_exact_pid() {
    use platform_linux::x11::foreground::pid_matches_self;

    assert!(!pid_matches_self(None, 1234));
    assert!(!pid_matches_self(Some(0), 0));
    assert!(!pid_matches_self(Some(0), 1234));
    assert!(!pid_matches_self(Some(4321), 1234));
    assert!(pid_matches_self(Some(1234), 1234));
}
