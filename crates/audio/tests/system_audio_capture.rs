#[path = "support/capture.rs"]
mod capture;
#[path = "support/fake_devices.rs"]
mod fake_devices;
#[path = "support/fake_system_audio.rs"]
mod fake_system_audio;
mod support;

use std::thread;
use std::time::{Duration, Instant};

use audio::system_audio_tap::{SYSTEM_AUDIO_DEVICE_ID, SYSTEM_AUDIO_DEVICE_NAME};
use capture::{amplitude_at, assert_full_chunk, device_audio, expected_len, middle, rms, tone};
use dictation_api::{AudioCaptureSession, AudioSource};
use dictation_types::{AudioCaptureConfig, DeviceId, ErrorKind};
use fake_devices::{FakeDevices, SPEAKER};
use fake_system_audio::{FakeSystemAudio, PATIENCE_MS, read};

#[test]
fn invalid_tuning_is_rejected_when_building_the_source() {
    let mut bad_resample = fake_system_audio::resampling();
    bad_resample.block_frames = 0;
    let err = audio::SystemAudioSource::new(bad_resample, fake_system_audio::capture())
        .expect_err("invalid resampling must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let mut bad_capture = fake_system_audio::capture();
    bad_capture.max_recording_ms = 0;
    let err = audio::SystemAudioSource::new(fake_system_audio::resampling(), bad_capture)
        .expect_err("invalid capture must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn list_devices_returns_a_single_default_system_audio_device() {
    let fake = FakeSystemAudio::with_format(48_000, 2);
    let source = fake.source();

    let devices = source.list_devices().expect("list_devices works");
    assert_eq!(devices.len(), 1);
    let device = &devices[0];
    assert_eq!(device.id, DeviceId::new(SYSTEM_AUDIO_DEVICE_ID));
    assert_eq!(device.name, SYSTEM_AUDIO_DEVICE_NAME);
    assert!(device.is_default);
    assert!(!device.is_bluetooth);
    assert!(!device.is_built_in);
    assert_eq!(device.sample_rate_hz, 48_000);
    assert_eq!(device.channels, 2);

    assert_eq!(
        source.default_device().expect("default_device works"),
        Some(device.clone())
    );
    assert_eq!(
        fake.open_calls(),
        0,
        "listing devices must not open a tap stream"
    );
}

#[test]
fn unsupported_os_reports_unsupported_for_both_listing_and_capture() {
    let fake = FakeSystemAudio::unsupported();
    let source = fake.source();

    let list_err = source.list_devices().expect_err("must report unsupported");
    assert_eq!(list_err.kind, ErrorKind::Unsupported);

    let capture_err = match source.start_capture(AudioCaptureConfig::new(16_000, 20)) {
        Ok(_) => panic!("must report unsupported"),
        Err(err) => err,
    };
    assert_eq!(capture_err.kind, ErrorKind::Unsupported);
}

#[test]
fn device_selection_respects_system_audio_id_and_fallback_flag() {
    let fake = FakeSystemAudio::with_format(48_000, 2);
    let source = fake.source();

    let mut explicit = AudioCaptureConfig::new(16_000, 20);
    explicit.device_id = Some(DeviceId::new(SYSTEM_AUDIO_DEVICE_ID));
    let mut session = source.start_capture(explicit).expect("explicit id works");
    session.cancel().unwrap();
    assert_eq!(fake.opened_count(), 1);

    let mut unknown = AudioCaptureConfig::new(16_000, 20);
    unknown.device_id = Some(DeviceId::new("non-existent-device"));
    unknown.fall_back_to_default = false;
    let err = match source.start_capture(unknown) {
        Ok(_) => panic!("unknown device must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::NotFound);
    assert_eq!(fake.open_calls(), 1);

    let mut fallback = AudioCaptureConfig::new(16_000, 20);
    fallback.device_id = Some(DeviceId::new("non-existent-device"));
    fallback.fall_back_to_default = true;
    let mut session = source.start_capture(fallback).expect("fallback works");
    session.cancel().unwrap();
    assert_eq!(fake.opened_count(), 2);
}

#[test]
fn invalid_capture_request_is_rejected_without_opening_the_tap() {
    let fake = FakeSystemAudio::with_format(48_000, 2);
    let source = fake.source();

    for bad in [
        AudioCaptureConfig::new(0, 20),
        AudioCaptureConfig::new(16_000, 0),
        AudioCaptureConfig::new(500_000, 20),
    ] {
        let err = match source.start_capture(bad) {
            Ok(_) => panic!("invalid request must be rejected"),
            Err(err) => err,
        };
        assert_eq!(err.kind, ErrorKind::Validation);
    }
    assert_eq!(fake.open_calls(), 0);
}

#[test]
fn converts_device_formats_to_requested_mono_rate_preserving_duration_pitch_and_loudness() {
    let cases = [
        (48_000, 2, 16_000, 20),
        (44_100, 2, 16_000, 20),
        (96_000, 2, 24_000, 10),
        (48_000, 1, 16_000, 20),
        (16_000, 1, 16_000, 10),
        (48_000, 2, 48_000, 10),
    ];

    for (device_hz, channels, target_hz, chunk_ms) in cases {
        let label = format!("{device_hz} Hz x{channels} -> {target_hz} Hz ({chunk_ms} ms)");
        let fake = FakeSystemAudio::with_format(device_hz, channels);
        let source = fake.source();
        let mut session = source
            .start_capture(AudioCaptureConfig::new(target_hz, chunk_ms))
            .unwrap_or_else(|err| panic!("{label}: {err}"));

        let frames = device_hz as usize / 2;
        let mono = tone(device_hz, frames, 440.0, 0.5);
        let interleaved = device_audio(&mono, device_hz, channels);

        let expected_chunk_frames = (target_hz as usize * chunk_ms as usize) / 1_000;
        let mut recorded = Vec::new();
        for block in interleaved.chunks(480 * usize::from(channels)) {
            fake.deliver(block);
            while let Some(chunk) = session.read_chunk(Duration::ZERO).unwrap() {
                assert_full_chunk(&chunk, target_hz, expected_chunk_frames, &label);
                recorded.extend_from_slice(&chunk.samples);
            }
        }
        let rest = session.stop().unwrap();
        assert_eq!((rest.sample_rate_hz, rest.channels), (target_hz, 1));
        recorded.extend_from_slice(&rest.samples);

        let expected = expected_len(frames, device_hz, target_hz);
        assert!(
            (recorded.len() as f64 - expected).abs() <= 4.0,
            "{label}: got {} samples, expected {expected:.1}",
            recorded.len()
        );
        let mid = middle(&recorded);
        let wanted = amplitude_at(mid, target_hz, 440.0);
        let side = amplitude_at(mid, target_hz, 700.0);
        let loudness = rms(mid);
        assert!(
            (wanted - 0.5).abs() <= 0.03,
            "{label}: 440 Hz amplitude {wanted:.4}"
        );
        assert!(
            side <= 0.02,
            "{label}: stereo side channel leaked ({side:.4})"
        );
        let expected_rms = 0.5 / 2.0_f64.sqrt();
        assert!(
            (loudness - expected_rms).abs() <= 0.03,
            "{label}: RMS {loudness:.4}, expected {expected_rms:.4}"
        );
    }
}

#[test]
fn session_lifecycle_handles_stop_cancel_level_and_empty_capture() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let source = fake.source();
    let mut session = source
        .start_capture(AudioCaptureConfig::new(16_000, 10))
        .unwrap();
    let level = session.level();

    assert!(session.is_active());
    assert_eq!(session.interruption(), None);
    assert_eq!(session.dropouts(), 0);
    assert_eq!(level.get(), 0.0);

    let input = vec![0.5_f32; 240];
    fake.deliver(&input);
    assert!(level.get() > 0.4);

    let first = read(session.as_mut()).expect("first chunk ready");
    assert_eq!(first.len(), 160);
    assert!(first.iter().all(|&s| (s - 0.5).abs() < 1e-6));

    let rest = session.stop().expect("stop returns remainder");
    assert_eq!(rest.samples.len(), 80);
    assert!(!session.is_active());
    assert_eq!(level.get(), 0.0);
    assert!(fake.last_paused());
    assert_eq!(fake.dropped_count(), 1);

    assert!(session.stop().is_err());
    assert!(session.read_chunk(Duration::ZERO).is_err());
    assert!(session.cancel().is_ok());

    let mut session = source
        .start_capture(AudioCaptureConfig::new(16_000, 10))
        .unwrap();
    let level = session.level();
    fake.deliver(&vec![0.4_f32; 320]);
    assert!(level.get() > 0.3);
    session.cancel().unwrap();
    session.cancel().unwrap();
    assert!(!session.is_active());
    assert_eq!(level.get(), 0.0);
    assert_eq!(fake.dropped_count(), 2);
    assert!(session.stop().is_err());
    assert!(session.read_chunk(Duration::ZERO).is_err());

    let mut empty = source
        .start_capture(AudioCaptureConfig::new(24_000, 20))
        .unwrap();
    let rest = empty.stop().unwrap();
    assert!(rest.samples.is_empty());
    assert_eq!((rest.sample_rate_hz, rest.channels), (24_000, 1));
    assert_eq!(fake.dropped_count(), 3);
}

#[test]
fn read_chunk_wakes_as_soon_as_audio_arrives_from_another_thread() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));
    let producer = fake.clone();

    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(25));
        producer.deliver(&vec![0.25_f32; 160]);
    });

    let started = Instant::now();
    let chunk = session
        .read_chunk(Duration::from_secs(2))
        .unwrap()
        .expect("chunk arrives before long timeout");
    let elapsed = started.elapsed();
    handle.join().unwrap();

    assert_eq!(chunk.samples.len(), 160);
    assert!(
        elapsed < Duration::from_millis(500),
        "read_chunk waited {elapsed:?} instead of waking on arrival"
    );
    session.cancel().unwrap();
}

