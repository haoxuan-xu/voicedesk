//! Foreground process elevation check for UIPI input-blocking warnings.

use crate::hook_system::{foreground_elevation, is_current_process_elevated};
use crate::insertion_parts::{ElevationCheck, is_blocked_by_elevation};

/// Checks whether the foreground window belongs to an elevated process while this process is not
/// elevated, which causes Windows UIPI to silently drop `SendInput`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemElevationCheck;

impl ElevationCheck for SystemElevationCheck {
    fn is_foreground_elevated_blocked(&self) -> bool {
        let current_elevated = is_current_process_elevated();
        if current_elevated {
            return false;
        }
        is_blocked_by_elevation(false, foreground_elevation())
    }
}
