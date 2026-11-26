use std::env;

/// The display server of the active desktop session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayServer {
    X11,
    Wayland,
    Unknown,
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

/// Decides which display server owns the session from its environment variables.
///
/// A Wayland session with a compatibility X11 server sets both `WAYLAND_DISPLAY` and `DISPLAY`,
/// yet global X11 keyboard interception cannot see native Wayland windows, so Wayland takes
/// precedence whenever `XDG_SESSION_TYPE` is `wayland` or `WAYLAND_DISPLAY` is set without an
/// explicit `x11` session type.
pub fn detect_display_server(
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> DisplayServer {
    if let Some(session) = non_empty(xdg_session_type) {
        if session.eq_ignore_ascii_case("wayland") {
            return DisplayServer::Wayland;
        }
        if session.eq_ignore_ascii_case("x11") {
            return if non_empty(x11_display).is_some() {
                DisplayServer::X11
            } else {
                DisplayServer::Unknown
            };
        }
    }
    if non_empty(wayland_display).is_some() {
        return DisplayServer::Wayland;
    }
    if non_empty(x11_display).is_some() {
        return DisplayServer::X11;
    }
    DisplayServer::Unknown
}

pub fn current_display_server() -> DisplayServer {
    let session = env::var("XDG_SESSION_TYPE").ok();
    let wayland = env::var("WAYLAND_DISPLAY").ok();
    let x11 = env::var("DISPLAY").ok();
    detect_display_server(session.as_deref(), wayland.as_deref(), x11.as_deref())
}
