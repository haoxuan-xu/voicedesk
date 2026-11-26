import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import {
  canSubmitWordDraft,
  hasConflictingWord,
  matchesDictionaryQuery,
  mergeAliases,
  resolveDictionaryViewState,
  type DictionaryEditorDraft,
} from "@/lib/dictionary";
import { canClearLearningData, matchesLearningCandidate } from "@/lib/learning";
import {
  addWord,
  cancelDictionaryImport,
  clearWords,
  confirmDictionaryImport,
  exportDictionary,
  getDictionaryLoadFailure,
  getWords,
  loadDictionary,
  previewDictionaryImport,
  removeWord,
  removeWords,
  subscribeDictionary,
  updateWord,
  type DictionaryFileFormat,
  type DictionaryImportPreview,
  type DictionaryWord,
} from "@/services/dictionary";
import {
  acceptLearningCandidate,
  clearLearningData,
  getLearningLoadFailure,
  getLearningState,
  loadLearningState,
  rejectLearningCandidate,
  subscribeLearning,
} from "@/services/learning";

export type DictionaryFilter = "all" | DictionaryWord["source"];

export function useDictionary() {
  const words = useSyncExternalStore(subscribeDictionary, getWords);
  const dictionaryFailure = useSyncExternalStore(subscribeDictionary, getDictionaryLoadFailure);
  const learning = useSyncExternalStore(subscribeLearning, getLearningState);
  const learningFailure = useSyncExternalStore(subscribeLearning, getLearningLoadFailure);
  const [filter, setFilter] = useState<DictionaryFilter>("all");
  const [query, setQuery] = useState("");
  const [editor, setEditor] = useState<DictionaryEditorDraft | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [importPreview, setImportPreview] = useState<DictionaryImportPreview | null>(null);
  const [importConfirming, setImportConfirming] = useState(false);
  const [pendingBusyId, setPendingBusyId] = useState<string | null>(null);
  const [selection, setSelection] = useState<ReadonlySet<string> | null>(null);

  useEffect(() => {
    void loadDictionary();
    void loadLearningState();
  }, []);

  const shown = useMemo(
    () =>
      words.filter(
        (word) =>
          (filter === "all" || word.source === filter) && matchesDictionaryQuery(word, query),
      ),
    [words, filter, query],
  );

  const pendingShown = useMemo(
    () => learning.pending.filter((candidate) => matchesLearningCandidate(candidate, query)),
    [learning.pending, query],
  );

  const count = (source: DictionaryWord["source"]) =>
    words.filter((word) => word.source === source).length;

  const learnedCount = count("learned");
  const counts = { all: words.length, manual: count("manual"), learned: learnedCount };
  const hasMatchedInTab =
    filter === "learned" ? shown.length > 0 || pendingShown.length > 0 : shown.length > 0;
  const viewState = resolveDictionaryViewState({
    filter,
    counts,
    pendingCount: learning.pending.length,
    hasMatchedInTab,
    dictionaryFailure,
    learningFailure,
  });
  const isEditorConflict = editor !== null && hasConflictingWord(words, editor.text, editor.id);
  const canSubmitEditor = editor !== null && !submitting && canSubmitWordDraft(editor, words);

  return {
    state: {
      filter,
      query,
      words: shown,
      pending: pendingShown,
      pendingCount: learning.pending.length,
      learningTotalRecords: learning.totalRecords,
      canClearLearning: canClearLearningData(learnedCount, learning.totalRecords),
      pendingBusyId,
      counts,
      dictionaryFailure,
      learningFailure,
      emptyView: viewState.emptyView,
      showLearningUnavailableBanner: viewState.showLearningUnavailableBanner,
      editor,
      submitting,
      importPreview,
      importConfirming,
      isEditorConflict,
      canSubmitEditor,
      selection,
      isAllSelected:
        selection !== null && shown.length > 0 && shown.every((word) => selection.has(word.id)),
    },
    actions: {
      filter(next: DictionaryFilter) {
        setFilter(next);
        setSelection((current) => current && new Set());
      },
      search(next: string) {
        setQuery(next);
        setSelection((current) => current && new Set());
      },
      startAdding() {
        setEditor({ id: null, text: "", aliases: [], aliasInput: "" });
      },
      startEditing(word: DictionaryWord) {
        setEditor({
          id: word.id,
          text: word.text,
          aliases: [...word.aliases],
          aliasInput: "",
        });
      },
      setEditorText(text: string) {
        setEditor((current) => (current ? { ...current, text } : null));
      },
      setAliasInput(aliasInput: string) {
        setEditor((current) => (current ? { ...current, aliasInput } : null));
      },
      commitAliasInput() {
        setEditor((current) => {
          if (!current) return null;
          const aliases = mergeAliases(current.text, current.aliases, current.aliasInput);
          return { ...current, aliases, aliasInput: "" };
        });
      },
      removeAlias(target: string) {
        setEditor((current) =>
          current
            ? { ...current, aliases: current.aliases.filter((alias) => alias !== target) }
            : null,
        );
      },
      closeEditor() {
        if (!submitting) setEditor(null);
      },
      async saveEditor() {
        if (!editor || submitting || !canSubmitWordDraft(editor, words)) return false;
        const text = editor.text.trim();
        const aliases = mergeAliases(text, editor.aliases, editor.aliasInput);
        setSubmitting(true);
        try {
          if (editor.id === null) {
            await addWord(text, aliases);
          } else {
            await updateWord(editor.id, text, aliases);
          }
          setEditor(null);
          return true;
        } finally {
          setSubmitting(false);
        }
      },
      async acceptCandidate(id: string) {
        setPendingBusyId(id);
        try {
          await acceptLearningCandidate(id);
        } finally {
          setPendingBusyId((current) => (current === id ? null : current));
        }
      },
      async rejectCandidate(id: string) {
        setPendingBusyId(id);
        try {
          await rejectLearningCandidate(id);
        } finally {
          setPendingBusyId((current) => (current === id ? null : current));
        }
      },
      async clearLearning() {
        await clearLearningData();
        setSelection(null);
      },
      remove: removeWord,
      async removeAll() {
        await clearWords();
        setSelection(null);
      },
      async startImport(title: string, filterName: string) {
        const result = await previewDictionaryImport(title, filterName);
        if (result.kind === "ready") {
          setImportPreview(result.preview);
        }
        return result;
      },
      async confirmImport() {
        if (!importPreview || importConfirming) return null;
        setImportConfirming(true);
        try {
          const outcome = await confirmDictionaryImport(importPreview.token);
          setImportPreview(null);
          return outcome;
        } finally {
          setImportConfirming(false);
        }
      },
      cancelImport() {
        if (importConfirming) return;
        const token = importPreview?.token;
        setImportPreview(null);
        if (token) {
          void cancelDictionaryImport(token).catch(() => {});
        }
      },
      exportWords(
        format: DictionaryFileFormat,
        options: { title: string; defaultName: string; filterName: string },
      ) {
        return exportDictionary(format, options);
      },
      startSelecting() {
        setSelection(new Set());
      },
      toggle(id: string) {
        setSelection((current) => {
          const next = new Set(current);
          if (!next.delete(id)) next.add(id);
          return next;
        });
      },
      toggleAll() {
        setSelection((current) =>
          current && shown.every((word) => current.has(word.id))
            ? new Set()
            : new Set(shown.map((word) => word.id)),
        );
      },
      async removeSelected() {
        if (!selection?.size) {
          setSelection(null);
          return;
        }
        await removeWords(selection);
        setSelection(null);
      },
      stopSelecting() {
        setSelection(null);
      },
    },
  };
}
