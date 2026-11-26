#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult, PasteShortcut};
use platform_windows::{
    Clipboard, ClipboardContents, ClipboardEntry, ClipboardFormat, ClipboardSnapshot,
    ElevationCheck, Inserter, InsertionTuning, Keyboard, OwnershipToken, TextOffer, cf,
    encode_utf16_nul,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Read,
    Offer(String),
    Write { text: String, transient: bool },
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
    pub elevated_blocked: bool,
    pub foreground_is_self: bool,
    pub fail_write: bool,
    pub fail_paste: bool,
    pub fail_restore: bool,
    pub timeout_snapshot: bool,
    pub fail_backspace_after: Option<usize>,
    pub fail_typing_after: Option<usize>,
    pub unreadable: bool,
    pub partly_unreadable: bool,
    pub other_writer: bool,
    pub nobody_reads: bool,
    pub read_before_keys: bool,
    pub later_reads_ms: Vec<u64>,
    pub replaced_after_ms: Option<u64>,
    pub owner_lost_silently_after_ms: Option<u64>,
    pub paste_takes: Duration,
    pub key_takes: Duration,
    pub offer: Option<Arc<TextOffer>>,
    pub pasted_at: Option<Instant>,
    pub restored_at: Option<Instant>,
    pub key_times: Vec<Instant>,
    pub open_retry: (u32, u64),
    pub read_timeout_ms: u64,
    pub paste_shortcuts: Vec<PasteShortcut>,
    pub steps: Vec<Step>,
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
        self.inserter_with(tuning(1, 50, 1))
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
    InsertionTuning {
        restore_quiet_after_read_ms: quiet_ms,
        restore_unread_timeout_ms: unread_ms,
        restore_after_failed_paste_ms: failed_ms,
        replace_key_interval_ms: 0,
        clipboard_open_attempts: 10,
        clipboard_open_retry_interval_ms: 10,
        clipboard_read_timeout_ms: 1_500,
        clipboard_timeout_copy_wait_ms: 1_000,
        typing_chunk_code_units: 20,
    }
}

pub fn tuning_with_replace_interval(interval_ms: u64) -> InsertionTuning {
    InsertionTuning {
        replace_key_interval_ms: interval_ms,
        ..tuning(1, 50, 1)
    }
}

pub fn text_contents(text: &str) -> ClipboardContents {
    ClipboardContents {
        entries: vec![ClipboardEntry {
            format: ClipboardFormat::Standard(cf::UNICODETEXT),
            data: encode_utf16_nul(text),
        }],
    }
}

pub fn image_and_text() -> ClipboardContents {
    ClipboardContents {
        entries: vec![
            ClipboardEntry {
                format: ClipboardFormat::Registered("PNG".to_owned()),
                data: vec![0x89, b'P', b'N', b'G'],
            },
            ClipboardEntry {
                format: ClipboardFormat::Standard(cf::UNICODETEXT),
                data: encode_utf16_nul("kept"),
            },
        ],
    }
}

impl Clipboard for Fake {
    fn snapshot(&self) -> AppResult<ClipboardSnapshot> {
        let mut world = self.0.lock().unwrap();
        world.steps.push(Step::Read);
        if world.timeout_snapshot {
            Err(AppError::timeout("timed out reading the Windows clipboard"))
        } else if world.unreadable {
            Ok(ClipboardSnapshot::Unreadable)
        } else if world.partly_unreadable {
            Ok(ClipboardSnapshot::Partial(world.contents.clone()))
        } else {
            Ok(ClipboardSnapshot::Contents(world.contents.clone()))
        }
    }

    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let mut world = self.0.lock().unwrap();
        if world.fail_write {
            world.contents = ClipboardContents::default();
            world.active_token = None;
            return Err(AppError::injection("SetClipboardData failed"));
        }
        world.next_token += 1;
        let token = OwnershipToken(world.next_token);
        world.active_token = Some(token);
        world.contents = text_contents(text);
        world.offer = Some(Arc::clone(offer));
        world.steps.push(Step::Offer(text.to_owned()));
        if world.read_before_keys {
            offer.note_read();
        }
        Ok(token)
    }

    fn write_text(&self, text: &str, transient: bool) -> AppResult<()> {
        let mut world = self.0.lock().unwrap();
        if world.fail_write {
            world.contents = ClipboardContents::default();
            world.active_token = None;
            return Err(AppError::injection("SetClipboardData failed"));
        }
        if let Some(prev) = world.offer.take() {
            prev.note_replaced();
        }
        world.active_token = None;
        world.contents = text_contents(text);
        world.steps.push(Step::Write {
            text: text.to_owned(),
            transient,
        });
        Ok(())
    }

    fn restore(
        &self,
        contents: &ClipboardContents,
        expected: Option<OwnershipToken>,
    ) -> AppResult<bool> {
        let mut world = self.0.lock().unwrap();
        if let Some(expected) = expected
            && world.active_token != Some(expected)
        {
            return Ok(false);
        }
        if world.fail_restore {
            return Err(AppError::injection("the clipboard is locked"));
        }
        world.active_token = None;
        world.offer = None;
        world.contents = contents.clone();
        world.restored_at = Some(Instant::now());
        world.steps.push(Step::Restore(contents.clone()));
        Ok(true)
    }

    fn set_open_retry(&self, attempts: u32, interval_ms: u64) {
        self.0.lock().unwrap().open_retry = (attempts, interval_ms);
    }

    fn set_read_timeout(&self, timeout_ms: u64) {
        self.0.lock().unwrap().read_timeout_ms = timeout_ms;
    }
}

