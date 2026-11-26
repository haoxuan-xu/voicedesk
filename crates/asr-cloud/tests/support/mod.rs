use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use asr_cloud::{CloudAsrConfig, CloudAsrEngine};
use dictation_api::fakes::FakeClock;
use dictation_api::{AsrSession, SecretStore};
use dictation_types::{
    AppResult, AsrOptions, Language, Languages, ModelDescriptor, ModelId, ModelKind,
    PlatformTarget, ProviderId, SecretString, Transcript,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

pub fn language(tag: &str) -> Language {
    Language::parse(tag).expect("valid test language tag")
}

pub fn options(spec: &str) -> AsrOptions {
    AsrOptions::new(Languages::parse(spec).expect("valid test language list"))
}

pub fn streaming_options(spec: &str) -> AsrOptions {
    let mut opts = options(spec);
    opts.streaming = true;
    opts
}

pub fn ramp(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| {
            let phase = (i % 100) as f32 / 100.0;
            phase * 1.6 - 0.8
        })
        .collect()
}

pub fn entry_of_kind(
    kind: ModelKind,
    id: &str,
    engine: &str,
    languages: &[&str],
    settings: &[(&str, &str)],
) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind,
        engine: ProviderId::new(engine),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        supported_platforms: vec![PlatformTarget::MacosArm64],
        supported_languages: languages.iter().map(|tag| language(tag)).collect(),
    }
}

pub fn cloud_entry(
    id: &str,
    engine: &str,
    languages: &[&str],
    settings: &[(&str, &str)],
) -> ModelDescriptor {
    entry_of_kind(ModelKind::Asr, id, engine, languages, settings)
}

pub fn with_setting(
    mut model: ModelDescriptor,
    name: &str,
    value: Option<&str>,
) -> ModelDescriptor {
    model.engine_settings.retain(|(k, _)| k != name);
    if let Some(value) = value {
        model
            .engine_settings
            .push((name.to_owned(), value.to_owned()));
    }
    model
}

/// Example catalog entry for the token-stream WebSocket protocol.
pub fn sample_catalog_entry(endpoint: &str) -> ModelDescriptor {
    cloud_entry(
        "soniox-stt-rt-v6",
        "soniox",
        &["en", "es", "zh", "ja", "ko", "de", "fr", "fil"],
        &[
            ("protocol", "token-stream-ws"),
            ("endpoint", endpoint),
            ("secretKey", "soniox.api_key"),
            ("remoteModel", "stt-rt-v6"),
            ("audioFormat", "pcm_s16le"),
            ("sampleRateHz", "16000"),
            ("maxAudioSecs", "18000"),
            ("languageMixing", "mixed"),
            ("supportsHotwords", "true"),
            ("supportsPerSegmentLanguage", "true"),
            ("languageCode.fil", "tl"),
        ],
    )
}

/// Example catalog entry for the query-stream WebSocket protocol.
pub fn deepgram_catalog_entry(endpoint: &str) -> ModelDescriptor {
    cloud_entry(
        "deepgram-nova-3",
        "deepgram",
        &["en", "es", "zh", "ja", "ko", "de", "fr", "fil"],
        &[
            ("protocol", "query-stream-ws"),
            ("endpoint", endpoint),
            ("secretKey", "deepgram.api_key"),
            ("remoteModel", "nova-3"),
            ("audioFormat", "pcm_s16le"),
            ("sampleRateHz", "16000"),
            ("languageMixing", "mixed"),
            ("supportsHotwords", "true"),
            ("supportsPerSegmentLanguage", "true"),
            ("languageCode.fil", "tl"),
        ],
    )
}

/// Example catalog entry for the task-duplex WebSocket protocol.
pub fn dashscope_catalog_entry(endpoint: &str) -> ModelDescriptor {
    cloud_entry(
        "qwen-audio-3.1-asr-flash-streaming",
        "dashscope",
        &["zh", "en", "ja", "ko", "de", "fr", "es", "fil"],
        &[
            ("protocol", "task-duplex-ws"),
            ("endpoint", endpoint),
            ("secretKey", "dashscope.api_key"),
            ("remoteModel", "qwen-audio-3.1-asr-flash-streaming"),
            ("audioFormat", "pcm_s16le"),
            ("sampleRateHz", "16000"),
            ("languageMixing", "mixed"),
            ("maxMixedLanguages", "4"),
            ("supportsHotwords", "true"),
            ("languageCode.fil", "tl"),
        ],
    )
}

