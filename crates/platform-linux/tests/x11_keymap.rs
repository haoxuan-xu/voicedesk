use dictation_types::PasteShortcut;
use platform_linux::x11::keymap::{
    KeyStroke, KeymapTable, PastePlan, active_group_from_state, char_to_keysym, text_to_keysyms,
};
use platform_linux::x11::keys::{kc, keysym, mod_bits};
use platform_linux::{PasteKeysymChord, SUPPORTED_PASTE_SHORTCUTS, paste_keysym_chord};

/// Builds a synthetic X11 keymap covering keycodes 8..=255 with 4 keysyms per keycode,
/// standard evdev modifiers and common US ASCII bindings, leaving keycodes 240..=255 empty.
fn sample_us_keymap() -> KeymapTable {
    let min_kc: u8 = 8;
    let max_kc: u8 = 255;
    let width: usize = 4;
    let count = usize::from(max_kc - min_kc) + 1;
    let mut keysyms = vec![0u32; count * width];

    let mut set_row = |code: u8, row: [u32; 4]| {
        let idx = usize::from(code - min_kc) * width;
        keysyms[idx..idx + width].copy_from_slice(&row);
    };

    set_row(38, [u32::from('a'), u32::from('A'), 0, 0]);
    set_row(56, [u32::from('b'), 0, 0, 0]);
    set_row(55, [u32::from('v'), u32::from('V'), 0, 0]);
    set_row(10, [u32::from('1'), u32::from('!'), 0, 0]);
    set_row(kc::BACKSPACE, [keysym::BACKSPACE, keysym::BACKSPACE, 0, 0]);
    set_row(kc::TAB, [keysym::TAB, 0, 0, 0]);
    set_row(kc::RETURN, [keysym::RETURN, 0, 0, 0]);
    set_row(kc::SPACE, [u32::from(' '), 0, 0, 0]);
    set_row(kc::INSERT, [keysym::INSERT, 0, 0, 0]);
    set_row(kc::NUM_LOCK, [keysym::NUM_LOCK, 0, 0, 0]);
    for code in 200..252u8 {
        set_row(code, [0x0100_9999, 0, 0, 0]);
    }
    for code in 150..200u8 {
        set_row(code, [0x0100_9998, 0, 0, 0]);
    }

    let modifier_keycodes = [
        kc::LEFT_SHIFT,
        kc::RIGHT_SHIFT,
        kc::CAPS_LOCK,
        0,
        kc::LEFT_CONTROL,
        kc::RIGHT_CONTROL,
        kc::LEFT_ALT,
        kc::RIGHT_ALT,
        kc::NUM_LOCK,
        0,
        0,
        0,
        kc::LEFT_META,
        kc::RIGHT_META,
        0,
        0,
    ];

    KeymapTable::from_x11_tables(min_kc, max_kc, width as u8, keysyms, 2, &modifier_keycodes)
}

#[test]
fn char_and_text_to_keysyms_encode_ascii_latin1_unicode_and_newlines_without_return() {
    assert_eq!(char_to_keysym('a'), Some(0x0061));
    assert_eq!(char_to_keysym('~'), Some(0x007E));
    assert_eq!(char_to_keysym('é'), Some(0x00E9));
    assert_eq!(char_to_keysym('你'), Some(0x0100_4F60));
    assert_eq!(char_to_keysym('😀'), Some(0x0101_F600));
    assert_eq!(char_to_keysym('\t'), Some(keysym::TAB));
    assert_eq!(char_to_keysym('\n'), Some(keysym::LINEFEED));
    assert_eq!(char_to_keysym('\r'), Some(keysym::LINEFEED));
    assert_ne!(char_to_keysym('\n'), Some(keysym::RETURN));

    assert_eq!(
        text_to_keysyms("a\r\nb\nc"),
        vec![
            u32::from('a'),
            keysym::LINEFEED,
            u32::from('b'),
            keysym::LINEFEED,
            u32::from('c'),
        ]
    );
}

#[test]
fn group1_lookup_handles_shift_implicit_uppercase_and_caps_lock_inversion() {
    let table = sample_us_keymap();

    assert_eq!(
        table.lookup_group1(u32::from('a'), false),
        Some(KeyStroke {
            keycode: 38,
            shift: false
        })
    );
    assert_eq!(
        table.lookup_group1(u32::from('A'), false),
        Some(KeyStroke {
            keycode: 38,
            shift: true
        })
    );
    assert_eq!(
        table.lookup_group1(u32::from('B'), false),
        Some(KeyStroke {
            keycode: 56,
            shift: true
        })
    );
    assert_eq!(
        table.lookup_group1(u32::from('a'), true),
        Some(KeyStroke {
            keycode: 38,
            shift: true
        })
    );
    assert_eq!(
        table.lookup_group1(u32::from('A'), true),
        Some(KeyStroke {
            keycode: 38,
            shift: false
        })
    );
    assert_eq!(
        table.lookup_group1(u32::from('!'), true),
        Some(KeyStroke {
            keycode: 10,
            shift: true
        })
    );
}

