//! Host-side client for querying, installing, cancelling, and releasing macOS system speech
//! assets through the `system-speech` helper subprocess.

use std::process::ChildStdin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use asr_local::SystemSpeechAssetTuning;
use dictation_types::{AppError, AppResult, CancelToken};

use crate::command::WorkerCommand;
use crate::macos_version::{
    OsVersion, current_macos_version, ensure_system_speech_os_supported,
    minimum_system_helper_macos_version,
};
use crate::wire::{Reply, Request};
use crate::wire_assets::{
    AssetStatusRequest, InstallAssetRequest, ReleaseAssetRequest, SystemSpeechAssetInstalled,
    SystemSpeechAssetProgress, SystemSpeechAssetReleased, SystemSpeechAssetStatus,
};
use crate::worker::{Worker, lock, next_reply, send_to, stop};

/// Sends one request and waits up to `timeout` for a single reply, killing the helper subprocess
/// if the deadline expires.
fn run_single_request(
    worker: &mut Worker,
    request: &Request,
    timeout: Duration,
) -> (AppResult<Option<Reply>>, bool) {
    let state = (Mutex::new((false, false)), Condvar::new());
    let reply = thread::scope(|scope| {
        let state_ref = &state;
        let process_ref = &worker.process;
        scope.spawn(move || {
            let (lock_state, arrived) = state_ref;
            let (mut guard, waited) = arrived
                .wait_timeout_while(lock(lock_state), timeout, |(done, _)| !*done)
                .unwrap_or_else(PoisonError::into_inner);
            if !guard.0 && waited.timed_out() {
                guard.1 = true;
                process_ref.kill();
            }
        });

        let reply = worker
            .pipes
            .send(request, &[])
            .and_then(|()| worker.pipes.reply());
        {
            let mut guard = lock(&state.0);
            guard.0 = true;
            state.1.notify_all();
        }
        reply
    });
    let timed_out = lock(&state.0).1;
    (reply, timed_out)
}

#[derive(Default)]
struct InstallWatch {
    done: bool,
    request_sent: bool,
    cancelled: bool,
    timed_out: bool,
}

/// Queries availability, reservation quota, and per-locale installation state without triggering
/// any download or reservation.
pub fn query_system_speech_assets(
    command: &WorkerCommand,
    locales: &[String],
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
) -> AppResult<SystemSpeechAssetStatus> {
    query_system_speech_assets_for_macos_version(
        command,
        locales,
        worker_parent_check_ms,
        tuning,
        current_macos_version(),
    )
}

/// Like [`query_system_speech_assets`], accepting an explicit host macOS version for testing.
pub fn query_system_speech_assets_for_macos_version(
    command: &WorkerCommand,
    locales: &[String],
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
    host_macos_version: Option<OsVersion>,
) -> AppResult<SystemSpeechAssetStatus> {
    tuning.validate()?;
    ensure_system_speech_os_supported(
        Some(minimum_system_helper_macos_version()),
        host_macos_version,
    )?;
    let mut worker = Worker::start(command)?;
    let request = Request::AssetStatus(AssetStatusRequest {
        locales: locales.to_vec(),
        worker_parent_check_ms,
    });
    let (reply, timed_out) = run_single_request(&mut worker, &request, tuning.query_timeout());
    drop(worker.pipes);
    let ended = stop(&worker.process);
    if timed_out {
        return Err(AppError::timeout(format!(
            "querying system speech assets did not finish within {} ms",
            tuning.query_timeout_ms
        )));
    }
    match reply {
        Ok(Some(Reply::AssetStatus(status))) => Ok(status),
        Ok(Some(Reply::Failed(err))) => Err(err.into()),
        Ok(Some(other)) => Err(AppError::internal(format!(
            "the system speech helper answered an asset status query with an unexpected reply: {other:?}"
        ))),
        Ok(None) => Err(AppError::asr(format!(
            "the system speech helper stopped while querying asset status ({ended})"
        ))),
        Err(err) => Err(err),
    }
}

