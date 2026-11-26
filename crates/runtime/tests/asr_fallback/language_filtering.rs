use std::sync::Arc;
use std::time::Duration;

use dictation_api::{AsrEngine, AudioCaptureSession, AudioSource, Clock, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    ErrorKind, InputLevel, InsertMethod, InsertOutcome, Language, LanguageMixing, Languages,
    OutputTiming,
};
use pipeline::{DictationPipeline, DictationRequest, PipelineDeps, SpeechSplitter};
use runtime::{FallbackAsrEngine, STAGE_ASR, STAGE_ASR_FALLBACK, STAGE_ASR_SKIPPED};

use super::support::{FakeClock, ScriptedEngine, SessionPlan, config, succeed};

fn caps_for(languages: &[&str], mixing: LanguageMixing, local: bool) -> AsrCaps {
    let mut caps = AsrCaps::new(
        languages
            .iter()
            .map(|code| Language::parse(code).unwrap())
            .collect(),
        16_000,
        local,
    );
    caps.language_mixing = mixing;
    caps.supports_streaming = true;
    caps
}

#[test]
fn fallback_engines_filter_languages_independently_in_user_order_and_skip_incompatible_backups() {
    let primary = ScriptedEngine::with_caps(
        "primary",
        caps_for(
            &["pt", "ko"],
            LanguageMixing::Mixed {
                max_languages: None,
            },
            false,
        ),
        SessionPlan::FailFinish(AppError::network("primary unreachable")),
    );
    let incompatible_backup = ScriptedEngine::with_caps(
        "de-only",
        caps_for(&["de"], LanguageMixing::OnePerUtterance, true),
        succeed("never called"),
    );
    let one_lang_backup = ScriptedEngine::with_caps(
        "one-lang-fr-ja",
        caps_for(&["fr", "ja"], LanguageMixing::OnePerUtterance, true),
        succeed("never called for two languages"),
    );
    let matching_backup = ScriptedEngine::with_caps(
        "mixed-ja-fr",
        caps_for(
            &["ja", "fr"],
            LanguageMixing::Mixed {
                max_languages: None,
            },
            true,
        ),
        succeed("from matching backup"),
    );
    let clock = Arc::new(FakeClock::new(1_000));
    let engine = FallbackAsrEngine::new(
        vec![
            primary.as_dyn(),
            incompatible_backup.as_dyn(),
            one_lang_backup.as_dyn(),
            matching_backup.as_dyn(),
        ],
        clock as Arc<dyn Clock>,
        config(1, 60_000),
    )
    .unwrap();

    let request = AsrOptions::new(Languages::parse("fr+ko-KR+ja+pt-BR").unwrap());
    let transcript = engine.transcribe(&[0.1, 0.2], request).unwrap();
    assert_eq!(transcript.raw_text, "from matching backup");
    assert_eq!(primary.received_languages(), ["ko-KR+pt-BR"]);
    assert_eq!(incompatible_backup.transcribe_calls(), 0);
    assert_eq!(one_lang_backup.transcribe_calls(), 0);
    assert_eq!(matching_backup.received_languages(), ["fr+ja"]);

    let summary: Vec<(&str, &str, bool)> = transcript
        .request_routes
        .iter()
        .map(|route| {
            (
                route.stage.as_str(),
                route.provider_id.as_str(),
                route.reason.is_some(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (STAGE_ASR_FALLBACK, "primary", false),
            (STAGE_ASR_SKIPPED, "de-only", true),
            (STAGE_ASR_SKIPPED, "one-lang-fr-ja", true),
            (STAGE_ASR, "mixed-ja-fr", false),
        ]
    );
    assert!(
        transcript.request_routes[1]
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("does not support")),
        "{:?}",
        transcript.request_routes[1]
    );
    assert!(
        transcript.request_routes[2]
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("LanguageMixingUnsupported")),
        "{:?}",
        transcript.request_routes[2]
    );

    let de_transcript = engine
        .transcribe(&[0.1], AsrOptions::new(Languages::parse("de").unwrap()))
        .unwrap();
    assert_eq!(de_transcript.raw_text, "never called");
    assert_eq!(incompatible_backup.transcribe_calls(), 1);
}

