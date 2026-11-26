use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dictation_api::SystemAudioMuter;
use dictation_types::{AppError, AppResult};

use super::{MuteControlSnapshot, OutputMuteBackend, OutputMuteSnapshot, SystemMuteGuard};

fn temp_record_path(name: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!(
            "voicedeck-audio-mute-test-{}-{seq}",
            std::process::id()
        ))
        .join(name)
}

#[derive(Debug, Clone)]
struct FakeState {
    snapshot: OutputMuteSnapshot,
    apply_calls: usize,
    restore_calls: usize,
    fail_apply: Option<String>,
    fail_restore: Option<String>,
}

#[derive(Clone)]
struct FakeMuteBackend {
    state: Arc<Mutex<FakeState>>,
}

impl FakeMuteBackend {
    fn switch(muted: bool) -> Self {
        Self::with_snapshot(OutputMuteSnapshot {
            backend: "fake".to_owned(),
            target_id: Some("built-in-speakers".to_owned()),
            control: MuteControlSnapshot::Switch {
                muted,
                channels: Vec::new(),
            },
        })
    }

    fn scalar_volumes(channels: Vec<(u32, f32)>) -> Self {
        Self::with_snapshot(OutputMuteSnapshot {
            backend: "fake".to_owned(),
            target_id: Some("usb-dac".to_owned()),
            control: MuteControlSnapshot::ScalarVolumes { channels },
        })
    }

    fn with_snapshot(snapshot: OutputMuteSnapshot) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                snapshot,
                apply_calls: 0,
                restore_calls: 0,
                fail_apply: None,
                fail_restore: None,
            })),
        }
    }

    fn current(&self) -> OutputMuteSnapshot {
        self.state.lock().unwrap().snapshot.clone()
    }

    fn apply_calls(&self) -> usize {
        self.state.lock().unwrap().apply_calls
    }

    fn restore_calls(&self) -> usize {
        self.state.lock().unwrap().restore_calls
    }

    fn set_muted(&self, muted: bool) {
        let mut guard = self.state.lock().unwrap();
        if let MuteControlSnapshot::Switch {
            muted: ref mut current,
            ..
        } = guard.snapshot.control
        {
            *current = muted;
        }
    }

    fn set_scalar_volumes(&self, volumes: Vec<(u32, f32)>) {
        let mut guard = self.state.lock().unwrap();
        guard.snapshot.control = MuteControlSnapshot::ScalarVolumes { channels: volumes };
    }
}

impl OutputMuteBackend for FakeMuteBackend {
    fn capture_current(&self) -> AppResult<OutputMuteSnapshot> {
        Ok(self.state.lock().unwrap().snapshot.clone())
    }

    fn read_for(&self, _snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
        Ok(self.state.lock().unwrap().snapshot.clone())
    }

    fn apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        let mut guard = self.state.lock().unwrap();
        guard.apply_calls += 1;
        if let Some(message) = &guard.fail_apply {
            return Err(AppError::audio(message.clone()));
        }
        match &snapshot.control {
            MuteControlSnapshot::Switch { channels, .. } => {
                guard.snapshot.control = MuteControlSnapshot::Switch {
                    muted: true,
                    channels: channels.clone(),
                };
            }
            MuteControlSnapshot::ScalarVolumes { channels } => {
                guard.snapshot.control = MuteControlSnapshot::ScalarVolumes {
                    channels: channels.iter().map(|&(ch, _)| (ch, 0.0)).collect(),
                };
            }
            MuteControlSnapshot::IntegerVolumes {
                min_value,
                channels,
            } => {
                guard.snapshot.control = MuteControlSnapshot::IntegerVolumes {
                    min_value: *min_value,
                    channels: channels.iter().map(|&(ch, _)| (ch, *min_value)).collect(),
                };
            }
        }
        Ok(())
    }

    fn restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        let mut guard = self.state.lock().unwrap();
        guard.restore_calls += 1;
        if let Some(message) = &guard.fail_restore {
            return Err(AppError::audio(message.clone()));
        }
        guard.snapshot = snapshot.clone();
        Ok(())
    }
}

#[test]
fn mute_then_restore_silences_and_restores_original_state_and_removes_record() {
    let record = temp_record_path("audio-mute-state.json");
    let backend = FakeMuteBackend::switch(false);
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    assert!(!guard.is_holding());
    guard.mute().unwrap();
    assert!(guard.is_holding());
    assert!(backend.current().is_already_silent());
    assert!(
        record.exists(),
        "recovery record must be written while muted"
    );
    assert_eq!(backend.apply_calls(), 1);

    guard.mute().unwrap();
    assert_eq!(backend.apply_calls(), 1);

    guard.restore().unwrap();
    assert!(!guard.is_holding());
    assert!(!backend.current().is_already_silent());
    assert!(
        !record.exists(),
        "recovery record must be removed after restore"
    );
    assert_eq!(backend.restore_calls(), 1);

    guard.restore().unwrap();
    assert_eq!(backend.restore_calls(), 1);
}

#[test]
fn already_muted_output_is_not_modified_or_unmuted_later() {
    let record = temp_record_path("already-muted.json");
    let backend = FakeMuteBackend::switch(true);
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    guard.mute().unwrap();
    assert!(!guard.is_holding());
    assert!(!record.exists());
    assert_eq!(backend.apply_calls(), 0);
    assert!(backend.current().is_already_silent());

    guard.restore().unwrap();
    assert_eq!(backend.restore_calls(), 0);
    assert!(backend.current().is_already_silent());
}

