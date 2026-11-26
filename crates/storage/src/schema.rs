use rusqlite::Connection;

/// Each step brings a database one version further; a new step only ever adds, so files made
/// by an older version open as they were. The version reached is kept in `user_version`.
const STEPS: &[&str] = &[
    "CREATE TABLE history (
        id TEXT PRIMARY KEY,
        transcript_id TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL,
        mode_id TEXT NOT NULL,
        raw_text TEXT NOT NULL,
        final_text TEXT,
        languages TEXT NOT NULL,
        audio_duration_ms INTEGER NOT NULL,
        audio_path TEXT,
        character_count INTEGER NOT NULL
    );
    CREATE INDEX history_by_time ON history (created_at_ms);",
    "ALTER TABLE history ADD COLUMN inserted INTEGER NOT NULL DEFAULT 1;",
    "ALTER TABLE history ADD COLUMN engine TEXT;
     ALTER TABLE history ADD COLUMN model TEXT;
     ALTER TABLE history ADD COLUMN used_fallback INTEGER;
     ALTER TABLE history ADD COLUMN primary_failure_kind TEXT;
     ALTER TABLE history ADD COLUMN skipped_fallbacks TEXT;
     ALTER TABLE history ADD COLUMN insert_method TEXT;
     ALTER TABLE history ADD COLUMN stage_timings TEXT;",
];

/// Each step brings the personal dictionary database one version further.
pub(crate) const DICTIONARY_STEPS: &[&str] = &["CREATE TABLE terms (
        id TEXT PRIMARY KEY,
        canonical TEXT NOT NULL,
        phonemes TEXT,
        kind TEXT NOT NULL,
        source TEXT NOT NULL,
        language TEXT,
        weight REAL,
        enabled INTEGER NOT NULL
    );
    CREATE TABLE term_aliases (
        term_id TEXT NOT NULL REFERENCES terms(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        alias TEXT NOT NULL,
        PRIMARY KEY (term_id, position)
    );
    CREATE TABLE replacement_rules (
        id TEXT PRIMARY KEY,
        pattern TEXT NOT NULL,
        replacement TEXT NOT NULL,
        kind TEXT NOT NULL,
        enabled INTEGER NOT NULL
    );
    CREATE TABLE filler_words (
        word TEXT NOT NULL,
        language TEXT NOT NULL,
        is_builtin INTEGER NOT NULL,
        PRIMARY KEY (word, language)
    );
    CREATE TABLE filler_ordinary_languages (
        word TEXT NOT NULL,
        language TEXT NOT NULL,
        position INTEGER NOT NULL,
        ordinary_language TEXT NOT NULL,
        PRIMARY KEY (word, language, position),
        FOREIGN KEY (word, language) REFERENCES filler_words(word, language) ON DELETE CASCADE
    );
    CREATE TABLE dictionary_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );"];

/// Takes the database to the latest version; running it again changes nothing.
pub(crate) fn migrate(connection: &mut Connection) -> rusqlite::Result<()> {
    migrate_steps(connection, STEPS)
}

/// Applies every migration step past the database's `user_version`, one transaction per step.
pub(crate) fn migrate_steps(connection: &mut Connection, steps: &[&str]) -> rusqlite::Result<()> {
    let at: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let at = usize::try_from(at).unwrap_or(0);
    for (index, step) in steps.iter().enumerate().skip(at) {
        let transaction = connection.transaction()?;
        transaction.execute_batch(step)?;
        transaction.pragma_update(
            None,
            "user_version",
            i64::try_from(index + 1).unwrap_or(i64::MAX),
        )?;
        transaction.commit()?;
    }
    Ok(())
}
