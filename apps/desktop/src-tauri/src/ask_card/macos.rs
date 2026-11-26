use std::sync::{Mutex, PoisonError};

use objc2::rc::Retained;
use objc2::{MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSEvent, NSEventType, NSPanel, NSResponder,
    NSStatusWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{MainThreadMarker, NSInteger, NSObject, NSPoint, NSRect, NSSize};
use tauri::WebviewWindow;

use super::{CardPlacement, position_in_work_area};

define_class!(
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VoiceDeckAskCardPanel"]
    struct AskCardPanel;

    impl AskCardPanel {
        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }

        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            false
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            match event.r#type() {
                NSEventType::LeftMouseDown => store_left_mouse_down(event),
                NSEventType::LeftMouseUp => clear_left_mouse_down(),
                _ => {}
            }
            // SAFETY: forwards every event unchanged to `NSPanel`'s superclass implementation.
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
        }
    }
);

struct MainThreadPanel(Retained<AskCardPanel>);

// SAFETY: `PANEL` is only accessed on the main thread (`create`, `show`, `hide`,
unsafe impl Send for MainThreadPanel {}

static PANEL: Mutex<Option<MainThreadPanel>> = Mutex::new(None);

struct MainThreadEvent(Retained<NSEvent>);

// SAFETY: `LAST_LEFT_MOUSE_DOWN` is only read and written on the main thread.
unsafe impl Send for MainThreadEvent {}

static LAST_LEFT_MOUSE_DOWN: Mutex<Option<MainThreadEvent>> = Mutex::new(None);

fn panel() -> Option<Retained<AskCardPanel>> {
    let guard = PANEL.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref().map(|entry| entry.0.clone())
}

fn store_left_mouse_down(event: &NSEvent) {
    *LAST_LEFT_MOUSE_DOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(MainThreadEvent(event.retain()));
}

fn take_left_mouse_down() -> Option<Retained<NSEvent>> {
    LAST_LEFT_MOUSE_DOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .map(|entry| entry.0)
}

