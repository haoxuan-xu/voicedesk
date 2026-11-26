mod fakes;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_types::{ModelId, ShortcutId};
use pipeline::PipelineEvent;

use super::RuntimeEvent;
use super::llm_tests::fakes::DICTATE_SHORTCUT_ID;
use fakes::{BACKUP_MODEL_ID, EVENT_WAIT, Gate, Harness, PRIMARY_MODEL_ID, setup_with};

#[test]
fn immediate_unload_unloads_right_after_completion_and_reloads_on_next_dictation() {
    let harness = Harness::start();
    harness.configure_and_wait(setup_with(Some(0), &[]));

    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(harness.backend.counters.loads.load(Ordering::SeqCst), 0);
    assert_eq!(harness.backend.counters.live.load(Ordering::SeqCst), 0);

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.toggle_dictate(300);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })));

    harness.wait_until("model unloaded right after completion", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 1
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
    assert_eq!(harness.backend.counters.loads.load(Ordering::SeqCst), 1);

    harness
        .runtime
        .trigger_start(ShortcutId::new(DICTATE_SHORTCUT_ID), None);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.runtime.trigger_stop();
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })));

    harness.wait_until("model unloaded after second completion", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 2
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
    assert_eq!(harness.backend.counters.loads.load(Ordering::SeqCst), 2);
}

#[test]
fn immediate_unload_unloads_right_after_recognition_failure() {
    let harness = Harness::start();
    harness.backend.fail_recognise.store(true, Ordering::SeqCst);
    harness.configure_and_wait(setup_with(Some(0), &[]));

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.toggle_dictate(300);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Failed { .. })));

    harness.wait_until("model unloaded right after failure", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 1
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
}

#[test]
fn immediate_unload_unloads_right_after_cancelling_during_recording_and_processing() {
    let harness = Harness::start();
    harness.configure_and_wait(setup_with(Some(0), &[]));

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::ModelLoaded(_)));
    assert_eq!(harness.backend.counters.live.load(Ordering::SeqCst), 1);

    harness.runtime.cancel();
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. })));

    harness.wait_until("model unloaded right after recording cancel", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 1
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });

    let (started_tx, started_rx) = channel();
    let gate = Gate::closed();
    *harness.backend.recognise_started.lock().unwrap() = Some(started_tx);
    *harness.backend.recognise_gate.lock().unwrap() = Some(Arc::clone(&gate));

    harness.toggle_dictate(400);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.toggle_dictate(600);
    started_rx
        .recv_timeout(EVENT_WAIT)
        .expect("recognition started");

    harness.runtime.cancel();
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. })));

    harness.wait_until("model unloaded right after processing cancel", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 2
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
}

#[test]
fn immediate_unload_unloads_after_slow_preload_finishes_when_recording_cancelled_early() {
    let harness = Harness::start();
    let load_gate = Gate::closed();
    *harness.backend.load_gate.lock().unwrap() = Some(Arc::clone(&load_gate));
    harness.configure_and_wait(setup_with(Some(0), &[]));

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    load_gate.wait_until_entered();

    harness.runtime.cancel();
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. })));

    load_gate.release();
    harness.wait_until("late-finishing preload unloaded immediately", || {
        harness.backend.counters.loads.load(Ordering::SeqCst) == 1
            && harness.backend.counters.drops.load(Ordering::SeqCst) == 1
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
}

#[test]
fn switching_from_timed_unload_to_immediate_unloads_idle_model_right_away() {
    let harness = Harness::start();
    harness.runtime.configure(setup_with(Some(300), &[]));
    harness.wait_for(|e| matches!(e, RuntimeEvent::ModelLoaded(_)));
    assert_eq!(harness.backend.counters.live.load(Ordering::SeqCst), 1);

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.toggle_dictate(300);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })));
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(harness.backend.counters.live.load(Ordering::SeqCst), 1);
    assert_eq!(harness.backend.counters.drops.load(Ordering::SeqCst), 0);

    harness.runtime.configure(setup_with(Some(0), &[]));
    harness.wait_until("idle model unloaded on switching to immediate", || {
        harness.backend.counters.drops.load(Ordering::SeqCst) == 1
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
    });
}

#[test]
fn immediate_unload_unloads_both_primary_and_local_fallback_models() {
    let harness = Harness::start();
    harness
        .backend
        .fail_models
        .lock()
        .unwrap()
        .insert(ModelId::new(PRIMARY_MODEL_ID));
    harness.configure_and_wait(setup_with(Some(0), &[BACKUP_MODEL_ID]));

    harness.toggle_dictate(100);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Listening(_)));
    harness.toggle_dictate(300);
    harness.wait_for(|e| matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })));

    harness.wait_until("primary and fallback local models both unloaded", || {
        harness.backend.counters.loads.load(Ordering::SeqCst) == 2
            && harness.backend.counters.drops.load(Ordering::SeqCst) == 2
            && harness.backend.counters.live.load(Ordering::SeqCst) == 0
            && !harness.store.is_loaded(PRIMARY_MODEL_ID)
            && !harness.store.is_loaded(BACKUP_MODEL_ID)
    });
}
