#[path = "support/capture.rs"]
mod capture;
#[path = "support/fake_system_audio.rs"]
mod fake_system_audio;
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use audio::system_audio_tap::TapTrouble;
use audio::{CaptureTuning, SystemAudioSession};
use capture::{amplitude_at, device_audio, middle, tone};
use dictation_api::AudioCaptureSession;
use dictation_types::{AppError, AudioCaptureConfig, ErrorKind};
use fake_system_audio::{FakeSystemAudio, PATIENCE_MS, REOPEN_MS, capture, read, resampling};

#[test]
fn glitches_are_counted_and_capture_keeps_going() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    fake.report(TapTrouble::Glitch, "brief underrun");
    fake.report(TapTrouble::Glitch, "brief underrun");
    fake.deliver(&vec![0.4_f32; 160]);

    assert!(session.is_active());
    assert_eq!(session.interruption(), None);
    assert_eq!(session.dropouts(), 2);
    assert_eq!(read(&mut session).unwrap().len(), 160);
    assert_eq!(fake.opened_count(), 1);
    session.cancel().unwrap();
}

#[test]
fn lost_stream_ends_capture_and_keeps_audio_recorded_before_the_failure() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));
    let level = session.level();

    fake.deliver(&vec![0.5_f32; 240]);
    fake.report(TapTrouble::Lost, "audio daemon disconnected");

    assert!(!session.is_active());
    assert_eq!(level.get(), 0.0);
    let reason = session.interruption().expect("interruption recorded");
    assert_eq!(reason.kind, ErrorKind::AudioDevice);
    assert!(reason.message.contains("audio daemon disconnected"));

    let first = read(&mut session).expect("chunk before failure is kept");
    assert_eq!(first.len(), 160);

    let started = Instant::now();
    assert_eq!(session.read_chunk(Duration::from_secs(3)).unwrap(), None);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "read_chunk after stream loss waited {:?}",
        started.elapsed()
    );

    let rest = session.stop().expect("stop returns tail");
    assert_eq!(rest.samples.len(), 80);
    assert_eq!(fake.opened_count(), 1);
}

#[test]
fn permission_denied_on_reopen_gives_up_immediately_keeping_error_kind() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    fake.deliver(&vec![0.25_f32; 80]);
    fake.fail_with(AppError::permission_denied(
        None,
        "system audio recording access was revoked",
    ));
    fake.report(TapTrouble::Reopen, "format changed");

    let started = Instant::now();
    assert_eq!(session.read_chunk(Duration::from_secs(2)).unwrap(), None);
    assert!(
        started.elapsed() < Duration::from_millis(PATIENCE_MS),
        "permission failure must not retry for the full patience"
    );
    assert!(!session.is_active());
    let reason = session.interruption().expect("interruption recorded");
    assert_eq!(reason.kind, ErrorKind::PermissionDenied(None));

    let rest = session.stop().unwrap();
    assert_eq!(rest.samples.len(), 80);
}

#[test]
fn format_change_closes_old_stream_first_and_continues_seamlessly_in_new_format() {
    let fake = FakeSystemAudio::with_format(48_000, 2);
    fake.make_exclusive();
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 20));

    let first_mono = tone(48_000, 19_200, 300.0, 0.5);
    fake.deliver(&device_audio(&first_mono, 48_000, 2));

    let mut before = Vec::new();
    while let Some(chunk) = session.read_chunk(Duration::ZERO).unwrap() {
        before.extend_from_slice(&chunk.samples);
    }

    fake.set_format(44_100, 1);
    fake.report(TapTrouble::Reopen, "default output device changed");

    assert!(session.is_active());
    while let Some(chunk) = session.read_chunk(Duration::from_millis(20)).unwrap() {
        before.extend_from_slice(&chunk.samples);
    }
    assert_eq!(fake.opened_count(), 2);
    assert_eq!(fake.dropped_count(), 1);
    assert_eq!(session.dropouts(), 1);

    let second_mono = tone(44_100, 17_640, 600.0, 0.5);
    fake.deliver(&second_mono);

    let mut after = Vec::new();
    while let Some(chunk) = session.read_chunk(Duration::ZERO).unwrap() {
        after.extend_from_slice(&chunk.samples);
    }
    after.extend_from_slice(&session.stop().unwrap().samples);

    assert!(amplitude_at(middle(&before), 16_000, 300.0) > 0.45);
    assert!(amplitude_at(middle(&after), 16_000, 600.0) > 0.45);
}

