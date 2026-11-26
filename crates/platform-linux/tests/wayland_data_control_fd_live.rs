#![cfg(target_os = "linux")]

//! Integration test verifying that the Wayland data-control clipboard client only consumes
//! ancillary pipe FDs for `send` events emitted by retired `data_source` objects.

mod wayland_live_support;

use dictation_api::TextInjector;
use dictation_types::{InsertMethod, PasteShortcut};
use platform_linux::WaylandTextInjector;
use wayland_live_support::mock_remote_desktop_portal::{
    RemoteDesktopState, RunningRemoteDesktopPortal,
};
use wayland_live_support::mock_wayland::{MockProtocol, MockWaylandCompositor};
use wayland_live_support::{TestSessionBus, fast_insertion_tuning, fast_wayland_tuning};

#[test]
fn ext_data_control_only_consumes_fd_for_retired_data_source_send() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ExtDataControlFdAlign");
    let _portal =
        RunningRemoteDesktopPortal::start(bus.address(), &dest, RemoteDesktopState::default());
    let compositor = MockWaylandCompositor::start(MockProtocol::ExtDataControl, Vec::new());

    let injector = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &dest,
        Some(compositor.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .unwrap();

    injector
        .insert("keep-my-fd", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(
        compositor
            .read_active_source_after_opcode_zero_events("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"keep-my-fd".as_slice())
    );

    compositor.hold_source_delete_id(true);
    injector
        .insert("second-source", InsertMethod::CopyOnly)
        .unwrap();
    let read = compositor
        .read_active_source_after_stale_send("text/plain;charset=utf-8")
        .expect("both stale and fresh send requests must complete");
    assert_eq!(
        read.stale.as_deref(),
        Some(b"".as_slice()),
        "stale retired data_source.send FD must be closed immediately"
    );
    assert_eq!(
        read.fresh.as_deref(),
        Some(b"second-source".as_slice()),
        "active data_source.send must receive its own FD"
    );

    let deleted = compositor.release_held_delete_ids();
    assert!(!deleted.is_empty());
    compositor.hold_source_delete_id(false);
    injector
        .insert("after-recycle", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(
        compositor
            .read_active_source_after_opcode_zero_events("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"after-recycle".as_slice())
    );
}