#[test]
fn paste_v_keycode_follows_non_qwerty_layout() {
    let min_kc = 8u8;
    let max_kc = 70u8;
    let width = 2usize;
    let mut keysyms = vec![0u32; (usize::from(max_kc - min_kc) + 1) * width];
    let idx = usize::from(60 - min_kc) * width;
    keysyms[idx] = keysym::V_LOWER;
    keysyms[idx + 1] = keysym::V_UPPER;
    let table = KeymapTable::from_x11_tables(min_kc, max_kc, width as u8, keysyms, 1, &[]);
    assert_eq!(table.paste_v_keycode(), 60);
}

#[test]
fn held_interfering_modifiers_excludes_lock_modifiers_and_kept_masks() {
    let table = sample_us_keymap();
    let mut bits = [0u8; 32];
    for code in [
        kc::LEFT_SHIFT,
        kc::LEFT_CONTROL,
        kc::LEFT_ALT,
        kc::CAPS_LOCK,
        kc::NUM_LOCK,
    ] {
        bits[usize::from(code / 8)] |= 1 << (code % 8);
    }

    assert!(table.is_control_held(&bits));
    let for_paste = table.held_interfering_modifiers(&bits, mod_bits::CONTROL);
    assert_eq!(for_paste, vec![kc::LEFT_SHIFT, kc::LEFT_ALT]);

    let for_typing = table.held_interfering_modifiers(&bits, mod_bits::NONE);
    assert_eq!(
        for_typing,
        vec![kc::LEFT_SHIFT, kc::LEFT_CONTROL, kc::LEFT_ALT]
    );
}

#[test]
fn planning_assigns_empty_scratch_slots_batches_overflow_and_coalesces_restore_patches() {
    let min_kc = 8u8;
    let max_kc = 255u8;
    let width = 4usize;
    let count = usize::from(max_kc - min_kc) + 1;
    let mut keysyms = vec![0x0100_7777u32; count * width];
    for empty_code in [254u8, 255u8] {
        let idx = usize::from(empty_code - min_kc) * width;
        keysyms[idx..idx + width].fill(0);
    }
    let idx_a = usize::from(38u8 - min_kc) * width;
    keysyms[idx_a] = u32::from('a');
    keysyms[idx_a + 1] = u32::from('A');

    let table = KeymapTable::from_x11_tables(min_kc, max_kc, width as u8, keysyms, 1, &[]);
    assert_eq!(table.scratch_candidates(), vec![255, 254]);

    let batches = table.plan_typing("a你好好\n世", false, 0).unwrap();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].temp_slots.len(), 2);
    assert_eq!(batches[0].temp_slots[0].keycode, 255);
    assert_eq!(batches[0].temp_slots[0].keysym, 0x0100_4F60);
    assert_eq!(batches[0].temp_slots[1].keycode, 254);
    assert_eq!(batches[0].temp_slots[1].keysym, 0x0100_597D);
    assert_eq!(
        batches[0].strokes,
        vec![
            KeyStroke {
                keycode: 38,
                shift: false
            },
            KeyStroke {
                keycode: 255,
                shift: false
            },
            KeyStroke {
                keycode: 254,
                shift: false
            },
            KeyStroke {
                keycode: 254,
                shift: false
            },
        ]
    );
    assert_eq!(batches[1].temp_slots.len(), 2);
    assert_eq!(batches[1].temp_slots[0].keysym, keysym::LINEFEED);
    assert_eq!(batches[1].temp_slots[1].keysym, 0x0100_4E16);

    let apply = table.apply_patches(&batches[0].temp_slots);
    assert_eq!(apply.len(), 1);
    assert_eq!(apply[0].first_keycode, 254);
    assert_eq!(apply[0].keycode_count, 2);
    assert_eq!(apply[0].keysyms_per_keycode, 4);
    assert_eq!(
        apply[0].keysyms,
        vec![
            0x0100_597D,
            0x0100_597D,
            0x0100_597D,
            0x0100_597D,
            0x0100_4F60,
            0x0100_4F60,
            0x0100_4F60,
            0x0100_4F60,
        ]
    );

    let restore = table.restore_patches(&batches[0].temp_slots);
    assert_eq!(restore.len(), 1);
    assert_eq!(restore[0].first_keycode, 254);
    assert_eq!(restore[0].keycode_count, 2);
    assert_eq!(restore[0].keysyms, vec![0; 8]);
}

