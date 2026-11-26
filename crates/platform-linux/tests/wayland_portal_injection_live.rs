#![cfg(target_os = "linux")]

//! End-to-end tests for `WaylandTextInjector` against a mock `RemoteDesktop` portal over a real
//! D-Bus session bus and mock Wayland compositors (`ext-data-control-v1` and no data-control).

mod wayland_live_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::TextInjector;
use dictation_types::{ErrorKind, InsertMethod, PasteRead, PasteShortcut, PermissionKind};
use platform_linux::keysym;
use platform_linux::{WaylandClipboardSupport, WaylandTextInjector};
use wayland_live_support::mock_remote_desktop_portal::{
    RecordedSelectDevices, RemoteDesktopState, RunningRemoteDesktopPortal,
};
use wayland_live_support::mock_wayland::{ExternalClipEntry, MockProtocol, MockWaylandCompositor};
use wayland_live_support::{TestSessionBus, fast_insertion_tuning, fast_wayland_tuning};

static NEXT_TOK_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_token_file(tag: &str) -> PathBuf {
    let seq = NEXT_TOK_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!(
            "voicedeck-rd-tok-{tag}-{}-{seq}",
            std::process::id()
        ))
        .join("restore.token")
}

#[test]
fn missing_or_keyboardless_remote_desktop_portal_returns_unsupported() {
    let bus = TestSessionBus::start();
    let missing_dest = bus.unique_destination("MissingRemoteDesktop");
    let err = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        missing_dest,
        None,
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .err()
    .expect("absent RemoteDesktop portal must fail");
    assert_eq!(err.kind, ErrorKind::Unsupported);

    let ptr_dest = bus.unique_destination("PointerOnlyRemoteDesktop");
    let _portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &ptr_dest,
        RemoteDesktopState {
            available_device_types: 2,
            ..Default::default()
        },
    );
    let err = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &ptr_dest,
        None,
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .err()
    .expect("portal without keyboard support must fail");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}

#[test]
fn typing_and_replace_pending_send_expected_keysyms_and_persist_restore_token() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("RemoteDesktopTyping");
    let portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &dest,
        RemoteDesktopState {
            next_restore_tokens: vec!["tok-first".to_owned(), "tok-second".to_owned()],
            ..Default::default()
        },
    );
    let compositor = MockWaylandCompositor::start(MockProtocol::None, Vec::new());
    let token_path = temp_token_file("persist");

    let injector = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &dest,
        Some(compositor.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        Some(token_path.clone()),
    )
    .unwrap();
    assert_eq!(
        injector.clipboard_support(),
        WaylandClipboardSupport::Unavailable
    );

    assert!(portal.state.lock().unwrap().sessions_created.is_empty());

    let outcome = injector
        .insert("a中\r\n😀", InsertMethod::SimulatedTyping)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
    assert_eq!(outcome.paste_read, None);

    let expected_syms = [
        keysym::LATIN_LOWER_A as i32,
        (keysym::UNICODE_BASE | u32::from('中')) as i32,
        keysym::LINEFEED as i32,
        (keysym::UNICODE_BASE | u32::from('😀')) as i32,
    ];
    let mut expected_events = Vec::new();
    for sym in expected_syms {
        expected_events.push((sym, 1u32));
        expected_events.push((sym, 0u32));
    }
    assert_eq!(portal.state.lock().unwrap().keysyms, expected_events);
    assert!(
        !portal
            .state
            .lock()
            .unwrap()
            .keysyms
            .iter()
            .any(|&(sym, _)| sym == keysym::RETURN as i32),
        "newlines must never emit Return"
    );

    assert_eq!(fs::read_to_string(&token_path).unwrap(), "tok-first");
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(
        portal.state.lock().unwrap().select_calls,
        vec![RecordedSelectDevices {
            types: Some(1),
            persist_mode: Some(2),
            restore_token: None,
        }]
    );

    portal.state.lock().unwrap().keysyms.clear();
    injector.replace_pending("你好旧", "你好新").unwrap();
    assert_eq!(portal.state.lock().unwrap().sessions_created.len(), 1);
    assert_eq!(
        portal.state.lock().unwrap().keysyms,
        vec![
            (keysym::BACKSPACE as i32, 1),
            (keysym::BACKSPACE as i32, 0),
            ((keysym::UNICODE_BASE | u32::from('新')) as i32, 1),
            ((keysym::UNICODE_BASE | u32::from('新')) as i32, 0),
        ]
    );

    portal.state.lock().unwrap().keysyms.clear();
    let fallback = injector
        .insert("ok", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(fallback.method_used, InsertMethod::SimulatedTyping);
    assert!(!fallback.clipboard_restored);
    assert_eq!(fallback.paste_read, None);
    assert!(fallback.diagnostic.is_some());
    assert_eq!(
        injector
            .insert("x", InsertMethod::CopyOnly)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );

    drop(injector);
    let second = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &dest,
        Some(compositor.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        Some(token_path.clone()),
    )
    .unwrap();
    second.insert("z", InsertMethod::SimulatedTyping).unwrap();
    assert_eq!(
        portal.state.lock().unwrap().select_calls[1],
        RecordedSelectDevices {
            types: Some(1),
            persist_mode: Some(2),
            restore_token: Some("tok-first".to_owned()),
        }
    );
    assert_eq!(fs::read_to_string(&token_path).unwrap(), "tok-second");

    let active_handle = portal.state.lock().unwrap().sessions_created[1].clone();
    portal.emit_session_closed(&active_handle);
    std::thread::sleep(Duration::from_millis(50));
    second.insert("y", InsertMethod::SimulatedTyping).unwrap();
    assert_eq!(portal.state.lock().unwrap().sessions_created.len(), 3);

    let _ = fs::remove_dir_all(token_path.parent().unwrap());
}

