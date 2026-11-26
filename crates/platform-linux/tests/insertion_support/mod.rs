#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult, PasteShortcut};
use platform_linux::{
    Clipboard, ClipboardContents, ClipboardEntry, ClipboardSnapshot, Inserter, InsertionTuning,
    Keyboard, KeyboardGrabProbe, OwnershipToken, PlatformConfig, TextOffer,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Read,
    Write { text: String, transient: bool },
    Offer(String),
    Paste,
    Backspace,
    Type(String),
    Restore(ClipboardContents),
}

#[derive(Default)]
pub struct World {
    pub contents: ClipboardContents,
    pub next_token: u64,
    pub active_token: Option<OwnershipToken>,
    pub steps: Vec<Step>,
    pub grabbed: bool,
    pub foreground_is_self: bool,
    pub unreadable: bool,
    pub partly_unreadable: bool,
    pub fail_write: bool,
    pub fail_paste: bool,
    pub fail_restore: bool,
    pub fail_backspace_after: Option<usize>,
    pub fail_typing_after: Option<usize>,
    pub other_writer: bool,
    pub nobody_reads: bool,
    pub read_before_keys: bool,
    pub later_reads_ms: Vec<u64>,
    pub replaced_after_ms: Option<u64>,
    pub owner_lost_silently_after_ms: Option<u64>,
    pub paste_takes: Duration,
    pub key_takes: Duration,
    pub pasted_at: Option<Instant>,
    pub restored_at: Option<Instant>,
    pub key_times: Vec<Instant>,
    pub active_offer: Option<Arc<TextOffer>>,
    pub paste_shortcuts: Vec<PasteShortcut>,
    pub backspaces_sent: usize,
    pub typings_sent: usize,
}

#[derive(Clone, Default)]
pub struct Fake(pub Arc<Mutex<World>>);

impl Fake {
    pub fn with(setup: impl FnOnce(&mut World)) -> Self {
        let fake = Self::default();
        setup(&mut fake.0.lock().unwrap());
        fake
    }

    pub fn inserter(&self) -> Inserter<Self, Self, Self> {
        self.inserter_with(tuning(0, 100, 0))
    }

    pub fn inserter_with(&self, tuning: InsertionTuning) -> Inserter<Self, Self, Self> {
        self.inserter_with_shortcut(tuning, PasteShortcut::Standard)
    }

    pub fn inserter_with_shortcut(
        &self,
        tuning: InsertionTuning,
        shortcut: PasteShortcut,
    ) -> Inserter<Self, Self, Self> {
        Inserter::with_parts(self.clone(), self.clone(), self.clone(), tuning, shortcut)
    }

    pub fn steps(&self) -> Vec<Step> {
        self.0.lock().unwrap().steps.clone()
    }

    pub fn paste_shortcuts(&self) -> Vec<PasteShortcut> {
        self.0.lock().unwrap().paste_shortcuts.clone()
    }

    pub fn contents(&self) -> ClipboardContents {
        self.0.lock().unwrap().contents.clone()
    }
}

pub fn tuning(quiet_ms: u64, unread_ms: u64, failed_ms: u64) -> InsertionTuning {
    let mut cfg = PlatformConfig::bundled().unwrap().insertion;
    cfg.restore_quiet_after_read_ms = quiet_ms;
    cfg.restore_unread_timeout_ms = unread_ms;
    cfg.restore_after_failed_paste_ms = failed_ms;
    cfg.replace_key_interval_ms = 0;
    cfg.typing_key_interval_ms = 0;
    cfg
}

pub fn tuning_with_replace_interval(interval_ms: u64) -> InsertionTuning {
    let mut cfg = tuning(0, 100, 0);
    cfg.replace_key_interval_ms = interval_ms;
    cfg
}

pub fn text_contents(text: &str) -> ClipboardContents {
    ClipboardContents {
        entries: vec![ClipboardEntry::utf8("UTF8_STRING", text)],
    }
}

pub fn image_and_text() -> ClipboardContents {
    ClipboardContents {
        entries: vec![
            ClipboardEntry::utf8("UTF8_STRING", "original text"),
            ClipboardEntry {
                target: "image/png".to_owned(),
                type_name: "image/png".to_owned(),
                format: 8,
                data: vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4],
            },
        ],
    }
}

impl Clipboard for Fake {
    fn contents(&self) -> AppResult<ClipboardSnapshot> {
        let mut w = self.0.lock().unwrap();
        w.steps.push(Step::Read);
        if w.unreadable {
            return Ok(ClipboardSnapshot::Unreadable);
        }
        if w.partly_unreadable {
            return Ok(ClipboardSnapshot::Partial(w.contents.clone()));
        }
        Ok(ClipboardSnapshot::Contents(w.contents.clone()))
    }

