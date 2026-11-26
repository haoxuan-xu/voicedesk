use std::env;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use asr_local::ModelBackend;
use dictation_api::AsrEngine;
use dictation_types::{AsrOptions, CancelToken, ErrorKind, Language, Languages};

use super::support::{
    LOCALE_ENV, UNINSTALLED_LOCALE_ENV, WAV_ENV, assert_matches_expectation, build_engine,
    load_recording_pair, read_wav_mono, require_helper_program, system_model, tuning,
    worker_backend,
};

#[test]
#[ignore = "requires compiled macOS system-speech helper and SYSTEM_SPEECH_TEST_{WAV,LOCALE}_{A,B}"]
fn multilingual_batch_uses_only_the_first_listed_language() {
    let program = require_helper_program();
    let (rec_a, rec_b) = load_recording_pair();
    let rate_text = rec_a.sample_rate_hz.to_string();
    let key_a = format!("locale.{}", rec_a.language);
    let key_b = format!("locale.{}", rec_b.language);

    let model = system_model(
        "sys-live-first-only-batch",
        &[rec_a.language.as_str(), rec_b.language.as_str()],
        &[
            ("sampleRateHz", rate_text.as_str()),
            ("languageMixing", "first-only"),
            ("supportsHotwords", "false"),
            (key_a.as_str(), rec_a.locale.as_str()),
            (key_b.as_str(), rec_b.locale.as_str()),
        ],
    );

    let backend = worker_backend(program);
    let loaded = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .expect("multi-language system-speech helper loads");

    let single_a_on_a = loaded
        .recognise(
            &rec_a.samples,
            rec_a.sample_rate_hz,
            &AsrOptions::new(Languages::parse(&rec_a.language).unwrap()),
            &CancelToken::new(),
        )
        .expect("single-language baseline A on A");
    let single_a_on_b = loaded
        .recognise(
            &rec_b.samples,
            rec_b.sample_rate_hz,
            &AsrOptions::new(Languages::parse(&rec_a.language).unwrap()),
            &CancelToken::new(),
        )
        .expect("single-language baseline A on B");
    let single_b_on_b = loaded
        .recognise(
            &rec_b.samples,
            rec_b.sample_rate_hz,
            &AsrOptions::new(Languages::parse(&rec_b.language).unwrap()),
            &CancelToken::new(),
        )
        .expect("single-language baseline B on B");
    assert_matches_expectation(
        "baseline A",
        &single_a_on_a,
        rec_a.expected_substring.as_deref(),
    );
    assert_matches_expectation(
        "baseline B",
        &single_b_on_b,
        rec_b.expected_substring.as_deref(),
    );

    let a_first = AsrOptions::new(
        Languages::parse(&format!("{}+{}", rec_a.language, rec_b.language)).unwrap(),
    );
    let a_first_on_a = loaded
        .recognise(
            &rec_a.samples,
            rec_a.sample_rate_hz,
            &a_first,
            &CancelToken::new(),
        )
        .expect("A+B on A");
    let a_first_on_b = loaded
        .recognise(
            &rec_b.samples,
            rec_b.sample_rate_hz,
            &a_first,
            &CancelToken::new(),
        )
        .expect("A+B on B");

    let b_first = AsrOptions::new(
        Languages::parse(&format!("{}+{}", rec_b.language, rec_a.language)).unwrap(),
    );
    let b_first_on_b = loaded
        .recognise(
            &rec_b.samples,
            rec_b.sample_rate_hz,
            &b_first,
            &CancelToken::new(),
        )
        .expect("B+A on B");

    eprintln!(
        "first-only batch: {a}+{b} on A={a_first_on_a:?} | {a}+{b} on B={a_first_on_b:?} | {b}+{a} on B={b_first_on_b:?}",
        a = rec_a.language,
        b = rec_b.language
    );
    assert_eq!(
        a_first_on_a, single_a_on_a,
        "A+B on A must match single-language A"
    );
    assert_eq!(
        a_first_on_b, single_a_on_b,
        "A+B on B must run the A recogniser rather than auto-switching to B"
    );
    assert_eq!(
        b_first_on_b, single_b_on_b,
        "B+A on B must match single-language B"
    );
}

