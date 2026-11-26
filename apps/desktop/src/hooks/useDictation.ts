import { useEffect, useSyncExternalStore } from "react";
import {
  AUDIO_RETENTION_CHOICES_DAYS,
  HISTORY_RETENTION_CHOICES_DAYS,
  cancelLlmConnectionTest,
  cancelModelInstall,
  deleteCloudSecret,
  deleteCustomLlmModel,
  deleteModel,
  discardModelDownload,
  CHINESE_SCRIPTS,
  EMPTY_PLATFORM_CAPABILITIES,
  INITIAL_AUDIO_FORMAT,
  INITIAL_AUDIO_RETENTION_DAYS,
  INITIAL_HISTORY_ENABLED,
  INITIAL_HISTORY_RETENTION_DAYS,
  INITIAL_HOTKEYS,
  INITIAL_MUTE_OTHER_AUDIO_WHILE_RECORDING,
  INITIAL_SOUND_CUE_ENABLED,
  INITIAL_SOUND_CUE_VOLUME,
  INSERT_METHODS,
  KEEP_MODEL_LOADED_CHOICES_SECS,
  LANGUAGES_NAMED,
  INITIAL_LAUNCH_AT_LOGIN,
  INITIAL_LEARNING_ENABLED,
  INITIAL_OUTPUT_TIMING,
  INITIAL_OVERLAY_POSITION,
  INITIAL_SHORTCUT_SHARED_NOTICE,
  INITIAL_SHOW_OVERLAY,
  INITIAL_SHOW_TRAY_ICON,
  INITIAL_START_HIDDEN,
  OUTPUT_TIMINGS,
  OVERLAY_POSITIONS,
  PERMISSION_POLL_MS,
  TRIGGER_MODES,
  getDictationFailure,
  getDictationSettings,
  getHistoryFailure,
  getModelsLocation,
  getPermissions,
  getPlatformCapabilities,
  importModel,
  installModel,
  listCloudAsrProviders,
  listLlmModels,
  listLlmPresets,
  listMicrophones,
  listModels,
  listOutputDevices,
  listenToShortcutCapture,
  newDictationSettings,
  onDictationEvent,
  onModelProgress,
  openPermissionSettings,
  pauseShortcuts,
  previewSoundCue,
  requestPermission,
  restartDictation,
  resumeShortcuts,
  saveCloudAsrProvider,
  saveCustomLlmModel,
  saveDictationSettings,
  setCloudSecret,
  startShortcutRecording,
  stopShortcutRecording,
  testLlmConnection,
  type CloudAsrProvider,
  type DictationEvent,
  type DictationSettings,
  type LlmModel,
  type LlmPreset,
  type Microphone,
  type Model,
  type ModelProgress,
  type OutputDevice,
  type Permission,
  type PermissionKind,
  type PlatformCapabilities,
  type SaveCloudAsrProviderInput,
  type SaveCustomLlmInput,
  type TestLlmConnectionInput,
} from "@/services/dictation";
import { onOpenSettingsRequest } from "@/services/askCard";
import { copyText } from "@/services/clipboard";
import {
  clearHistory,
  evictAllHistoryAudio,
  openRecordingsFolder,
  refreshHistory,
} from "@/services/history";
import { onWindowFocused } from "@/services/window";
import {
  removeCloudSecret as removeCloudSecretCredential,
  submitCloudSecret,
  type CloudSecretEditor,
  type CloudSecretModel,
} from "@/lib/cloudSecret";
import type { Problem } from "@/lib/problem";
import { planPostLocalInstall } from "@/lib/recognitionOrder";

type DictationStore = {
  loaded: boolean;
  available: boolean;
  settings: DictationSettings | null;
  models: Model[];
  cloudAsrProviders: CloudAsrProvider[];
  llmModels: LlmModel[];
  llmPresets: LlmPreset[];
  llmModelsLoaded: boolean;
  modelsLocation: string;
  progress: Record<string, ModelProgress>;
  importing: Record<string, boolean>;
  microphones: Microphone[];
  outputDevices: OutputDevice[];
  capabilities: PlatformCapabilities;
  permissions: Permission[];
  status: "idle" | "recording" | "processing";
  failure: Problem | null;
  historyFailure: Problem | null;
};

