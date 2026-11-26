import type { Problem } from "./problem.ts";

export type DictionaryWordSource = "manual" | "learned";

export type DictionaryWord = {
  id: string;
  text: string;
  aliases: string[];
  language?: string | null;
  source: DictionaryWordSource;
};

export type DictionaryEditorDraft = {
  id: string | null;
  text: string;
  aliases: string[];
  aliasInput: string;
};

const ALIAS_SPLIT = /[,，、\n]+/;

export function foldDictionaryText(text: string): string {
  return text.trim().toLowerCase();
}

export function parseAliasInput(raw: string): string[] {
  return raw
    .split(ALIAS_SPLIT)
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
}

export function mergeAliases(
  canonical: string,
  current: readonly string[],
  extraRaw = "",
): string[] {
  const canonicalFolded = foldDictionaryText(canonical);
  const seen = new Set<string>();
  const merged: string[] = [];
  for (const raw of [...current, ...parseAliasInput(extraRaw)]) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    const folded = foldDictionaryText(trimmed);
    if (folded === canonicalFolded || seen.has(folded)) continue;
    seen.add(folded);
    merged.push(trimmed);
  }
  return merged;
}

export function hasConflictingWord(
  words: readonly DictionaryWord[],
  candidateText: string,
  excludeId: string | null,
): boolean {
  const wanted = foldDictionaryText(candidateText);
  if (!wanted) return false;
  return words.some((word) => word.id !== excludeId && foldDictionaryText(word.text) === wanted);
}

export function matchesDictionaryQuery(word: DictionaryWord, query: string): boolean {
  const wanted = foldDictionaryText(query);
  if (!wanted) return true;
  if (foldDictionaryText(word.text).includes(wanted)) return true;
  return word.aliases.some((alias) => foldDictionaryText(alias).includes(wanted));
}

export function canSubmitWordDraft(
  draft: DictionaryEditorDraft,
  words: readonly DictionaryWord[],
): boolean {
  return draft.text.trim().length > 0 && !hasConflictingWord(words, draft.text, draft.id);
}

export function readDictionaryProblem(error: unknown): Problem | null {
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

export type DictionaryLoadResult = {
  words: readonly DictionaryWord[];
  failure: Problem | null;
};

export async function fetchDictionaryState(
  list: () => Promise<readonly DictionaryWord[]>,
  previousWords: readonly DictionaryWord[] = [],
): Promise<DictionaryLoadResult> {
  try {
    return { words: await list(), failure: null };
  } catch (error) {
    return { words: previousWords, failure: readDictionaryProblem(error) };
  }
}

export type DictionaryEmptyView =
  | "unavailable"
  | "learningUnavailable"
  | "empty"
  | "noMatch"
  | null;

export function resolveDictionaryViewState({
  filter,
  counts,
  pendingCount,
  hasMatchedInTab,
  dictionaryFailure,
  learningFailure,
}: {
  filter: "all" | DictionaryWordSource;
  counts: { all: number; manual: number; learned: number };
  pendingCount: number;
  hasMatchedInTab: boolean;
  dictionaryFailure: Problem | null;
  learningFailure: Problem | null;
}): { emptyView: DictionaryEmptyView; showLearningUnavailableBanner: boolean } {
  const isLearnedTab = filter === "learned";
  const hasItems = isLearnedTab ? counts.learned > 0 || pendingCount > 0 : counts[filter] > 0;
  if (!hasItems) {
    if (dictionaryFailure) {
      return { emptyView: "unavailable", showLearningUnavailableBanner: false };
    }
    if (isLearnedTab && learningFailure) {
      return { emptyView: "learningUnavailable", showLearningUnavailableBanner: false };
    }
    return { emptyView: "empty", showLearningUnavailableBanner: false };
  }
  const showLearningUnavailableBanner = isLearnedTab && learningFailure !== null;
  if (!hasMatchedInTab) {
    return { emptyView: "noMatch", showLearningUnavailableBanner };
  }
  return { emptyView: null, showLearningUnavailableBanner };
}
