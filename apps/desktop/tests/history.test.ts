import assert from "node:assert/strict";
import { test } from "node:test";
import {
  HISTORY_FILTERS,
  LONG_HISTORY_ENTRY_CHARS,
  canEditHistoryEntry,
  createHistoryFocusCoordinator,
  fetchHistoryState,
  hasOriginalText,
  historyCopyText,
  isDictatedStatsEntry,
  isFailedHistoryEntry,
  matchesHistoryEntry,
  readHistoryProblem,
  resolveHistoryEmptyView,
  resolveHistoryRowLayout,
  shouldShowNotInsertedBadge,
} from "../src/lib/history.ts";
import { dictationEventAddsHistory } from "../src/lib/historyEvents.ts";
import type { Problem } from "../src/lib/problem.ts";
import type { HistoryEntry } from "../src/services/history.ts";

const dictationEntry: HistoryEntry = {
  id: "1",
  kind: "dictation",
  text: "Meet at noon.",
  originalText: null,
  createdAt: 1000,
  durationMs: 2000,
  hasAudio: false,
  inserted: true,
};

const translationEntry: HistoryEntry = {
  id: "2",
  kind: "translate",
  text: "正午に会いましょう。",
  originalText: "Let us meet at noon.",
  createdAt: 2000,
  durationMs: 3000,
  hasAudio: false,
  inserted: true,
};

const askEntry: HistoryEntry = {
  id: "3",
  kind: "ask",
  text: "Summarize this",
  answer: "Short summary.",
  createdAt: 3000,
  durationMs: 1500,
  hasAudio: false,
  inserted: true,
};

test("places entry actions on the audio row when audio exists and omits an empty meta row", () => {
  assert.deepEqual(resolveHistoryRowLayout({ ...dictationEntry, hasAudio: true }), {
    isLong: false,
    actionsPlacement: "audio",
    showMetaRow: false,
  });

  assert.deepEqual(resolveHistoryRowLayout(dictationEntry), {
    isLong: false,
    actionsPlacement: "meta",
    showMetaRow: true,
  });
  assert.deepEqual(resolveHistoryRowLayout(translationEntry), {
    isLong: false,
    actionsPlacement: "meta",
    showMetaRow: true,
  });

  assert.deepEqual(resolveHistoryRowLayout({ ...translationEntry, hasAudio: true }), {
    isLong: false,
    actionsPlacement: "audio",
    showMetaRow: true,
  });
  assert.deepEqual(resolveHistoryRowLayout({ ...dictationEntry, hasAudio: true, app: "Notes" }), {
    isLong: false,
    actionsPlacement: "audio",
    showMetaRow: true,
  });
  assert.deepEqual(
    resolveHistoryRowLayout({ ...dictationEntry, hasAudio: true, inserted: false }),
    {
      isLong: false,
      actionsPlacement: "audio",
      showMetaRow: true,
    },
  );
  assert.deepEqual(resolveHistoryRowLayout({ ...askEntry, hasAudio: true }), {
    isLong: false,
    actionsPlacement: "audio",
    showMetaRow: true,
  });
  assert.deepEqual(
    resolveHistoryRowLayout({
      ...askEntry,
      hasAudio: true,
      answer: undefined,
      inserted: false,
    }),
    {
      isLong: false,
      actionsPlacement: "audio",
      showMetaRow: false,
    },
  );
  assert.deepEqual(
    resolveHistoryRowLayout({
      ...dictationEntry,
      hasAudio: true,
      text: "a".repeat(LONG_HISTORY_ENTRY_CHARS + 1),
    }),
    {
      isLong: true,
      actionsPlacement: "audio",
      showMetaRow: true,
    },
  );
  assert.deepEqual(
    resolveHistoryRowLayout({
      ...translationEntry,
      hasAudio: true,
      originalText: "a".repeat(LONG_HISTORY_ENTRY_CHARS + 1),
    }),
    {
      isLong: true,
      actionsPlacement: "audio",
      showMetaRow: true,
    },
  );
});

test("omits the not-inserted badge for ask and failed entries while keeping it for dictation and translation", () => {
  assert.equal(shouldShowNotInsertedBadge({ ...askEntry, inserted: false }), false);
  assert.equal(shouldShowNotInsertedBadge({ ...askEntry, inserted: true }), false);
  assert.equal(shouldShowNotInsertedBadge({ ...dictationEntry, inserted: false }), true);
  assert.equal(shouldShowNotInsertedBadge({ ...dictationEntry, inserted: true }), false);
  assert.equal(shouldShowNotInsertedBadge({ ...translationEntry, inserted: false }), true);
  assert.equal(shouldShowNotInsertedBadge({ ...translationEntry, inserted: true }), false);
  assert.equal(
    shouldShowNotInsertedBadge({
      ...dictationEntry,
      text: "",
      inserted: false,
      failedReason: "asr_engine",
    }),
    false,
  );

  const failedEntry: HistoryEntry = {
    ...dictationEntry,
    text: "",
    hasAudio: true,
    inserted: false,
    failedReason: "asr_engine",
  };
  assert.equal(isFailedHistoryEntry(failedEntry), true);
  assert.equal(isFailedHistoryEntry(dictationEntry), false);
  assert.equal(isDictatedStatsEntry(failedEntry), false);
  assert.equal(canEditHistoryEntry(failedEntry), false);
  assert.equal(canEditHistoryEntry(dictationEntry), true);
  assert.equal(canEditHistoryEntry(askEntry), false);
});

