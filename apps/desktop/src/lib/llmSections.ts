import type { LlmModel, ModelProgress } from "../services/dictation.ts";

export const LLM_SOURCE_TABS = ["local", "remote", "system"] as const;

export type LlmSourceTab = (typeof LLM_SOURCE_TABS)[number];

export type LocalLlmPartitions<T> = {
  onThisComputer: T[];
  available: T[];
};

export function llmModelSourceTab(
  model: Pick<LlmModel, "providedBySystem" | "runsInCloud" | "custom" | "isLocalService">,
): LlmSourceTab {
  if (model.providedBySystem) return "system";
  if (model.custom || model.runsInCloud || model.isLocalService) return "remote";
  return "local";
}

export function groupLlmModelsBySource<
  T extends Pick<LlmModel, "providedBySystem" | "runsInCloud" | "custom" | "isLocalService">,
>(models: readonly T[]): Record<LlmSourceTab, T[]> {
  const grouped: Record<LlmSourceTab, T[]> = {
    local: [],
    remote: [],
    system: [],
  };
  for (const model of models) {
    grouped[llmModelSourceTab(model)].push(model);
  }
  return grouped;
}

export function partitionLocalLlmModels<T extends Pick<LlmModel, "id" | "state" | "capabilities">>({
  models,
  progressById,
  importingById,
}: {
  models: readonly T[];
  progressById: Readonly<Record<string, ModelProgress>>;
  importingById: Readonly<Record<string, boolean>>;
}): LocalLlmPartitions<T> {
  const onThisComputer: T[] = [];
  const available: T[] = [];

  for (const model of models) {
    const activeTransfer =
      model.state === "downloading" ||
      model.state === "paused" ||
      Boolean(progressById[model.id]) ||
      Boolean(importingById[model.id]);
    if (model.state === "installed" || activeTransfer) {
      onThisComputer.push(model);
    } else {
      available.push(model);
    }
  }

  available.sort((a, b) => b.capabilities.length - a.capabilities.length);

  return { onThisComputer, available };
}
