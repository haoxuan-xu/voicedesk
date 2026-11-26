#[cfg(windows)]
use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_STIMEFORMAT};

#[cfg(windows)]
pub(super) fn uses_12_hour_clock() -> Option<bool> {
    let format = read_time_format()?;
    format_uses_12_hour_clock(&format)
}

#[cfg(windows)]
fn read_time_format() -> Option<String> {
    // SAFETY: Null data pointer with zero length is the documented buffer-size query.
    let required = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_STIMEFORMAT,
            std::ptr::null_mut(),
            0,
        )
    };
    let len = usize::try_from(required).ok().filter(|&n| n > 0)?;
    let mut buffer = vec![0u16; len];
    // SAFETY: `buffer` has room for `required` UTF-16 code units.
    let written = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_STIMEFORMAT,
            buffer.as_mut_ptr(),
            required,
        )
    };
    let written = usize::try_from(written)
        .ok()
        .filter(|&n| n > 0 && n <= buffer.len())?;
    let end = buffer[..written]
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(written);
    String::from_utf16(&buffer[..end]).ok()
}

fn format_uses_12_hour_clock(format: &str) -> Option<bool> {
    let mut has_12_hour = false;
    for part in format.split('\'').step_by(2) {
        if part.contains('H') {
            return Some(false);
        }
        if part.contains('h') {
            has_12_hour = true;
        }
    }
    has_12_hour.then_some(true)
}

#[cfg(test)]
mod tests {
    use super::format_uses_12_hour_clock;

    #[test]
    fn detects_24_hour_time_formats() {
        assert_eq!(format_uses_12_hour_clock("HH:mm:ss"), Some(false));
        assert_eq!(format_uses_12_hour_clock("H:mm:ss"), Some(false));
        assert_eq!(format_uses_12_hour_clock("HH':'mm':'ss"), Some(false));
        assert_eq!(
            format_uses_12_hour_clock("HH 'h' mm 'min' ss 's'"),
            Some(false)
        );
        assert_eq!(format_uses_12_hour_clock("H 'o''clock' mm"), Some(false));
    }

    #[test]
    fn detects_12_hour_time_formats() {
        assert_eq!(format_uses_12_hour_clock("h:mm:ss tt"), Some(true));
        assert_eq!(format_uses_12_hour_clock("hh:mm:ss tt"), Some(true));
        assert_eq!(format_uses_12_hour_clock("tt h:mm:ss"), Some(true));
        assert_eq!(format_uses_12_hour_clock("hh':'mm':'ss tt"), Some(true));
        assert_eq!(format_uses_12_hour_clock("h 'H' mm tt"), Some(true));
        assert_eq!(format_uses_12_hour_clock("'H''H' h:mm tt"), Some(true));
    }

    #[test]
    fn returns_none_when_no_hour_specifier_is_present() {
        assert_eq!(format_uses_12_hour_clock(""), None);
        assert_eq!(format_uses_12_hour_clock("mm:ss"), None);
        assert_eq!(format_uses_12_hour_clock("'H' 'h'"), None);
    }
}
