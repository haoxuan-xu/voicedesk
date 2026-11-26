use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use dictation_api::HistoryStore;
use dictation_types::{
    AppError, AppResult, HistoryEntry, HistoryId, HistoryQuery, HistoryStats, Languages, ModeId,
    SkippedFallback, StageTiming, StageTimings, Transcript, TranscriptId,
};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::schema::migrate;

/// The history in one database file, opened once and used from any thread. An entry keeps its
/// text, languages, length, recording, delivery outcome, route metadata and stage timings; the
/// transcript's raw segments are not kept.
pub struct HistoryFile {
    connection: Mutex<Connection>,
}

const COLUMNS: &str = "id, transcript_id, created_at_ms, mode_id, raw_text, final_text, \
                       languages, audio_duration_ms, audio_path, character_count, inserted, \
                       engine, model, used_fallback, primary_failure_kind, skipped_fallbacks, \
                       insert_method, stage_timings";

#[derive(Serialize, Deserialize)]
struct StoredSkippedFallback {
    engine: String,
    reason: String,
}

fn serialize_skipped_fallbacks(skipped: &[SkippedFallback]) -> AppResult<Option<String>> {
    if skipped.is_empty() {
        return Ok(None);
    }
    let stored: Vec<StoredSkippedFallback> = skipped
        .iter()
        .map(|entry| StoredSkippedFallback {
            engine: entry.engine.clone(),
            reason: entry.reason.clone(),
        })
        .collect();
    serde_json::to_string(&stored).map(Some).map_err(|err| {
        AppError::storage(format!("skipped fallbacks could not be serialized: {err}"))
    })
}

fn deserialize_skipped_fallbacks(raw: Option<String>) -> rusqlite::Result<Vec<SkippedFallback>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let parsed: Vec<StoredSkippedFallback> = serde_json::from_str(&raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(parsed
        .into_iter()
        .map(|entry| SkippedFallback {
            engine: entry.engine,
            reason: entry.reason,
        })
        .collect())
}

#[derive(Serialize, Deserialize)]
struct StoredStageTiming {
    stage: String,
    ms: u64,
}

#[derive(Serialize, Deserialize)]
struct StoredStageTimings {
    stages: Vec<StoredStageTiming>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    total_ms: Option<u64>,
}

fn serialize_stage_timings(timings: &StageTimings) -> AppResult<Option<String>> {
    if timings.stages.is_empty() && timings.total_ms.is_none() {
        return Ok(None);
    }
    let stored = StoredStageTimings {
        stages: timings
            .stages
            .iter()
            .map(|timing| StoredStageTiming {
                stage: timing.stage.clone(),
                ms: timing.ms,
            })
            .collect(),
        total_ms: timings.total_ms,
    };
    serde_json::to_string(&stored)
        .map(Some)
        .map_err(|err| AppError::storage(format!("stage timings could not be serialized: {err}")))
}

fn deserialize_stage_timings(raw: Option<String>) -> rusqlite::Result<StageTimings> {
    let Some(raw) = raw else {
        return Ok(StageTimings::default());
    };
    let parsed: StoredStageTimings = serde_json::from_str(&raw).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(StageTimings {
        stages: parsed
            .stages
            .into_iter()
            .map(|timing| StageTiming {
                stage: timing.stage,
                ms: timing.ms,
            })
            .collect(),
        total_ms: parsed.total_ms,
    })
}

/// The database keeps integers signed.
fn stored(value: impl TryInto<i64>) -> i64 {
    value.try_into().unwrap_or(i64::MAX)
}

fn read_count(row: &Row<'_>, column: &str) -> rusqlite::Result<u64> {
    Ok(u64::try_from(row.get::<_, i64>(column)?).unwrap_or(0))
}

fn failed(err: rusqlite::Error) -> AppError {
    AppError::storage(format!("the history could not be read or written: {err}"))
}