impl Keyboard for Fake {
    fn goes_to_self(&self) -> bool {
        self.0.lock().unwrap().foreground_is_self
    }

    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()> {
        let (delay, fail, other, nobody, read_before, reads, replaced, owner_lost, offer) = {
            let mut world = self.0.lock().unwrap();
            world.pasted_at = Some(Instant::now());
            world.paste_shortcuts.push(shortcut);
            world.steps.push(Step::Paste);
            (
                world.paste_takes,
                world.fail_paste,
                world.other_writer,
                world.nobody_reads,
                world.read_before_keys,
                world.later_reads_ms.clone(),
                world.replaced_after_ms,
                world.owner_lost_silently_after_ms,
                world.offer.clone(),
            )
        };
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        if fail {
            return Err(AppError::injection("SendInput could not send Ctrl+V"));
        }
        if let Some(offer) = offer {
            if !nobody && !read_before {
                offer.note_read();
            }
            for ms in reads {
                let offer = Arc::clone(&offer);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    offer.note_read();
                });
            }
            if let Some(ms) = replaced {
                let state = Arc::clone(&self.0);
                let offer = Arc::clone(&offer);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    let mut world = state.lock().unwrap();
                    world.contents = text_contents("copied by the user");
                    world.active_token = None;
                    offer.note_replaced();
                });
            }
            if let Some(ms) = owner_lost {
                let state = Arc::clone(&self.0);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    let mut world = state.lock().unwrap();
                    world.contents = text_contents("taken without notification");
                    world.active_token = None;
                });
            }
        }
        if other {
            let mut world = self.0.lock().unwrap();
            world.contents = text_contents("copied by the user");
            world.active_token = None;
            if let Some(offer) = &world.offer {
                offer.note_replaced();
            }
        }
        Ok(())
    }

    fn backspace(&self) -> AppResult<()> {
        let delay = {
            let mut world = self.0.lock().unwrap();
            let sent = world
                .steps
                .iter()
                .filter(|step| matches!(step, Step::Backspace))
                .count();
            if world.fail_backspace_after == Some(sent) {
                return Err(AppError::injection("SendInput could not send Backspace"));
            }
            world.key_times.push(Instant::now());
            world.steps.push(Step::Backspace);
            world.key_takes
        };
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        Ok(())
    }

    fn type_units(&self, units: &[u16]) -> AppResult<()> {
        let delay = {
            let mut world = self.0.lock().unwrap();
            let typed = world
                .steps
                .iter()
                .filter(|step| matches!(step, Step::Type(_)))
                .count();
            if world.fail_typing_after == Some(typed) {
                return Err(AppError::injection("SendInput could not type text"));
            }
            world.key_times.push(Instant::now());
            let text = String::from_utf16(units).expect("UTF-16 chunk must be valid");
            world.steps.push(Step::Type(text));
            world.key_takes
        };
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        Ok(())
    }
}

impl ElevationCheck for Fake {
    fn is_foreground_elevated_blocked(&self) -> bool {
        self.0.lock().unwrap().elevated_blocked
    }
}
