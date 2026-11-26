use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{
    AppError, AppResult, ErrorKind, InjectionWarning, InsertMethod, InsertOutcome, PasteRead,
    PasteShortcut,
};

pub use crate::clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardFormat, ClipboardSnapshot, ObservedFormat,
};
use crate::config::InsertionTuning;
pub use crate::insertion_parts::{
    Clipboard, ElevationCheck, Keyboard, OfferNews, OwnershipToken, ProcessElevation,
    SUPPORTED_PASTE_SHORTCUTS, TextOffer, is_blocked_by_elevation,
};
pub use crate::insertion_wait::{WaitStep, wait_step};
use crate::typing_edit::{grapheme_utf16_chunks, typing_edit};

type SelfAcceptsInput = Arc<dyn Fn() -> bool + Send + Sync>;

/// Text injector orchestrating clipboard snapshots, delayed-rendering read detection, synthetic
/// keystrokes, live grapheme-cluster replacements, and foreground elevation warnings.
///
/// Pastes run sequentially in FIFO order so concurrent requests never snapshot a previous
/// dictation's text or arrive out of order. A paste whose text has been read ends its quiet wait
/// immediately when another paste queues behind it.
pub struct Inserter<C, K, E> {
    clipboard: C,
    keyboard: K,
    elevation: E,
    tuning: Mutex<InsertionTuning>,
    paste_shortcut: Mutex<PasteShortcut>,
    self_accepts_input: Mutex<Option<SelfAcceptsInput>>,
    turns: Mutex<Turns>,
    turn_over: Condvar,
    /// Keeps concurrent typed/live-replacement edits from interleaving their keystrokes.
    typing: Mutex<()>,
}

#[derive(Default)]
struct Turns {
    next: u64,
    serving: u64,
    waiting: Option<Arc<TextOffer>>,
}

impl Turns {
    fn others_queued(&self) -> bool {
        self.next > self.serving + 1
    }
}

struct Turn<'a> {
    turns: &'a Mutex<Turns>,
    turn_over: &'a Condvar,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        turns.serving += 1;
        turns.waiting = None;
        self.turn_over.notify_all();
    }
}

struct Ours<'a> {
    token: OwnershipToken,
    offer: &'a TextOffer,
}

const LEFT_ALONE: &str =
    "something else changed the clipboard while pasting, so it was left as it is";
const PARTLY_PUT_BACK: &str =
    "part of the clipboard could not be read, so only the rest was put back";
const NOT_PUT_BACK: &str =
    "the clipboard held something that could not be read, so it was not put back";
const FOREGROUND_IS_SELF: &str =
    "the foreground window belongs to this application, so the text was copied instead";

fn paste_read(news: &OfferNews) -> PasteRead {
    if news.last_read.is_some() {
        PasteRead::Read
    } else if news.taken_before_keys {
        PasteRead::TakenBeforeKeys
    } else {
        PasteRead::Unread
    }
}

fn with_restore_failure(err: AppError, restore: &AppError) -> AppError {
    AppError {
        message: format!(
            "{}; putting the clipboard back failed too: {}",
            err.message, restore.message
        ),
        ..err
    }
}

impl<C: Clipboard, K: Keyboard, E: ElevationCheck> Inserter<C, K, E> {
    pub fn with_parts(
        clipboard: C,
        keyboard: K,
        elevation: E,
        tuning: InsertionTuning,
        paste_shortcut: PasteShortcut,
    ) -> Self {
        clipboard.set_open_retry(
            tuning.clipboard_open_attempts,
            tuning.clipboard_open_retry_interval_ms,
        );
        clipboard.set_read_timeout(tuning.clipboard_read_timeout_ms);
        Self {
            clipboard,
            keyboard,
            elevation,
            tuning: Mutex::new(tuning),
            paste_shortcut: Mutex::new(paste_shortcut),
            self_accepts_input: Mutex::new(None),
            turns: Mutex::new(Turns::default()),
            turn_over: Condvar::new(),
            typing: Mutex::new(()),
        }
    }

    fn turns(&self) -> MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_turn(&self) -> Turn<'_> {
        let mut turns = self.turns();
        let mine = turns.next;
        turns.next += 1;
        if let Some(offer) = &turns.waiting {
            offer.note_superseded();
        }
        while turns.serving != mine {
            turns = self
                .turn_over
                .wait(turns)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Turn {
            turns: &self.turns,
            turn_over: &self.turn_over,
        }
    }