/// Downloads and installs the system speech asset for `locale`, forwarding progress updates to
/// `on_progress`. Cancelling `cancel` sends `cancelAssetInstall` to the helper so the system
/// installation request can cancel cleanly, and kills the helper if it ignores cancellation beyond
/// `tuning.cancel_grace()`.
pub fn install_system_speech_asset(
    command: &WorkerCommand,
    locale: &str,
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
    on_progress: &dyn Fn(&SystemSpeechAssetProgress),
    cancel: &CancelToken,
) -> AppResult<SystemSpeechAssetInstalled> {
    install_system_speech_asset_for_macos_version(
        command,
        locale,
        worker_parent_check_ms,
        tuning,
        on_progress,
        cancel,
        current_macos_version(),
    )
}

/// Like [`install_system_speech_asset`], accepting an explicit host macOS version for testing.
#[allow(clippy::too_many_arguments)]
pub fn install_system_speech_asset_for_macos_version(
    command: &WorkerCommand,
    locale: &str,
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
    on_progress: &dyn Fn(&SystemSpeechAssetProgress),
    cancel: &CancelToken,
    host_macos_version: Option<OsVersion>,
) -> AppResult<SystemSpeechAssetInstalled> {
    tuning.validate()?;
    let stopped = || {
        AppError::cancelled(format!(
            "installing system speech asset '{locale}' was stopped"
        ))
    };
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    ensure_system_speech_os_supported(
        Some(minimum_system_helper_macos_version()),
        host_macos_version,
    )?;

    let worker = Worker::start(command)?;
    let (mut to_worker, mut from_worker) = worker.pipes.into_parts();
    let to_worker_slot: Mutex<Option<ChildStdin>> = Mutex::new(None);
    let shared = Arc::new((Mutex::new(InstallWatch::default()), Condvar::new()));

    let watch = {
        let shared = Arc::clone(&shared);
        cancel.on_cancel(move || {
            let mut state = lock(&shared.0);
            if !state.done && !state.cancelled {
                state.cancelled = true;
                shared.1.notify_all();
            }
        })
    };

    let request = Request::InstallAsset(InstallAssetRequest {
        locale: locale.to_owned(),
        worker_parent_check_ms,
        progress_poll_ms: tuning.progress_poll_ms,
        zero_progress_indeterminate_ms: tuning.zero_progress_indeterminate_ms,
    });
    let install_timeout = tuning.install_timeout();
    let cancel_grace = tuning.cancel_grace();

    let outcome = thread::scope(|scope| {
        let shared_ref = &shared;
        let to_worker_ref = &to_worker_slot;
        let process_ref = &worker.process;
        scope.spawn(move || {
            let install_deadline = Instant::now() + install_timeout;
            let mut cancel_deadline: Option<Instant> = None;
            let mut cancel_sent = false;
            let mut state = lock(&shared_ref.0);
            while !state.done {
                let now = Instant::now();
                if state.cancelled {
                    if !cancel_sent && state.request_sent {
                        cancel_sent = true;
                        drop(state);
                        let sent = lock(to_worker_ref).as_mut().is_some_and(|stdin| {
                            send_to(stdin, &Request::CancelAssetInstall, &[]).is_ok()
                        });
                        if !sent {
                            process_ref.kill();
                        }
                        state = lock(&shared_ref.0);
                        continue;
                    }
                    let limit = *cancel_deadline
                        .get_or_insert_with(|| (now + cancel_grace).min(install_deadline));
                    if now >= limit {
                        process_ref.kill();
                        break;
                    }
                    let (guard, _) = shared_ref
                        .1
                        .wait_timeout(state, limit.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner);
                    state = guard;
                } else if now >= install_deadline {
                    state.timed_out = true;
                    process_ref.kill();
                    break;
                } else {
                    let (guard, _) = shared_ref
                        .1
                        .wait_timeout(state, install_deadline.saturating_duration_since(now))
                        .unwrap_or_else(PoisonError::into_inner);
                    state = guard;
                }
            }
        });

        let send_result = send_to(&mut to_worker, &request, &[]);
        *lock(&to_worker_slot) = Some(to_worker);
        {
            let mut state = lock(&shared.0);
            state.request_sent = true;
            shared.1.notify_all();
        }

        let outcome = match send_result {
            Err(err) => Err(err),
            Ok(()) => loop {
                match next_reply(&mut from_worker) {
                    Ok(Some(Reply::AssetProgress(progress))) => {
                        on_progress(&progress);
                    }
                    Ok(Some(Reply::AssetInstalled(installed))) => break Ok(installed),
                    Ok(Some(Reply::AssetInstallCancelled)) => break Err(stopped()),
                    Ok(Some(Reply::Failed(err))) => break Err(err.into()),
                    Ok(Some(other)) => {
                        break Err(AppError::internal(format!(
                            "the system speech helper answered an asset install with an unexpected reply: {other:?}"
                        )));
                    }
                    Ok(None) => {
                        break Err(AppError::asr(format!(
                            "the system speech helper stopped while installing asset '{locale}'"
                        )));
                    }
                    Err(err) => break Err(err),
                }
            },
        };

        {
            let mut state = lock(&shared.0);
            state.done = true;
            shared.1.notify_all();
        }
        outcome
    });

    drop(watch);
    lock(&to_worker_slot).take();
    drop(from_worker);
    stop(&worker.process);

    let (timed_out, cancelled) = {
        let state = lock(&shared.0);
        (state.timed_out, state.cancelled)
    };
    if timed_out {
        return Err(AppError::timeout(format!(
            "installing system speech asset '{locale}' did not finish within {} ms",
            tuning.install_timeout_ms
        )));
    }
    match outcome {
        Ok(installed) => Ok(installed),
        Err(_) if cancelled || cancel.is_cancelled() => Err(stopped()),
        Err(err) => Err(err),
    }
}

