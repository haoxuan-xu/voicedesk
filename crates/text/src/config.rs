use configuration::PackageConfig;
use dictation_types::{AppError, AppResult, FillerWord, Language};
use serde::Deserialize;
use serde_json::from_str;

pub const BUNDLED_CONFIG: &str = include_str!("../text.conf.json");

#[derive(Debug, Clone, PartialEq)]
pub struct TextConfig {
    /// Sounds that are a word in no language, taken out whatever language the text is in.
    pub universal_fillers: Vec<String>,
    /// Fillers taken out only from text in their language.
    pub fillers: Vec<FillerWord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    universal_fillers: Vec<String>,
    fillers: Vec<FillerFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FillerFile {
    language: String,
    word: String,
    ordinary_in: Vec<String>,
}

impl PackageConfig for TextConfig {
    const NAME: &'static str = "text";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl TextConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    /// A missing or unknown key, a value of the wrong kind or a language tag that is not one is
    /// an error naming what is wrong.
    pub fn from_json(text: &str) -> AppResult<Self> {
        let invalid = |err: String| {
            AppError::validation(format!("the text configuration is not valid: {err}"))
        };
        let file: ConfigFile = from_str(text).map_err(|err| invalid(err.to_string()))?;
        let fillers = file
            .fillers
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                filler(entry).map_err(|why| invalid(format!("fillers[{index}]: {why}")))
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            universal_fillers: file.universal_fillers,
            fillers,
        })
    }
}

fn filler(entry: FillerFile) -> Result<FillerWord, String> {
    let language = Language::parse(&entry.language).map_err(|err| err.message)?;
    let ordinary_in = entry
        .ordinary_in
        .iter()
        .map(|tag| Language::parse(tag).map_err(|err| err.message))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(FillerWord::new(entry.word, language, true).with_ordinary_in(ordinary_in))
}
