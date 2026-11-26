//! Holding the setting and letting go, a crash part-way, and the user changing the setting
//! meanwhile.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use platform_macos::{FnUsage, GlobeAction};

const DO_NOTHING: i32 = 0;
const SHOW_EMOJI: i32 = 2;
const SWITCH_INPUT: i32 = 1;

/// The setting in memory: its value and whether the preferences hold it.
#[derive(Clone)]
struct Setting(Arc<Mutex<(i32, bool)>>);

impl Setting {
    fn new(value: i32, stored: bool) -> Self {
        Self(Arc::new(Mutex::new((value, stored))))
    }
    fn now(&self) -> (i32, bool) {
        *self.0.lock().unwrap()
    }
}

impl FnUsage for Setting {
    fn get(&self) -> Option<i32> {
        Some(self.now().0)
    }
    fn set(&self, value: i32) {
        *self.0.lock().unwrap() = (value, true);
    }
    fn is_stored(&self) -> bool {
        self.now().1
    }
    fn forget(&self) {
        self.0.lock().unwrap().1 = false;
    }
}

/// A file of its own for each test, removed when the test ends.
struct Record(PathBuf);

impl Drop for Record {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn record(name: &str) -> (Record, PathBuf) {
    let path = std::env::temp_dir().join(format!("globe-{}-{name}.json", std::process::id()));
    (Record(path.clone()), path)
}

#[test]
fn holding_turns_the_action_off_and_letting_go_puts_it_back() {
    let (_record, path) = record("holding_turns_the_action_off_and_letting_go_puts_it_back");
    let setting = Setting::new(SHOW_EMOJI, true);
    let globe = GlobeAction::new(setting.clone(), path.clone());
    globe.hold().unwrap();
    assert_eq!(setting.now(), (DO_NOTHING, true));
    assert!(path.exists());
    globe.release();
    assert_eq!(setting.now(), (SHOW_EMOJI, true));
    assert!(!path.exists());
}

#[test]
fn a_setting_the_system_worked_out_is_left_unstored_again() {
    let (_record, path) = record("a_setting_the_system_worked_out_is_left_unstored_again");
    let setting = Setting::new(SHOW_EMOJI, false);
    let globe = GlobeAction::new(setting.clone(), path);
    globe.hold().unwrap();
    globe.release();
    assert_eq!(setting.now(), (SHOW_EMOJI, false));
}

#[test]
fn doing_nothing_already_is_left_alone() {
    let (_record, path) = record("doing_nothing_already_is_left_alone");
    let setting = Setting::new(DO_NOTHING, true);
    let globe = GlobeAction::new(setting.clone(), path.clone());
    globe.hold().unwrap();
    assert!(!path.exists());
    globe.release();
    assert_eq!(setting.now(), (DO_NOTHING, true));
}

#[test]
fn the_users_change_while_held_stands() {
    let (_record, path) = record("the_users_change_while_held_stands");
    let setting = Setting::new(SHOW_EMOJI, true);
    let globe = GlobeAction::new(setting.clone(), path);
    globe.hold().unwrap();
    setting.set(SWITCH_INPUT);
    globe.release();
    assert_eq!(setting.now(), (SWITCH_INPUT, true));
}

#[test]
fn a_crashed_run_is_put_right_by_the_next() {
    let (_record, path) = record("a_crashed_run_is_put_right_by_the_next");
    let setting = Setting::new(SHOW_EMOJI, true);
    let crashed = GlobeAction::new(setting.clone(), path.clone());
    crashed.hold().unwrap();
    std::mem::forget(crashed);
    let next = GlobeAction::new(setting.clone(), path.clone());
    next.release();
    assert_eq!(setting.now(), (SHOW_EMOJI, true));
    assert!(!path.exists());
}

#[test]
fn a_choice_made_after_a_crash_stands() {
    let (_record, path) = record("a_choice_made_after_a_crash_stands");
    let setting = Setting::new(SHOW_EMOJI, true);
    let crashed = GlobeAction::new(setting.clone(), path.clone());
    crashed.hold().unwrap();
    std::mem::forget(crashed);
    setting.set(SWITCH_INPUT);
    let next = GlobeAction::new(setting.clone(), path.clone());
    next.release();
    assert_eq!(setting.now(), (SWITCH_INPUT, true));
    assert!(!path.exists());
}
