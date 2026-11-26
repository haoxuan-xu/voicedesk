//! X11 display connection setup, XInput2 version verification, XKB detectable auto-repeat and
//! wakeup window creation.

use dictation_types::{AppError, AppResult};
use x11rb::connection::Connection;
use x11rb::errors::{ConnectError, ConnectionError, ReplyError};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xkb;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

/// Verifies that the target X11 display is reachable and exposes XInput 2.0 or newer.
pub(crate) fn probe_display(display: Option<&str>) -> AppResult<()> {
    let (conn, _) = connect_x11(display)?;
    require_xinput2(&conn)?;
    Ok(())
}

pub(crate) fn connect_x11(display: Option<&str>) -> AppResult<(RustConnection, usize)> {
    RustConnection::connect(display).map_err(|err| match err {
        ConnectError::DisplayParsingError(_) => {
            AppError::unsupported(format!("X11 display is not available: {err}"))
        }
        other => AppError::hotkey(format!("could not connect to X11 display: {other}")),
    })
}

pub(crate) fn require_xinput2(conn: &RustConnection) -> AppResult<()> {
    let reply = conn
        .xinput_xi_query_version(2, 2)
        .map_err(|err| match err {
            ConnectionError::UnsupportedExtension => {
                AppError::unsupported("the X11 server does not support XInput2")
            }
            other => AppError::hotkey(format!("could not query XInput2 version: {other}")),
        })?
        .reply()
        .map_err(|err| match err {
            ReplyError::ConnectionError(ConnectionError::UnsupportedExtension)
            | ReplyError::X11Error(_) => {
                AppError::unsupported("the X11 server does not support XInput2")
            }
            other => AppError::hotkey(format!("could not query XInput2 version: {other}")),
        })?;
    if reply.major_version < 2 || (reply.major_version == 2 && reply.minor_version < 1) {
        return Err(AppError::unsupported(format!(
            "the X11 server provides XInput {}.{}, but 2.1 or newer is required",
            reply.major_version, reply.minor_version
        )));
    }
    Ok(())
}

pub(crate) fn enable_detectable_autorepeat(conn: &RustConnection) {
    let supported = xkb::use_extension(conn, 1, 0)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| reply.supported);
    if !supported {
        return;
    }
    let zero_ctrl = xkb::BoolCtrl::from(0u32);
    let _ = xkb::per_client_flags(
        conn,
        u16::from(xkb::ID::USE_CORE_KBD),
        xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
        xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT,
        zero_ctrl,
        zero_ctrl,
        zero_ctrl,
    )
    .ok()
    .and_then(|cookie| cookie.reply().ok());

    let map_events = xkb::EventType::NEW_KEYBOARD_NOTIFY | xkb::EventType::MAP_NOTIFY;
    let map_parts = xkb::MapPart::KEY_SYMS | xkb::MapPart::MODIFIER_MAP;
    let _ = xkb::select_events(
        conn,
        u16::from(xkb::ID::USE_CORE_KBD),
        xkb::EventType::from(0u16),
        map_events,
        map_parts,
        map_parts,
        &xkb::SelectEventsAux::new(),
    );
}

pub(crate) fn create_wake_window(
    conn: &RustConnection,
    root: xproto::Window,
) -> Result<xproto::Window, ReplyError> {
    create_input_only_window(conn, root, xproto::EventMask::NO_EVENT)
}

pub(crate) fn create_input_only_window(
    conn: &RustConnection,
    root: xproto::Window,
    event_mask: xproto::EventMask,
) -> Result<xproto::Window, ReplyError> {
    let window = conn.generate_id().map_err(|err| match err {
        x11rb::errors::ReplyOrIdError::ConnectionError(e) => ReplyError::ConnectionError(e),
        x11rb::errors::ReplyOrIdError::X11Error(e) => ReplyError::X11Error(e),
        x11rb::errors::ReplyOrIdError::IdsExhausted => {
            ReplyError::ConnectionError(ConnectionError::UnknownError)
        }
    })?;
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new().event_mask(event_mask),
    )?
    .check()?;
    Ok(window)
}

pub(crate) fn select_raw_events(
    conn: &RustConnection,
    root: xproto::Window,
) -> Result<(), ReplyError> {
    let mask = xinput::XIEventMask::RAW_KEY_PRESS
        | xinput::XIEventMask::RAW_KEY_RELEASE
        | xinput::XIEventMask::RAW_BUTTON_PRESS
        | xinput::XIEventMask::RAW_BUTTON_RELEASE;
    conn.xinput_xi_select_events(
        root,
        &[xinput::EventMask {
            deviceid: u16::from(xinput::Device::ALL_MASTER),
            mask: vec![mask],
        }],
    )?
    .check()?;
    Ok(())
}

pub(crate) fn send_wake(
    conn: &RustConnection,
    wake_window: xproto::Window,
) -> Result<(), ConnectionError> {
    let message =
        xproto::ClientMessageEvent::new(32, wake_window, xproto::AtomEnum::INTEGER, [0u32; 5]);
    conn.send_event(false, wake_window, xproto::EventMask::NO_EVENT, message)?;
    conn.flush()
}
