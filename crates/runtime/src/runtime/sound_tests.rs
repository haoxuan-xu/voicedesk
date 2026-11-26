mod harness;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use audio::{MuteControlSnapshot, OutputMuteBackend, OutputMuteSnapshot, SystemMuteGuard};
use dictation_types::{AppResult, RecordingSource, SoundCue};
use pipeline::PipelineEvent;

use self::harness::{MODEL_ID, Step, setup_with, start_harness, tap_dictate, wait_for};
use super::RuntimeEvent;
use super::llm_tests::fakes::TempDir;

#[test]
fn start_then_finish_orders_start_cue_mute_capture_stop_restore_and_stop_cue() {
    let h = start_harness("snd-start-finish", None);
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        true,
        Some("headphones-1"),
        Some(65),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });
    tap_dictate(&h.hotkeys, 5);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })).then_some(())
    });

    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![
            Step::PlayCue {
                cue: SoundCue::Start,
                device: Some("headphones-1".to_owned()),
                volume: 65,
                blocking: true,
            },
            Step::Mute,
            Step::StartCapture,
            Step::StopCapture,
            Step::Restore,
            Step::PlayCue {
                cue: SoundCue::Stop,
                device: Some("headphones-1".to_owned()),
                volume: 65,
                blocking: false,
            },
        ]
    );
}

#[test]
fn start_then_cancel_restores_mute_before_stop_cue() {
    let h = start_harness("snd-start-cancel", None);
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        true,
        None,
        Some(80),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });

    h.runtime.cancel();
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. })).then_some(())
    });
    std::thread::sleep(Duration::from_millis(30));

    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![
            Step::PlayCue {
                cue: SoundCue::Start,
                device: None,
                volume: 80,
                blocking: true,
            },
            Step::Mute,
            Step::StartCapture,
            Step::CancelCapture,
            Step::Restore,
            Step::PlayCue {
                cue: SoundCue::Stop,
                device: None,
                volume: 80,
                blocking: false,
            },
        ]
    );
}

#[test]
fn capture_start_failure_and_missing_model_play_error_cue_without_leaving_muted() {
    let h = start_harness("snd-start-fail", None);
    h.runtime.configure(setup_with(
        None,
        RecordingSource::Microphone,
        true,
        true,
        None,
        Some(70),
    ));
    std::thread::sleep(Duration::from_millis(30));
    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelMissing).then_some(())
    });
    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![Step::PlayCue {
            cue: SoundCue::Error,
            device: None,
            volume: 70,
            blocking: false,
        }]
    );

    h.trace.lock().unwrap().clear();
    h.capture.fail_start.store(true, Ordering::SeqCst);
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        true,
        None,
        Some(70),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap_dictate(&h.hotkeys, 5);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::StartFailed(_)).then_some(())
    });
    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![
            Step::PlayCue {
                cue: SoundCue::Start,
                device: None,
                volume: 70,
                blocking: true,
            },
            Step::Mute,
            Step::StartCapture,
            Step::Restore,
            Step::PlayCue {
                cue: SoundCue::Error,
                device: None,
                volume: 70,
                blocking: false,
            },
        ]
    );
}

#[test]
fn interruption_and_recognition_failure_restore_mute_and_emit_error_cue() {
    let h = start_harness("snd-interrupted", None);
    h.capture
        .interrupt_after_start
        .store(true, Ordering::SeqCst);
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        true,
        None,
        Some(70),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Failed { .. })).then_some(())
    });
    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![
            Step::PlayCue {
                cue: SoundCue::Start,
                device: None,
                volume: 70,
                blocking: true,
            },
            Step::Mute,
            Step::StartCapture,
            Step::StopCapture,
            Step::Restore,
            Step::PlayCue {
                cue: SoundCue::Error,
                device: None,
                volume: 70,
                blocking: false,
            },
        ]
    );

    let h2 = start_harness("snd-rec-fail", None);
    h2.fail_recognise.store(true, Ordering::SeqCst);
    h2.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        true,
        None,
        Some(50),
    ));
    wait_for(&h2.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    tap_dictate(&h2.hotkeys, 1);
    wait_for(&h2.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });
    tap_dictate(&h2.hotkeys, 5);
    wait_for(&h2.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Failed { .. })).then_some(())
    });
    assert_eq!(
        *h2.trace.lock().unwrap(),
        vec![
            Step::PlayCue {
                cue: SoundCue::Start,
                device: None,
                volume: 50,
                blocking: true,
            },
            Step::Mute,
            Step::StartCapture,
            Step::StopCapture,
            Step::Restore,
            Step::PlayCue {
                cue: SoundCue::Stop,
                device: None,
                volume: 50,
                blocking: false,
            },
            Step::PlayCue {
                cue: SoundCue::Error,
                device: None,
                volume: 50,
                blocking: false,
            },
        ]
    );
}

