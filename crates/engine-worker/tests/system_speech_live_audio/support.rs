use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asr_local::{BackendSpec, LocalAsrEngine, RecognitionTuning};
use audio::downmix_to_mono;
use dictation_api::ModelStore;
use dictation_api::fakes::{FakeClock, FakeModelStore};
use dictation_types::{
    AppResult, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId,
};
use engine_worker::{WorkerBackend, WorkerCommand};

pub(crate) const ENGINE_ID: &str = "system-speech";
pub(crate) const HELPER_NAME: &str = "system-speech";
pub(crate) const WORKER_ENV: &str = "SYSTEM_SPEECH_WORKER";
pub(crate) const WAV_ENV: &str = "SYSTEM_SPEECH_TEST_WAV";
pub(crate) const LOCALE_ENV: &str = "SYSTEM_SPEECH_TEST_LOCALE";
pub(crate) const LANGUAGE_ENV: &str = "SYSTEM_SPEECH_TEST_LANGUAGE";
pub(crate) const WAV_A_ENV: &str = "SYSTEM_SPEECH_TEST_WAV_A";
pub(crate) const LOCALE_A_ENV: &str = "SYSTEM_SPEECH_TEST_LOCALE_A";
pub(crate) const LANGUAGE_A_ENV: &str = "SYSTEM_SPEECH_TEST_LANGUAGE_A";
pub(crate) const EXPECT_A_ENV: &str = "SYSTEM_SPEECH_TEST_EXPECT_A";
pub(crate) const WAV_B_ENV: &str = "SYSTEM_SPEECH_TEST_WAV_B";
pub(crate) const LOCALE_B_ENV: &str = "SYSTEM_SPEECH_TEST_LOCALE_B";
pub(crate) const LANGUAGE_B_ENV: &str = "SYSTEM_SPEECH_TEST_LANGUAGE_B";
pub(crate) const EXPECT_B_ENV: &str = "SYSTEM_SPEECH_TEST_EXPECT_B";
pub(crate) const UNINSTALLED_LOCALE_ENV: &str = "SYSTEM_SPEECH_TEST_UNINSTALLED_LOCALE";

const WAV_FORMAT_PCM: u16 = 1;
const WAV_FORMAT_IEEE_FLOAT: u16 = 3;

pub(crate) struct StubSystemSpeechBackend;

impl BackendSpec for StubSystemSpeechBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

pub(crate) fn require_helper_program() -> PathBuf {
    if let Some(explicit) = env::var_os(WORKER_ENV) {
        let path = PathBuf::from(explicit);
        assert!(
            path.is_file(),
            "{WORKER_ENV} does not point to an existing file ({})",
            path.display()
        );
        return path;
    }

    if !cfg!(target_os = "macos") {
        panic!("system-speech helper is only built on macOS; set {WORKER_ENV} to run elsewhere");
    }

    let triple = match env::consts::ARCH {
        "aarch64" => "aarch64-apple-darwin",
        "x86_64" => "x86_64-apple-darwin",
        other => panic!("unsupported macOS architecture '{other}'"),
    };

    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/installer")
        .join(format!("{HELPER_NAME}-{triple}"));
    assert!(
        path.is_file(),
        "helper binary not found at {}; run `node scripts/system-helpers/build.mjs`",
        path.display()
    );
    path
}

pub(crate) fn worker_backend(program: PathBuf) -> WorkerBackend {
    WorkerBackend::new(
        Arc::new(StubSystemSpeechBackend),
        WorkerCommand::new(program),
    )
}

pub(crate) fn tuning() -> RecognitionTuning {
    RecognitionTuning {
        thread_share: 0.5,
        execution_providers: std::collections::BTreeMap::from([(
            ENGINE_ID.to_owned(),
            "system".to_owned(),
        )]),
        load_timeout_ms: 60_000,
        worker_parent_check_ms: 1_000,
        ..RecognitionTuning::bundled().expect("bundled config loads")
    }
}

pub(crate) fn system_model(
    id: &str,
    languages: &[&str],
    settings: &[(&str, &str)],
) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: format!("System speech {id}"),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: settings
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64],
        supported_languages: languages
            .iter()
            .map(|code| Language::parse(code).expect("valid test language tag"))
            .collect(),
    };
    model.validate().expect("valid test model descriptor");
    model
}

pub(crate) fn build_engine(
    program: PathBuf,
    model: ModelDescriptor,
    min_interval_ms: u64,
) -> LocalAsrEngine {
    let store = Arc::new(FakeModelStore::new(vec![model.clone()]));
    store
        .import_local(&model.id, Path::new(""))
        .expect("mark test model installed");
    let backend = Arc::new(WorkerBackend::new(
        Arc::new(StubSystemSpeechBackend),
        WorkerCommand::new(program),
    ));
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    tuning
        .execution_providers
        .insert(ENGINE_ID.to_owned(), "system".to_owned());
    tuning.partial_min_interval_ms = min_interval_ms;
    LocalAsrEngine::new(
        backend,
        store,
        Arc::new(FakeClock::new(1_000_000)),
        model,
        tuning,
    )
    .expect("local engine builds")
}

