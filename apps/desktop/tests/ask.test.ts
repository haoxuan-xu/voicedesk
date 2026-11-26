import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  isAskCardGenerating,
  parseAskCardPreviewState,
  shouldAutoScrollAskBody,
  shouldStartAskCardDrag,
  summarizeAsk,
  unsetAskHotkey,
  visibleAskInactiveReason,
} from "../src/lib/ask.ts";
import { filterLlmModelsByCapability, summarizeLlmCapabilities } from "../src/lib/correction.ts";
import { canEditHistoryEntry } from "../src/lib/history.ts";
import {
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
} from "../src/lib/platformCapabilities.ts";
import type { PlatformInitialHotkeys } from "../src/lib/translation.ts";
import type { LlmCapability, LlmModel } from "../src/services/dictation.ts";

const PRODUCT = JSON.parse(
  readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
) as {
  app: {
    askCard: {
      width: number;
      minHeight: number;
      maxHeight: number;
      questionMaxHeight: number;
      bottomOffset: number;
      copiedFeedbackMs: number;
      autoScrollThresholdPx: number;
    };
  };
  dictation: { initialSettings: { hotkeys: PlatformInitialHotkeys } };
};

function llm(
  id: string,
  available: boolean,
  capabilities: LlmCapability[] = ["correct", "translate", "ask"],
): LlmModel {
  return {
    id,
    name: id,
    customName: null,
    engine: "test",
    providedBySystem: false,
    runsInCloud: false,
    custom: false,
    presetId: null,
    endpoint: null,
    remoteModel: null,
    secretKey: null,
    hasSecret: false,
    isLocalService: false,
    sizeBytes: 0,
    files: [],
    state: available ? "installed" : "notInstalled",
    downloadedBytes: 0,
    license: null,
    capabilities,
    recommendedFor: [],
    available,
    unavailableReason: available ? null : "modelNotReady",
  };
}

test("summarizeAsk tracks model availability, active selection, and visible inactive notice", () => {
  const noModels = summarizeAsk({ models: [], selectedModelId: null });
  assert.equal(noModels.availability, "none");
  assert.equal(noModels.inactiveReason, "noModels");
  assert.equal(visibleAskInactiveReason(noModels.inactiveReason), null);

  const allDown = summarizeAsk({ models: [llm("qwen", false)], selectedModelId: null });
  assert.equal(allDown.availability, "allUnavailable");
  assert.equal(allDown.inactiveReason, "allUnavailable");
  assert.equal(visibleAskInactiveReason(allDown.inactiveReason), null);

  const unselected = summarizeAsk({ models: [llm("qwen", true)], selectedModelId: "  " });
  assert.equal(unselected.availability, "hasAvailable");
  assert.equal(unselected.activeModelId, null);
  assert.equal(unselected.inactiveReason, "noModelSelected");
  assert.equal(visibleAskInactiveReason(unselected.inactiveReason), "noModelSelected");

  const unavailableSelection = summarizeAsk({
    models: [llm("qwen", true), llm("offline", false)],
    selectedModelId: "offline",
  });
  assert.equal(unavailableSelection.inactiveReason, "selectedUnavailable");
  assert.equal(visibleAskInactiveReason(unavailableSelection.inactiveReason), null);

  const ready = summarizeAsk({
    models: [llm("qwen", true)],
    selectedModelId: " qwen ",
  });
  assert.equal(ready.activeModelId, "qwen");
  assert.equal(ready.inactiveReason, null);
});

test("ask capability filtering excludes translation-only models and summarizes every capability set", () => {
  const catalog = [
    llm("hy-mt2", true, ["translate"]),
    llm("qwen3.5", true, ["correct", "translate", "ask"]),
    llm("ask-only", true, ["ask"]),
  ];
  assert.deepEqual(
    filterLlmModelsByCapability(catalog, "ask").map((model) => model.id),
    ["qwen3.5", "ask-only"],
  );

  assert.equal(summarizeLlmCapabilities([]), null);
  assert.equal(summarizeLlmCapabilities(["correct"]), "correct");
  assert.equal(summarizeLlmCapabilities(["translate"]), "translate");
  assert.equal(summarizeLlmCapabilities(["ask"]), "ask");
  assert.equal(summarizeLlmCapabilities(["correct", "translate"]), "both");
  assert.equal(summarizeLlmCapabilities(["correct", "ask"]), "correctAsk");
  assert.equal(summarizeLlmCapabilities(["translate", "ask"]), "translateAsk");
  assert.equal(summarizeLlmCapabilities(["correct", "translate", "ask"]), "all");
});

