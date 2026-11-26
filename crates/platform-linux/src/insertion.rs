//! Platform-independent text insertion coordinator implementing [`TextInjector`] on top of
//! [`Clipboard`], [`Keyboard`] and [`KeyboardGrabProbe`].

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{
    AppError, AppResult, InjectionWarning, InsertMethod, InsertOutcome, PasteRead, PasteShortcut,
};

pub use crate::clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, FORMAT_U16, FORMAT_U32,
    TargetKind, classify_target, encode_latin1, is_offered_text_target,
};
use crate::config::InsertionTuning;
pub use crate::insertion_parts::{
    Clipboard, Keyboard, KeyboardGrabProbe, OfferNews, OwnershipToken, SUPPORTED_PASTE_SHORTCUTS,
    TextOffer,
};
pub use crate::insertion_wait::{WaitStep, wait_step};
use crate::typing_edit::typing_edit;

type SelfAcceptsInput = Arc<dyn Fn() -> bool + Send + Sync>;

/// Serializes pastes in FIFO order so concurrent pastes never capture each other's text as the
/// saved clipboard, and coordinates simulated typing and in-place live edits.
pub struct Inserter<C, K, G> {
    clipboard: C,
    keyboard: K,
    grab_probe: G,
    tuning: Mutex<InsertionTuning>,
    paste_shortcut: Mutex<PasteShortcut>,
    self_accepts_input: Mutex<Option<SelfAcceptsInput>>,
    turns: Mutex<Turns>,
    turn_over: Condvar,
    /// Keeps concurrent keyboard injection calls from interleaving their synthetic keystrokes.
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

impl<C: Clipboard, K: Keyboard, G: KeyboardGrabProbe> Inserter<C, K, G> {
    pub fn with_parts(
        clipboard: C,
        keyboard: K,
        grab_probe: G,
        tuning: InsertionTuning,
        paste_shortcut: PasteShortcut,
    ) -> Self {
        Self {
            clipboard,
            keyboard,
            grab_probe,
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

    /// Takes effect from the next insertion onward; an active wait keeps its current waits.
    pub fn set_tuning(&self, tuning: InsertionTuning) {
        *self.tuning.lock().unwrap_or_else(PoisonError::into_inner) = tuning;
    }

    /// Takes effect from the next paste onward.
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
        let earlier = self.clipboard.contents()?;
        let token = match self.clipboard.offer_text(text, &offer) {
            Ok(token) => token,
            Err(err) => return Err(self.undo(err, earlier.readable(), None)),
        };

        let shortcut = self.current_paste_shortcut();
        let sent = {
            let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
            offer.start_counting();
            self.keyboard.paste(shortcut)
        };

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
            return Err(self.undo(err, Some(earlier), Some((token, &offer))));
        }

        let mut outcome = self.outcome(InsertMethod::PasteWithClipboardRestore);
        outcome.paste_read = Some(paste_read(&offer.news()));
        match self.put_back(earlier, Some((token, &offer))) {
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
        ours: Option<(OwnershipToken, &TextOffer)>,
    ) -> AppError {
        let Some(earlier) = earlier else {
            return err;
        };
        match self.put_back(earlier, ours) {
            Ok(_) => err,
            Err(restore) => with_restore_failure(err, &restore),
        }
    }

    fn put_back(
        &self,
        earlier: &ClipboardContents,
        ours: Option<(OwnershipToken, &TextOffer)>,
    ) -> AppResult<bool> {
        match ours {
            None => {
                self.clipboard.restore(earlier)?;
                Ok(true)
            }
            Some((token, offer)) => {
                if offer.news().replaced {
                    return Ok(false);
                }
                self.clipboard.restore_if_owned(token, earlier)
            }
        }
    }

    fn paste_keeping_text(&self, text: &str) -> AppResult<InsertOutcome> {
        let _turn = self.take_turn();
        if self.keyboard.goes_to_self() && !self.self_accepts_input() {
            return self.copy_for_self(text);
        }
        let shortcut = self.current_paste_shortcut();
        self.clipboard.write_text(text, false)?;
        {
            let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
            self.keyboard.paste(shortcut)?;
        }
        Ok(self.outcome(InsertMethod::PasteKeepingText))
    }

    fn type_text(&self, text: &str) -> AppResult<InsertOutcome> {
        if self.keyboard.goes_to_self() && !self.self_accepts_input() {
            return self.copy_for_self(text);
        }
        if text.is_empty() {
            return Ok(self.outcome(InsertMethod::SimulatedTyping));
        }
        let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
        let interval = Duration::from_millis(self.current_tuning().typing_key_interval_ms);
        self.keyboard.type_text(text, interval)?;
        Ok(self.outcome(InsertMethod::SimulatedTyping))
    }

    fn replace_pending_text(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        let edit = typing_edit(previous, next);
        if edit.is_empty() {
            return Ok(self.outcome(InsertMethod::SimulatedTyping));
        }
        let _typing = self.typing.lock().unwrap_or_else(PoisonError::into_inner);
        let interval = Duration::from_millis(self.current_tuning().replace_key_interval_ms);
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
        if !edit.insert.is_empty() {
            pause(&mut sent_any);
            self.keyboard.type_text(edit.insert, interval)?;
        }
        Ok(self.outcome(InsertMethod::SimulatedTyping))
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

    fn outcome(&self, method: InsertMethod) -> InsertOutcome {
        let mut outcome = InsertOutcome::success(method);
        outcome.warning = self.check_injection_warning();
        outcome
    }
}

impl<C: Clipboard, K: Keyboard, G: KeyboardGrabProbe> TextInjector for Inserter<C, K, G> {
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
        self.grab_probe
            .is_keyboard_grabbed()
            .then_some(InjectionWarning::SecureInputActive)
    }
}