test("distinguishes dictation, translation, and ask entries in filters, search, copy, and stats", () => {
  assert.deepEqual(HISTORY_FILTERS, ["all", "dictation", "translate", "ask"]);

  assert.equal(hasOriginalText(dictationEntry), false);
  assert.equal(hasOriginalText(translationEntry), true);
  assert.equal(hasOriginalText({ ...translationEntry, originalText: "   " }), false);
  assert.equal(hasOriginalText(askEntry), false);

  assert.equal(historyCopyText(dictationEntry), "Meet at noon.");
  assert.equal(historyCopyText(translationEntry), "正午に会いましょう。");
  assert.equal(historyCopyText(askEntry), "Short summary.");

  assert.equal(isDictatedStatsEntry(dictationEntry), true);
  assert.equal(isDictatedStatsEntry(translationEntry), true);
  assert.equal(isDictatedStatsEntry(askEntry), false);

  assert.equal(matchesHistoryEntry(translationEntry, "all", ""), true);
  assert.equal(matchesHistoryEntry(translationEntry, "translate", ""), true);
  assert.equal(matchesHistoryEntry(translationEntry, "dictation", ""), false);
  assert.equal(matchesHistoryEntry(translationEntry, "all", "正午"), true);
  assert.equal(matchesHistoryEntry(translationEntry, "translate", "meet at noon"), true);
  assert.equal(matchesHistoryEntry(translationEntry, "translate", "unrelated"), false);
});

test("refreshes history on completed and failed dictations including audio-only failures", () => {
  assert.equal(dictationEventAddsHistory({ kind: "completed" }), true);
  assert.equal(
    dictationEventAddsHistory({ kind: "failed", text: "recognised but not inserted" }),
    true,
  );
  assert.equal(dictationEventAddsHistory({ kind: "failed", text: "" }), true);
  assert.equal(dictationEventAddsHistory({ kind: "failed", text: null }), true);
  assert.equal(dictationEventAddsHistory({ kind: "failed" }), true);
  assert.equal(dictationEventAddsHistory({ kind: "cancelled" }), false);
  assert.equal(dictationEventAddsHistory({ kind: "state" }), false);
});

test("preserves backend storage problems on history load while ignoring missing-runtime preview errors", async () => {
  const storageProblem: Problem = { reason: "storage", permission: null };

  assert.deepEqual(readHistoryProblem(storageProblem), storageProblem);
  assert.equal(readHistoryProblem(new TypeError("Cannot read properties of undefined")), null);
  assert.equal(readHistoryProblem("plain string"), null);
  assert.equal(readHistoryProblem(null), null);

  const failed = await fetchHistoryState(async () => {
    throw storageProblem;
  });
  assert.deepEqual(failed, { entries: [], failure: storageProblem });
  assert.equal(
    resolveHistoryEmptyView({
      hasEntries: false,
      hasDays: false,
      query: "",
      failure: failed.failure,
    }),
    "unavailable",
  );

  const preview = await fetchHistoryState(async () => {
    throw new TypeError("Native runtime unavailable");
  });
  assert.deepEqual(preview, { entries: [], failure: null });
  assert.equal(
    resolveHistoryEmptyView({
      hasEntries: false,
      hasDays: false,
      query: "",
      failure: preview.failure,
    }),
    "empty",
  );

  const recovered = await fetchHistoryState(async () => [dictationEntry], failed.entries);
  assert.deepEqual(recovered, { entries: [dictationEntry], failure: null });
  assert.equal(
    resolveHistoryEmptyView({
      hasEntries: true,
      hasDays: true,
      query: "",
      failure: recovered.failure,
    }),
    null,
  );
  assert.equal(
    resolveHistoryEmptyView({
      hasEntries: true,
      hasDays: false,
      query: "needle",
      failure: null,
    }),
    "noMatch",
  );
  assert.equal(
    resolveHistoryEmptyView({
      hasEntries: true,
      hasDays: false,
      query: "   ",
      failure: null,
    }),
    "noneOfKind",
  );
});

