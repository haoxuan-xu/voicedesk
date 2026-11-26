use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{AsrEngine, AsrSession, Clock};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, ErrorKind, ModelId, ProviderId, RequestRoute,
    Transcript,
};

mod routing;
mod session;

use crate::config::AsrFallbackConfig;
pub(crate) use routing::{
    adapt_options, attach_routes, filter_supported_languages, format_error_chain, route_for_entry,
};
use session::FallbackSession;

pub const STAGE_ASR: &str = "asr";
pub const STAGE_ASR_FALLBACK: &str = "asr_fallback";
pub const STAGE_ASR_SKIPPED: &str = "asr_skipped";

pub(crate) struct EngineEntry {
    pub(crate) engine: Arc<dyn AsrEngine>,
    pub(crate) caps: AsrCaps,
    pub(crate) model_id: Option<ModelId>,
}

impl EngineEntry {
    pub(crate) fn label(&self) -> String {
        match &self.model_id {
            Some(model_id) => format!("{}/{}", self.engine.id(), model_id),
            None => self.engine.id().to_string(),
        }
    }
}

#[derive(Default)]
struct EngineHealth {
    consecutive_failures: u32,
    /// Monotonic timestamp (ms) until which this engine is skipped.
    skip_until_ms: Option<u64>,
    /// Failure category from the most recent retryable failure on this engine.
    last_failure_kind: Option<ErrorKind>,
}

impl EngineHealth {
    fn is_skipped(&self, now_ms: u64) -> bool {
        self.skip_until_ms.is_some_and(|until| now_ms < until)
    }
}

struct ActiveOp {
    id: u64,
    engine_index: usize,
    interrupted: bool,
}

struct FallbackState {
    health: Vec<EngineHealth>,
    active_ops: Vec<ActiveOp>,
}

pub(crate) struct Shared {
    pub(crate) engines: Vec<EngineEntry>,
    caps: AsrCaps,
    clock: Arc<dyn Clock>,
    config: AsrFallbackConfig,
    next_op_id: AtomicU64,
    state: Mutex<FallbackState>,
}

impl Shared {
    fn lock_state(&self) -> MutexGuard<'_, FallbackState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Eligible engine indices in the caller's order, falling back to all engines when every
    /// engine is currently within its skip window.
    fn candidate_order(&self) -> Vec<usize> {
        let now = self.clock.monotonic_ms();
        let state = self.lock_state();
        let eligible: Vec<usize> = state
            .health
            .iter()
            .enumerate()
            .filter_map(|(idx, health)| (!health.is_skipped(now)).then_some(idx))
            .collect();
        if eligible.is_empty() {
            (0..self.engines.len()).collect()
        } else {
            eligible
        }
    }

    pub(crate) fn record_success(&self, engine_index: usize) {
        let mut state = self.lock_state();
        let health = &mut state.health[engine_index];
        health.consecutive_failures = 0;
        health.skip_until_ms = None;
        health.last_failure_kind = None;
    }

    pub(crate) fn record_failure(&self, engine_index: usize, kind: &ErrorKind) -> (u32, bool) {
        let now = self.clock.monotonic_ms();
        let mut state = self.lock_state();
        let health = &mut state.health[engine_index];
        health.consecutive_failures = health.consecutive_failures.saturating_add(1);
        health.last_failure_kind = Some(kind.clone());
        let entered_skip = health.consecutive_failures >= self.config.failures_before_skip;
        if entered_skip {
            health.skip_until_ms = Some(now.saturating_add(self.config.skip_duration_ms));
        }
        (health.consecutive_failures, entered_skip)
    }

