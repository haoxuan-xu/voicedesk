mod support;

use std::sync::{Arc, Mutex};

use dictation_types::{HotkeyBinding, KeyCode, ModifierKey, ShortcutState};
use platform_windows::keys::{self, VirtualKey, scan, vk};
use platform_windows::{HookAction, KeyState, MouseButton, ShortcutMatcher};
use support::*;

const RIGHT_ALT_SCAN: u32 = 0x38;
const LEFT_CONTROL_SCAN: u32 = 0x1D;

#[derive(Clone, Default)]
struct Hardware(Arc<Mutex<Vec<VirtualKey>>>);

impl Hardware {
    fn press(&self, key: VirtualKey) {
        let mut down = self.0.lock().unwrap();
        if !down.contains(&key) {
            down.push(key);
        }
    }

    fn release(&self, key: VirtualKey) {
        self.0.lock().unwrap().retain(|k| *k != key);
    }
}

impl KeyState for Hardware {
    fn key_down(&self, key: VirtualKey) -> bool {
        self.0.lock().unwrap().contains(&key)
    }

    fn button_down(&self, _button: MouseButton) -> bool {
        false
    }
}

fn with_hardware(bindings: Vec<HotkeyBinding>) -> (Keys, Hardware) {
    let hardware = Hardware::default();
    let mut matcher = ShortcutMatcher::with_key_state(Box::new(hardware.clone()));
    for binding in bindings {
        matcher.register(binding).unwrap();
    }
    (Keys { matcher, now: 1000 }, hardware)
}

/// Simulates the raw low-level hook sequence emitted by Windows on AltGr keyboard layouts
/// (e.g. German, French, US-International): a synthetic `VK_LCONTROL` with scan code `0x021D`
/// passes through to the OS (setting `GetAsyncKeyState(VK_LCONTROL)`), followed by `VK_RMENU`.
fn altgr_down(
    keys: &mut Keys,
    hardware: &Hardware,
) -> (Vec<dictation_types::ShortcutEvent>, HookAction) {
    assert_eq!(
        keys::normalize_virtual_key(
            u32::from(vk::LEFT_CONTROL),
            scan::ALTGR_FAKE_LEFT_CONTROL,
            false
        ),
        None
    );
    hardware.press(vk::LEFT_CONTROL);
    let key = keys::normalize_virtual_key(u32::from(vk::RIGHT_ALT), RIGHT_ALT_SCAN, true)
        .expect("Right Alt normalizes");
    let result = keys.key_down(key);
    hardware.press(vk::RIGHT_ALT);
    result
}

fn altgr_up(
    keys: &mut Keys,
    hardware: &Hardware,
) -> (Vec<dictation_types::ShortcutEvent>, HookAction) {
    assert_eq!(
        keys::normalize_virtual_key(
            u32::from(vk::LEFT_CONTROL),
            scan::ALTGR_FAKE_LEFT_CONTROL,
            false
        ),
        None
    );
    hardware.release(vk::LEFT_CONTROL);
    let key = keys::normalize_virtual_key(u32::from(vk::RIGHT_ALT), RIGHT_ALT_SCAN, true)
        .expect("Right Alt normalizes");
    let result = keys.key_up(key);
    hardware.release(vk::RIGHT_ALT);
    result
}

fn windows_dictate() -> HotkeyBinding {
    lone_toggle("dictate", ModifierKey::RightAlt)
}

fn windows_translate() -> HotkeyBinding {
    chord_toggle(
        "translate",
        &[ModifierKey::RightAlt, ModifierKey::RightShift],
    )
}

fn windows_ask() -> HotkeyBinding {
    combo_toggle("ask", &[ModifierKey::RightAlt], KeyCode::Space)
}

#[test]
fn windows_altgr_layout_triggers_dictate_and_translate_without_ctrl_alt_misdetection_or_swallowing_typing()
 {
    let (mut keys, hardware) = with_hardware(vec![
        windows_dictate(),
        windows_translate(),
        chord_toggle(
            "ctrl-alt",
            &[ModifierKey::LeftControl, ModifierKey::RightAlt],
        ),
    ]);
    assert_eq!(keys.matcher.bindings().len(), 3);

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    let (events, action) = altgr_up(&mut keys, &hardware);
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("dictate".to_owned(), ShortcutState::Pressed),
            ("dictate".to_owned(), ShortcutState::Released),
        ]
    );

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::RIGHT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    hardware.press(vk::RIGHT_SHIFT);
    let (events, action) = keys.key_up(vk::RIGHT_SHIFT);
    hardware.release(vk::RIGHT_SHIFT);
    assert_eq!(action, HookAction::pass_through());
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        altgr_up(&mut keys, &hardware),
        (vec![], HookAction::pass_through_with_menu_mask())
    );

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::RIGHT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    hardware.press(vk::RIGHT_SHIFT);
    let (events, action) = altgr_up(&mut keys, &hardware);
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        keys.key_up(vk::RIGHT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    hardware.release(vk::RIGHT_SHIFT);

    assert_eq!(
        keys.key_down(vk::RIGHT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    hardware.press(vk::RIGHT_SHIFT);
    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    let (events, action) = altgr_up(&mut keys, &hardware);
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        keys.key_up(vk::RIGHT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    hardware.release(vk::RIGHT_SHIFT);

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(keys.key_down(KEY_E), (vec![], HookAction::pass_through()));
    hardware.press(KEY_E);
    assert_eq!(keys.key_up(KEY_E), (vec![], HookAction::pass_through()));
    hardware.release(KEY_E);
    assert_eq!(
        altgr_up(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(keys.key_down(SPACE), (vec![], HookAction::pass_through()));
    hardware.press(SPACE);
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::pass_through()));
    hardware.release(SPACE);
    assert_eq!(
        altgr_up(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );

    let real_ctrl =
        keys::normalize_virtual_key(u32::from(vk::LEFT_CONTROL), LEFT_CONTROL_SCAN, false)
            .expect("real LeftControl normalizes");
    assert_eq!(
        keys.key_down(real_ctrl),
        (vec![], HookAction::pass_through())
    );
    hardware.press(vk::LEFT_CONTROL);
    let right_alt = keys::normalize_virtual_key(u32::from(vk::RIGHT_ALT), RIGHT_ALT_SCAN, true)
        .expect("Right Alt normalizes");
    assert_eq!(
        keys.key_down(right_alt),
        (vec![], HookAction::pass_through())
    );
    hardware.press(vk::RIGHT_ALT);
    let (events, action) = keys.key_up(right_alt);
    hardware.release(vk::RIGHT_ALT);
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("ctrl-alt".to_owned(), ShortcutState::Pressed),
            ("ctrl-alt".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(keys.key_up(real_ctrl), (vec![], HookAction::pass_through()));
    hardware.release(vk::LEFT_CONTROL);
}

#[test]
fn windows_initial_three_shortcuts_register_without_conflict_and_trigger_independently() {
    let (mut keys, hardware) =
        with_hardware(vec![windows_dictate(), windows_translate(), windows_ask()]);
    assert_eq!(keys.matcher.bindings().len(), 3);

    assert_eq!(
        altgr_down(&mut keys, &hardware),
        (vec![], HookAction::pass_through())
    );
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(action, HookAction::swallow());
    assert_eq!(states(&events), one("ask", ShortcutState::Pressed));
    let (events, action) = keys.key_up(SPACE);
    assert_eq!(action, HookAction::swallow());
    assert_eq!(states(&events), one("ask", ShortcutState::Released));
    assert_eq!(
        altgr_up(&mut keys, &hardware),
        (vec![], HookAction::pass_through_with_menu_mask())
    );
}