let store: DictationStore = {
  loaded: false,
  available: false,
  settings: null,
  models: [],
  cloudAsrProviders: [],
  llmModels: [],
  llmPresets: [],
  llmModelsLoaded: false,
  modelsLocation: "",
  progress: {},
  importing: {},
  microphones: [],
  outputDevices: [],
  capabilities: EMPTY_PLATFORM_CAPABILITIES,
  permissions: [],
  status: "idle",
  failure: null,
  historyFailure: null,
};
let loading: Promise<void> | undefined;
let llmModelsRefreshing: Promise<void> | undefined;
let llmPresetsLoading: Promise<void> | undefined;
const listeners = new Set<() => void>();

function publish(change: Partial<DictationStore>) {
  store = { ...store, ...change };
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

async function refreshModels() {
  publish({ models: await listModels() });
}

async function refreshCloudAsrProviders() {
  publish({ cloudAsrProviders: await listCloudAsrProviders() });
}

async function refreshLlmModels() {
  llmModelsRefreshing ??= listLlmModels()
    .then((llmModels) => publish({ llmModels, llmModelsLoaded: true }))
    .finally(() => {
      llmModelsRefreshing = undefined;
    });
  return llmModelsRefreshing;
}

async function refreshLlmPresets() {
  llmPresetsLoading ??= listLlmPresets()
    .then((llmPresets) => publish({ llmPresets }))
    .finally(() => {
      llmPresetsLoading = undefined;
    });
  return llmPresetsLoading;
}

async function refreshCloudModels() {
  await Promise.all([refreshModels(), refreshCloudAsrProviders(), refreshLlmModels()]);
}

async function refreshPermissions() {
  const permissions = await getPermissions();
  const wasMissing = store.permissions.some((permission) => permission.status !== "granted");
  const isMissing = permissions.some((permission) => permission.status !== "granted");
  if (JSON.stringify(permissions) !== JSON.stringify(store.permissions)) publish({ permissions });
  if (wasMissing && !isMissing) await restartDictation();
}

setInterval(() => {
  if (store.available && store.permissions.some((p) => p.status !== "granted")) {
    refreshPermissions().catch(console.error);
  }
}, PERMISSION_POLL_MS);
onWindowFocused(() => {
  if (store.available) refreshPermissions().catch(console.error);
});

export function loadDictation() {
  loading ??= (async () => {
    onDictationEvent((event) => {
      if (event.kind === "state") publish({ status: event.state });
    });
    onModelProgress((progress) =>
      publish({ progress: { ...store.progress, [progress.model]: progress } }),
    );
    const [
      settings,
      models,
      cloudAsrProviders,
      modelsLocation,
      microphones,
      outputDevices,
      permissions,
      capabilities,
      historyFailure,
    ] = await Promise.all([
      getDictationSettings(),
      listModels(),
      listCloudAsrProviders(),
      getModelsLocation(),
      listMicrophones(),
      listOutputDevices().catch(() => []),
      getPermissions(),
      getPlatformCapabilities(),
      getHistoryFailure(),
    ]);
    publish({
      available: true,
      settings,
      models,
      cloudAsrProviders,
      modelsLocation,
      microphones,
      outputDevices,
      capabilities,
      permissions,
      historyFailure,
    });
    void refreshLlmModels().catch(console.error);
    void refreshLlmPresets().catch(console.error);
  })()
    .catch(() => getDictationFailure().then((failure) => publish({ failure })))
    .catch(console.error)
    .finally(() => publish({ loaded: true })) as Promise<void>;
  return loading;
}

async function save(settings: DictationSettings) {
  const previous = store.settings;
  publish({ settings });
  try {
    await saveDictationSettings(settings);
  } catch (error) {
    publish({ settings: previous });
    throw error;
  }
}

export function useDictationEvents(handler: (event: DictationEvent) => void) {
  useEffect(() => onDictationEvent(handler), [handler]);
}

const ACTIONS = {
  async setLanguages(languages: string[]) {
    const current = store.settings ?? (await newDictationSettings(languages));
    await save({ ...current, languages });
  },
  async update(change: Partial<DictationSettings>) {
    if (!store.settings) return;
    await save({ ...store.settings, ...change });
    if ("audioRetentionDays" in change || "historyRetentionDays" in change) {
      if (change.audioRetentionDays === 0) evictAllHistoryAudio();
      await refreshHistory().catch(() => {});
    }
  },
  async install(model: string, options?: { activateAsPrimary?: boolean }) {
    const isLlm = store.llmModels.some((entry) => entry.id === model);
    const existing = isLlm
      ? store.llmModels.find((entry) => entry.id === model)
      : store.models.find((entry) => entry.id === model);
    if (existing && existing.sizeBytes > 0) {
      publish({
        progress: {
          ...store.progress,
          [model]: {
            model,
            phase: "downloading",
            downloadedBytes: existing.downloadedBytes,
            totalBytes: existing.sizeBytes,
          },
        },
      });
    }
    let refreshed = false;
    try {
      const installed = await installModel(model);
      if (!isLlm) {
        const latestModels = await listModels();
        publish({ models: latestModels });
        refreshed = true;
        if (installed.state === "installed" && store.settings) {
          const patch = planPostLocalInstall(
            store.settings,
            model,
            Boolean(options?.activateAsPrimary),
          );
          if (patch) await save({ ...store.settings, ...patch });
        }
      }
      return installed;
    } finally {
      const { [model]: _, ...rest } = store.progress;
      publish({ progress: rest });
      if (!refreshed) {
        if (isLlm) {
          await refreshLlmModels();
        } else {
          await refreshModels();
        }
      }
    }
  },
  cancelInstall(model: string) {
    return cancelModelInstall(model);
  },
  pauseInstall(model: string) {
    return cancelModelInstall(model);
  },
  async discardDownload(model: string) {
    const isLlm = store.llmModels.some((entry) => entry.id === model);
    const removed = await discardModelDownload(model);
    const { [model]: _, ...rest } = store.progress;
    publish({ progress: rest });
    if (isLlm) {
      await refreshLlmModels();
    } else {
      await refreshModels();
    }
    return removed;
  },
  async importLocal(model: string, title: string) {
    const isLlm = store.llmModels.some((entry) => entry.id === model);
    publish({ importing: { ...store.importing, [model]: true } });
    try {
      const imported = await importModel(model, title);
      if (!isLlm && imported?.state === "installed" && store.settings) {
        const patch = planPostLocalInstall(store.settings, model, false);
        if (patch) await save({ ...store.settings, ...patch });
      }
      return imported;
    } finally {
      const { [model]: _, ...rest } = store.importing;
      publish({ importing: rest });
      if (isLlm) {
        await refreshLlmModels();
      } else {
        await refreshModels();
      }
    }
  },
  async remove(model: string) {
    const isLlm = store.llmModels.some((entry) => entry.id === model);
    await deleteModel(model);
    if (isLlm) {
      await refreshLlmModels();
    } else {
      await refreshModels();
    }
  },
  async saveCloudAsrProvider(input: SaveCloudAsrProviderInput) {
    const view = await saveCloudAsrProvider(input);
    const [settings, cloudAsrProviders] = await Promise.all([
      getDictationSettings(),
      listCloudAsrProviders(),
    ]);
    publish({ settings, cloudAsrProviders });
    return view;
  },
  async removeCloudAsrProviderSecret(secretKey: string) {
    const removed = await deleteCloudSecret(secretKey);
    await refreshCloudAsrProviders();
    return removed;
  },
  async saveCloudSecret(editor: CloudSecretEditor) {
    return submitCloudSecret(editor, { setCloudSecret, refreshModels: refreshCloudModels });
  },
  async removeCloudSecret(model: Pick<CloudSecretModel, "runsInCloud" | "secretKey">) {
    return removeCloudSecretCredential(model, {
      deleteCloudSecret,
      refreshModels: refreshCloudModels,
    });
  },
  async saveCustomLlm(input: SaveCustomLlmInput) {
    const saved = await saveCustomLlmModel(input);
    await refreshLlmModels();
    return saved;
  },
  async deleteCustomLlm(id: string) {
    const removed = await deleteCustomLlmModel(id);
    await refreshLlmModels();
    return removed;
  },
  testLlmConnection(input: TestLlmConnectionInput) {
    return testLlmConnection(input);
  },
  cancelLlmConnectionTest,
  async refreshMicrophones() {
    publish({ microphones: await listMicrophones() });
  },
  async refreshOutputDevices() {
    publish({ outputDevices: await listOutputDevices() });
  },
  previewSoundCue,
  refreshCloudAsrProviders,
  refreshLlmModels,
  refreshLlmPresets,
  async requestPermission(kind: PermissionKind) {
    await requestPermission(kind);
    await refreshPermissions();
  },
  openPermissionSettings,
  openRecordingsFolder,
  clearHistory,
  pauseShortcuts,
  refreshPermissions,
  restart: restartDictation,
  resumeShortcuts,
  startShortcutRecording,
  stopShortcutRecording,
  listenToShortcutCapture,
  copyText,
};

export function useOpenSettingsRequests(handler: (section: "ask" | "models") => void) {
  useEffect(() => onOpenSettingsRequest(handler), [handler]);
}

export function useDictation() {
  const state = useSyncExternalStore(subscribe, () => store);

  useEffect(() => {
    void loadDictation();
  }, []);

  return {
    state,
    insertMethods: INSERT_METHODS,
    outputTimings: OUTPUT_TIMINGS,
    initialOutputTiming: INITIAL_OUTPUT_TIMING,
    initialMuteOtherAudioWhileRecording: INITIAL_MUTE_OTHER_AUDIO_WHILE_RECORDING,
    initialSoundCueEnabled: INITIAL_SOUND_CUE_ENABLED,
    initialSoundCueVolume: INITIAL_SOUND_CUE_VOLUME,
    initialShortcutSharedNotice: INITIAL_SHORTCUT_SHARED_NOTICE,
    initialShowOverlay: INITIAL_SHOW_OVERLAY,
    initialOverlayPosition: INITIAL_OVERLAY_POSITION,
    overlayPositions: OVERLAY_POSITIONS,
    initialStartHidden: INITIAL_START_HIDDEN,
    initialLaunchAtLogin: INITIAL_LAUNCH_AT_LOGIN,
    initialShowTrayIcon: INITIAL_SHOW_TRAY_ICON,
    initialHistoryEnabled: INITIAL_HISTORY_ENABLED,
    initialHistoryRetentionDays: INITIAL_HISTORY_RETENTION_DAYS,
    historyRetentionChoicesDays: HISTORY_RETENTION_CHOICES_DAYS,
    initialAudioRetentionDays: INITIAL_AUDIO_RETENTION_DAYS,
    audioRetentionChoicesDays: AUDIO_RETENTION_CHOICES_DAYS,
    initialAudioFormat: INITIAL_AUDIO_FORMAT,
    initialLearningEnabled: INITIAL_LEARNING_ENABLED,
    chineseScripts: CHINESE_SCRIPTS,
    keepModelLoadedChoicesSecs: KEEP_MODEL_LOADED_CHOICES_SECS,
    languagesNamed: LANGUAGES_NAMED,
    triggerModes: TRIGGER_MODES,
    initialHotkeys: INITIAL_HOTKEYS,
    actions: ACTIONS,
  };
}

export type DictationModel = ReturnType<typeof useDictation>;
