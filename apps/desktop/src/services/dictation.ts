import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { app, dictation } from "../../../../product.conf.json";
import type { NativeKeyCaptureEvent } from "@/lib/hotkeyRecorder";
import { OUTPUT_TIMINGS } from "@/lib/outputTiming";
import { OVERLAY_POSITIONS } from "@/lib/overlay";
import { PERMISSION_KINDS } from "@/lib/permissions";
import { EMPTY_PLATFORM_CAPABILITIES, PASTE_SHORTCUTS } from "@/lib/platformCapabilities";
import type { Problem } from "@/lib/problem";
import type { PlatformInitialHotkeys } from "@/lib/translation";
import type {
  AudioFormat,
  ChineseScript,
  CloudAsrProvider,
  DictationEvent,
  DictationPartial,
  DictationSettings,
  InsertMethod,
  LlmConnectionTestResult,
  LlmModel,
  LlmPreset,
  Microphone,
  Model,
  ModelProgress,
  OutputDevice,
  OutputTiming,
  OverlayPosition,
  Permission,
  PermissionKind,
  PlatformCapabilities,
  SaveCloudAsrProviderInput,
  SaveCustomLlmInput,
  SystemSpeechAssetInstallOutcome,
  SystemSpeechAssetProgress,
  SystemSpeechAssetRelease,
  SystemSpeechAssets,
  SystemTranslationPair,
  TestLlmConnectionInput,
  TriggerMode,
} from "./dictationTypes";

export type * from "./dictationTypes";

export {
  EMPTY_PLATFORM_CAPABILITIES,
  OUTPUT_TIMINGS,
  OVERLAY_POSITIONS,
  PASTE_SHORTCUTS,
  PERMISSION_KINDS,
};

export const INSERT_METHODS: readonly InsertMethod[] = [
  "paste-with-clipboard-restore",
  "paste-keeping-text",
  "simulated-typing",
  "copy-only",
];

export const INITIAL_SHORTCUT_SHARED_NOTICE: boolean = app.initialSettings.shortcutSharedNotice;
export const INITIAL_SHOW_OVERLAY: boolean = app.initialSettings.showOverlay;
export const INITIAL_OVERLAY_POSITION = app.initialSettings.overlayPosition as OverlayPosition;
export const INITIAL_START_HIDDEN: boolean = app.initialSettings.startHidden;
export const INITIAL_LAUNCH_AT_LOGIN: boolean = app.initialSettings.launchAtLogin;
export const INITIAL_SHOW_TRAY_ICON: boolean = app.initialSettings.showTrayIcon;

export const INITIAL_CORRECTION_ENABLED: boolean = app.initialSettings.correctionEnabled;
export const INITIAL_LEARNING_ENABLED: boolean = app.initialSettings.learningEnabled;

export const INITIAL_OUTPUT_TIMING = dictation.initialSettings.outputTiming as OutputTiming;
export const INITIAL_HISTORY_ENABLED: boolean = dictation.initialSettings.historyEnabled;
export const INITIAL_HISTORY_RETENTION_DAYS: number | null =
  dictation.initialSettings.historyRetentionDays;
export const INITIAL_AUDIO_RETENTION_DAYS: number | null =
  dictation.initialSettings.audioRetentionDays;
export const INITIAL_MUTE_OTHER_AUDIO_WHILE_RECORDING: boolean =
  dictation.initialSettings.muteOtherAudioWhileRecording;
export const INITIAL_SOUND_CUE_ENABLED: boolean = dictation.initialSettings.soundCueEnabled;
export const INITIAL_SOUND_CUE_VOLUME: number = dictation.initialSettings.soundCueVolume;
export const INITIAL_AUDIO_FORMAT = dictation.initialSettings.audioFormat as AudioFormat;
export const INITIAL_HOTKEYS = dictation.initialSettings.hotkeys as PlatformInitialHotkeys;

export const CHINESE_SCRIPTS: readonly ChineseScript[] = [
  "simplified",
  "traditional-taiwan",
  "traditional-hong-kong",
];

export const TRIGGER_MODES: readonly TriggerMode[] = [
  "toggle-on-press",
  "hold-to-talk",
  "double-tap-toggle",
];

export function getDictationFailure() {
  return invoke<Problem | null>("dictation_failure");
}

export function getHistoryFailure() {
  return invoke<Problem | null>("history_failure");
}

export function getDictationSettings() {
  return invoke<DictationSettings | null>("dictation_settings");
}

export function newDictationSettings(languages: string[]) {
  return invoke<DictationSettings>("new_dictation_settings", { languages });
}

export function saveDictationSettings(settings: DictationSettings) {
  return invoke<void>("save_dictation_settings", { settings });
}

export function listModels() {
  return invoke<Model[]>("list_models");
}

export function listCloudAsrProviders() {
  return invoke<CloudAsrProvider[]>("list_cloud_asr_providers");
}

export function saveCloudAsrProvider(input: SaveCloudAsrProviderInput) {
  return invoke<CloudAsrProvider>("save_cloud_asr_provider", { input });
}

export function listLlmModels() {
  return invoke<LlmModel[]>("list_llm_models");
}

export function listLlmPresets() {
  return invoke<LlmPreset[]>("list_llm_presets");
}

export function saveCustomLlmModel(input: SaveCustomLlmInput) {
  return invoke<LlmModel>("save_custom_llm_model", { input });
}

export function deleteCustomLlmModel(id: string) {
  return invoke<boolean>("delete_custom_llm_model", { id });
}

export function testLlmConnection(input: TestLlmConnectionInput) {
  return invoke<LlmConnectionTestResult>("test_llm_connection", { input });
}

export function cancelLlmConnectionTest() {
  return invoke<void>("cancel_llm_connection_test");
}

