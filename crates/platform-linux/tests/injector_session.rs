use dictation_types::{ErrorKind, PasteShortcut};
use platform_linux::{PlatformConfig, X11TextInjector};

#[test]
fn invalid_tuning_is_rejected_before_connecting() {
    let mut tuning = PlatformConfig::bundled().unwrap().insertion;
    tuning.restore_quiet_after_read_ms = 0;
    let err = X11TextInjector::with_tuning(tuning, PasteShortcut::Standard)
        .err()
        .expect("zero wait must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn constructing_x11_injector_outside_linux_returns_unsupported() {
    let err = X11TextInjector::new(PasteShortcut::Standard)
        .err()
        .expect("X11 injector must not construct on non-Linux hosts");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}
