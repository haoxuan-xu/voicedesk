mod support;

use dictation_types::{
    AsrCaps, AsrEngineKind, AsrOptions, AudioFormat, CloudAsrProviderDescriptor, CloudAsrRegion,
    FillerWord, HistoryEntry, Language, Languages, LegacyCloudAsrModel, LlmRequest, Mode, ModeId,
    ModelDescriptor, ModelId, PasteRestoreWaits, PasteShortcut, ProviderDescriptor, ProviderId,
    RecordingSource, Term, Transcript, UserSettings,
};
use support::langs;

/// Fails to compile if a listed type implements `Default`: the trait lookup becomes ambiguous.
macro_rules! assert_cannot_be_defaulted {
    ($($ty:ty),+ $(,)?) => {$(
        const _: fn() = || {
            trait AmbiguousIfDefault<Marker> {
                fn check() {}
            }
            impl<T: ?Sized> AmbiguousIfDefault<()> for T {}
            #[allow(dead_code)]
            struct HasDefault;
            impl<T: ?Sized + Default> AmbiguousIfDefault<HasDefault> for T {}
            let _ = <$ty as AmbiguousIfDefault<_>>::check;
        };
    )+};
}

assert_cannot_be_defaulted!(
    Language,
    Languages,
    UserSettings,
    AsrCaps,
    AsrEngineKind,
    AsrOptions,
    CloudAsrProviderDescriptor,
    CloudAsrRegion,
    LegacyCloudAsrModel,
    Transcript,
    HistoryEntry,
    Term,
    FillerWord,
    Mode,
    ModeId,
    ModelId,
    ProviderId,
    ModelDescriptor,
    ProviderDescriptor,
    LlmRequest,
    RecordingSource,
    PasteShortcut,
    AudioFormat,
);

#[test]
fn new_settings_choose_no_mode_provider_model_or_device() {
    let settings = UserSettings::new(langs("pt+it"));
    assert_eq!(settings.active_mode_id, None);
    assert_eq!(settings.asr_provider_id, None);
    assert_eq!(settings.asr_model_id, None);
    assert!(settings.asr_fallback_model_ids.is_empty());
    assert!(settings.asr_model_order().is_empty());
    assert_eq!(settings.llm_provider_id, None);
    assert_eq!(settings.llm_model_id, None);
    assert_eq!(settings.recording_source, None);
    assert_eq!(settings.preferred_device_id, None);
    assert_eq!(settings.clamshell_device_id, None);
    assert_eq!(settings.ui_language, None);
    assert_eq!(settings.model_idle_unload_secs, None);
    assert!(!settings.history_enabled);
    assert_eq!(settings.history_retention_days, None);
    assert_eq!(settings.audio_retention_days, None);
    assert_eq!(settings.audio_format, None);
    assert_eq!(settings.max_recording_secs, None);
    assert_eq!(settings.insert_method, None);
    assert_eq!(settings.paste_shortcut, None);
    assert_eq!(settings.output_timing, None);
    assert_eq!(settings.paste_restore_waits, PasteRestoreWaits::default());
    assert!(settings.hotkeys.is_empty());
}

#[test]
fn asr_model_order_puts_primary_first_and_deduplicates_fallbacks_in_user_order() {
    let mut settings = UserSettings::new(langs("pt"));
    assert!(settings.asr_model_order().is_empty());

    settings.asr_model_id = Some(ModelId::new("cloud-a"));
    assert_eq!(settings.asr_model_order(), vec![ModelId::new("cloud-a")]);

    settings.asr_fallback_model_ids = vec![
        ModelId::new("cloud-b"),
        ModelId::new("cloud-a"),
        ModelId::new("local-c"),
        ModelId::new("cloud-b"),
    ];
    assert_eq!(
        settings.asr_model_order(),
        vec![
            ModelId::new("cloud-a"),
            ModelId::new("cloud-b"),
            ModelId::new("local-c"),
        ]
    );
}
