mod support;

use std::sync::{Arc, Mutex};

use dictation_types::{HotkeyBinding, KeyCode, ModifierKey, ShortcutState};
use platform_linux::x11::keys::{X11Button, X11Keycode, button, kc};
use platform_linux::x11::{Disposition, KeyState, ShortcutMatcher};
use support::*;

#[derive(Clone, Default)]
struct FakeHardware(Arc<Mutex<(Vec<X11Keycode>, Vec<X11Button>)>>);

impl KeyState for FakeHardware {
    fn key_down(&self, keycode: X11Keycode) -> bool {
        self.0.lock().unwrap().0.contains(&keycode)
    }

    fn button_down(&self, btn: X11Button) -> bool {
        self.0.lock().unwrap().1.contains(&btn)
    }
}

fn with_hardware(bindings: Vec<HotkeyBinding>) -> (Keys, FakeHardware) {
    let hardware = FakeHardware::default();
    let mut matcher = ShortcutMatcher::with_key_state(Box::new(hardware.clone()));
    for binding in bindings {
        matcher.register(binding).unwrap();
    }
    (
        Keys {
            matcher,
            now: 1_000,
        },
        hardware,
    )
}

#[test]
fn missed_key_or_modifier_release_recovers_through_key_state() {
    let (mut keys, hardware) = with_hardware(vec![
        lone("talk", ModifierKey::RightAlt),
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
    ]);
    hardware.0.lock().unwrap().0.push(KEY_A);
    keys.down(KEY_A);
    assert_eq!(keys.down(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));
    keys.up(kc::RIGHT_ALT);

    hardware.0.lock().unwrap().0.clear();
    let (events, _) = keys.down(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    keys.up(kc::RIGHT_ALT);

    keys.down(kc::LEFT_SHIFT);
    hardware.0.lock().unwrap().0.push(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_CONTROL);
    let (events, disposition) = keys.down(SPACE);
    assert_eq!(states(&events), one("combo", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn pre_existing_main_mouse_button_hold_blocks_lone_modifier() {
    let (mut keys, hardware) = with_hardware(vec![lone("talk", ModifierKey::RightAlt)]);
    hardware.0.lock().unwrap().1.push(button::LEFT);
    assert_eq!(keys.down(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));
    keys.up(kc::RIGHT_ALT);

    hardware.0.lock().unwrap().1.clear();
    let (events, _) = keys.down(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
}

#[test]
fn missed_release_of_swallowed_key_or_button_allows_fresh_press_and_preserves_swallow_on_interrupt()
{
    let mut keys = Keys::with(vec![
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
        lone("side", ModifierKey::MouseSideBack),
    ]);
    keys.down(kc::LEFT_CONTROL);
    keys.down(SPACE);
    let interrupted = keys.matcher.interrupt(keys.now).unwrap();
    assert_eq!(interrupted.state, ShortcutState::Interrupted);
    assert_eq!(keys.repeat(SPACE), (vec![], Disposition::Swallow));
    assert_eq!(keys.up(SPACE), (vec![], Disposition::Swallow));
    assert_eq!(keys.down(SPACE), (vec![], Disposition::PassThrough));
    keys.up(SPACE);

    keys.button_down(button::SIDE_BACK);
    keys.matcher.interrupt(keys.now);
    let (events, disposition) = keys.button_down(button::SIDE_BACK);
    assert_eq!(states(&events), one("side", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
    let (events, disposition) = keys.button_up(button::SIDE_BACK);
    assert_eq!(states(&events), one("side", ShortcutState::Released));
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn replacing_binding_with_same_keys_keeps_press_while_moving_keys_interrupts_it() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::RightAlt)]);
    keys.down(kc::RIGHT_ALT);
    keys.matcher
        .register(lone_toggle("talk", ModifierKey::RightAlt))
        .unwrap();
    assert!(keys.matcher.take_pending().is_empty());
    let (events, _) = keys.up(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));

    assert!(keys.down(kc::RIGHT_ALT).0.is_empty());
    keys.matcher
        .register(lone("talk", ModifierKey::LeftMeta))
        .unwrap();
    assert!(keys.matcher.take_pending().is_empty());
    assert!(keys.up(kc::RIGHT_ALT).0.is_empty());

    assert_eq!(
        states(&keys.down(kc::LEFT_META).0),
        one("talk", ShortcutState::Pressed)
    );
    keys.matcher
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
}
