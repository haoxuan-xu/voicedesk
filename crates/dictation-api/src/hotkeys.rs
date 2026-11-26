use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyNotice, KeyCaptureNotice, ShortcutId,
};

/// Receives shortcut notices one at a time, in order, on the source's own delivery thread, from
/// which it may call back into the source. Once [`HotkeySource::stop_listening`] returns it is
/// not called again; called from inside the listener, the stop notices arrive after it returns.
pub type ShortcutListener = Box<dyn FnMut(HotkeyNotice) + Send>;

/// Receives raw key capture notices one at a time, in order, on the source's own delivery thread
/// while shortcut recording is active.
pub type KeyCaptureListener = Box<dyn FnMut(KeyCaptureNotice) + Send>;

/// Global shortcuts: which ones to watch, and a listener told when one goes down or up. What a
/// press means (start, stop, toggle, double-tap) is decided by the listener, not here.
pub trait HotkeySource: Send + Sync {
    /// Replaces a binding with the same ID. Implementations reject bindings that fail
    /// [`HotkeyBinding::validate`], bindings this platform cannot watch, and bindings on the
    /// same keys as another one.
    fn register(&self, binding: HotkeyBinding) -> AppResult<()>;

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool>;

    fn clear(&self) -> AppResult<()>;

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>>;

    /// Starts watching the keyboard and sends every notice to `listener`, replacing any earlier
    /// listener. Fails, without keeping the listener, when the system denies keyboard access.
    fn listen(&self, listener: ShortcutListener) -> AppResult<()>;

    /// A press in progress is interrupted, and the listener hears that before this returns,
    /// unless this is called from inside the listener. Calling it when not watching is not an
    /// error.
    fn stop_listening(&self) -> AppResult<()>;

    /// Starts capturing raw keyboard events for shortcut recording and delivers each notice to
    /// `listener`, replacing any earlier capture listener. Backends that cannot observe arbitrary
    /// keyboard input globally (such as Wayland desktop portals) return `ErrorKind::Unsupported`.
    fn start_key_capture(&self, _listener: KeyCaptureListener) -> AppResult<()> {
        Err(AppError::unsupported(
            "this shortcut backend cannot capture raw keyboard input",
        ))
    }

    /// Stops raw keyboard capture started by [`Self::start_key_capture`]. Calling it when not
    /// capturing is not an error.
    fn stop_key_capture(&self) -> AppResult<()> {
        Ok(())
    }
}
