use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

use asr_local::{ModelBackend, SpeechModel, StreamingSpeechSession};
use dictation_types::{AppError, AppResult, CancelToken};

use crate::wire::{
    LoadRequest, PartialReply, REPLY_MARK, RecogniseRequest, Reply, Request, StartSessionRequest,
    WireError, parse_bytes, read_raw_line, read_samples, write_line,
};

enum Incoming {
    Load(Box<LoadRequest>),
    Recognise(RecogniseRequest, Vec<f32>, CancelToken),
    StartSession(StartSessionRequest),
    PushAudio(Vec<f32>),
    FinishSession,
    CancelSession,
    UnsupportedAsset,
}

fn read_requests(mut input: impl BufRead, tx: Sender<AppResult<Incoming>>) {
    let mut active_recognise_cancel: Option<CancelToken> = None;
    loop {
        let line = match read_raw_line(&mut input) {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(err) => {
                let _ = tx.send(Err(err));
                return;
            }
        };
        let request = match parse_bytes::<Request>(&line) {
            Ok(request) => request,
            Err(err) => {
                let _ = tx.send(Err(err));
                return;
            }
        };
        let item = match request {
            Request::Load(request) => {
                active_recognise_cancel = None;
                Incoming::Load(request)
            }
            Request::Recognise(request) => {
                let samples = match read_samples(&mut input, request.samples) {
                    Ok(samples) => samples,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        return;
                    }
                };
                let cancel = CancelToken::new();
                active_recognise_cancel = Some(cancel.clone());
                Incoming::Recognise(request, samples, cancel)
            }
            Request::CancelRecognise => {
                if let Some(cancel) = active_recognise_cancel.take() {
                    cancel.cancel();
                }
                continue;
            }
            Request::StartSession(request) => {
                active_recognise_cancel = None;
                Incoming::StartSession(request)
            }
            Request::PushAudio(request) => {
                let samples = match read_samples(&mut input, request.samples) {
                    Ok(samples) => samples,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        return;
                    }
                };
                Incoming::PushAudio(samples)
            }
            Request::FinishSession => Incoming::FinishSession,
            Request::CancelSession => Incoming::CancelSession,
            Request::AssetStatus(_)
            | Request::InstallAsset(_)
            | Request::CancelAssetInstall
            | Request::ReleaseAsset(_) => Incoming::UnsupportedAsset,
        };
        if tx.send(Ok(item)).is_err() {
            return;
        }
    }
}

