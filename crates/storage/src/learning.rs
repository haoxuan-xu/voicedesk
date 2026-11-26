use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::LearningStore;
use dictation_types::{
    AppError, AppResult, CandidateId, HistoryId, Language, LearningCandidate, LearningObservation,
    LearningSource, LearningStatus,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::schema::migrate_steps;

const MS_PER_DAY: u64 = 86_400_000;

const STEPS: &[&str] = &["CREATE TABLE learning_candidates (
        id TEXT PRIMARY KEY,
        misheard_key TEXT NOT NULL,
        misheard TEXT NOT NULL,
        canonical_key TEXT NOT NULL,
        canonical TEXT NOT NULL,
        language TEXT,
        source TEXT NOT NULL,
        count INTEGER NOT NULL,
        distinct_days INTEGER NOT NULL,
        first_seen_ms INTEGER NOT NULL,
        last_seen_ms INTEGER NOT NULL,
        history_id TEXT,
        status TEXT NOT NULL,
        UNIQUE(misheard_key, canonical)
    );
    CREATE INDEX learning_by_status ON learning_candidates (status, last_seen_ms DESC);
    CREATE INDEX learning_by_canonical ON learning_candidates (canonical_key, status);"];

const COLUMNS: &str = "id, misheard, canonical, language, source, count, distinct_days, \
                       first_seen_ms, last_seen_ms, history_id, status";

/// Local vocabulary learning observations in one database file, opened once and used from any
/// thread.
pub struct LearningFile {
    connection: Mutex<Connection>,
}

fn failed(err: rusqlite::Error) -> AppError {
    AppError::storage(format!(
        "the learning store could not be read or written: {err}"
    ))
}

fn stored_u64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn stored_u32(value: u32) -> i64 {
    i64::from(value)
}

fn read_u64(row: &Row<'_>, column: &str) -> rusqlite::Result<u64> {
    Ok(u64::try_from(row.get::<_, i64>(column)?).unwrap_or(0))
}

fn read_u32(row: &Row<'_>, column: &str) -> rusqlite::Result<u32> {
    Ok(u32::try_from(row.get::<_, i64>(column)?).unwrap_or(0))
}

fn fold_key(text: &str) -> String {
    text.trim()
        .chars()
        .map(|ch| if ch == '\u{0130}' { 'i' } else { ch })
        .collect::<String>()
        .to_lowercase()
        .to_uppercase()
        .to_lowercase()
}

fn day_bucket(timestamp_ms: u64) -> u64 {
    timestamp_ms / MS_PER_DAY
}

fn next_candidate_id() -> CandidateId {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    CandidateId::new(format!("cand-{millis}-{seq}"))
}

fn parse_column<T>(value: &str) -> rusqlite::Result<T>
where
    T: std::str::FromStr<Err = AppError>,
{
    value.parse::<T>().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            err.message.into(),
        )
    })
}

fn read_candidate(row: &Row<'_>) -> rusqlite::Result<LearningCandidate> {
    let language: Option<String> = row.get("language")?;
    let source: String = row.get("source")?;
    let status: String = row.get("status")?;
    let history_id: Option<String> = row.get("history_id")?;
    Ok(LearningCandidate {
        id: CandidateId::new(row.get::<_, String>("id")?),
        misheard: row.get("misheard")?,
        canonical: row.get("canonical")?,
        language: language
            .as_deref()
            .map(parse_column::<Language>)
            .transpose()?,
        source: parse_column::<LearningSource>(&source)?,
        count: read_u32(row, "count")?,
        distinct_days: read_u32(row, "distinct_days")?,
        first_seen_ms: read_u64(row, "first_seen_ms")?,
        last_seen_ms: read_u64(row, "last_seen_ms")?,
        history_id: history_id.map(HistoryId::new),
        status: parse_column::<LearningStatus>(&status)?,
    })
}

fn status_for_thresholds(
    count: u32,
    distinct_days: u32,
    min_occurrences: u32,
    min_distinct_days: u32,
) -> LearningStatus {
    if count >= min_occurrences && distinct_days >= min_distinct_days {
        LearningStatus::Pending
    } else {
        LearningStatus::Observing
    }
}

fn merge_source(existing: LearningSource, incoming: LearningSource) -> LearningSource {
    if existing == LearningSource::HistoryEdit || incoming == LearningSource::HistoryEdit {
        LearningSource::HistoryEdit
    } else {
        LearningSource::LlmCorrection
    }
}

