use std::fs;
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use dictation_types::ModelId;
use runtime::{DictationRuntime, LlmUnavailableKind, ModeNotReadyReason, RuntimeEvent};

use super::harness::{DICTATE_ID, DrivenHotkeys, TRANSLATE_ID, make_runtime_deps, translate_setup};
use super::support::TempDir;

const LOCAL_LLM_ID: &str = "local-mt";

fn wait_for_probe_port(path: &Path, timeout: Duration) -> u16 {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(port) = text.trim().parse::<u16>()
        {
            return port;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for helper marker {}", path.display());
}

fn wait_until_probe_closes(port: u16, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("helper subprocess on port {port} was not cleaned up within {timeout:?}");
}

fn wait_event<T>(
    rx: &Receiver<RuntimeEvent>,
    timeout: Duration,
    mut pick: impl FnMut(RuntimeEvent) -> Option<T>,
) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for runtime event within {timeout:?}");
        }
        let event = rx
            .recv_timeout(remaining)
            .expect("timed out waiting for runtime event");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

pub fn local_llm_loading_does_not_block_dictation_shortcuts_and_supports_async_reconnect() {
    let dir = TempDir::new("async-local-llm");
    let started_path = dir.0.join("helper-started");
    let release_path = dir.0.join("helper-release");
    let hotkeys = Arc::new(DrivenHotkeys::default());
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start(
        make_runtime_deps(
            &dir.0,
            LOCAL_LLM_ID,
            &started_path,
            &release_path,
            Arc::clone(&hotkeys),
        ),
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut ts = 1;
    runtime.configure(translate_setup(Some(LOCAL_LLM_ID)));

    let port = wait_for_probe_port(&started_path, Duration::from_secs(4));
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_ok(),
        "helper subprocess must be alive while blocked on load gate"
    );

    let pressed = Instant::now();
    hotkeys.tap(DICTATE_ID, &mut ts);
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    assert!(
        pressed.elapsed() < Duration::from_secs(2),
        "dictation shortcut was blocked while local LLM was loading"
    );
    runtime.cancel();
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(pipeline::PipelineEvent::Cancelled { .. })
        )
        .then_some(())
    });

    hotkeys.tap(TRANSLATE_ID, &mut ts);
    let (reason, unavailable) = wait_event(&rx, Duration::from_secs(2), |event| match event {
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            ..
        } if mode.as_str() == TRANSLATE_ID => Some((reason, unavailable)),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelUnavailable);
    assert_eq!(unavailable, Some(LlmUnavailableKind::ModelNotReady));

    fs::write(&release_path, "disabled").unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if Instant::now() >= deadline {
            panic!("timed out waiting for initial local LLM load failure to surface");
        }
        hotkeys.tap(TRANSLATE_ID, &mut ts);
        let unavailable = wait_event(&rx, Duration::from_secs(2), |event| match event {
            RuntimeEvent::ModeNotReady {
                mode, unavailable, ..
            } if mode.as_str() == TRANSLATE_ID => Some(unavailable),
            _ => None,
        });
        if unavailable == Some(LlmUnavailableKind::FeatureDisabled) {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }

    fs::write(&release_path, "available").unwrap();
    let ready_deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if Instant::now() >= ready_deadline {
            panic!("timed out waiting for background local LLM reconnect to complete");
        }
        hotkeys.tap(TRANSLATE_ID, &mut ts);
        let outcome = wait_event(&rx, Duration::from_secs(2), |event| match event {
            RuntimeEvent::Listening(_) => Some(true),
            RuntimeEvent::ModeNotReady { .. } => Some(false),
            _ => None,
        });
        if outcome {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    runtime.cancel();
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(pipeline::PipelineEvent::Cancelled { .. })
        )
        .then_some(())
    });

    runtime.unload_llm(&ModelId::new(LOCAL_LLM_ID));
    let _ = fs::remove_file(&started_path);
    let _ = fs::remove_file(&release_path);
    runtime.configure(translate_setup(Some(LOCAL_LLM_ID)));
    wait_for_probe_port(&started_path, Duration::from_secs(4));
    hotkeys.tap(DICTATE_ID, &mut ts);
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    fs::write(&release_path, "available").unwrap();
    thread::sleep(Duration::from_millis(150));
    while let Ok(event) = rx.try_recv() {
        assert!(
            !matches!(
                event,
                RuntimeEvent::Dictation(pipeline::PipelineEvent::Cancelled { .. })
            ),
            "background LLM load completion must not cancel an active dictation"
        );
    }
    runtime.cancel();
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(pipeline::PipelineEvent::Cancelled { .. })
        )
        .then_some(())
    });
    let after_deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if Instant::now() >= after_deadline {
            panic!("timed out waiting for LLM loaded during recording to become active");
        }
        hotkeys.tap(TRANSLATE_ID, &mut ts);
        let ready = wait_event(&rx, Duration::from_secs(2), |event| match event {
            RuntimeEvent::Listening(_) => Some(true),
            RuntimeEvent::ModeNotReady { .. } => Some(false),
            _ => None,
        });
        if ready {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    runtime.cancel();
    wait_event(&rx, Duration::from_secs(2), |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(pipeline::PipelineEvent::Cancelled { .. })
        )
        .then_some(())
    });
    runtime.unload_llm(&ModelId::new(LOCAL_LLM_ID));
}

