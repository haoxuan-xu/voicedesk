mod support;

use dictation_types::{KeyCode, ModifierKey, ShortcutState};
use platform_windows::keys::{self, vk};
use platform_windows::{Disposition, HookAction};
use support::*;

fn control_alt_space() -> Keys {
    Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
    )])
}

#[test]
fn combination_swallows_action_key_and_releases_on_key_up() {
    let mut keys = control_alt_space();
    assert_eq!(
        keys.key_down(vk::LEFT_CONTROL).1,
        HookAction::pass_through()
    );
    assert_eq!(keys.key_down(vk::LEFT_ALT).1, HookAction::pass_through());
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::swallow());

    let (events, action) = keys.key_up(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::swallow());
}

#[test]
fn auto_repeats_while_held_are_swallowed_without_extra_events() {
    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_ALT);
    keys.key_down(SPACE);
    for _ in 0..4 {
        let (events, action) = keys.key_down(SPACE);
        assert!(events.is_empty());
        assert_eq!(action, HookAction::swallow());
    }
}

#[test]
fn releasing_modifier_first_releases_shortcut_and_key_up_stays_swallowed() {
    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_ALT);
    keys.key_down(SPACE);

    let (events, action) = keys.key_up(vk::LEFT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through_with_menu_mask());

    assert_eq!(keys.key_down(SPACE), (vec![], HookAction::swallow()));
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::swallow()));
}

#[test]
fn missing_or_extra_modifiers_do_not_match_and_pass_through() {
    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    let (events, action) = keys.key_down(SPACE);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through());
    keys.key_up(SPACE);

    keys.key_down(vk::LEFT_ALT);
    keys.key_down(vk::LEFT_SHIFT);
    let (events, action) = keys.key_down(SPACE);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through());
}

#[test]
fn modifier_side_is_distinguished_for_every_sided_pair() {
    let pairs = [
        (ModifierKey::LeftShift, vk::LEFT_SHIFT, vk::RIGHT_SHIFT),
        (ModifierKey::RightShift, vk::RIGHT_SHIFT, vk::LEFT_SHIFT),
        (
            ModifierKey::LeftControl,
            vk::LEFT_CONTROL,
            vk::RIGHT_CONTROL,
        ),
        (
            ModifierKey::RightControl,
            vk::RIGHT_CONTROL,
            vk::LEFT_CONTROL,
        ),
        (ModifierKey::LeftAlt, vk::LEFT_ALT, vk::RIGHT_ALT),
        (ModifierKey::RightAlt, vk::RIGHT_ALT, vk::LEFT_ALT),
        (ModifierKey::LeftMeta, vk::LEFT_WIN, vk::RIGHT_WIN),
        (ModifierKey::RightMeta, vk::RIGHT_WIN, vk::LEFT_WIN),
    ];
    for (modifier, wanted_vk, wrong_vk) in pairs {
        let mut keys = Keys::with(vec![combo("talk", &[modifier], KeyCode::Function(13))]);
        let f13 = keys::virtual_key(&KeyCode::Function(13)).unwrap();

        keys.key_down(wrong_vk);
        let (events, action) = keys.key_down(f13);
        assert!(events.is_empty(), "{modifier:?} matched the wrong side");
        assert_eq!(action.disposition, Disposition::PassThrough);
        keys.key_up(f13);
        keys.key_up(wrong_vk);

        keys.key_down(wanted_vk);
        let (events, action) = keys.key_down(f13);
        assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
        assert_eq!(action.disposition, Disposition::Swallow);
    }
}

#[test]
fn another_key_or_modifier_while_down_interrupts_combination() {
    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_ALT);
    keys.key_down(SPACE);

    let (events, action) = keys.key_down(KEY_A);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::swallow()));

    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_ALT);
    keys.key_down(SPACE);
    let (events, action) = keys.key_down(vk::LEFT_SHIFT);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
}

#[test]
fn standalone_escape_cancels_dictation_and_stays_swallowed_after_unregister() {
    let mut keys = Keys::with(vec![combo_toggle("cancel-dictation", &[], KeyCode::Escape)]);
    let (events, action) = keys.key_down(vk::ESCAPE);
    assert_eq!(
        states(&events),
        one("cancel-dictation", ShortcutState::Pressed)
    );
    assert_eq!(action, HookAction::swallow());

    assert!(keys.matcher.unregister(&id("cancel-dictation")));
    assert_eq!(keys.key_down(vk::ESCAPE), (vec![], HookAction::swallow()));
    assert_eq!(keys.key_up(vk::ESCAPE), (vec![], HookAction::swallow()));
}

#[test]
fn escape_during_hold_to_talk_interrupts_active_modifier() {
    let mut keys = Keys::with(vec![
        lone("talk", ModifierKey::RightAlt),
        combo_toggle("cancel-dictation", &[], KeyCode::Escape),
    ]);
    let (events, _) = keys.key_down(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));

    let (events, action) = keys.key_down(vk::ESCAPE);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
}

#[test]
fn standalone_function_key_up_to_f24_works_without_modifiers() {
    let f24 = keys::virtual_key(&KeyCode::Function(24)).unwrap();
    let mut keys = Keys::with(vec![combo("talk", &[], KeyCode::Function(24))]);
    let (events, action) = keys.key_down(f24);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::swallow());
    let (events, action) = keys.key_up(f24);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::swallow());
}

#[test]
fn win_and_alt_combinations_mask_menu_when_modifier_releases() {
    for (modifier, mod_vk) in [
        (ModifierKey::LeftMeta, vk::LEFT_WIN),
        (ModifierKey::RightMeta, vk::RIGHT_WIN),
        (ModifierKey::LeftAlt, vk::LEFT_ALT),
        (ModifierKey::RightAlt, vk::RIGHT_ALT),
    ] {
        let mut keys = Keys::with(vec![combo("talk", &[modifier], KeyCode::Space)]);
        keys.key_down(mod_vk);
        assert_eq!(keys.key_down(SPACE).1, HookAction::swallow());
        assert_eq!(keys.key_up(SPACE).1, HookAction::swallow());
        let (events, action) = keys.key_up(mod_vk);
        assert!(events.is_empty());
        assert_eq!(
            action,
            HookAction::pass_through_with_menu_mask(),
            "{modifier:?} must mask menu after swallowed combination"
        );

        let mut keys = Keys::with(vec![combo("talk", &[modifier], KeyCode::Space)]);
        keys.key_down(mod_vk);
        keys.key_down(SPACE);
        let (events, action) = keys.key_up(mod_vk);
        assert_eq!(states(&events), one("talk", ShortcutState::Released));
        assert_eq!(action, HookAction::pass_through_with_menu_mask());
    }

    let mut keys = Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftMeta],
        KeyCode::Space,
    )]);
    keys.key_down(vk::LEFT_WIN);
    keys.key_down(SPACE);
    keys.key_up(SPACE);
    assert_eq!(keys.key_down(KEY_E).1, HookAction::pass_through());
    keys.key_up(KEY_E);
    assert_eq!(keys.key_up(vk::LEFT_WIN).1, HookAction::pass_through());
}

#[test]
fn fresh_press_after_missed_swallowed_release_triggers_again() {
    let mut keys = control_alt_space();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_ALT);
    keys.key_down(SPACE);
    keys.key_up(vk::LEFT_ALT);
    keys.key_down(vk::LEFT_ALT);
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::swallow());
}
