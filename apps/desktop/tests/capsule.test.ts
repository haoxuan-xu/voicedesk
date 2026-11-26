import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  capsuleNoticeTranslation,
  createCapsuleState,
  expireCapsuleNotice,
  reduceCapsuleEvent,
  stepCapsuleState,
} from "../src/lib/capsule.ts";
import type { Problem } from "../src/lib/problem.ts";
import type { DictationEvent } from "../src/services/dictation.ts";

const PRODUCT = JSON.parse(
  readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
) as {
  app: {
    capsule: {
      width: number;
      height: number;
      bottomOffset: number;
      noticeSeconds: number;
    };
  };
};

type LocaleTree = Record<string, unknown>;

function readLocale(code: string): LocaleTree {
  return JSON.parse(
    readFileSync(new URL(`../src/i18n/locales/${code}.json`, import.meta.url), "utf8"),
  ) as LocaleTree;
}

function lookup(tree: LocaleTree, dottedKey: string, version?: string): string {
  let cursor: unknown = tree;
  for (const segment of dottedKey.split(".")) {
    assert.ok(
      typeof cursor === "object" && cursor !== null && segment in cursor,
      `missing locale key ${dottedKey}`,
    );
    cursor = (cursor as Record<string, unknown>)[segment];
  }
  assert.equal(typeof cursor, "string", `${dottedKey} must resolve to a string`);
  return version ? (cursor as string).replaceAll("{{version}}", version) : (cursor as string);
}

test("reduceCapsuleEvent surfaces every shortcut start failure with its localized problem", () => {
  const problems: Problem[] = [
    { reason: "unsupportedLanguageCombination", permission: null },
    { reason: "unsupportedLanguage", permission: null },
    { reason: "unsupportedLanguageVariants", permission: null },
    { reason: "asrEngine", permission: null },
    { reason: "audioDevice", permission: null },
    { reason: "permissionDenied", permission: "microphone" },
    { reason: "permissionDenied", permission: "systemAudio" },
    { reason: "secretMissing", permission: null },
    { reason: "modelStore", permission: null },
    { reason: "systemSpeechAssetMissing", permission: null },
    { reason: "systemSpeechQuotaFull", permission: null },
    { reason: "systemSpeechUnsupportedOsVersion", permission: null },
    { reason: "validation", permission: null },
    { reason: "unsupported", permission: null },
  ];

  for (const problem of problems) {
    assert.deepEqual(
      reduceCapsuleEvent(
        { kind: "error", problem, fromShortcut: true },
        { dictating: false, platform: "macos" },
      ),
      { kind: "notice", notice: { kind: "problem", problem } },
    );
  }

  assert.deepEqual(
    reduceCapsuleEvent({ kind: "modelMissing" }, { dictating: false, platform: "macos" }),
    { kind: "notice", notice: { kind: "key", key: "noModel" } },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "modelUnavailable", problem: { reason: "modelStore", permission: null } },
      { dictating: false, platform: "macos" },
    ),
    {
      kind: "notice",
      notice: { kind: "problem", problem: { reason: "modelStore", permission: null } },
    },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "modelUnavailable", problem: { reason: "unsupported", permission: null } },
      { dictating: false, platform: "macos" },
    ),
    {
      kind: "notice",
      notice: { kind: "problem", problem: { reason: "unsupported", permission: null } },
    },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "modeNotReady", mode: "translate", reason: "targetLanguageMissing" },
      { dictating: false, platform: "macos" },
    ),
    { kind: "notice", notice: { kind: "key", key: "modeNotReady" } },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "modeNotReady", mode: "ask", reason: "llmModelMissing" },
      { dictating: false, platform: "macos" },
    ),
    { kind: "notice", notice: { kind: "key", key: "modeNotReadyAsk" } },
  );
});