impl LearningFile {
    /// Opens the file at `path`, creating it and its folder when missing, and brings it to the
    /// latest version.
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(|err| {
                AppError::storage(format!(
                    "the folder for the learning store cannot be made: {err}"
                ))
            })?;
        }
        let mut connection = Connection::open(path).map_err(failed)?;
        migrate_steps(&mut connection, STEPS).map_err(failed)?;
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

impl LearningStore for LearningFile {
    fn record_observation(&self, observation: LearningObservation) -> AppResult<LearningCandidate> {
        observation.validate()?;
        let misheard = observation.misheard.trim().to_owned();
        let canonical = observation.canonical.trim().to_owned();
        let misheard_key = fold_key(&misheard);
        let canonical_key = fold_key(&canonical);

        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(failed)?;
        let existing: Option<LearningCandidate> = transaction
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM learning_candidates
                     WHERE misheard_key = ?1 AND canonical = ?2"
                ),
                params![misheard_key, canonical],
                read_candidate,
            )
            .optional()
            .map_err(failed)?;

        let candidate = match existing {
            Some(existing)
                if matches!(
                    existing.status,
                    LearningStatus::Rejected | LearningStatus::Accepted
                ) =>
            {
                return Ok(existing);
            }
            Some(existing) if existing.status == LearningStatus::Expired => {
                let status = status_for_thresholds(
                    observation.weight,
                    1,
                    observation.min_occurrences,
                    observation.min_distinct_days,
                );
                let updated = LearningCandidate {
                    id: existing.id,
                    misheard,
                    canonical,
                    language: observation.language.or(existing.language),
                    source: observation.source,
                    count: observation.weight,
                    distinct_days: 1,
                    first_seen_ms: observation.observed_at_ms,
                    last_seen_ms: observation.observed_at_ms,
                    history_id: observation.history_id.or(existing.history_id),
                    status,
                };
                transaction
                    .execute(
                        "UPDATE learning_candidates
                         SET misheard = ?1, language = ?2, source = ?3, count = ?4,
                             distinct_days = ?5, first_seen_ms = ?6, last_seen_ms = ?7,
                             history_id = ?8, status = ?9
                         WHERE id = ?10",
                        params![
                            updated.misheard,
                            updated.language.as_ref().map(Language::code),
                            updated.source.as_str(),
                            stored_u32(updated.count),
                            stored_u32(updated.distinct_days),
                            stored_u64(updated.first_seen_ms),
                            stored_u64(updated.last_seen_ms),
                            updated.history_id.as_ref().map(HistoryId::as_str),
                            updated.status.as_str(),
                            updated.id.as_str(),
                        ],
                    )
                    .map_err(failed)?;
                updated
            }
            Some(existing) => {
                let new_count = existing.count.saturating_add(observation.weight);
                let new_day = day_bucket(observation.observed_at_ms)
                    > day_bucket(existing.last_seen_ms)
                    || day_bucket(observation.observed_at_ms) < day_bucket(existing.first_seen_ms);
                let new_distinct_days = existing.distinct_days.saturating_add(u32::from(new_day));
                let new_source = merge_source(existing.source, observation.source);
                let new_status = if existing.status == LearningStatus::Pending {
                    LearningStatus::Pending
                } else {
                    status_for_thresholds(
                        new_count,
                        new_distinct_days,
                        observation.min_occurrences,
                        observation.min_distinct_days,
                    )
                };
                let updated = LearningCandidate {
                    id: existing.id,
                    misheard,
                    canonical,
                    language: observation.language.or(existing.language),
                    source: new_source,
                    count: new_count,
                    distinct_days: new_distinct_days,
                    first_seen_ms: existing.first_seen_ms.min(observation.observed_at_ms),
                    last_seen_ms: existing.last_seen_ms.max(observation.observed_at_ms),
                    history_id: observation.history_id.or(existing.history_id),
                    status: new_status,
                };
                transaction
                    .execute(
                        "UPDATE learning_candidates
                         SET misheard = ?1, language = ?2, source = ?3, count = ?4,
                             distinct_days = ?5, first_seen_ms = ?6, last_seen_ms = ?7,
                             history_id = ?8, status = ?9
                         WHERE id = ?10",
                        params![
                            updated.misheard,
                            updated.language.as_ref().map(Language::code),
                            updated.source.as_str(),
                            stored_u32(updated.count),
                            stored_u32(updated.distinct_days),
                            stored_u64(updated.first_seen_ms),
                            stored_u64(updated.last_seen_ms),
                            updated.history_id.as_ref().map(HistoryId::as_str),
                            updated.status.as_str(),
                            updated.id.as_str(),
                        ],
                    )
                    .map_err(failed)?;
                updated
            }
            None => {
                let status = status_for_thresholds(
                    observation.weight,
                    1,
                    observation.min_occurrences,
                    observation.min_distinct_days,
                );
                let created = LearningCandidate {
                    id: next_candidate_id(),
                    misheard,
                    canonical,
                    language: observation.language,
                    source: observation.source,
                    count: observation.weight,
                    distinct_days: 1,
                    first_seen_ms: observation.observed_at_ms,
                    last_seen_ms: observation.observed_at_ms,
                    history_id: observation.history_id,
                    status,
                };
                transaction
                    .execute(
                        "INSERT INTO learning_candidates
                         (id, misheard_key, misheard, canonical_key, canonical, language, source,
                          count, distinct_days, first_seen_ms, last_seen_ms, history_id, status)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            created.id.as_str(),
                            misheard_key,
                            created.misheard,
                            canonical_key,
                            created.canonical,
                            created.language.as_ref().map(Language::code),
                            created.source.as_str(),
                            stored_u32(created.count),
                            stored_u32(created.distinct_days),
                            stored_u64(created.first_seen_ms),
                            stored_u64(created.last_seen_ms),
                            created.history_id.as_ref().map(HistoryId::as_str),
                            created.status.as_str(),
                        ],
                    )
                    .map_err(failed)?;
                created
            }
        };

        transaction.commit().map_err(failed)?;
        Ok(candidate)
    }

    fn get(&self, id: &CandidateId) -> AppResult<Option<LearningCandidate>> {
        self.connection()
            .query_row(
                &format!("SELECT {COLUMNS} FROM learning_candidates WHERE id = ?1"),
                params![id.as_str()],
                read_candidate,
            )
            .optional()
            .map_err(failed)
    }

    fn list(&self, status: Option<LearningStatus>) -> AppResult<Vec<LearningCandidate>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(&format!(
                "SELECT {COLUMNS} FROM learning_candidates
                 WHERE (?1 IS NULL OR status = ?1)
                 ORDER BY last_seen_ms DESC, rowid DESC"
            ))
            .map_err(failed)?;
        let rows = statement
            .query_map(params![status.map(|s| s.as_str())], read_candidate)
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(failed)
    }

    fn count_all(&self) -> AppResult<usize> {
        self.connection()
            .query_row("SELECT COUNT(*) FROM learning_candidates", [], |row| {
                Ok(usize::try_from(row.get::<_, i64>(0)?).unwrap_or(0))
            })
            .map_err(failed)
    }

    fn set_status(&self, id: &CandidateId, status: LearningStatus) -> AppResult<bool> {
        let updated = self
            .connection()
            .execute(
                "UPDATE learning_candidates SET status = ?1 WHERE id = ?2",
                params![status.as_str(), id.as_str()],
            )
            .map_err(failed)?;
        Ok(updated > 0)
    }

    fn expire_pending(&self, cutoff_timestamp_ms: u64) -> AppResult<usize> {
        let expired = self
            .connection()
            .execute(
                "UPDATE learning_candidates
                 SET status = ?1
                 WHERE status IN (?2, ?3) AND last_seen_ms < ?4",
                params![
                    LearningStatus::Expired.as_str(),
                    LearningStatus::Pending.as_str(),
                    LearningStatus::Observing.as_str(),
                    stored_u64(cutoff_timestamp_ms),
                ],
            )
            .map_err(failed)?;
        Ok(expired)
    }

    fn remove_accepted_for_canonical(&self, canonical: &str) -> AppResult<usize> {
        let canonical_key = fold_key(canonical);
        let removed = self
            .connection()
            .execute(
                "DELETE FROM learning_candidates
                 WHERE canonical_key = ?1 AND status = ?2",
                params![canonical_key, LearningStatus::Accepted.as_str()],
            )
            .map_err(failed)?;
        Ok(removed)
    }

    fn remove_all_accepted(&self) -> AppResult<usize> {
        let removed = self
            .connection()
            .execute(
                "DELETE FROM learning_candidates WHERE status = ?1",
                params![LearningStatus::Accepted.as_str()],
            )
            .map_err(failed)?;
        Ok(removed)
    }

    fn clear(&self) -> AppResult<()> {
        self.connection()
            .execute("DELETE FROM learning_candidates", [])
            .map_err(failed)?;
        Ok(())
    }
}
