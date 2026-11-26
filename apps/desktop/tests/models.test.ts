import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildPrimaryEngineOptions,
  checkModelLanguages,
  displayModelName,
  ENGINE_KINDS,
  filterModelsByQuery,
  formatModelSize,
  formatTransferSize,
  groupModels,
  hasAnyReadySpeechOption,
  hasReadyModel,
  isModelAvailable,
  megabytes,
  modelActionState,
  modelKind,
  resolveActiveAsrSelection,
  resolveLocaleFromMap,
  SYSTEM_MODEL_IDS,
  systemModelNameKey,
} from "../src/lib/models.ts";
import type { CloudAsrProvider, Model } from "../src/services/dictation.ts";

function makeModel(overrides: Partial<Model> & Pick<Model, "id">): Model {
  return {
    name: overrides.id,
    engine: "engine-a",
    providedBySystem: false,
    runsInCloud: false,
    secretKey: null,
    group: null,
    sizeBytes: 500_000_000,
    languages: ["en"],
    localeMap: null,
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: false,
    state: "notInstalled",
    downloadedBytes: 0,
    ...overrides,
  };
}

test("omits both groups when there are no models", () => {
  assert.deepEqual(groupModels([]), []);
});

test("shows only the on-device group when every model runs locally", () => {
  const first = makeModel({ id: "local-1", engine: "engine-a", providedBySystem: false });
  const second = makeModel({ id: "local-2", engine: "engine-b", providedBySystem: false });

  assert.deepEqual(groupModels([first, second]), [{ kind: "local", models: [first, second] }]);
});

test("shows only the system group when every model is provided by the system", () => {
  const first = makeModel({
    id: "sys-1",
    engine: "engine-c",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });
  const second = makeModel({
    id: "sys-2",
    engine: "engine-d",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });

  assert.deepEqual(groupModels([first, second]), [{ kind: "system", models: [first, second] }]);
});

test("groups mixed local, system, and cloud models regardless of engine name", () => {
  const sysFirst = makeModel({
    id: "sys-1",
    engine: "shared-engine",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });
  const cloudFirst = makeModel({
    id: "cloud-1",
    engine: "cloud-engine",
    runsInCloud: true,
    secretKey: "cloud-1.api_key",
    sizeBytes: 0,
    state: "needsSecret",
  });
  const localFirst = makeModel({
    id: "local-1",
    engine: "shared-engine",
    providedBySystem: false,
  });
  const sysSecond = makeModel({
    id: "sys-2",
    engine: "other-engine",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });
  const cloudSecond = makeModel({
    id: "cloud-2",
    engine: "other-cloud",
    runsInCloud: true,
    secretKey: "cloud-2.api_key",
    sizeBytes: 0,
    state: "installed",
  });
  const localSecond = makeModel({
    id: "local-2",
    engine: "another-engine",
    providedBySystem: false,
  });

  assert.equal(modelKind(localFirst), "local");
  assert.equal(modelKind(sysFirst), "system");
  assert.equal(modelKind(cloudFirst), "cloud");

  assert.deepEqual(
    groupModels([sysFirst, cloudFirst, localFirst, sysSecond, cloudSecond, localSecond]),
    [
      { kind: "local", models: [localFirst, localSecond] },
      { kind: "system", models: [sysFirst, sysSecond] },
      { kind: "cloud", models: [cloudFirst, cloudSecond] },
    ],
  );
  assert.deepEqual(groupModels([cloudFirst]), [{ kind: "cloud", models: [cloudFirst] }]);
});

test("system models never offer download or delete actions", () => {
  for (const state of ["notInstalled", "downloading", "installed", "corrupted"] as const) {
    const model = makeModel({
      id: "sys-1",
      providedBySystem: true,
      sizeBytes: 0,
      state,
    });
    assert.deepEqual(modelActionState(model, null, { downloadedBytes: 50, totalBytes: 100 }), {
      kind: "use",
      canDelete: false,
    });
    assert.deepEqual(modelActionState(model, "sys-1"), { kind: "inUse" });
  }
});