test("reduceCapsuleEvent surfaces mid-recording and processing failures with their problem except ask-card errors", () => {
  const cases: { event: DictationEvent; problem: Problem }[] = [
    {
      event: {
        kind: "recordingEnded",
        problem: { reason: "audioDevice", permission: null },
      },
      problem: { reason: "audioDevice", permission: null },
    },
    {
      event: {
        kind: "failed",
        problem: { reason: "asrEngine", permission: null },
        mode: null,
        text: null,
      },
      problem: { reason: "asrEngine", permission: null },
    },
    {
      event: {
        kind: "failed",
        problem: { reason: "textInjection", permission: null },
        mode: null,
        text: "hello",
      },
      problem: { reason: "textInjection", permission: null },
    },
    {
      event: {
        kind: "failed",
        problem: { reason: "network", permission: null },
        mode: "translate",
        text: "hello",
      },
      problem: { reason: "network", permission: null },
    },
    {
      event: {
        kind: "failed",
        problem: { reason: "audioDevice", permission: null },
        mode: "ask",
        text: null,
      },
      problem: { reason: "audioDevice", permission: null },
    },
    {
      event: {
        kind: "failed",
        problem: { reason: "asrEngine", permission: null },
        mode: "ask",
        text: "   ",
      },
      problem: { reason: "asrEngine", permission: null },
    },
  ];

  for (const { event, problem } of cases) {
    assert.deepEqual(reduceCapsuleEvent(event, { dictating: true, platform: "macos" }), {
      kind: "notice",
      notice: { kind: "problem", problem },
    });
  }

  assert.deepEqual(
    reduceCapsuleEvent(
      {
        kind: "failed",
        problem: { reason: "network", permission: null },
        mode: "ask",
        text: "What is the weather?",
      },
      { dictating: true, platform: "macos" },
    ),
    { kind: "hide" },
  );
});

test("reduceCapsuleEvent ignores background errors and hides on normal completion or cancellation", () => {
  assert.deepEqual(
    reduceCapsuleEvent(
      {
        kind: "error",
        problem: { reason: "permissionDenied", permission: "accessibility" },
        fromShortcut: false,
      },
      { dictating: false, platform: "macos" },
    ),
    { kind: "none" },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      {
        kind: "error",
        problem: { reason: "storage", permission: null },
        fromShortcut: false,
      },
      { dictating: false, platform: "macos" },
    ),
    { kind: "none" },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "completed", text: "Hello", copied: false },
      { dictating: true, platform: "macos" },
    ),
    { kind: "hide" },
  );
  assert.deepEqual(
    reduceCapsuleEvent({ kind: "cancelled" }, { dictating: true, platform: "macos" }),
    { kind: "hide" },
  );
  assert.deepEqual(
    reduceCapsuleEvent(
      { kind: "completed", text: "Hello", copied: true, pasteShortcut: "standard" },
      { dictating: true, platform: "macos" },
    ),
    { kind: "notice", notice: { kind: "key", key: "copiedCommandV" } },
  );
  assert.deepEqual(
    reduceCapsuleEvent({ kind: "shortcutShared" }, { dictating: true, platform: "macos" }),
    { kind: "none" },
  );
  assert.deepEqual(
    reduceCapsuleEvent({ kind: "shortcutShared" }, { dictating: false, platform: "macos" }),
    { kind: "notice", notice: { kind: "key", key: "shared" } },
  );
});

test("stepCapsuleState re-displays the RecordingEnded reason after processing completes", () => {
  const disconnect: Problem = { reason: "audioDevice", permission: null };
  const state = createCapsuleState("macos");

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "recordingEnded", problem: disconnect }), {
    kind: "notice",
    notice: { kind: "problem", problem: disconnect },
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "completed",
      text: "Recorded before disconnect",
      copied: false,
    }),
    {
      kind: "notice",
      notice: { kind: "problem", problem: disconnect },
    },
  );

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(
    stepCapsuleState(state, { kind: "completed", text: "Normal speech", copied: false }),
    { kind: "hide" },
  );

  const asrFail: Problem = { reason: "asrEngine", permission: null };
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "recordingEnded", problem: disconnect }), {
    kind: "notice",
    notice: { kind: "problem", problem: disconnect },
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(
    stepCapsuleState(state, { kind: "failed", problem: asrFail, mode: null, text: null }),
    {
      kind: "notice",
      notice: { kind: "problem", problem: asrFail },
    },
  );

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "recordingEnded", problem: disconnect }), {
    kind: "notice",
    notice: { kind: "problem", problem: disconnect },
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "cancelled" }), { kind: "hide" });
});

