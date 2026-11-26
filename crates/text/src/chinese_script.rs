use std::sync::OnceLock;

use dictation_types::{ChineseScript, Languages};
use ferrous_opencc::OpenCC;
use ferrous_opencc::config::BuiltinConfig;
use icu_locale::subtags::{Region, Script as ScriptSubtag, region, script};
use icu_locale::{LanguageIdentifier, LocaleExpander};
use icu_properties::CodePointMapData;
use icu_properties::props::Script;

/// The two scripts Chinese is written in.
const CHINESE_SCRIPTS: [ScriptSubtag; 2] = [script!("Hans"), script!("Hant")];
/// The regions whose Chinese the conversion tables' Hong Kong variants are made for.
const HONG_KONG_FORMS: [Region; 2] = [region!("HK"), region!("MO")];

/// A language with what it is written in and where, from the Unicode likely-subtags data when
/// its tag does not say.
fn likely(language: &dictation_types::Language) -> Option<LanguageIdentifier> {
    let mut id = LanguageIdentifier::try_from_str(&language.code()).ok()?;
    LocaleExpander::new_extended().maximize(&mut id);
    Some(id)
}

fn writes_chinese(id: &LanguageIdentifier) -> bool {
    id.script
        .is_some_and(|written| CHINESE_SCRIPTS.contains(&written))
}

/// The converter for `script`, built once each: reading the tables takes far longer than
/// converting a piece of text. Every table changes characters only, never words. Text bound for
/// traditional goes straight to the region's forms: going by way of simplified would wrongly merge
/// characters the region keeps apart. Text bound for simplified is read with Hong Kong's forms
/// when every Chinese language chosen is written there, and Taiwan's otherwise.
fn converter(script: ChineseScript, hong_kong: bool) -> Option<&'static OpenCC> {
    static HK2S: OnceLock<Option<OpenCC>> = OnceLock::new();
    static TW2S: OnceLock<Option<OpenCC>> = OnceLock::new();
    static S2TW: OnceLock<Option<OpenCC>> = OnceLock::new();
    static S2HK: OnceLock<Option<OpenCC>> = OnceLock::new();
    let (cell, config) = match (script, hong_kong) {
        (ChineseScript::Simplified, true) => (&HK2S, BuiltinConfig::Hk2s),
        (ChineseScript::Simplified, false) => (&TW2S, BuiltinConfig::Tw2s),
        (ChineseScript::TraditionalTaiwan, _) => (&S2TW, BuiltinConfig::S2tw),
        (ChineseScript::TraditionalHongKong, _) => (&S2HK, BuiltinConfig::S2hk),
    };
    cell.get_or_init(|| OpenCC::from_config(config).ok())
        .as_ref()
}

/// Writes the Chinese in `text` in `script`. Only Chinese characters change, so words of other
/// scripts in the same text stay as they are. Text is left alone when none of `languages` is
/// written in Chinese characters, and when it has kana, as then it is Japanese; when the tables
/// cannot be read the text is kept rather than lost.
pub fn write_chinese(text: &str, script: ChineseScript, languages: &Languages) -> String {
    let chinese: Vec<LanguageIdentifier> = languages
        .iter()
        .filter_map(likely)
        .filter(writes_chinese)
        .collect();
    let scripts = CodePointMapData::<Script>::new();
    let has = |wanted: &[Script]| text.chars().any(|ch| wanted.contains(&scripts.get(ch)));
    if chinese.is_empty() || !has(&[Script::Han]) || has(&[Script::Hiragana, Script::Katakana]) {
        return text.to_owned();
    }
    let hong_kong = chinese.iter().all(|id| {
        id.region
            .is_some_and(|region| HONG_KONG_FORMS.contains(&region))
    });
    match converter(script, hong_kong) {
        Some(converter) => converter.convert(text),
        None => text.to_owned(),
    }
}
