//! Liveness tracking for Windows low-level hooks. Windows silently removes a hook that exceeds
//! `LowLevelHooksTimeout` without notifying the application, so active periods with a silent hook
//! are verified with a self-swallowed probe.

use crate::config::HotkeyTuning;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    Keyboard,
    Mouse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthAction {
    None,
    SendProbe(ProbeKind),
    HookRemoved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingProbe {
    sent_at_ms: u64,
    count_before: u64,
}

#[derive(Debug, Clone, Copy)]
struct ChannelHealth {
    last_count: u64,
    last_activity_ms: u64,
    pending: Option<PendingProbe>,
    missed_probes: u32,
}

impl ChannelHealth {
    fn new(started_ms: u64) -> Self {
        Self {
            last_count: 0,
            last_activity_ms: started_ms,
            pending: None,
            missed_probes: 0,
        }
    }

    fn observe(&mut self, now_ms: u64, count: u64) {
        if count > self.last_count {
            self.last_count = count;
            self.last_activity_ms = now_ms;
            self.pending = None;
            self.missed_probes = 0;
        }
    }

    fn check_timeout(
        &mut self,
        now_ms: u64,
        count: u64,
        foreground_accessible: bool,
        tuning: HotkeyTuning,
    ) -> bool {
        let Some(pending) = self.pending else {
            return false;
        };
        if count > pending.count_before {
            self.observe(now_ms, count);
            return false;
        }
        if now_ms.saturating_sub(pending.sent_at_ms) < tuning.hook_probe_timeout_ms {
            return false;
        }
        self.pending = None;
        if foreground_accessible {
            self.missed_probes = self.missed_probes.saturating_add(1);
            return self.missed_probes >= tuning.hook_missed_probes_before_stopped;
        }
        false
    }

    fn needs_probe(&self, now_ms: u64, user_active: bool, tuning: HotkeyTuning) -> bool {
        if self.pending.is_some() {
            return false;
        }
        if self.missed_probes > 0 {
            return true;
        }
        user_active
            && now_ms.saturating_sub(self.last_activity_ms) >= tuning.hook_silent_before_probe_ms
    }

    fn record_probe(&mut self, now_ms: u64, count_before: u64, count_after: u64) {
        if count_after > count_before {
            self.observe(now_ms, count_after);
        } else {
            self.pending = Some(PendingProbe {
                sent_at_ms: now_ms,
                count_before,
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct HookHealth {
    tuning: HotkeyTuning,
    keyboard: ChannelHealth,
    mouse: ChannelHealth,
    last_user_input_tick: Option<u32>,
}

impl HookHealth {
    pub fn new(tuning: HotkeyTuning, started_ms: u64) -> Self {
        Self {
            tuning,
            keyboard: ChannelHealth::new(started_ms),
            mouse: ChannelHealth::new(started_ms),
            last_user_input_tick: None,
        }
    }

    /// Evaluates current hook activity and decides whether a hook needs probing or has been
    /// silently removed by the system.
    pub fn poll(
        &mut self,
        now_ms: u64,
        system_last_input_tick: Option<u32>,
        foreground_accessible: bool,
        keyboard_count: u64,
        mouse_count: u64,
    ) -> HealthAction {
        self.keyboard.observe(now_ms, keyboard_count);
        self.mouse.observe(now_ms, mouse_count);

        if self
            .keyboard
            .check_timeout(now_ms, keyboard_count, foreground_accessible, self.tuning)
            || self
                .mouse
                .check_timeout(now_ms, mouse_count, foreground_accessible, self.tuning)
        {
            return HealthAction::HookRemoved;
        }

        let user_active = match (self.last_user_input_tick, system_last_input_tick) {
            (None, Some(tick)) => {
                self.last_user_input_tick = Some(tick);
                false
            }
            (Some(previous), Some(current)) if current != previous => {
                self.last_user_input_tick = Some(current);
                true
            }
            _ => false,
        };

        if !foreground_accessible {
            return HealthAction::None;
        }
        if self.keyboard.pending.is_some() || self.mouse.pending.is_some() {
            return HealthAction::None;
        }
        if self.keyboard.needs_probe(now_ms, user_active, self.tuning) {
            return HealthAction::SendProbe(ProbeKind::Keyboard);
        }
        if self.mouse.needs_probe(now_ms, user_active, self.tuning) {
            return HealthAction::SendProbe(ProbeKind::Mouse);
        }
        HealthAction::None
    }

    /// Records a successfully injected probe. `post_probe_input_tick` updates the observed
    /// `GetLastInputInfo` tick so the probe itself does not look like new user activity and
    /// prevent the system from idling.
    pub fn record_probe_sent(
        &mut self,
        kind: ProbeKind,
        now_ms: u64,
        count_before: u64,
        count_after: u64,
        post_probe_input_tick: Option<u32>,
    ) {
        if let Some(tick) = post_probe_input_tick {
            self.last_user_input_tick = Some(tick);
        }
        match kind {
            ProbeKind::Keyboard => self
                .keyboard
                .record_probe(now_ms, count_before, count_after),
            ProbeKind::Mouse => self.mouse.record_probe(now_ms, count_before, count_after),
        }
    }
}
