import type { OutputTiming } from "@/lib/outputTiming";
import type { OverlayPosition } from "@/lib/overlay";
import type { Permission, PermissionKind, PermissionStatus } from "@/lib/permissions";
import type { PasteShortcut, PlatformCapabilities } from "@/lib/platformCapabilities";
import type { LlmUnavailableReason, Problem } from "@/lib/problem";
import type { RecordingSource } from "@/lib/recordingSource";

export type {
  OutputTiming,
  OverlayPosition,
  PasteShortcut,
  Permission,
  PermissionKind,
  PermissionStatus,
  PlatformCapabilities,
  RecordingSource,
};

export type AsrEngineKind = "system" | "local" | "cloud";

export type AudioFormat = "wav-pcm16" | "mp3";

export type SavedCloudAsr = {
  provider: string;
  model: string;
  region: string | null;
  endpoint: string | null;
};

export type SavedCloudAsrProviderConfig = {
  model: string;
  region: string | null;
  endpoint: string | null;
};

export type SavedFallback =
  | { engine: "system" }
  | { engine: "local"; modelId: string }
  | {
      engine: "cloud";
      provider: string;
      model: string;
      region: string | null;
      endpoint: string | null;
    };

export type CloudAsrRegion = {
  id: string;
  name: string;
  localizedNames: Record<string, string>;
  endpoint: string;
  secretKey: string;
  hasSecret: boolean;
};

export type CloudAsrProvider = {
  id: string;
  name: string;
  protocol: string;
  secretKey: string;
  hasSecret: boolean;
  defaultEndpoint: string | null;
  regions: CloudAsrRegion[];
  presetModels: string[];
  languages: string[];
  languageMixing: LanguageMixing | null;
  supportsHotwords: boolean;
};

export type SaveCloudAsrProviderInput = {
  provider: string;
  model: string;
  region?: string | null;
  endpoint?: string | null;
  apiKey?: string | null;
  clearApiKey?: boolean;
  activateAsCloudModel?: boolean;
  activateAsPrimaryEngine?: boolean;
};

export type DictationSettings = {
  languages: string[];
  engine: AsrEngineKind | null;
  localModel: string | null;
  cloudAsr: SavedCloudAsr | null;
  cloudAsrProviders: Record<string, SavedCloudAsrProviderConfig>;
  fallbacks: SavedFallback[];
  recordingSource: RecordingSource | null;
  microphone: string | null;
  muteOtherAudioWhileRecording?: boolean | null;
  soundCueEnabled?: boolean | null;
  outputDevice?: string | null;
  soundCueVolume?: number | null;
  insertMethod: InsertMethod;
  pasteShortcut: PasteShortcut | null;
  outputTiming: OutputTiming | null;
  chineseScript: ChineseScript | null;
  modelIdleUnloadSecs: number | null;
  historyEnabled?: boolean | null;
  historyRetentionDays?: number | null;
  audioRetentionDays?: number | null;
  audioFormat?: AudioFormat | null;
  pasteRestoreWaits: {
    quietAfterReadMs: number | null;
    unreadTimeoutMs: number | null;
    afterFailedPasteMs: number | null;
  };
  hotkeys: Hotkey[];
  removeFillers: boolean;
  customFillers: { word: string }[];
  shortcutSharedNotice: boolean | null;
  showOverlay: boolean | null;
  overlayPosition: OverlayPosition | null;
  correctionEnabled: boolean;
  correctionPrompt: string | null;
  llmModel: string | null;
  learningEnabled: boolean | null;
  translationTargetLanguage: string | null;
  translationLlmModel: string | null;
  askLlmModel: string | null;
  startHidden?: boolean | null;
  launchAtLogin?: boolean | null;
  showTrayIcon?: boolean | null;
};

export type InsertMethod =
  | "paste-with-clipboard-restore"
  | "paste-keeping-text"
  | "simulated-typing"
  | "copy-only";

export type ChineseScript = "simplified" | "traditional-taiwan" | "traditional-hong-kong";

export type TriggerMode = "hold-to-talk" | "toggle-on-press" | "double-tap-toggle";

export type Hotkey = {
  id: string;
  modifiers: string[];
  key: string | null;
  triggerMode: TriggerMode;
};

export type LanguageMixing =
  | { kind: "one" }
  | { kind: "firstOnly" }
  | { kind: "autoDetectOne" }
  | { kind: "mixed"; maxLanguages: number | null }
  | { kind: "mixedWithinGroups"; groups: string[][] };

export type Model = {
  id: string;
  name: string;
  engine: string;
  providedBySystem: boolean;
  runsInCloud: boolean;
  secretKey: string | null;
  group: string | null;
  sizeBytes: number;
  files?: string[];
  languages: string[];
  localeMap: Record<string, string> | null;
  languageMixing: LanguageMixing | null;
  supportsHotwords: boolean;
  state: "notInstalled" | "downloading" | "paused" | "installed" | "needsSecret" | "corrupted";
  downloadedBytes: number;
};

