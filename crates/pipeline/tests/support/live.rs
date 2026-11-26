#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use dictation_api::TextInjector;
use dictation_types::{AppError, AppResult, InsertMethod, InsertOutcome, OutputTiming};
use pipeline::DictationRequest;

use super::request;

#[derive(Default)]
pub struct InjectorState {
    /// Simulated editor buffer built from `replace_pending` and `insert` calls.
    pub screen: String,
    pub replace_calls: Vec<(String, String)>,
    pub insert_calls: Vec<(String, InsertMethod)>,
    pub copied: Vec<String>,
    /// Scripted errors returned by `replace_pending` in order; `None` succeeds.
    pub replace_outcomes: VecDeque<Option<AppError>>,
    /// Once set, every subsequent `replace_pending` returns this error.
    pub always_fail_replace: Option<AppError>,
    pub insert_fails: bool,
}

pub struct RecordingInjector {
    state: Arc<Mutex<InjectorState>>,
}

impl RecordingInjector {
    pub fn new() -> (Arc<Self>, Arc<Mutex<InjectorState>>) {
        let state = Arc::new(Mutex::new(InjectorState::default()));
        (
            Arc::new(Self {
                state: Arc::clone(&state),
            }),
            state,
        )
    }
}

impl TextInjector for RecordingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        let mut state = self.state.lock().unwrap();
        if method == InsertMethod::CopyOnly {
            state.copied.push(text.to_owned());
            return Ok(InsertOutcome::success(method));
        }
        if state.insert_fails {
            return Err(AppError::injection("paste blocked"));
        }
        state.insert_calls.push((text.to_owned(), method));
        state.screen.push_str(text);
        Ok(InsertOutcome::success(method))
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        let mut state = self.state.lock().unwrap();
        state
            .replace_calls
            .push((previous.to_owned(), next.to_owned()));
        if let Some(error) = state.always_fail_replace.clone() {
            return Err(error);
        }
        if let Some(scripted) = state.replace_outcomes.pop_front()
            && let Some(error) = scripted
        {
            return Err(error);
        }
        assert!(
            state.screen.ends_with(previous),
            "replace_pending previous {previous:?} must match end of screen {:?}",
            state.screen
        );
        let prefix_len = state.screen.len() - previous.len();
        state.screen.truncate(prefix_len);
        state.screen.push_str(next);
        Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
    }
}

pub fn live_request(spec: &str, remove_fillers: bool) -> DictationRequest {
    let mut req = request(spec, remove_fillers);
    req.output = OutputTiming::Live;
    req
}