test("local models offer download, progress, paused, use with delete, and inUse states", () => {
  const notInstalled = makeModel({ id: "local-1", state: "notInstalled" });
  const corrupted = makeModel({ id: "local-2", state: "corrupted" });
  const downloading = makeModel({ id: "local-3", state: "downloading" });
  const paused = makeModel({
    id: "local-5",
    state: "paused",
    sizeBytes: 1_000_000_000,
    downloadedBytes: 420_000_000,
  });
  const installed = makeModel({ id: "local-4", state: "installed" });

  assert.deepEqual(modelActionState(notInstalled, null), { kind: "download" });
  assert.deepEqual(modelActionState(corrupted, null), { kind: "download" });
  assert.deepEqual(modelActionState(downloading, null, { downloadedBytes: 3, totalBytes: 4 }), {
    kind: "downloading",
    percent: 75,
  });
  assert.deepEqual(modelActionState(downloading, null), { kind: "downloading", percent: 0 });
  assert.deepEqual(modelActionState(paused, null), {
    kind: "paused",
    percent: 42,
    downloadedBytes: 420_000_000,
    totalBytes: 1_000_000_000,
  });
  assert.deepEqual(modelActionState(installed, null), { kind: "use", canDelete: true });
  assert.deepEqual(modelActionState(installed, "local-4"), { kind: "inUse" });
});

test("formatTransferSize includes units across B, KB, MB, and GB", () => {
  assert.equal(formatTransferSize(512), "512 B");
  assert.equal(formatTransferSize(256_000), "256 KB");
  assert.equal(formatTransferSize(240_000_000), "240 MB");
  assert.equal(formatTransferSize(1_250_000_000), "1.3 GB");
});

test("detects whether a model is ready to choose without downloading or adding a key", () => {
  const unreadyLocal = makeModel({ id: "local-1", providedBySystem: false, state: "notInstalled" });
  const readyLocal = makeModel({ id: "local-2", providedBySystem: false, state: "installed" });
  const systemModel = makeModel({
    id: "sys-1",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });
  const cloudNeedsSecret = makeModel({
    id: "cloud-1",
    runsInCloud: true,
    secretKey: "cloud-1.api_key",
    sizeBytes: 0,
    state: "needsSecret",
  });
  const cloudReady = makeModel({
    id: "cloud-2",
    runsInCloud: true,
    secretKey: "cloud-2.api_key",
    sizeBytes: 0,
    state: "installed",
  });

  assert.equal(isModelAvailable(unreadyLocal), false);
  assert.equal(isModelAvailable(readyLocal), true);
  assert.equal(isModelAvailable(systemModel), true);
  assert.equal(isModelAvailable(cloudNeedsSecret), false);
  assert.equal(isModelAvailable(cloudReady), true);

  assert.equal(hasReadyModel([]), false);
  assert.equal(hasReadyModel([unreadyLocal, cloudNeedsSecret]), false);
  assert.equal(hasReadyModel([unreadyLocal, systemModel]), true);
  assert.equal(hasReadyModel([unreadyLocal, readyLocal]), true);
  assert.equal(hasReadyModel([unreadyLocal, cloudReady]), true);
});

