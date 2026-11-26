//! Cross-platform unit tests for `WaylandInserter`, `RestoreTokenStore` and
//! `WaylandTextInjector` configuration validation.

mod insertion_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InsertMethod, PasteRead, PasteShortcut};
use insertion_support::{Fake, Step, tuning};
use platform_linux::{
    ClipboardContents, ClipboardEntry, PlatformConfig, RestoreTokenStore, WaylandClipboardSupport,
    WaylandInserter, WaylandTextInjector,
};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

fn temp_token_path(name: &str) -> PathBuf {
    let seq = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("voicedeck-p9-token-{}-{seq}", std::process::id()))
        .join(name)
}

#[test]
fn restore_token_store_validates_paths_and_persists_atomically() {
    assert_eq!(
        RestoreTokenStore::new(Some(PathBuf::from("")))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(
        RestoreTokenStore::new(Some(PathBuf::from("/")))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    let none_store = RestoreTokenStore::new(None).unwrap();
    assert!(!none_store.has_path());
    assert_eq!(none_store.load().unwrap(), None);
    none_store.save("ignored").unwrap();

    let path = temp_token_path("nested/remote_desktop.token");
    let store = RestoreTokenStore::new(Some(path.clone())).unwrap();
    assert!(store.has_path());
    assert_eq!(store.load().unwrap(), None);

    store.save("  token-alpha  ").unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some("token-alpha"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    store.save("token-beta").unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some("token-beta"));

    store.save("   ").unwrap();
    assert_eq!(store.load().unwrap().as_deref(), Some("token-beta"));

    let root = path.parent().unwrap().parent().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn wayland_inserter_with_data_control_clipboard_pastes_detects_read_and_restores() {
    let original = ClipboardContents {
        entries: vec![ClipboardEntry::utf8("text/plain;charset=utf-8", "before")],
    };
    let fake = Fake::with(|w| {
        w.contents = original.clone();
    });

    let inserter = WaylandInserter::with_clipboard(
        WaylandClipboardSupport::ExtDataControl,
        fake.clone(),
        fake.clone(),
        tuning(10, 100, 10),
        PasteShortcut::CtrlShiftV,
    );
    assert_eq!(
        inserter.clipboard_support(),
        WaylandClipboardSupport::ExtDataControl
    );
    assert_eq!(inserter.check_injection_warning(), None);

    let outcome = inserter
        .insert("你好世界", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert!(outcome.clipboard_restored);
    assert_eq!(outcome.warning, None);
    assert_eq!(fake.contents(), original);
    assert_eq!(fake.paste_shortcuts(), [PasteShortcut::CtrlShiftV]);
    assert_eq!(
        fake.steps(),
        [
            Step::Read,
            Step::Offer("你好世界".to_owned()),
            Step::Paste,
            Step::Restore(original),
        ]
    );

    inserter.set_paste_shortcut(PasteShortcut::ShiftInsert);
    inserter
        .insert("next", InsertMethod::PasteKeepingText)
        .unwrap();
    assert_eq!(
        fake.paste_shortcuts(),
        [PasteShortcut::CtrlShiftV, PasteShortcut::ShiftInsert]
    );
}

#[test]
fn wayland_inserter_without_data_control_falls_back_to_typing_without_faking_paste_read() {
    let fake = Fake::default();
    let inserter: WaylandInserter<Fake, Fake> =
        WaylandInserter::without_clipboard(fake.clone(), tuning(10, 100, 10));
    assert_eq!(
        inserter.clipboard_support(),
        WaylandClipboardSupport::Unavailable
    );

    for method in [
        InsertMethod::PasteWithClipboardRestore,
        InsertMethod::PasteKeepingText,
    ] {
        let outcome = inserter.insert("line1\nline2", method).unwrap();
        assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
        assert!(!outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, None);
        assert!(!outcome.fallback_to_clipboard);
        assert!(outcome.diagnostic.is_some());
    }

    let typed = inserter
        .insert("direct", InsertMethod::SimulatedTyping)
        .unwrap();
    assert_eq!(typed.method_used, InsertMethod::SimulatedTyping);
    assert_eq!(typed.diagnostic, None);
    assert_eq!(typed.paste_read, None);

    assert_eq!(
        fake.steps(),
        [
            Step::Type("line1\nline2".to_owned()),
            Step::Type("line1\nline2".to_owned()),
            Step::Type("direct".to_owned()),
        ]
    );

    let copy_err = inserter
        .insert("cannot copy", InsertMethod::CopyOnly)
        .unwrap_err();
    assert_eq!(copy_err.kind, ErrorKind::Unsupported);
}

#[test]
fn wayland_inserter_without_clipboard_supports_grapheme_replace_pending() {
    let fake = Fake::default();
    let inserter: WaylandInserter<Fake, Fake> =
        WaylandInserter::without_clipboard(fake.clone(), tuning(10, 100, 10));

    let outcome = inserter
        .replace_pending("你好🇺🇸\r\n旧", "你好🇺🇸\r\n新词")
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
    assert_eq!(outcome.paste_read, None);
    assert_eq!(
        fake.steps(),
        [Step::Backspace, Step::Type("新词".to_owned())]
    );
}

#[test]
fn wayland_injector_rejects_invalid_tuning_and_token_paths_before_connecting() {
    let config = PlatformConfig::bundled().unwrap();

    let mut bad_insertion = config.insertion.clone();
    bad_insertion.restore_quiet_after_read_ms = 0;
    assert_eq!(
        WaylandTextInjector::with_tuning(
            bad_insertion,
            config.wayland,
            PasteShortcut::Standard,
            None,
        )
        .err()
        .unwrap()
        .kind,
        ErrorKind::Validation
    );

    let mut bad_wayland = config.wayland;
    bad_wayland.portal_connect_timeout_ms = 0;
    assert_eq!(
        WaylandTextInjector::with_tuning(
            config.insertion.clone(),
            bad_wayland,
            PasteShortcut::Standard,
            None,
        )
        .err()
        .unwrap()
        .kind,
        ErrorKind::Validation
    );

    assert_eq!(
        WaylandTextInjector::with_tuning(
            config.insertion,
            config.wayland,
            PasteShortcut::Standard,
            Some(PathBuf::from("")),
        )
        .err()
        .unwrap()
        .kind,
        ErrorKind::Validation
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn constructing_wayland_injector_outside_linux_returns_unsupported() {
    let err = WaylandTextInjector::new(PasteShortcut::Standard, None)
        .err()
        .expect("Wayland injector must fail on non-Linux hosts");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}
