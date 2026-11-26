use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{HotkeySource, ModelStore, SecretStore, TextInjector};
use dictation_types::{
    AppResult, Language, LlmCapability, ModelDescriptor, ModelId, ModelKind, PlatformTarget,
    ProviderId, SecretString,
};
use llm_cloud::{CloudLlmConfig, model_facts};
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;

use super::fakes::{
    ASR_ENGINE_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter, RecordingInjector, StubBackend,
    TempDir,
};
use super::{ASR_MODEL_ID, run_one_dictation, setup, wait_for};
use crate::runtime::{DictationRuntime, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

#[derive(Default)]
struct InMemorySecrets(Mutex<HashMap<String, SecretString>>);

impl InMemorySecrets {
    fn set(&self, key: &str, value: &str) {
        self.0
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(value));
    }

    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

impl SecretStore for InMemorySecrets {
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

#[test]
fn cloud_llm_uses_secret_store_corrects_via_http_and_disconnects_when_secret_removed() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let received_bodies = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
    let stop_srv = Arc::clone(&stop);
    let bodies_srv = Arc::clone(&received_bodies);
    let server = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = BufReader::new(&stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let mut content_len = 0usize;
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let mut body = vec![0u8; content_len];
                    if content_len > 0
                        && reader.read_exact(&mut body).is_ok()
                        && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&body)
                    {
                        bodies_srv.lock().unwrap().push(parsed);
                    }
                    let sse = concat!(
                        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"We meet at 3 pm today.\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(reply.as_bytes());
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let endpoint = format!("http://{addr}/v1/chat/completions");
    let asr = ModelDescriptor {
        id: ModelId::new(ASR_MODEL_ID),
        name: "Test ASR".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    let cloud_llm = ModelDescriptor {
        id: ModelId::new("cloud-llm-test"),
        name: "Cloud LLM Test".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("cloud-provider"),
        group: None,
        license: None,
        capabilities: vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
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
            (model_facts::ENDPOINT.to_owned(), endpoint),
            (
                model_facts::SECRET_KEY.to_owned(),
                "cloud.api_key".to_owned(),
            ),
            (model_facts::REMOTE_MODEL.to_owned(), "chat-v1".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    let catalog = ModelCatalog::new(vec![asr, cloud_llm]).unwrap();
    let dir = TempDir::new("cloud-llm");
    let secrets = Arc::new(InMemorySecrets::default());
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap()
        .with_secrets(Arc::clone(&secrets) as Arc<dyn SecretStore>),
    );
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "We meet at three pm today.".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets: Some(Arc::clone(&secrets) as Arc<dyn SecretStore>),
        catalog,
        workers: BTreeMap::new(),
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition: RecognitionTuning::bundled().unwrap(),
        config: RuntimeConfig::bundled().unwrap(),
        history: None,
        recordings_dir: None,
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            specs: None,
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: None,
            cloud_engine_factory: None,
            clock: None,
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    runtime.configure(setup(Some("cloud-llm-test"), Some("Fix typos only.")));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(!run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We meet at three pm today."]);
    assert!(received_bodies.lock().unwrap().is_empty());

    secrets.set("cloud.api_key", "sk-cloud-llm");
    runtime.configure(setup(Some("cloud-llm-test"), Some("Fix typos only.")));
    assert!(run_one_dictation(&hotkeys, &rx, 5));
    assert_eq!(injector.take(), ["We meet at 3 pm today."]);
    {
        let bodies = received_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["model"], "chat-v1");
        assert_eq!(bodies[0]["messages"][0]["role"], "system");
        assert_eq!(bodies[0]["messages"][0]["content"], "Fix typos only.");
        assert_eq!(bodies[0]["messages"][1]["role"], "user");
        assert_eq!(
            bodies[0]["messages"][1]["content"],
            "We meet at three pm today."
        );
    }

    secrets.delete("cloud.api_key");
    runtime.configure(setup(Some("cloud-llm-test"), Some("Fix typos only.")));
    assert!(!run_one_dictation(&hotkeys, &rx, 9));
    assert_eq!(injector.take(), ["We meet at three pm today."]);
    assert_eq!(received_bodies.lock().unwrap().len(), 1);

    secrets.set("cloud.api_key", "sk-cloud-llm");
    assert!(run_one_dictation(&hotkeys, &rx, 13));
    assert_eq!(injector.take(), ["We meet at 3 pm today."]);
    assert_eq!(received_bodies.lock().unwrap().len(), 2);

    stop.store(true, Ordering::Relaxed);
    let _ = std::net::TcpStream::connect(addr);
    server.join().unwrap();
}

#[test]
fn custom_unauthenticated_local_service_llm_runs_without_secret_store_and_reconnects_on_edits() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(Mutex::new(Vec::<(bool, serde_json::Value)>::new()));
    let stop_srv = Arc::clone(&stop);
    let seen_srv = Arc::clone(&seen);
    let server = thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let mut reader = BufReader::new(&stream);
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let mut content_len = 0usize;
                    let mut had_auth = false;
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            } else if k.trim().eq_ignore_ascii_case("authorization") {
                                had_auth = true;
                            }
                        }
                    }
                    let mut body = vec![0u8; content_len];
                    if content_len > 0
                        && reader.read_exact(&mut body).is_ok()
                        && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&body)
                    {
                        let model = parsed["model"].as_str().unwrap_or("unknown").to_owned();
                        seen_srv.lock().unwrap().push((had_auth, parsed));
                        let sse = format!(
                            "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"We meet at three pm in room {model} today.\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
                        );
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        );
                        let _ = stream.write_all(reply.as_bytes());
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
    });

    let asr = ModelDescriptor {
        id: ModelId::new(ASR_MODEL_ID),
        name: "Test ASR".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    let catalog = ModelCatalog::new(vec![asr]).unwrap();
    let dir = TempDir::new("custom-local-llm");
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "We meet at three pm in room v0 today.".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets: None,
        catalog,
        workers: BTreeMap::new(),
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition: RecognitionTuning::bundled().unwrap(),
        config: RuntimeConfig::bundled().unwrap(),
        history: None,
        recordings_dir: None,
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            specs: None,
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: None,
            cloud_engine_factory: None,
            clock: None,
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let custom_descriptor =
        |remote_model: &str, capabilities: Vec<LlmCapability>| ModelDescriptor {
            id: ModelId::new("custom-local-1"),
            name: "Local Server".to_owned(),
            kind: ModelKind::Llm,
            engine: ProviderId::new("custom-llm"),
            group: None,
            license: None,
            capabilities,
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
                    format!("http://{addr}/v1"),
                ),
                (model_facts::SECRET_OPTIONAL.to_owned(), "true".to_owned()),
                (
                    model_facts::REMOTE_MODEL.to_owned(),
                    remote_model.to_owned(),
                ),
            ],
            supported_platforms: PlatformTarget::ALL.to_vec(),
            supported_languages: Vec::new(),
        };

    let mut first = setup(Some("custom-local-1"), Some("Fix typos."));
    first.custom_llms = vec![custom_descriptor(
        "v1",
        vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
    )];
    runtime.configure(first);
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We meet at three pm in room v1 today."]);

    let mut edited = setup(Some("custom-local-1"), Some("Fix typos."));
    edited.custom_llms = vec![custom_descriptor("v2", vec![LlmCapability::Correct])];
    runtime.configure(edited);
    assert!(run_one_dictation(&hotkeys, &rx, 5));
    assert_eq!(injector.take(), ["We meet at three pm in room v2 today."]);

    let mut translate_only = setup(Some("custom-local-1"), Some("Fix typos."));
    translate_only.custom_llms = vec![custom_descriptor("v2", vec![LlmCapability::Translate])];
    runtime.configure(translate_only);
    assert!(!run_one_dictation(&hotkeys, &rx, 9));
    assert_eq!(injector.take(), ["We meet at three pm in room v0 today."]);

    runtime.configure(setup(Some("custom-local-1"), Some("Fix typos.")));
    assert!(!run_one_dictation(&hotkeys, &rx, 13));
    assert_eq!(injector.take(), ["We meet at three pm in room v0 today."]);

    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(!recorded[0].0);
    assert_eq!(recorded[0].1["model"], "v1");
    assert!(!recorded[1].0);
    assert_eq!(recorded[1].1["model"], "v2");

    stop.store(true, Ordering::Relaxed);
    let _ = std::net::TcpStream::connect(addr);
    server.join().unwrap();
}