test("unsetAskHotkey derives triggerMode from product config per platform", () => {
  const mac = unsetAskHotkey(PRODUCT.dictation.initialSettings.hotkeys, {
    platform: "macos",
    shortcuts: FULL_SHORTCUT_CAPABILITIES,
  });
  assert.deepEqual(mac, {
    id: "ask",
    modifiers: [],
    key: null,
    triggerMode: "toggle-on-press",
  });

  const wayland = unsetAskHotkey(PRODUCT.dictation.initialSettings.hotkeys, {
    platform: "linux",
    shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
  });
  assert.equal(wayland?.triggerMode, "toggle-on-press");
  assert.equal(
    unsetAskHotkey(PRODUCT.dictation.initialSettings.hotkeys, {
      platform: "unknown",
      shortcuts: FULL_SHORTCUT_CAPABILITIES,
    }),
    null,
  );
});

test("ask card helpers track generation state, configured auto-scroll threshold, history editing, preview states, and config", () => {
  assert.equal(isAskCardGenerating({ kind: "hidden" }), false);
  assert.equal(isAskCardGenerating({ kind: "thinking", question: "Q" }), true);
  assert.equal(isAskCardGenerating({ kind: "streaming", question: "Q", answer: "A" }), true);
  assert.equal(
    isAskCardGenerating({ kind: "done", question: "Q", answer: "A", truncated: false }),
    false,
  );
  assert.equal(
    isAskCardGenerating({
      kind: "error",
      question: "Q",
      problem: { reason: "network", permission: null },
      canOpenSettings: false,
    }),
    false,
  );

  const cfg = PRODUCT.app.askCard;
  assert.equal("blurCloseDelayMs" in cfg, false);
  assert.ok(cfg.width > 0);
  assert.ok(cfg.minHeight > 0);
  assert.ok(cfg.maxHeight >= cfg.minHeight);
  assert.ok(cfg.questionMaxHeight > 0 && cfg.questionMaxHeight < cfg.maxHeight);
  assert.ok(cfg.bottomOffset >= 0);
  assert.ok(cfg.copiedFeedbackMs > 0);
  assert.ok(cfg.autoScrollThresholdPx > 0);

  assert.equal(
    shouldAutoScrollAskBody({
      scrollTop: 400 - 200 - cfg.autoScrollThresholdPx,
      clientHeight: 200,
      scrollHeight: 400,
      thresholdPx: cfg.autoScrollThresholdPx,
    }),
    true,
  );
  assert.equal(
    shouldAutoScrollAskBody({
      scrollTop: 400 - 200 - cfg.autoScrollThresholdPx - 1,
      clientHeight: 200,
      scrollHeight: 400,
      thresholdPx: cfg.autoScrollThresholdPx,
    }),
    false,
  );

  assert.equal(canEditHistoryEntry({ kind: "dictation" }), true);
  assert.equal(canEditHistoryEntry({ kind: "translate" }), true);
  assert.equal(canEditHistoryEntry({ kind: "ask" }), false);

  assert.deepEqual(parseAskCardPreviewState("?preview=thinking&q=Hello"), {
    kind: "thinking",
    question: "Hello",
  });
  assert.deepEqual(parseAskCardPreviewState("?preview=truncated&q=Q&a=A"), {
    kind: "done",
    question: "Q",
    answer: "A",
    truncated: true,
  });
  assert.equal(parseAskCardPreviewState(""), null);
});