test("stepCapsuleState and expireCapsuleNotice restore active phases or hide idle notices", () => {
  const state = createCapsuleState("macos");

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(expireCapsuleNotice(state), { kind: "listening" });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(expireCapsuleNotice(state), { kind: "transcribing" });

  assert.deepEqual(stepCapsuleState(state, { kind: "completed", text: "Hello", copied: false }), {
    kind: "hide",
  });
  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "error",
      problem: { reason: "secretMissing", permission: null },
      fromShortcut: true,
    }),
    {
      kind: "notice",
      notice: { kind: "problem", problem: { reason: "secretMissing", permission: null } },
    },
  );
  assert.deepEqual(expireCapsuleNotice(state), { kind: "hideAndClose" });
});

test("stepCapsuleState shows loading notice when modeNotReady reports modelNotReady", () => {
  const state = createCapsuleState("macos");

  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "modeNotReady",
      mode: "translate",
      reason: "llmModelUnavailable",
      unavailableReason: "modelNotReady",
    }),
    { kind: "notice", notice: { kind: "key", key: "llmModelLoading" } },
  );

  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "modeNotReady",
      mode: "ask",
      reason: "llmModelUnavailable",
      unavailableReason: "modelNotReady",
    }),
    { kind: "notice", notice: { kind: "key", key: "llmModelLoading" } },
  );

  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "modeNotReady",
      mode: "translate",
      reason: "llmModelUnavailable",
      unavailableReason: "secretMissing",
    }),
    { kind: "notice", notice: { kind: "key", key: "modeNotReady" } },
  );
  assert.deepEqual(
    stepCapsuleState(state, {
      kind: "modeNotReady",
      mode: "ask",
      reason: "llmModelUnavailable",
      unavailableReason: "secretMissing",
    }),
    { kind: "notice", notice: { kind: "key", key: "modeNotReadyAsk" } },
  );
});

test("stepCapsuleState shows persistent microphoneNoSignal notice during recording and restores waveform on signal", () => {
  const state = createCapsuleState("macos");

  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: true }), {
    kind: "none",
  });

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: true }), {
    kind: "notice",
    notice: { kind: "key", key: "microphoneNoSignal" },
    persistent: true,
  });
  assert.equal(state.phase, "recording");

  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: false }), {
    kind: "listening",
    preserveLevels: true,
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: false }), {
    kind: "none",
  });

  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: true }), {
    kind: "notice",
    notice: { kind: "key", key: "microphoneNoSignal" },
    persistent: true,
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "microphoneNoSignal", active: false }), {
    kind: "none",
  });
});

test("stepCapsuleState labels the processing capsule during language-model refinement and translation", () => {
  const state = createCapsuleState("macos");

  assert.deepEqual(stepCapsuleState(state, { kind: "llmProcessing", mode: null }), {
    kind: "none",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "recording" }), {
    kind: "listening",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "llmProcessing", mode: null }), {
    kind: "none",
  });

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "llmProcessing", mode: null }), {
    kind: "transcribing",
    label: "polishing",
  });
  assert.deepEqual(expireCapsuleNotice(state), {
    kind: "transcribing",
    label: "polishing",
  });

  assert.deepEqual(stepCapsuleState(state, { kind: "completed", text: "Done.", copied: false }), {
    kind: "hide",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(expireCapsuleNotice(state), { kind: "transcribing" });

  assert.deepEqual(stepCapsuleState(state, { kind: "llmProcessing", mode: "translate" }), {
    kind: "transcribing",
    label: "translating",
  });
  assert.deepEqual(expireCapsuleNotice(state), {
    kind: "transcribing",
    label: "translating",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "cancelled" }), { kind: "hide" });

  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "processing" }), {
    kind: "transcribing",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "llmProcessing", mode: "translate" }), {
    kind: "transcribing",
    label: "translating",
  });
  assert.deepEqual(stepCapsuleState(state, { kind: "state", state: "idle" }), { kind: "none" });
  assert.equal(state.processingLabel, null);
});