#[test]
fn silence_longer_than_stream_timeout_does_not_end_system_audio_session() {
    let fake = FakeSystemAudio::with_format(16_000, 1);
    let mut session = fake.start_session(&AudioCaptureConfig::new(16_000, 10));

    let quiet = session
        .read_chunk(Duration::from_millis(PATIENCE_MS + 60))
        .unwrap();
    assert!(quiet.is_none());
    assert!(
        session.is_active(),
        "quiet system audio must stay active instead of timing out"
    );
    assert_eq!(session.interruption(), None);

    fake.deliver(&vec![0.3_f32; 160]);
    let chunk = read(&mut session).expect("audio after silence arrives");
    assert_eq!(chunk.len(), 160);
    session.cancel().unwrap();
}

#[test]
fn microphone_and_system_audio_capture_independently_without_mixing() {
    let mics = FakeDevices::with(&[SPEAKER], Some(SPEAKER));
    let mic_cfg = fake_devices::config(None, true);
    let mut mic_session = fake_devices::start(&mics, &mic_cfg);

    let system = FakeSystemAudio::with_format(48_000, 2);
    let mut sys_session = system.start_session(&AudioCaptureConfig::new(16_000, 10));

    let mic_level = mic_session.level();
    let sys_level = sys_session.level();

    let mic_tone = tone(16_000, 8_000, 300.0, 0.5);
    let sys_mono = tone(48_000, 24_000, 900.0, 0.4);
    let sys_stereo = device_audio(&sys_mono, 48_000, 2);

    mics.deliver(&mic_tone);
    assert!(mic_level.get() > 0.25);
    assert_eq!(
        sys_level.get(),
        0.0,
        "microphone input must not affect system audio level"
    );

    system.deliver(&sys_stereo);
    assert!(sys_level.get() > 0.2);

    let mut mic_recorded = Vec::new();
    while let Some(chunk) = mic_session.read_chunk(Duration::ZERO).unwrap() {
        mic_recorded.extend_from_slice(&chunk.samples);
    }
    mic_recorded.extend_from_slice(&mic_session.stop().unwrap().samples);

    assert!(!mic_session.is_active());
    assert!(sys_session.is_active());

    let mut sys_recorded = Vec::new();
    while let Some(chunk) = sys_session.read_chunk(Duration::ZERO).unwrap() {
        sys_recorded.extend_from_slice(&chunk.samples);
    }
    sys_recorded.extend_from_slice(&sys_session.stop().unwrap().samples);

    let mic_mid = middle(&mic_recorded);
    let sys_mid = middle(&sys_recorded);
    assert!(amplitude_at(mic_mid, 16_000, 300.0) > 0.45);
    assert!(amplitude_at(mic_mid, 16_000, 900.0) < 0.02);
    assert!(amplitude_at(sys_mid, 16_000, 900.0) > 0.35);
    assert!(amplitude_at(sys_mid, 16_000, 300.0) < 0.02);
}
