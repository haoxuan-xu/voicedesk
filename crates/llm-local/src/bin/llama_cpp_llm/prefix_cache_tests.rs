use std::cell::Cell;
use std::rc::Rc;

use super::*;

#[derive(Debug)]
struct TrackedSnapshot {
    tokens: Vec<i32>,
    live_count: Rc<Cell<usize>>,
}

impl Drop for TrackedSnapshot {
    fn drop(&mut self) {
        self.live_count.set(self.live_count.get() - 1);
    }
}

#[derive(Debug, Default)]
struct FakeMemory {
    supports_partial_clear: bool,
    fail_save: bool,
    fail_restore: bool,
    tokens: Vec<i32>,
    clear_all_calls: usize,
    clear_suffix_calls: usize,
    save_calls: Cell<usize>,
    restore_calls: usize,
    live_snapshots: Rc<Cell<usize>>,
    max_live_snapshots_during_save: Cell<usize>,
}

impl FakeMemory {
    fn new(supports_partial_clear: bool) -> Self {
        Self {
            supports_partial_clear,
            ..Self::default()
        }
    }

    fn eval(&mut self, tokens: &[i32]) {
        self.tokens.extend_from_slice(tokens);
    }
}

impl PrefixMemory for FakeMemory {
    type Snapshot = TrackedSnapshot;

    fn clear_all(&mut self) {
        self.clear_all_calls += 1;
        self.tokens.clear();
    }

    fn clear_suffix(&mut self, from_pos: u32) -> bool {
        self.clear_suffix_calls += 1;
        if !self.supports_partial_clear {
            return false;
        }
        self.tokens.truncate(from_pos as usize);
        true
    }

    fn save_snapshot(&self) -> Option<Self::Snapshot> {
        self.save_calls.set(self.save_calls.get() + 1);
        if self.fail_save || self.tokens.is_empty() {
            return None;
        }
        let next_live = self.live_snapshots.get() + 1;
        self.live_snapshots.set(next_live);
        if next_live > self.max_live_snapshots_during_save.get() {
            self.max_live_snapshots_during_save.set(next_live);
        }
        Some(TrackedSnapshot {
            tokens: self.tokens.clone(),
            live_count: Rc::clone(&self.live_snapshots),
        })
    }

    fn restore_snapshot(&mut self, snapshot: &Self::Snapshot) -> bool {
        self.restore_calls += 1;
        if self.fail_restore || snapshot.tokens.is_empty() {
            return false;
        }
        self.tokens = snapshot.tokens.clone();
        true
    }
}