#[test]
fn non_primary_xkb_group_routes_characters_through_temporary_slots() {
    let table = sample_us_keymap();
    let batches = table.plan_typing("a", false, 1).unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].temp_slots.len(), 1);
    assert_eq!(batches[0].temp_slots[0].keysym, u32::from('a'));
    assert_eq!(active_group_from_state(0), 0);
    assert_eq!(active_group_from_state(1 << 13), 1);
    assert_eq!(active_group_from_state(3 << 13), 3);
}

#[test]
fn x11_and_wayland_paste_plans_cover_every_supported_shortcut_and_held_modifiers() {
    assert_eq!(
        SUPPORTED_PASTE_SHORTCUTS,
        &[
            PasteShortcut::Standard,
            PasteShortcut::CtrlShiftV,
            PasteShortcut::ShiftInsert,
        ]
    );

    let table = sample_us_keymap();
    let none_held = [0u8; 32];

    let std_plan = table.plan_paste(PasteShortcut::Standard, &none_held);
    assert_eq!(
        std_plan,
        PastePlan {
            release_modifiers: Vec::new(),
            press_modifiers: vec![kc::LEFT_CONTROL],
            key: 55,
        }
    );
    assert_eq!(std_plan.synthesized_keycodes(), vec![kc::LEFT_CONTROL, 55]);

    let ctrl_shift_v = table.plan_paste(PasteShortcut::CtrlShiftV, &none_held);
    assert_eq!(
        ctrl_shift_v,
        PastePlan {
            release_modifiers: Vec::new(),
            press_modifiers: vec![kc::LEFT_CONTROL, kc::LEFT_SHIFT],
            key: 55,
        }
    );
    assert_eq!(
        ctrl_shift_v.synthesized_keycodes(),
        vec![kc::LEFT_CONTROL, kc::LEFT_SHIFT, 55]
    );

    let shift_insert = table.plan_paste(PasteShortcut::ShiftInsert, &none_held);
    assert_eq!(
        shift_insert,
        PastePlan {
            release_modifiers: Vec::new(),
            press_modifiers: vec![kc::LEFT_SHIFT],
            key: kc::INSERT,
        }
    );
    assert_eq!(
        shift_insert.synthesized_keycodes(),
        vec![kc::LEFT_SHIFT, kc::INSERT]
    );

    let mut held = [0u8; 32];
    for code in [kc::RIGHT_CONTROL, kc::LEFT_ALT, kc::CAPS_LOCK] {
        held[usize::from(code / 8)] |= 1 << (code % 8);
    }
    assert_eq!(
        table.plan_paste(PasteShortcut::CtrlShiftV, &held),
        PastePlan {
            release_modifiers: vec![kc::LEFT_ALT],
            press_modifiers: vec![kc::LEFT_SHIFT],
            key: 55,
        }
    );
    assert_eq!(
        table.plan_paste(PasteShortcut::ShiftInsert, &held),
        PastePlan {
            release_modifiers: vec![kc::RIGHT_CONTROL, kc::LEFT_ALT],
            press_modifiers: vec![kc::LEFT_SHIFT],
            key: kc::INSERT,
        }
    );

    let mut shift_held = [0u8; 32];
    shift_held[usize::from(kc::RIGHT_SHIFT / 8)] |= 1 << (kc::RIGHT_SHIFT % 8);
    assert!(table.is_shift_held(&shift_held));
    assert_eq!(
        table.plan_paste(PasteShortcut::ShiftInsert, &shift_held),
        PastePlan {
            release_modifiers: Vec::new(),
            press_modifiers: Vec::new(),
            key: kc::INSERT,
        }
    );

    assert_eq!(
        paste_keysym_chord(PasteShortcut::Standard),
        PasteKeysymChord {
            modifiers: &[keysym::CONTROL_L],
            key: keysym::V_LOWER,
        }
    );
    assert_eq!(
        paste_keysym_chord(PasteShortcut::CtrlShiftV),
        PasteKeysymChord {
            modifiers: &[keysym::CONTROL_L, keysym::SHIFT_L],
            key: keysym::V_LOWER,
        }
    );
    assert_eq!(
        paste_keysym_chord(PasteShortcut::ShiftInsert),
        PasteKeysymChord {
            modifiers: &[keysym::SHIFT_L],
            key: keysym::INSERT,
        }
    );
}
