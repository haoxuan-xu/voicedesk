#![cfg(target_os = "linux")]

//! Real headless Wayland compositor integration tests verifying our pure-Rust Wayland
//! data-control wire client (`zwlr_data_control_manager_v1`) against a real compositor and real
//! external clipboard clients (`wl-copy` / `wl-paste`).

mod wayland_live_support;

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dictation_api::TextInjector;
use dictation_types::{InsertMethod, PasteRead, PasteShortcut};
use platform_linux::keysym;
use platform_linux::{WaylandClipboardSupport, WaylandTextInjector};
use wayland_live_support::mock_remote_desktop_portal::{
    RemoteDesktopState, RunningRemoteDesktopPortal,
};
use wayland_live_support::sway_compositor::{
    HeadlessCompositor, read_clipboard_at, set_external_clipboard_detached,
};
use wayland_live_support::{TestSessionBus, fast_insertion_tuning, fast_wayland_tuning};

#[test]
#[ignore = "requires sway and wl-clipboard"]
fn real_headless_compositor_copy_paste_read_detection_restore_and_steal() {
    let mut compositor = HeadlessCompositor::start().expect(
        "sway, wl-copy, and wl-paste must be installed to run live Wayland clipboard tests",
    );

    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("RealCompositorClipboard");
    let portal =
        RunningRemoteDesktopPortal::start(bus.address(), &dest, RemoteDesktopState::default());

    compositor.set_external_clipboard("text/plain;charset=utf-8", "原始剪贴板-original".as_bytes());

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
        WaylandClipboardSupport::WlrDataControl
    );

    let runtime_dir = compositor.runtime_dir().to_path_buf();
    let display_name = compositor.display_name().to_owned();
    let read_back: Arc<Mutex<Option<Vec<u8>>>> = Arc::new(Mutex::new(None));
    let read_back_hook = Arc::clone(&read_back);
    portal.state.lock().unwrap().on_keysym = Some(Arc::new(move |sym, state| {
        if sym == keysym::V_LOWER as i32 && state == 1 {
            let rd = runtime_dir.clone();
            let disp = display_name.clone();
            let slot = Arc::clone(&read_back_hook);
            thread::spawn(move || {
                *slot.lock().unwrap() = read_clipboard_at(&rd, &disp, "text/plain;charset=utf-8");
            });
        }
    }));

    let dictated = "你好 Wayland\n第二行 🚀";
    let outcome = injector
        .insert(dictated, InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
    assert_eq!(outcome.paste_read, Some(PasteRead::Read));
    assert!(outcome.clipboard_restored);
    assert_eq!(
        read_back.lock().unwrap().as_deref(),
        Some(dictated.as_bytes())
    );

    assert_eq!(
        compositor
            .read_clipboard("text/plain;charset=utf-8")
            .as_deref(),
        Some("原始剪贴板-original".as_bytes())
    );

    portal.state.lock().unwrap().on_keysym = None;
    let unread = injector
        .insert("nobody-reads-this", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(unread.paste_read, Some(PasteRead::Unread));
    assert!(unread.clipboard_restored);
    assert_eq!(
        compositor
            .read_clipboard("text/plain;charset=utf-8")
            .as_deref(),
        Some("原始剪贴板-original".as_bytes())
    );

    let runtime_dir = compositor.runtime_dir().to_path_buf();
    let display_name = compositor.display_name().to_owned();
    let thief_holder: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let thief_hook = Arc::clone(&thief_holder);
    portal.state.lock().unwrap().on_keysym = Some(Arc::new(move |sym, state| {
        if sym == keysym::V_LOWER as i32 && state == 1 {
            let child = set_external_clipboard_detached(
                &runtime_dir,
                &display_name,
                "text/plain;charset=utf-8",
                b"stolen-by-other-app",
            );
            *thief_hook.lock().unwrap() = Some(child);
            thread::sleep(Duration::from_millis(60));
        }
    }));

    let stolen = injector
        .insert("will-be-replaced", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert!(!stolen.clipboard_restored);
    assert!(stolen.diagnostic.is_some());
    assert_eq!(
        compositor
            .read_clipboard("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"stolen-by-other-app".as_slice())
    );
    if let Some(mut thief) = thief_holder.lock().unwrap().take() {
        let _ = thief.kill();
        let _ = thief.wait();
    }

    let copied = injector
        .insert("copied-to-real-compositor", InsertMethod::CopyOnly)
        .unwrap();
    assert_eq!(copied.method_used, InsertMethod::CopyOnly);
    assert_eq!(
        compositor
            .read_clipboard("text/plain;charset=utf-8")
            .as_deref(),
        Some(b"copied-to-real-compositor".as_slice())
    );
}

#[test]
#[ignore = "requires sway and wl-clipboard"]
fn real_headless_compositor_restores_payload_larger_than_pipe_buffer_without_deadlock() {
    let mut compositor = HeadlessCompositor::start().expect(
        "sway, wl-copy, and wl-paste must be installed to run live Wayland clipboard tests",
    );

    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("RealCompositorLargeClipboard");
    let _portal =
        RunningRemoteDesktopPortal::start(bus.address(), &dest, RemoteDesktopState::default());

    let large_payload: Vec<u8> = (0..(256 * 1024)).map(|i| b'a' + (i % 26) as u8).collect();
    compositor.set_external_clipboard("text/plain;charset=utf-8", &large_payload);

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

    let outcome = injector
        .insert("short-dictation", InsertMethod::PasteWithClipboardRestore)
        .unwrap();
    assert_eq!(outcome.paste_read, Some(PasteRead::Unread));
    assert!(outcome.clipboard_restored);
    assert_eq!(
        compositor
            .read_clipboard("text/plain;charset=utf-8")
            .as_deref(),
        Some(large_payload.as_slice())
    );
}