/// Returns when the main program closes its end. Once a model is loading, the process also
/// exits when the main program is gone, even while an engine is stuck.
pub fn serve(
    backends: &[Arc<dyn ModelBackend>],
    input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> AppResult<()> {
    let started_by = parent();
    let (tx, rx) = channel();
    thread::spawn(move || read_requests(input, tx));

    let mut loaded: Option<Box<dyn SpeechModel>> = None;
    let mut active_session: Option<Box<dyn StreamingSpeechSession>> = None;
    let mut outcome = Ok(());
    for item in rx {
        let incoming = match item {
            Ok(incoming) => incoming,
            Err(err) => {
                outcome = Err(err);
                break;
            }
        };
        let maybe_reply = match incoming {
            Incoming::Load(request) => {
                end_with_parent(started_by, request.worker_parent_check_ms);
                if let Some(mut session) = active_session.take() {
                    let _ = session.cancel();
                }
                match load(backends, *request) {
                    Ok(model) => {
                        loaded = Some(model);
                        Some(Reply::Loaded)
                    }
                    Err(err) => Some(Reply::Failed(WireError::from(&err))),
                }
            }
            Incoming::Recognise(request, samples, cancel) => {
                if active_session.is_some() {
                    Some(Reply::Failed(WireError::from(&AppError::asr(
                        "a streaming session is already active in this worker",
                    ))))
                } else {
                    match recognise(loaded.as_deref(), &request, &samples, &cancel) {
                        Ok(text) => Some(Reply::Text(text)),
                        Err(err) => Some(Reply::Failed(WireError::from(&err))),
                    }
                }
            }
            Incoming::StartSession(request) => {
                if active_session.is_some() {
                    Some(Reply::Failed(WireError::from(&AppError::asr(
                        "a streaming session is already active in this worker",
                    ))))
                } else {
                    match start_streaming_session(loaded.as_deref(), &request) {
                        Ok(session) => {
                            active_session = Some(session);
                            Some(Reply::SessionStarted)
                        }
                        Err(err) => Some(Reply::Failed(WireError::from(&err))),
                    }
                }
            }
            Incoming::PushAudio(samples) => match active_session.as_mut() {
                Some(session) => match session.push_audio(&samples) {
                    Ok(Some(partial)) => Some(Reply::Partial(PartialReply::from(partial))),
                    Ok(None) => None,
                    Err(err) => {
                        active_session = None;
                        Some(Reply::Failed(WireError::from(&err)))
                    }
                },
                None => Some(Reply::Failed(WireError::from(&AppError::asr(
                    "no streaming session is active in this worker",
                )))),
            },
            Incoming::FinishSession => match active_session.take() {
                Some(mut session) => match session.finish() {
                    Ok(segments) => Some(Reply::SessionFinished(segments)),
                    Err(err) => Some(Reply::Failed(WireError::from(&err))),
                },
                None => Some(Reply::Failed(WireError::from(&AppError::asr(
                    "no streaming session is active in this worker",
                )))),
            },
            Incoming::CancelSession => match active_session.take() {
                Some(mut session) => match session.cancel() {
                    Ok(()) => Some(Reply::SessionCancelled),
                    Err(err) => Some(Reply::Failed(WireError::from(&err))),
                },
                None => Some(Reply::Failed(WireError::from(&AppError::asr(
                    "no streaming session is active in this worker",
                )))),
            },
            Incoming::UnsupportedAsset => {
                Some(Reply::Failed(WireError::from(&AppError::unsupported(
                    "system speech asset management is not supported by this worker",
                ))))
            }
        };
        if let Some(reply) = maybe_reply
            && let Err(err) = write_line(&mut output, REPLY_MARK, &reply)
        {
            outcome = Err(err);
            break;
        }
    }
    if let Some(mut session) = active_session.take() {
        let _ = session.cancel();
    }
    outcome
}

/// The main program checked the tuning and the entry with the same engine before sending them.
fn load(
    backends: &[Arc<dyn ModelBackend>],
    request: LoadRequest,
) -> AppResult<Box<dyn SpeechModel>> {
    let tuning = request.tuning();
    let model = request.model.into_descriptor()?;
    let backend = backends
        .iter()
        .find(|backend| backend.engine_id() == model.engine)
        .ok_or_else(|| {
            AppError::unsupported(format!(
                "this worker was built without the engine '{}'",
                model.engine
            ))
        })?;
    backend.load(
        &model,
        Path::new(&request.dir),
        &tuning,
        &CancelToken::new(),
    )
}

fn recognise(
    model: Option<&dyn SpeechModel>,
    request: &RecogniseRequest,
    samples: &[f32],
    cancel: &CancelToken,
) -> AppResult<String> {
    let model = model.ok_or_else(|| AppError::asr("no model is loaded in this worker"))?;
    model.recognise(samples, request.sample_rate_hz, &request.options()?, cancel)
}

fn start_streaming_session(
    model: Option<&dyn SpeechModel>,
    request: &StartSessionRequest,
) -> AppResult<Box<dyn StreamingSpeechSession>> {
    let model = model.ok_or_else(|| AppError::asr("no model is loaded in this worker"))?;
    model.start_session(
        request.sample_rate_hz,
        &request.options()?,
        request.partial_min_interval_ms,
        &CancelToken::new(),
    )
}

/// Orphaned processes get a new parent, so a changed parent id means ours has gone. Where
/// this is unavailable the client puts the worker in a job ended with the main program.
fn parent() -> Option<u32> {
    #[cfg(unix)]
    return Some(std::os::unix::process::parent_id());
    #[cfg(not(unix))]
    return None;
}

fn end_with_parent(started_by: Option<u32>, every_ms: u64) {
    let Some(started_by) = started_by else {
        return;
    };
    thread::spawn(move || {
        while parent() == Some(started_by) {
            thread::sleep(Duration::from_millis(every_ms));
        }
        std::process::exit(1);
    });
}

/// Moves standard output to the error output so text an engine prints cannot corrupt the
/// replies. Call it before any engine is loaded.
#[cfg(unix)]
pub fn reply_output() -> io::Result<Box<dyn Write>> {
    use std::os::fd::FromRawFd;
    io::stdout().flush()?;
    // SAFETY: calls on the process's own descriptors; the `dup` copy is owned by the file.
    unsafe {
        let replies = libc::dup(libc::STDOUT_FILENO);
        if replies < 0 {
            return Err(io::Error::last_os_error());
        }
        let replies = std::fs::File::from_raw_fd(replies);
        if libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Box::new(io::BufWriter::new(replies)))
    }
}

/// Not separated here: engine text shares the stream and is told apart by the reply mark.
#[cfg(not(unix))]
pub fn reply_output() -> io::Result<Box<dyn Write>> {
    Ok(Box::new(io::stdout()))
}

#[cfg(test)]
mod tests {
    use asr_local::{BackendSpec, LlamaCppSpec, SherpaOnnxSpec, built_in_backends};

    #[test]
    fn enabled_features_register_their_built_in_backends() {
        let ids: Vec<_> = built_in_backends()
            .into_iter()
            .map(|backend| backend.engine_id())
            .collect();
        assert_eq!(
            ids.contains(&SherpaOnnxSpec::new().engine_id()),
            cfg!(feature = "sherpa-onnx")
        );
        assert_eq!(
            ids.contains(&LlamaCppSpec::new().engine_id()),
            cfg!(feature = "llama-cpp")
        );
    }
}
