import type { LlmUnavailableReason } from "./problem.ts";
import type {
  DictationSettings,
  LlmCapability,
  LlmModel,
  ModelProgress,
} from "../services/dictation.ts";

export type LlmAvailabilityState = "none" | "allUnavailable" | "hasAvailable";

export type LlmCapabilitySummary =
  | "correct"
  | "translate"
  | "ask"
  | "both"
  | "correctAsk"
  | "translateAsk"
  | "all";

export type LlmPickerState<T extends Pick<LlmModel, "id" | "available"> = LlmModel> =
  | { kind: "empty"; reason: "none" | "allUnavailable" }
  | {
      kind: "ready";
      availableModels: T[];
      selectedValue: string | null;
      selectedUnavailable: boolean;
    };

export type LlmModelRowState =
  | { kind: "inUse" }
  | { kind: "use" }
  | { kind: "localDownload" }
  | { kind: "localDownloading"; percent: number }
  | { kind: "localPaused"; percent: number; downloadedBytes: number; totalBytes: number }
  | { kind: "localVerifying" }
  | { kind: "localUnpacking" }
  | { kind: "localImporting" }
  | { kind: "localInstalled" }
  | { kind: "cloudNeedsSecret" }
  | { kind: "cloudReady"; inUse: boolean }
  | {
      kind: "custom";
      available: boolean;
      isLocalService: boolean;
      hasSecret: boolean;
      unavailableReason: LlmUnavailableReason | null;
    }
  | { kind: "unavailable"; reason: LlmUnavailableReason };

export type CorrectionInactiveReason =
  | "noModels"
  | "allUnavailable"
  | "noModelSelected"
  | "selectedUnavailable"
  | "emptyPrompt";

export type VisibleCorrectionInactiveReason = "noModelSelected" | "emptyPrompt";

export type CorrectionSummary = {
  availability: LlmAvailabilityState;
  activeModelId: string | null;
  inactiveReason: CorrectionInactiveReason | null;
};

export function normalizeLlmModelId(id: string | null): string | null {
  const trimmed = id?.trim();
  return trimmed ? trimmed : null;
}

export function isDownloadableLocalLlm(
  model: Pick<LlmModel, "providedBySystem" | "runsInCloud">,
): boolean {
  return !model.providedBySystem && !model.runsInCloud;
}

export function filterLlmModelsByCapability<T extends Pick<LlmModel, "capabilities">>(
  models: readonly T[],
  capability: LlmCapability,
): T[] {
  return models.filter((model) => model.capabilities.includes(capability));
}

export function summarizeLlmCapabilities(
  items: readonly LlmCapability[],
): LlmCapabilitySummary | null {
  const hasCorrect = items.includes("correct");
  const hasTranslate = items.includes("translate");
  const hasAsk = items.includes("ask");
  if (hasCorrect && hasTranslate && hasAsk) return "all";
  if (hasCorrect && hasTranslate) return "both";
  if (hasCorrect && hasAsk) return "correctAsk";
  if (hasTranslate && hasAsk) return "translateAsk";
  if (hasCorrect) return "correct";
  if (hasTranslate) return "translate";
  if (hasAsk) return "ask";
  return null;
}

export function llmModelUsageRoles(
  modelId: string,
  settings:
    | Pick<DictationSettings, "llmModel" | "translationLlmModel" | "askLlmModel">
    | null
    | undefined,
): LlmCapability[] {
  if (!settings) return [];
  const roles: LlmCapability[] = [];
  if (normalizeLlmModelId(settings.translationLlmModel) === modelId) {
    roles.push("translate");
  }
  if (normalizeLlmModelId(settings.llmModel) === modelId) {
    roles.push("correct");
  }
  if (normalizeLlmModelId(settings.askLlmModel) === modelId) {
    roles.push("ask");
  }
  return roles;
}

export function isLlmModelInUse(
  modelId: string,
  settings:
    | Pick<DictationSettings, "llmModel" | "translationLlmModel" | "askLlmModel">
    | null
    | undefined,
): boolean {
  return llmModelUsageRoles(modelId, settings).length > 0;
}

