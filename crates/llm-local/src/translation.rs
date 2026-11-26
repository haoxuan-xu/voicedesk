use dictation_api::{BoxStream, LlmEngine};
use dictation_types::{
    AppError, AppResult, Language, LlmCaps, LlmChunk, LlmRequest, ProviderId, TranslationRequest,
};

use crate::config::LlmLocalConfig;
use crate::engine::SubprocessCommand;
use crate::macos_version::{
    OsVersion, current_macos_version, macos_version_below_minimum,
    minimum_system_helper_macos_version,
};
use crate::pool::{ActiveOperation, HelperPool};
use crate::process::HelperProcess;
use crate::translate_wire::{
    CheckLanguagePairsRequest, LanguagePairStatusItem, PROTOCOL_VERSION, REPLY_PREFIX, Reply,
    Request, TranslateRequest, TranslatedReply, TranslationAvailability,
    TranslationUnavailableReason, decode_handshake_reply, decode_reply, encode_request,
};

/// Runs offline system translation inside a helper subprocess speaking [`crate::translate_wire`].
///
/// Healthy helpers are parked in a single idle slot between calls so loaded system translation
/// sessions can be reused. Timeouts, malformed output, or [`Self::interrupt`] terminate the
/// subprocess so the next call starts cleanly.
pub struct SubprocessTranslationEngine {
    provider_id: ProviderId,
    caps: LlmCaps,
    command: SubprocessCommand,
    config: LlmLocalConfig,
    minimum_macos_version: OsVersion,
    host_macos_version: Option<OsVersion>,
    pool: HelperPool,
}

impl SubprocessTranslationEngine {
    pub fn new(
        provider_id: ProviderId,
        command: SubprocessCommand,
        config: LlmLocalConfig,
    ) -> AppResult<Self> {
        if provider_id.is_empty() {
            return Err(AppError::validation("provider ID must not be empty"));
        }
        let caps = LlmCaps::new(true, false);
        caps.validate()?;
        command.validate()?;
        config.validate()?;
        Ok(Self {
            provider_id,
            caps,
            command,
            config,
            minimum_macos_version: minimum_system_helper_macos_version(),
            host_macos_version: current_macos_version(),
            pool: HelperPool::new("system translation"),
        })
    }

    /// Overrides the detected host macOS version for testing version-gating branches.
    pub fn with_host_macos_version(mut self, version: Option<OsVersion>) -> Self {
        self.host_macos_version = version;
        self
    }

    fn unsupported_os_detail(&self) -> Option<String> {
        let current =
            macos_version_below_minimum(self.host_macos_version, self.minimum_macos_version)?;
        Some(format!(
            "system translation requires macOS {} or later (current: {current})",
            self.minimum_macos_version
        ))
    }

    pub fn command(&self) -> &SubprocessCommand {
        &self.command
    }

    pub fn config(&self) -> &LlmLocalConfig {
        &self.config
    }

