#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::{languages, set_preferred};

pub fn uses_12_hour_clock() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        macos::uses_12_hour_clock()
    }
    #[cfg(windows)]
    {
        windows::uses_12_hour_clock()
    }
    #[cfg(target_os = "linux")]
    {
        linux::uses_12_hour_clock()
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        None
    }
}
