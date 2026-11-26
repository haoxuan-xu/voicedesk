import { invoke } from "@tauri-apps/api/core";
import { app } from "../../../../product.conf.json";
import { fetchHistoryState } from "@/lib/history";
import { dictationEventAddsHistory } from "@/lib/historyEvents";
import type { HistoryArchiveExportItem } from "@/lib/historyExport";
import type { Problem } from "@/lib/problem";
import { listenToDictation } from "@/services/dictation";
import { historyPlayback } from "@/services/historyPlayback";
import { refreshLearningState } from "@/services/learning";

export const HISTORY_HIGHLIGHT_DURATION_MS: number = app.history.highlightDurationMs;

export type HistoryEntry = {
  id: string;
  kind: "dictation" | "translate" | "ask";
  text: string;
  originalText?: string | null;
  answer?: string;
  createdAt: number;
  durationMs: number;
  app?: string;
  hasAudio: boolean;
  audioExtension?: string;
  inserted: boolean;
  failedReason?: string | null;
};

export type ExportDialogOptions = {
  title: string;
  defaultName: string;
  filterName: string;
};

let entries: readonly HistoryEntry[] = [];
let loadFailure: Problem | null = null;
let loading: Promise<void> | undefined;
const listeners = new Set<() => void>();

function publish(next: readonly HistoryEntry[], failure: Problem | null = loadFailure) {
  entries = next;
  loadFailure = failure;
  for (const listener of listeners) listener();
}

export async function refreshHistory() {
  const result = await fetchHistoryState(() => invoke<HistoryEntry[]>("list_history"), entries);
  if (result.failure === null) {
    const dropped = entries
      .filter((previous) => {
        if (!previous.hasAudio) return false;
        const updated = result.entries.find((candidate) => candidate.id === previous.id);
        return !updated || !updated.hasAudio;
      })
      .map((entry) => entry.id);
    if (dropped.length > 0) historyPlayback.evict(dropped);
  }
  publish(result.entries, result.failure);
}

export function evictAllHistoryAudio() {
  historyPlayback.evict();
}

export function loadHistory() {
  loading ??= (async () => {
    await listenToDictation((event) => {
      if (dictationEventAddsHistory(event)) void refreshHistory();
    }).catch(() => {});
    await refreshHistory();
  })();
  return loading;
}

export function getHistory(): readonly HistoryEntry[] {
  return entries;
}

export function getHistoryLoadFailure(): Problem | null {
  return loadFailure;
}

export function subscribeHistory(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

async function change(next: readonly HistoryEntry[], command: Promise<unknown>) {
  const previous = entries;
  publish(next);
  try {
    await command;
  } catch (error) {
    publish(previous);
    throw error;
  }
}

export async function updateHistoryText(id: string, text: string): Promise<HistoryEntry> {
  const updated = await invoke<HistoryEntry>("update_history_text", { id, text });
  publish(entries.map((entry) => (entry.id === updated.id ? updated : entry)));
  refreshLearningState().catch(() => {});
  return updated;
}

export async function retranscribeHistory(id: string): Promise<HistoryEntry> {
  const updated = await invoke<HistoryEntry>("retranscribe_history", { id });
  publish(entries.map((entry) => (entry.id === updated.id ? updated : entry)));
  return updated;
}

export function deleteHistory(ids: ReadonlySet<string>) {
  historyPlayback.evict(ids);
  return change(
    entries.filter((entry) => !ids.has(entry.id)),
    invoke("delete_history", { ids: [...ids] }),
  );
}

export function clearHistory() {
  historyPlayback.evict();
  return change([], invoke("clear_history"));
}

export function openRecordingsFolder(): Promise<void> {
  return invoke<void>("open_recordings_folder");
}

export function exportHistoryAudio(id: string, options: ExportDialogOptions): Promise<boolean> {
  return invoke<boolean>("export_history_audio", {
    id,
    title: options.title,
    defaultName: options.defaultName,
    filterName: options.filterName,
  });
}

export function exportHistoryText(content: string, options: ExportDialogOptions): Promise<boolean> {
  return invoke<boolean>("export_history_text", {
    title: options.title,
    defaultName: options.defaultName,
    filterName: options.filterName,
    content,
  });
}

export function exportHistoryArchive(
  items: readonly HistoryArchiveExportItem[],
  originalTemplate: string,
  options: ExportDialogOptions,
): Promise<boolean> {
  return invoke<boolean>("export_history_archive", {
    items,
    title: options.title,
    defaultName: options.defaultName,
    filterName: options.filterName,
    originalTemplate,
  });
}
