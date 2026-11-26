use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};

use dictation_api::{BoxStream, LlmEngine};
use dictation_types::{AppError, AppResult, LlmCaps, LlmChunk, LlmRequest, ProviderId, TokenUsage};

use crate::config::LlmLocalConfig;
use crate::macos_version::{OsVersion, current_macos_version, macos_version_below_minimum};
use crate::pool::{ActiveOperation, HelperPool};
use crate::process::HelperProcess;
use crate::wire::{
    Availability, CompleteRequest, PROTOCOL_VERSION, Reply, Request, UnavailableReason,
    decode_handshake_reply, decode_reply,
};

/// Program path and optional arguments for launching a local LLM helper subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubprocessCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl SubprocessCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// Looks for `name` (without the platform's executable suffix) inside `dir`.
    pub fn in_dir(dir: &Path, name: &str) -> Option<Self> {
        let program = dir.join(format!("{name}{EXE_SUFFIX}"));
        program.is_file().then(|| Self::new(program))
    }

    pub fn with_args(mut self, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args = args.into_iter().map(Into::into).collect();
        self
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.program.as_os_str().is_empty() {
            return Err(AppError::validation(
                "the local LLM helper program path must not be empty",
            ));
        }
        Ok(())
    }
}

/// Runs a local language model inside a helper subprocess speaking [`crate::wire`].
///
/// Healthy helpers are kept warm in a single idle slot between calls. Dropping an unfinished
/// stream, hitting a timeout, receiving malformed output, or calling [`Self::interrupt`]
/// terminates the helper process so stuck native inference stops immediately and the next call
/// starts from a clean process.
pub struct SubprocessLlmEngine {
    provider_id: ProviderId,
    caps: LlmCaps,
    command: SubprocessCommand,
    config: LlmLocalConfig,
    minimum_macos_version: Option<OsVersion>,
    host_macos_version: Option<OsVersion>,
    pool: HelperPool,
}

impl SubprocessLlmEngine {
    pub fn new(
        provider_id: ProviderId,
        caps: LlmCaps,
        command: SubprocessCommand,
        config: LlmLocalConfig,
    ) -> AppResult<Self> {
        if provider_id.is_empty() {
            return Err(AppError::validation("provider ID must not be empty"));
        }
        caps.validate()?;
        command.validate()?;
        config.validate()?;
        Ok(Self {
            provider_id,
            caps,
            command,
            config,
            minimum_macos_version: None,
            host_macos_version: current_macos_version(),
            pool: HelperPool::new("local LLM"),
        })
    }

    /// Refuses to spawn the helper when the host macOS version is below `minimum`.
    pub fn with_minimum_macos_version(mut self, minimum: OsVersion) -> Self {
        self.minimum_macos_version = Some(minimum);
        self
    }

    /// Overrides the detected host macOS version for testing version-gating branches.
    pub fn with_host_macos_version(mut self, version: Option<OsVersion>) -> Self {
        self.host_macos_version = version;
        self
    }

    fn unsupported_os_detail(&self) -> Option<String> {
        let minimum = self.minimum_macos_version?;
        let current = macos_version_below_minimum(self.host_macos_version, minimum)?;
        Some(format!(
            "helper for '{}' requires macOS {minimum} or later (current: {current})",
            self.provider_id
        ))
    }

    pub fn command(&self) -> &SubprocessCommand {
        &self.command
    }

    pub fn config(&self) -> &LlmLocalConfig {
        &self.config
    }

    /// Queries the helper subprocess whether local inference can run in the current environment.
    pub fn check_availability(&self) -> AppResult<Availability> {
        if let Some(detail) = self.unsupported_os_detail() {
            return Ok(Availability::Unavailable {
                reason: UnavailableReason::UnsupportedOsVersion,
                detail: Some(detail),
            });
        }
        let mut op = self.start_operation_with_request(&Request::check_availability())?;
        let payload = op.recv_payload(self.config.availability_timeout_ms, "availability check")?;
        match decode_reply(&payload) {
            Ok(Reply::Availability(reply)) => match reply.into_availability() {
                Ok(availability) => {
                    op.finish_reusable();
                    Ok(availability)
                }
                Err(err) => {
                    op.abort();
                    Err(err)
                }
            },
            Ok(Reply::Error(wire_error)) => match wire_error.into_app_error() {
                Ok(err) => {
                    op.finish_reusable();
                    Err(err)
                }
                Err(protocol_err) => {
                    op.abort();
                    Err(protocol_err)
                }
            },
            Ok(other) => {
                op.abort();
                Err(AppError::llm(format!(
                    "local LLM helper sent an unexpected reply to availability check: {}",
                    reply_name(&other)
                )))
            }
            Err(err) => {
                op.abort();
                Err(err)
            }
        }
    }

    /// Terminates every currently active helper operation so blocked calls return
    /// [`dictation_types::ErrorKind::Cancelled`]. Leaves an idle helper untouched.
    pub fn interrupt(&self) {
        self.pool.interrupt();
    }

    /// Stops any cached idle helper process.
    pub fn shutdown(&self) {
        self.pool.shutdown();
    }

    /// Permanently closes this engine: cancels active calls, stops idle helpers, and immediately
    /// terminates any in-flight subprocess that finishes spawning afterward.
    pub fn close(&self) {
        self.pool.close();
    }