export type SystemSpeechAssetState = "installed" | "downloadable" | "downloading" | "unsupported";

export type SystemSpeechAssetItem = {
  language: string;
  locale: string | null;
  state: SystemSpeechAssetState;
  reserved: boolean;
};

export type SystemSpeechAssets = {
  available: boolean;
  maxReservedLocales: number;
  reservedLocales: string[];
  items: SystemSpeechAssetItem[];
};

export type SystemSpeechAssetProgress = {
  model: string;
  locale: string;
  completedUnits: number;
  totalUnits: number;
  percent: number | null;
  indeterminate: boolean;
};

export type SystemSpeechAssetInstallOutcome = {
  status: "installed" | "cancelled";
  locale: string;
  resolvedLocale: string | null;
  reservedLocales: string[];
  maxReservedLocales: number;
};

export type SystemSpeechAssetRelease = {
  locale: string;
  released: boolean;
  reservedLocales: string[];
  maxReservedLocales: number;
};

export type LlmCapability = "correct" | "translate" | "ask";

export type LlmModel = {
  id: string;
  name: string;
  customName: string | null;
  engine: string;
  providedBySystem: boolean;
  runsInCloud: boolean;
  custom: boolean;
  presetId: string | null;
  endpoint: string | null;
  remoteModel: string | null;
  secretKey: string | null;
  hasSecret: boolean;
  isLocalService: boolean;
  sizeBytes: number;
  files: string[];
  state: "notInstalled" | "downloading" | "paused" | "installed" | "needsSecret" | "corrupted";
  downloadedBytes: number;
  license: string | null;
  capabilities: LlmCapability[];
  recommendedFor: LlmCapability[];
  available: boolean;
  unavailableReason: LlmUnavailableReason | null;
};

export type LlmPreset = {
  id: string;
  name: string;
  endpoint: string;
  recommendedModel: string;
  isLocalService: boolean;
};

export type SaveCustomLlmInput = {
  id?: string | null;
  name: string;
  presetId?: string | null;
  endpoint: string;
  remoteModel: string;
  apiKey?: string | null;
  clearApiKey?: boolean;
  capabilities: LlmCapability[];
};

export type LlmConnectionFailureReason =
  | "invalidEndpoint"
  | "unreachable"
  | "timeout"
  | "authenticationFailed"
  | "modelNotFound"
  | "rateLimited"
  | "serviceError"
  | "cancelled";

export type TestLlmConnectionInput = {
  endpoint: string;
  remoteModel: string;
  presetId?: string | null;
  apiKey?: string | null;
  clearApiKey?: boolean;
  existingModelId?: string | null;
};

export type LlmConnectionTestResult = {
  ok: boolean;
  normalizedEndpoint: string | null;
  latencyMs: number | null;
  failureReason: LlmConnectionFailureReason | null;
  serviceMessage: string | null;
};

export type SystemTranslationPairStatus =
  | "installed"
  | "notInstalled"
  | "sameLanguage"
  | "unsupported";

export type SystemTranslationPair = {
  sourceLanguage: string;
  targetLanguage: string;
  status: SystemTranslationPairStatus;
};

export type ModelProgress = {
  model: string;
  phase: "downloading" | "verifying" | "unpacking";
  downloadedBytes: number;
  totalBytes: number;
};

export type Microphone = { id: string; name: string; isDefault: boolean };
export type OutputDevice = { id: string; name: string; isDefault: boolean };

export type DictationPartial = {
  id: string;
  stable: string;
  pending: string;
};

export type ModeNotReadyReason =
  | "targetLanguageMissing"
  | "llmModelMissing"
  | "llmModelUnavailable";

export type DictationEvent =
  | { kind: "state"; state: "idle" | "recording" | "processing" }
  | { kind: "partial"; id: string; stable: string; pending: string }
  | { kind: "llmProcessing"; mode?: string | null }
  | { kind: "recordingEnded"; problem: Problem }
  | { kind: "microphoneNoSignal"; active: boolean }
  | {
      kind: "completed";
      text: string;
      mode?: string | null;
      copied: boolean;
      pasteShortcut?: PasteShortcut | null;
    }
  | { kind: "cancelled" }
  | { kind: "failed"; problem: Problem; mode?: string | null; text: string | null }
  | { kind: "modelMissing" }
  | { kind: "modelUnavailable"; problem: Problem }
  | {
      kind: "modeNotReady";
      mode: string;
      reason: ModeNotReadyReason;
      unavailableReason?: LlmUnavailableReason | null;
    }
  | { kind: "modelLoaded"; model: string }
  | { kind: "error"; problem: Problem; fromShortcut: boolean }
  | { kind: "shortcutsStopped" }
  | { kind: "shortcutShared" };
