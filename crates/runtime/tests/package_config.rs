use runtime::RuntimeConfig;

#[test]
fn the_shipped_configuration_loads_and_invalid_values_are_refused() {
    let config = RuntimeConfig::bundled().unwrap();
    assert!(config.cut_after_ms > 0);
    assert!(config.retention_prune_interval_ms > 0);
    assert!(config.soft_cut_max_ms >= config.cut_after_ms);
    assert!(config.soft_cut_quiet_window_ms > 0);
    assert!(config.cut_min_silence_ms > 0);
    assert!((0.0..=1.0).contains(&config.cut_silence_threshold));
    assert!(config.llm_unload_poll_ms > 0);
    assert!(config.shortcut_command_timeout_ms > 0);
    assert!(config.shortcut_recovery.initial_delay_ms > 0);
    assert!(config.shortcut_recovery.max_delay_ms >= config.shortcut_recovery.initial_delay_ms);
    assert!(config.asr_fallback.failures_before_skip > 0);
    assert!(config.asr_fallback.skip_duration_ms > 0);
    assert!(config.learning.min_occurrences > 0);
    assert!(config.learning.min_distinct_days > 0);
    assert!(config.learning.history_edit_weight > 0);
    assert!(config.learning.history_edit_min_distinct_days > 0);
    assert!(config.learning.min_candidate_graphemes > 0);
    assert!(config.learning.max_candidate_graphemes >= config.learning.min_candidate_graphemes);
    assert!(config.learning.max_edits_per_utterance > 0);
    assert!((0.0..=1.0).contains(&config.learning.min_similarity));
    assert!(config.learning.pending_expiry_days > 0);

    let valid_cutting = r#""retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20"#;
    let valid_learning = r#"{"minOccurrences": 3, "minDistinctDays": 2, "historyEditWeight": 3, "historyEditMinDistinctDays": 1, "minCandidateGraphemes": 2, "maxCandidateGraphemes": 32, "maxEditsPerUtterance": 3, "minSimilarity": 0.4, "pendingExpiryDays": 30}"#;
    let valid_recovery = r#"{"initialDelayMs": 1000, "maxDelayMs": 30000}"#;
    let valid_fallback = r#"{"failuresBeforeSkip": 3, "skipDurationMs": 60000}"#;

    for invalid in [
        format!(
            r#"{{"captureChunkMs": 0, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 0, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 0, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 5000, "softCutMaxMs": 4000, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 0, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 4000, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 500, "cutMinSilenceMs": 180, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 0, "cutSilenceThreshold": 0.45, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, "retentionPruneIntervalMs": 3600000, "cutAfterMs": 3500, "softCutMaxMs": 7500, "softCutQuietWindowMs": 100, "softCutTailGuardMs": 250, "cutMinSilenceMs": 180, "cutSilenceThreshold": 1.2, "llmUnloadPollMs": 20, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 0, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {{"initialDelayMs": 0, "maxDelayMs": 30000}}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {{"initialDelayMs": 2000, "maxDelayMs": 1000}}, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "asrFallback": {valid_fallback}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {{"failuresBeforeSkip": 0, "skipDurationMs": 60000}}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {{"failuresBeforeSkip": 3, "skipDurationMs": 0}}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "learning": {valid_learning}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {{"minOccurrences": 0, "minDistinctDays": 2, "historyEditWeight": 3, "historyEditMinDistinctDays": 1, "minCandidateGraphemes": 2, "maxCandidateGraphemes": 32, "maxEditsPerUtterance": 3, "minSimilarity": 0.4, "pendingExpiryDays": 30}}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {{"minOccurrences": 3, "minDistinctDays": 2, "historyEditWeight": 3, "historyEditMinDistinctDays": 1, "minCandidateGraphemes": 5, "maxCandidateGraphemes": 4, "maxEditsPerUtterance": 3, "minSimilarity": 0.4, "pendingExpiryDays": 30}}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {{"minOccurrences": 3, "minDistinctDays": 2, "historyEditWeight": 3, "historyEditMinDistinctDays": 1, "minCandidateGraphemes": 2, "maxCandidateGraphemes": 32, "maxEditsPerUtterance": 3, "minSimilarity": 1.5, "pendingExpiryDays": 30}}}}"#
        ),
        format!(
            r#"{{"captureChunkMs": 20, "doubleTapWithinMs": 400, "pauseCheckMs": 100, "idleCheckMs": 10000, {valid_cutting}, "shortcutCommandTimeoutMs": 5000, "shortcutRecovery": {valid_recovery}, "asrFallback": {valid_fallback}, "learning": {{"minOccurrences": 3, "minDistinctDays": 2, "historyEditWeight": 3, "historyEditMinDistinctDays": 1, "minCandidateGraphemes": 2, "maxCandidateGraphemes": 32, "maxEditsPerUtterance": 3, "minSimilarity": 0.4, "pendingExpiryDays": 0}}}}"#
        ),
        r#"{"captureChunkMs": 20}"#.to_owned(),
    ] {
        assert!(RuntimeConfig::from_json(&invalid).is_err(), "{invalid}");
    }
}
