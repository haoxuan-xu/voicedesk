//! X11 interfering modifier release guard.
//!
//! Temporarily releases held modifiers via XTest before synthesizing keystrokes, cancels
//! suppression and skips restore for physical keys that XTest could not release, and on drop
//! re-presses only keys that remain held on their originating keyboard while suppressing only
//! `KeyDirection::Down`.

use dictation_types::AppResult;

use crate::x11::keymap::is_keycode_down;
use crate::x11::keys::X11Keycode;
use crate::x11::suppression::{KeyDirection, SyntheticKeySuppression};

/// Aggregated XInput slave keyboard bitmasks split between physical keyboards and XTest virtual
/// keyboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SlaveKeymaps {
    pub physical: [u8; 32],
    pub xtest: [u8; 32],
}

/// Low-level X11 operations used by [`ModifierReleaseGuard`] so physical vs XTest modifier
/// handling can be verified deterministically on every operating system.
pub trait ModifierBackend {
    fn query_master_keymap(&self) -> AppResult<[u8; 32]>;
    fn query_slave_keymaps(&self) -> Option<SlaveKeymaps>;
    fn fake_key(&self, keycode: X11Keycode, press: bool) -> AppResult<()>;
    fn flush(&self) -> AppResult<()>;
    fn sync(&self) -> AppResult<()>;
}

#[derive(Debug, Clone, Copy)]
struct ReleasedModifier {
    keycode: X11Keycode,
    held_on_physical: bool,
    held_on_xtest: bool,
}

/// Temporarily releases interfering held modifiers before sending synthetic keystrokes, and on
/// drop re-presses only those that were genuinely released by XTest and remain held on the
/// originating keyboard, suppressing only the synthesized direction (`Up` on release, `Down` on
/// restore).
pub struct ModifierReleaseGuard<'a, B: ModifierBackend> {
    backend: B,
    suppression: &'a SyntheticKeySuppression,
    released: Vec<ReleasedModifier>,
}

impl<'a, B: ModifierBackend> ModifierReleaseGuard<'a, B> {
    pub fn release(
        backend: B,
        held: Vec<X11Keycode>,
        suppression: &'a SyntheticKeySuppression,
    ) -> AppResult<Self> {
        if held.is_empty() {
            return Ok(Self {
                backend,
                suppression,
                released: Vec::new(),
            });
        }
        let before_slaves = backend.query_slave_keymaps();
        let mut up_guards = Vec::with_capacity(held.len());
        for &code in &held {
            up_guards.push((code, suppression.guard_direction([code], KeyDirection::Up)));
        }

        let mut sent_count = 0usize;
        let mut send_err = None;
        for &code in &held {
            if let Err(err) = backend.fake_key(code, false) {
                send_err = Some(err);
                break;
            }
            sent_count += 1;
        }
        if let Some(err) = send_err {
            for (_, guard) in up_guards.drain(sent_count..) {
                guard.cancel();
            }
            let _ = backend.flush();
            let _ = backend.sync();
            let after_master = backend.query_master_keymap().ok();
            let mut partial = Vec::new();
            for (code, guard) in up_guards {
                if after_master.is_some_and(|bits| !is_keycode_down(&bits, code)) {
                    drop(guard);
                    partial.push(record_released(code, before_slaves));
                } else {
                    guard.cancel();
                }
            }
            drop(Self {
                backend,
                suppression,
                released: partial,
            });
            return Err(err);
        }

        backend.flush()?;
        backend.sync()?;
        let after_master = backend.query_master_keymap()?;
        let mut released = Vec::with_capacity(up_guards.len());
        for (code, guard) in up_guards {
            if is_keycode_down(&after_master, code) {
                guard.cancel();
            } else {
                drop(guard);
                released.push(record_released(code, before_slaves));
            }
        }
        Ok(Self {
            backend,
            suppression,
            released,
        })
    }
}

fn record_released(keycode: X11Keycode, slaves: Option<SlaveKeymaps>) -> ReleasedModifier {
    let (held_on_physical, held_on_xtest) = match slaves {
        Some(slaves) => (
            is_keycode_down(&slaves.physical, keycode),
            is_keycode_down(&slaves.xtest, keycode),
        ),
        None => (false, false),
    };
    ReleasedModifier {
        keycode,
        held_on_physical,
        held_on_xtest,
    }
}

impl<B: ModifierBackend> Drop for ModifierReleaseGuard<'_, B> {
    fn drop(&mut self) {
        if self.released.is_empty() {
            return;
        }
        let Ok(master_now) = self.backend.query_master_keymap() else {
            return;
        };
        let slaves_now = self.backend.query_slave_keymaps();
        let mut to_repress = Vec::new();
        for entry in self.released.iter().rev() {
            if is_keycode_down(&master_now, entry.keycode) {
                continue;
            }
            let should_repress = if entry.held_on_physical {
                slaves_now.is_some_and(|slaves| is_keycode_down(&slaves.physical, entry.keycode))
            } else {
                entry.held_on_xtest
            };
            if should_repress {
                to_repress.push(entry.keycode);
            }
        }
        if to_repress.is_empty() {
            return;
        }
        let _down_guard = self
            .suppression
            .guard_direction(to_repress.iter().copied(), KeyDirection::Down);
        for &code in &to_repress {
            let _ = self.backend.fake_key(code, true);
        }
        let _ = self.backend.flush();
        let _ = self.backend.sync();
    }
}
