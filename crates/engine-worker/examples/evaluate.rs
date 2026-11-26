//! Measures how well an installed model recognises a set of recordings whose text is known.
//!
//! ```text
//! cargo run --release -p engine-worker --features sherpa-onnx,llama-cpp --example evaluate -- \
//!     [--catalog <file>] [--worker <worker program>] [--tell-language yes|no] \
//!     [--cut at-pauses] [--gate speech] [--speech-threshold <0 to 1>] [--piece-ms <ms>] \
//!     [--details <file>] [--summary <file>] \
//!     <model id> <models folder> \
//!     <manifest.tsv> [language ...]
//! ```
//!
//! The manifest has one tab-separated recording per line: language (`fr+en` when the speaker
//! switches), file relative to the manifest, and the reference text. `--details <file>`
//! writes per-recording results; `evaluate --rescore <file>` rescores such a file.
//! `--summary <file>` writes a JSON summary with:
//! - `model`: model id
//! - `dataset`: dataset identifier derived from the manifest path (the parent folder name when
//!   the file is `manifest.tsv`, otherwise the file stem)
//! - `manifest`: manifest path as passed on the command line
//! - `tellLanguage`: whether the model was told the recording's language
//! - `languages`: map from language label to `{ recordings, failed, unheard, audioSecs,
//!   tookSecs, errorRates: { word, character } }`, where each error rate entry has
//!   `{ unit, errors, total, rate }` (`unit` is `"word"` or `"character"`, `rate` is `null`
//!   when `total` is 0)
//! - `waitAfterStopping`: `{ medianSecs, longestSecs, longestAudioSecs }`, or `null` when no
//!   recording was recognised
//!
//! Failed recordings are reported and skipped. `--gate speech` drops a recording in which speech
//! detection hears no one, as the application does, and counts those recordings;
//! `--speech-threshold` sets the detection threshold in place of the tuning file's.
//! `--piece-ms` gathers speech into pieces about that long, cut at pauses. The wait
//! after the speaker stops is the time to recognise one recording, as when nothing of it was
//! recognised ahead. Read word accuracy for languages written with
//! spaces, character accuracy for those without.

#[path = "evaluate/options.rs"]
mod options;
#[path = "evaluate/scoring.rs"]
mod scoring;
#[path = "evaluate/summary.rs"]
mod summary;
mod support;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use asr_local::error_rate::{character_errors, word_errors};
use dictation_types::{AppError, AppResult, AsrOptions, Languages, ModelId};
use options::Command;
use scoring::{FAILED, Tally, print_table, rescore};
use summary::{build_summary, print_waits, wait_summary, write_summary};
use support::Recogniser;

fn main() -> ExitCode {
    match evaluate(env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn evaluate(args: Vec<String>) -> AppResult<()> {
    let options = match options::parse(args)? {
        Command::Rescore(listing) => return rescore(&listing),
        Command::Run(options) => *options,
    };
    let mut recogniser = Recogniser::open(
        options.worker,
        options.catalog.as_deref(),
        &options.model_id,
        options.models_folder,
    )?;
    recogniser.at_pauses = options.at_pauses;
    recogniser.gated = options.gated;
    recogniser.piece_ms = options.piece_ms;
    if let Some(threshold) = options.speech_threshold {
        recogniser.detect_speech_above(threshold)?;
    }
    run(
        recogniser,
        options.tell_language,
        options.details.as_deref(),
        options.summary.as_deref(),
        &options.model_id,
        &options.manifest,
        &options.languages,
    )
}

fn run(
    mut recogniser: Recogniser,
    tell_language: bool,
    details: Option<&Path>,
    summary_path: Option<&Path>,
    id: &ModelId,
    manifest: &Path,
    only: &[String],
) -> AppResult<()> {
    recogniser.engine.load()?;
    let every_language = Languages::new(recogniser.model.supported_languages.clone())?;
    let listing = fs::read_to_string(manifest)
        .map_err(|err| AppError::storage(format!("{}: {err}", manifest.display())))?;
    let base = manifest.parent().unwrap_or_else(|| Path::new(""));

    let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
    let mut listing_out = String::new();
    let mut left_out: BTreeMap<String, usize> = BTreeMap::new();
    let mut waits: Vec<(f32, f32)> = Vec::new();
    for line in listing.lines().filter(|line| !line.trim().is_empty()) {
        let mut fields = line.splitn(3, '\t');
        let (Some(language), Some(file), Some(said)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err(AppError::validation(format!(
                "not a manifest line: '{line}'"
            )));
        };
        if !only.is_empty() && !only.iter().any(|wanted| wanted == language) {
            continue;
        }
        let flat = |text: &str| text.replace(['\t', '\n', '\r'], " ");
        let options = match Languages::parse(language) {
            Ok(_) if !tell_language => AsrOptions::new(every_language.clone()),
            Ok(languages) => AsrOptions::new(languages),
            Err(err) => {
                eprintln!("{file}: the manifest's language '{language}' cannot be read: {err}");
                tallies.entry(language.to_owned()).or_default().failed += 1;
                listing_out.push_str(&format!(
                    "{language}\t{file}\t{FAILED}\t{}\t{}\n",
                    flat(said),
                    flat(&err.to_string())
                ));
                continue;
            }
        };
        if !recogniser.caps.supports_languages(&options.languages) {
            *left_out.entry(language.to_owned()).or_default() += 1;
            continue;
        }
        let started = Instant::now();
        let recognised = recogniser.recognise(&base.join(file), &options);
        let tally = tallies.entry(language.to_owned()).or_default();
        let heard = match recognised {
            Ok(heard) => heard,
            Err(err) => {
                eprintln!("{file}: failed: {err}");
                tally.failed += 1;
                listing_out.push_str(&format!(
                    "{language}\t{file}\t{FAILED}\t{}\t{}\n",
                    flat(said),
                    flat(&err.to_string())
                ));
                continue;
            }
        };
        tally.recordings += 1;
        tally.unheard += usize::from(heard.pieces == 0);
        tally.words = tally.words.plus(&word_errors(said, &heard.text));
        let characters = character_errors(said, &heard.text);
        tally.characters = tally.characters.plus(&characters);
        listing_out.push_str(&format!(
            "{language}\t{file}\t{}/{}\t{}\t{}\n",
            characters.errors,
            characters.reference,
            flat(said),
            flat(&heard.text)
        ));
        tally.audio_secs += heard.audio_secs;
        let took = started.elapsed().as_secs_f32();
        tally.took_secs += took;
        waits.push((took, heard.audio_secs));
    }

    println!(
        "model {id}, language {}",
        if tell_language { "told" } else { "not told" }
    );
    print_table(&tallies);
    let wait = wait_summary(&mut waits);
    print_waits(wait);
    if let Some(path) = details {
        fs::write(path, listing_out)
            .map_err(|err| AppError::storage(format!("{}: {err}", path.display())))?;
    }
    if let Some(path) = summary_path {
        let summary = build_summary(id, manifest, tell_language, &tallies, wait);
        write_summary(path, &summary)?;
    }
    if !left_out.is_empty() {
        let list: Vec<String> = left_out
            .iter()
            .map(|(language, recordings)| format!("{language} ({recordings})"))
            .collect();
        println!(
            "left out, the model does not take them: {}",
            list.join(", ")
        );
    }
    Ok(())
}
