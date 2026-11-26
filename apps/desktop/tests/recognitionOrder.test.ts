import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildFallbackEngineStepOptions,
  buildFallbackEntryViews,
  buildFallbackModelChoices,
  type FallbackContext,
  type FallbackLabels,
} from "../src/lib/fallbackCandidates.ts";
import {
  addFallbackEntry,
  filterFallbacksForPrimary,
  moveFallbackAt,
  normalizeFallbacks,
  planPostLocalInstall,
  removeFallbackAt,
} from "../src/lib/recognitionOrder.ts";
import type { CloudAsrProvider, Model, SavedFallback } from "../src/services/dictation.ts";

const LABELS: FallbackLabels = {
  engineNames: {
    system: "System speech recognition",
    local: "Local model",
    cloud: "Cloud provider",
  },
  engineTags: {
    system: "System",
    local: "On-device",
    cloud: "Cloud",
  },
};

function makeModel(overrides: Partial<Model> & Pick<Model, "id">): Model {
  return {
    name: overrides.name ?? overrides.id,
    engine: "engine-a",
    providedBySystem: false,
    runsInCloud: false,
    secretKey: null,
    group: null,
    sizeBytes: 100_000_000,
    languages: ["en"],
    localeMap: null,
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: false,
    state: "notInstalled",
    downloadedBytes: 0,
    ...overrides,
  };
}

function makeProvider(
  overrides: Partial<CloudAsrProvider> & Pick<CloudAsrProvider, "id">,
): CloudAsrProvider {
  return {
    name: overrides.name ?? overrides.id,
    protocol: "token-stream-ws",
    secretKey: `cloud_asr.${overrides.id}.api_key`,
    hasSecret: false,
    defaultEndpoint: "wss://speech.example.invalid/ws",
    regions: [],
    presetModels: ["v1"],
    languages: ["en"],
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: true,
    ...overrides,
  };
}

function makeContext(overrides?: {
  settings?: Partial<FallbackContext["settings"]>;
  models?: FallbackContext["models"];
  cloudProviders?: FallbackContext["cloudProviders"];
  supportsSystemAssets?: boolean;
  systemAssetsAvailable?: boolean | null;
  locale?: string;
}): FallbackContext {
  return {
    settings: {
      engine: null,
      localModel: null,
      cloudAsr: null,
      cloudAsrProviders: {},
      fallbacks: [],
      ...overrides?.settings,
    },
    models: overrides?.models ?? [
      makeModel({
        id: "system-speech",
        name: "System",
        providedBySystem: true,
        state: "installed",
      }),
      makeModel({ id: "qwen3-asr-0.6b-int8", name: "Qwen3-ASR 0.6B", state: "installed" }),
      makeModel({ id: "qwen3-asr-1.7b-q8-0", name: "Qwen3-ASR 1.7B", state: "installed" }),
      makeModel({ id: "local-c", name: "Local C", state: "notInstalled" }),
    ],
    cloudProviders: overrides?.cloudProviders ?? [
      makeProvider({ id: "soniox", name: "Soniox", hasSecret: true, presetModels: ["stt-rt-v6"] }),
      makeProvider({
        id: "deepgram",
        name: "Deepgram",
        hasSecret: false,
        presetModels: ["nova-3"],
      }),
      makeProvider({
        id: "dashscope",
        name: "Alibaba DashScope",
        defaultEndpoint: null,
        hasSecret: false,
        presetModels: ["qwen-audio-3.1"],
        regions: [
          {
            id: "cn-beijing",
            name: "China (Beijing)",
            localizedNames: { en: "China (Beijing)", "zh-CN": "中国（北京）" },
            endpoint: "wss://cn.example.invalid/ws",
            secretKey: "cloud_asr.dashscope.cn.api_key",
            hasSecret: true,
          },
          {
            id: "ap-southeast-1",
            name: "International (Singapore)",
            localizedNames: { en: "International (Singapore)", "zh-CN": "国际（新加坡）" },
            endpoint: "wss://intl.example.invalid/ws",
            secretKey: "cloud_asr.dashscope.intl.api_key",
            hasSecret: true,
          },
        ],
      }),
    ],
    supportsSystemAssets: overrides?.supportsSystemAssets ?? true,
    systemAssetsAvailable: overrides?.systemAssetsAvailable ?? true,
    locale: overrides?.locale ?? "en",
  };
}

