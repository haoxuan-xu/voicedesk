use platform_linux::{DisplayServer, detect_display_server};

#[test]
fn detects_x11_session_from_xdg_or_display() {
    assert_eq!(
        detect_display_server(Some("x11"), None, Some(":0")),
        DisplayServer::X11
    );
    assert_eq!(
        detect_display_server(Some("X11"), None, Some(":1")),
        DisplayServer::X11
    );
    assert_eq!(
        detect_display_server(None, None, Some(":99")),
        DisplayServer::X11
    );
    assert_eq!(
        detect_display_server(Some(""), Some(""), Some(" :0 ")),
        DisplayServer::X11
    );
}

#[test]
fn detects_pure_wayland_and_wayland_with_compatibility_display() {
    assert_eq!(
        detect_display_server(Some("wayland"), Some("wayland-0"), None),
        DisplayServer::Wayland
    );
    assert_eq!(
        detect_display_server(Some("Wayland"), None, None),
        DisplayServer::Wayland
    );
    assert_eq!(
        detect_display_server(Some("wayland"), Some("wayland-0"), Some(":0")),
        DisplayServer::Wayland
    );
    assert_eq!(
        detect_display_server(None, Some("wayland-0"), Some(":0")),
        DisplayServer::Wayland
    );
    assert_eq!(
        detect_display_server(None, Some("wayland-1"), None),
        DisplayServer::Wayland
    );
}

#[test]
fn detects_unknown_when_no_display_server_is_present() {
    assert_eq!(
        detect_display_server(None, None, None),
        DisplayServer::Unknown
    );
    assert_eq!(
        detect_display_server(Some("tty"), None, None),
        DisplayServer::Unknown
    );
    assert_eq!(
        detect_display_server(Some("x11"), None, None),
        DisplayServer::Unknown
    );
    assert_eq!(
        detect_display_server(Some("x11"), None, Some("   ")),
        DisplayServer::Unknown
    );
}
