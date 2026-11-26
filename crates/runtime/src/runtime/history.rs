use std::fs;
use std::path::{Path, PathBuf};

use audio::{EncodingTuning, STAGING_PREFIX, STAGING_SUFFIX, encode_audio, recover_staged_wav};
use dictation_api::{Clock, HistoryStore};
use dictation_types::{
    AppError, AppResult, AudioChunk, AudioFormat, HistoryEntry, HistoryId, Languages, ModeId,
    Transcript, TranscriptId,
};

use super::trace::DictationTrace;
use crate::clock::MS_PER_SECOND;

/// Shared with the pipeline completion listener so recording persistence follows the latest
/// settings without rebuilding the pipeline.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RecordingPolicy {
    pub(super) history_enabled: bool,
    pub(super) retention_days: Option<u32>,
    pub(super) audio_format: Option<AudioFormat>,
}

impl RecordingPolicy {
    pub(super) fn format_to_save(self) -> Option<AudioFormat> {
        if !self.history_enabled || self.retention_days == Some(0) {
            None
        } else {
            self.audio_format
        }
    }
}

/// Plain dictation when no mode was active.
const DICTATION_MODE: &str = "dictation";

/// Keeps a dictation or mode run in history along with its encoded recording when retention and
/// configuration call for it, returning the assigned history ID. Failed runs with no recognised
/// text are also kept whenever captured audio is preserved so the user can re-transcribe later.
#[allow(clippy::too_many_arguments)]
pub(super) fn keep(
    history: &dyn HistoryStore,
    clock: &dyn Clock,
    transcript: &Transcript,
    mode_id: Option<ModeId>,
    inserted: bool,
    trace: Option<&DictationTrace>,
    recorded_audio: Option<&AudioChunk>,
    recordings_dir: Option<&Path>,
    policy: RecordingPolicy,
    encoding: &EncodingTuning,
) -> AppResult<Option<HistoryId>> {
    let has_text = !transcript.effective_text().is_empty();
    let has_audio = recorded_audio.is_some_and(|chunk| !chunk.samples.is_empty());
    if !policy.history_enabled || (!has_text && (inserted || !has_audio)) {
        return Ok(None);
    }
    let now = clock.now_ms();
    let id = HistoryId::new(format!("{now}-{}", transcript.id.as_str()));
    let mut entry = HistoryEntry::new(
        id.clone(),
        transcript.clone(),
        mode_id.unwrap_or_else(|| ModeId::new(DICTATION_MODE)),
        now,
    )
    .with_inserted(inserted);
    if let Some(trace) = trace {
        entry = trace.apply_to(entry);
    }

    let saved = match (
        recorded_audio.filter(|chunk| !chunk.samples.is_empty()),
        recordings_dir,
        policy.format_to_save(),
    ) {
        (Some(chunk), Some(dir), Some(format)) => {
            match write_recording(dir, &id, chunk, format, encoding) {
                Ok((path, path_text)) => Some((path, path_text)),
                Err(audio_error) => {
                    if has_text {
                        history.append(entry)?;
                    }
                    return Err(audio_error);
                }
            }
        }
        _ => None,
    };

    match saved {
        Some((path, path_text)) => {
            if let Err(error) = history.append(entry.with_audio_path(path_text)) {
                let _ = fs::remove_file(&path);
                return Err(error);
            }
            Ok(Some(id))
        }
        None if has_text => {
            history.append(entry)?;
            Ok(Some(id))
        }
        None => Ok(None),
    }
}

/// Scans `recordings_dir` for leftover crash-recovery `.wav.part` staging files from an abnormal
/// exit, promotes any non-empty recording into a recoverable history entry, and deletes processed
/// or empty staging files.
pub(super) fn recover_interrupted_recordings(
    history: &dyn HistoryStore,
    recordings_dir: &Path,
    clock: &dyn Clock,
    policy: RecordingPolicy,
    encoding: &EncodingTuning,
    languages: &Languages,
) -> AppResult<usize> {
    let entries = match fs::read_dir(recordings_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => {
            return Err(AppError::storage(format!(
                "the recordings directory could not be read for recovery: {err}"
            )));
        }
    };
    let mut recovered = 0usize;
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(STAGING_PREFIX) || !name.ends_with(STAGING_SUFFIX) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        match recover_staged_wav(&path) {
            Ok(Some(chunk)) => {
                let duration_ms = chunk.samples.len() as u64 * MS_PER_SECOND
                    / u64::from(chunk.sample_rate_hz.max(1));
                let mut transcript = Transcript::new(
                    TranscriptId::new(format!("recovered-{}", recovered + 1)),
                    String::new(),
                    languages.clone(),
                );
                transcript.audio_duration_ms = duration_ms;
                let trace = DictationTrace {
                    engine: None,
                    model: None,
                    used_fallback: false,
                    primary_failure_kind: Some("interrupted".to_owned()),
                    skipped_fallbacks: Vec::new(),
                    insert_method: "failed".to_owned(),
                };
                match keep(
                    history,
                    clock,
                    &transcript,
                    None,
                    false,
                    Some(&trace),
                    Some(&chunk),
                    Some(recordings_dir),
                    policy,
                    encoding,
                ) {
                    Ok(Some(_)) => {
                        let _ = fs::remove_file(&path);
                        recovered += 1;
                    }
                    Ok(None) => {
                        let _ = fs::remove_file(&path);
                    }
                    Err(error) => {
                        log::warn!(
                            target: "runtime",
                            "Could not recover interrupted recording {}: {error}",
                            path.display()
                        );
                    }
                }
            }
            Ok(None) => {
                let _ = fs::remove_file(&path);
            }
            Err(error) => {
                log::warn!(
                    target: "runtime",
                    "Could not read interrupted recording {} (kind={}): {error}",
                    path.display(),
                    error.kind.code()
                );
                if error.kind == dictation_types::ErrorKind::AudioDevice {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
    Ok(recovered)
}

pub(super) fn safe_stem(id: &HistoryId) -> String {
    id.as_str()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn write_recording(
    dir: &Path,
    id: &HistoryId,
    chunk: &AudioChunk,
    format: AudioFormat,
    encoding: &EncodingTuning,
) -> AppResult<(PathBuf, String)> {
    fs::create_dir_all(dir).map_err(|err| {
        AppError::storage(format!("the folder for recordings cannot be made: {err}"))
    })?;
    let bytes = encode_audio(chunk, format, encoding)?;
    let stem = safe_stem(id);
    let final_path = dir.join(format!("{stem}.{}", format.extension()));
    let path_text = final_path
        .to_str()
        .ok_or_else(|| AppError::storage("the recording path is not valid UTF-8"))?
        .to_owned();
    let temp_path = dir.join(format!("{stem}.{}.tmp", format.extension()));
    fs::write(&temp_path, &bytes).map_err(|err| {
        let _ = fs::remove_file(&temp_path);
        AppError::storage(format!("the recording could not be saved: {err}"))
    })?;
    if let Err(err) = fs::rename(&temp_path, &final_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(AppError::storage(format!(
            "the recording could not be saved: {err}"
        )));
    }
    Ok((final_path, path_text))
}
