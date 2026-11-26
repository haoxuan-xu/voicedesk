import { normalizeLlmModelId, type LlmAvailabilityState } from "./correction.ts";
import type {
  Hotkey,
  LlmModel,
  Model,
  SystemTranslationPair,
  TriggerMode,
} from "../services/dictation.ts";
import type { PlatformCapabilities } from "./platformCapabilities.ts";

export const SYSTEM_TRANSLATE_ENGINE = "system-translate";

export type SystemTranslationPairNotice =
  | { kind: "notInstalled"; languages: string[] }
  | { kind: "unsupported"; languages: string[] }
  | {
      kind: "notInstalledAndUnsupported";
      missingLanguages: string[];
      unsupportedLanguages: string[];
    };

export function shouldCheckSystemTranslationPairs(options: {
  models: readonly Pick<LlmModel, "id" | "engine" | "available">[];
  selectedModelId: string | null | undefined;
  targetLanguage: string | null | undefined;
  dictationLanguages: readonly string[];
}): boolean {
  const target = normalizeTargetLanguage(options.targetLanguage);
  if (!target || options.dictationLanguages.length === 0) return false;
  const selectedId = normalizeLlmModelId(options.selectedModelId ?? null);
  if (!selectedId) return false;
  const selected = options.models.find((model) => model.id === selectedId);
  return Boolean(selected && selected.available && selected.engine === SYSTEM_TRANSLATE_ENGINE);
}

export function summarizeSystemTranslationPairs(
  pairs: readonly SystemTranslationPair[],
): SystemTranslationPairNotice | null {
  const missing: string[] = [];
  const unsupported: string[] = [];
  for (const pair of pairs) {
    if (pair.status === "notInstalled" && !missing.includes(pair.sourceLanguage)) {
      missing.push(pair.sourceLanguage);
    } else if (pair.status === "unsupported" && !unsupported.includes(pair.sourceLanguage)) {
      unsupported.push(pair.sourceLanguage);
    }
  }
  if (missing.length > 0 && unsupported.length > 0) {
    return {
      kind: "notInstalledAndUnsupported",
      missingLanguages: missing,
      unsupportedLanguages: unsupported,
    };
  }
  if (missing.length > 0) {
    return { kind: "notInstalled", languages: missing };
  }
  if (unsupported.length > 0) {
    return { kind: "unsupported", languages: unsupported };
  }
  return null;
}

export type PlatformInitialHotkeys = {
  macos: readonly Hotkey[];
  windows: readonly Hotkey[];
  linux: readonly Hotkey[];
  linuxWayland: readonly Hotkey[];
};

export function resolvePlatformInitialHotkeys(
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): readonly Hotkey[] | null {
  if (capabilities.platform === "macos") return initialHotkeys.macos;
  if (capabilities.platform === "windows") return initialHotkeys.windows;
  if (capabilities.platform === "linux") {
    return capabilities.shortcuts.standaloneModifier
      ? initialHotkeys.linux
      : initialHotkeys.linuxWayland;
  }
  return null;
}

export function resolveInitialTranslateTriggerMode(
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): TriggerMode | null {
  const hotkeys = resolvePlatformInitialHotkeys(initialHotkeys, capabilities);
  if (!hotkeys) return null;
  return hotkeys.find((each) => each.id === "translate")?.triggerMode ?? null;
}

export function unsetTranslateHotkey(
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): Hotkey | null {
  const triggerMode = resolveInitialTranslateTriggerMode(initialHotkeys, capabilities);
  if (!triggerMode) return null;
  return {
    id: "translate",
    modifiers: [],
    key: null,
    triggerMode,
  };
}

export type TranslationInactiveReason =
  | "noTargetLanguage"
  | "noModels"
  | "allUnavailable"
  | "noModelSelected"
  | "selectedUnavailable";

export type VisibleTranslationInactiveReason = "noTargetLanguage" | "noModelSelected";

export function visibleTranslationInactiveReason(
  reason: TranslationInactiveReason | null,
): VisibleTranslationInactiveReason | null {
  if (reason === "noTargetLanguage" || reason === "noModelSelected") return reason;
  return null;
}

export type TranslationSummary = {
  availability: LlmAvailabilityState;
  activeModelId: string | null;
  targetLanguage: string | null;
  inactiveReason: TranslationInactiveReason | null;
};

export function normalizeTargetLanguage(tag: string | null | undefined): string | null {
  const trimmed = tag?.trim();
  return trimmed ? trimmed : null;
}

export function collectTargetLanguages(options: {
  models: readonly Pick<Model, "languages">[];
  dictationLanguages?: readonly string[];
  selectedTarget?: string | null;
}): string[] {
  const unique = new Set<string>();
  for (const model of options.models) {
    for (const language of model.languages) {
      if (language.trim()) unique.add(language);
    }
  }
  for (const language of options.dictationLanguages ?? []) {
    if (language.trim()) unique.add(language);
  }
  const selected = normalizeTargetLanguage(options.selectedTarget);
  if (selected) unique.add(selected);
  return [...unique];
}

export function summarizeTranslation(options: {
  models: readonly Pick<LlmModel, "id" | "available">[];
  selectedModelId: string | null | undefined;
  targetLanguage: string | null | undefined;
}): TranslationSummary {
  const { models } = options;
  const selectedId = normalizeLlmModelId(options.selectedModelId ?? null);
  const targetLanguage = normalizeTargetLanguage(options.targetLanguage);

  let availability: LlmAvailabilityState;
  if (models.length === 0) {
    availability = "none";
  } else if (models.some((model) => model.available)) {
    availability = "hasAvailable";
  } else {
    availability = "allUnavailable";
  }

  const selectedModel = selectedId
    ? (models.find((model) => model.id === selectedId) ?? null)
    : null;
  const activeModelId = selectedModel?.available ? selectedModel.id : null;

  let inactiveReason: TranslationInactiveReason | null = null;
  if (!targetLanguage) {
    inactiveReason = "noTargetLanguage";
  } else if (availability === "none") {
    inactiveReason = "noModels";
  } else if (availability === "allUnavailable") {
    inactiveReason = "allUnavailable";
  } else if (!activeModelId) {
    inactiveReason = selectedId ? "selectedUnavailable" : "noModelSelected";
  }

  return { availability, activeModelId, targetLanguage, inactiveReason };
}

export function upsertHotkey(hotkeys: readonly Hotkey[], next: Hotkey): Hotkey[] {
  const index = hotkeys.findIndex((each) => each.id === next.id);
  if (index === -1) return [...hotkeys, next];
  return hotkeys.map((each, at) => (at === index ? next : each));
}