pub fn switching_away_from_loading_local_llm_cancels_load_and_cleans_up_subprocess() {
    let dir = TempDir::new("cancel-loading-local-llm");
    let started_path = dir.0.join("helper-started");
    let release_path = dir.0.join("helper-release");
    let hotkeys = Arc::new(DrivenHotkeys::default());
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start(
        make_runtime_deps(
            &dir.0,
            LOCAL_LLM_ID,
            &started_path,
            &release_path,
            Arc::clone(&hotkeys),
        ),
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    let mut ts = 1;

    runtime.configure(translate_setup(Some(LOCAL_LLM_ID)));
    let first_port = wait_for_probe_port(&started_path, Duration::from_secs(4));
    assert!(
        TcpStream::connect(("127.0.0.1", first_port)).is_ok(),
        "helper subprocess must be alive before switching away"
    );

    runtime.configure(translate_setup(None));
    wait_until_probe_closes(first_port, Duration::from_secs(2));

    hotkeys.tap(TRANSLATE_ID, &mut ts);
    let reason = wait_event(&rx, Duration::from_secs(2), |event| match event {
        RuntimeEvent::ModeNotReady { mode, reason, .. } if mode.as_str() == TRANSLATE_ID => {
            Some(reason)
        }
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelMissing);

    let _ = fs::remove_file(&started_path);
    let _ = fs::remove_file(&release_path);
    runtime.configure(translate_setup(Some(LOCAL_LLM_ID)));
    let second_port = wait_for_probe_port(&started_path, Duration::from_secs(4));
    assert!(TcpStream::connect(("127.0.0.1", second_port)).is_ok());

    let unload_started = Instant::now();
    runtime.unload_llm(&ModelId::new(LOCAL_LLM_ID));
    assert!(
        unload_started.elapsed() < Duration::from_secs(4),
        "unload_llm must interrupt an in-flight local LLM background load promptly"
    );
    wait_until_probe_closes(second_port, Duration::from_secs(2));

    let _ = fs::remove_file(&started_path);
    hotkeys.tap(TRANSLATE_ID, &mut ts);
    let (reason, unavailable) = wait_event(&rx, Duration::from_secs(2), |event| match event {
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            ..
        } if mode.as_str() == TRANSLATE_ID => Some((reason, unavailable)),
        _ => None,
    });
    assert_eq!(reason, ModeNotReadyReason::LlmModelUnavailable);
    assert_eq!(unavailable, Some(LlmUnavailableKind::ModelNotReady));
    thread::sleep(Duration::from_millis(100));
    assert!(
        !started_path.exists(),
        "mode shortcut must not respawn an explicitly unloaded local LLM helper"
    );
}
