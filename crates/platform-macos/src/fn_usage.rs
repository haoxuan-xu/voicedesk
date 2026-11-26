//! The Globe key setting as macOS keeps it. Changing it so that it applies at once takes the
//! entry point System Settings itself calls, which is not public; it is looked up when the
//! program runs, and its absence only leaves the setting as it is. Writing the preference alone
//! is not read until the user logs in again.

use std::ffi::c_void;

use objc2_core_foundation::{
    CFPreferencesCopyValue, CFPreferencesSetValue, CFPreferencesSynchronize, CFString,
    kCFPreferencesAnyHost, kCFPreferencesCurrentUser,
};

use crate::globe_action::FnUsage;

const CARBON: &std::ffi::CStr = c"/System/Library/Frameworks/Carbon.framework/Carbon";
const DOMAIN: &str = "com.apple.HIToolbox";
const KEY: &str = "AppleFnUsageType";

type Get = unsafe extern "C" fn() -> i32;
type Update = unsafe extern "C" fn(i32);

pub struct MacosFnUsage {
    entry_points: Option<(Get, Update)>,
}

fn symbol(library: *mut c_void, name: &std::ffi::CStr) -> Option<*mut c_void> {
    // SAFETY: `library` came from dlopen and `name` is a terminated string.
    let found = unsafe { libc::dlsym(library, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

impl MacosFnUsage {
    pub fn new() -> Self {
        // SAFETY: a terminated path to a system framework, opened lazily and kept open.
        let carbon = unsafe { libc::dlopen(CARBON.as_ptr(), libc::RTLD_LAZY) };
        let entry_points = (!carbon.is_null())
            .then(|| {
                symbol(carbon, c"TISGetFnUsageType").zip(symbol(carbon, c"TISUpdateFnUsageType"))
            })
            .flatten()
            .map(|(get, update)| {
                // SAFETY: the two entry points take and return a C int, as System Settings
                unsafe {
                    (
                        std::mem::transmute::<*mut c_void, Get>(get),
                        std::mem::transmute::<*mut c_void, Update>(update),
                    )
                }
            });
        Self { entry_points }
    }
}

impl Default for MacosFnUsage {
    fn default() -> Self {
        Self::new()
    }
}

/// Read again each time: preferences of another program are cached for the life of this one.
fn synchronize(domain: &CFString) {
    // SAFETY: constant strings the system defines.
    let (user, host) = unsafe { (kCFPreferencesCurrentUser, kCFPreferencesAnyHost) };
    CFPreferencesSynchronize(domain, user, host);
}

impl FnUsage for MacosFnUsage {
    fn get(&self) -> Option<i32> {
        // SAFETY: takes nothing and returns the setting.
        self.entry_points.map(|(get, _)| unsafe { get() })
    }

    fn set(&self, value: i32) {
        if let Some((_, update)) = self.entry_points {
            // SAFETY: takes the setting's value, as System Settings passes it.
            unsafe { update(value) };
        }
    }

    fn is_stored(&self) -> bool {
        let domain = CFString::from_static_str(DOMAIN);
        synchronize(&domain);
        // SAFETY: constant strings the system defines.
        let (user, host) = unsafe { (kCFPreferencesCurrentUser, kCFPreferencesAnyHost) };
        CFPreferencesCopyValue(&CFString::from_static_str(KEY), &domain, user, host).is_some()
    }

    fn forget(&self) {
        let domain = CFString::from_static_str(DOMAIN);
        // SAFETY: valid strings, and no value removes the key.
        unsafe {
            CFPreferencesSetValue(
                &CFString::from_static_str(KEY),
                None,
                &domain,
                kCFPreferencesCurrentUser,
                kCFPreferencesAnyHost,
            );
        }
        synchronize(&domain);
    }
}