/// Releases one reserved system speech locale slot and returns the updated reservation list.
pub fn release_system_speech_asset(
    command: &WorkerCommand,
    locale: &str,
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
) -> AppResult<SystemSpeechAssetReleased> {
    release_system_speech_asset_for_macos_version(
        command,
        locale,
        worker_parent_check_ms,
        tuning,
        current_macos_version(),
    )
}

/// Like [`release_system_speech_asset`], accepting an explicit host macOS version for testing.
pub fn release_system_speech_asset_for_macos_version(
    command: &WorkerCommand,
    locale: &str,
    worker_parent_check_ms: u64,
    tuning: &SystemSpeechAssetTuning,
    host_macos_version: Option<OsVersion>,
) -> AppResult<SystemSpeechAssetReleased> {
    tuning.validate()?;
    ensure_system_speech_os_supported(
        Some(minimum_system_helper_macos_version()),
        host_macos_version,
    )?;
    let mut worker = Worker::start(command)?;
    let request = Request::ReleaseAsset(ReleaseAssetRequest {
        locale: locale.to_owned(),
        worker_parent_check_ms,
    });
    let (reply, timed_out) = run_single_request(&mut worker, &request, tuning.release_timeout());
    drop(worker.pipes);
    let ended = stop(&worker.process);
    if timed_out {
        return Err(AppError::timeout(format!(
            "releasing system speech asset '{locale}' did not finish within {} ms",
            tuning.release_timeout_ms
        )));
    }
    match reply {
        Ok(Some(Reply::AssetReleased(released))) => Ok(released),
        Ok(Some(Reply::Failed(err))) => Err(err.into()),
        Ok(Some(other)) => Err(AppError::internal(format!(
            "the system speech helper answered an asset release with an unexpected reply: {other:?}"
        ))),
        Ok(None) => Err(AppError::asr(format!(
            "the system speech helper stopped while releasing asset '{locale}' ({ended})"
        ))),
        Err(err) => Err(err),
    }
}
