import assert from "node:assert/strict";
import { test } from "node:test";
import {
  EMPTY_LEARNING_STATE,
  canClearLearningData,
  canSaveHistoryEdit,
  fetchLearningState,
  isAcceptAliasConflictProblem,
  matchesLearningCandidate,
  resolveLearningEnabled,
  syncDictionaryAfterClearLearning,
  type LearningCandidate,
} from "../src/lib/learning.ts";
import { fetchDictionaryState, type DictionaryWord } from "../src/lib/dictionary.ts";
import type { Problem } from "../src/lib/problem.ts";

const SAMPLE_CANDIDATES: readonly LearningCandidate[] = [
  {
    id: "c-1",
    misheard: "赛搜",
    canonical: "VoiceDeck",
    language: null,
    source: "history-edit",
    count: 3,
    firstSeenAt: 1_000,
    lastSeenAt: 2_000,
    historyId: "h-1",
  },
  {
    id: "c-2",
    misheard: "kubernetis",
    canonical: "Kubernetes",
    language: "en",
    source: "llm-correction",
    count: 4,
    firstSeenAt: 1_000,
    lastSeenAt: 3_000,
    historyId: "h-2",
  },
];

test("matches pending learning candidates by either misheard or canonical spelling", () => {
  assert.equal(matchesLearningCandidate(SAMPLE_CANDIDATES[0], ""), true);
  assert.equal(matchesLearningCandidate(SAMPLE_CANDIDATES[0], "赛搜"), true);
  assert.equal(matchesLearningCandidate(SAMPLE_CANDIDATES[0], "VOICEDECK"), true);
  assert.equal(matchesLearningCandidate(SAMPLE_CANDIDATES[1], "kubernet"), true);
  assert.equal(matchesLearningCandidate(SAMPLE_CANDIDATES[1], "VoiceDeck"), false);
});

test("resolves learning toggle from saved value or product initial setting without hardcoding", () => {
  assert.equal(resolveLearningEnabled(null, true), true);
  assert.equal(resolveLearningEnabled(undefined, false), false);
  assert.equal(resolveLearningEnabled(false, true), false);
  assert.equal(resolveLearningEnabled(true, false), true);
});

test("enables clearing learning data whenever learned words or stored records exist", () => {
  assert.equal(canClearLearningData(0, 0), false);
  assert.equal(canClearLearningData(1, 0), true);
  assert.equal(canClearLearningData(0, 2), true);
  assert.equal(canClearLearningData(3, 5), true);
});

test("allows saving history edits only when non-blank and changed", () => {
  assert.equal(canSaveHistoryEdit("hello world", "   "), false);
  assert.equal(canSaveHistoryEdit("hello world", "  hello world  "), false);
  assert.equal(canSaveHistoryEdit("use kubernetis", "use Kubernetes"), true);
});

test("preserves backend storage problems on learning load while ignoring missing-runtime preview errors", async () => {
  const storageProblem: Problem = { reason: "storage", permission: null };
  const failed = await fetchLearningState(async () => {
    throw storageProblem;
  });
  assert.deepEqual(failed, { state: EMPTY_LEARNING_STATE, failure: storageProblem });

  const preview = await fetchLearningState(async () => {
    throw new TypeError("Native runtime unavailable");
  });
  assert.deepEqual(preview, { state: EMPTY_LEARNING_STATE, failure: null });

  const loaded = { pending: SAMPLE_CANDIDATES, totalRecords: 2 };
  const recovered = await fetchLearningState(async () => loaded, failed.state);
  assert.deepEqual(recovered, { state: loaded, failure: null });

  assert.equal(isAcceptAliasConflictProblem({ reason: "alreadyExists", permission: null }), true);
  assert.equal(isAcceptAliasConflictProblem(storageProblem), false);
  assert.equal(isAcceptAliasConflictProblem(new Error("other")), false);
});

test("syncDictionaryAfterClearLearning falls back to cache pruning when refreshDictionary records a Problem without rejecting", async () => {
  const storageProblem: Problem = { reason: "storage", permission: null };
  let cachedWords: readonly DictionaryWord[] = [
    { id: "m-1", text: "Kubernetes", aliases: ["k8s", "kubernetis"], source: "manual" },
    { id: "l-1", text: "VoiceDeck", aliases: ["say so"], source: "learned" },
  ];
  let loadFailure: Problem | null = null;
  let fallbackPruneCalls = 0;

  const removeLearnedWordsFromCache = () => {
    fallbackPruneCalls += 1;
    cachedWords = cachedWords.filter((word) => word.source !== "learned");
  };

  const failingRefresh = async () => {
    const result = await fetchDictionaryState(async () => {
      throw storageProblem;
    }, cachedWords);
    cachedWords = result.words;
    loadFailure = result.failure;
  };
  await syncDictionaryAfterClearLearning({
    refreshDictionary: failingRefresh,
    getDictionaryLoadFailure: () => loadFailure,
    removeLearnedWordsFromCache,
  });
  assert.equal(fallbackPruneCalls, 1);
  assert.deepEqual(
    cachedWords.map((word) => word.id),
    ["m-1"],
  );

  const refreshed: DictionaryWord[] = [
    { id: "m-1", text: "Kubernetes", aliases: ["k8s"], source: "manual" },
  ];
  const succeedingRefresh = async () => {
    const result = await fetchDictionaryState(async () => refreshed, cachedWords);
    cachedWords = result.words;
    loadFailure = result.failure;
  };
  await syncDictionaryAfterClearLearning({
    refreshDictionary: succeedingRefresh,
    getDictionaryLoadFailure: () => loadFailure,
    removeLearnedWordsFromCache,
  });
  assert.equal(fallbackPruneCalls, 1);
  assert.deepEqual(cachedWords, refreshed);
  assert.equal(loadFailure, null);
});
