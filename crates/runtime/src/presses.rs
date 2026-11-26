use dictation_types::{HotkeyTriggerMode, ShortcutState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Start,
    Stop,
    Cancel,
}

/// What a press of the dictation shortcut means, by its trigger mode and whether a recording
/// is under way.
pub struct PressReader {
    double_tap_within_ms: u64,
    last_tap_ms: Option<u64>,
    /// A toggle press started recording and has not been released yet.
    started_by_held_press: bool,
}

impl PressReader {
    pub fn new(double_tap_within_ms: u64) -> Self {
        Self {
            double_tap_within_ms,
            last_tap_ms: None,
            started_by_held_press: false,
        }
    }

    pub fn read(
        &mut self,
        mode: HotkeyTriggerMode,
        state: ShortcutState,
        at_ms: u64,
        recording: bool,
    ) -> Option<Press> {
        let toggle = if recording { Press::Stop } else { Press::Start };
        let pressed_to_start = state == ShortcutState::Pressed && !recording;
        let started_by_held_press = std::mem::replace(&mut self.started_by_held_press, false);
        let press = match (mode, state) {
            (HotkeyTriggerMode::HoldToTalk, ShortcutState::Pressed) if !recording => {
                Some(Press::Start)
            }
            (HotkeyTriggerMode::HoldToTalk, ShortcutState::Released) if recording => {
                Some(Press::Stop)
            }
            (HotkeyTriggerMode::HoldToTalk, ShortcutState::Interrupted) if recording => {
                Some(Press::Cancel)
            }
            (HotkeyTriggerMode::DoubleTapToggle, ShortcutState::Interrupted) => {
                self.last_tap_ms = None;
                (recording && started_by_held_press).then_some(Press::Cancel)
            }
            (_, ShortcutState::Interrupted) if recording && started_by_held_press => {
                Some(Press::Cancel)
            }
            (HotkeyTriggerMode::ToggleOnPress, ShortcutState::Pressed) => Some(toggle),
            (HotkeyTriggerMode::DoubleTapToggle, ShortcutState::Pressed) => {
                match self.last_tap_ms.take() {
                    Some(last) if at_ms.saturating_sub(last) <= self.double_tap_within_ms => {
                        Some(toggle)
                    }
                    _ => {
                        self.last_tap_ms = Some(at_ms);
                        None
                    }
                }
            }
            _ => None,
        };
        self.started_by_held_press = pressed_to_start
            && press == Some(Press::Start)
            && mode != HotkeyTriggerMode::HoldToTalk;
        press
    }
}