/// Letter case set aside in every script, for searching.
fn folded(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// `text` matched anywhere by `LIKE`, its own `%`, `_` and `\` taken literally.
fn like_pattern(text: &str) -> String {
    let mut pattern = String::from("%");
    for ch in folded(text).chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

impl HistoryFile {
    /// Opens the file at `path`, creating it and its folder when missing, and brings it to the
    /// latest version.
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(|err| {
                AppError::storage(format!("the folder for the history cannot be made: {err}"))
            })?;
        }
        let mut connection = Connection::open(path).map_err(failed)?;
        connection
            .create_scalar_function(
                "folded",
                1,
                FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
                |context| Ok(context.get::<Option<String>>(0)?.map(|text| folded(&text))),
            )
            .map_err(failed)?;
        migrate(&mut connection).map_err(failed)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn entry(row: &Row<'_>) -> rusqlite::Result<HistoryEntry> {
    let languages: String = row.get("languages")?;
    let languages = Languages::parse(&languages).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            err.message.into(),
        )
    })?;
    let mut transcript = Transcript::new(
        TranscriptId::new(row.get::<_, String>("transcript_id")?),
        row.get::<_, String>("raw_text")?,
        languages,
    );
    transcript.final_text = row.get("final_text")?;
    transcript.audio_duration_ms = read_count(row, "audio_duration_ms")?;
    transcript.timings = deserialize_stage_timings(row.get("stage_timings")?)?;
    Ok(HistoryEntry {
        id: HistoryId::new(row.get::<_, String>("id")?),
        transcript,
        mode_id: ModeId::new(row.get::<_, String>("mode_id")?),
        created_at_ms: read_count(row, "created_at_ms")?,
        audio_path: row.get("audio_path")?,
        character_count: usize::try_from(read_count(row, "character_count")?).unwrap_or(usize::MAX),
        inserted: row.get::<_, i64>("inserted")? != 0,
        engine: row.get("engine")?,
        model: row.get("model")?,
        used_fallback: row.get::<_, Option<i64>>("used_fallback")?.map(|v| v != 0),
        primary_failure_kind: row.get("primary_failure_kind")?,
        skipped_fallbacks: deserialize_skipped_fallbacks(row.get("skipped_fallbacks")?)?,
        insert_method: row.get("insert_method")?,
    })
}

