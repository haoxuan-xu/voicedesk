//! Conversion of local `YYYYMMDD-HHMMSS` timestamps into MS-DOS ZIP modification timestamps.

use zip::DateTime;

/// Parses a local `YYYYMMDD-HHMMSS` timestamp into a MS-DOS ZIP `DateTime` (2-second
/// resolution), falling back to `DateTime::default()` when the string is not in that format.
pub(super) fn archive_entry_datetime(timestamp: &str) -> DateTime {
    parse_local_timestamp_to_zip_datetime(timestamp).unwrap_or_default()
}

fn parse_local_timestamp_to_zip_datetime(timestamp: &str) -> Option<DateTime> {
    let (date_part, time_part) = timestamp.trim().split_once('-')?;
    if date_part.len() != 8 || time_part.len() != 6 {
        return None;
    }
    let year: u16 = date_part.get(..4)?.parse().ok()?;
    let month: u8 = date_part.get(4..6)?.parse().ok()?;
    let day: u8 = date_part.get(6..8)?.parse().ok()?;
    let hour: u8 = time_part.get(..2)?.parse().ok()?;
    let minute: u8 = time_part.get(2..4)?.parse().ok()?;
    let second: u8 = time_part.get(4..6)?.parse().ok()?;
    DateTime::from_date_and_time(year, month, day, hour, minute, second).ok()
}