export function llmModelRowState(
  model: Pick<
    LlmModel,
    "id" | "providedBySystem" | "runsInCloud" | "state" | "available" | "unavailableReason"
  > &
    Partial<
      Pick<LlmModel, "custom" | "isLocalService" | "hasSecret" | "downloadedBytes" | "sizeBytes">
    >,
  selectedModelId: string | null,
  progress?: Pick<ModelProgress, "downloadedBytes" | "totalBytes"> &
    Partial<Pick<ModelProgress, "phase">>,
  importing = false,
): LlmModelRowState {
  if (model.custom) {
    return {
      kind: "custom",
      available: model.available,
      isLocalService: Boolean(model.isLocalService),
      hasSecret: Boolean(model.hasSecret),
      unavailableReason: model.unavailableReason,
    };
  }
  if (model.runsInCloud) {
    if (model.available) {
      return {
        kind: "cloudReady",
        inUse: normalizeLlmModelId(selectedModelId) === model.id,
      };
    }
    if (model.unavailableReason === "secretMissing") {
      return { kind: "cloudNeedsSecret" };
    }
    return { kind: "unavailable", reason: model.unavailableReason ?? "other" };
  }
  if (!model.providedBySystem) {
    if (
      !model.available &&
      model.unavailableReason &&
      model.unavailableReason !== "modelNotReady"
    ) {
      return { kind: "unavailable", reason: model.unavailableReason };
    }
    if (importing) {
      return { kind: "localImporting" };
    }
    if (progress?.phase === "verifying") {
      return { kind: "localVerifying" };
    }
    if (progress?.phase === "unpacking") {
      return { kind: "localUnpacking" };
    }
    if (progress || model.state === "downloading") {
      const downloaded = progress?.downloadedBytes ?? model.downloadedBytes ?? 0;
      const total = progress?.totalBytes ?? model.sizeBytes ?? 0;
      const percent = total > 0 ? Math.min(100, Math.floor((downloaded / total) * 100)) : 0;
      return { kind: "localDownloading", percent };
    }
    if (model.state === "paused") {
      const downloadedBytes = model.downloadedBytes ?? 0;
      const totalBytes = model.sizeBytes ?? 0;
      const percent =
        totalBytes > 0 ? Math.min(100, Math.floor((downloadedBytes / totalBytes) * 100)) : 0;
      return { kind: "localPaused", percent, downloadedBytes, totalBytes };
    }
    if (model.state !== "installed") {
      return { kind: "localDownload" };
    }
    if (!model.available) {
      return { kind: "unavailable", reason: model.unavailableReason ?? "other" };
    }
    return { kind: "localInstalled" };
  }
  if (!model.available) {
    return { kind: "unavailable", reason: model.unavailableReason ?? "other" };
  }
  return normalizeLlmModelId(selectedModelId) === model.id ? { kind: "inUse" } : { kind: "use" };
}

export function llmPickerState<T extends Pick<LlmModel, "id" | "available">>(
  models: readonly T[],
  selectedModelId: string | null | undefined,
): LlmPickerState<T> {
  if (models.length === 0) {
    return { kind: "empty", reason: "none" };
  }
  const availableModels = models.filter((model) => model.available);
  if (availableModels.length === 0) {
    return { kind: "empty", reason: "allUnavailable" };
  }
  const selectedId = normalizeLlmModelId(selectedModelId ?? null);
  const selectedModel = selectedId
    ? (models.find((model) => model.id === selectedId) ?? null)
    : null;
  const selectedValue = selectedModel?.available ? selectedModel.id : null;
  return {
    kind: "ready",
    availableModels,
    selectedValue,
    selectedUnavailable: Boolean(selectedId && !selectedValue),
  };
}

export function visibleCorrectionInactiveReason(
  reason: CorrectionInactiveReason | null,
): VisibleCorrectionInactiveReason | null {
  if (reason === "noModelSelected" || reason === "emptyPrompt") return reason;
  return null;
}

export function resolveCorrectionPrompt(saved: string | null, initial: string): string {
  return saved ?? initial;
}

export function isInitialCorrectionPrompt(
  saved: string | null,
  draft: string,
  initial: string,
): boolean {
  return saved === null && draft === initial;
}

export function correctionPromptUpdate(
  draft: string,
  saved: string | null,
  initial: string,
): { correctionPrompt: string | null } | null {
  if (draft === resolveCorrectionPrompt(saved, initial)) return null;
  return { correctionPrompt: draft === initial ? null : draft };
}

export function resetCorrectionPromptUpdate(
  saved: string | null,
): { correctionPrompt: null } | null {
  if (saved === null) return null;
  return { correctionPrompt: null };
}

export function summarizeCorrection(options: {
  models: readonly Pick<LlmModel, "id" | "available">[];
  selectedModelId: string | null;
  enabled: boolean;
  savedPrompt: string | null;
  initialPrompt: string;
}): CorrectionSummary {
  const { models, enabled, savedPrompt, initialPrompt } = options;
  const selectedId = normalizeLlmModelId(options.selectedModelId);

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

  let inactiveReason: CorrectionInactiveReason | null = null;
  if (enabled) {
    if (availability === "none") {
      inactiveReason = "noModels";
    } else if (availability === "allUnavailable") {
      inactiveReason = "allUnavailable";
    } else if (!activeModelId) {
      inactiveReason = selectedId ? "selectedUnavailable" : "noModelSelected";
    } else if (resolveCorrectionPrompt(savedPrompt, initialPrompt).trim().length === 0) {
      inactiveReason = "emptyPrompt";
    }
  }

  return { availability, activeModelId, inactiveReason };
}
