mod support;

use std::collections::BTreeSet;

use dictation_types::{HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey};
use platform_linux::x11::keys::{button, kc, keysym, mod_bits};
use platform_linux::x11::{ButtonGrab, KeyGrab, ModifierMap, ShortcutMatcher};
use support::*;

#[test]
fn combinations_expand_across_all_lock_modifier_combinations() {
    let map = ModifierMap::standard_evdev();
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(combo("talk", &[ModifierKey::LeftControl], KeyCode::Space))
        .unwrap();

    let plan = matcher.grab_plan(&map);
    let expected: BTreeSet<KeyGrab> = [
        mod_bits::CONTROL,
        mod_bits::CONTROL | mod_bits::LOCK,
        mod_bits::CONTROL | mod_bits::MOD2,
        mod_bits::CONTROL | mod_bits::LOCK | mod_bits::MOD2,
    ]
    .into_iter()
    .map(|modifiers| KeyGrab {
        keycode: kc::SPACE,
        modifiers,
    })
    .collect();
    assert_eq!(plan.keys, expected);
    assert!(plan.buttons.is_empty());
}

#[test]
fn escape_and_function_keys_without_modifiers_grab_with_all_lock_masks() {
    let map = ModifierMap::standard_evdev();
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(HotkeyBinding::combination(
            id("cancel"),
            vec![],
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();

    let plan = matcher.grab_plan(&map);
    let expected: BTreeSet<KeyGrab> = [
        mod_bits::NONE,
        mod_bits::LOCK,
        mod_bits::MOD2,
        mod_bits::LOCK | mod_bits::MOD2,
    ]
    .into_iter()
    .map(|modifiers| KeyGrab {
        keycode: kc::ESCAPE,
        modifiers,
    })
    .collect();
    assert_eq!(plan.keys, expected);
}

#[test]
fn lone_modifiers_and_caps_lock_never_produce_passive_grabs() {
    let map = ModifierMap::standard_evdev();
    let mut matcher = ShortcutMatcher::new();
    for (name, modifier) in [
        ("lshift", ModifierKey::LeftShift),
        ("rshift", ModifierKey::RightShift),
        ("lctrl", ModifierKey::LeftControl),
        ("rctrl", ModifierKey::RightControl),
        ("lalt", ModifierKey::LeftAlt),
        ("ralt", ModifierKey::RightAlt),
        ("lmeta", ModifierKey::LeftMeta),
        ("rmeta", ModifierKey::RightMeta),
    ] {
        matcher.register(lone(name, modifier)).unwrap();
    }
    matcher
        .register(lone_toggle("caps", ModifierKey::CapsLock))
        .unwrap();
    matcher
        .register(chord(
            "ctrl-super",
            &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
        ))
        .unwrap();
    let plan = matcher.grab_plan(&map);
    assert!(
        plan.keys.is_empty(),
        "modifier-only triggers are never grabbed"
    );
    assert!(plan.buttons.is_empty());
}

#[test]
fn mouse_side_buttons_produce_button_grabs_with_lock_masks() {
    let map = ModifierMap::standard_evdev();
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone("back", ModifierKey::MouseSideBack))
        .unwrap();

    let plan = matcher.grab_plan(&map);
    assert!(plan.keys.is_empty());
    let expected: BTreeSet<ButtonGrab> = [
        mod_bits::NONE,
        mod_bits::LOCK,
        mod_bits::MOD2,
        mod_bits::LOCK | mod_bits::MOD2,
    ]
    .into_iter()
    .map(|modifiers| ButtonGrab {
        button: button::SIDE_BACK,
        modifiers,
    })
    .collect();
    assert_eq!(plan.buttons, expected);
}

#[test]
fn parses_custom_x11_modifier_tables_including_scroll_lock_and_altgr() {
    let modifier_keycodes = [
        kc::LEFT_SHIFT,
        kc::RIGHT_SHIFT,
        kc::CAPS_LOCK,
        0,
        kc::LEFT_CONTROL,
        kc::RIGHT_CONTROL,
        kc::LEFT_ALT,
        0,
        kc::NUM_LOCK,
        0,
        kc::SCROLL_LOCK,
        0,
        kc::LEFT_META,
        kc::RIGHT_META,
        kc::RIGHT_ALT,
        0,
    ];
    let min_keycode: u8 = 8;
    let mut keysyms = vec![0u32; 200];
    keysyms[usize::from(kc::NUM_LOCK - min_keycode)] = keysym::NUM_LOCK;
    keysyms[usize::from(kc::SCROLL_LOCK - min_keycode)] = keysym::SCROLL_LOCK;

    let map = ModifierMap::from_x11_tables(2, &modifier_keycodes, min_keycode, 1, &keysyms);
    assert_eq!(map.mask_for_keycode(kc::LEFT_ALT), mod_bits::MOD1);
    assert_eq!(map.mask_for_keycode(kc::RIGHT_ALT), mod_bits::MOD5);
    assert_eq!(
        map.ignored_lock_masks(),
        &[mod_bits::LOCK, mod_bits::MOD2, mod_bits::MOD3]
    );

    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(combo("talk", &[ModifierKey::RightAlt], KeyCode::Space))
        .unwrap();
    let plan = matcher.grab_plan(&map);
    assert_eq!(plan.keys.len(), 8);
    assert!(
        plan.keys
            .iter()
            .all(|grab| grab.keycode == kc::SPACE && (grab.modifiers & mod_bits::MOD5 != 0))
    );
}

#[test]
fn grab_diff_only_changes_added_and_removed_grabs() {
    let map = ModifierMap::standard_evdev();
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(combo("left", &[ModifierKey::LeftControl], KeyCode::Space))
        .unwrap();
    let first = matcher.grab_plan(&map);

    matcher
        .register(combo("right", &[ModifierKey::RightControl], KeyCode::Space))
        .unwrap();
    matcher
        .register(HotkeyBinding::combination(
            id("cancel"),
            vec![],
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();
    let second = matcher.grab_plan(&map);
    let diff = first.diff(&second);
    assert!(diff.ungrab_keys.is_empty());
    assert_eq!(diff.grab_keys.len(), 4);
    assert!(diff.grab_keys.iter().all(|g| g.keycode == kc::ESCAPE));

    matcher.unregister(&id("left"));
    matcher.unregister(&id("cancel"));
    let third = matcher.grab_plan(&map);
    let diff = second.diff(&third);
    assert!(diff.grab_keys.is_empty());
    assert_eq!(diff.ungrab_keys.len(), 4);
    assert!(diff.ungrab_keys.iter().all(|g| g.keycode == kc::ESCAPE));
}