pub(crate) fn read_wav_mono(path: &Path) -> (Vec<f32>, u32) {
    let bytes = fs::read(path)
        .unwrap_or_else(|err| panic!("failed to read WAV file '{}': {err}", path.display()));
    assert!(
        bytes.get(..4) == Some(b"RIFF".as_slice()) && bytes.get(8..12) == Some(b"WAVE".as_slice()),
        "'{}' is not a RIFF/WAVE file",
        path.display()
    );
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);

    let mut at = 12usize;
    let mut format = None;
    let mut data = None;
    while at + 8 <= bytes.len() {
        let tag = &bytes[at..at + 4];
        let len = u32_at(at + 4) as usize;
        let body = at + 8;
        let end = body.saturating_add(len).min(bytes.len());
        if tag == b"fmt " {
            assert!(len >= 16, "truncated fmt chunk in '{}'", path.display());
            format = Some((
                u16_at(body),
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if tag == b"data" {
            data = Some(&bytes[body..end]);
        }
        at = end + (len & 1);
    }

    let (tag, channels, sample_rate_hz, bits_per_sample) =
        format.expect("WAV file missing fmt chunk");
    let data = data.expect("WAV file missing data chunk");
    assert!(channels > 0 && sample_rate_hz > 0, "invalid WAV header");

    let interleaved: Vec<f32> = match (tag, bits_per_sample) {
        (WAV_FORMAT_PCM, 16) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.0)
            .collect(),
        (WAV_FORMAT_IEEE_FLOAT, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|four| f32::from_le_bytes(*four))
            .collect(),
        _ => panic!(
            "unsupported WAV format tag={tag} bits={bits_per_sample} in '{}'",
            path.display()
        ),
    };

    let mono = if channels == 1 {
        interleaved
    } else {
        downmix_to_mono(&interleaved, channels).expect("valid multi-channel WAV samples")
    };
    (mono, sample_rate_hz)
}

pub(crate) struct RecordingSpec {
    pub(crate) locale: String,
    pub(crate) language: String,
    pub(crate) expected_substring: Option<String>,
    pub(crate) samples: Vec<f32>,
    pub(crate) sample_rate_hz: u32,
}

pub(crate) fn load_recording_pair() -> (RecordingSpec, RecordingSpec) {
    fn load_one(
        wav_env: &str,
        locale_env: &str,
        lang_env: &str,
        expect_env: &str,
    ) -> RecordingSpec {
        let wav_path =
            env::var(wav_env).unwrap_or_else(|_| panic!("set {wav_env} to a test WAV recording"));
        let locale = env::var(locale_env)
            .unwrap_or_else(|_| panic!("set {locale_env} to an installed system locale"));
        let language = match env::var(lang_env) {
            Ok(raw) => Language::parse(&raw)
                .unwrap_or_else(|err| panic!("invalid language tag in {lang_env}: {err}"))
                .code(),
            Err(_) => Language::parse(&locale)
                .unwrap_or_else(|err| panic!("invalid locale tag in {locale_env}: {err}"))
                .code(),
        };
        let expected_substring = env::var(expect_env).ok().filter(|s| !s.trim().is_empty());
        let (samples, sample_rate_hz) = read_wav_mono(Path::new(&wav_path));
        assert!(
            !samples.is_empty(),
            "test WAV '{wav_path}' must not be empty"
        );
        RecordingSpec {
            locale,
            language,
            expected_substring,
            samples,
            sample_rate_hz,
        }
    }

    let first = load_one(WAV_A_ENV, LOCALE_A_ENV, LANGUAGE_A_ENV, EXPECT_A_ENV);
    let second = load_one(WAV_B_ENV, LOCALE_B_ENV, LANGUAGE_B_ENV, EXPECT_B_ENV);
    assert_eq!(
        first.sample_rate_hz, second.sample_rate_hz,
        "paired multilingual test WAVs must share one sample rate"
    );
    (first, second)
}

pub(crate) fn assert_matches_expectation(label: &str, text: &str, expected: Option<&str>) {
    assert!(
        !text.trim().is_empty(),
        "expected non-empty recognised text for {label}"
    );
    if let Some(needle) = expected {
        assert!(
            text.to_lowercase().contains(&needle.to_lowercase()),
            "{label}: expected '{needle}' in '{text}'"
        );
    }
}
