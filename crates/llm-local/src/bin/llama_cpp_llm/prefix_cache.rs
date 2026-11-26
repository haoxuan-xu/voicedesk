//! Reuses evaluated system-prompt state across consecutive requests on the same loaded model.
//!
//! Pure attention models keep the prefix resident in the KV cache and trim only the variable
//! suffix after each completion. Hybrid and recurrent models cannot trim a sequence in place, so
//! the evaluated prefix state is snapshotted once and restored on subsequent requests.

use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::session::{LlamaStateSeqFlags, SeqState};

/// Backend memory operations needed to manage a reusable sequence-0 prefix.
pub(crate) trait PrefixMemory {
    type Snapshot;

    fn clear_all(&mut self);
    /// Removes tokens at positions `>= from_pos` on sequence 0, returning `false` when the model
    /// memory layout cannot partially roll back a sequence.
    fn clear_suffix(&mut self, from_pos: u32) -> bool;
    fn save_snapshot(&self) -> Option<Self::Snapshot>;
    fn restore_snapshot(&mut self, snapshot: &Self::Snapshot) -> bool;
}

pub(crate) struct ContextPrefixMemory<'a>(pub &'a mut LlamaContext<'static>);

pub(crate) fn is_valid_snapshot_len(byte_len: usize) -> bool {
    byte_len > 0
}

impl PrefixMemory for ContextPrefixMemory<'_> {
    type Snapshot = SeqState;

    fn clear_all(&mut self) {
        self.0.clear_kv_cache();
    }

    fn clear_suffix(&mut self, from_pos: u32) -> bool {
        matches!(
            self.0.clear_kv_cache_seq(Some(0), Some(from_pos), None),
            Ok(true)
        )
    }

    fn save_snapshot(&self) -> Option<Self::Snapshot> {
        self.0
            .state_seq_get(0, LlamaStateSeqFlags::empty())
            .ok()
            .filter(|state| is_valid_snapshot_len(state.byte_len()))
    }

    fn restore_snapshot(&mut self, snapshot: &Self::Snapshot) -> bool {
        is_valid_snapshot_len(snapshot.byte_len()) && self.0.state_seq_set(snapshot, 0).is_ok()
    }
}

/// How the caller should evaluate `prompt_tokens` after [`PrefixCache::prepare`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefixPlan {
    /// Sequence 0 already holds `0..prefix_len`; evaluate only `prefix_len..`.
    ReuseFrom(usize),
    /// Sequence 0 is empty; evaluate `0..prefix_len`, call [`PrefixCache::after_prefix_evaluated`],
    /// then evaluate `prefix_len..`.
    EvaluateAndCapture(usize),
    /// Sequence 0 is empty; evaluate all tokens from position 0 without caching a prefix.
    EvaluateFull,
}

struct CachedSnapshot<T, S> {
    tokens: Vec<T>,
    state: S,
}

pub(crate) struct PrefixCache<T, S> {
    supports_partial_clear: Option<bool>,
    resident_tokens: Vec<T>,
    snapshot: Option<CachedSnapshot<T, S>>,
    context_dirty: bool,
}

impl<T, S> Default for PrefixCache<T, S> {
    fn default() -> Self {
        Self {
            supports_partial_clear: None,
            resident_tokens: Vec::new(),
            snapshot: None,
            context_dirty: false,
        }
    }
}

impl<T: Clone + PartialEq, S> PrefixCache<T, S> {
    /// Prepares sequence 0 for evaluating `prompt_tokens` and returns which token range must be
    /// decoded. `candidate_prefix` is reused only when it is a strict token-for-token prefix of
    /// `prompt_tokens`.
    pub(crate) fn prepare(
        &mut self,
        mem: &mut impl PrefixMemory<Snapshot = S>,
        prompt_tokens: &[T],
        candidate_prefix: Option<&[T]>,
    ) -> PrefixPlan {
        let valid_prefix = candidate_prefix.filter(|prefix| {
            !prefix.is_empty()
                && prefix.len() < prompt_tokens.len()
                && prompt_tokens.starts_with(prefix)
        });

        let Some(prefix) = valid_prefix else {
            self.clear_context_if_needed(mem);
            self.context_dirty = true;
            return PrefixPlan::EvaluateFull;
        };

        if !self.context_dirty && self.resident_tokens.as_slice() == prefix {
            self.context_dirty = true;
            return PrefixPlan::ReuseFrom(prefix.len());
        }

        if self
            .snapshot
            .as_ref()
            .is_some_and(|cached| cached.tokens.as_slice() == prefix)
        {
            self.clear_context_if_needed(mem);
            let restored = self
                .snapshot
                .as_ref()
                .is_some_and(|cached| mem.restore_snapshot(&cached.state));
            if restored {
                self.context_dirty = true;
                return PrefixPlan::ReuseFrom(prefix.len());
            }
            mem.clear_all();
            self.snapshot = None;
            self.context_dirty = true;
            return PrefixPlan::EvaluateAndCapture(prefix.len());
        }

        self.clear_context_if_needed(mem);
        self.snapshot = None;
        self.context_dirty = true;
        PrefixPlan::EvaluateAndCapture(prefix.len())
    }

    /// Captures a state snapshot right after evaluating `prefix_tokens` unless the model is
    /// already known to support in-place partial KV trimming.
    pub(crate) fn after_prefix_evaluated(
        &mut self,
        mem: &impl PrefixMemory<Snapshot = S>,
        prefix_tokens: &[T],
    ) {
        if self.supports_partial_clear == Some(true) {
            return;
        }
        self.snapshot = None;
        if let Some(state) = mem.save_snapshot() {
            self.snapshot = Some(CachedSnapshot {
                tokens: prefix_tokens.to_vec(),
                state,
            });
        }
    }

    /// Cleans up sequence 0 after a completed generation, retaining `active_prefix` in place when
    /// supported or clearing the context while keeping any captured snapshot.
    pub(crate) fn finish_ok(
        &mut self,
        mem: &mut impl PrefixMemory<Snapshot = S>,
        active_prefix: Option<&[T]>,
    ) {
        if let Some(prefix) = active_prefix
            && self.supports_partial_clear != Some(false)
            && let Ok(keep_len) = u32::try_from(prefix.len())
        {
            if mem.clear_suffix(keep_len) {
                self.supports_partial_clear = Some(true);
                self.resident_tokens.clear();
                self.resident_tokens.extend_from_slice(prefix);
                self.snapshot = None;
                self.context_dirty = false;
                return;
            }
            self.supports_partial_clear = Some(false);
        }
        mem.clear_all();
        self.resident_tokens.clear();
        self.context_dirty = false;
    }

    /// Resets sequence 0 and drops any cached prefix state after an error or aborted stream so
    /// the next request recomputes cleanly from scratch.
    pub(crate) fn finish_aborted(&mut self, mem: &mut impl PrefixMemory<Snapshot = S>) {
        mem.clear_all();
        self.resident_tokens.clear();
        self.snapshot = None;
        self.context_dirty = false;
    }

    /// Drops all cached state when switching to a newly loaded model.
    pub(crate) fn reset(&mut self) {
        self.supports_partial_clear = None;
        self.resident_tokens.clear();
        self.snapshot = None;
        self.context_dirty = false;
    }

    fn clear_context_if_needed(&mut self, mem: &mut impl PrefixMemory<Snapshot = S>) {
        if self.context_dirty || !self.resident_tokens.is_empty() {
            mem.clear_all();
            self.resident_tokens.clear();
            self.context_dirty = false;
        }
    }
}

#[cfg(test)]
#[path = "prefix_cache_tests.rs"]
mod tests;