pub fn test_config() -> CloudAsrConfig {
    CloudAsrConfig {
        connect_timeout_ms: 2_000,
        trailing_silence_ms: 200,
        finalize_timeout_ms: 2_000,
        audio_chunk_ms: 50,
        keepalive_interval_ms: 5_000,
        default_hotword_weight: 4,
    }
}

pub fn make_engine(
    model: ModelDescriptor,
    secrets: Arc<dyn SecretStore>,
    config: CloudAsrConfig,
) -> CloudAsrEngine {
    CloudAsrEngine::new(
        model,
        secrets,
        Arc::new(FakeClock::new(1_700_000_000_000)),
        config,
    )
    .expect("valid cloud engine")
}

#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, SecretString>>,
}

impl MemorySecretStore {
    pub fn with_secret(key: &str, value: &str) -> Self {
        let store = Self::default();
        store
            .set_secret(key, SecretString::new(value))
            .expect("insert secret");
        store
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        self.entries.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        Ok(self.entries.lock().unwrap().remove(key).is_some())
    }
}

/// Local loopback TCP server that runs an async handler for each accepted connection.
pub struct LocalServer {
    addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl LocalServer {
    pub fn start<F, Fut>(handler: F) -> Self
    where
        F: Fn(TcpStream) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let (addr_tx, addr_rx) = std::sync::mpsc::sync_channel::<SocketAddr>(1);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let thread = thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("test server runtime");
            rt.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind loopback listener");
                let addr = listener.local_addr().expect("local addr");
                let _ = addr_tx.send(addr);

                let mut tasks = Vec::new();
                loop {
                    tokio::select! {
                        _ = &mut shutdown_rx => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else {
                                break;
                            };
                            let h = Arc::clone(&handler);
                            tasks.push(tokio::spawn(async move {
                                h(stream).await;
                            }));
                        }
                    }
                }
                for task in tasks {
                    task.abort();
                }
            });
        });

        let addr = addr_rx.recv().expect("server started");
        Self {
            addr,
            shutdown_tx: Some(shutdown_tx),
            thread: Some(thread),
        }
    }

    pub fn ws_url(&self) -> String {
        self.ws_url_with_path("/transcribe-websocket")
    }

    pub fn ws_url_with_path(&self, path: &str) -> String {
        format!("ws://{}{path}", self.addr)
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Checks the push call itself before polling with empty slices because a fast loopback reply
/// can already be surfaced by the pushing `push_audio` call.
pub fn push_audio_and_wait_for_partial(
    session: &mut Box<dyn AsrSession>,
    samples: &[f32],
    expected_raw: &str,
) -> Transcript {
    if let Some(t) = session.push_audio(samples).expect("push audio")
        && t.raw_text == expected_raw
    {
        return t;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(t) = session
            .push_audio(&[])
            .expect("poll partial via push_audio")
            && t.raw_text == expected_raw
        {
            return t;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for push_audio partial '{expected_raw}', last={:?}",
            session.partial_transcript()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn results_frame(
    transcript: &str,
    start: f64,
    duration: f64,
    is_final: bool,
    confidence: f64,
    languages: &[&str],
) -> Value {
    json!({
        "type": "Results",
        "channel_index": [0, 1],
        "start": start,
        "duration": duration,
        "is_final": is_final,
        "speech_final": is_final,
        "channel": {
            "alternatives": [
                {
                    "transcript": transcript,
                    "confidence": confidence,
                    "languages": languages,
                    "words": []
                }
            ]
        },
        "metadata": {
            "request_id": "dg-req-1",
            "model_info": {
                "name": "general-nova-3",
                "version": "2026-01-01",
                "arch": "nova-3"
            },
            "model_uuid": "00000000-0000-0000-0000-000000000001"
        }
    })
}

pub fn metadata_frame(duration: f64) -> Value {
    json!({
        "type": "Metadata",
        "transaction_key": "deprecated",
        "request_id": "dg-req-1",
        "sha256": "deadbeef",
        "created": "2026-11-20T00:00:00Z",
        "duration": duration,
        "channels": 1
    })
}

pub fn task_started_frame(task_id: &str) -> Value {
    json!({
        "header": {
            "task_id": task_id,
            "task_uuid": "server-uuid-1",
            "event": "task-started",
            "attributes": {}
        },
        "payload": {}
    })
}

pub fn task_finished_frame(task_id: &str, usage: Value) -> Value {
    json!({
        "header": {
            "task_id": task_id,
            "event": "task-finished",
            "attributes": {}
        },
        "payload": {
            "output": {},
            "usage": usage
        }
    })
}