test("normalizes fallbacks by exact engine + model identity and permits same-engine distinct models", () => {
  const ctx = makeContext();
  const normalized = normalizeFallbacks(
    {
      engine: "local",
      localModel: "qwen3-asr-0.6b-int8",
      cloudAsr: null,
      fallbacks: [
        { engine: "local", modelId: "qwen3-asr-0.6b-int8" },
        { engine: "local", modelId: "qwen3-asr-1.7b-q8-0" },
        { engine: "local", modelId: "qwen3-asr-1.7b-q8-0" },
        {
          engine: "cloud",
          provider: "dashscope",
          model: "qwen-audio-3.1",
          region: "cn-beijing",
          endpoint: "wss://cn.example.invalid/ws",
        },
        {
          engine: "cloud",
          provider: "dashscope",
          model: "qwen-audio-3.1",
          region: "cn-beijing",
          endpoint: null,
        },
        {
          engine: "cloud",
          provider: "dashscope",
          model: "qwen-audio-3.1",
          region: "ap-southeast-1",
          endpoint: "wss://intl.example.invalid/ws",
        },
        { engine: "system" },
        { engine: "system" },
      ],
    },
    ctx.cloudProviders,
  );

  assert.deepEqual(normalized, [
    { engine: "local", modelId: "qwen3-asr-1.7b-q8-0" },
    {
      engine: "cloud",
      provider: "dashscope",
      model: "qwen-audio-3.1",
      region: "cn-beijing",
      endpoint: "wss://cn.example.invalid/ws",
    },
    {
      engine: "cloud",
      provider: "dashscope",
      model: "qwen-audio-3.1",
      region: "ap-southeast-1",
      endpoint: "wss://intl.example.invalid/ws",
    },
    { engine: "system" },
  ]);
});

test("step-one engine options and step-two model choices enforce installed local and keyed cloud rules", () => {
  const ctx = makeContext({
    settings: {
      engine: "local",
      localModel: "qwen3-asr-0.6b-int8",
      fallbacks: [{ engine: "local", modelId: "qwen3-asr-1.7b-q8-0" }],
    },
  });

  const stepOne = buildFallbackEngineStepOptions(ctx);
  assert.deepEqual(
    stepOne.map((o) => [o.kind, o.canSelect, o.requiresModelSelection, o.disabledReason]),
    [
      ["system", true, false, null],
      ["local", true, true, null],
      ["cloud", true, true, null],
    ],
  );

  const localChoices = buildFallbackModelChoices("local", ctx);
  assert.deepEqual(
    localChoices.map((c) => [c.label, c.canAdd, c.disabledReason]),
    [
      ["Qwen3-ASR 0.6B", false, "sameAsPrimary"],
      ["Qwen3-ASR 1.7B", false, "alreadyInFallback"],
      ["Local C", false, "notDownloaded"],
    ],
  );

  const cloudChoices = buildFallbackModelChoices("cloud", ctx);
  assert.deepEqual(
    cloudChoices.map((c) => [c.label, c.canAdd, c.disabledReason]),
    [
      ["Soniox · stt-rt-v6", true, null],
      ["Alibaba DashScope · China (Beijing) · qwen-audio-3.1", true, null],
      ["Alibaba DashScope · International (Singapore) · qwen-audio-3.1", true, null],
    ],
  );

  const unkeyedCtx = makeContext({
    cloudProviders: [makeProvider({ id: "soniox", name: "Soniox", hasSecret: false })],
    supportsSystemAssets: true,
    systemAssetsAvailable: false,
  });
  assert.deepEqual(
    buildFallbackEngineStepOptions(unkeyedCtx).map((o) => [o.kind, o.canSelect, o.disabledReason]),
    [
      ["system", false, "osVersionTooOld"],
      ["local", true, null],
      ["cloud", false, "needsSecret"],
    ],
  );
});

