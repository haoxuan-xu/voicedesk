use objc2_core_graphics::{
    CGError, CGEventTapInformation, CGEventTapLocation, CGEventTapOptions, CGEventType,
    CGGetEventTapList,
};

/// The other processes that may keep keys from the shortcuts or answer them too: each with a
/// tap, turned on, that can keep key presses, where the shortcuts' own tap is or before it. What
/// keys they answer to cannot be told, only that they watch keys.
pub fn processes_watching_keys() -> Vec<u32> {
    let keys = (1_u64 << CGEventType::KeyDown.0) | (1_u64 << CGEventType::FlagsChanged.0);
    let me = std::process::id();
    let mut processes: Vec<u32> = taps()
        .iter()
        .filter(|tap| {
            tap.enabled
                && tap.options == CGEventTapOptions::Default
                && (tap.tapPoint == CGEventTapLocation::HIDEventTap
                    || tap.tapPoint == CGEventTapLocation::SessionEventTap)
                && tap.eventsOfInterest & keys != 0
        })
        .filter_map(|tap| u32::try_from(tap.tappingProcess).ok())
        .filter(|&process| process != me)
        .collect();
    processes.sort_unstable();
    processes.dedup();
    processes
}

fn taps() -> Vec<CGEventTapInformation> {
    let mut count = 0;
    // SAFETY: with no list the call only counts the taps.
    if unsafe { CGGetEventTapList(0, std::ptr::null_mut(), &mut count) } != CGError::Success {
        return Vec::new();
    }
    // SAFETY: a plain record of numbers and flags, for which all zeros is a valid value.
    let mut list = vec![unsafe { std::mem::zeroed::<CGEventTapInformation>() }; count as usize];
    // SAFETY: the list has room for `count` taps, and the call reports how many it filled.
    if unsafe { CGGetEventTapList(count, list.as_mut_ptr(), &mut count) } != CGError::Success {
        return Vec::new();
    }
    list.truncate(count as usize);
    list
}
