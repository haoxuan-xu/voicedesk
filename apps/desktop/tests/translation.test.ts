import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  collectTargetLanguages,
  normalizeTargetLanguage,
  shouldCheckSystemTranslationPairs,
  summarizeSystemTranslationPairs,
  summarizeTranslation,
  unsetTranslateHotkey,
  upsertHotkey,
  visibleTranslationInactiveReason,
  type PlatformInitialHotkeys,
} from "../src/lib/translation.ts";
import { filterLlmModelsByCapability } from "../src/lib/correction.ts";
import {
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
} from "../src/lib/platformCapabilities.ts";
import type { Hotkey, LlmModel } from "../src/services/dictation.ts";

function makeLlm(overrides: Partial<LlmModel> & Pick<LlmModel, "id">): LlmModel {
  return {
    name: overrides.id,
    customName: null,
    engine: "engine-a",
    providedBySystem: false,
    runsInCloud: true,
    custom: false,
    presetId: null,
    endpoint: null,
    remoteModel: null,
    secretKey: "provider.api_key",
    hasSecret: true,
    isLocalService: false,
    sizeBytes: 0,
    files: [],
    state: "installed",
    downloadedBytes: 0,
    license: null,
    capabilities: ["correct", "translate"],
    recommendedFor: [],
    available: true,
    unavailableReason: null,
    ...overrides,
  };
}