test("every capsule notice reason and permission has short localized copy in en, zh-CN, and zh-TW", () => {
  const locales = ["en", "zh-CN", "zh-TW"].map((code) => ({ code, tree: readLocale(code) }));
  const reference = locales[0].tree;
  const errorEntries = reference.errors as Record<string, unknown>;
  const problemReasons = Object.keys(errorEntries).filter(
    (key) =>
      key !== "permissions" &&
      key !== "llmUnavailable" &&
      key !== "systemAudioUnavailable" &&
      key !== "unknown",
  ) as Problem["reason"][];
  const permissions = Object.keys(
    errorEntries.permissions as Record<string, unknown>,
  ) as NonNullable<Problem["permission"]>[];

  assert.ok(problemReasons.length >= 30, "expected full set of problem reasons");
  assert.ok(permissions.length >= 6, "expected full set of permission kinds");

  for (const reason of problemReasons) {
    const resolved = capsuleNoticeTranslation({
      kind: "problem",
      problem: { reason, permission: null },
    });
    assert.equal(resolved.key, `dictation.capsule.errors.${reason}`);
    for (const { code, tree } of locales) {
      const version = "options" in resolved ? resolved.options.version : undefined;
      const text = lookup(tree, resolved.key, version);
      assert.ok(text.trim().length > 0, `${code}: empty capsule copy for ${reason}`);
      assert.equal(text.includes("{{"), false, `${code}: unresolved placeholder in "${text}"`);
      assert.equal(text.includes("..."), false, `${code}: capsule copy must not contain ellipsis`);
      assert.equal(text.includes("…"), false, `${code}: capsule copy must not contain ellipsis`);
    }
  }

  for (const permission of permissions) {
    const resolved = capsuleNoticeTranslation({
      kind: "problem",
      problem: { reason: "permissionDenied", permission },
    });
    assert.equal(resolved.key, `dictation.capsule.errors.permissions.${permission}`);
    for (const { code, tree } of locales) {
      const text = lookup(tree, resolved.key);
      assert.ok(text.trim().length > 0, `${code}: empty capsule copy for permission ${permission}`);
      assert.equal(text.includes("{{"), false, `${code}: unresolved placeholder in "${text}"`);
    }
  }

  const staticNoticeKeys = [
    "copied",
    "copiedCommandV",
    "copiedCtrlV",
    "copiedCtrlShiftV",
    "copiedShiftInsert",
    "noModel",
    "modeNotReady",
    "modeNotReadyAsk",
    "llmModelLoading",
    "microphoneNoSignal",
    "shared",
  ] as const;
  for (const key of staticNoticeKeys) {
    const resolved = capsuleNoticeTranslation({ kind: "key", key });
    for (const { code, tree } of locales) {
      const text = lookup(tree, resolved.key);
      assert.ok(text.trim().length > 0, `${code}: empty capsule copy for key ${key}`);
      assert.equal(text.includes("..."), false, `${code}: capsule copy must not contain ellipsis`);
      assert.equal(
        text.includes("\u2026"),
        false,
        `${code}: capsule copy must not contain ellipsis`,
      );
    }
  }

  for (const key of ["polishing", "translating"] as const) {
    for (const { code, tree } of locales) {
      const text = lookup(tree, `dictation.capsule.${key}`);
      assert.ok(text.trim().length > 0, `${code}: empty capsule copy for ${key}`);
      assert.equal(text.includes("..."), false, `${code}: capsule copy must not contain ellipsis`);
      assert.equal(
        text.includes("\u2026"),
        false,
        `${code}: capsule copy must not contain ellipsis`,
      );
    }
  }

  for (const { code, tree } of locales) {
    const capsuleDict = (tree.dictation as Record<string, unknown>).capsule as Record<
      string,
      unknown
    >;
    for (const removed of ["failed", "processingFailed", "ended"]) {
      assert.equal(
        removed in capsuleDict,
        false,
        `${code}: dead capsule key dictation.capsule.${removed} must be removed`,
      );
    }
  }
});

test("product.conf.json configures positive capsule dimensions and notice duration", () => {
  assert.ok(PRODUCT.app.capsule.width > 0);
  assert.ok(PRODUCT.app.capsule.height > 0);
  assert.ok(PRODUCT.app.capsule.noticeSeconds > 0);
});
