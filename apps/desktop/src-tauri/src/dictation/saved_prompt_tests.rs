use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{AppResult, ModeId};
use model_store::ModelCatalog;
use serde_json::{Map, Value, json};

use super::{ASK_MODE_ID, SavedDictation, TRANSLATE_MODE_ID};
use crate::dictation::saved_hotkeys::{
    LEGACY_CORRECTION_PROMPT_MIGRATED_KEY, SettingsStore, load_dictation_from_store,
    save_dictation_to_store,
};
use crate::dictation::{CATALOG_FILE, PRODUCT_FILE, SAVED_KEY};
use crate::i18n::default_prompts_for;

struct MemoryStore {
    entries: RefCell<Map<String, Value>>,
    saves: AtomicUsize,
}

impl MemoryStore {
    fn new(initial: Map<String, Value>) -> Self {
        Self {
            entries: RefCell::new(initial),
            saves: AtomicUsize::new(0),
        }
    }

    fn save_count(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
}

impl SettingsStore for MemoryStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.entries.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: Value) {
        self.entries.borrow_mut().insert(key.to_owned(), value);
    }

    fn save(&self) -> AppResult<()> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn mode_prompt(applied: &super::Applied, mode_id: &str) -> Option<String> {
    applied
        .modes
        .iter()
        .find(|entry| entry.mode.id == ModeId::new(mode_id))
        .and_then(|entry| entry.mode.llm.as_ref())
        .map(|step| step.prompt_template.clone())
}

#[test]
fn new_user_correction_prompt_starts_unset_to_follow_ui_language() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(saved.correction_prompt, None);
}

#[test]
fn default_prompts_follow_interface_language_while_custom_correction_prompt_stays_fixed() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let catalog = ModelCatalog::from_json(CATALOG_FILE).unwrap();

    let mut untouched =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    untouched.correction_enabled = true;

    for lang in ["en", "zh-CN", "zh-TW"] {
        let prompts = default_prompts_for(lang);
        let applied = untouched
            .apply_on_catalog_with_prompts(
                &product,
                &app_initial,
                DesktopPlatform::current(),
                &catalog,
                &prompts,
            )
            .unwrap();
        assert_eq!(
            applied.correction_prompt.as_deref(),
            Some(prompts.correction.as_str()),
            "{lang} untouched correction prompt"
        );
        assert_eq!(
            mode_prompt(&applied, TRANSLATE_MODE_ID).as_deref(),
            Some(prompts.translation.as_str()),
            "{lang} translation prompt"
        );
        assert_eq!(
            mode_prompt(&applied, ASK_MODE_ID).as_deref(),
            Some(prompts.ask.as_str()),
            "{lang} ask prompt"
        );
    }

    for custom in ["Keep only punctuation fixes.", ""] {
        let mut edited = untouched.clone();
        edited.correction_prompt = Some(custom.to_owned());
        for lang in ["en", "zh-CN", "zh-TW"] {
            let prompts = default_prompts_for(lang);
            let applied = edited
                .apply_on_catalog_with_prompts(
                    &product,
                    &app_initial,
                    DesktopPlatform::current(),
                    &catalog,
                    &prompts,
                )
                .unwrap();
            assert_eq!(
                applied.correction_prompt.as_deref(),
                Some(custom),
                "{lang} custom correction prompt must not change"
            );
            assert_eq!(
                mode_prompt(&applied, TRANSLATE_MODE_ID).as_deref(),
                Some(prompts.translation.as_str())
            );
            assert_eq!(
                mode_prompt(&applied, ASK_MODE_ID).as_deref(),
                Some(prompts.ask.as_str())
            );
        }
    }
}

#[test]
fn legacy_shipped_english_correction_prompt_migrates_once_to_none_and_keeps_custom_prompts() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;

    let mut legacy = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Linux,
        vec!["en".to_owned()],
    )
    .unwrap();
    legacy.correction_prompt = Some(app_initial.correction_prompt.clone());
    let mut map = Map::new();
    map.insert(SAVED_KEY.to_owned(), serde_json::to_value(&legacy).unwrap());
    let store = MemoryStore::new(map);

    let loaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Linux).unwrap();
    assert_eq!(loaded.correction_prompt, None);
    assert_eq!(store.save_count(), 1);
    assert_eq!(
        store.get(LEGACY_CORRECTION_PROMPT_MIGRATED_KEY),
        Some(json!(true))
    );

    let reloaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Linux).unwrap();
    assert_eq!(reloaded.correction_prompt, None);
    assert_eq!(store.save_count(), 1);

    let mut explicit = reloaded;
    explicit.correction_prompt = Some(app_initial.correction_prompt.clone());
    save_dictation_to_store(&store, SAVED_KEY, &explicit, DesktopPlatform::Linux).unwrap();
    let after_explicit =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Linux).unwrap();
    assert_eq!(
        after_explicit.correction_prompt.as_deref(),
        Some(app_initial.correction_prompt.as_str())
    );

    let mut custom_legacy = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Windows,
        vec!["en".to_owned()],
    )
    .unwrap();
    custom_legacy.correction_prompt = Some("My custom correction rule.".to_owned());
    let mut custom_map = Map::new();
    custom_map.insert(
        SAVED_KEY.to_owned(),
        serde_json::to_value(&custom_legacy).unwrap(),
    );
    let custom_store = MemoryStore::new(custom_map);
    let custom_loaded =
        load_dictation_from_store(&custom_store, SAVED_KEY, &product, DesktopPlatform::Windows)
            .unwrap();
    assert_eq!(
        custom_loaded.correction_prompt.as_deref(),
        Some("My custom correction rule.")
    );
    assert_eq!(custom_store.save_count(), 0);

    let mut prior_shipped = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Macos,
        vec!["en".to_owned()],
    )
    .unwrap();
    prior_shipped.correction_prompt = Some(
        "Fix speech recognition mistakes such as misheard words, homophones, typos, and punctuation in the following dictated text. Keep the original language, meaning, and tone. Do not add, remove, summarize, or answer anything. Output only the corrected text.".to_owned(),
    );
    let mut prior_map = Map::new();
    prior_map.insert(
        SAVED_KEY.to_owned(),
        serde_json::to_value(&prior_shipped).unwrap(),
    );
    let prior_store = MemoryStore::new(prior_map);
    let prior_loaded =
        load_dictation_from_store(&prior_store, SAVED_KEY, &product, DesktopPlatform::Macos)
            .unwrap();
    assert_eq!(prior_loaded.correction_prompt, None);
    assert_eq!(prior_store.save_count(), 1);
}
