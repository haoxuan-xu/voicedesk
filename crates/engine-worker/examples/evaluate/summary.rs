use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use asr_local::error_rate::ErrorCount;
use dictation_types::{AppError, AppResult, ModelId};
use serde::Serialize;

use crate::scoring::Tally;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    model: String,
    dataset: String,
    manifest: String,
    tell_language: bool,
    languages: BTreeMap<String, LanguageSummary>,
    wait_after_stopping: Option<WaitSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LanguageSummary {
    recordings: usize,
    failed: usize,
    unheard: usize,
    audio_secs: f32,
    took_secs: f32,
    error_rates: ErrorRatesSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorRatesSummary {
    word: UnitErrorRate,
    character: UnitErrorRate,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnitErrorRate {
    unit: &'static str,
    errors: usize,
    total: usize,
    rate: Option<f64>,
}

impl UnitErrorRate {
    fn new(unit: &'static str, count: &ErrorCount) -> Self {
        Self {
            unit,
            errors: count.errors,
            total: count.reference,
            rate: count.rate(),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitSummary {
    median_secs: f32,
    longest_secs: f32,
    longest_audio_secs: f32,
}

pub fn wait_summary(waits: &mut [(f32, f32)]) -> Option<WaitSummary> {
    if waits.is_empty() {
        return None;
    }
    waits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (median_secs, _) = waits[waits.len() / 2];
    let (longest_secs, longest_audio_secs) = waits[waits.len() - 1];
    Some(WaitSummary {
        median_secs,
        longest_secs,
        longest_audio_secs,
    })
}

pub fn print_waits(wait: Option<WaitSummary>) {
    let Some(wait) = wait else {
        return;
    };
    println!(
        "wait after stopping: median {:.2} s, longest {:.2} s (for {:.1} s of audio)",
        wait.median_secs, wait.longest_secs, wait.longest_audio_secs
    );
}

fn dataset_id(manifest: &Path) -> String {
    if manifest.file_name().and_then(|name| name.to_str()) == Some("manifest.tsv")
        && let Some(parent) = manifest.parent().and_then(Path::file_name)
    {
        return parent.to_string_lossy().into_owned();
    }
    manifest
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| manifest.to_string_lossy().into_owned())
}

pub fn build_summary(
    id: &ModelId,
    manifest: &Path,
    tell_language: bool,
    tallies: &BTreeMap<String, Tally>,
    wait_after_stopping: Option<WaitSummary>,
) -> Summary {
    let languages = tallies
        .iter()
        .map(|(language, tally)| {
            (
                language.clone(),
                LanguageSummary {
                    recordings: tally.recordings,
                    failed: tally.failed,
                    unheard: tally.unheard,
                    audio_secs: tally.audio_secs,
                    took_secs: tally.took_secs,
                    error_rates: ErrorRatesSummary {
                        word: UnitErrorRate::new("word", &tally.words),
                        character: UnitErrorRate::new("character", &tally.characters),
                    },
                },
            )
        })
        .collect();
    Summary {
        model: id.to_string(),
        dataset: dataset_id(manifest),
        manifest: manifest.to_string_lossy().into_owned(),
        tell_language,
        languages,
        wait_after_stopping,
    }
}

pub fn write_summary(path: &Path, summary: &Summary) -> AppResult<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|err| AppError::storage(format!("{}: {err}", parent.display())))?;
    }
    let mut json = serde_json::to_string_pretty(summary)
        .map_err(|err| AppError::internal(format!("failed to format summary: {err}")))?;
    json.push('\n');
    fs::write(path, json).map_err(|err| AppError::storage(format!("{}: {err}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_id_uses_parent_folder_for_manifest_file() {
        assert_eq!(
            dataset_id(Path::new("target/evaluation/read-speech/manifest.tsv")),
            "read-speech"
        );
        assert_eq!(dataset_id(Path::new("custom/sample-set.tsv")), "sample-set");
        assert_eq!(dataset_id(Path::new("manifest.tsv")), "manifest");
    }

    #[test]
    fn wait_summary_computes_median_and_longest() {
        assert!(wait_summary(&mut []).is_none());
        let wait = wait_summary(&mut [(1.5, 4.0), (0.5, 2.0), (2.5, 8.0)]).unwrap();
        assert_eq!(wait.median_secs, 1.5);
        assert_eq!(wait.longest_secs, 2.5);
        assert_eq!(wait.longest_audio_secs, 8.0);
    }

    #[test]
    fn build_summary_serialises_expected_schema() {
        let mut tallies = BTreeMap::new();
        tallies.insert(
            "a".to_owned(),
            Tally {
                recordings: 2,
                failed: 1,
                unheard: 0,
                words: ErrorCount {
                    reference: 10,
                    errors: 2,
                },
                characters: ErrorCount {
                    reference: 40,
                    errors: 4,
                },
                audio_secs: 6.5,
                took_secs: 1.5,
            },
        );
        tallies.insert(
            "b".to_owned(),
            Tally {
                recordings: 0,
                failed: 3,
                ..Tally::default()
            },
        );
        let summary = build_summary(
            &ModelId::new("test-model"),
            Path::new("target/evaluation/sample/manifest.tsv"),
            true,
            &tallies,
            Some(WaitSummary {
                median_secs: 0.75,
                longest_secs: 1.25,
                longest_audio_secs: 4.5,
            }),
        );
        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "model": "test-model",
                "dataset": "sample",
                "manifest": "target/evaluation/sample/manifest.tsv",
                "tellLanguage": true,
                "languages": {
                    "a": {
                        "recordings": 2,
                        "failed": 1,
                        "unheard": 0,
                        "audioSecs": 6.5,
                        "tookSecs": 1.5,
                        "errorRates": {
                            "word": { "unit": "word", "errors": 2, "total": 10, "rate": 0.2 },
                            "character": { "unit": "character", "errors": 4, "total": 40, "rate": 0.1 }
                        }
                    },
                    "b": {
                        "recordings": 0,
                        "failed": 3,
                        "unheard": 0,
                        "audioSecs": 0.0,
                        "tookSecs": 0.0,
                        "errorRates": {
                            "word": { "unit": "word", "errors": 0, "total": 0, "rate": null },
                            "character": { "unit": "character", "errors": 0, "total": 0, "rate": null }
                        }
                    }
                },
                "waitAfterStopping": {
                    "medianSecs": 0.75,
                    "longestSecs": 1.25,
                    "longestAudioSecs": 4.5
                }
            })
        );
    }
}