#[test]
fn streaming_fallback_filters_user_languages_per_engine_on_replay() {
    let primary = ScriptedEngine::with_caps(
        "primary-stream",
        caps_for(&["pt"], LanguageMixing::OnePerUtterance, false),
        SessionPlan::FailPush {
            fail_on_call: 1,
            err: AppError::network("socket dropped"),
        },
    );
    let backup = ScriptedEngine::with_caps(
        "backup-stream",
        caps_for(
            &["ja", "ko"],
            LanguageMixing::Mixed {
                max_languages: None,
            },
            true,
        ),
        succeed("stream fallback ok"),
    );
    let clock = Arc::new(FakeClock::new(1_000));
    let engine = FallbackAsrEngine::new(
        vec![primary.as_dyn(), backup.as_dyn()],
        clock as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .unwrap();

    let mut request = AsrOptions::new(Languages::parse("ko+pt+ja").unwrap());
    request.streaming = true;
    let mut session = engine.start(request).unwrap();
    session.push_audio(&[0.1, 0.2]).unwrap();
    let transcript = session.finish().unwrap();

    assert_eq!(transcript.raw_text, "stream fallback ok");
    assert_eq!(primary.received_languages(), ["pt"]);
    assert_eq!(backup.received_languages(), ["ko+ja"]);
}

#[test]
fn fallback_preserves_primary_error_when_no_backup_supports_any_user_language() {
    let primary = ScriptedEngine::with_caps(
        "primary",
        caps_for(&["pt"], LanguageMixing::OnePerUtterance, false),
        SessionPlan::FailFinish(AppError::network("primary offline")),
    );
    let backup = ScriptedEngine::with_caps(
        "backup-ja-only",
        caps_for(&["ja"], LanguageMixing::OnePerUtterance, true),
        succeed("unused"),
    );
    let clock = Arc::new(FakeClock::new(1_000));
    let engine = FallbackAsrEngine::new(
        vec![primary.as_dyn(), backup.as_dyn()],
        clock as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .unwrap();

    let err = engine
        .transcribe(&[0.1], AsrOptions::new(Languages::parse("sv+pt").unwrap()))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network, "{err}");
    assert_eq!(primary.received_languages(), ["pt"]);
    assert_eq!(backup.transcribe_calls(), 0);
}

struct OneShotSession(Option<Vec<f32>>);

impl AudioCaptureSession for OneShotSession {
    fn read_chunk(&mut self, _wait: Duration) -> AppResult<Option<AudioChunk>> {
        Ok(self.0.take().map(|s| AudioChunk::new(s, 16_000, 1)))
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        Ok(AudioChunk::new(
            self.0.take().unwrap_or_default(),
            16_000,
            1,
        ))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }

    fn is_active(&self) -> bool {
        true
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

struct OneShotAudio;

impl AudioSource for OneShotAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(OneShotSession(Some(vec![0.25_f32; 160]))))
    }
}

struct WholeChunkSplitter;

impl SpeechSplitter for WholeChunkSplitter {
    fn split(&self, audio: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        Ok(if audio.samples.is_empty() {
            Vec::new()
        } else {
            vec![audio.clone()]
        })
    }

    fn finished_until(&self, _audio: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(None)
    }
}

struct NoopInjector;

impl TextInjector for NoopInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

#[test]
fn dictation_outcome_propagates_skipped_fallback_routes_for_history() {
    let mut primary_caps = caps_for(&["pt"], LanguageMixing::OnePerUtterance, false);
    primary_caps.supports_streaming = false;
    let primary = ScriptedEngine::with_caps(
        "cloud-primary",
        primary_caps,
        SessionPlan::FailFinish(AppError::network("primary offline")),
    );
    let mut skipped_caps = caps_for(&["de"], LanguageMixing::OnePerUtterance, true);
    skipped_caps.supports_streaming = false;
    let skipped = ScriptedEngine::with_caps("local-de", skipped_caps, succeed("unused"));
    let mut backup_caps = caps_for(&["pt"], LanguageMixing::OnePerUtterance, true);
    backup_caps.supports_streaming = false;
    let backup = ScriptedEngine::with_caps("local-pt", backup_caps, succeed("fallback words"));
    let clock = Arc::new(FakeClock::new(1_000));
    let composite = Arc::new(
        FallbackAsrEngine::new(
            vec![primary.as_dyn(), skipped.as_dyn(), backup.as_dyn()],
            clock as Arc<dyn Clock>,
            config(3, 60_000),
        )
        .unwrap(),
    );

    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(OneShotAudio),
        splitter: Arc::new(WholeChunkSplitter),
        engine: composite,
        injector: Arc::new(NoopInjector),
        llm: None,
    });
    let pipeline_config = pipeline::PipelineConfig::bundled().unwrap();
    let request = DictationRequest {
        capture: AudioCaptureConfig::new(16_000, 10),
        recognition: AsrOptions::new(Languages::parse("pt").unwrap()),
        insert_method: InsertMethod::CopyOnly,
        output: OutputTiming::AtTheEnd,
        pause_check_ms: 100,
        partial: pipeline_config.partial,
        continuation: pipeline_config.continuation,
        fillers: None,
        chinese_script: None,
        terms: Vec::new(),
        correction: None,
        mode: None,
        keep_audio: false,
    };
    pipeline.start(request).unwrap();
    let outcome = pipeline.finish().unwrap();

    let routes: Vec<(&str, &str, bool)> = outcome
        .transcript
        .request_routes
        .iter()
        .map(|route| {
            (
                route.stage.as_str(),
                route.provider_id.as_str(),
                route.reason.is_some(),
            )
        })
        .collect();
    assert_eq!(
        routes,
        vec![
            (STAGE_ASR_FALLBACK, "cloud-primary", false),
            (STAGE_ASR_SKIPPED, "local-de", true),
            (STAGE_ASR, "local-pt", false),
        ]
    );
}
