use std::env;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use asr_local::ModelBackend;
use dictation_api::{AsrEngine, AsrSession};
use dictation_types::{AsrOptions, CancelToken, ErrorKind, Language, Languages};

use super::support::{
    LANGUAGE_ENV, LOCALE_ENV, UNINSTALLED_LOCALE_ENV, WAV_ENV, build_engine, read_wav_mono,
    require_helper_program, system_model, tuning, worker_backend,
};

#[test]
#[ignore = "requires compiled macOS system-speech helper and SYSTEM_SPEECH_TEST_UNINSTALLED_LOCALE"]
fn load_rejects_uninstalled_locale_without_downloading() {
    let program = require_helper_program();
    let locale = env::var(UNINSTALLED_LOCALE_ENV).unwrap_or_else(|_| {
        panic!("set {UNINSTALLED_LOCALE_ENV} to an uninstalled supported locale")
    });
    let language = Language::parse(&locale)
        .expect("uninstalled locale must be parseable as a language tag")
        .code();
    let setting_key = format!("locale.{language}");

    let backend = worker_backend(program);
    let model = system_model(
        "sys-uninstalled-locale",
        &[language.as_str()],
        &[
            ("sampleRateHz", "16000"),
            ("languageMixing", "one"),
            (setting_key.as_str(), locale.as_str()),
        ],
    );
    let err = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .err()
        .expect("uninstalled locale must fail without downloading");
    assert_eq!(err.kind, ErrorKind::SystemSpeechAssetMissing, "{err}");
}

#[test]
#[ignore = "requires compiled macOS system-speech helper, SYSTEM_SPEECH_TEST_WAV, and SYSTEM_SPEECH_TEST_LOCALE"]
fn load_and_recognise_wav_recording_returns_text() {
    let program = require_helper_program();
    let wav_path = env::var(WAV_ENV)
        .unwrap_or_else(|_| panic!("set {WAV_ENV} to a test WAV file to run live recognition"));
    let locale = env::var(LOCALE_ENV)
        .unwrap_or_else(|_| panic!("set {LOCALE_ENV} to an installed locale for live recognition"));
    let language = match env::var(LANGUAGE_ENV) {
        Ok(raw) => Language::parse(&raw)
            .expect("valid language tag in SYSTEM_SPEECH_TEST_LANGUAGE")
            .code(),
        Err(_) => Language::parse(&locale)
            .expect("valid language tag in SYSTEM_SPEECH_TEST_LOCALE")
            .code(),
    };

    let (samples, sample_rate_hz) = read_wav_mono(Path::new(&wav_path));
    assert!(!samples.is_empty(), "test WAV recording must not be empty");

    let rate_text = sample_rate_hz.to_string();
    let locale_key = format!("locale.{language}");
    let model = system_model(
        "sys-live-test",
        &[language.as_str()],
        &[
            ("sampleRateHz", rate_text.as_str()),
            ("languageMixing", "one"),
            ("supportsHotwords", "false"),
            (locale_key.as_str(), locale.as_str()),
        ],
    );

    let backend = worker_backend(program);
    let loaded = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .expect("system-speech helper loads installed locale");

    let opts = AsrOptions::new(Languages::parse(&language).unwrap());
    let first = loaded
        .recognise(&samples, sample_rate_hz, &opts, &CancelToken::new())
        .expect("first recognition succeeds");
    assert!(
        !first.trim().is_empty(),
        "expected non-empty recognised text for '{wav_path}'"
    );
    eprintln!("recognised ({locale}): {first}");

    let empty = loaded
        .recognise(&[], sample_rate_hz, &opts, &CancelToken::new())
        .expect("empty audio returns empty text");
    assert!(empty.is_empty(), "expected empty text for empty audio");

    let second = loaded
        .recognise(&samples, sample_rate_hz, &opts, &CancelToken::new())
        .expect("second recognition reuses resident model");
    assert_eq!(second, first, "repeated recognition on same audio diverged");

    let other_language = if Language::parse(&language).unwrap().canonical_primary() == "is" {
        "sw"
    } else {
        "is"
    };
    let unmapped = AsrOptions::new(Languages::parse(other_language).unwrap());
    let err = loaded
        .recognise(
            &samples[..samples.len().min(1_600)],
            sample_rate_hz,
            &unmapped,
            &CancelToken::new(),
        )
        .expect_err("unmapped language must fail");
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguage, "{err}");
}