    pub(crate) fn log_failure(&self, engine_index: usize, err: &AppError, switched: bool) {
        let entry = &self.engines[engine_index];
        let label = entry.label();
        let chain = format_error_chain(err);
        if !switched {
            log::warn!(
                target: "runtime::fallback",
                "ASR candidate '{label}' failed without fallback (kind={}, retryable={}): {chain}",
                err.kind.code(),
                err.retryable
            );
            return;
        }
        let (failures, entered_skip) = self.record_failure(engine_index, &err.kind);
        if entered_skip {
            log::warn!(
                target: "runtime::fallback",
                "ASR candidate '{label}' failed (kind={}, {failures} consecutive); skipping for {} ms and trying fallback: {chain}",
                err.kind.code(),
                self.config.skip_duration_ms
            );
        } else {
            log::warn!(
                target: "runtime::fallback",
                "ASR candidate '{label}' failed (kind={}, {failures}/{}); trying fallback: {chain}",
                err.kind.code(),
                self.config.failures_before_skip
            );
        }
    }

    pub(crate) fn last_failure_kind(&self, engine_index: usize) -> Option<ErrorKind> {
        self.lock_state()
            .health
            .get(engine_index)
            .and_then(|health| health.last_failure_kind.clone())
    }

    pub(crate) fn try_candidates<T>(
        &self,
        mut run: CandidateRun<'_>,
        opts: &AsrOptions,
        mut attempt: impl FnMut(&EngineEntry, AsrOptions) -> AppResult<T>,
        on_interrupted_ok: impl FnOnce(T),
    ) -> AppResult<(usize, T)> {
        for (pos, &engine_idx) in run.candidates.iter().enumerate().skip(run.start_pos) {
            if !run.op.switch_engine(engine_idx) {
                return Err(interrupted_error());
            }
            let entry = &self.engines[engine_idx];
            let adapted = match adapt_options(entry, opts) {
                Ok(adapted) => adapted,
                Err(err) => {
                    log::info!(
                        "skipping ASR engine {} for {}: {err}",
                        entry.engine.id(),
                        opts.languages
                    );
                    if engine_idx == 0 && run.primary_failure_kind.is_none() {
                        *run.primary_failure_kind = Some(err.kind.clone());
                    }
                    run.failed_routes.push(
                        route_for_entry(STAGE_ASR_SKIPPED, entry, entry.model_id.clone())
                            .with_reason(err.to_string()),
                    );
                    if run.last_error.is_none() {
                        run.last_error = Some(err);
                    }
                    continue;
                }
            };
            match attempt(entry, adapted) {
                Ok(value) => {
                    if run.op.is_interrupted() {
                        on_interrupted_ok(value);
                        return Err(interrupted_error());
                    }
                    return Ok((pos, value));
                }
                Err(err) => {
                    if run.op.is_interrupted() {
                        return Err(interrupted_or(err));
                    }
                    if !should_fallback(&err) {
                        self.log_failure(engine_idx, &err, false);
                        return Err(err);
                    }
                    self.log_failure(engine_idx, &err, true);
                    if engine_idx == 0 && run.primary_failure_kind.is_none() {
                        *run.primary_failure_kind = Some(err.kind.clone());
                    }
                    run.failed_routes.push(route_for_entry(
                        STAGE_ASR_FALLBACK,
                        entry,
                        entry.model_id.clone(),
                    ));
                    run.last_error = Some(err);
                }
            }
        }
        Err(run
            .last_error
            .expect("at least one candidate or prior error is present"))
    }
}

pub(crate) struct CandidateRun<'a> {
    pub(crate) candidates: &'a [usize],
    pub(crate) start_pos: usize,
    pub(crate) op: &'a OpGuard,
    pub(crate) failed_routes: &'a mut Vec<RequestRoute>,
    pub(crate) primary_failure_kind: &'a mut Option<ErrorKind>,
    pub(crate) last_error: Option<AppError>,
}

pub(crate) struct OpGuard {
    shared: Arc<Shared>,
    id: u64,
}

impl OpGuard {
    fn register(shared: &Arc<Shared>, engine_index: usize) -> Self {
        let id = shared.next_op_id.fetch_add(1, Ordering::Relaxed);
        shared.lock_state().active_ops.push(ActiveOp {
            id,
            engine_index,
            interrupted: false,
        });
        Self {
            shared: Arc::clone(shared),
            id,
        }
    }

