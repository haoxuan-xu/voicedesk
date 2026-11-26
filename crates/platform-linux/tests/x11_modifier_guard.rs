//! Deterministic tests for X11 [`ModifierReleaseGuard`] covering physical vs XTest keyboard
//! state transitions and directional suppression interactions with [`X11HotkeySource`].

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    AppResult, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, ModifierKey, ShortcutId,
    ShortcutState,
};
use platform_linux::x11::keys::{X11Keycode, kc};
use platform_linux::x11::modifier_guard::{ModifierBackend, ModifierReleaseGuard, SlaveKeymaps};
use platform_linux::x11::{
    InputEvent, InputKind, KeyDirection, SyntheticKeySuppression, X11HotkeySource,
};

const WINDOW_MS: u64 = 100;
const ARRIVES: Duration = Duration::from_secs(2);

#[derive(Default)]
struct FakeXServerState {
    physical: [u8; 32],
    xtest: [u8; 32],
    /// When true, XTest key release also clears the master view of a physically held key until
    /// re-pressed (modeling an alternate X11 server where XTest release takes effect on master).
    /// When false, models a standard X11 server where `XTestFakeKeyEvent(KeyRelease)` on a key
    /// not held by the XTest slave device is dropped.
    xtest_release_clears_master: bool,
    master_cleared: [u8; 32],
    faked: Vec<(X11Keycode, bool)>,
    /// For each `fake_key` call: `(keycode, press, down_active, up_active)` observed while
    /// `fake_key` executed.
    suppression_during_fake: Vec<(X11Keycode, bool, bool, bool)>,
}

impl FakeXServerState {
    fn set_bit(bits: &mut [u8; 32], keycode: X11Keycode, down: bool) {
        let byte = usize::from(keycode / 8);
        let mask = 1u8 << (keycode % 8);
        if down {
            bits[byte] |= mask;
        } else {
            bits[byte] &= !mask;
        }
    }

    fn get_bit(bits: &[u8; 32], keycode: X11Keycode) -> bool {
        let byte = usize::from(keycode / 8);
        let mask = 1u8 << (keycode % 8);
        bits[byte] & mask != 0
    }

    fn master_keymap(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = (self.physical[i] & !self.master_cleared[i]) | self.xtest[i];
        }
        out
    }

    fn physical_press(&mut self, keycode: X11Keycode) {
        Self::set_bit(&mut self.physical, keycode, true);
        Self::set_bit(&mut self.master_cleared, keycode, false);
    }

    fn physical_release(&mut self, keycode: X11Keycode) {
        Self::set_bit(&mut self.physical, keycode, false);
        Self::set_bit(&mut self.master_cleared, keycode, false);
    }

    fn xtest_press(&mut self, keycode: X11Keycode) {
        Self::set_bit(&mut self.xtest, keycode, true);
        Self::set_bit(&mut self.master_cleared, keycode, false);
    }

    fn master_down(&self, keycode: X11Keycode) -> bool {
        Self::get_bit(&self.master_keymap(), keycode)
    }

    fn xtest_down(&self, keycode: X11Keycode) -> bool {
        Self::get_bit(&self.xtest, keycode)
    }
}

#[derive(Clone)]
struct FakeXServer {
    state: Arc<Mutex<FakeXServerState>>,
    suppression: Option<Arc<SyntheticKeySuppression>>,
}

impl Default for FakeXServer {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeXServerState::default())),
            suppression: None,
        }
    }
}

impl FakeXServer {
    fn with_suppression(suppression: Arc<SyntheticKeySuppression>) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeXServerState::default())),
            suppression: Some(suppression),
        }
    }
}

impl ModifierBackend for FakeXServer {
    fn query_master_keymap(&self) -> AppResult<[u8; 32]> {
        Ok(self.state.lock().unwrap().master_keymap())
    }

    fn query_slave_keymaps(&self) -> Option<SlaveKeymaps> {
        let state = self.state.lock().unwrap();
        Some(SlaveKeymaps {
            physical: state.physical,
            xtest: state.xtest,
        })
    }