#[test]
fn denied_remote_desktop_authorization_returns_portal_remote_input_permission_denied() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("RemoteDesktopDenied");
    let portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &dest,
        RemoteDesktopState {
            start_response_code: 1,
            ..Default::default()
        },
    );

    let injector = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &dest,
        None,
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .unwrap();
    let err = injector
        .insert("hi", InsertMethod::SimulatedTyping)
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::PortalRemoteInput))
    );

    {
        let mut st = portal.state.lock().unwrap();
        st.start_response_code = 0;
        st.granted_devices = Some(2);
    }
    let err = injector
        .insert("hi", InsertMethod::SimulatedTyping)
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::PortalRemoteInput))
    );
}

#[test]
fn ext_data_control_paste_saves_detects_read_and_restores_and_respects_external_steal() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ExtDataControlPaste");
    let compositor = Arc::new(MockWaylandCompositor::start(
        MockProtocol::ExtDataControl,
        vec![
            ExternalClipEntry {
                mime: "text/plain;charset=utf-8".to_owned(),
                data: b"original-utf8".to_vec(),
            },
            ExternalClipEntry {
                mime: "text/html".to_owned(),
                data: b"<b>original</b>".to_vec(),
            },
        ],
    ));

    let pasted_text: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
    let pasted_mimes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let comp_for_hook = Arc::clone(&compositor);
    let pasted_for_hook = Arc::clone(&pasted_text);
    let mimes_for_hook = Arc::clone(&pasted_mimes);

    let portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &dest,
        RemoteDesktopState {
            on_keysym: Some(Arc::new(move |sym, state| {
                if sym == keysym::V_LOWER as i32 && state == 1 {
                    *mimes_for_hook.lock().unwrap() = comp_for_hook.active_offered_mimes();
                    *pasted_for_hook.lock().unwrap() =
                        comp_for_hook.read_active_source("text/plain;charset=utf-8");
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
        PasteShortcut::Standard,
        None,
    )
    .unwrap();
    assert_eq!(
        injector.clipboard_support(),
        WaylandClipboardSupport::ExtDataControl
    );

    let outcome = injector
        .insert("听写内容", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert!(outcome.clipboard_restored);

    assert_eq!(
        portal.state.lock().unwrap().keysyms,
        vec![
            (keysym::CONTROL_L as i32, 1),
            (keysym::V_LOWER as i32, 1),
            (keysym::V_LOWER as i32, 0),
            (keysym::CONTROL_L as i32, 0),
        ]
    );
    assert_eq!(
        pasted_text.lock().unwrap().as_deref(),
        Some("听写内容".as_bytes())
    );
    assert!(
        pasted_mimes
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "x-kde-passwordManagerHint"),
        "transient paste offer must advertise privacy hint"
    );

    assert_eq!(
        compositor
            .read_active_source("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"original-utf8".as_slice())
    );
    assert_eq!(
        compositor.read_active_source("text/html").as_deref(),
        Some(b"<b>original</b>".as_slice())
    );

    let comp_for_steal = Arc::clone(&compositor);
    portal.state.lock().unwrap().on_keysym = Some(Arc::new(move |sym, state| {
        if sym == keysym::V_LOWER as i32 && state == 1 {
            comp_for_steal.steal_selection(vec![ExternalClipEntry {
                mime: "text/plain;charset=utf-8".to_owned(),
                data: b"external-new".to_vec(),
            }]);
        }
    }));

    let stolen = injector
        .insert("temp", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!stolen.clipboard_restored);
    assert!(stolen.diagnostic.is_some());

    let copied = injector
        .insert("copied-value", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(copied.method_used, InsertMethod::CopyOnly);
    assert!(
        !compositor
            .active_offered_mimes()
            .iter()
            .any(|m| m == "x-kde-passwordManagerHint")
    );
    assert_eq!(
        compositor
            .read_active_source("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"copied-value".as_slice())
    );
}

#[test]
fn ext_data_control_handles_partial_and_unreadable_snapshots_honestly() {
    let bus = TestSessionBus::start();

    let partial_dest = bus.unique_destination("ExtPartialClipboard");
    let _partial_portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &partial_dest,
        RemoteDesktopState::default(),
    );
    let partial_comp = MockWaylandCompositor::start(
        MockProtocol::ExtDataControl,
        vec![
            ExternalClipEntry {
                mime: "text/plain;charset=utf-8".to_owned(),
                data: b"safe-text".to_vec(),
            },
            ExternalClipEntry {
                mime: "application/x-private-blob".to_owned(),
                data: b"opaque".to_vec(),
            },
        ],
    );
    let partial_inj = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &partial_dest,
        Some(partial_comp.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .unwrap();
    let partial_out = partial_inj
        .insert("temp", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(partial_out.clipboard_restored);
    assert!(partial_out.diagnostic.is_some());
    assert_eq!(
        partial_comp
            .read_active_source("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"safe-text".as_slice())
    );

    let unread_dest = bus.unique_destination("ExtUnreadableClipboard");
    let _unread_portal = RunningRemoteDesktopPortal::start(
        bus.address(),
        &unread_dest,
        RemoteDesktopState::default(),
    );
    let unread_comp = MockWaylandCompositor::start(
        MockProtocol::ExtDataControl,
        vec![ExternalClipEntry {
            mime: "application/x-private-only".to_owned(),
            data: b"opaque".to_vec(),
        }],
    );
    let unread_inj = WaylandTextInjector::for_endpoints(
        Some(bus.address().to_owned()),
        &unread_dest,
        Some(unread_comp.socket_path().to_path_buf()),
        fast_insertion_tuning(),
        fast_wayland_tuning(),
        PasteShortcut::Standard,
        None,
    )
    .unwrap();
    let unread_out = unread_inj
        .insert("kept", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!unread_out.clipboard_restored);
    assert_eq!(unread_out.paste_read, None);
    assert!(unread_out.diagnostic.is_some());
}
