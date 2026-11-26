import type { Model, ModelProgress } from "../services/dictation.ts";
import { checkModelLanguages, isModelAvailable, modelActionState } from "./models.ts";

export type LocalSpeechPartitions = {
  onThisComputer: Model[];
  matchingLanguages: Model[];
  partialLanguages: Model[];
};

function onComputerRank(
  model: Model,
  chosenId: string | null,
  progress: ModelProgress | undefined,
  importing: boolean,
): number {
  const action = modelActionState(model, chosenId, progress, importing);
  if (action.kind === "inUse") return 0;
  if (
    action.kind === "downloading" ||
    action.kind === "verifying" ||
    action.kind === "unpacking" ||
    action.kind === "importing"
  ) {
    return 1;
  }
  if (action.kind === "paused") return 2;
  return 3;
}

export function partitionLocalSpeechModels({
  models,
  chosenId,
  userLanguages,
  progressById,
  importingById,
}: {
  models: readonly Model[];
  chosenId: string | null;
  userLanguages: readonly string[];
  progressById: Readonly<Record<string, ModelProgress>>;
  importingById: Readonly<Record<string, boolean>>;
}): LocalSpeechPartitions {
  const onThisComputer: Model[] = [];
  const matchingLanguages: Model[] = [];
  const partialLanguages: Model[] = [];

  for (const model of models) {
    const progress = progressById[model.id];
    const importing = Boolean(importingById[model.id]);
    const isActiveTransfer =
      model.state === "downloading" || model.state === "paused" || importing || Boolean(progress);

    if (isModelAvailable(model) || isActiveTransfer) {
      onThisComputer.push(model);
      continue;
    }

    if (userLanguages.length === 0) {
      matchingLanguages.push(model);
      continue;
    }

    const issue = checkModelLanguages(model, userLanguages);
    if (issue === null) {
      matchingLanguages.push(model);
    } else {
      partialLanguages.push(model);
    }
  }

  onThisComputer.sort((left, right) => {
    const rankDiff =
      onComputerRank(left, chosenId, progressById[left.id], Boolean(importingById[left.id])) -
      onComputerRank(right, chosenId, progressById[right.id], Boolean(importingById[right.id]));
    if (rankDiff !== 0) return rankDiff;
    return left.name.localeCompare(right.name);
  });

  return { onThisComputer, matchingLanguages, partialLanguages };
}