test("history focus scrolls and clears highlight after timeout even when onFocusHandled clears focusedEntryId immediately", () => {
  type Cleanup = (() => void) | undefined;
  type EffectSlot = { deps: readonly unknown[] | null; cleanup: Cleanup };

  function createEffectHarness<TProps>(
    renderBody: (
      props: TProps,
      useEffect: (effect: () => Cleanup, deps: readonly unknown[]) => void,
    ) => void,
  ) {
    const slots: EffectSlot[] = [];
    let rendering = false;
    const queued: TProps[] = [];
    const depsChanged = (prev: readonly unknown[] | null, next: readonly unknown[]) =>
      prev === null ||
      prev.length !== next.length ||
      next.some((value, i) => !Object.is(value, prev[i]));

    const runRender = (props: TProps) => {
      let cursor = 0;
      const pendingEffects: { slot: EffectSlot; effect: () => Cleanup }[] = [];
      renderBody(props, (effect, deps) => {
        const index = cursor++;
        const slot = (slots[index] ??= { deps: null, cleanup: undefined });
        if (depsChanged(slot.deps, deps)) {
          slot.deps = deps;
          pendingEffects.push({ slot, effect });
        }
      });
      for (const { slot, effect } of pendingEffects) {
        slot.cleanup?.();
        slot.cleanup = effect();
      }
    };

    return {
      render(props: TProps) {
        if (rendering) {
          queued.push(props);
          return;
        }
        rendering = true;
        try {
          runRender(props);
          while (queued.length > 0) {
            runRender(queued.shift()!);
          }
        } finally {
          rendering = false;
        }
      },
      unmount() {
        for (const slot of slots) {
          slot.cleanup?.();
          slot.cleanup = undefined;
        }
      },
    };
  }

  function createFakeScheduler() {
    let nextHandle = 1;
    const frames = new Map<number, () => void>();
    const timers = new Map<number, { fn: () => void; ms: number }>();
    return {
      frames,
      timers,
      scheduler: {
        requestFrame(cb: () => void) {
          const id = nextHandle++;
          frames.set(id, cb);
          return id;
        },
        cancelFrame(id: number) {
          frames.delete(id);
        },
        setTimeout(cb: () => void, ms: number) {
          const id = nextHandle++;
          timers.set(id, { fn: cb, ms });
          return id;
        },
        cancelTimeout(id: number) {
          timers.delete(id);
        },
      },
    };
  }

  {
    const { frames, timers, scheduler } = createFakeScheduler();
    const scrolled: string[] = [];
    let highlightedId: string | null = null;
    const legacy = createEffectHarness<string | null>((focusedEntryId, useEffect) => {
      useEffect(() => {
        if (!focusedEntryId) return;
        highlightedId = focusedEntryId;
        const frame = scheduler.requestFrame(() => scrolled.push(focusedEntryId));
        const timer = scheduler.setTimeout(() => {
          if (highlightedId === focusedEntryId) highlightedId = null;
        }, 2400);
        legacy.render(null);
        return () => {
          scheduler.cancelFrame(frame);
          scheduler.cancelTimeout(timer);
        };
      }, [focusedEntryId]);
    });
    legacy.render("h-42");
    assert.equal(frames.size, 0, "legacy effect cleanup cancelled the scroll frame");
    assert.equal(timers.size, 0, "legacy effect cleanup cleared the highlight expiry timer");
    assert.deepEqual(scrolled, []);
    assert.equal(highlightedId, "h-42", "legacy highlight stayed stuck permanently");
  }

  {
    const { frames, timers, scheduler } = createFakeScheduler();
    const scrolled: string[] = [];
    const highlights: (string | null)[] = [];
    let highlightedId: string | null = null;

    const fixed = createEffectHarness<string | null>((focusedEntryId, useEffect) => {
      useEffect(() => () => coordinator.dispose(), []);
      useEffect(() => {
        if (!focusedEntryId) return;
        coordinator.syncFocusedEntry(focusedEntryId);
        return undefined;
      }, [focusedEntryId]);
    });

    const coordinator = createHistoryFocusCoordinator({
      durationMs: 2400,
      scheduler,
      onScrollTo(id) {
        scrolled.push(id);
      },
      onHighlightChange(id) {
        highlightedId = id;
        highlights.push(id);
      },
      onFocusHandled() {
        fixed.render(null);
      },
    });

    fixed.render("h-42");

    assert.equal(frames.size, 1, "scroll frame must survive focusedEntryId clearing to null");
    assert.equal(timers.size, 1, "highlight timer must survive focusedEntryId clearing to null");

    for (const [id, fn] of frames.entries()) {
      frames.delete(id);
      fn();
    }
    assert.deepEqual(scrolled, ["h-42"]);

    const [timerId, timerEntry] = timers.entries().next().value!;
    assert.equal(timerEntry.ms, 2400);
    timers.delete(timerId);
    timerEntry.fn();
    assert.equal(highlightedId, null);
    assert.deepEqual(highlights, ["h-42", null]);

    fixed.render("h-99");
    fixed.render("h-100");
    assert.equal(frames.size, 1);
    assert.equal(timers.size, 1);
    fixed.unmount();
    assert.equal(frames.size, 0);
    assert.equal(timers.size, 0);
  }
});