    pub(crate) fn is_interrupted(&self) -> bool {
        self.shared
            .lock_state()
            .active_ops
            .iter()
            .find(|op| op.id == self.id)
            .is_some_and(|op| op.interrupted)
    }

    fn switch_engine(&self, engine_index: usize) -> bool {
        let mut state = self.shared.lock_state();
        let Some(op) = state.active_ops.iter_mut().find(|op| op.id == self.id) else {
            return false;
        };
        if op.interrupted {
            return false;
        }
        op.engine_index = engine_index;
        true
    }
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.shared
            .lock_state()
            .active_ops
            .retain(|op| op.id != self.id);
    }
}

/// Tries recognition engines in the caller-supplied order, switching to the next configured
/// engine on retryable failures (never on authentication failure or cancellation) and temporarily
/// skipping an engine after consecutive retryable failures until its skip window elapses.
///
/// Streaming sessions buffer pushed samples so a retryable mid-stream or finish failure can be
/// replayed on the next engine without losing speech; single-session audio is bounded by
/// `AsrCaps::max_duration_secs`, and single-engine instances pass calls straight through without
/// buffering.
#[derive(Clone)]
pub struct FallbackAsrEngine {
    shared: Arc<Shared>,
}

impl FallbackAsrEngine {
    pub fn new(
        engines: Vec<Arc<dyn AsrEngine>>,
        clock: Arc<dyn Clock>,
        config: AsrFallbackConfig,
    ) -> AppResult<Self> {
        Self::build(
            engines.into_iter().map(|engine| (None, engine)).collect(),
            clock,
            config,
        )
    }

    /// Creates a fallback chain carrying each candidate's concrete [`ModelId`] so failure routes
    /// and diagnostic logs distinguish multiple models under the same engine.
    pub fn new_with_model_ids(
        engines: Vec<(ModelId, Arc<dyn AsrEngine>)>,
        clock: Arc<dyn Clock>,
        config: AsrFallbackConfig,
    ) -> AppResult<Self> {
        Self::build(
            engines
                .into_iter()
                .map(|(model_id, engine)| (Some(model_id), engine))
                .collect(),
            clock,
            config,
        )
    }

    fn build(
        engines: Vec<(Option<ModelId>, Arc<dyn AsrEngine>)>,
        clock: Arc<dyn Clock>,
        config: AsrFallbackConfig,
    ) -> AppResult<Self> {
        if engines.is_empty() {
            return Err(AppError::validation("at least one ASR engine is required"));
        }
        config.validate()?;

        let mut caps = engines[0].1.capabilities();
        let sample_rate_hz = caps.sample_rate_hz;
        let mut entries = Vec::with_capacity(engines.len());
        let mut min_max_duration = caps.max_duration_secs;
        let mut all_local = caps.operates_locally;

        for (idx, (model_id, engine)) in engines.into_iter().enumerate() {
            let entry_caps = if idx == 0 {
                caps.clone()
            } else {
                engine.capabilities()
            };
            if entry_caps.sample_rate_hz != sample_rate_hz {
                return Err(AppError::validation(format!(
                    "ASR engines must share one sample rate: first expects {sample_rate_hz} Hz, \
                     but {} expects {} Hz",
                    engine.id(),
                    entry_caps.sample_rate_hz
                )));
            }
            if let Some(limit) = entry_caps.max_duration_secs {
                min_max_duration = Some(min_max_duration.map_or(limit, |cur| cur.min(limit)));
            }
            all_local &= entry_caps.operates_locally;
            entries.push(EngineEntry {
                engine,
                caps: entry_caps,
                model_id,
            });
        }

        if entries.len() > 1 {
            caps.max_duration_secs = min_max_duration;
            caps.operates_locally = all_local;
        }

        let health = (0..entries.len())
            .map(|_| EngineHealth::default())
            .collect();
        Ok(Self {
            shared: Arc::new(Shared {
                engines: entries,
                caps,
                clock,
                config,
                next_op_id: AtomicU64::new(0),
                state: Mutex::new(FallbackState {
                    health,
                    active_ops: Vec::new(),
                }),
            }),
        })
    }
}