test("summarizes translation readiness across missing language, model, and availability states", () => {
  const ready = makeLlm({ id: "llm-a", available: true });
  const unavailable = makeLlm({
    id: "llm-b",
    available: false,
    unavailableReason: "secretMissing",
  });

  assert.deepEqual(
    summarizeTranslation({
      models: [ready],
      selectedModelId: "llm-a",
      targetLanguage: null,
    }),
    {
      availability: "hasAvailable",
      activeModelId: "llm-a",
      targetLanguage: null,
      inactiveReason: "noTargetLanguage",
    },
  );

  assert.deepEqual(
    summarizeTranslation({
      models: [],
      selectedModelId: null,
      targetLanguage: "ja",
    }),
    {
      availability: "none",
      activeModelId: null,
      targetLanguage: "ja",
      inactiveReason: "noModels",
    },
  );

  assert.deepEqual(
    summarizeTranslation({
      models: [unavailable],
      selectedModelId: null,
      targetLanguage: "de",
    }),
    {
      availability: "allUnavailable",
      activeModelId: null,
      targetLanguage: "de",
      inactiveReason: "allUnavailable",
    },
  );

  assert.deepEqual(
    summarizeTranslation({
      models: [ready, unavailable],
      selectedModelId: "   ",
      targetLanguage: "pt-BR",
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      targetLanguage: "pt-BR",
      inactiveReason: "noModelSelected",
    },
  );

  assert.deepEqual(
    summarizeTranslation({
      models: [ready, unavailable],
      selectedModelId: "llm-b",
      targetLanguage: "pt-BR",
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      targetLanguage: "pt-BR",
      inactiveReason: "selectedUnavailable",
    },
  );

  assert.deepEqual(
    summarizeTranslation({
      models: [ready, unavailable],
      selectedModelId: "llm-a",
      targetLanguage: "  pt-BR  ",
    }),
    {
      availability: "hasAvailable",
      activeModelId: "llm-a",
      targetLanguage: "pt-BR",
      inactiveReason: null,
    },
  );
});

test("translation notice banner suppresses picker-owned model reasons while keeping target-language and selection notices", () => {
  const ready = makeLlm({ id: "llm-a", available: true });
  const unavailable = makeLlm({
    id: "llm-b",
    available: false,
    unavailableReason: "secretMissing",
  });

  assert.equal(
    visibleTranslationInactiveReason(
      summarizeTranslation({
        models: [],
        selectedModelId: null,
        targetLanguage: null,
      }).inactiveReason,
    ),
    "noTargetLanguage",
  );

  assert.equal(
    visibleTranslationInactiveReason(
      summarizeTranslation({
        models: [],
        selectedModelId: null,
        targetLanguage: "ja",
      }).inactiveReason,
    ),
    null,
  );
  assert.equal(
    visibleTranslationInactiveReason(
      summarizeTranslation({
        models: [unavailable],
        selectedModelId: "llm-b",
        targetLanguage: "ja",
      }).inactiveReason,
    ),
    null,
  );
  assert.equal(
    visibleTranslationInactiveReason(
      summarizeTranslation({
        models: [ready, unavailable],
        selectedModelId: "llm-b",
        targetLanguage: "ja",
      }).inactiveReason,
    ),
    null,
  );
  const removedSummary = summarizeTranslation({
    models: [ready],
    selectedModelId: "deleted-model",
    targetLanguage: "ja",
  });
  assert.equal(removedSummary.inactiveReason, "selectedUnavailable");
  assert.equal(visibleTranslationInactiveReason(removedSummary.inactiveReason), null);

  assert.equal(
    visibleTranslationInactiveReason(
      summarizeTranslation({
        models: [ready],
        selectedModelId: null,
        targetLanguage: "ja",
      }).inactiveReason,
    ),
    "noModelSelected",
  );
});

test("collects target languages dynamically without hardcoded defaults and preserves arbitrary tags", () => {
  assert.equal(normalizeTargetLanguage(null), null);
  assert.equal(normalizeTargetLanguage("   "), null);
  assert.equal(normalizeTargetLanguage("  zh-Hant  "), "zh-Hant");

  assert.deepEqual(
    collectTargetLanguages({
      models: [{ languages: ["ko", "en"] }, { languages: ["en", "fr", ""] }],
      dictationLanguages: ["sw", "ko"],
      selectedTarget: "yue",
    }),
    ["ko", "en", "fr", "sw", "yue"],
  );

  assert.deepEqual(collectTargetLanguages({ models: [] }), []);
});

test("upserts shortcut bindings in place or appends when absent", () => {
  const dictate: Hotkey = {
    id: "dictate",
    modifiers: ["fn"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  const translate: Hotkey = {
    id: "translate",
    modifiers: ["left-control", "left-alt"],
    key: "space",
    triggerMode: "toggle-on-press",
  };
  const updatedTranslate: Hotkey = {
    ...translate,
    key: "t",
    triggerMode: "hold-to-talk",
  };

  assert.deepEqual(upsertHotkey([dictate], translate), [dictate, translate]);
  assert.deepEqual(upsertHotkey([dictate, translate], updatedTranslate), [
    dictate,
    updatedTranslate,
  ]);
});

test("unsetTranslateHotkey reads triggerMode from product config for the current platform instead of hardcoding", () => {
  const customConfig: PlatformInitialHotkeys = {
    macos: [
      { id: "dictate", modifiers: ["fn"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "hold-to-talk",
      },
    ],
    windows: [
      { id: "dictate", modifiers: ["right-control"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "double-tap-toggle",
      },
    ],
    linux: [
      { id: "dictate", modifiers: ["right-control"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "hold-to-talk",
      },
    ],
    linuxWayland: [
      {
        id: "dictate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
      {
        id: "translate",
        modifiers: ["left-control", "left-alt", "left-shift"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
    ],
  };

  assert.equal(
    unsetTranslateHotkey(customConfig, { platform: "macos", shortcuts: FULL_SHORTCUT_CAPABILITIES })
      ?.triggerMode,
    "hold-to-talk",
  );
  assert.equal(
    unsetTranslateHotkey(customConfig, {
      platform: "windows",
      shortcuts: FULL_SHORTCUT_CAPABILITIES,
    })?.triggerMode,
    "double-tap-toggle",
  );
  assert.equal(
    unsetTranslateHotkey(customConfig, { platform: "linux", shortcuts: FULL_SHORTCUT_CAPABILITIES })
      ?.triggerMode,
    "hold-to-talk",
  );
  assert.equal(
    unsetTranslateHotkey(customConfig, {
      platform: "linux",
      shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
    })?.triggerMode,
    "toggle-on-press",
  );

  assert.equal(
    unsetTranslateHotkey(customConfig, { platform: "", shortcuts: EMPTY_SHORTCUT_CAPABILITIES }),
    null,
  );
  assert.equal(
    unsetTranslateHotkey(customConfig, {
      platform: "freebsd",
      shortcuts: FULL_SHORTCUT_CAPABILITIES,
    }),
    null,
  );
  assert.equal(
    unsetTranslateHotkey(
      { ...customConfig, windows: [customConfig.windows[0]] },
      { platform: "windows", shortcuts: FULL_SHORTCUT_CAPABILITIES },
    ),
    null,
  );

  const product = JSON.parse(
    readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
  ) as { dictation: { initialSettings: { hotkeys: PlatformInitialHotkeys } } };
  const shipped = product.dictation.initialSettings.hotkeys;
  for (const capabilities of [
    { platform: "macos", shortcuts: FULL_SHORTCUT_CAPABILITIES },
    { platform: "windows", shortcuts: FULL_SHORTCUT_CAPABILITIES },
    { platform: "linux", shortcuts: FULL_SHORTCUT_CAPABILITIES },
    { platform: "linux", shortcuts: EMPTY_SHORTCUT_CAPABILITIES },
  ]) {
    const resolved = unsetTranslateHotkey(shipped, capabilities);
    assert.ok(resolved !== null);
    assert.equal(resolved.id, "translate");
    assert.deepEqual(resolved.modifiers, []);
    assert.equal(resolved.key, null);
    assert.ok(resolved.triggerMode.length > 0);
  }
});

test("filterLlmModelsByCapability keeps translate-only system-translate in translation list", () => {
  const systemTranslate = makeLlm({
    id: "system-translate",
    engine: "system-translate",
    providedBySystem: true,
    runsInCloud: false,
    secretKey: null,
    capabilities: ["translate"],
  });
  const correctionOnly = makeLlm({
    id: "correction-only",
    capabilities: ["correct"],
  });
  const general = makeLlm({
    id: "general-llm",
    capabilities: ["correct", "translate"],
  });

  const filtered = filterLlmModelsByCapability(
    [systemTranslate, correctionOnly, general],
    "translate",
  );
  assert.deepEqual(
    filtered.map((m) => m.id),
    ["system-translate", "general-llm"],
  );
});

test("checks system translation pair status only when available system-translate is selected with languages", () => {
  const readySystemTranslate = makeLlm({
    id: "system-translate",
    engine: "system-translate",
    providedBySystem: true,
    runsInCloud: false,
    secretKey: null,
    capabilities: ["translate"],
    available: true,
  });
  const unavailableSystemTranslate = makeLlm({
    ...readySystemTranslate,
    available: false,
    unavailableReason: "unsupportedOsVersion",
  });
  const cloud = makeLlm({ id: "cloud-a", engine: "openai", available: true });

  assert.equal(
    shouldCheckSystemTranslationPairs({
      models: [readySystemTranslate, cloud],
      selectedModelId: "system-translate",
      targetLanguage: "en",
      dictationLanguages: ["zh"],
    }),
    true,
  );
  assert.equal(
    shouldCheckSystemTranslationPairs({
      models: [readySystemTranslate, cloud],
      selectedModelId: "cloud-a",
      targetLanguage: "en",
      dictationLanguages: ["zh"],
    }),
    false,
  );
  assert.equal(
    shouldCheckSystemTranslationPairs({
      models: [unavailableSystemTranslate],
      selectedModelId: "system-translate",
      targetLanguage: "en",
      dictationLanguages: ["zh"],
    }),
    false,
  );
  assert.equal(
    shouldCheckSystemTranslationPairs({
      models: [readySystemTranslate],
      selectedModelId: "system-translate",
      targetLanguage: null,
      dictationLanguages: ["zh"],
    }),
    false,
  );
  assert.equal(
    shouldCheckSystemTranslationPairs({
      models: [readySystemTranslate],
      selectedModelId: "system-translate",
      targetLanguage: "en",
      dictationLanguages: [],
    }),
    false,
  );
});

test("summarizeSystemTranslationPairs distinguishes ready, missing pack, unsupported, and mixed states", () => {
  assert.equal(
    summarizeSystemTranslationPairs([
      { sourceLanguage: "zh", targetLanguage: "en", status: "installed" },
      { sourceLanguage: "en", targetLanguage: "en", status: "sameLanguage" },
    ]),
    null,
  );

  assert.deepEqual(
    summarizeSystemTranslationPairs([
      { sourceLanguage: "zh", targetLanguage: "en", status: "notInstalled" },
      { sourceLanguage: "en", targetLanguage: "en", status: "sameLanguage" },
    ]),
    { kind: "notInstalled", languages: ["zh"] },
  );

  assert.deepEqual(
    summarizeSystemTranslationPairs([
      { sourceLanguage: "fi", targetLanguage: "en", status: "unsupported" },
      { sourceLanguage: "en", targetLanguage: "en", status: "sameLanguage" },
    ]),
    { kind: "unsupported", languages: ["fi"] },
  );

  assert.deepEqual(
    summarizeSystemTranslationPairs([
      { sourceLanguage: "zh", targetLanguage: "en", status: "notInstalled" },
      { sourceLanguage: "fi", targetLanguage: "en", status: "unsupported" },
      { sourceLanguage: "ja", targetLanguage: "en", status: "installed" },
    ]),
    {
      kind: "notInstalledAndUnsupported",
      missingLanguages: ["zh"],
      unsupportedLanguages: ["fi"],
    },
  );
});