/// Deletes the recordings at `paths`; one already gone is fine.
fn remove_recordings(paths: impl IntoIterator<Item = String>) -> AppResult<()> {
    for path in paths {
        match fs::remove_file(&path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                return Err(AppError::storage(format!(
                    "the recording {path} cannot be deleted: {err}"
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

impl HistoryStore for HistoryFile {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        let transcript = &entry.transcript;
        let skipped_fallbacks = serialize_skipped_fallbacks(&entry.skipped_fallbacks)?;
        let stage_timings = serialize_stage_timings(&transcript.timings)?;
        self.connection()
            .execute(
                &format!(
                    "INSERT OR REPLACE INTO history ({COLUMNS}) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
                ),
                params![
                    entry.id.as_str(),
                    transcript.id.as_str(),
                    stored(entry.created_at_ms),
                    entry.mode_id.as_str(),
                    transcript.raw_text,
                    transcript.final_text,
                    transcript.languages.code(),
                    stored(transcript.audio_duration_ms),
                    entry.audio_path,
                    stored(entry.character_count),
                    i64::from(entry.inserted),
                    entry.engine,
                    entry.model,
                    entry.used_fallback.map(i64::from),
                    entry.primary_failure_kind,
                    skipped_fallbacks,
                    entry.insert_method,
                    stage_timings,
                ],
            )
            .map_err(failed)?;
        Ok(())
    }

    fn get(&self, id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        self.connection()
            .query_row(
                &format!("SELECT {COLUMNS} FROM history WHERE id = ?1"),
                params![id.as_str()],
                entry,
            )
            .optional()
            .map_err(failed)
    }

    fn update_final_text(
        &self,
        id: &HistoryId,
        final_text: &str,
    ) -> AppResult<Option<HistoryEntry>> {
        let trimmed = final_text.trim();
        if trimmed.is_empty() {
            return Err(AppError::validation("history text must not be empty"));
        }
        let character_count = trimmed.chars().count();
        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(failed)?;
        let updated = transaction
            .execute(
                "UPDATE history SET final_text = ?1, character_count = ?2 WHERE id = ?3",
                params![trimmed, stored(character_count), id.as_str()],
            )
            .map_err(failed)?;
        if updated == 0 {
            return Ok(None);
        }
        let row = transaction
            .query_row(
                &format!("SELECT {COLUMNS} FROM history WHERE id = ?1"),
                params![id.as_str()],
                entry,
            )
            .optional()
            .map_err(failed)?;
        transaction.commit().map_err(failed)?;
        Ok(row)
    }

    fn search(&self, query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        let pattern = query.search_text.as_deref().map(like_pattern);
        let connection = self.connection();
        let mut statement = connection
            .prepare(&format!(
                "SELECT {COLUMNS} FROM history
                 WHERE (?1 IS NULL OR folded(raw_text) LIKE ?1 ESCAPE '\\'
                        OR folded(final_text) LIKE ?1 ESCAPE '\\')
                   AND (?2 IS NULL OR mode_id = ?2)
                 ORDER BY created_at_ms DESC, id DESC
                 LIMIT ?3 OFFSET ?4"
            ))
            .map_err(failed)?;
        let limit = query.limit.map_or(-1, stored);
        let rows = statement
            .query_map(
                params![
                    pattern,
                    query.mode_id.as_ref().map(ModeId::as_str),
                    limit,
                    stored(query.offset.unwrap_or(0)),
                ],
                entry,
            )
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(failed)
    }

    fn delete(&self, id: &HistoryId) -> AppResult<bool> {
        let connection = self.connection();
        let recording: Option<Option<String>> = connection
            .query_row(
                "SELECT audio_path FROM history WHERE id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let Some(recording) = recording else {
            return Ok(false);
        };
        connection
            .execute("DELETE FROM history WHERE id = ?1", params![id.as_str()])
            .map_err(failed)?;
        remove_recordings(recording)?;
        Ok(true)
    }

    fn clear(&self) -> AppResult<()> {
        let connection = self.connection();
        let recordings = connection
            .prepare("SELECT audio_path FROM history WHERE audio_path IS NOT NULL")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        connection
            .execute("DELETE FROM history", [])
            .map_err(failed)?;
        remove_recordings(recordings)
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        self.connection()
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(audio_duration_ms), 0),
                        COALESCE(SUM(character_count), 0)
                 FROM history",
                [],
                |row| {
                    Ok(HistoryStats {
                        total_entries: usize::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                        total_audio_duration_ms: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                        total_characters: usize::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    })
                },
            )
            .map_err(failed)
    }

    fn prune_expired_audio(&self, cutoff_timestamp_ms: u64) -> AppResult<usize> {
        let connection = self.connection();
        let recordings = connection
            .prepare(
                "SELECT audio_path FROM history
                 WHERE audio_path IS NOT NULL AND created_at_ms < ?1",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![stored(cutoff_timestamp_ms)], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        connection
            .execute(
                "UPDATE history SET audio_path = NULL
                 WHERE audio_path IS NOT NULL AND created_at_ms < ?1",
                params![stored(cutoff_timestamp_ms)],
            )
            .map_err(failed)?;
        let dropped = recordings.len();
        remove_recordings(recordings)?;
        Ok(dropped)
    }

    fn prune_expired_entries(&self, cutoff_timestamp_ms: u64) -> AppResult<usize> {
        let connection = self.connection();
        let recordings = connection
            .prepare(
                "SELECT audio_path FROM history
                 WHERE audio_path IS NOT NULL AND created_at_ms < ?1",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![stored(cutoff_timestamp_ms)], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        let deleted = connection
            .execute(
                "DELETE FROM history WHERE created_at_ms < ?1",
                params![stored(cutoff_timestamp_ms)],
            )
            .map_err(failed)?;
        remove_recordings(recordings)?;
        Ok(deleted)
    }
}
