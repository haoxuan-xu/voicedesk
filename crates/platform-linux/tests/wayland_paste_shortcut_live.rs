#![cfg(target_os = "linux")]

//! End-to-end tests verifying that [`platform_linux::WaylandTextInjector`] sends the configured
//! paste shortcut (`Ctrl+Shift+V`, `Shift+Insert`, `Standard`) over `RemoteDesktop` while keeping
//! read detection and clipboard restoration intact.

mod wayland_live_support;

use std::sync::{Arc, Mutex};

use dictation_api::TextInjector;
use dictation_types::{InsertMethod, PasteRead, PasteShortcut};
use platform_linux::{WaylandTextInjector, keysym};
use wayland_live_support::mock_remote_desktop_portal::{
    RemoteDesktopState, RunningRemoteDesktopPortal,
};
use wayland_live_support::mock_wayland::{ExternalClipEntry, MockProtocol, MockWaylandCompositor};
use wayland_live_support::{TestSessionBus, fast_insertion_tuning, fast_wayland_tuning};

#[test]
fn wayland_portal_sends_ctrl_shift_v_and_shift_insert_with_read_detection_and_restore() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("RemoteDesktopPasteShortcuts");
    let compositor = Arc::new(MockWaylandCompositor::start(
        MockProtocol::ExtDataControl,
        vec![ExternalClipEntry {
            mime: "text/plain;charset=utf-8".to_owned(),
            data: b"original-wayland".to_vec(),
        }],
    ));

    let pasted: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let comp_hook = Arc::clone(&compositor);
    let pasted_hook = Arc::clone(&pasted);
    let portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &dest,
        RemoteDesktopState {
            on_keysym: Some(Arc::new(move |sym, state| {
                if state == 1
                    && (sym == keysym::V_LOWER as i32 || sym == keysym::INSERT as i32)
                    && let Some(bytes) = comp_hook.read_active_source("text/plain;charset=utf-8")
                {
                    pasted_hook.lock().unwrap().push(bytes);
                }
            })),
            ..Default::default()
        },
    );

    let injector = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &dest,
        Some(compositor.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::CtrlShiftV,
        None,
    )
    .unwrap();

    let first = injector
        .insert("终端听写", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(first.paste_read, Some(PasteRead::Read));
    assert!(first.clipboard_restored);
    assert_eq!(
        portal.state.lock().unwrap().keysyms,
        vec![
            (keysym::CONTROL_L as i32, 1),
            (keysym::SHIFT_L as i32, 1),
            (keysym::V_LOWER as i32, 1),
            (keysym::V_LOWER as i32, 0),
            (keysym::SHIFT_L as i32, 0),
            (keysym::CONTROL_L as i32, 0),
        ]
    );
    assert_eq!(
        compositor
            .read_active_source("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"original-wayland".as_slice())
    );

    portal.state.lock().unwrap().keysyms.clear();
    injector.set_paste_shortcut(PasteShortcut::ShiftInsert);
    let second = injector
        .insert("shift-insert-text", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(second.paste_read, Some(PasteRead::Read));
    assert!(second.clipboard_restored);
    assert_eq!(
        portal.state.lock().unwrap().keysyms,
        vec![
            (keysym::SHIFT_L as i32, 1),
            (keysym::INSERT as i32, 1),
            (keysym::INSERT as i32, 0),
            (keysym::SHIFT_L as i32, 0),
        ]
    );
    assert_eq!(
        compositor
            .read_active_source("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"original-wayland".as_slice())
    );
    assert_eq!(
        *pasted.lock().unwrap(),
        vec![
            "终端听写".as_bytes().to_vec(),
            b"shift-insert-text".to_vec()
        ]
    );
}