test("checks unsupported-language and locale-map compatibility without rejecting multi-language lists", () => {
  const autoDetectSystemModel = makeModel({
    id: "system-speech",
    providedBySystem: true,
    languages: ["de-DE", "en-US", "fr-FR", "ja-JP", "pt-BR", "yue-CN", "zh-CN", "zh-TW"],
    languageMixing: { kind: "autoDetectOne" },
  });

  assert.equal(checkModelLanguages(null, ["pt"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, []), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["pt"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["pt_PT"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["zh-Hant-HK"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["zh-yue"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["zh-CN", "zh-TW"]), null);
  assert.equal(checkModelLanguages(autoDetectSystemModel, ["zh-CN", "en-US"]), null);
  assert.equal(
    checkModelLanguages(autoDetectSystemModel, [
      "zh-CN",
      "en-US",
      "de-DE",
      "fr-FR",
      "ja-JP",
      "pt-BR",
    ]),
    null,
  );

  const legacySingleModel = makeModel({
    id: "legacy-single",
    providedBySystem: true,
    languages: ["de-DE", "pt-BR"],
    languageMixing: { kind: "one" },
  });
  assert.equal(checkModelLanguages(legacySingleModel, ["de-DE", "pt-BR"]), null);

  assert.deepEqual(checkModelLanguages(autoDetectSystemModel, ["fi"]), {
    kind: "unsupportedLanguages",
    languages: ["fi"],
  });
  assert.deepEqual(checkModelLanguages(autoDetectSystemModel, ["pt-BR", "sw", "fi"]), {
    kind: "unsupportedLanguages",
    languages: ["sw", "fi"],
  });
});

test("allows multiple languages and regional variants with localeMap while flagging unmapped tags", () => {
  const localeMap = {
    "zh-CN": "zh_CN",
    "zh-Hans": "zh_CN",
    "zh-TW": "zh_TW",
    "zh-Hant": "zh_TW",
    "de-DE": "de_DE",
    "de-AT": "de_AT",
    "en-US": "en_US",
    "en-GB": "en_GB",
  };
  const localeMappedModel = makeModel({
    id: "system-speech",
    providedBySystem: true,
    languages: ["zh-CN", "zh-TW", "de-DE", "de-AT", "en-US", "en-GB"],
    localeMap,
    languageMixing: { kind: "autoDetectOne" },
  });

  assert.equal(resolveLocaleFromMap("zh-Hans-CN", localeMap), "zh_CN");
  assert.equal(resolveLocaleFromMap("zh-Hant-TW", localeMap), "zh_TW");
  assert.equal(resolveLocaleFromMap("sw", localeMap), null);

  for (const combo of [
    ["zh-CN", "zh-Hans"],
    ["zh-CN", "en-US"],
    ["zh-CN", "zh-TW"],
    ["zh-Hans", "zh-Hant"],
    ["de-DE", "de-AT"],
    ["en-US", "en-GB"],
    ["zh-CN", "en-US", "de-DE", "zh-TW"],
  ]) {
    assert.equal(checkModelLanguages(localeMappedModel, combo), null);
  }

  const partialLocaleMapModel = makeModel({
    id: "system-speech-partial",
    providedBySystem: true,
    languages: ["de-DE"],
    localeMap: { "de-DE": "de_DE" },
    languageMixing: { kind: "autoDetectOne" },
  });
  assert.deepEqual(checkModelLanguages(partialLocaleMapModel, ["de-DE", "de-CH"]), {
    kind: "unsupportedLanguages",
    languages: ["de-CH"],
  });

  const firstOnlySystemModel = makeModel({
    id: "system-speech-first-only",
    providedBySystem: true,
    languages: ["zh-CN", "zh-TW", "en-US", "de-DE"],
    localeMap: {
      "zh-CN": "zh_CN",
      "zh-TW": "zh_TW",
      "en-US": "en_US",
      "de-DE": "de_DE",
    },
    languageMixing: { kind: "firstOnly" },
  });
  assert.strictEqual(checkModelLanguages(firstOnlySystemModel, ["zh-CN", "en-US"]), null);
  assert.strictEqual(checkModelLanguages(firstOnlySystemModel, ["zh-CN", "zh-TW", "en-US"]), null);
  assert.strictEqual(checkModelLanguages(firstOnlySystemModel, ["de-DE", "de-CH"]), null);
  assert.deepEqual(checkModelLanguages(firstOnlySystemModel, ["de-CH", "de-DE"]), {
    kind: "unsupportedLanguages",
    languages: ["de-CH"],
  });

  const withoutLocaleMap = makeModel({
    id: "generic-auto",
    languages: ["zh-CN", "zh-TW"],
    localeMap: null,
    languageMixing: { kind: "autoDetectOne" },
  });
  assert.equal(checkModelLanguages(withoutLocaleMap, ["zh-CN", "zh-TW"]), null);
});

test("checks auto-detect, bounded mixed, grouped mixed, and unknown mixing capabilities", () => {
  const autoDetect = makeModel({
    id: "auto-detect",
    languages: ["pt", "ko", "fi"],
    languageMixing: { kind: "autoDetectOne" },
  });
  assert.equal(checkModelLanguages(autoDetect, ["pt", "ko", "fi"]), null);
  assert.deepEqual(checkModelLanguages(autoDetect, ["pt", "sw"]), {
    kind: "unsupportedLanguages",
    languages: ["sw"],
  });

  const boundedMixed = makeModel({
    id: "bounded-mixed",
    languages: ["pt", "ko", "fi"],
    languageMixing: { kind: "mixed", maxLanguages: 2 },
  });
  assert.equal(checkModelLanguages(boundedMixed, ["pt-BR", "pt-PT", "ko"]), null);
  assert.deepEqual(checkModelLanguages(boundedMixed, ["pt", "ko", "fi"]), {
    kind: "tooManyLanguages",
    max: 2,
  });

  const groupedMixed = makeModel({
    id: "grouped-mixed",
    languages: ["pt", "it", "ko", "ja"],
    languageMixing: {
      kind: "mixedWithinGroups",
      groups: [
        ["pt", "it"],
        ["ko", "ja"],
      ],
    },
  });
  assert.equal(checkModelLanguages(groupedMixed, ["pt-BR", "it-IT"]), null);
  assert.deepEqual(checkModelLanguages(groupedMixed, ["pt", "ko"]), {
    kind: "unsupportedCombination",
  });

  const unknownMixing = makeModel({
    id: "unknown-mixing",
    languages: ["pt", "ko"],
    languageMixing: null,
  });
  assert.equal(checkModelLanguages(unknownMixing, ["pt", "ko"]), null);
  assert.deepEqual(checkModelLanguages(unknownMixing, ["pt", "sw"]), {
    kind: "unsupportedLanguages",
    languages: ["sw"],
  });
});

test("displayModelName localizes the three system entries and preserves downloaded and cloud product names", () => {
  const dict: Record<string, string> = {
    "settings.models.systemNames.system-speech": "系统语音识别",
    "settings.models.systemNames.system-llm": "系统语言模型",
    "settings.models.systemNames.system-translate": "系统翻译",
  };
  const translate = (key: string) => dict[key] ?? key;

  assert.deepEqual(SYSTEM_MODEL_IDS, ["system-speech", "system-llm", "system-translate"]);
  assert.equal(
    displayModelName(
      { id: "system-speech", name: "System Speech Recognition", providedBySystem: true },
      translate,
    ),
    "系统语音识别",
  );
  assert.equal(
    displayModelName(
      { id: "system-llm", name: "System Language Model", providedBySystem: true },
      translate,
    ),
    "系统语言模型",
  );
  assert.equal(
    displayModelName(
      { id: "system-translate", name: "System Translation", providedBySystem: true },
      translate,
    ),
    "系统翻译",
  );

  assert.equal(systemModelNameKey({ id: "qwen3-asr-0.6b-int8", providedBySystem: false }), null);
  assert.equal(
    displayModelName(
      { id: "openai-gpt-6-luna", name: "OpenAI GPT-6 Luna", providedBySystem: false },
      translate,
    ),
    "OpenAI GPT-6 Luna",
  );
  assert.equal(
    displayModelName(
      { id: "system-future", name: "Future System Model", providedBySystem: true },
      translate,
    ),
    "Future System Model",
  );
});

test("megabytes rounds decimal megabytes and clamps tiny sizes to 1 MB", () => {
  assert.equal(megabytes(0), 1);
  assert.equal(megabytes(200_000), 1);
  assert.equal(megabytes(1_133_080_448), 1133);
  assert.equal(megabytes(1_908_528_192), 1909);
  assert.equal(megabytes(3_032_091_584), 3032);
});

test("modelActionState exposes verifying and unpacking phases separately from downloading", () => {
  const local = makeModel({ id: "local-phase", state: "downloading" });

  assert.deepEqual(
    modelActionState(local, null, {
      phase: "downloading",
      downloadedBytes: 420_000_000,
      totalBytes: 1_000_000_000,
    }),
    { kind: "downloading", percent: 42 },
  );
  assert.deepEqual(
    modelActionState(local, null, {
      phase: "verifying",
      downloadedBytes: 1_000_000_000,
      totalBytes: 1_000_000_000,
    }),
    { kind: "verifying" },
  );
  assert.deepEqual(
    modelActionState(local, null, {
      phase: "unpacking",
      downloadedBytes: 1_000_000_000,
      totalBytes: 1_000_000_000,
    }),
    { kind: "unpacking" },
  );
});

test("formatModelSize includes MB below 1 GB and one-decimal GB at or above 1 GB", () => {
  assert.equal(formatModelSize(878_702_423), "879 MB");
  assert.equal(formatModelSize(1_133_080_448), "1.1 GB");
  assert.equal(formatModelSize(2_520_744_288), "2.5 GB");
  assert.equal(formatModelSize(3_032_091_584), "3.0 GB");
});

test("filterModelsByQuery matches case-insensitively across supplied search fields", () => {
  const items = [
    { id: "m-1", name: "Alpha Small", extra: "alpha.example" },
    { id: "m-2", name: "Beta Large", extra: "beta.local" },
  ];

  assert.deepEqual(
    filterModelsByQuery(items, "   ", (item) => [item.name]),
    items,
  );
  assert.deepEqual(
    filterModelsByQuery(items, "  alpha ", (item) => [item.name]),
    [items[0]],
  );
  assert.deepEqual(
    filterModelsByQuery(items, "BETA.LOCAL", (item) => [item.name, item.extra]),
    [items[1]],
  );
  assert.deepEqual(
    filterModelsByQuery(items, "gamma", (item) => [item.name, item.extra]),
    [],
  );
});

test("primary engine option helpers list all three engines and resolve active engine selection", () => {
  const sys = makeModel({
    id: "system-speech",
    providedBySystem: true,
    sizeBytes: 0,
    state: "installed",
  });
  const localInstalled = makeModel({ id: "local-a", name: "Local A", state: "installed" });
  const localUninstalled = makeModel({ id: "local-b", name: "Local B", state: "notInstalled" });
  const models = [localInstalled, localUninstalled, sys];
  const cloudProvider: CloudAsrProvider = {
    id: "provider-a",
    name: "Provider A",
    protocol: "token-stream-ws",
    secretKey: "cloud_asr.provider-a.api_key",
    hasSecret: true,
    defaultEndpoint: "wss://speech.example.invalid/ws",
    regions: [],
    presetModels: ["v1-rt"],
    languages: ["en", "zh"],
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: true,
  };

  assert.deepEqual(ENGINE_KINDS, ["system", "local", "cloud"]);

  const primaryMac = buildPrimaryEngineOptions(models, [cloudProvider], true, true);
  assert.deepEqual(
    primaryMac.map((o) => [o.kind, o.available, o.unavailableReason]),
    [
      ["system", true, null],
      ["local", true, null],
      ["cloud", true, null],
    ],
  );

  const primaryOldMac = buildPrimaryEngineOptions(models, [cloudProvider], true, false);
  assert.equal(primaryOldMac[0].available, false);
  assert.equal(primaryOldMac[0].unavailableReason, "osVersionTooOld");

  const primaryNoSysOrCloud = buildPrimaryEngineOptions([localInstalled], [], false, null);
  assert.equal(primaryNoSysOrCloud[0].available, false);
  assert.equal(primaryNoSysOrCloud[0].unavailableReason, "unsupportedPlatform");
  assert.equal(primaryNoSysOrCloud[2].available, false);
  assert.equal(primaryNoSysOrCloud[2].unavailableReason, "noModels");

  const tr = (key: string) => `localized:${key}`;
  assert.equal(
    resolveActiveAsrSelection(
      { engine: null, localModel: "local-a", cloudAsr: null },
      models,
      [cloudProvider],
      tr,
    ),
    null,
  );
  assert.deepEqual(
    resolveActiveAsrSelection(
      { engine: "local", localModel: "local-a", cloudAsr: null },
      models,
      [cloudProvider],
      tr,
    )?.name,
    "Local A",
  );
  assert.deepEqual(
    resolveActiveAsrSelection(
      { engine: "system", localModel: "local-a", cloudAsr: null },
      models,
      [cloudProvider],
      tr,
    )?.name,
    "localized:settings.models.systemNames.system-speech",
  );
  const cloudSelection = resolveActiveAsrSelection(
    {
      engine: "cloud",
      localModel: null,
      cloudAsr: {
        provider: "provider-a",
        model: "v1-rt",
        region: null,
        endpoint: "wss://speech.example.invalid/ws",
      },
    },
    models,
    [cloudProvider],
    tr,
  );
  assert.equal(cloudSelection?.name, "Provider A · v1-rt");
  assert.equal(cloudSelection?.ready, true);

  assert.equal(
    hasAnyReadySpeechOption([localUninstalled], [cloudProvider], {
      cloudAsr: null,
      cloudAsrProviders: { "provider-a": { model: "v1-rt", region: null, endpoint: null } },
    }),
    true,
  );
  assert.equal(
    hasAnyReadySpeechOption([localUninstalled], [cloudProvider], {
      cloudAsr: null,
      cloudAsrProviders: {},
    }),
    false,
  );
});
