import type { Problem } from "./problem.ts";
import type { HistoryEntry } from "../services/history.ts";

export type HistoryFilter = "all" | HistoryEntry["kind"];

export const HISTORY_FILTERS: readonly HistoryFilter[] = ["all", "dictation", "translate", "ask"];

export const LONG_HISTORY_ENTRY_CHARS = 220;

export type HistoryRowLayout = {
  isLong: boolean;
  actionsPlacement: "audio" | "meta";
  showMetaRow: boolean;
};

export function isFailedHistoryEntry(entry: Pick<HistoryEntry, "text" | "failedReason">): boolean {
  return Boolean(entry.failedReason) && !entry.text.trim();
}

export function shouldShowNotInsertedBadge(
  entry: Pick<HistoryEntry, "kind" | "inserted" | "failedReason">,
): boolean {
  return entry.kind !== "ask" && !entry.inserted && !entry.failedReason;
}

export function resolveHistoryRowLayout(
  entry: Pick<
    HistoryEntry,
    "kind" | "text" | "originalText" | "app" | "inserted" | "answer" | "hasAudio" | "failedReason"
  >,
): HistoryRowLayout {
  const isLong =
    entry.text.length > LONG_HISTORY_ENTRY_CHARS ||
    (entry.originalText?.length ?? 0) > LONG_HISTORY_ENTRY_CHARS;
  const hasMeta =
    entry.kind === "translate" ||
    Boolean(entry.app) ||
    shouldShowNotInsertedBadge(entry) ||
    Boolean(entry.answer) ||
    isLong;
  return {
    isLong,
    actionsPlacement: entry.hasAudio ? "audio" : "meta",
    showMetaRow: !entry.hasAudio || hasMeta,
  };
}

export function hasOriginalText(entry: Pick<HistoryEntry, "kind" | "originalText">): boolean {
  return entry.kind === "translate" && Boolean(entry.originalText?.trim());
}

export function canEditHistoryEntry(entry: { kind: HistoryEntry["kind"]; text?: string }): boolean {
  if (entry.kind === "ask") return false;
  return entry.text === undefined || Boolean(entry.text.trim());
}

export function historyCopyText(entry: Pick<HistoryEntry, "text" | "answer">): string {
  return entry.answer ?? entry.text;
}

export function matchesHistoryEntry(
  entry: Pick<HistoryEntry, "kind" | "text" | "originalText" | "answer" | "app">,
  filter: HistoryFilter,
  query: string,
): boolean {
  if (filter !== "all" && entry.kind !== filter) return false;
  const wanted = query.trim().toLowerCase();
  if (!wanted) return true;
  const searchable =
    `${entry.text} ${entry.originalText ?? ""} ${entry.answer ?? ""} ${entry.app ?? ""}`.toLowerCase();
  return searchable.includes(wanted);
}

export function isDictatedStatsEntry(
  entry: Pick<HistoryEntry, "kind"> & Partial<Pick<HistoryEntry, "text" | "failedReason">>,
): boolean {
  if (entry.failedReason && !(entry.text ?? "").trim()) return false;
  return entry.kind === "dictation" || entry.kind === "translate";
}

export function readHistoryProblem(error: unknown): Problem | null {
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

export type HistoryLoadResult = {
  entries: readonly HistoryEntry[];
  failure: Problem | null;
};

export async function fetchHistoryState(
  list: () => Promise<readonly HistoryEntry[]>,
  previousEntries: readonly HistoryEntry[] = [],
): Promise<HistoryLoadResult> {
  try {
    return { entries: await list(), failure: null };
  } catch (error) {
    const failure = readHistoryProblem(error);
    return { entries: previousEntries, failure };
  }
}

export type HistoryEmptyView = "unavailable" | "empty" | "noMatch" | "noneOfKind" | null;

export function resolveHistoryEmptyView({
  hasEntries,
  hasDays,
  query,
  failure,
}: {
  hasEntries: boolean;
  hasDays: boolean;
  query: string;
  failure: Problem | null;
}): HistoryEmptyView {
  if (!hasEntries) {
    return failure ? "unavailable" : "empty";
  }
  if (!hasDays) {
    return query.trim() ? "noMatch" : "noneOfKind";
  }
  return null;
}

export type HistoryHighlight = {
  id: string;
  seq: number;
};

export type HistoryFocusScheduler<TFrame = number, TTimer = ReturnType<typeof setTimeout>> = {
  requestFrame: (callback: () => void) => TFrame;
  cancelFrame: (handle: TFrame) => void;
  setTimeout: (callback: () => void, ms: number) => TTimer;
  cancelTimeout: (handle: TTimer) => void;
};

export function createHistoryFocusCoordinator<
  TFrame = number,
  TTimer = ReturnType<typeof setTimeout>,
>(options: {
  durationMs: number;
  scheduler: HistoryFocusScheduler<TFrame, TTimer>;
  onScrollTo: (id: string) => void;
  onHighlightChange: (id: string | null) => void;
  onFocusHandled?: () => void;
}) {
  let frame: TFrame | null = null;
  let timer: TTimer | null = null;
  let highlightedId: string | null = null;

  const cancelPending = () => {
    if (frame !== null) {
      options.scheduler.cancelFrame(frame);
      frame = null;
    }
    if (timer !== null) {
      options.scheduler.cancelTimeout(timer);
      timer = null;
    }
  };

  return {
    syncFocusedEntry(focusedEntryId: string | null) {
      if (!focusedEntryId) return;
      cancelPending();
      highlightedId = focusedEntryId;
      options.onHighlightChange(highlightedId);
      frame = options.scheduler.requestFrame(() => {
        frame = null;
        options.onScrollTo(focusedEntryId);
      });
      timer = options.scheduler.setTimeout(() => {
        timer = null;
        if (highlightedId === focusedEntryId) {
          highlightedId = null;
          options.onHighlightChange(null);
        }
      }, options.durationMs);
      options.onFocusHandled?.();
    },
    dispose() {
      cancelPending();
    },
  };
}
