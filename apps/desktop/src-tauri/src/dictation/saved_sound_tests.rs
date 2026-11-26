use dictation_types::{AudioDevice, DeviceId, ErrorKind};

use super::*;
use crate::dictation::views::OutputDeviceView;

const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

#[test]
fn new_user_settings_populate_sound_defaults_from_product_config() {
    let (product, app_initial) = test_configs();
    let saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();

    assert_eq!(
        saved.mute_other_audio_while_recording,
        Some(product.initial_settings.mute_other_audio_while_recording)
    );
    assert_eq!(
        saved.sound_cue_enabled,
        Some(product.initial_settings.sound_cue_enabled)
    );
    assert_eq!(saved.output_device, None);
    assert_eq!(
        saved.sound_cue_volume,
        Some(product.initial_settings.sound_cue_volume)
    );

    let applied = saved.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied.settings.mute_other_audio_while_recording,
        product.initial_settings.mute_other_audio_while_recording
    );
    assert_eq!(
        applied.settings.sound_cue_enabled,
        product.initial_settings.sound_cue_enabled
    );
    assert_eq!(applied.settings.output_device_id, None);
    assert_eq!(
        applied.settings.sound_cue_volume,
        Some(product.initial_settings.sound_cue_volume)
    );
}

#[test]
fn legacy_settings_without_sound_fields_fill_defaults_and_apply_cleanly() {
    let (product, app_initial) = test_configs();
    let legacy_json = r#"{
        "languages": ["zh", "en"],
        "microphone": null,
        "insertMethod": "paste-with-clipboard-restore",
        "outputTiming": "at-the-end",
        "chineseScript": null,
        "pasteRestoreWaits": {
            "quietAfterReadMs": null,
            "unreadTimeoutMs": null,
            "afterFailedPasteMs": null
        },
        "modelIdleUnloadSecs": 300,
        "hotkeys": [
            {"id": "dictate", "modifiers": ["fn"], "key": null, "triggerMode": "toggle-on-press"}
        ],
        "removeFillers": true,
        "customFillers": [],
        "shortcutSharedNotice": true
    }"#;

    let mut saved: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(saved.mute_other_audio_while_recording, None);
    assert_eq!(saved.sound_cue_enabled, None);
    assert_eq!(saved.output_device, None);
    assert_eq!(saved.sound_cue_volume, None);

    saved.fill_missing_defaults(&product, DesktopPlatform::current());
    assert_eq!(
        saved.mute_other_audio_while_recording,
        Some(product.initial_settings.mute_other_audio_while_recording)
    );
    assert_eq!(
        saved.sound_cue_enabled,
        Some(product.initial_settings.sound_cue_enabled)
    );
    assert_eq!(
        saved.sound_cue_volume,
        Some(product.initial_settings.sound_cue_volume)
    );

    let applied = saved.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied.settings.mute_other_audio_while_recording,
        product.initial_settings.mute_other_audio_while_recording
    );
    assert_eq!(
        applied.settings.sound_cue_enabled,
        product.initial_settings.sound_cue_enabled
    );
    assert_eq!(applied.settings.output_device_id, None);
    assert_eq!(
        applied.settings.sound_cue_volume,
        Some(product.initial_settings.sound_cue_volume)
    );
}

#[test]
fn custom_sound_settings_round_trip_and_validate_volume_bounds() {
    let (product, app_initial) = test_configs();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.mute_other_audio_while_recording = Some(true);
    saved.sound_cue_enabled = Some(false);
    saved.output_device = Some("BuiltInSpeakerDevice".to_owned());
    saved.sound_cue_volume = Some(42);

    let json = serde_json::to_string(&saved).unwrap();
    assert!(json.contains("\"muteOtherAudioWhileRecording\":true"));
    assert!(json.contains("\"soundCueEnabled\":false"));
    assert!(json.contains("\"outputDevice\":\"BuiltInSpeakerDevice\""));
    assert!(json.contains("\"soundCueVolume\":42"));

    let restored: SavedDictation = serde_json::from_str(&json).unwrap();
    let applied = restored.apply(&product, &app_initial).unwrap();
    assert!(applied.settings.mute_other_audio_while_recording);
    assert!(!applied.settings.sound_cue_enabled);
    assert_eq!(
        applied.settings.output_device_id,
        Some(DeviceId::new("BuiltInSpeakerDevice"))
    );
    assert_eq!(applied.settings.sound_cue_volume, Some(42));

    let mut blank_device = restored.clone();
    blank_device.output_device = Some("   ".to_owned());
    let blank_applied = blank_device.apply(&product, &app_initial).unwrap();
    assert_eq!(blank_applied.settings.output_device_id, None);

    let mut invalid = restored;
    invalid.sound_cue_volume = Some(101);
    let err = match invalid.apply(&product, &app_initial) {
        Ok(_) => panic!("volume > 100 must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn output_device_view_preserves_exact_system_device_name() {
    let mut device = AudioDevice::new(
        DeviceId::new("coreaudio:BuiltInSpeaker"),
        "MacBook Pro Speakers (Built-in)",
        48_000,
        2,
    );
    device.is_default = true;
    let view = OutputDeviceView::from(&device);
    let serialized = serde_json::to_value(&view).unwrap();
    assert_eq!(serialized["id"], "coreaudio:BuiltInSpeaker");
    assert_eq!(serialized["name"], "MacBook Pro Speakers (Built-in)");
    assert_eq!(serialized["isDefault"], true);
}
