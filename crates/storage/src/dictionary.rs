use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use dictation_api::DictionaryStore;
use dictation_types::{
    AppError, AppResult, FillerWord, Language, ReplacementKind, ReplacementRule, RuleId, Term,
    TermId, TermKind, TermSource,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::schema::{DICTIONARY_STEPS, migrate_steps};

const TERM_COLUMNS: &str = "id, canonical, phonemes, kind, source, language, weight, enabled";
const RULE_COLUMNS: &str = "id, pattern, replacement, kind, enabled";

/// The personal dictionary in one database file, opened once and used from any thread.
pub struct DictionaryFile {
    connection: Mutex<Connection>,
}

fn failed(err: rusqlite::Error) -> AppError {
    AppError::storage(format!(
        "the dictionary could not be read or written: {err}"
    ))
}

fn stored_index(index: usize) -> i64 {
    i64::try_from(index).unwrap_or(i64::MAX)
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

fn read_term(row: &Row<'_>) -> rusqlite::Result<Term> {
    let kind: String = row.get("kind")?;
    let source: String = row.get("source")?;
    let language: Option<String> = row.get("language")?;
    let weight: Option<f64> = row.get("weight")?;
    let enabled: i64 = row.get("enabled")?;
    Ok(Term {
        id: TermId::new(row.get::<_, String>("id")?),
        canonical: row.get("canonical")?,
        aliases: Vec::new(),
        phonemes: row.get("phonemes")?,
        kind: parse_column::<TermKind>(&kind)?,
        source: parse_column::<TermSource>(&source)?,
        language: language
            .as_deref()
            .map(parse_column::<Language>)
            .transpose()?,
        weight: weight.map(|value| value as f32),
        enabled: enabled != 0,
    })
}

fn read_rule(row: &Row<'_>) -> rusqlite::Result<ReplacementRule> {
    let kind: String = row.get("kind")?;
    let enabled: i64 = row.get("enabled")?;
    Ok(ReplacementRule {
        id: RuleId::new(row.get::<_, String>("id")?),
        pattern: row.get("pattern")?,
        replacement: row.get("replacement")?,
        kind: parse_column::<ReplacementKind>(&kind)?,
        enabled: enabled != 0,
    })
}

fn upsert_term_in(transaction: &Transaction<'_>, term: &Term) -> AppResult<()> {
    if term.id.is_empty() {
        return Err(AppError::validation("term ID must not be empty"));
    }
    if term.canonical.trim().is_empty() {
        return Err(AppError::validation("term text must not be empty"));
    }
    let language = term.language.as_ref().map(Language::code);
    let weight = term
        .weight
        .filter(|value| !value.is_nan())
        .map(|value| f64::from(value.max(0.0)));
    transaction
        .execute(
            &format!(
                "INSERT INTO terms ({TERM_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                     canonical = excluded.canonical,
                     phonemes = excluded.phonemes,
                     kind = excluded.kind,
                     source = excluded.source,
                     language = excluded.language,
                     weight = excluded.weight,
                     enabled = excluded.enabled"
            ),
            params![
                term.id.as_str(),
                term.canonical,
                term.phonemes,
                term.kind.as_str(),
                term.source.as_str(),
                language,
                weight,
                i64::from(term.enabled),
            ],
        )
        .map_err(failed)?;
    transaction
        .execute(
            "DELETE FROM term_aliases WHERE term_id = ?1",
            params![term.id.as_str()],
        )
        .map_err(failed)?;
    for (position, alias) in term
        .aliases
        .iter()
        .filter(|alias| !alias.trim().is_empty())
        .enumerate()
    {
        transaction
            .execute(
                "INSERT INTO term_aliases (term_id, position, alias) VALUES (?1, ?2, ?3)",
                params![term.id.as_str(), stored_index(position), alias],
            )
            .map_err(failed)?;
    }
    Ok(())
}

impl DictionaryFile {
    /// Opens the file at `path`, creating it and its folder when missing, and brings it to the
    /// latest version.
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(|err| {
                AppError::storage(format!(
                    "the folder for the dictionary cannot be made: {err}"
                ))
            })?;
        }
        let mut connection = Connection::open(path).map_err(failed)?;
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(failed)?;
        migrate_steps(&mut connection, DICTIONARY_STEPS).map_err(failed)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `build` and inserts the returned terms if `migration_key` has not been recorded yet.
    /// The inserted terms and completion marker commit in one transaction so the migration runs at
    /// most once even if the dictionary is later cleared.
    pub fn migrate_terms_once<F>(&self, migration_key: &str, build: F) -> AppResult<usize>
    where
        F: FnOnce() -> AppResult<Vec<Term>>,
    {
        if migration_key.trim().is_empty() {
            return Err(AppError::validation("migration key must not be empty"));
        }
        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(failed)?;
        let already_done: Option<String> = transaction
            .query_row(
                "SELECT value FROM dictionary_meta WHERE key = ?1",
                params![migration_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        if already_done.is_some() {
            return Ok(0);
        }
        let terms = build()?;
        let count = terms.len();
        for term in &terms {
            upsert_term_in(&transaction, term)?;
        }
        transaction
            .execute(
                "INSERT INTO dictionary_meta (key, value) VALUES (?1, '1')",
                params![migration_key],
            )
            .map_err(failed)?;
        transaction.commit().map_err(failed)?;
        Ok(count)
    }

    /// Inserts or updates every term in `terms` within a single transaction so batch imports are
    /// atomic and do not leave partial writes on error.
    pub fn upsert_terms(&self, terms: &[Term]) -> AppResult<()> {
        if terms.is_empty() {
            return Ok(());
        }
        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(failed)?;
        for term in terms {
            upsert_term_in(&transaction, term)?;
        }
        transaction.commit().map_err(failed)
    }
}

impl DictionaryStore for DictionaryFile {
    fn upsert_term(&self, term: Term) -> AppResult<()> {
        self.upsert_terms(std::slice::from_ref(&term))
    }

    fn get_term(&self, id: &TermId) -> AppResult<Option<Term>> {
        let connection = self.connection();
        let Some(mut term) = connection
            .query_row(
                &format!("SELECT {TERM_COLUMNS} FROM terms WHERE id = ?1"),
                params![id.as_str()],
                read_term,
            )
            .optional()
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let mut statement = connection
            .prepare("SELECT alias FROM term_aliases WHERE term_id = ?1 ORDER BY position ASC")
            .map_err(failed)?;
        term.aliases = statement
            .query_map(params![id.as_str()], |row| row.get::<_, String>(0))
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        Ok(Some(term))
    }

    fn list_terms(&self) -> AppResult<Vec<Term>> {
        let connection = self.connection();
        let mut terms = connection
            .prepare(&format!(
                "SELECT {TERM_COLUMNS} FROM terms ORDER BY rowid DESC"
            ))
            .and_then(|mut statement| {
                statement
                    .query_map([], read_term)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        if terms.is_empty() {
            return Ok(terms);
        }
        let mut aliases_by_id: HashMap<String, Vec<String>> = HashMap::new();
        let mut statement = connection
            .prepare("SELECT term_id, alias FROM term_aliases ORDER BY term_id ASC, position ASC")
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(failed)?;
        for row in rows {
            let (term_id, alias) = row.map_err(failed)?;
            aliases_by_id.entry(term_id).or_default().push(alias);
        }
        for term in &mut terms {
            if let Some(aliases) = aliases_by_id.remove(term.id.as_str()) {
                term.aliases = aliases;
            }
        }
        Ok(terms)
    }

    fn remove_term(&self, id: &TermId) -> AppResult<bool> {
        let removed = self
            .connection()
            .execute("DELETE FROM terms WHERE id = ?1", params![id.as_str()])
            .map_err(failed)?;
        Ok(removed > 0)
    }

    fn clear_terms(&self) -> AppResult<()> {
        self.connection()
            .execute("DELETE FROM terms", [])
            .map_err(failed)?;
        Ok(())
    }

    fn upsert_rule(&self, rule: ReplacementRule) -> AppResult<()> {
        if rule.id.is_empty() {
            return Err(AppError::validation(
                "replacement rule ID must not be empty",
            ));
        }
        if rule.pattern.is_empty() {
            return Err(AppError::validation(
                "replacement rule pattern must not be empty",
            ));
        }
        self.connection()
            .execute(
                &format!(
                    "INSERT INTO replacement_rules ({RULE_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(id) DO UPDATE SET
                         pattern = excluded.pattern,
                         replacement = excluded.replacement,
                         kind = excluded.kind,
                         enabled = excluded.enabled"
                ),
                params![
                    rule.id.as_str(),
                    rule.pattern,
                    rule.replacement,
                    rule.kind.as_str(),
                    i64::from(rule.enabled),
                ],
            )
            .map_err(failed)?;
        Ok(())
    }

    fn list_rules(&self) -> AppResult<Vec<ReplacementRule>> {
        self.connection()
            .prepare(&format!(
                "SELECT {RULE_COLUMNS} FROM replacement_rules ORDER BY rowid DESC"
            ))
            .and_then(|mut statement| {
                statement
                    .query_map([], read_rule)?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)
    }

    fn remove_rule(&self, id: &RuleId) -> AppResult<bool> {
        let removed = self
            .connection()
            .execute(
                "DELETE FROM replacement_rules WHERE id = ?1",
                params![id.as_str()],
            )
            .map_err(failed)?;
        Ok(removed > 0)
    }

    fn add_filler_word(&self, word: FillerWord) -> AppResult<()> {
        if word.word.trim().is_empty() {
            return Err(AppError::validation("filler word must not be empty"));
        }
        let language = word.language.code();
        let mut connection = self.connection();
        let transaction = connection.transaction().map_err(failed)?;
        transaction
            .execute(
                "INSERT INTO filler_words (word, language, is_builtin)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(word, language) DO UPDATE SET
                     is_builtin = excluded.is_builtin",
                params![word.word, language, i64::from(word.is_builtin)],
            )
            .map_err(failed)?;
        transaction
            .execute(
                "DELETE FROM filler_ordinary_languages WHERE word = ?1 AND language = ?2",
                params![word.word, language],
            )
            .map_err(failed)?;
        for (position, ordinary) in word.ordinary_in.iter().enumerate() {
            transaction
                .execute(
                    "INSERT INTO filler_ordinary_languages (word, language, position, ordinary_language)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![word.word, language, stored_index(position), ordinary.code()],
                )
                .map_err(failed)?;
        }
        transaction.commit().map_err(failed)?;
        Ok(())
    }

    fn list_filler_words(&self) -> AppResult<Vec<FillerWord>> {
        let connection = self.connection();
        let mut words = connection
            .prepare("SELECT word, language, is_builtin FROM filler_words ORDER BY rowid ASC")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        let language: String = row.get("language")?;
                        let is_builtin: i64 = row.get("is_builtin")?;
                        Ok(FillerWord {
                            word: row.get("word")?,
                            language: parse_column::<Language>(&language)?,
                            ordinary_in: Vec::new(),
                            is_builtin: is_builtin != 0,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        if words.is_empty() {
            return Ok(words);
        }
        let mut ordinary_by_key: HashMap<(String, String), Vec<Language>> = HashMap::new();
        let mut statement = connection
            .prepare(
                "SELECT word, language, ordinary_language
                 FROM filler_ordinary_languages
                 ORDER BY word ASC, language ASC, position ASC",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                let ordinary: String = row.get("ordinary_language")?;
                Ok((
                    row.get::<_, String>("word")?,
                    row.get::<_, String>("language")?,
                    parse_column::<Language>(&ordinary)?,
                ))
            })
            .map_err(failed)?;
        for row in rows {
            let (word, language, ordinary) = row.map_err(failed)?;
            ordinary_by_key
                .entry((word, language))
                .or_default()
                .push(ordinary);
        }
        for entry in &mut words {
            if let Some(languages) =
                ordinary_by_key.remove(&(entry.word.clone(), entry.language.code()))
            {
                entry.ordinary_in = languages;
            }
        }
        Ok(words)
    }

    fn remove_filler_word(&self, word: &str, language: &Language) -> AppResult<bool> {
        let removed = self
            .connection()
            .execute(
                "DELETE FROM filler_words WHERE word = ?1 AND language = ?2",
                params![word, language.code()],
            )
            .map_err(failed)?;
        Ok(removed > 0)
    }
}