#[test]
fn attention_model_reuses_resident_prefix_in_place_without_snapshot_copies() {
    let mut mem = FakeMemory::new(true);
    let mut cache = PrefixCache::default();

    let sys = [10, 11, 12];
    let first = [10, 11, 12, 20, 21];
    let second = [10, 11, 12, 30, 31, 32];

    assert_eq!(
        cache.prepare(&mut mem, &first, Some(&sys)),
        PrefixPlan::EvaluateAndCapture(3)
    );
    mem.eval(&first[..3]);
    cache.after_prefix_evaluated(&mem, &first[..3]);
    assert_eq!(mem.save_calls.get(), 1);
    mem.eval(&first[3..]);
    mem.eval(&[99]);
    cache.finish_ok(&mut mem, Some(&sys));
    assert_eq!(mem.tokens, sys);
    assert_eq!(mem.clear_all_calls, 0);

    assert_eq!(
        cache.prepare(&mut mem, &second, Some(&sys)),
        PrefixPlan::ReuseFrom(3)
    );
    mem.eval(&second[3..]);
    assert_eq!(mem.tokens, second);
    cache.finish_ok(&mut mem, Some(&sys));
    assert_eq!(mem.tokens, sys);
    assert_eq!(mem.restore_calls, 0);

    let other_sys = [40, 41];
    let third = [40, 41, 50];
    assert_eq!(
        cache.prepare(&mut mem, &third, Some(&other_sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
    assert!(mem.tokens.is_empty());
    mem.eval(&third[..2]);
    cache.after_prefix_evaluated(&mem, &third[..2]);
    assert_eq!(mem.save_calls.get(), 1);
    mem.eval(&third[2..]);
    assert_eq!(mem.tokens, third);
    cache.finish_ok(&mut mem, Some(&other_sys));
    assert_eq!(mem.tokens, other_sys);
}

#[test]
fn hybrid_recurrent_model_snapshots_prefix_once_and_restores_on_followup_requests() {
    let mut mem = FakeMemory::new(false);
    let mut cache = PrefixCache::default();

    let sys = [10, 11, 12, 13];
    let first = [10, 11, 12, 13, 20, 21];
    let second = [10, 11, 12, 13, 30];

    assert_eq!(
        cache.prepare(&mut mem, &first, Some(&sys)),
        PrefixPlan::EvaluateAndCapture(4)
    );
    mem.eval(&first[..4]);
    cache.after_prefix_evaluated(&mem, &first[..4]);
    assert_eq!(mem.save_calls.get(), 1);
    mem.eval(&first[4..]);
    mem.eval(&[88, 89]);
    cache.finish_ok(&mut mem, Some(&sys));
    assert!(mem.tokens.is_empty());
    assert_eq!(mem.clear_suffix_calls, 1);

    assert_eq!(
        cache.prepare(&mut mem, &second, Some(&sys)),
        PrefixPlan::ReuseFrom(4)
    );
    assert_eq!(mem.restore_calls, 1);
    assert_eq!(mem.save_calls.get(), 1);
    assert_eq!(mem.tokens, sys);
    mem.eval(&second[4..]);
    assert_eq!(mem.tokens, second);
    cache.finish_ok(&mut mem, Some(&sys));
    assert_eq!(mem.clear_suffix_calls, 1);
    assert!(mem.tokens.is_empty());

    assert_eq!(
        cache.prepare(&mut mem, &first, Some(&sys)),
        PrefixPlan::ReuseFrom(4)
    );
    mem.eval(&[77]);
    cache.finish_aborted(&mut mem);
    assert!(mem.tokens.is_empty());

    assert_eq!(
        cache.prepare(&mut mem, &second, Some(&sys)),
        PrefixPlan::EvaluateAndCapture(4)
    );
    mem.eval(&second[..4]);
    cache.after_prefix_evaluated(&mem, &second[..4]);
    assert_eq!(mem.save_calls.get(), 2);
    mem.eval(&second[4..]);
    cache.finish_ok(&mut mem, Some(&sys));

    let updated_dict_sys = [10, 11, 12, 13, 90, 91];
    let with_dict = [10, 11, 12, 13, 90, 91, 30];
    assert_eq!(
        cache.prepare(&mut mem, &with_dict, Some(&updated_dict_sys)),
        PrefixPlan::EvaluateAndCapture(6)
    );
    mem.eval(&with_dict[..6]);
    cache.after_prefix_evaluated(&mem, &with_dict[..6]);
    assert_eq!(mem.save_calls.get(), 3);
    mem.eval(&with_dict[6..]);
    cache.finish_ok(&mut mem, Some(&updated_dict_sys));

    cache.reset();
    assert_eq!(
        cache.prepare(&mut mem, &with_dict, Some(&updated_dict_sys)),
        PrefixPlan::EvaluateAndCapture(6)
    );
    mem.eval(&with_dict[..6]);
    cache.after_prefix_evaluated(&mem, &with_dict[..6]);
    assert_eq!(mem.save_calls.get(), 4);
    mem.eval(&with_dict[6..]);
    cache.finish_ok(&mut mem, Some(&updated_dict_sys));
    assert_eq!(mem.clear_suffix_calls, 2);
}

#[test]
fn mismatched_boundary_or_restore_failure_falls_back_safely_to_full_evaluation() {
    let mut mem = FakeMemory::new(false);
    let mut cache = PrefixCache::default();

    let prompt = [10, 11, 99, 20];
    let bad_prefix = [10, 11, 12];
    assert_eq!(
        cache.prepare(&mut mem, &prompt, Some(&bad_prefix)),
        PrefixPlan::EvaluateFull
    );
    cache.finish_ok(&mut mem, None);

    assert_eq!(
        cache.prepare(&mut mem, &prompt, Some(&prompt)),
        PrefixPlan::EvaluateFull
    );
    cache.finish_ok(&mut mem, None);

    let sys = [10, 11];
    assert_eq!(
        cache.prepare(&mut mem, &prompt, Some(&sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
    mem.eval(&prompt[..2]);
    cache.after_prefix_evaluated(&mem, &prompt[..2]);
    assert_eq!(mem.save_calls.get(), 1);
    cache.finish_ok(&mut mem, Some(&sys));

    mem.fail_restore = true;
    assert_eq!(
        cache.prepare(&mut mem, &prompt, Some(&sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
    assert!(mem.tokens.is_empty());
    cache.finish_ok(&mut mem, Some(&sys));
}

#[test]
fn changing_prefix_drops_previous_snapshot_before_capturing_and_does_not_retain_it_on_save_failure()
{
    let mut mem = FakeMemory::new(false);
    let mut cache = PrefixCache::default();

    let first_sys = [10, 11, 12];
    let first_prompt = [10, 11, 12, 20];
    assert_eq!(
        cache.prepare(&mut mem, &first_prompt, Some(&first_sys)),
        PrefixPlan::EvaluateAndCapture(3)
    );
    mem.eval(&first_prompt[..3]);
    cache.after_prefix_evaluated(&mem, &first_prompt[..3]);
    mem.eval(&first_prompt[3..]);
    cache.finish_ok(&mut mem, Some(&first_sys));
    assert_eq!(mem.live_snapshots.get(), 1);
    assert_eq!(mem.max_live_snapshots_during_save.get(), 1);

    let second_sys = [30, 31];
    let second_prompt = [30, 31, 40];
    assert_eq!(
        cache.prepare(&mut mem, &second_prompt, Some(&second_sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
    assert_eq!(mem.live_snapshots.get(), 0);
    mem.eval(&second_prompt[..2]);
    cache.after_prefix_evaluated(&mem, &second_prompt[..2]);
    mem.eval(&second_prompt[2..]);
    cache.finish_ok(&mut mem, Some(&second_sys));
    assert_eq!(mem.live_snapshots.get(), 1);
    assert_eq!(mem.max_live_snapshots_during_save.get(), 1);

    mem.fail_save = true;
    let third_sys = [50, 51];
    let third_prompt = [50, 51, 60];
    assert_eq!(
        cache.prepare(&mut mem, &third_prompt, Some(&third_sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
    mem.eval(&third_prompt[..2]);
    cache.after_prefix_evaluated(&mem, &third_prompt[..2]);
    mem.eval(&third_prompt[2..]);
    cache.finish_ok(&mut mem, Some(&third_sys));
    assert_eq!(mem.live_snapshots.get(), 0);

    mem.fail_save = false;
    assert_eq!(
        cache.prepare(&mut mem, &second_prompt, Some(&second_sys)),
        PrefixPlan::EvaluateAndCapture(2)
    );
}

#[test]
fn empty_serialized_snapshot_lengths_are_rejected() {
    assert!(!is_valid_snapshot_len(0));
    assert!(is_valid_snapshot_len(1));
    assert!(is_valid_snapshot_len(4096));
}
