use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::{self, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::SecretStore;
use dictation_types::{
    AppResult, Language, LlmCapability, ModelDescriptor, ModelFile, ModelId, ModelKind,
    PlatformTarget, ProviderId, SecretString,
};
use llm_cloud::model_facts;
use llm_local::SubprocessCommand;
use llm_local::model_facts as local_facts;
use llm_local::wire::{
    AvailabilityReply, ChunkReply, DoneReply, HelloReply, PROTOCOL_VERSION, Reply, Request,
    UnavailableReason, read_raw_line, write_reply,
};

pub const SAMPLE_BYTES: &[u8] = b"ok";
pub const SAMPLE_SHA256: &str = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(label: &str) -> Self {
        let path = env::temp_dir().join(format!(
            "runtime-llm-subprocess-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, SecretString>>);

impl MemorySecrets {
    pub fn set(&self, key: &str, value: &str) {
        self.0
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(value));
    }
}

impl SecretStore for MemorySecrets {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        self.0.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        Ok(self.0.lock().unwrap().remove(key).is_some())
    }
}

pub fn run_helper(args: &[String]) -> ExitCode {
    let mode = args.first().map(String::as_str).unwrap_or("available");
    if mode == "crash" {
        return ExitCode::from(2);
    }

    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut out = stdout.lock();

    while let Ok(Some(raw)) = read_raw_line(&mut reader) {
        let Ok(request) = serde_json::from_slice::<Request>(&raw) else {
            return ExitCode::from(1);
        };
        let reply = match request {
            Request::Hello(_) => Reply::Hello(HelloReply {
                protocol_version: PROTOCOL_VERSION,
            }),
            Request::CheckAvailability(_) => {
                let status = match mode {
                    "available" => AvailabilityReply::available(),
                    "unavailable-os" => AvailabilityReply::unavailable(
                        UnavailableReason::UnsupportedOsVersion,
                        Some("os version too old".to_owned()),
                    ),
                    "unavailable-disabled" => AvailabilityReply::unavailable(
                        UnavailableReason::FeatureDisabled,
                        Some("feature disabled".to_owned()),
                    ),
                    "unavailable-hardware" => AvailabilityReply::unavailable(
                        UnavailableReason::UnsupportedHardware,
                        Some("hardware unsupported".to_owned()),
                    ),
                    "unavailable-not-ready" => AvailabilityReply::unavailable(
                        UnavailableReason::ModelNotReady,
                        Some("assets not ready".to_owned()),
                    ),
                    "unavailable-other" => AvailabilityReply::unavailable(
                        UnavailableReason::Other,
                        Some("other cause".to_owned()),
                    ),
                    "gate" => {
                        let started_path = args.get(1).map(Path::new).expect("gate started path");
                        let release_path = args.get(2).map(Path::new).expect("gate release path");
                        let liveness = TcpListener::bind("127.0.0.1:0").expect("bind probe socket");
                        let port = liveness.local_addr().expect("probe addr").port();
                        let _ = fs::write(started_path, port.to_string());
                        let deadline = Instant::now() + Duration::from_secs(15);
                        let verdict = loop {
                            if let Ok(text) = fs::read_to_string(release_path) {
                                break text.trim().to_owned();
                            }
                            if Instant::now() >= deadline {
                                break "timeout".to_owned();
                            }
                            thread::sleep(Duration::from_millis(10));
                        };
                        let _keep_alive = liveness;
                        match verdict.as_str() {
                            "available" => AvailabilityReply::available(),
                            "disabled" => AvailabilityReply::unavailable(
                                UnavailableReason::FeatureDisabled,
                                Some("disabled by gate".to_owned()),
                            ),
                            other => AvailabilityReply::unavailable(
                                UnavailableReason::Other,
                                Some(format!("gate returned {other}")),
                            ),
                        }
                    }
                    _ => AvailabilityReply::unavailable(UnavailableReason::Other, None),
                };
                Reply::Availability(status)
            }
            Request::Complete(_) => {
                if write_reply(
                    &mut out,
                    &Reply::Chunk(ChunkReply {
                        delta: "corrected".to_owned(),
                    }),
                )
                .is_err()
                {
                    return ExitCode::from(1);
                }
                Reply::Done(DoneReply::default())
            }
        };
        if write_reply(&mut out, &reply).is_err() {
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

pub fn helper_command(mode: &str) -> SubprocessCommand {
    SubprocessCommand::new(env::current_exe().expect("current test binary path"))
        .with_args(["--helper", mode])
}

pub fn gated_helper_command(started: &Path, release: &Path) -> SubprocessCommand {
    SubprocessCommand::new(env::current_exe().expect("current test binary path")).with_args([
        "--helper".to_owned(),
        "gate".to_owned(),
        started.display().to_string(),
        release.display().to_string(),
    ])
}

pub fn llm_descriptor(id: &str, engine: &str, platforms: Vec<PlatformTarget>) -> ModelDescriptor {
    let entry = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(engine),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Correct, LlmCapability::Translate],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: platforms,
        supported_languages: Vec::new(),
    };
    entry.validate().unwrap();
    entry
}

pub fn asr_descriptor(id: &str) -> ModelDescriptor {
    let entry = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("asr-engine"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    entry.validate().unwrap();
    entry
}

pub fn cloud_llm_descriptor(
    id: &str,
    secret_key: &str,
    platforms: Vec<PlatformTarget>,
) -> ModelDescriptor {
    let entry = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("cloud-provider"),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Correct, LlmCapability::Translate],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![
            (
                model_facts::PROTOCOL.to_owned(),
                model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
            ),
            (
                model_facts::ENDPOINT.to_owned(),
                "https://api.example.invalid/v1/chat/completions".to_owned(),
            ),
            (model_facts::SECRET_KEY.to_owned(), secret_key.to_owned()),
            (
                model_facts::REMOTE_MODEL.to_owned(),
                "remote-model".to_owned(),
            ),
        ],
        supported_platforms: platforms,
        supported_languages: Vec::new(),
    };
    entry.validate().unwrap();
    entry
}

pub fn downloadable_local_llm_descriptor(
    id: &str,
    platforms: Vec<PlatformTarget>,
) -> ModelDescriptor {
    let entry = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(local_facts::LLAMA_CPP_ENGINE_ID),
        group: None,
        license: Some("Apache-2.0".to_owned()),
        capabilities: vec![LlmCapability::Translate],
        recommended_for: vec![LlmCapability::Translate],
        files: vec![ModelFile {
            path: "weights.gguf".to_owned(),
            size_bytes: SAMPLE_BYTES.len() as u64,
            sha256: SAMPLE_SHA256.to_owned(),
            download_urls: vec!["https://example.invalid/weights.gguf".to_owned()],
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: vec![(
            local_facts::PATH_MODEL.to_owned(),
            "weights.gguf".to_owned(),
        )],
        engine_settings: vec![
            (local_facts::FAMILY.to_owned(), "hy-mt2".to_owned()),
            (local_facts::CONTEXT_LENGTH.to_owned(), "2048".to_owned()),
            (local_facts::BATCH_SIZE.to_owned(), "512".to_owned()),
            (local_facts::MAX_NEW_TOKENS.to_owned(), "512".to_owned()),
            (local_facts::GPU_LAYERS.to_owned(), "999".to_owned()),
            (local_facts::TEMPERATURE.to_owned(), "0.7".to_owned()),
            (local_facts::TOP_P.to_owned(), "0.6".to_owned()),
            (local_facts::TOP_K.to_owned(), "20".to_owned()),
            (
                local_facts::REPETITION_PENALTY.to_owned(),
                "1.05".to_owned(),
            ),
            (local_facts::PRESENCE_PENALTY.to_owned(), "0.0".to_owned()),
            (local_facts::SEED.to_owned(), "42".to_owned()),
        ],
        supported_platforms: platforms,
        supported_languages: vec![
            Language::parse("en").unwrap(),
            Language::parse("ja").unwrap(),
        ],
    };
    entry.validate().unwrap();
    entry
}
