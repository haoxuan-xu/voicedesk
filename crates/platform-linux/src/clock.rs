use std::sync::OnceLock;
use std::time::Instant;

/// Milliseconds since this package first read the clock. Monotonic, so differences between
/// consecutive shortcut events are always non-negative.
pub fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    u64::try_from(elapsed).unwrap_or(u64::MAX)
}