export function checkSystemTranslationPairs(sourceLanguages: string[], targetLanguage: string) {
  return invoke<SystemTranslationPair[]>("check_system_translation_pairs", {
    sourceLanguages,
    targetLanguage,
  });
}

export function getModelsLocation() {
  return invoke<string>("models_location");
}

export function installModel(model: string) {
  return invoke<Model>("install_model", { model });
}

export function cancelModelInstall(model: string) {
  return invoke<void>("cancel_model_install", { model });
}

export function discardModelDownload(model: string) {
  return invoke<boolean>("discard_model_download", { model });
}

export function deleteModel(model: string) {
  return invoke<boolean>("delete_model", { model });
}

export function importModel(model: string, title: string) {
  return invoke<Model | null>("import_model", { model, title });
}

export function querySystemSpeechAssets(model: string, languages: string[]) {
  return invoke<SystemSpeechAssets>("query_system_speech_assets", { model, languages });
}

export function installSystemSpeechAsset(model: string, locale: string) {
  return invoke<SystemSpeechAssetInstallOutcome>("install_system_speech_asset", {
    model,
    locale,
  });
}

export function cancelSystemSpeechAssetInstall(locale: string) {
  return invoke<void>("cancel_system_speech_asset_install", { locale });
}

export function releaseSystemSpeechAsset(model: string, locale: string) {
  return invoke<SystemSpeechAssetRelease>("release_system_speech_asset", { model, locale });
}

export function onSystemSpeechAssetProgress(
  handler: (progress: SystemSpeechAssetProgress) => void,
) {
  const unlisten = listen<SystemSpeechAssetProgress>(
    "system-speech-asset-progress",
    ({ payload }) => handler(payload),
  );
  return () => void unlisten.then((stop) => stop());
}

export function setCloudSecret(key: string, secret: string) {
  return invoke<void>("set_cloud_secret", { key, secret });
}

export function deleteCloudSecret(key: string) {
  return invoke<boolean>("delete_cloud_secret", { key });
}

export function hasCloudSecret(key: string) {
  return invoke<boolean>("has_cloud_secret", { key });
}

export function listMicrophones() {
  return invoke<Microphone[]>("list_microphones");
}

export function listOutputDevices() {
  return invoke<OutputDevice[]>("list_output_devices");
}

export function previewSoundCue(outputDevice: string | null, volumePercent: number) {
  return invoke<void>("preview_sound_cue", { outputDevice, volumePercent });
}

export function getPlatformCapabilities() {
  return invoke<PlatformCapabilities>("platform_capabilities");
}

export function getPermissions() {
  return invoke<Permission[]>("permissions");
}

export function requestPermission(kind: PermissionKind) {
  return invoke<void>("request_permission", { kind });
}

export function openPermissionSettings(kind: PermissionKind) {
  return invoke<void>("open_permission_settings", { kind });
}

export function cancelDictation() {
  return invoke<void>("cancel_dictation");
}

export function pauseShortcuts() {
  return invoke<void>("pause_shortcuts");
}

export function resumeShortcuts() {
  return invoke<void>("resume_shortcuts");
}

export function startShortcutRecording() {
  return invoke<void>("start_shortcut_recording");
}

export function stopShortcutRecording() {
  return invoke<void>("stop_shortcut_recording");
}

export function listenToShortcutCapture(handler: (event: NativeKeyCaptureEvent) => void) {
  return listen<NativeKeyCaptureEvent>("shortcut-capture", ({ payload }) => handler(payload));
}

export function restartDictation() {
  return invoke<void>("restart_dictation");
}

export function listenToDictation(handler: (event: DictationEvent) => void) {
  return listen<DictationEvent>("dictation", ({ payload }) => handler(payload));
}

export function onDictationEvent(handler: (event: DictationEvent) => void) {
  const unlisten = listenToDictation(handler);
  return () => void unlisten.then((stop) => stop());
}

export function onDictationPartial(handler: (partial: DictationPartial) => void) {
  return onDictationEvent((event) => {
    if (event.kind === "partial") {
      handler({ id: event.id, stable: event.stable, pending: event.pending });
    }
  });
}

export function capsuleReady() {
  return invoke<void>("capsule_ready");
}

export function onModelProgress(handler: (progress: ModelProgress) => void) {
  const unlisten = listen<ModelProgress>("model-progress", ({ payload }) => handler(payload));
  return () => void unlisten.then((stop) => stop());
}

export const KEEP_MODEL_LOADED_CHOICES_SECS: readonly number[] = app.keepModelLoadedChoicesSecs;

export const HISTORY_RETENTION_CHOICES_DAYS: readonly number[] = app.historyRetentionChoicesDays;

export const AUDIO_RETENTION_CHOICES_DAYS: readonly number[] = app.audioRetentionChoicesDays;

export const PERMISSION_POLL_MS: number = app.permissionPollMs;

export const CAPSULE_NOTICE_MS = app.capsule.noticeSeconds * 1000;

export const CAPSULE_LEVEL_FLOOR_DB: number = app.capsule.levelFloorDb;
export const CAPSULE_LEVEL_FULL_DB: number = app.capsule.levelFullDb;

export const CAPSULE_BARS: number = app.capsule.bars;

export const CAPSULE_BAR_MIN_HEIGHT_PX: number = app.capsule.barMinHeightPx;

export const CAPSULE_DOT_DELAY_MS: number = app.capsule.dotDelayMs;

export const LANGUAGES_NAMED: number = app.languagesNamed;

export function onCapsuleLevel(handler: (level: number) => void) {
  const unlisten = listen<number>("capsule-level", ({ payload }) => handler(payload));
  return () => void unlisten.then((stop) => stop());
}

export function hideCapsule() {
  return invoke<void>("hide_capsule");
}
