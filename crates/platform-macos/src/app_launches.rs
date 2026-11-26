use std::ptr::NonNull;
use std::sync::Arc;

use block2::RcBlock;
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidLaunchApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::NSNotification;

/// Calls `changed` each time an application starts or quits, for as long as the program runs.
/// The system tells of each as it happens, so nothing is looked at in between.
pub fn on_applications_changed(changed: impl Fn() + Send + Sync + 'static) {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let changed = Arc::new(changed);
    // SAFETY: names the system defines, read once they are set.
    let names = unsafe {
        [
            NSWorkspaceDidLaunchApplicationNotification,
            NSWorkspaceDidTerminateApplicationNotification,
        ]
    };
    for name in names {
        let changed = Arc::clone(&changed);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| changed());
        // SAFETY: with no queue the block runs on whichever thread posts; `changed` is Send + Sync.
        unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block);
        }
    }
}