    fn fake_key(&self, keycode: X11Keycode, press: bool) -> AppResult<()> {
        let mut state = self.state.lock().unwrap();
        state.faked.push((keycode, press));
        if let Some(suppression) = &self.suppression {
            let down_active = suppression.is_suppressed(keycode, KeyDirection::Down, u64::MAX, 0);
            let up_active = suppression.is_suppressed(keycode, KeyDirection::Up, u64::MAX, 0);
            state
                .suppression_during_fake
                .push((keycode, press, down_active, up_active));
        }
        if press {
            FakeXServerState::set_bit(&mut state.xtest, keycode, true);
            FakeXServerState::set_bit(&mut state.master_cleared, keycode, false);
        } else if FakeXServerState::get_bit(&state.xtest, keycode) {
            FakeXServerState::set_bit(&mut state.xtest, keycode, false);
        } else if state.xtest_release_clears_master
            && FakeXServerState::get_bit(&state.physical, keycode)
        {
            FakeXServerState::set_bit(&mut state.master_cleared, keycode, true);
        }
        Ok(())
    }

    fn flush(&self) -> AppResult<()> {
        Ok(())
    }

    fn sync(&self) -> AppResult<()> {
        Ok(())
    }
}

fn recv_shortcut(rx: &mpsc::Receiver<HotkeyNotice>) -> (String, ShortcutState) {
    match rx.recv_timeout(ARRIVES).expect("expected shortcut notice") {
        HotkeyNotice::Shortcut(ev) => (ev.binding_id.as_str().to_owned(), ev.state),
        HotkeyNotice::WatchingStopped => panic!("unexpected WatchingStopped"),
    }
}

#[test]
fn modifier_guard_does_not_stick_physical_key_or_swallow_release_when_xtest_release_is_ignored() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let server = FakeXServer::with_suppression(Arc::clone(&suppression));
    server
        .state
        .lock()
        .unwrap()
        .physical_press(kc::RIGHT_CONTROL);

    let source = X11HotkeySource::unwatched_with_suppression(Arc::clone(&suppression), WINDOW_MS);
    source
        .register(HotkeyBinding::standalone_modifier(
            ShortcutId::new("dictate"),
            ModifierKey::RightControl,
            HotkeyTriggerMode::HoldToTalk,
        ))
        .unwrap();
    let (tx, rx) = mpsc::channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_CONTROL,
            repeat: false,
        },
        10,
    ));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Pressed)
    );

    let guard =
        ModifierReleaseGuard::release(server.clone(), vec![kc::RIGHT_CONTROL], &suppression)
            .unwrap();

    assert!(
        !suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Up, 15, WINDOW_MS),
        "ineffective XTest release must not keep KeyUp suppressed during typing"
    );

    drop(guard);

    {
        let state = server.state.lock().unwrap();
        assert!(
            !state.xtest_down(kc::RIGHT_CONTROL),
            "XTest slave must not hold RightControl after guard drop: faked={:?}",
            state.faked
        );
        assert!(
            !state.faked.contains(&(kc::RIGHT_CONTROL, true)),
            "must not synthesize KeyPress when XTest release had no effect: faked={:?}",
            state.faked
        );
    }

    server
        .state
        .lock()
        .unwrap()
        .physical_release(kc::RIGHT_CONTROL);
    assert!(
        !server.state.lock().unwrap().master_down(kc::RIGHT_CONTROL),
        "RightControl must not remain stuck down on the X server after physical release"
    );

    source.handle_input(InputEvent::new(
        InputKind::KeyUp {
            keycode: kc::RIGHT_CONTROL,
        },
        20,
    ));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Released)
    );
}

#[test]
fn modifier_guard_does_not_repress_when_physical_key_is_released_during_guard() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let server = FakeXServer::with_suppression(Arc::clone(&suppression));
    {
        let mut state = server.state.lock().unwrap();
        state.xtest_release_clears_master = true;
        state.physical_press(kc::RIGHT_CONTROL);
    }

    let guard =
        ModifierReleaseGuard::release(server.clone(), vec![kc::RIGHT_CONTROL], &suppression)
            .unwrap();
    assert!(!server.state.lock().unwrap().master_down(kc::RIGHT_CONTROL));
    assert!(!suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Up, u64::MAX, 0));
    assert!(!suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, u64::MAX, 0));

    server
        .state
        .lock()
        .unwrap()
        .physical_release(kc::RIGHT_CONTROL);
    drop(guard);

    let state = server.state.lock().unwrap();
    assert!(
        !state.master_down(kc::RIGHT_CONTROL),
        "must not re-press a physical modifier that was already released before drop"
    );
    assert!(
        !state.faked.contains(&(kc::RIGHT_CONTROL, true)),
        "must not emit synthetic KeyPress when physical key is no longer held: {:?}",
        state.faked
    );
}