fn clear_left_mouse_down() {
    *LAST_LEFT_MOUSE_DOWN
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = None;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DragEventCandidate {
    pub(super) is_left_mouse_down: bool,
    pub(super) window_number: NSInteger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DragEventSource {
    Current,
    Cached,
}

fn event_candidate(event: &NSEvent) -> DragEventCandidate {
    DragEventCandidate {
        is_left_mouse_down: event.r#type() == NSEventType::LeftMouseDown,
        window_number: event.windowNumber(),
    }
}

/// Chooses a `LeftMouseDown` event belonging to `panel_window_number` while the primary button is
/// still held so `performWindowDragWithEvent:` never receives an invalid event type or starts a
/// drag after the mouse button has already been released.
pub(super) fn select_drag_event_source(
    current: Option<DragEventCandidate>,
    cached: Option<DragEventCandidate>,
    panel_window_number: NSInteger,
    left_button_pressed: bool,
) -> Option<DragEventSource> {
    if !left_button_pressed {
        return None;
    }
    if let Some(event) = current
        && event.is_left_mouse_down
        && event.window_number == panel_window_number
    {
        return Some(DragEventSource::Current);
    }
    if let Some(event) = cached
        && event.is_left_mouse_down
        && event.window_number == panel_window_number
    {
        return Some(DragEventSource::Cached);
    }
    None
}

/// Converts a top-left-origin logical rectangle into bottom-left screen coordinates (points).
pub(super) fn cocoa_frame_from_top_left(
    main_screen_height_pt: f64,
    top_left_x: f64,
    top_left_y: f64,
    width: f64,
    height: f64,
) -> NSRect {
    let cocoa_y = main_screen_height_pt - (top_left_y + height);
    NSRect::new(
        NSPoint::new(top_left_x, cocoa_y),
        NSSize::new(width, height),
    )
}

/// Resizes a Cocoa frame while pinning its top-left corner so height changes after dragging expand
/// downward without moving the title area; when expanding past the bottom of `visible_area`, shifts
/// upward just enough to stay inside the visible screen without pushing the title above the top.
pub(super) fn cocoa_frame_preserving_top_left(
    current: NSRect,
    width: f64,
    height: f64,
    visible_area: Option<NSRect>,
) -> NSRect {
    let top = current.origin.y + current.size.height;
    let mut origin_y = top - height;
    if let Some(bounds) = visible_area
        && origin_y < bounds.origin.y
    {
        let max_top_origin = bounds.origin.y + bounds.size.height - height;
        let floor_y = bounds.origin.y.min(max_top_origin);
        origin_y = origin_y.max(floor_y);
    }
    NSRect::new(
        NSPoint::new(current.origin.x, origin_y),
        NSSize::new(width, height),
    )
}

pub(super) fn configure(window: &WebviewWindow, width: f64, height: f64) -> tauri::Result<()> {
    let mtm = MainThreadMarker::new().ok_or_else(|| {
        tauri::Error::Io(std::io::Error::other(
            "ask-card panel must be created on the main thread",
        ))
    })?;
    let host_window = window.ns_window()? as *const NSWindow;
    // SAFETY: `host_window` is the live window just created, accessed on the main thread.
    let host_window = unsafe { &*host_window };
    let content_view = host_window.contentView().ok_or_else(|| {
        tauri::Error::Io(std::io::Error::other(
            "ask-card host window has no contentView",
        ))
    })?;

    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    // SAFETY: standard `NSPanel` designated initializer invoked on the main thread.
    let panel: Retained<AskCardPanel> = unsafe {
        msg_send![
            AskCardPanel::alloc(mtm),
            initWithContentRect: frame,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };

    panel.setFloatingPanel(true);
    panel.setLevel(NSStatusWindowLevel);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setMovable(true);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );

    let placeholder = NSView::initWithFrame(NSView::alloc(mtm), frame);
    host_window.setContentView(Some(&placeholder));
    host_window.orderOut(None);
    panel.setContentView(Some(&content_view));

    *PANEL.lock().unwrap_or_else(PoisonError::into_inner) = Some(MainThreadPanel(panel));
    Ok(())
}

pub(super) fn apply_geometry(
    window: &WebviewWindow,
    width: f64,
    height: f64,
    placement: CardPlacement,
) {
    let Some(panel) = panel() else {
        return;
    };
    let frame = match placement {
        CardPlacement::Anchored {
            anchor: Some(anchor),
            bottom_offset,
        } => {
            let top_left = position_in_work_area(anchor, width, height, bottom_offset);
            let main_height = window
                .primary_monitor()
                .ok()
                .flatten()
                .map(|monitor| f64::from(monitor.size().height) / monitor.scale_factor())
                .filter(|&h| h.is_finite() && h > 0.0)
                .unwrap_or_else(|| f64::from(anchor.area.size.height) / anchor.scale);
            cocoa_frame_from_top_left(main_height, top_left.x, top_left.y, width, height)
        }
        CardPlacement::Anchored { anchor: None, .. } | CardPlacement::UserPositioned => {
            let current = panel.frame();
            if (current.size.width - width).abs() < 1.0
                && (current.size.height - height).abs() < 1.0
            {
                panel.invalidateShadow();
                return;
            }
            let visible_area = panel.screen().map(|screen| screen.visibleFrame());
            cocoa_frame_preserving_top_left(current, width, height, visible_area)
        }
    };
    panel.setFrame_display(frame, true);
    panel.invalidateShadow();
}

/// Displays the panel without activating the application or raising other windows.
pub(super) fn show(_window: &WebviewWindow) {
    if let Some(panel) = panel() {
        panel.orderFrontRegardless();
        panel.invalidateShadow();
    }
}

pub(super) fn hide(_window: &WebviewWindow) {
    clear_left_mouse_down();
    if let Some(panel) = panel() {
        panel.orderOut(None);
    }
}

pub(super) fn invalidate_shadow() {
    if let Some(panel) = panel() {
        panel.invalidateShadow();
    }
}

/// Hands off window movement to the Window Server via `performWindowDragWithEvent:`; because the
/// panel uses `NonactivatingPanel` and rejects key/main status, dragging does not activate the app
/// or steal focus from the foreground window.
pub(super) fn start_drag(_window: &WebviewWindow) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let Some(panel) = panel() else {
        return false;
    };
    let panel_number = panel.windowNumber();
    let current = NSApplication::sharedApplication(mtm).currentEvent();
    let cached = take_left_mouse_down();
    let left_pressed = (NSEvent::pressedMouseButtons() & 1) != 0;

    let event = match select_drag_event_source(
        current.as_deref().map(event_candidate),
        cached.as_deref().map(event_candidate),
        panel_number,
        left_pressed,
    ) {
        Some(DragEventSource::Current) => current,
        Some(DragEventSource::Cached) => cached,
        None => None,
    };
    let Some(event) = event else {
        return false;
    };
    panel.performWindowDragWithEvent(&event);
    true
}
