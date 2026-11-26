import { invoke } from "@tauri-apps/api/core";
import { fetchDictionaryState, type DictionaryWord } from "@/lib/dictionary";
import type {
  DictionaryFileFormat,
  DictionaryImportOutcome,
  DictionaryImportPickResult,
} from "@/lib/dictionaryIo";
import type { Problem } from "@/lib/problem";

export type { DictionaryWord, DictionaryWordSource } from "@/lib/dictionary";
export type {
  DictionaryFileFormat,
  DictionaryImportOutcome,
  DictionaryImportPickResult,
  DictionaryImportPreview,
} from "@/lib/dictionaryIo";

let words: readonly DictionaryWord[] = [];
let loadFailure: Problem | null = null;
let loading: Promise<void> | undefined;
const listeners = new Set<() => void>();

function publish(next: readonly DictionaryWord[], failure: Problem | null = loadFailure) {
  words = next;
  loadFailure = failure;
  for (const listener of listeners) listener();
}

export async function refreshDictionary() {
  const result = await fetchDictionaryState(
    () => invoke<DictionaryWord[]>("list_dictionary"),
    words,
  );
  publish(result.words, result.failure);
}

export function loadDictionary() {
  loading ??= refreshDictionary();
  return loading;
}

export function getWords(): readonly DictionaryWord[] {
  return words;
}

export function getDictionaryLoadFailure(): Problem | null {
  return loadFailure;
}

export async function addWord(text: string, aliases: readonly string[]): Promise<DictionaryWord> {
  const created = await invoke<DictionaryWord>("add_dictionary_word", {
    text,
    aliases: [...aliases],
  });
  publish([created, ...words], null);
  return created;
}

export async function updateWord(
  id: string,
  text: string,
  aliases: readonly string[],
): Promise<DictionaryWord> {
  const updated = await invoke<DictionaryWord>("update_dictionary_word", {
    id,
    text,
    aliases: [...aliases],
  });
  publish(
    words.map((word) => (word.id === updated.id ? updated : word)),
    null,
  );
  return updated;
}

async function mutate(next: readonly DictionaryWord[], command: Promise<unknown>) {
  const previous = words;
  publish(next);
  try {
    await command;
  } catch (error) {
    publish(previous);
    throw error;
  }
}

export function removeWord(id: string) {
  return mutate(
    words.filter((word) => word.id !== id),
    invoke("delete_dictionary_words", { ids: [id] }),
  );
}

export function removeWords(ids: ReadonlySet<string>) {
  return mutate(
    words.filter((word) => !ids.has(word.id)),
    invoke("delete_dictionary_words", { ids: [...ids] }),
  );
}

export function clearWords() {
  return mutate([], invoke("clear_dictionary"));
}

export function previewDictionaryImport(
  title: string,
  filterName: string,
): Promise<DictionaryImportPickResult> {
  return invoke<DictionaryImportPickResult>("preview_dictionary_import", {
    title,
    filterName,
  });
}

export async function confirmDictionaryImport(token: string): Promise<DictionaryImportOutcome> {
  const outcome = await invoke<DictionaryImportOutcome>("confirm_dictionary_import", { token });
  await refreshDictionary();
  return outcome;
}

export function cancelDictionaryImport(token: string): Promise<void> {
  return invoke<void>("cancel_dictionary_import", { token });
}

export function exportDictionary(
  format: DictionaryFileFormat,
  options: { title: string; defaultName: string; filterName: string },
): Promise<boolean> {
  return invoke<boolean>("export_dictionary", {
    format,
    title: options.title,
    defaultName: options.defaultName,
    filterName: options.filterName,
  });
}

export function applyUpsertedWord(word: DictionaryWord) {
  const exists = words.some((current) => current.id === word.id);
  publish(
    exists ? words.map((current) => (current.id === word.id ? word : current)) : [word, ...words],
  );
}

export function removeLearnedWordsFromCache() {
  publish(words.filter((word) => word.source !== "learned"));
}

export function subscribeDictionary(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
