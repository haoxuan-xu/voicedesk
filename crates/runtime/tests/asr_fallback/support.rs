use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use dictation_api::{AsrEngine, AsrSession, Clock};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, Language, Languages, ProviderId, RequestRoute,
    Transcript, TranscriptId,
};
use runtime::AsrFallbackConfig;

pub(crate) struct FakeClock {
    now_ms: AtomicU64,
}

impl FakeClock {
    pub(crate) fn new(start_ms: u64) -> Self {
        Self {
            now_ms: AtomicU64::new(start_ms),
        }
    }

    pub(crate) fn advance(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

#[derive(Clone)]
pub(crate) enum SessionPlan {
    Succeed {
        text: String,
        route: Option<RequestRoute>,
        partial_on_push: Option<String>,
    },
    FailStart(AppError),
    FailPush {
        fail_on_call: usize,
        err: AppError,
    },
    FailFinish(AppError),
    /// Blocks in `finish` (or `transcribe`) until `interrupt()` is called, then returns `after`.
    BlockUntilInterrupt {
        after: AppError,
    },
}

pub(crate) struct Gate {
    entered: Mutex<bool>,
    released: Mutex<bool>,
    entered_cv: Condvar,
    released_cv: Condvar,
}

impl Gate {
    pub(crate) fn new() -> Self {
        Self {
            entered: Mutex::new(false),
            released: Mutex::new(false),
            entered_cv: Condvar::new(),
            released_cv: Condvar::new(),
        }
    }

    pub(crate) fn mark_entered_and_wait(&self) {
        *self.entered.lock().unwrap() = true;
        self.entered_cv.notify_all();
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.released_cv.wait(released).unwrap();
        }
    }

    pub(crate) fn wait_until_entered(&self) {
        let mut entered = self.entered.lock().unwrap();
        while !*entered {
            let (guard, timeout) = self
                .entered_cv
                .wait_timeout(entered, Duration::from_secs(5))
                .unwrap();
            assert!(!timeout.timed_out(), "timed out waiting for engine call");
            entered = guard;
        }
    }

    pub(crate) fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.released_cv.notify_all();
    }
}

struct ScriptedEngineState {
    id: ProviderId,
    caps: AsrCaps,
    plans: Mutex<VecDeque<SessionPlan>>,
    default_plan: SessionPlan,
    start_calls: AtomicUsize,
    transcribe_calls: AtomicUsize,
    cancel_calls: AtomicUsize,
    interrupt_calls: AtomicUsize,
    received_samples: Mutex<Vec<Vec<f32>>>,
    received_languages: Mutex<Vec<Languages>>,
    gate: Option<Arc<Gate>>,
}

#[derive(Clone)]
pub(crate) struct ScriptedEngine(Arc<ScriptedEngineState>);

impl ScriptedEngine {
    pub(crate) fn new(id: &str, local: bool, default_plan: SessionPlan) -> Self {
        let mut caps = AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, local);
        caps.supports_streaming = true;
        Self::with_caps(id, caps, default_plan)
    }

    pub(crate) fn with_caps(id: &str, caps: AsrCaps, default_plan: SessionPlan) -> Self {
        Self(Arc::new(ScriptedEngineState {
            id: ProviderId::new(id),
            caps,
            plans: Mutex::new(VecDeque::new()),
            default_plan,
            start_calls: AtomicUsize::new(0),
            transcribe_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
            interrupt_calls: AtomicUsize::new(0),
            received_samples: Mutex::new(Vec::new()),
            received_languages: Mutex::new(Vec::new()),
            gate: None,
        }))
    }

    pub(crate) fn with_gate(
        id: &str,
        local: bool,
        default_plan: SessionPlan,
        gate: Arc<Gate>,
    ) -> Self {
        let mut caps = AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, local);
        caps.supports_streaming = true;
        Self(Arc::new(ScriptedEngineState {
            id: ProviderId::new(id),
            caps,
            plans: Mutex::new(VecDeque::new()),
            default_plan,
            start_calls: AtomicUsize::new(0),
            transcribe_calls: AtomicUsize::new(0),
            cancel_calls: AtomicUsize::new(0),
            interrupt_calls: AtomicUsize::new(0),
            received_samples: Mutex::new(Vec::new()),
            received_languages: Mutex::new(Vec::new()),
            gate: Some(gate),
        }))
    }

    pub(crate) fn as_dyn(&self) -> Arc<dyn AsrEngine> {
        Arc::new(self.clone())
    }

    pub(crate) fn queue(&self, plan: SessionPlan) {
        self.0.plans.lock().unwrap().push_back(plan);
    }

    fn next_plan(&self) -> SessionPlan {
        self.0
            .plans
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| self.0.default_plan.clone())
    }

    pub(crate) fn start_calls(&self) -> usize {
        self.0.start_calls.load(Ordering::SeqCst)
    }

    pub(crate) fn transcribe_calls(&self) -> usize {
        self.0.transcribe_calls.load(Ordering::SeqCst)
    }

    pub(crate) fn cancel_calls(&self) -> usize {
        self.0.cancel_calls.load(Ordering::SeqCst)
    }

    pub(crate) fn interrupt_calls(&self) -> usize {
        self.0.interrupt_calls.load(Ordering::SeqCst)
    }

    pub(crate) fn received_samples(&self) -> Vec<Vec<f32>> {
        self.0.received_samples.lock().unwrap().clone()
    }

    pub(crate) fn received_languages(&self) -> Vec<String> {
        self.0
            .received_languages
            .lock()
            .unwrap()
            .iter()
            .map(Languages::code)
            .collect()
    }
}

