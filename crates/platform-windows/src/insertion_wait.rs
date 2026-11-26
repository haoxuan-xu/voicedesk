//! Pure timing rule for restoring the clipboard after a delayed-rendered paste.

use std::time::{Duration, Instant};

use crate::config::InsertionTuning;
use crate::insertion_parts::OfferNews;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStep {
    Done,
    /// Sleep up to this duration, waking earlier if clipboard news arrives.
    Wait(Duration),
}

/// Computes the next wait step starting from `started` (when paste keys were sent or failed).
/// Once the delayed-rendered text has been read, another queued paste ends the quiet wait at
/// once; before a read arrives, a queued paste still waits so it cannot overwrite the clipboard
/// before the target window reads the first paste.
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
