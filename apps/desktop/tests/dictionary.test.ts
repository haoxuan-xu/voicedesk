import assert from "node:assert/strict";
import { test } from "node:test";
import {
  canSubmitWordDraft,
  fetchDictionaryState,
  hasConflictingWord,
  matchesDictionaryQuery,
  mergeAliases,
  parseAliasInput,
  resolveDictionaryViewState,
  type DictionaryWord,
} from "../src/lib/dictionary.ts";
import type { Problem } from "../src/lib/problem.ts";

const SAMPLE_WORDS: readonly DictionaryWord[] = [
  { id: "1", text: "VoiceDeck", aliases: ["say so", "赛索"], source: "manual" },
  { id: "2", text: "PostgreSQL", aliases: ["postgres", "波斯特"], source: "learned" },
  { id: "3", text: "张伟", aliases: ["章伟"], source: "manual" },
];

test("parses and merges aliases across scripts while deduplicating and dropping self-aliases", () => {
  assert.deepEqual(parseAliasInput(" say so, 赛索、 赛守，say-so \n "), [
    "say so",
    "赛索",
    "赛守",
    "say-so",
  ]);
  assert.deepEqual(mergeAliases("VoiceDeck", ["say so", "赛索"], "SAY SO, voicedeck, 赛守"), [
    "say so",
    "赛索",
    "赛守",
  ]);
});

test("detects duplicate conflicts when adding and allows self-editing when updating", () => {
  assert.equal(hasConflictingWord(SAMPLE_WORDS, "voicedeck", null), true);
  assert.equal(hasConflictingWord(SAMPLE_WORDS, "  VOICEDECK ", null), true);
  assert.equal(hasConflictingWord(SAMPLE_WORDS, "Kyoto", null), false);

  assert.equal(hasConflictingWord(SAMPLE_WORDS, "VOICEDECK", "1"), false);
  assert.equal(hasConflictingWord(SAMPLE_WORDS, "postgresql", "1"), true);

  assert.equal(
    canSubmitWordDraft({ id: null, text: "   ", aliases: [], aliasInput: "" }, SAMPLE_WORDS),
    false,
  );
  assert.equal(
    canSubmitWordDraft({ id: null, text: "voicedeck", aliases: [], aliasInput: "" }, SAMPLE_WORDS),
    false,
  );
  assert.equal(
    canSubmitWordDraft(
      { id: "1", text: "VoiceDeck", aliases: ["say so"], aliasInput: "赛索" },
      SAMPLE_WORDS,
    ),
    true,
  );
});

test("search matches canonical spellings and aliases across Chinese, English, and mixed entries", () => {
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[0], ""), true);
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[0], "SAY"), true);
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[0], "赛索"), true);
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[1], "波斯特"), true);
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[2], "章伟"), true);
  assert.equal(matchesDictionaryQuery(SAMPLE_WORDS[2], "Kyoto"), false);
});

test("preserves backend storage problems on dictionary load and surfaces unavailable state instead of empty", async () => {
  const storageProblem: Problem = { reason: "storage", permission: null };
  const failed = await fetchDictionaryState(async () => {
    throw storageProblem;
  });
  assert.deepEqual(failed, { words: [], failure: storageProblem });
  assert.deepEqual(
    resolveDictionaryViewState({
      filter: "all",
      counts: { all: 0, manual: 0, learned: 0 },
      pendingCount: 0,
      hasMatchedInTab: false,
      dictionaryFailure: failed.failure,
      learningFailure: null,
    }),
    { emptyView: "unavailable", showLearningUnavailableBanner: false },
  );
  assert.deepEqual(
    resolveDictionaryViewState({
      filter: "learned",
      counts: { all: 0, manual: 0, learned: 0 },
      pendingCount: 0,
      hasMatchedInTab: false,
      dictionaryFailure: null,
      learningFailure: storageProblem,
    }),
    { emptyView: "learningUnavailable", showLearningUnavailableBanner: false },
  );
  assert.deepEqual(
    resolveDictionaryViewState({
      filter: "learned",
      counts: { all: 1, manual: 0, learned: 1 },
      pendingCount: 0,
      hasMatchedInTab: true,
      dictionaryFailure: null,
      learningFailure: storageProblem,
    }),
    { emptyView: null, showLearningUnavailableBanner: true },
  );

  const preview = await fetchDictionaryState(async () => {
    throw new TypeError("Native runtime unavailable");
  });
  assert.deepEqual(preview, { words: [], failure: null });
});