    fn spawn_and_handshake(&self) -> AppResult<ActiveOperation<'_>> {
        if self.pool.is_closed() {
            return Err(AppError::cancelled("local LLM helper was closed"));
        }
        let worker = HelperProcess::spawn(&self.command.program, &self.command.args)?;
        let mut op = self.pool.activate(worker)?;
        if let Err(err) = op.send_request(&Request::hello()) {
            if op.is_cancelled() {
                op.abort();
                return Err(AppError::cancelled("local LLM handshake was cancelled"));
            }
            let status = op.abort();
            return Err(AppError::llm(format!(
                "local LLM helper stopped during handshake ({err}; {status})"
            )));
        }
        let payload = op.recv_payload(self.config.handshake_timeout_ms, "handshake")?;
        match decode_handshake_reply(&payload) {
            Ok(Reply::Hello(hello)) if hello.protocol_version == PROTOCOL_VERSION => Ok(op),
            Ok(Reply::Hello(hello)) => {
                op.abort();
                Err(AppError::unsupported(format!(
                    "local LLM helper speaks protocol version {}, expected {}",
                    hello.protocol_version, PROTOCOL_VERSION
                )))
            }
            Ok(Reply::Error(wire_error)) => {
                op.abort();
                match wire_error.into_app_error() {
                    Ok(err) => Err(err),
                    Err(protocol_err) => Err(protocol_err),
                }
            }
            Ok(other) => {
                op.abort();
                Err(AppError::llm(format!(
                    "local LLM helper sent an unexpected reply during handshake: {}",
                    reply_name(&other)
                )))
            }
            Err(err) => {
                op.abort();
                Err(err)
            }
        }
    }

    fn start_operation_with_request(&self, request: &Request) -> AppResult<ActiveOperation<'_>> {
        if let Some(mut op) = self.pool.try_take_idle() {
            match op.send_request(request) {
                Ok(()) => return Ok(op),
                Err(_) => {
                    if op.is_cancelled() {
                        op.abort();
                        return Err(AppError::cancelled("local LLM request was cancelled"));
                    }
                    op.abort();
                }
            }
        }

        let mut op = self.spawn_and_handshake()?;
        if let Err(err) = op.send_request(request) {
            if op.is_cancelled() {
                op.abort();
                return Err(AppError::cancelled("local LLM request was cancelled"));
            }
            let status = op.abort();
            return Err(AppError::llm(format!(
                "could not send request to local LLM helper ({err}; {status})"
            )));
        }
        Ok(op)
    }
}

impl Drop for SubprocessLlmEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LlmEngine for SubprocessLlmEngine {
    fn id(&self) -> ProviderId {
        self.provider_id.clone()
    }

    fn capabilities(&self) -> LlmCaps {
        self.caps.clone()
    }

    fn interrupt(&self) {
        SubprocessLlmEngine::interrupt(self);
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let complete = CompleteRequest::try_from_llm_request(&req)?;
        if let Some(detail) = self.unsupported_os_detail() {
            return Err(AppError::unsupported(detail));
        }
        let op = self.start_operation_with_request(&Request::Complete(complete))?;
        Ok(Box::new(CompletionStream {
            op: Some(op),
            idle_timeout_ms: self.config.idle_timeout_ms,
        }))
    }
}

struct CompletionStream<'a> {
    op: Option<ActiveOperation<'a>>,
    idle_timeout_ms: u64,
}

impl Iterator for CompletionStream<'_> {
    type Item = AppResult<LlmChunk>;

    fn next(&mut self) -> Option<Self::Item> {
        let payload = match self
            .op
            .as_mut()?
            .recv_payload(self.idle_timeout_ms, "completion")
        {
            Ok(payload) => payload,
            Err(err) => {
                self.op = None;
                return Some(Err(err));
            }
        };
        match decode_reply(&payload) {
            Ok(Reply::Chunk(chunk)) => Some(Ok(LlmChunk {
                delta: chunk.delta,
                is_final: false,
                usage: None,
                truncated: false,
            })),
            Ok(Reply::Done(done)) => {
                if let Some(op) = self.op.take() {
                    op.finish_reusable();
                }
                Some(Ok(LlmChunk {
                    delta: String::new(),
                    is_final: true,
                    usage: done.usage.map(TokenUsage::from),
                    truncated: done.truncated.unwrap_or(false),
                }))
            }
            Ok(Reply::Error(wire_error)) => {
                let op = self.op.take();
                match wire_error.into_app_error() {
                    Ok(err) => {
                        if let Some(op) = op {
                            op.finish_reusable();
                        }
                        Some(Err(err))
                    }
                    Err(protocol_err) => {
                        if let Some(op) = op {
                            op.abort();
                        }
                        Some(Err(protocol_err))
                    }
                }
            }
            Ok(other) => {
                if let Some(op) = self.op.take() {
                    op.abort();
                }
                Some(Err(AppError::llm(format!(
                    "local LLM helper sent an unexpected reply during completion: {}",
                    reply_name(&other)
                ))))
            }
            Err(err) => {
                if let Some(op) = self.op.take() {
                    op.abort();
                }
                Some(Err(err))
            }
        }
    }
}

fn reply_name(reply: &Reply) -> &'static str {
    match reply {
        Reply::Hello(_) => "hello",
        Reply::Availability(_) => "availability",
        Reply::Chunk(_) => "chunk",
        Reply::Done(_) => "done",
        Reply::Error(_) => "error",
    }
}
