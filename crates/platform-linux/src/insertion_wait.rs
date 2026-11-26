//! When the clipboard is put back after a paste: the waiting rule alone, apart from any clock
//! or X11 thread.

use std::time::{Duration, Instant};

use crate::config::InsertionTuning;
use crate::insertion_parts::OfferNews;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStep {
    Done,
    /// Check again after this duration, or earlier when new offer events arrive.
    Wait(Duration),
}

/// Computes the next wait step for a paste whose keys went out (or failed) at `started`.
///
/// Reads extend the wait by `restore_quiet_after_read_ms`, capped by `restore_unread_timeout_ms`.
/// Once the text has been read at least once, a queued follow-up paste ends the quiet wait
/// immediately; before any read occurs, queued pastes wait so the target app still sees the
/// first paste's text.
pub fn wait_step(
    tuning: &InsertionTuning,
    news: &OfferNews,
    started: Instant,
    now: Instant,
    keys_sent: bool,
) -> WaitStep {
    if news.replaced || (news.superseded && news.last_read.is_some()) {
        return WaitStep::Done;
    }
    let ms = Duration::from_millis;
    let longest = started + ms(tuning.restore_unread_timeout_ms);
    let deadline = match news.last_read {
        Some(read) => (read + ms(tuning.restore_quiet_after_read_ms)).min(longest),
        None if keys_sent => longest,
        None => started + ms(tuning.restore_after_failed_paste_ms),
    };
    match deadline.checked_duration_since(now) {
        Some(left) if !left.is_zero() => WaitStep::Wait(left),
        _ => WaitStep::Done,
    }
}
