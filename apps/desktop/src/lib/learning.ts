import type { Problem } from "./problem.ts";

export type LearningCandidateSource = "llm-correction" | "history-edit";

export type LearningCandidate = {
  id: string;
  misheard: string;
  canonical: string;
  language: string | null;
  source: LearningCandidateSource;
  count: number;
  firstSeenAt: number;
  lastSeenAt: number;
  historyId: string | null;
};

export type LearningState = {
  pending: readonly LearningCandidate[];
  totalRecords: number;
};

export type HistoryEditDraft = {
  id: string;
  originalText: string;
  text: string;
};

export const EMPTY_LEARNING_STATE: LearningState = {
  pending: [],
  totalRecords: 0,
};

function foldQuery(value: string): string {
  return value.trim().toLowerCase();
}

export function matchesLearningCandidate(candidate: LearningCandidate, query: string): boolean {
  const wanted = foldQuery(query);
  if (!wanted) return true;
  return (
    foldQuery(candidate.misheard).includes(wanted) ||
    foldQuery(candidate.canonical).includes(wanted)
  );
}

export function resolveLearningEnabled(
  saved: boolean | null | undefined,
  initial: boolean,
): boolean {
  return saved ?? initial;
}

export function canClearLearningData(learnedWordCount: number, totalRecords: number): boolean {
  return learnedWordCount > 0 || totalRecords > 0;
}

export function canSaveHistoryEdit(originalText: string, draftText: string): boolean {
  const trimmed = draftText.trim();
  return trimmed.length > 0 && trimmed !== originalText.trim();
}

export function readLearningProblem(error: unknown): Problem | null {
  if (
    typeof error === "object" &&
    error !== null &&
    "reason" in error &&
    typeof (error as { reason: unknown }).reason === "string"
  ) {
    return error as Problem;
  }
  return null;
}

export function isAcceptAliasConflictProblem(error: unknown): boolean {
  return readLearningProblem(error)?.reason === "alreadyExists";
}

export type LearningLoadResult = {
  state: LearningState;
  failure: Problem | null;
};

export async function fetchLearningState(
  load: () => Promise<LearningState>,
  previousState: LearningState = EMPTY_LEARNING_STATE,
): Promise<LearningLoadResult> {
  try {
    return { state: await load(), failure: null };
  } catch (error) {
    return { state: previousState, failure: readLearningProblem(error) };
  }
}

export async function syncDictionaryAfterClearLearning(ops: {
  refreshDictionary: () => Promise<void>;
  getDictionaryLoadFailure: () => Problem | null;
  removeLearnedWordsFromCache: () => void;
}): Promise<void> {
  await ops.refreshDictionary();
  if (ops.getDictionaryLoadFailure() !== null) {
    ops.removeLearnedWordsFromCache();
  }
}
