use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, InsertOutcome, PasteShortcut};

#[test]
fn a_successful_paste_reports_the_clipboard_as_restored() {
    let paste = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    assert!(paste.clipboard_restored);
    assert_eq!(paste.paste_read, None);
    assert!(!paste.fallback_to_clipboard);
    assert_eq!(paste.warning, None);
    assert_eq!(paste.diagnostic, None);

    for method in [
        InsertMethod::PasteKeepingText,
        InsertMethod::SimulatedTyping,
        InsertMethod::CopyOnly,
    ] {
        let outcome = InsertOutcome::success(method);
        assert_eq!(outcome.method_used, method);
        assert!(!outcome.clipboard_restored);
        assert!(!outcome.fallback_to_clipboard);
    }
}

#[test]
fn a_copy_fallback_outcome_says_so_and_why() {
    let outcome =
        InsertOutcome::fallback_copied("paste blocked", Some(InjectionWarning::SecureInputActive));
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert_eq!(outcome.diagnostic.as_deref(), Some("paste blocked"));
    assert_eq!(outcome.warning, Some(InjectionWarning::SecureInputActive));
}

#[test]
fn paste_shortcut_round_trips_its_names_and_rejects_unknown_values() {
    let expected = [
        (PasteShortcut::Standard, "standard"),
        (PasteShortcut::CtrlShiftV, "ctrl-shift-v"),
        (PasteShortcut::ShiftInsert, "shift-insert"),
    ];
    assert_eq!(PasteShortcut::ALL.len(), expected.len());
    for (shortcut, name) in expected {
        assert_eq!(shortcut.as_str(), name);
        assert_eq!(shortcut.to_string(), name);
        assert_eq!(name.parse::<PasteShortcut>().unwrap(), shortcut);
        assert_eq!(
            format!("  {}  ", name.to_ascii_uppercase())
                .parse::<PasteShortcut>()
                .unwrap(),
            shortcut
        );
    }

    for invalid in ["", "ctrl-v", "cmd-v", "ctrl_shift_v", "shift+insert"] {
        let err = invalid.parse::<PasteShortcut>().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{invalid:?}");
    }
}