    fn write_text(&self, text: &str, transient: bool) -> AppResult<OwnershipToken> {
        let mut w = self.0.lock().unwrap();
        if w.fail_write {
            w.contents = ClipboardContents::empty();
            w.active_token = None;
            return Err(AppError::injection("clipboard write failed"));
        }
        w.next_token += 1;
        let token = OwnershipToken(w.next_token);
        w.active_token = Some(token);
        w.contents = text_contents(text);
        w.active_offer = None;
        w.steps.push(Step::Write {
            text: text.to_owned(),
            transient,
        });
        Ok(token)
    }

    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let mut w = self.0.lock().unwrap();
        if w.fail_write {
            w.contents = ClipboardContents::empty();
            w.active_token = None;
            return Err(AppError::injection("clipboard offer failed"));
        }
        w.next_token += 1;
        let token = OwnershipToken(w.next_token);
        w.active_token = Some(token);
        w.contents = text_contents(text);
        w.active_offer = Some(Arc::clone(offer));
        w.steps.push(Step::Offer(text.to_owned()));
        if w.read_before_keys {
            offer.note_read();
        }
        Ok(token)
    }

    fn restore(&self, contents: &ClipboardContents) -> AppResult<()> {
        let mut w = self.0.lock().unwrap();
        if w.fail_restore {
            return Err(AppError::injection("the clipboard is locked"));
        }
        w.contents = contents.clone();
        w.restored_at = Some(Instant::now());
        w.steps.push(Step::Restore(contents.clone()));
        Ok(())
    }

    fn restore_if_owned(
        &self,
        token: OwnershipToken,
        contents: &ClipboardContents,
    ) -> AppResult<bool> {
        let mut w = self.0.lock().unwrap();
        if w.active_token != Some(token) {
            return Ok(false);
        }
        if w.fail_restore {
            return Err(AppError::injection("the clipboard is locked"));
        }
        w.contents = contents.clone();
        w.restored_at = Some(Instant::now());
        w.steps.push(Step::Restore(contents.clone()));
        Ok(true)
    }
}

impl Keyboard for Fake {
    fn goes_to_self(&self) -> bool {
        self.0.lock().unwrap().foreground_is_self
    }

    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()> {
        let (
            fail,
            other_writer,
            nobody_reads,
            read_before_keys,
            later_reads,
            replaced_after,
            lost_silently_after,
            paste_takes,
            offer,
        ) = {
            let mut w = self.0.lock().unwrap();
            w.pasted_at = Some(Instant::now());
            w.paste_shortcuts.push(shortcut);
            w.steps.push(Step::Paste);
            (
                w.fail_paste,
                w.other_writer,
                w.nobody_reads,
                w.read_before_keys,
                w.later_reads_ms.clone(),
                w.replaced_after_ms,
                w.owner_lost_silently_after_ms,
                w.paste_takes,
                w.active_offer.clone(),
            )
        };
        if !paste_takes.is_zero() {
            std::thread::sleep(paste_takes);
        }
        if fail {
            return Err(AppError::injection("XTest paste failed"));
        }
        if other_writer {
            let mut w = self.0.lock().unwrap();
            w.contents = text_contents("copied by the user");
            w.active_token = None;
            if let Some(offer) = &offer {
                offer.note_replaced();
            }
            return Ok(());
        }
        if let Some(offer) = offer {
            if !nobody_reads && !read_before_keys && later_reads.is_empty() {
                offer.note_read();
            }
            for ms in later_reads {
                let offer = Arc::clone(&offer);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    offer.note_read();
                });
            }
            if let Some(ms) = replaced_after {
                let shared = Arc::clone(&self.0);
                let offer = Arc::clone(&offer);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    let mut w = shared.lock().unwrap();
                    w.contents = text_contents("copied by the user");
                    w.active_token = None;
                    offer.note_replaced();
                });
            }
            if let Some(ms) = lost_silently_after {
                let shared = Arc::clone(&self.0);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    let mut w = shared.lock().unwrap();
                    w.active_token = None;
                });
            }
        }
        Ok(())
    }

    fn backspace(&self) -> AppResult<()> {
        let key_takes = {
            let mut w = self.0.lock().unwrap();
            if w.fail_backspace_after == Some(w.backspaces_sent) {
                return Err(AppError::injection("XTest backspace failed"));
            }
            w.backspaces_sent += 1;
            w.key_times.push(Instant::now());
            w.steps.push(Step::Backspace);
            w.key_takes
        };
        if !key_takes.is_zero() {
            std::thread::sleep(key_takes);
        }
        Ok(())
    }

    fn type_text(&self, text: &str, _key_interval: Duration) -> AppResult<()> {
        let key_takes = {
            let mut w = self.0.lock().unwrap();
            if w.fail_typing_after == Some(w.typings_sent) {
                return Err(AppError::injection("XTest typing failed"));
            }
            w.typings_sent += 1;
            w.key_times.push(Instant::now());
            w.steps.push(Step::Type(text.to_owned()));
            w.key_takes
        };
        if !key_takes.is_zero() {
            std::thread::sleep(key_takes);
        }
        Ok(())
    }
}

impl KeyboardGrabProbe for Fake {
    fn is_keyboard_grabbed(&self) -> bool {
        self.0.lock().unwrap().grabbed
    }
}