#[test]
fn temporary_open_failures_during_recovery_are_retried_until_the_tap_comes_back() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    fake.fail_next_opens(3);
    fake.report(TapTrouble::Reopen, "output route switching");

    assert_eq!(
        session.read_chunk(Duration::from_millis(100)).unwrap(),
        None
    );
    assert!(session.is_active());
    assert_eq!(fake.opened_count(), 2);
    assert_eq!(session.dropouts(), 1);

    fake.deliver(&vec![0.6_f32; 160]);
    let chunk = read(&mut session).expect("audio resumes after recovery");
    assert_eq!(chunk.len(), 160);
    session.cancel().unwrap();
}

#[test]
fn recovery_that_never_succeeds_within_patience_ends_the_recording_keeping_audio() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    fake.deliver(&vec![0.4_f32; 80]);
    fake.fail_next_opens(10_000);
    fake.report(TapTrouble::Reopen, "tap disappeared");

    assert_eq!(
        session
            .read_chunk(Duration::from_millis(PATIENCE_MS + 100))
            .unwrap(),
        None
    );
    assert!(!session.is_active());
    let reason = session.interruption().expect("failure reason kept");
    assert_eq!(reason.kind, ErrorKind::AudioDevice);
    assert!(reason.message.contains("temporarily busy"));

    let rest = session.stop().unwrap();
    assert_eq!(rest.samples.len(), 80);
}

#[test]
fn a_tap_that_stops_right_after_reopening_is_paced_by_reopen_interval() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    fake.trouble_on_open(TapTrouble::Reopen);
    fake.report(TapTrouble::Reopen, "flapping");

    assert_eq!(
        session
            .read_chunk(Duration::from_millis(PATIENCE_MS + 100))
            .unwrap(),
        None
    );
    assert!(!session.is_active());
    let max_expected_reopens = (PATIENCE_MS / REOPEN_MS) as usize + 3;
    assert!(
        fake.opened_count() <= max_expected_reopens,
        "reopened {} times in {PATIENCE_MS} ms (interval {REOPEN_MS} ms)",
        fake.opened_count()
    );
    session.cancel().unwrap();
}

#[test]
fn recording_ends_automatically_when_max_recording_ms_is_reached() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let tuning = CaptureTuning {
        max_recording_ms: 50,
        ..capture()
    };
    let mut session = SystemAudioSession::start(
        Arc::new(fake.clone()),
        tuning,
        &resampling(),
        &AudioCaptureConfig::new(16_000, 10),
    )
    .unwrap();

    fake.deliver(&vec![0.5_f32; 1_200]);

    assert!(!session.is_active());
    let reason = session.interruption().expect("timeout interruption");
    assert_eq!(reason.kind, ErrorKind::Timeout);

    let mut total = Vec::new();
    while let Some(chunk) = session.read_chunk(Duration::ZERO).unwrap() {
        total.extend_from_slice(&chunk.samples);
    }
    total.extend_from_slice(&session.stop().unwrap().samples);
    assert_eq!(total.len(), 800);
}

#[test]
fn silent_system_audio_is_not_ended_by_microphone_no_signal_timeout() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let tuning = CaptureTuning {
        no_signal_timeout_ms: 40,
        ..capture()
    };
    let mut session = SystemAudioSession::start(
        Arc::new(fake.clone()),
        tuning,
        &resampling(),
        &AudioCaptureConfig::new(16_000, 10),
    )
    .unwrap();

    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(100) {
        fake.deliver(&vec![0.0_f32; 160]);
        let _ = session.read_chunk(Duration::from_millis(10)).unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(session.is_active(), "{:?}", session.interruption());
    assert!(!session.no_signal());
    session.cancel().unwrap();
}
