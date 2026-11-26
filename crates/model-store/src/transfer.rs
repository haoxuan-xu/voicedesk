use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, AppResult, CancelToken, ErrorKind, InstallPhase, ModelFile};
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, RANGE};
use reqwest::{StatusCode, Url};

use crate::DownloadTuning;
use crate::checksum::{same_checksum, sha256_of_file};
use crate::disk::{len_of, remove_file, storage};
use crate::http_client::{HttpClient, HttpResponse};

/// Removes credentials, query strings, and fragments so signed download URLs never enter errors
/// or log files.
pub(crate) fn redact_url(raw: &str) -> String {
    if let Ok(mut parsed) = Url::parse(raw) {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        parsed.set_query(None);
        parsed.set_fragment(None);
        return parsed.to_string();
    }
    raw.split(['?', '#']).next().unwrap_or(raw).to_owned()
}

pub(crate) type Report<'a> = dyn FnMut(InstallPhase, u64) + 'a;

#[derive(Debug, Clone)]
pub(crate) struct Downloader {
    client: HttpClient,
    tuning: DownloadTuning,
}

#[derive(Clone, Copy)]
struct Target<'a> {
    url: &'a str,
    file: &'a ModelFile,
    part: &'a Path,
}

enum Attempt {
    /// It still has to be verified.
    Complete,
    /// What is kept does not fit what the address has.
    StartOver(AppError),
    /// Trying the same address again may work; what arrived before the break is kept.
    Broken(AppError),
    Unusable(AppError),
}

fn cancelled() -> AppError {
    AppError::cancelled("the download was cancelled")
}

