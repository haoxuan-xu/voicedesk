import { invoke } from "@tauri-apps/api/core";
import {
  EMPTY_LEARNING_STATE,
  fetchLearningState,
  syncDictionaryAfterClearLearning,
  type LearningState,
} from "@/lib/learning";
import type { Problem } from "@/lib/problem";
import { listenToDictation } from "@/services/dictation";
import {
  applyUpsertedWord,
  getDictionaryLoadFailure,
  refreshDictionary,
  removeLearnedWordsFromCache,
  type DictionaryWord,
} from "@/services/dictionary";

export type { LearningCandidate, LearningCandidateSource, LearningState } from "@/lib/learning";

let state: LearningState = EMPTY_LEARNING_STATE;
let loadFailure: Problem | null = null;
let loading: Promise<void> | undefined;
const listeners = new Set<() => void>();

function publish(next: LearningState, failure: Problem | null = loadFailure) {
  state = next;
  loadFailure = failure;
  for (const listener of listeners) listener();
}

export async function refreshLearningState() {
  const result = await fetchLearningState(
    () => invoke<LearningState>("list_learning_state"),
    state,
  );
  publish(result.state, result.failure);
}

export function loadLearningState() {
  loading ??= (async () => {
    await listenToDictation((event) => {
      if (event.kind === "completed") void refreshLearningState();
    }).catch(() => {});
    await refreshLearningState();
  })();
  return loading;
}

export function getLearningState(): LearningState {
  return state;
}

export function getLearningLoadFailure(): Problem | null {
  return loadFailure;
}

export function subscribeLearning(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export async function acceptLearningCandidate(id: string): Promise<DictionaryWord> {
  const previous = state;
  publish({
    pending: state.pending.filter((candidate) => candidate.id !== id),
    totalRecords: state.totalRecords,
  });
  try {
    const word = await invoke<DictionaryWord>("accept_learning_candidate", { id });
    applyUpsertedWord(word);
    return word;
  } catch (error) {
    publish(previous);
    throw error;
  }
}

export async function rejectLearningCandidate(id: string): Promise<void> {
  const previous = state;
  publish({
    pending: state.pending.filter((candidate) => candidate.id !== id),
    totalRecords: state.totalRecords,
  });
  try {
    await invoke("reject_learning_candidate", { id });
  } catch (error) {
    publish(previous);
    throw error;
  }
}

export async function clearLearningData(): Promise<void> {
  await invoke("clear_learning_data");
  publish(EMPTY_LEARNING_STATE, null);
  await syncDictionaryAfterClearLearning({
    refreshDictionary,
    getDictionaryLoadFailure,
    removeLearnedWordsFromCache,
  });
}