    /// Queries whether offline system translation is available on the current OS version.
    pub fn check_availability(&self) -> AppResult<TranslationAvailability> {
        if let Some(detail) = self.unsupported_os_detail() {
            return Ok(TranslationAvailability::Unavailable {
                reason: TranslationUnavailableReason::UnsupportedOsVersion,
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
                    "system translation helper sent an unexpected reply to availability check: {}",
                    reply_name(&other)
                )))
            }
            Err(err) => {
                op.abort();
                Err(err)
            }
        }
    }

    /// Queries offline language-pack status for each source language against `target_language`
    /// without triggering any download or system prompt.
    pub fn check_language_pairs(
        &self,
        source_languages: &[Language],
        target_language: &Language,
    ) -> AppResult<Vec<LanguagePairStatusItem>> {
        let req = CheckLanguagePairsRequest::try_from_languages(source_languages, target_language)?;
        if let Some(detail) = self.unsupported_os_detail() {
            return Err(AppError::system_translation_unsupported_os_version(detail));
        }
        let mut op = self.start_operation_with_request(&Request::CheckLanguagePairs(req))?;
        let payload =
            op.recv_payload(self.config.availability_timeout_ms, "language pair check")?;
        match decode_reply(&payload) {
            Ok(Reply::LanguagePairs(reply)) => {
                op.finish_reusable();
                Ok(reply.items)
            }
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
                    "system translation helper sent an unexpected reply to language pair check: {}",
                    reply_name(&other)
                )))
            }
            Err(err) => {
                op.abort();
                Err(err)
            }
        }
    }

    /// Translates `request` offline through the system translation helper.
    pub fn translate(&self, request: &TranslationRequest) -> AppResult<TranslatedReply> {
        let wire_request = TranslateRequest::try_from_translation_request(request)?;
        if let Some(detail) = self.unsupported_os_detail() {
            return Err(AppError::system_translation_unsupported_os_version(detail));
        }
        let mut op = self.start_operation_with_request(&Request::Translate(wire_request))?;
        let payload = op.recv_payload(self.config.idle_timeout_ms, "translation")?;
        match decode_reply(&payload) {
            Ok(Reply::Translated(reply)) => {
                op.finish_reusable();
                Ok(reply)
            }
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
                    "system translation helper sent an unexpected reply during translation: {}",
                    reply_name(&other)
                )))
            }
            Err(err) => {
                op.abort();
                Err(err)
            }
        }
    }

    /// Terminates every active operation so blocked calls fail with `ErrorKind::Cancelled`.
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
            return Err(AppError::cancelled("system translation helper was closed"));
        }
        let worker = HelperProcess::spawn_with_prefix(
            &self.command.program,
            &self.command.args,
            REPLY_PREFIX,
            "system-translate-stdout",
        )?;
        let mut op = self.pool.activate(worker)?;
        let hello = encode_request(&Request::hello())?;
        if let Err(err) = op.send_line(hello.as_bytes()) {
            if op.is_cancelled() {
                op.abort();
                return Err(AppError::cancelled(
                    "system translation handshake was cancelled",
                ));
            }
            let status = op.abort();
            return Err(AppError::llm(format!(
                "system translation helper stopped during handshake ({err}; {status})"
            )));
        }
        let payload = op.recv_payload(self.config.handshake_timeout_ms, "handshake")?;
        match decode_handshake_reply(&payload) {
            Ok(Reply::Hello(hello)) if hello.protocol_version == PROTOCOL_VERSION => Ok(op),
            Ok(Reply::Hello(hello)) => {
                op.abort();
                Err(AppError::unsupported(format!(
                    "system translation helper speaks protocol version {}, expected {}",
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
                    "system translation helper sent an unexpected reply during handshake: {}",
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
        let encoded = encode_request(request)?;
        if let Some(mut op) = self.pool.try_take_idle() {
            match op.send_line(encoded.as_bytes()) {
                Ok(()) => return Ok(op),
                Err(_) => {
                    if op.is_cancelled() {
                        op.abort();
                        return Err(AppError::cancelled(
                            "system translation request was cancelled",
                        ));
                    }
                    op.abort();
                }
            }
        }

        let mut op = self.spawn_and_handshake()?;
        if let Err(err) = op.send_line(encoded.as_bytes()) {
            if op.is_cancelled() {
                op.abort();
                return Err(AppError::cancelled(
                    "system translation request was cancelled",
                ));
            }
            let status = op.abort();
            return Err(AppError::llm(format!(
                "could not send request to system translation helper ({err}; {status})"
            )));
        }
        Ok(op)
    }
}

impl Drop for SubprocessTranslationEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl LlmEngine for SubprocessTranslationEngine {
    fn id(&self) -> ProviderId {
        self.provider_id.clone()
    }

    fn capabilities(&self) -> LlmCaps {
        self.caps.clone()
    }

    fn interrupt(&self) {
        SubprocessTranslationEngine::interrupt(self);
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let Some(translation) = req.translation.as_ref() else {
            return Err(AppError::unsupported(
                "system translation only supports translation requests",
            ));
        };
        let reply = self.translate(translation)?;
        let chunks = vec![
            Ok(LlmChunk {
                delta: reply.text,
                is_final: false,
                usage: None,
                truncated: false,
            }),
            Ok(LlmChunk {
                delta: String::new(),
                is_final: true,
                usage: None,
                truncated: false,
            }),
        ];
        Ok(Box::new(chunks.into_iter()))
    }
}

fn reply_name(reply: &Reply) -> &'static str {
    match reply {
        Reply::Hello(_) => "hello",
        Reply::Availability(_) => "availability",
        Reply::LanguagePairs(_) => "languagePairs",
        Reply::Translated(_) => "translated",
        Reply::Error(_) => "error",
    }
}