#[test]
fn scalar_volume_fallback_silences_to_zero_and_restores_exact_channel_volumes() {
    let record = temp_record_path("scalar.json");
    let original = vec![(1, 0.42), (2, 0.68)];
    let backend = FakeMuteBackend::scalar_volumes(original.clone());
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    guard.mute().unwrap();
    assert_eq!(
        backend.current().control,
        MuteControlSnapshot::ScalarVolumes {
            channels: vec![(1, 0.0), (2, 0.0)],
        }
    );

    guard.restore().unwrap();
    assert_eq!(
        backend.current().control,
        MuteControlSnapshot::ScalarVolumes { channels: original }
    );
    assert!(!record.exists());
}

#[test]
fn zero_scalar_volume_counts_as_already_silent_and_stays_zero() {
    let record = temp_record_path("zero-scalar.json");
    let backend = FakeMuteBackend::scalar_volumes(vec![(1, 0.0), (2, 0.0)]);
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    guard.mute().unwrap();
    assert_eq!(backend.apply_calls(), 0);
    assert!(!record.exists());
    guard.restore().unwrap();
    assert_eq!(backend.restore_calls(), 0);
}

#[test]
fn startup_recovers_orphaned_mute_record_left_after_a_crash() {
    let record = temp_record_path("crash-recovery.json");
    let backend = FakeMuteBackend::scalar_volumes(vec![(1, 0.75), (2, 0.75)]);

    let crashed_guard = SystemMuteGuard::new(backend.clone(), record.clone());
    crashed_guard.mute().unwrap();
    assert!(record.exists());
    assert!(backend.current().is_already_silent());
    std::mem::forget(crashed_guard);

    let recovered = SystemMuteGuard::new(backend.clone(), record.clone());
    assert!(!recovered.is_holding());
    assert!(!record.exists());
    assert_eq!(
        backend.current().control,
        MuteControlSnapshot::ScalarVolumes {
            channels: vec![(1, 0.75), (2, 0.75)],
        }
    );
    assert_eq!(backend.restore_calls(), 1);
}

#[test]
fn startup_recovery_respects_user_manual_unmute_after_crash() {
    let record = temp_record_path("manual-unmute.json");
    let backend = FakeMuteBackend::scalar_volumes(vec![(1, 0.60), (2, 0.60)]);

    let crashed_guard = SystemMuteGuard::new(backend.clone(), record.clone());
    crashed_guard.mute().unwrap();
    std::mem::forget(crashed_guard);

    backend.set_scalar_volumes(vec![(1, 0.35), (2, 0.35)]);

    let _recovered = SystemMuteGuard::new(backend.clone(), record.clone());
    assert!(!record.exists());
    assert_eq!(backend.restore_calls(), 0);
    assert_eq!(
        backend.current().control,
        MuteControlSnapshot::ScalarVolumes {
            channels: vec![(1, 0.35), (2, 0.35)],
        }
    );
}

#[test]
fn restore_respects_user_manual_unmute_during_recording() {
    let record = temp_record_path("manual-unmute-during.json");
    let backend = FakeMuteBackend::switch(false);
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    guard.mute().unwrap();
    backend.set_muted(false);

    guard.restore().unwrap();
    assert_eq!(backend.restore_calls(), 0);
    assert!(!record.exists());
}

#[test]
fn dropping_guard_restores_muted_output_automatically() {
    let record = temp_record_path("drop-restore.json");
    let backend = FakeMuteBackend::switch(false);
    {
        let guard = SystemMuteGuard::new(backend.clone(), record.clone());
        guard.mute().unwrap();
        assert!(backend.current().is_already_silent());
    }
    assert!(!backend.current().is_already_silent());
    assert!(!record.exists());
    assert_eq!(backend.restore_calls(), 1);
}

#[test]
fn apply_mute_failure_cleans_up_record_and_does_not_hold() {
    let record = temp_record_path("apply-failure.json");
    let backend = FakeMuteBackend::switch(false);
    backend.state.lock().unwrap().fail_apply = Some("device disconnected".to_owned());
    let guard = SystemMuteGuard::new(backend.clone(), record.clone());

    let error = guard.mute().expect_err("apply failure should propagate");
    assert!(error.message.contains("device disconnected"));
    assert!(!guard.is_holding());
    assert!(!record.exists());
}

#[test]
fn corrupt_recovery_record_is_removed_safely_on_startup() {
    let record = temp_record_path("corrupt.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, b"{not valid json").unwrap();
    let backend = FakeMuteBackend::switch(false);

    let guard = SystemMuteGuard::new(backend.clone(), record.clone());
    assert!(!guard.is_holding());
    assert!(!record.exists());
    assert_eq!(backend.restore_calls(), 0);
}

#[test]
#[ignore = "reads and temporarily mutes the host system default audio output device"]
fn host_system_mute_roundtrip_restores_original_state() {
    let record = temp_record_path("host-roundtrip.json");
    let backend = super::SystemOutputMuteBackend::new();
    let before = backend.capture_current().expect("host output state");
    let guard = SystemMuteGuard::new(backend, record.clone());

    guard.mute().expect("mute host output");
    guard.restore().expect("restore host output");

    let after = backend.capture_current().expect("host output state after");
    assert_eq!(before.control, after.control);
    assert!(!record.exists());
}
