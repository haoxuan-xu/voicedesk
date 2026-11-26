import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useDictation } from "@/hooks/useDictation";
import { startOfDay } from "@/lib/days";
import { historyCopyText, matchesHistoryEntry, type HistoryFilter } from "@/lib/history";
import {
  buildArchiveExportItems,
  defaultArchiveExportFilename,
  defaultAudioExportFilename,
  recordingFilterKeyForExtension,
} from "@/lib/historyExport";
import { canSaveHistoryEdit, type HistoryEditDraft } from "@/lib/learning";
import { describeProblem, isProblem } from "@/lib/problem";
import { copyText } from "@/services/clipboard";
import {
  HISTORY_HIGHLIGHT_DURATION_MS,
  clearHistory,
  deleteHistory,
  exportHistoryArchive,
  exportHistoryAudio,
  getHistory,
  getHistoryLoadFailure,
  loadHistory,
  retranscribeHistory,
  subscribeHistory,
  updateHistoryText,
  type HistoryEntry,
} from "@/services/history";

export type { HistoryFilter };

export function useHistory() {
  const { t } = useTranslation();
  const { state: dictation } = useDictation();
  const entries = useSyncExternalStore(subscribeHistory, getHistory);
  const loadFailure = useSyncExternalStore(subscribeHistory, getHistoryLoadFailure);
  const failure = loadFailure ?? dictation.historyFailure;
  const [filter, setFilter] = useState<HistoryFilter>("all");
  const [query, setQuery] = useState("");
  const [selection, setSelection] = useState<ReadonlySet<string> | null>(null);
  const [editor, setEditor] = useState<HistoryEditDraft | null>(null);
  const [saving, setSaving] = useState(false);
  const [retranscribingIds, setRetranscribingIds] = useState<ReadonlySet<string>>(() => new Set());

  const days = useMemo(() => {
    const byDay = new Map<number, HistoryEntry[]>();
    for (const entry of entries) {
      if (!matchesHistoryEntry(entry, filter, query)) continue;
      const day = startOfDay(entry.createdAt);
      byDay.set(day, [...(byDay.get(day) ?? []), entry]);
    }
    return [...byDay].map(([day, items]) => ({ day, items }));
  }, [entries, filter, query]);

  const shownEntries = days.flatMap(({ items }) => items);
  const shown = shownEntries.map((entry) => entry.id);
  const canSaveEditor =
    editor !== null && !saving && canSaveHistoryEdit(editor.originalText, editor.text);

  useEffect(() => {
    void loadHistory();
  }, []);

  const fail = (error: unknown) => toast.error(describeProblem(error));
  const failAudio = (error: unknown) => {
    if (isProblem(error)) {
      toast.error(describeProblem(error));
      return;
    }
    console.error(error);
    toast.error(t("history.player.loadFailed"));
  };
  const remove = (ids: ReadonlySet<string>) => {
    deleteHistory(ids).catch(fail);
  };

  return {
    highlightDurationMs: HISTORY_HIGHLIGHT_DURATION_MS,
    state: {
      hasEntries: entries.length > 0,
      entries,
      failure,
      filter,
      query,
      days,
      selection,
      editor,
      saving,
      canSaveEditor,
      retranscribingIds,
      isAllSelected:
        selection !== null && shown.length > 0 && shown.every((id) => selection.has(id)),
    },
    actions: {
      filter(next: HistoryFilter) {
        setFilter(next);
        setSelection((current) => current && new Set());
      },
      search(next: string) {
        setQuery(next);
        setSelection((current) => current && new Set());
      },
      copy(entry: HistoryEntry) {
        return copyText(historyCopyText(entry));
      },
      copyOriginal(entry: HistoryEntry) {
        return copyText(entry.originalText ?? entry.text);
      },
      startEditing(entry: HistoryEntry) {
        setEditor({ id: entry.id, originalText: entry.text, text: entry.text });
      },
      setEditorText(text: string) {
        setEditor((current) => (current ? { ...current, text } : null));
      },
      closeEditor() {
        if (!saving) setEditor(null);
      },
      async saveEditor() {
        if (!editor || saving || !canSaveHistoryEdit(editor.originalText, editor.text)) {
          return false;
        }
        setSaving(true);
        try {
          await updateHistoryText(editor.id, editor.text.trim());
          setEditor(null);
          return true;
        } catch (error) {
          fail(error);
          return false;
        } finally {
          setSaving(false);
        }
      },
      exportAudio(entry: HistoryEntry) {
        if (!entry.hasAudio) return;
        const filterKey = recordingFilterKeyForExtension(entry.audioExtension);
        exportHistoryAudio(entry.id, {
          title: t("history.exportDialog.recordingTitle"),
          defaultName: defaultAudioExportFilename(entry.createdAt),
          filterName: t(`history.exportDialog.${filterKey}`),
        })
          .then((saved) => {
            if (saved) toast.success(t("history.exportedRecording"));
          })
          .catch(fail);
      },
      async retranscribe(entry: HistoryEntry) {
        if (!entry.hasAudio || retranscribingIds.has(entry.id)) return;
        setRetranscribingIds((current) => {
          const next = new Set(current);
          next.add(entry.id);
          return next;
        });
        try {
          await retranscribeHistory(entry.id);
          toast.success(t("history.retranscribed"));
        } catch (error) {
          fail(error);
        } finally {
          setRetranscribingIds((current) => {
            const next = new Set(current);
            next.delete(entry.id);
            return next;
          });
        }
      },
      exportSelected() {
        if (!selection || selection.size === 0) return;
        const selected = shownEntries.filter((entry) => selection.has(entry.id));
        if (selected.length === 0) return;
        const items = buildArchiveExportItems(selected);
        const originalTemplate = t("history.exportOriginal", { text: "{text}" });
        exportHistoryArchive(items, originalTemplate, {
          title: t("history.exportDialog.archiveTitle"),
          defaultName: defaultArchiveExportFilename(),
          filterName: t("history.exportDialog.archiveFilter"),
        })
          .then((saved) => {
            if (saved) toast.success(t("history.exportedArchive"));
          })
          .catch(fail);
      },
      reportAudioError: failAudio,
      remove(entry: HistoryEntry) {
        remove(new Set([entry.id]));
      },
      removeAll() {
        clearHistory().catch(fail);
        setSelection(null);
      },
      startSelecting() {
        setSelection(new Set());
      },
      toggle(entry: HistoryEntry) {
        setSelection((current) => {
          const next = new Set(current);
          if (!next.delete(entry.id)) next.add(entry.id);
          return next;
        });
      },
      toggleAll() {
        setSelection((current) =>
          current && shown.every((id) => current.has(id)) ? new Set() : new Set(shown),
        );
      },
      removeSelected() {
        if (selection) remove(selection);
        setSelection(null);
      },
      stopSelecting() {
        setSelection(null);
      },
    },
  };
}