struct ScriptedSession {
    state: Arc<ScriptedEngineState>,
    opts: AsrOptions,
    plan: SessionPlan,
    push_count: usize,
    samples: Vec<f32>,
    last_partial: Option<Transcript>,
}

impl ScriptedSession {
    fn make_transcript(
        &self,
        text: &str,
        partial: bool,
        route: Option<RequestRoute>,
    ) -> Transcript {
        let id = TranscriptId::new(format!("{}-t", self.state.id));
        let mut transcript = if partial {
            Transcript::partial(id, text, self.opts.languages.clone())
        } else {
            Transcript::new(id, text, self.opts.languages.clone())
        };
        if let Some(route) = route {
            transcript.add_route(route);
        }
        transcript
    }
}

impl AsrSession for ScriptedSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.push_count += 1;
        if let SessionPlan::FailPush { fail_on_call, err } = &self.plan
            && self.push_count == *fail_on_call
        {
            return Err(err.clone());
        }
        self.samples.extend_from_slice(samples);
        if let SessionPlan::Succeed {
            route,
            partial_on_push: Some(text),
            ..
        } = &self.plan
        {
            let transcript = self.make_transcript(text, true, route.clone());
            self.last_partial = Some(transcript.clone());
            return Ok(Some(transcript));
        }
        Ok(None)
    }

    fn partial_transcript(&self) -> AppResult<Option<Transcript>> {
        Ok(self.last_partial.clone())
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.state
            .received_samples
            .lock()
            .unwrap()
            .push(self.samples.clone());
        match &self.plan {
            SessionPlan::Succeed { text, route, .. } => {
                Ok(self.make_transcript(text, false, route.clone()))
            }
            SessionPlan::FailFinish(err) => Err(err.clone()),
            SessionPlan::BlockUntilInterrupt { after } => {
                if let Some(gate) = &self.state.gate {
                    gate.mark_entered_and_wait();
                }
                Err(after.clone())
            }
            SessionPlan::FailStart(_) | SessionPlan::FailPush { .. } => {
                Ok(self.make_transcript("ok", false, None))
            }
        }
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.state.cancel_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

impl AsrEngine for ScriptedEngine {
    fn id(&self) -> ProviderId {
        self.0.id.clone()
    }

    fn capabilities(&self) -> AsrCaps {
        self.0.caps.clone()
    }

    fn interrupt(&self) {
        self.0.interrupt_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = &self.0.gate {
            gate.release();
        }
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        self.0.start_calls.fetch_add(1, Ordering::SeqCst);
        self.0
            .received_languages
            .lock()
            .unwrap()
            .push(opts.languages.clone());
        let plan = self.next_plan();
        if let SessionPlan::FailStart(err) = plan {
            return Err(err);
        }
        Ok(Box::new(ScriptedSession {
            state: Arc::clone(&self.0),
            opts,
            plan,
            push_count: 0,
            samples: Vec::new(),
            last_partial: None,
        }))
    }

    fn transcribe(&self, samples: &[f32], opts: AsrOptions) -> AppResult<Transcript> {
        self.0.transcribe_calls.fetch_add(1, Ordering::SeqCst);
        self.0
            .received_languages
            .lock()
            .unwrap()
            .push(opts.languages.clone());
        self.0
            .received_samples
            .lock()
            .unwrap()
            .push(samples.to_vec());
        match self.next_plan() {
            SessionPlan::Succeed { text, route, .. } => {
                let mut transcript = Transcript::new(
                    TranscriptId::new(format!("{}-t", self.0.id)),
                    text,
                    opts.languages,
                );
                if let Some(route) = route {
                    transcript.add_route(route);
                }
                Ok(transcript)
            }
            SessionPlan::FailStart(err)
            | SessionPlan::FailFinish(err)
            | SessionPlan::FailPush { err, .. } => Err(err),
            SessionPlan::BlockUntilInterrupt { after } => {
                if let Some(gate) = &self.0.gate {
                    gate.mark_entered_and_wait();
                }
                Err(after)
            }
        }
    }
}

pub(crate) fn opts() -> AsrOptions {
    AsrOptions::new(Languages::parse("en").unwrap())
}

pub(crate) fn config(failures_before_skip: u32, skip_duration_ms: u64) -> AsrFallbackConfig {
    AsrFallbackConfig {
        failures_before_skip,
        skip_duration_ms,
    }
}

pub(crate) fn succeed(text: &str) -> SessionPlan {
    SessionPlan::Succeed {
        text: text.to_owned(),
        route: None,
        partial_on_push: None,
    }
}

pub(crate) fn succeed_with_route(text: &str, route: RequestRoute) -> SessionPlan {
    SessionPlan::Succeed {
        text: text.to_owned(),
        route: Some(route),
        partial_on_push: None,
    }
}