impl AsrEngine for FallbackAsrEngine {
    fn id(&self) -> ProviderId {
        self.shared.engines[0].engine.id()
    }

    fn capabilities(&self) -> AsrCaps {
        self.shared.caps.clone()
    }

    fn interrupt(&self) {
        if self.shared.engines.len() == 1 {
            self.shared.engines[0].engine.interrupt();
            return;
        }
        let to_interrupt: Vec<Arc<dyn AsrEngine>> = {
            let mut state = self.shared.lock_state();
            let mut indices = Vec::new();
            for op in &mut state.active_ops {
                op.interrupted = true;
                if !indices.contains(&op.engine_index) {
                    indices.push(op.engine_index);
                }
            }
            indices
                .into_iter()
                .map(|idx| Arc::clone(&self.shared.engines[idx].engine))
                .collect()
        };
        for engine in to_interrupt {
            engine.interrupt();
        }
    }

    fn start(&self, mut opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        if self.shared.engines.len() == 1 {
            let entry = &self.shared.engines[0];
            if let Some(filtered) = filter_supported_languages(&entry.caps, &opts.languages) {
                opts.languages = filtered;
            }
            return entry.engine.start(opts);
        }

        let candidates = self.shared.candidate_order();
        let op = OpGuard::register(&self.shared, candidates[0]);
        let mut failed_routes = Vec::new();
        let mut primary_failure_kind = None;
        let (position, session) = self.shared.try_candidates(
            CandidateRun {
                candidates: &candidates,
                start_pos: 0,
                op: &op,
                failed_routes: &mut failed_routes,
                primary_failure_kind: &mut primary_failure_kind,
                last_error: None,
            },
            &opts,
            |entry, adapted| entry.engine.start(adapted),
            |mut session| {
                let _ = session.cancel();
            },
        )?;
        Ok(Box::new(FallbackSession::new(
            Arc::clone(&self.shared),
            opts,
            candidates,
            position,
            session,
            failed_routes,
            primary_failure_kind,
            op,
        )))
    }

    fn transcribe(&self, samples: &[f32], mut opts: AsrOptions) -> AppResult<Transcript> {
        if self.shared.engines.len() == 1 {
            let entry = &self.shared.engines[0];
            if let Some(filtered) = filter_supported_languages(&entry.caps, &opts.languages) {
                opts.languages = filtered;
            }
            return entry.engine.transcribe(samples, opts);
        }

        let candidates = self.shared.candidate_order();
        let op = OpGuard::register(&self.shared, candidates[0]);
        let mut failed_routes = Vec::new();
        let mut primary_failure_kind = None;
        let (position, mut transcript) = self.shared.try_candidates(
            CandidateRun {
                candidates: &candidates,
                start_pos: 0,
                op: &op,
                failed_routes: &mut failed_routes,
                primary_failure_kind: &mut primary_failure_kind,
                last_error: None,
            },
            &opts,
            |entry, adapted| entry.engine.transcribe(samples, adapted),
            |_| {},
        )?;
        let winner_idx = candidates[position];
        self.shared.record_success(winner_idx);
        attach_routes(
            &mut transcript,
            &failed_routes,
            &self.shared.engines[winner_idx],
            opts.model_id,
            winner_idx != 0,
            primary_failure_kind.or_else(|| self.shared.last_failure_kind(0)),
        );
        Ok(transcript)
    }
}

pub(crate) fn should_fallback(err: &AppError) -> bool {
    err.retryable && !err.is_cancelled() && err.kind != ErrorKind::AuthenticationFailed
}

pub(crate) fn interrupted_error() -> AppError {
    AppError::cancelled("the recognition was interrupted")
}

pub(crate) fn interrupted_or(err: AppError) -> AppError {
    if err.is_cancelled() {
        err
    } else {
        interrupted_error()
    }
}
