use dictation_types::HotkeyTriggerMode::{DoubleTapToggle, HoldToTalk, ToggleOnPress};
use dictation_types::ShortcutState::{Interrupted, Pressed, Released};
use runtime::{Press, PressReader};

#[test]
fn hold_to_talk_records_while_the_shortcut_is_held() {
    let mut reader = PressReader::new(400);
    assert_eq!(
        reader.read(HoldToTalk, Pressed, 0, false),
        Some(Press::Start)
    );
    assert_eq!(
        reader.read(HoldToTalk, Released, 900, true),
        Some(Press::Stop)
    );
    assert_eq!(
        reader.read(HoldToTalk, Interrupted, 950, true),
        Some(Press::Cancel)
    );
    assert_eq!(reader.read(HoldToTalk, Released, 990, false), None);
}

#[test]
fn toggle_starts_and_stops_on_presses_only() {
    let mut reader = PressReader::new(400);
    assert_eq!(
        reader.read(ToggleOnPress, Pressed, 0, false),
        Some(Press::Start)
    );
    assert_eq!(reader.read(ToggleOnPress, Released, 100, true), None);
    assert_eq!(
        reader.read(ToggleOnPress, Pressed, 2_000, true),
        Some(Press::Stop)
    );
}

#[test]
fn double_tap_toggles_on_the_second_press_in_time() {
    let mut reader = PressReader::new(400);
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 0, false), None);
    assert_eq!(
        reader.read(DoubleTapToggle, Pressed, 300, false),
        Some(Press::Start)
    );
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 1_000, true), None);
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 1_500, true), None);
    assert_eq!(
        reader.read(DoubleTapToggle, Pressed, 1_700, true),
        Some(Press::Stop)
    );
}

#[test]
fn a_toggle_press_another_key_joins_is_a_combination_and_cancels() {
    for mode in [ToggleOnPress, DoubleTapToggle] {
        let mut reader = PressReader::new(400);
        if mode == DoubleTapToggle {
            reader.read(mode, Pressed, 0, false);
        }
        assert_eq!(reader.read(mode, Pressed, 100, false), Some(Press::Start));
        assert_eq!(
            reader.read(mode, Interrupted, 150, true),
            Some(Press::Cancel)
        );
        assert_eq!(
            reader.read(mode, Pressed, 2_000, false),
            match mode {
                ToggleOnPress => Some(Press::Start),
                _ => None,
            }
        );
        assert_eq!(reader.read(mode, Released, 2_100, true), None);
        assert_eq!(
            reader.read(mode, Interrupted, 2_200, true),
            None,
            "released already"
        );
    }
}

#[test]
fn double_tap_interrupted_first_press_does_not_arm_second_press() {
    let mut reader = PressReader::new(400);
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 100, false), None);
    assert_eq!(reader.read(DoubleTapToggle, Interrupted, 140, false), None);
    assert_eq!(
        reader.read(DoubleTapToggle, Pressed, 250, false),
        None,
        "an interrupted first press must not count as the first tap"
    );
    assert_eq!(
        reader.read(DoubleTapToggle, Pressed, 450, false),
        Some(Press::Start),
        "two clean taps in time still start dictation"
    );
}

#[test]
fn long_hold_followed_by_single_tap_does_not_double_tap_when_press_timestamps_are_preserved() {
    let mut reader = PressReader::new(400);
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 0, false), None);
    assert_eq!(reader.read(DoubleTapToggle, Released, 1_000, false), None);
    assert_eq!(reader.read(DoubleTapToggle, Pressed, 1_150, false), None);
    assert_eq!(reader.read(DoubleTapToggle, Released, 1_200, false), None);
}