    /// Takes effect from the next insertion on; a paste already waiting keeps its started waits.
    pub fn set_tuning(&self, tuning: InsertionTuning) {
        self.clipboard.set_open_retry(
            tuning.clipboard_open_attempts,
            tuning.clipboard_open_retry_interval_ms,
        );
        self.clipboard
            .set_read_timeout(tuning.clipboard_read_timeout_ms);
        *self.tuning.lock().unwrap_or_else(PoisonError::into_inner) = tuning;
    }

    /// Takes effect from the next paste on.
    pub fn set_paste_shortcut(&self, shortcut: PasteShortcut) {
        *self
            .paste_shortcut
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = shortcut;
    }

    fn current_paste_shortcut(&self) -> PasteShortcut {
        *self
            .paste_shortcut
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn current_tuning(&self) -> InsertionTuning {
        self.tuning
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Configures whether this application's own foreground window currently accepts pasted or
    /// typed text. When unset or returning `false`, targeting our own foreground window copies
    /// directly without waiting.
    pub fn set_self_accepts_input(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        *self
            .self_accepts_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(check));
    }

    fn self_accepts_input(&self) -> bool {
        let check = self
            .self_accepts_input
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        check.is_some_and(|check| check())
    }

    fn paste(&self, text: &str) -> AppResult<InsertOutcome> {
        let _turn = self.take_turn();
        if self.keyboard.goes_to_self() && !self.self_accepts_input() {
            return self.copy_for_self(text);
        }
        let offer = Arc::new(TextOffer::new());
        let earlier = match self.clipboard.snapshot() {
            Ok(snapshot) => snapshot,
            Err(err) if err.kind == ErrorKind::Timeout => {
                return self.copy_after_snapshot_timeout(text, &err);
            }
            Err(err) => return Err(err),
        };
        let token = match self.clipboard.offer_text(text, &offer) {
            Ok(token) => token,
            Err(err) => return Err(self.undo(err, earlier.readable(), None)),
        };
        let ours = Ours {
            token,
            offer: &offer,
        };
        let shortcut = self.current_paste_shortcut();
        offer.start_counting();
        let sent = self.keyboard.paste(shortcut);

        let partial = matches!(earlier, ClipboardSnapshot::Partial(_));
        let Some(earlier) = earlier.readable() else {
            if let Err(err) = sent {
                return Err(AppError {
                    message: format!("{}; {NOT_PUT_BACK}", err.message),
                    ..err
                });
            }
            let mut outcome = self.outcome(InsertMethod::PasteWithClipboardRestore);
            outcome.clipboard_restored = false;
            outcome.diagnostic = Some(NOT_PUT_BACK.to_owned());
            return Ok(outcome);
        };

        self.wait_for_readers(&offer, sent.is_ok());
        if let Err(err) = sent {
            return Err(self.undo(err, Some(earlier), Some(ours)));
        }

        let mut outcome = self.outcome(InsertMethod::PasteWithClipboardRestore);
        outcome.paste_read = Some(paste_read(&offer.news()));
        match self.put_back(earlier, Some(ours)) {
            Ok(true) => {
                if partial {
                    outcome.diagnostic = Some(PARTLY_PUT_BACK.to_owned());
                }
            }
            Ok(false) => {
                outcome.clipboard_restored = false;
                outcome.diagnostic = Some(LEFT_ALONE.to_owned());
            }
            Err(err) => {
                outcome.clipboard_restored = false;
                outcome.diagnostic = Some(format!(
                    "pasted, but putting the clipboard back failed: {}",
                    err.message
                ));
            }
        }
        Ok(outcome)
    }

    fn wait_for_readers(&self, offer: &Arc<TextOffer>, keys_sent: bool) {
        {
            let mut turns = self.turns();
            if turns.others_queued() {
                offer.note_superseded();
            }
            turns.waiting = Some(Arc::clone(offer));
        }
        let tuning = self.current_tuning();
        let started = Instant::now();
        loop {
            let news = offer.news();
            match wait_step(&tuning, &news, started, Instant::now(), keys_sent) {
                WaitStep::Done => return,
                WaitStep::Wait(left) => offer.wait_for_news(&news, left),
            }
        }
    }

    fn undo(
        &self,
        err: AppError,
        earlier: Option<&ClipboardContents>,
        ours: Option<Ours<'_>>,
    ) -> AppError {
        let Some(earlier) = earlier else {
            return err;
        };
        match self.put_back(earlier, ours) {
            Ok(_) => err,
            Err(restore) => with_restore_failure(err, &restore),
        }
    }

    fn put_back(&self, earlier: &ClipboardContents, ours: Option<Ours<'_>>) -> AppResult<bool> {
        let expected = match ours {
            Some(ours) => {
                if ours.offer.news().replaced {
                    return Ok(false);
                }
                Some(ours.token)
            }
            None => None,
        };
        self.clipboard.restore(earlier, expected)
    }

    /// Written directly without history-exclusion markers so clipboard history tools keep it.
    fn paste_keeping_text(&self, text: &str) -> AppResult<InsertOutcome> {
        let _turn = self.take_turn();
        if self.keyboard.goes_to_self() && !self.self_accepts_input() {
            return self.copy_for_self(text);
        }
        let shortcut = self.current_paste_shortcut();
        self.clipboard.write_text(text, false)?;
        self.keyboard.paste(shortcut)?;
        Ok(self.outcome(InsertMethod::PasteKeepingText))
    }

    fn type_text(&self, text: &str) -> AppResult<InsertOutcome> {
        if self.keyboard.goes_to_self() && !self.self_accepts_input() {
            return self.copy_for_self(text);
        }
        let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
        let chunk_units = self.current_tuning().typing_chunk_code_units;
        for chunk in grapheme_utf16_chunks(text, chunk_units) {
            self.keyboard.type_units(&chunk)?;
        }
        Ok(self.outcome(InsertMethod::SimulatedTyping))
    }

    fn replace_pending_text(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        let edit = typing_edit(previous, next);
        if edit.is_empty() {
            return Ok(self.outcome(InsertMethod::SimulatedTyping));
        }
        let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
        let tuning = self.current_tuning();
        let interval = Duration::from_millis(tuning.replace_key_interval_ms);
        let mut sent_any = false;
        let pause = |sent_any: &mut bool| {
            if *sent_any && !interval.is_zero() {
                std::thread::sleep(interval);
            }
            *sent_any = true;
        };
        for _ in 0..edit.backspaces {
            pause(&mut sent_any);
            self.keyboard.backspace()?;
        }
        for chunk in grapheme_utf16_chunks(edit.insert, tuning.typing_chunk_code_units) {
            pause(&mut sent_any);
            self.keyboard.type_units(&chunk)?;
        }
        Ok(self.outcome(InsertMethod::SimulatedTyping))
    }

    fn outcome(&self, method: InsertMethod) -> InsertOutcome {
        let mut outcome = InsertOutcome::success(method);
        outcome.warning = self.check_injection_warning();
        outcome
    }

    fn copy(&self, text: &str) -> AppResult<InsertOutcome> {
        self.clipboard.write_text(text, false)?;
        Ok(InsertOutcome::success(InsertMethod::CopyOnly))
    }

    fn copy_for_self(&self, text: &str) -> AppResult<InsertOutcome> {
        self.clipboard.write_text(text, false)?;
        Ok(InsertOutcome::fallback_copied(
            FOREGROUND_IS_SELF,
            self.check_injection_warning(),
        ))
    }

    /// Waits up to `clipboard_timeout_copy_wait_ms` for a detached snapshot thread to release the
    /// clipboard lock before giving up with a clear error for upper-layer history preservation.
    fn copy_after_snapshot_timeout(
        &self,
        text: &str,
        timeout_err: &AppError,
    ) -> AppResult<InsertOutcome> {
        let tuning = self.current_tuning();
        let wait_limit = Duration::from_millis(tuning.clipboard_timeout_copy_wait_ms);
        let retry_pause = Duration::from_millis(tuning.clipboard_open_retry_interval_ms)
            .max(Duration::from_millis(1));
        let deadline = Instant::now() + wait_limit;
        loop {
            match self.clipboard.write_text(text, false) {
                Ok(()) => {
                    return Ok(InsertOutcome::fallback_copied(
                        &timeout_err.message,
                        self.check_injection_warning(),
                    ));
                }
                Err(copy_err) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(AppError {
                            message: format!(
                                "{}; clipboard stayed busy for {} ms while copying: {}",
                                timeout_err.message,
                                tuning.clipboard_timeout_copy_wait_ms,
                                copy_err.message
                            ),
                            ..copy_err
                        });
                    }
                    let remaining = deadline.saturating_duration_since(now);
                    std::thread::sleep(retry_pause.min(remaining));
                }
            }
        }
    }
}

impl<C: Clipboard, K: Keyboard, E: ElevationCheck> TextInjector for Inserter<C, K, E> {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        match method {
            InsertMethod::PasteWithClipboardRestore => self.paste(text),
            InsertMethod::PasteKeepingText => self.paste_keeping_text(text),
            InsertMethod::SimulatedTyping => self.type_text(text),
            InsertMethod::CopyOnly => self.copy(text),
        }
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        self.replace_pending_text(previous, next)
    }

    fn check_injection_warning(&self) -> Option<InjectionWarning> {
        self.elevation
            .is_foreground_elevated_blocked()
            .then_some(InjectionWarning::ElevatedAdminWindow)
    }
}