test("shouldStartAskCardDrag allows primary single clicks on header content and rejects buttons, no-drag containers, scrollbars, or modified clicks", () => {
  const plainElement = { closest: () => null };
  const buttonChild = {
    closest: (selector: string) => (selector.includes("button") ? { tagName: "BUTTON" } : null),
  };
  const noDragContainer = {
    closest: (selector: string) =>
      selector.includes("[data-no-drag]") ? { tagName: "DIV" } : null,
  };
  const textInsideButton = { parentElement: buttonChild };
  const textInsideHeading = { parentElement: plainElement };
  const ltrScrollableQuestion = {
    closest: () => null,
    clientHeight: 72,
    scrollHeight: 160,
    clientWidth: 320,
    offsetWidth: 332,
    clientLeft: 0,
    getBoundingClientRect: () => ({ left: 40 }),
  };
  const rtlScrollableQuestion = {
    ...ltrScrollableQuestion,
    clientLeft: 12,
  };

  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: plainElement }), true);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: textInsideHeading }), true);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: null }), true);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: buttonChild }), false);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: textInsideButton }), false);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 1, target: noDragContainer }), false);
  assert.equal(shouldStartAskCardDrag({ button: 1, detail: 1, target: plainElement }), false);
  assert.equal(shouldStartAskCardDrag({ button: 2, detail: 1, target: plainElement }), false);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 0, target: plainElement }), false);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 2, target: plainElement }), false);
  assert.equal(shouldStartAskCardDrag({ button: 0, detail: 3, target: plainElement }), false);
  assert.equal(
    shouldStartAskCardDrag({ button: 0, detail: 1, altKey: true, target: plainElement }),
    false,
  );
  assert.equal(
    shouldStartAskCardDrag({ button: 0, detail: 1, ctrlKey: true, target: plainElement }),
    false,
  );
  assert.equal(
    shouldStartAskCardDrag({ button: 0, detail: 1, metaKey: true, target: plainElement }),
    false,
  );
  assert.equal(
    shouldStartAskCardDrag({ button: 0, detail: 1, shiftKey: true, target: plainElement }),
    false,
  );

  assert.equal(
    shouldStartAskCardDrag({
      button: 0,
      detail: 1,
      clientX: 200,
      target: ltrScrollableQuestion,
    }),
    true,
  );
  assert.equal(
    shouldStartAskCardDrag({
      button: 0,
      detail: 1,
      clientX: 365,
      target: ltrScrollableQuestion,
    }),
    false,
  );
  assert.equal(
    shouldStartAskCardDrag({
      button: 0,
      detail: 1,
      clientX: 200,
      target: rtlScrollableQuestion,
    }),
    true,
  );
  assert.equal(
    shouldStartAskCardDrag({
      button: 0,
      detail: 1,
      clientX: 46,
      target: rtlScrollableQuestion,
    }),
    false,
  );
});

test("ask card stylesheet uses clean borders without CSS drop shadow and card component omits shadow padding", () => {
  const css = readFileSync(new URL("../src/ask-card.css", import.meta.url), "utf8");
  const component = readFileSync(
    new URL("../src/components/dictation/AskCard.tsx", import.meta.url),
    "utf8",
  );
  const capability = JSON.parse(
    readFileSync(new URL("../src-tauri/capabilities/ask-card.json", import.meta.url), "utf8"),
  ) as { permissions: string[] };

  assert.equal(css.includes("--card-shadow"), false);
  assert.equal(css.includes("box-shadow"), false);
  assert.equal(css.includes("border: 1px solid var(--card-border);"), true);
  assert.equal(component.includes("WINDOW_PADDING_PX"), false);
  assert.equal(component.includes("shouldStartAskCardDrag"), true);
  assert.equal(component.includes("startDrag"), true);
  assert.equal(component.includes("data-no-drag"), true);
  assert.equal(component.includes("data-tauri-drag-region"), false);
  assert.equal(component.includes("onDoubleClick"), false);
  assert.equal(/maximize/i.test(component), false);
  assert.equal(
    capability.permissions.some(
      (permission) => permission.includes("maximize") || permission === "core:window:default",
    ),
    false,
  );
});