#[test]
#[ignore = "requires compiled macOS system-speech helper and SYSTEM_SPEECH_TEST_{WAV,LOCALE}_{A,B}"]
fn multilingual_streaming_uses_only_the_first_listed_language() {
    let program = require_helper_program();
    let (rec_a, rec_b) = load_recording_pair();
    let rate_text = rec_a.sample_rate_hz.to_string();
    let key_a = format!("locale.{}", rec_a.language);
    let key_b = format!("locale.{}", rec_b.language);

    let model = system_model(
        "sys-live-first-only-stream",
        &[rec_a.language.as_str(), rec_b.language.as_str()],
        &[
            ("sampleRateHz", rate_text.as_str()),
            ("languageMixing", "first-only"),
            ("supportsHotwords", "false"),
            ("supportsStreaming", "true"),
            (key_a.as_str(), rec_a.locale.as_str()),
            (key_b.as_str(), rec_b.locale.as_str()),
        ],
    );

    let engine = build_engine(program, model, 50);

    let stream_recording = |label: &str,
                            lang_spec: &str,
                            samples: &[f32],
                            sample_rate_hz: u32,
                            expect: Option<&str>| {
        let mut opts = AsrOptions::new(Languages::parse(lang_spec).unwrap());
        opts.streaming = true;
        let mut session = engine.start(opts).expect("open streaming session");
        let chunk_size = (sample_rate_hz as usize / 10).max(1);
        let mut partials = Vec::new();
        for chunk in samples.chunks(chunk_size) {
            if let Some(partial) = session.push_audio(chunk).expect("push audio") {
                assert!(partial.is_partial);
                if !partial.raw_text.is_empty() {
                    partials.push(partial.raw_text);
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        let drain_deadline = Instant::now() + Duration::from_millis(300);
        while partials.is_empty() && Instant::now() < drain_deadline {
            if let Some(partial) = session.push_audio(&[]).expect("poll partial")
                && !partial.raw_text.is_empty()
            {
                partials.push(partial.raw_text);
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            !partials.is_empty(),
            "{label}: expected at least one non-empty partial transcript while streaming"
        );
        let final_transcript = session.finish().expect("finish streaming session");
        assert!(!final_transcript.is_partial);
        eprintln!(
            "first-only stream ({lang_spec}) {label}: {} partial(s), final={:?}",
            partials.len(),
            final_transcript.raw_text
        );
        assert_matches_expectation(label, &final_transcript.raw_text, expect);
        final_transcript.raw_text
    };

    let a_first = format!("{}+{}", rec_a.language, rec_b.language);
    let b_first = format!("{}+{}", rec_b.language, rec_a.language);
    let text_a = stream_recording(
        "A+B on A",
        &a_first,
        &rec_a.samples,
        rec_a.sample_rate_hz,
        rec_a.expected_substring.as_deref(),
    );
    let text_b = stream_recording(
        "B+A on B",
        &b_first,
        &rec_b.samples,
        rec_b.sample_rate_hz,
        rec_b.expected_substring.as_deref(),
    );
    assert_ne!(text_a, text_b);
}

#[test]
#[ignore = "requires compiled macOS system-speech helper, SYSTEM_SPEECH_TEST_WAV, SYSTEM_SPEECH_TEST_LOCALE, and SYSTEM_SPEECH_TEST_UNINSTALLED_LOCALE"]
fn asset_presence_is_checked_for_the_first_listed_language_only() {
    let program = require_helper_program();
    let wav_path = env::var(WAV_ENV).unwrap_or_else(|_| panic!("set {WAV_ENV} to a test WAV file"));
    let installed_locale =
        env::var(LOCALE_ENV).unwrap_or_else(|_| panic!("set {LOCALE_ENV} to an installed locale"));
    let uninstalled_locale = env::var(UNINSTALLED_LOCALE_ENV).unwrap_or_else(|_| {
        panic!("set {UNINSTALLED_LOCALE_ENV} to an uninstalled supported locale")
    });
    let installed_lang = Language::parse(&installed_locale).unwrap().code();
    let uninstalled_lang = Language::parse(&uninstalled_locale).unwrap().code();

    let (samples, sample_rate_hz) = read_wav_mono(Path::new(&wav_path));
    let rate_text = sample_rate_hz.to_string();
    let installed_key = format!("locale.{installed_lang}");
    let uninstalled_key = format!("locale.{uninstalled_lang}");

    let model = system_model(
        "sys-first-only-assets",
        &[installed_lang.as_str(), uninstalled_lang.as_str()],
        &[
            ("sampleRateHz", rate_text.as_str()),
            ("languageMixing", "first-only"),
            ("supportsHotwords", "false"),
            ("supportsStreaming", "true"),
            (installed_key.as_str(), installed_locale.as_str()),
            (uninstalled_key.as_str(), uninstalled_locale.as_str()),
        ],
    );

    let backend = worker_backend(program);
    let loaded = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .expect("multi-locale model loads");

    let installed_first = format!("{installed_lang}+{uninstalled_lang}");
    let ok_opts = AsrOptions::new(Languages::parse(&installed_first).unwrap());
    let text = loaded
        .recognise(&samples, sample_rate_hz, &ok_opts, &CancelToken::new())
        .expect("installed first language must succeed");
    assert!(
        !text.trim().is_empty(),
        "expected non-empty text for installed first language"
    );

    let mut ok_stream_opts = ok_opts;
    ok_stream_opts.streaming = true;
    let mut stream = loaded
        .start_session(sample_rate_hz, &ok_stream_opts, 50, &CancelToken::new())
        .expect("installed first language streaming must start");
    stream.push_audio(&samples).expect("push audio");
    let segments = stream.finish().expect("finish installed first stream");
    assert!(!segments.is_empty());

    let missing_first = format!("{uninstalled_lang}+{installed_lang}");
    let missing_opts = AsrOptions::new(Languages::parse(&missing_first).unwrap());
    let err = loaded
        .recognise(
            &samples[..samples.len().min(1_600)],
            sample_rate_hz,
            &missing_opts,
            &CancelToken::new(),
        )
        .expect_err("uninstalled first language must fail even when second is installed");
    assert_eq!(err.kind, ErrorKind::SystemSpeechAssetMissing, "{err}");

    let mut missing_stream = missing_opts;
    missing_stream.streaming = true;
    let err = loaded
        .start_session(sample_rate_hz, &missing_stream, 50, &CancelToken::new())
        .err()
        .expect("uninstalled first language streaming must fail even when second is installed");
    assert_eq!(err.kind, ErrorKind::SystemSpeechAssetMissing, "{err}");
}
