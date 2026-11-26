use dictation_types::PasteShortcut;
use platform_windows::keys::vk;
use platform_windows::{
    PlannedKey, ProcessElevation, SUPPORTED_PASTE_SHORTCUTS, is_blocked_by_elevation,
    is_extended_modifier, plan_backspace, plan_paste, plan_unicode_units,
};

#[test]
fn paste_without_held_modifiers_plans_each_supported_shortcut() {
    assert_eq!(
        SUPPORTED_PASTE_SHORTCUTS,
        &[
            PasteShortcut::Standard,
            PasteShortcut::CtrlShiftV,
            PasteShortcut::ShiftInsert,
        ]
    );
    assert_eq!(
        plan_paste(PasteShortcut::Standard, &[]),
        [
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
        ]
    );
    assert_eq!(
        plan_paste(PasteShortcut::CtrlShiftV, &[]),
        [
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
        ]
    );
    assert_eq!(
        plan_paste(PasteShortcut::ShiftInsert, &[]),
        [
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::INSERT,
                extended: true,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::INSERT,
                extended: true,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
        ]
    );
}

#[test]
fn paste_and_backspace_release_held_modifiers_and_mask_win_or_alt() {
    assert_eq!(
        plan_backspace(&[vk::RIGHT_SHIFT]),
        [
            PlannedKey::VirtualKeyUp {
                key: vk::RIGHT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::BACKSPACE,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::BACKSPACE,
                extended: false,
            },
        ]
    );

    assert_eq!(
        plan_backspace(&[vk::RIGHT_ALT, vk::RIGHT_CONTROL]),
        [
            PlannedKey::VirtualKeyDown {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::RIGHT_ALT,
                extended: true,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::RIGHT_CONTROL,
                extended: true,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::BACKSPACE,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::BACKSPACE,
                extended: false,
            },
        ]
    );

    let paste = plan_paste(PasteShortcut::Standard, &[vk::LEFT_WIN]);
    assert_eq!(
        paste,
        [
            PlannedKey::VirtualKeyDown {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_WIN,
                extended: true,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
        ]
    );

    assert_eq!(
        plan_paste(PasteShortcut::CtrlShiftV, &[vk::RIGHT_CONTROL]),
        [
            PlannedKey::VirtualKeyUp {
                key: vk::RIGHT_CONTROL,
                extended: true,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            },
        ]
    );
    assert_eq!(
        plan_paste(PasteShortcut::ShiftInsert, &[vk::LEFT_ALT]),
        [
            PlannedKey::VirtualKeyDown {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::UNASSIGNED_MASK,
                extended: false,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_ALT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
            PlannedKey::VirtualKeyDown {
                key: vk::INSERT,
                extended: true,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::INSERT,
                extended: true,
            },
            PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            },
        ]
    );
}

#[test]
fn unicode_typing_sends_cjk_surrogate_pairs_and_newlines_as_unicode_code_units() {
    assert!(plan_unicode_units(&[], &[vk::LEFT_SHIFT]).is_empty());

    let units: Vec<u16> = "你😀\n\r\n".encode_utf16().collect();
    let plan = plan_unicode_units(&units, &[]);
    assert_eq!(
        plan,
        [
            PlannedKey::UnicodeDown(0x4F60),
            PlannedKey::UnicodeUp(0x4F60),
            PlannedKey::UnicodeDown(0xD83D),
            PlannedKey::UnicodeUp(0xD83D),
            PlannedKey::UnicodeDown(0xDE00),
            PlannedKey::UnicodeUp(0xDE00),
            PlannedKey::UnicodeDown(0x000A),
            PlannedKey::UnicodeUp(0x000A),
            PlannedKey::UnicodeDown(0x000D),
            PlannedKey::UnicodeUp(0x000D),
            PlannedKey::UnicodeDown(0x000A),
            PlannedKey::UnicodeUp(0x000A),
        ]
    );
}

#[test]
fn extended_modifier_flags_match_windows_virtual_keys() {
    assert!(is_extended_modifier(vk::RIGHT_CONTROL));
    assert!(is_extended_modifier(vk::RIGHT_ALT));
    assert!(is_extended_modifier(vk::LEFT_WIN));
    assert!(is_extended_modifier(vk::RIGHT_WIN));
    assert!(!is_extended_modifier(vk::LEFT_CONTROL));
    assert!(!is_extended_modifier(vk::LEFT_ALT));
    assert!(!is_extended_modifier(vk::LEFT_SHIFT));
    assert!(!is_extended_modifier(vk::RIGHT_SHIFT));
}

#[test]
fn elevation_blocking_triggers_only_when_non_elevated_against_elevated_or_denied_foreground() {
    assert!(!is_blocked_by_elevation(
        false,
        ProcessElevation::NotElevated
    ));
    assert!(!is_blocked_by_elevation(
        false,
        ProcessElevation::Unavailable
    ));
    assert!(is_blocked_by_elevation(false, ProcessElevation::Elevated));
    assert!(is_blocked_by_elevation(
        false,
        ProcessElevation::AccessDenied
    ));

    assert!(!is_blocked_by_elevation(
        true,
        ProcessElevation::NotElevated
    ));
    assert!(!is_blocked_by_elevation(true, ProcessElevation::Elevated));
    assert!(!is_blocked_by_elevation(
        true,
        ProcessElevation::AccessDenied
    ));
    assert!(!is_blocked_by_elevation(
        true,
        ProcessElevation::Unavailable
    ));
}