#[test]
fn modifier_guard_represses_still_held_physical_key_only_suppressing_down() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let server = FakeXServer::with_suppression(Arc::clone(&suppression));
    {
        let mut state = server.state.lock().unwrap();
        state.xtest_release_clears_master = true;
        state.physical_press(kc::RIGHT_CONTROL);
    }

    let guard =
        ModifierReleaseGuard::release(server.clone(), vec![kc::RIGHT_CONTROL], &suppression)
            .unwrap();
    assert!(!server.state.lock().unwrap().master_down(kc::RIGHT_CONTROL));

    drop(guard);

    let state = server.state.lock().unwrap();
    assert!(
        state.master_down(kc::RIGHT_CONTROL),
        "still-held physical modifier cleared by XTest should be restored on drop"
    );
    assert_eq!(
        state.suppression_during_fake,
        vec![
            (kc::RIGHT_CONTROL, false, false, true),
            (kc::RIGHT_CONTROL, true, true, false),
        ],
        "release must suppress only Up and drop re-press must suppress only Down"
    );
}

#[test]
fn modifier_guard_restores_xtest_only_held_modifier_and_only_suppresses_down_on_drop() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let server = FakeXServer::with_suppression(Arc::clone(&suppression));
    server.state.lock().unwrap().xtest_press(kc::LEFT_ALT);

    let guard =
        ModifierReleaseGuard::release(server.clone(), vec![kc::LEFT_ALT], &suppression).unwrap();
    assert!(!server.state.lock().unwrap().master_down(kc::LEFT_ALT));

    drop(guard);

    let state = server.state.lock().unwrap();
    assert!(
        state.master_down(kc::LEFT_ALT),
        "modifier held purely on XTest (such as in a headless test display) must be restored on drop"
    );
    assert_eq!(
        state.suppression_during_fake,
        vec![
            (kc::LEFT_ALT, false, false, true),
            (kc::LEFT_ALT, true, true, false),
        ]
    );
}

#[test]
fn suppression_is_directional_and_down_guard_never_swallows_physical_key_up() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let down_guard = suppression.guard_direction([kc::RIGHT_CONTROL], KeyDirection::Down);
    assert!(suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 10, WINDOW_MS));
    assert!(
        !suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Up, 10, WINDOW_MS),
        "suppressing synthetic KeyDown must never suppress physical KeyUp"
    );
    down_guard.finish_at(20);
    assert!(suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 50, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Up, 50, WINDOW_MS));

    let up_guard = suppression.guard_direction([kc::LEFT_ALT], KeyDirection::Up);
    assert!(suppression.is_suppressed(kc::LEFT_ALT, KeyDirection::Up, 10, WINDOW_MS));
    assert!(
        !suppression.is_suppressed(kc::LEFT_ALT, KeyDirection::Down, 10, WINDOW_MS),
        "suppressing synthetic KeyUp must never suppress physical KeyDown"
    );
    up_guard.cancel();
    assert!(
        !suppression.is_suppressed(kc::LEFT_ALT, KeyDirection::Up, 10, WINDOW_MS),
        "cancelling an ineffective guard must leave no trailing window"
    );

    let source = X11HotkeySource::unwatched_with_suppression(Arc::clone(&suppression), WINDOW_MS);
    source
        .register(HotkeyBinding::standalone_modifier(
            ShortcutId::new("dictate"),
            ModifierKey::RightControl,
            HotkeyTriggerMode::HoldToTalk,
        ))
        .unwrap();
    let (tx, rx) = mpsc::channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_CONTROL,
            repeat: false,
        },
        300,
    ));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Pressed)
    );

    let repress_guard = suppression.guard_direction([kc::RIGHT_CONTROL], KeyDirection::Down);
    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_CONTROL,
            repeat: false,
        },
        310,
    ));
    repress_guard.finish_at(312);

    source.handle_input(InputEvent::new(
        InputKind::KeyUp {
            keycode: kc::RIGHT_CONTROL,
        },
        315,
    ));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Released)
    );
}
