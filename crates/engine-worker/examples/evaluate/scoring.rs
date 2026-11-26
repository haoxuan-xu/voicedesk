use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use asr_local::error_rate::{ErrorCount, character_errors, word_errors};
use dictation_types::{AppError, AppResult};

/// Third field of a details line for a failed recording; the last field then says why.
pub const FAILED: &str = "failed";

#[derive(Default)]
pub struct Tally {
    pub recordings: usize,
    /// Not included in the counts.
    pub failed: usize,
    /// Recognised as nothing, speech detection having heard no one.
    pub unheard: usize,
    pub words: ErrorCount,
    pub characters: ErrorCount,
    pub audio_secs: f32,
    pub took_secs: f32,
}

/// Clamped at 0 even when the model inserted more than was said.
fn correct(count: &ErrorCount) -> String {
    count.rate().map_or_else(
        || "-".to_owned(),
        |rate| format!("{:.1}%", (1.0 - rate).max(0.0) * 100.0),
    )
}

pub fn print_table(tallies: &BTreeMap<String, Tally>) {
    println!(
        "language  recordings  failed  unheard  correct words  correct characters  audio (s)  speed"
    );
    for (language, tally) in tallies {
        println!(
            "{language:<8}  {:>10}  {:>6}  {:>7}  {:>13}  {:>18}  {:>9.0}  {:>4.1}x",
            tally.recordings,
            tally.failed,
            tally.unheard,
            correct(&tally.words),
            correct(&tally.characters),
            tally.audio_secs,
            tally.audio_secs / tally.took_secs.max(f32::EPSILON),
        );
    }
}

/// Useful when the scoring method has changed.
pub fn rescore(listing: &Path) -> AppResult<()> {
    let text = fs::read_to_string(listing)
        .map_err(|err| AppError::storage(format!("{}: {err}", listing.display())))?;
    let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
    let mut skipped = 0;
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [language, _, outcome, said, heard] = fields[..] else {
            skipped += 1;
            continue;
        };
        let tally = tallies.entry(language.to_owned()).or_default();
        if outcome == FAILED {
            tally.failed += 1;
            continue;
        }
        tally.recordings += 1;
        tally.words = tally.words.plus(&word_errors(said, heard));
        tally.characters = tally.characters.plus(&character_errors(said, heard));
    }
    print_table(&tallies);
    if skipped > 0 {
        println!("{skipped} lines of the listing are not well formed and were not scored");
    }
    Ok(())
}