#[test]
fn already_muted_system_is_never_unmuted_across_start_and_finish() {
    struct AlreadyMutedBackend {
        muted: Arc<AtomicBool>,
        apply_calls: Arc<AtomicUsize>,
        restore_calls: Arc<AtomicUsize>,
    }

    impl OutputMuteBackend for AlreadyMutedBackend {
        fn capture_current(&self) -> AppResult<OutputMuteSnapshot> {
            Ok(OutputMuteSnapshot {
                backend: "fake".to_owned(),
                target_id: None,
                control: MuteControlSnapshot::Switch {
                    muted: self.muted.load(Ordering::SeqCst),
                    channels: Vec::new(),
                },
            })
        }

        fn read_for(&self, _snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
            self.capture_current()
        }

        fn apply_mute(&self, _snapshot: &OutputMuteSnapshot) -> AppResult<()> {
            self.apply_calls.fetch_add(1, Ordering::SeqCst);
            self.muted.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn restore(&self, _snapshot: &OutputMuteSnapshot) -> AppResult<()> {
            self.restore_calls.fetch_add(1, Ordering::SeqCst);
            self.muted.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    let muted = Arc::new(AtomicBool::new(true));
    let apply_calls = Arc::new(AtomicUsize::new(0));
    let restore_calls = Arc::new(AtomicUsize::new(0));
    let temp = TempDir::new("snd-already-muted-record");
    let record_path = temp.0.join("audio-mute-state.json");
    let guard = Arc::new(SystemMuteGuard::new(
        AlreadyMutedBackend {
            muted: Arc::clone(&muted),
            apply_calls: Arc::clone(&apply_calls),
            restore_calls: Arc::clone(&restore_calls),
        },
        record_path.clone(),
    ));

    let h = start_harness("snd-already-muted", Some(guard));
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        false,
        None,
        Some(70),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });
    tap_dictate(&h.hotkeys, 5);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })).then_some(())
    });

    assert!(muted.load(Ordering::SeqCst), "must remain muted");
    assert_eq!(apply_calls.load(Ordering::SeqCst), 0);
    assert_eq!(restore_calls.load(Ordering::SeqCst), 0);
    assert!(!record_path.exists());
}

#[test]
fn disabling_mute_mid_recording_restores_immediately_and_system_audio_skips_mute() {
    let h = start_harness("snd-toggle-sysaudio", None);
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        true,
        false,
        None,
        Some(70),
    ));
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap_dictate(&h.hotkeys, 1);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::Microphone,
        false,
        false,
        None,
        Some(70),
    ));
    tap_dictate(&h.hotkeys, 5);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })).then_some(())
    });
    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![
            Step::Mute,
            Step::StartCapture,
            Step::Restore,
            Step::StopCapture,
        ]
    );

    h.trace.lock().unwrap().clear();
    h.runtime.configure(setup_with(
        Some(MODEL_ID),
        RecordingSource::SystemAudio,
        true,
        false,
        None,
        Some(70),
    ));
    std::thread::sleep(Duration::from_millis(30));
    tap_dictate(&h.hotkeys, 10);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Listening(_)).then_some(())
    });
    tap_dictate(&h.hotkeys, 15);
    wait_for(&h.rx, |e| {
        matches!(e, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })).then_some(())
    });
    assert_eq!(
        *h.trace.lock().unwrap(),
        vec![Step::StartCapture, Step::StopCapture]
    );
}