test("supports adding, reordering, removing, formatting as Engine · Model, and exact primary deduplication", () => {
  const ctx = makeContext({
    settings: {
      engine: "local",
      localModel: "qwen3-asr-0.6b-int8",
      fallbacks: [],
    },
    locale: "zh-CN",
  });

  const local17b: SavedFallback = { engine: "local", modelId: "qwen3-asr-1.7b-q8-0" };
  const cloudBeij: SavedFallback = {
    engine: "cloud",
    provider: "dashscope",
    model: "qwen-audio-3.1",
    region: "cn-beijing",
    endpoint: "wss://cn.example.invalid/ws",
  };
  const systemEntry: SavedFallback = { engine: "system" };

  let list = addFallbackEntry(ctx.settings, local17b, ctx.cloudProviders);
  assert.deepEqual(list, [local17b]);
  assert.equal(
    addFallbackEntry({ ...ctx.settings, fallbacks: list! }, local17b, ctx.cloudProviders),
    null,
  );
  assert.equal(
    addFallbackEntry(
      { ...ctx.settings, fallbacks: list! },
      { engine: "local", modelId: "qwen3-asr-0.6b-int8" },
      ctx.cloudProviders,
    ),
    null,
  );

  list = addFallbackEntry({ ...ctx.settings, fallbacks: list! }, cloudBeij, ctx.cloudProviders);
  list = addFallbackEntry({ ...ctx.settings, fallbacks: list! }, systemEntry, ctx.cloudProviders);
  assert.deepEqual(list, [local17b, cloudBeij, systemEntry]);

  list = moveFallbackAt(list!, 2, "up");
  assert.deepEqual(list, [local17b, systemEntry, cloudBeij]);
  assert.equal(moveFallbackAt(list!, 0, "up"), null);
  assert.equal(moveFallbackAt(list!, 2, "down"), null);

  const views = buildFallbackEntryViews(
    { ...ctx, settings: { ...ctx.settings, fallbacks: list! } },
    LABELS,
  );
  assert.deepEqual(
    views.map((v) => [v.label, v.available, v.unavailableReason]),
    [
      ["On-device · Qwen3-ASR 1.7B", true, null],
      ["System speech recognition", true, null],
      ["Cloud · Alibaba DashScope · 中国（北京） · qwen-audio-3.1", true, null],
    ],
  );

  const filtered = filterFallbacksForPrimary(
    { engine: "local", localModel: "qwen3-asr-1.7b-q8-0", cloudAsr: null },
    list!,
    ctx.cloudProviders,
  );
  assert.equal(filtered.removedFromFallbacks, true);
  assert.deepEqual(filtered.fallbacks, [systemEntry, cloudBeij]);

  const degradedCtx = makeContext({
    settings: {
      engine: "local",
      localModel: "qwen3-asr-0.6b-int8",
      fallbacks: [
        {
          engine: "cloud",
          provider: "deepgram",
          model: "nova-3",
          region: null,
          endpoint: "wss://speech.example.invalid/ws",
        },
        { engine: "local", modelId: "local-c" },
      ],
    },
  });
  const degradedViews = buildFallbackEntryViews(degradedCtx, LABELS);
  assert.deepEqual(
    degradedViews.map((v) => [v.label, v.available, v.unavailableReason]),
    [
      ["Cloud · Deepgram · nova-3", false, "needsSecret"],
      ["On-device · Local C", false, "notDownloaded"],
    ],
  );
  assert.deepEqual(removeFallbackAt(degradedCtx.settings.fallbacks, 0), [
    { engine: "local", modelId: "local-c" },
  ]);
});

test("post-install local model activation preserves primary engine unless activating and removes only matching local fallback", () => {
  const otherLocal: SavedFallback = { engine: "local", modelId: "local-b" };
  const targetLocal: SavedFallback = { engine: "local", modelId: "local-a" };
  const systemEntry: SavedFallback = { engine: "system" };

  assert.deepEqual(
    planPostLocalInstall({ engine: null, localModel: null, fallbacks: [] }, "local-a", false),
    { engine: "local", localModel: "local-a", fallbacks: [] },
  );

  assert.equal(
    planPostLocalInstall(
      { engine: "cloud", localModel: null, fallbacks: [systemEntry] },
      "local-a",
      false,
    ),
    null,
  );

  assert.equal(
    planPostLocalInstall({ engine: "system", localModel: null, fallbacks: [] }, "local-a", false),
    null,
  );

  assert.deepEqual(
    planPostLocalInstall(
      { engine: "local", localModel: null, fallbacks: [targetLocal, otherLocal] },
      "local-a",
      false,
    ),
    { engine: "local", localModel: "local-a", fallbacks: [otherLocal] },
  );

  assert.deepEqual(
    planPostLocalInstall(
      { engine: "cloud", localModel: null, fallbacks: [targetLocal, otherLocal, systemEntry] },
      "local-a",
      true,
    ),
    { engine: "local", localModel: "local-a", fallbacks: [otherLocal, systemEntry] },
  );
});