/// The first byte and the total size.
fn content_range(headers: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let value = headers.get(CONTENT_RANGE)?.to_str().ok()?;
    let range = value.strip_prefix("bytes ")?;
    let (span, total) = range.split_once('/')?;
    let first = span.split('-').next()?.trim().parse().ok()?;
    Some((first, total.trim().parse().ok()))
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

impl Downloader {
    pub(crate) fn new(tuning: &DownloadTuning) -> AppResult<Self> {
        tuning.validate()?;
        Ok(Self {
            client: HttpClient::new(tuning)?,
            tuning: tuning.clone(),
        })
    }

    pub(crate) fn buffer_bytes(&self) -> usize {
        self.tuning.buffer_bytes
    }

    pub(crate) fn unpacked_bytes(&self, archive_bytes: u64) -> u64 {
        self.tuning.unpacked_bytes(archive_bytes)
    }

    /// Size and checksum both match.
    pub(crate) fn matches(
        &self,
        path: &Path,
        file: &ModelFile,
        cancel: &CancelToken,
    ) -> AppResult<bool> {
        if !path.is_file() || len_of(path) != file.size_bytes {
            return Ok(false);
        }
        let actual = sha256_of_file(path, self.tuning.buffer_bytes, cancel)?;
        Ok(same_checksum(&actual, &file.sha256))
    }

    /// Resumes from whatever `part` holds; on success it holds the verified file, saved to disk.
    pub(crate) fn fetch(
        &self,
        file: &ModelFile,
        part: &Path,
        report: &mut Report<'_>,
        cancel: &CancelToken,
    ) -> AppResult<()> {
        let mut last_error = None;
        for url in &file.download_urls {
            match self.fetch_from(Target { url, file, part }, report, cancel) {
                Ok(()) => return Ok(()),
                Err(err) if err.is_cancelled() || err.kind == ErrorKind::Storage => {
                    return Err(err);
                }
                Err(err) => last_error = Some(err),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            AppError::validation(format!("'{}' has no address to download from", file.path))
        }))
    }

    /// A try that brings more of the file than was ever on disk before resets the failed-try count.
    fn fetch_from(
        &self,
        target: Target<'_>,
        report: &mut Report<'_>,
        cancel: &CancelToken,
    ) -> AppResult<()> {
        let mut failures = 0u32;
        if len_of(target.part) > target.file.size_bytes {
            remove_file(target.part)?;
        }
        let mut furthest = len_of(target.part);
        let mut started_over_after_mismatch = false;
        let mut started_over_after_refusal = false;
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let error = match self.try_once(target, report, cancel)? {
                Attempt::Complete => {
                    report(InstallPhase::Verifying, target.file.size_bytes);
                    if self.matches(target.part, target.file, cancel)? {
                        return Ok(());
                    }
                    remove_file(target.part)?;
                    let safe_url = redact_url(target.url);
                    let mismatch = AppError::checksum_mismatch(format!(
                        "'{}' downloaded from {safe_url} does not match its checksum",
                        target.file.path
                    ));
                    log::warn!(target: "model_store", "{mismatch}");
                    if started_over_after_mismatch {
                        return Err(mismatch);
                    }
                    started_over_after_mismatch = true;
                    furthest = 0;
                    continue;
                }
                Attempt::StartOver(err) => {
                    remove_file(target.part)?;
                    if !started_over_after_refusal {
                        started_over_after_refusal = true;
                        continue;
                    }
                    err
                }
                Attempt::Broken(err) => err,
                Attempt::Unusable(err) => return Err(err),
            };
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let have = len_of(target.part);
            if have > furthest {
                furthest = have;
                failures = 0;
            } else {
                failures += 1;
            }
            if failures >= self.tuning.attempts_per_address {
                log::warn!(
                    target: "model_store",
                    "Download failed after {failures} attempt(s) for '{}' from {}: {error}",
                    target.file.path,
                    redact_url(target.url)
                );
                return Err(error);
            }
            log::warn!(
                target: "model_store",
                "Download attempt {failures} for '{}' from {} failed; retrying: {error}",
                target.file.path,
                redact_url(target.url)
            );
            thread::sleep(Duration::from_millis(self.tuning.retry_delay_ms));
        }
    }

    fn try_once(
        &self,
        target: Target<'_>,
        report: &mut Report<'_>,
        cancel: &CancelToken,
    ) -> AppResult<Attempt> {
        let Target { url, file, part } = target;
        let have = len_of(part);
        if have == file.size_bytes {
            return Ok(Attempt::Complete);
        }
        let mut request = self.client.get(url)?;
        if have > 0 {
            request = request.header(RANGE, &format!("bytes={have}-"));
        }
        let safe_url = redact_url(url);
        let response = match request.send() {
            Ok(response) => response,
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                return Ok(Attempt::Broken(AppError::timeout(format!(
                    "timed out reaching {safe_url}: {err}"
                ))));
            }
            Err(err) => {
                return Ok(Attempt::Broken(
                    AppError::network(format!("failed to reach {safe_url}: {err}"))
                        .with_retryable(true),
                ));
            }
        };
        let different_file = || {
            Attempt::Unusable(AppError::checksum_mismatch(format!(
                "{safe_url} has a different file than the catalog describes"
            )))
        };
        let wrong_size = |total: Option<u64>| total.is_some_and(|total| total != file.size_bytes);
        let start = match response.status() {
            StatusCode::PARTIAL_CONTENT => match content_range(response.headers()) {
                Some((_, total)) if wrong_size(total) => return Ok(different_file()),
                Some((first, _)) if first == have => have,
                _ => {
                    return Ok(Attempt::StartOver(AppError::model(format!(
                        "{safe_url} did not resume where the download stopped"
                    ))));
                }
            },
            StatusCode::OK if wrong_size(content_length(response.headers())) => {
                return Ok(different_file());
            }
            StatusCode::OK => 0,
            StatusCode::RANGE_NOT_SATISFIABLE => {
                return Ok(Attempt::StartOver(AppError::model(format!(
                    "{safe_url} could not resume '{}'",
                    file.path
                ))));
            }
            status @ (StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT) => {
                return Ok(Attempt::Broken(AppError::timeout(format!(
                    "{safe_url} answered {status}"
                ))));
            }
            status @ StatusCode::TOO_MANY_REQUESTS => {
                return Ok(Attempt::Broken(AppError::rate_limited(format!(
                    "{safe_url} answered {status}"
                ))));
            }
            status @ (StatusCode::NOT_FOUND | StatusCode::GONE) => {
                return Ok(Attempt::Unusable(AppError::not_found(format!(
                    "{safe_url} answered {status}"
                ))));
            }
            status if status.is_server_error() => {
                return Ok(Attempt::Broken(
                    AppError::model(format!("{safe_url} answered {status}")).with_retryable(true),
                ));
            }
            status => {
                return Ok(Attempt::Unusable(AppError::model(format!(
                    "{safe_url} answered {status}"
                ))));
            }
        };
        self.write_body(response, target, start, report, cancel)
    }

    fn write_body(
        &self,
        mut response: HttpResponse,
        target: Target<'_>,
        start: u64,
        report: &mut Report<'_>,
        cancel: &CancelToken,
    ) -> AppResult<Attempt> {
        let Target { url, file, part } = target;
        let safe_url = redact_url(url);
        let mut out = if start == 0 {
            File::create(part).map_err(|err| storage(part, "create", err))?
        } else {
            OpenOptions::new()
                .append(true)
                .open(part)
                .map_err(|err| storage(part, "open", err))?
        };
        let mut written = start;
        report(InstallPhase::Downloading, written);
        let mut buffer = vec![0u8; self.tuning.buffer_bytes];
        let outcome = loop {
            if cancel.is_cancelled() {
                break Err(cancelled());
            }
            let read = match response.read(&mut buffer) {
                Ok(read) => read,
                Err(_) if cancel.is_cancelled() => break Err(cancelled()),
                Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                    break Ok(Attempt::Broken(AppError::timeout(format!(
                        "the download from {safe_url} timed out: {err}"
                    ))));
                }
                Err(err) => {
                    break Ok(Attempt::Broken(
                        AppError::network(format!("the download from {safe_url} broke off: {err}"))
                            .with_retryable(true),
                    ));
                }
            };
            if read == 0 {
                break Ok(if written < file.size_bytes {
                    Attempt::Broken(
                        AppError::network(format!(
                            "the download from {safe_url} ended early at {written} of {} bytes",
                            file.size_bytes
                        ))
                        .with_retryable(true),
                    )
                } else {
                    Attempt::Complete
                });
            }
            let take = usize::try_from(file.size_bytes.saturating_sub(written))
                .map_or(read, |left| read.min(left));
            out.write_all(&buffer[..take])
                .map_err(|err| storage(part, "write", err))?;
            written += take as u64;
            report(InstallPhase::Downloading, written);
            if written >= file.size_bytes {
                break Ok(Attempt::Complete);
            }
        };
        out.flush().map_err(|err| storage(part, "write", err))?;
        out.sync_all().map_err(|err| storage(part, "save", err))?;
        outcome
    }
}