#[test]
#[ignore = "requires compiled macOS system-speech helper, SYSTEM_SPEECH_TEST_WAV, and SYSTEM_SPEECH_TEST_LOCALE"]
fn swift_helper_streaming_wav_recording_emits_partials_and_final_text() {
    let program = require_helper_program();
    let wav_path = env::var(WAV_ENV).unwrap_or_else(|_| {
        panic!("set {WAV_ENV} to a test WAV file to run live streaming recognition")
    });
    let locale = env::var(LOCALE_ENV).unwrap_or_else(|_| {
        panic!("set {LOCALE_ENV} to an installed locale for live streaming recognition")
    });
    let language = match env::var(LANGUAGE_ENV) {
        Ok(raw) => Language::parse(&raw).unwrap().code(),
        Err(_) => Language::parse(&locale).unwrap().code(),
    };

    let (samples, sample_rate_hz) = read_wav_mono(Path::new(&wav_path));
    assert!(!samples.is_empty(), "test WAV recording must not be empty");

    let rate_text = sample_rate_hz.to_string();
    let locale_key = format!("locale.{language}");
    let model = system_model(
        "sys-live-stream",
        &[language.as_str()],
        &[
            ("sampleRateHz", rate_text.as_str()),
            ("languageMixing", "one"),
            ("supportsHotwords", "false"),
            ("supportsStreaming", "true"),
            (locale_key.as_str(), locale.as_str()),
        ],
    );

    let engine = build_engine(program, model, 50);
    let mut opts = AsrOptions::new(Languages::parse(&language).unwrap());
    opts.streaming = true;

    let mut empty_session = engine.start(opts.clone()).expect("open empty session");
    let empty = empty_session.finish().expect("empty streaming finish");
    assert!(empty.raw_text.is_empty());
    assert!(empty.segments.is_empty());

    let mut session = engine.start(opts.clone()).expect("open streaming session");
    let chunk_size = (sample_rate_hz as usize / 10).max(1);
    let mut partials = Vec::new();
    for chunk in samples.chunks(chunk_size) {
        if let Some(partial) = session.push_audio(chunk).expect("push audio") {
            assert!(partial.is_partial);
            if !partial.raw_text.is_empty() {
                partials.push(partial);
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    let drain_deadline = Instant::now() + Duration::from_millis(300);
    while partials.is_empty() && Instant::now() < drain_deadline {
        if let Some(partial) = session.push_audio(&[]).expect("poll partial")
            && !partial.raw_text.is_empty()
        {
            partials.push(partial);
        }
        thread::sleep(Duration::from_millis(20));
    }

    assert!(
        !partials.is_empty(),
        "expected at least one non-empty partial transcript while streaming '{wav_path}'"
    );
    let final_transcript = session.finish().expect("finish streaming session");
    assert!(!final_transcript.is_partial);
    assert!(
        !final_transcript.raw_text.trim().is_empty(),
        "expected non-empty final transcript for '{wav_path}'"
    );
    eprintln!(
        "streaming ({locale}): {} partial(s), first={:?}, last_partial={:?}, final={:?}",
        partials.len(),
        partials.first().map(|p| p.raw_text.as_str()),
        partials.last().map(|p| p.raw_text.as_str()),
        final_transcript.raw_text
    );

    let mut cancelled = engine.start(opts.clone()).expect("open second session");
    let _ = cancelled
        .push_audio(&samples[..samples.len().min(chunk_size * 5)])
        .expect("push before cancel");
    cancelled.cancel().expect("cancel streaming session");

    let mut third: Box<dyn AsrSession> = engine.start(opts).expect("open third session");
    third.push_audio(&samples).expect("push whole recording");
    let third_final = third.finish().expect("finish third session");
    assert!(!third_final.raw_text.trim().is_empty());
}
