import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  recordingsDirectoryFromModelsLocation,
  revealFolderActionKey,
} from "../src/lib/audioRetention.ts";
import {
  buildFallbackEngineStepOptions,
  buildFallbackEntryViews,
  buildFallbackModelChoices,
} from "../src/lib/fallbackCandidates.ts";
import { languageName, secondaryLanguageName } from "../src/lib/languageName.ts";
import {
  groupLlmModelsBySource,
  llmModelSourceTab,
  partitionLocalLlmModels,
} from "../src/lib/llmSections.ts";
import { partitionLocalSpeechModels } from "../src/lib/localSpeechSections.ts";
import { combineInsertMethod, splitInsertMethod } from "../src/lib/outputMode.ts";
import type { Model } from "../src/services/dictation.ts";

const LABELS = {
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

test("fallback choices allow selecting another installed local model with persisted fallbacks and no UI preview state", () => {
  const context = {
    settings: {
      engine: "local" as const,
      localModel: "model-a",
      cloudAsr: null,
      cloudAsrProviders: {},
      fallbacks: [{ engine: "local" as const, modelId: "model-b" }],
    },
    models: [
      {
        id: "model-a",
        name: "Model A",
        providedBySystem: false,
        runsInCloud: false,
        state: "installed" as const,
      },
      {
        id: "model-b",
        name: "Model B",
        providedBySystem: false,
        runsInCloud: false,
        state: "installed" as const,
      },
      {
        id: "model-c",
        name: "Model C",
        providedBySystem: false,
        runsInCloud: false,
        state: "notInstalled" as const,
      },
      {
        id: "system-speech",
        name: "System Speech",
        providedBySystem: true,
        runsInCloud: false,
        state: "installed" as const,
      },
    ],
    cloudProviders: [],
    supportsSystemAssets: true,
    systemAssetsAvailable: true,
    locale: "en",
  };

  const stepOne = buildFallbackEngineStepOptions(context);
  assert.equal(stepOne.find((o) => o.kind === "local")?.canSelect, true);

  const localChoices = buildFallbackModelChoices("local", context);
  const modelA = localChoices.find((item) => item.id === "local:model-a");
  const modelB = localChoices.find((item) => item.id === "local:model-b");
  const modelC = localChoices.find((item) => item.id === "local:model-c");

  assert.equal(modelA?.canAdd, false);
  assert.equal(modelA?.disabledReason, "sameAsPrimary");
  assert.equal(modelB?.canAdd, false);
  assert.equal(modelB?.disabledReason, "alreadyInFallback");
  assert.equal(modelC?.canAdd, false);
  assert.equal(modelC?.disabledReason, "notDownloaded");

  const entries = buildFallbackEntryViews(context, LABELS);
  assert.equal(entries.length, 1);
  assert.equal(entries[0].label, "On-device · Model B");

  const sectionSource = readFileSync(
    new URL("../src/components/settings/DictationModelsSection.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(sectionSource.includes("previewLocalFallbacks"), false);
  const fallbackSource = readFileSync(
    new URL("../src/components/settings/FallbackEnginesSection.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(fallbackSource.includes("previewOnly"), false);
});

test("groupLlmModelsBySource separates on-device, system, and cloud/local-service models cleanly", () => {
  const models = [
    {
      id: "local-1",
      providedBySystem: false,
      runsInCloud: false,
      custom: false,
      isLocalService: false,
    },
    {
      id: "sys-1",
      providedBySystem: true,
      runsInCloud: false,
      custom: false,
      isLocalService: false,
    },
    {
      id: "cloud-1",
      providedBySystem: false,
      runsInCloud: true,
      custom: true,
      isLocalService: false,
    },
    {
      id: "local-api-1",
      providedBySystem: false,
      runsInCloud: false,
      custom: true,
      isLocalService: true,
    },
  ];

  assert.equal(llmModelSourceTab(models[0]), "local");
  assert.equal(llmModelSourceTab(models[1]), "system");
  assert.equal(llmModelSourceTab(models[2]), "remote");
  assert.equal(llmModelSourceTab(models[3]), "remote");

  const grouped = groupLlmModelsBySource(models);
  assert.deepEqual(
    grouped.local.map((m) => m.id),
    ["local-1"],
  );
  assert.deepEqual(
    grouped.system.map((m) => m.id),
    ["sys-1"],
  );
  assert.deepEqual(
    grouped.remote.map((m) => m.id),
    ["cloud-1", "local-api-1"],
  );
});

test("redesigned settings cards do not render inline status banners inside cards", () => {
  const files = ["Dictation.tsx", "Correction.tsx", "Translation.tsx"];
  for (const name of files) {
    const source = readFileSync(
      new URL(`../src/components/settings/${name}`, import.meta.url),
      "utf8",
    );
    assert.equal(
      source.includes("output-notice"),
      false,
      `${name} must not render inline output-notice inside a card`,
    );
    assert.equal(
      source.includes("correction-notice"),
      false,
      `${name} must not render inline correction-notice inside a card`,
    );
    assert.equal(
      source.includes("translation-notice"),
      false,
      `${name} must not render inline translation-notice inside a card`,
    );
    assert.equal(
      source.includes("inserting-notice"),
      false,
      `${name} must not render inline inserting-notice inside a card`,
    );
  }
});

test("recordingsDirectoryFromModelsLocation and revealFolderActionKey handle every platform", () => {
  assert.equal(recordingsDirectoryFromModelsLocation("/data/app/models"), "/data/app/recordings");
  assert.equal(
    recordingsDirectoryFromModelsLocation("/data/app/models/installed"),
    "/data/app/recordings",
  );
  assert.equal(
    recordingsDirectoryFromModelsLocation("C:\\data\\app\\models\\"),
    "C:\\data\\app\\recordings",
  );
  assert.equal(
    recordingsDirectoryFromModelsLocation("C:\\data\\app\\models\\installed\\"),
    "C:\\data\\app\\recordings",
  );
  assert.equal(recordingsDirectoryFromModelsLocation(""), null);
  assert.equal(recordingsDirectoryFromModelsLocation("/other/path"), null);

  assert.equal(revealFolderActionKey("macos"), "macos");
  assert.equal(revealFolderActionKey("windows"), "windows");
  assert.equal(revealFolderActionKey("linux"), "other");
});

test("output method lives under Dictation and clipboard millisecond waits are removed from Advanced UI", () => {
  const general = readFileSync(
    new URL("../src/components/settings/General.tsx", import.meta.url),
    "utf8",
  );
  const dictation = readFileSync(
    new URL("../src/components/settings/Dictation.tsx", import.meta.url),
    "utf8",
  );
  const advanced = readFileSync(
    new URL("../src/components/settings/Advanced.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(general.includes("insertMethod"), false);
  assert.equal(general.includes("HistorySettings"), false);
  assert.equal(dictation.includes("splitInsertMethod"), true);
  assert.equal(advanced.includes("pasteRestoreWaits"), false);
  assert.equal(advanced.includes("<HistorySettings />"), true);
});

test("splitInsertMethod and combineInsertMethod round-trip every InsertMethod losslessly", () => {
  const methods = [
    "paste-with-clipboard-restore",
    "paste-keeping-text",
    "simulated-typing",
    "copy-only",
  ] as const;
  for (const method of methods) {
    const { mode, keepInClipboard } = splitInsertMethod(method);
    assert.equal(combineInsertMethod(mode, keepInClipboard), method);
  }
});

test("languageName uses standard parenthesized regional form and secondaryLanguageName is always non-empty", () => {
  assert.ok(languageName("en-AU", "zh-CN").includes("（"));
  assert.ok(languageName("en-US", "zh-CN").includes("（"));
  assert.notEqual(secondaryLanguageName("zh", "zh-CN"), "");
  assert.notEqual(secondaryLanguageName("zh-HK", "zh-CN"), languageName("zh-HK", "zh-CN"));
  assert.equal(secondaryLanguageName("en-GB", "en"), "en-GB");
});

function speechFixture(overrides: Partial<Model> & { id: string; name: string }): Model {
  return {
    engine: "sherpa-onnx",
    providedBySystem: false,
    runsInCloud: false,
    secretKey: null,
    group: null,
    sizeBytes: 500_000_000,
    languages: ["zh", "en"],
    localeMap: null,
    languageMixing: { kind: "autoDetectOne" },
    supportsHotwords: false,
    state: "notInstalled",
    downloadedBytes: 0,
    ...overrides,
  };
}

test("local speech models panel has no preview placeholders or simulated timers", () => {
  const sectionsSource = readFileSync(
    new URL("../src/lib/localSpeechSections.ts", import.meta.url),
    "utf8",
  );
  const panelSource = readFileSync(
    new URL("../src/components/settings/LocalSpeechModelsPanel.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(sectionsSource.includes("LOCAL_SPEECH_PREVIEW_MODELS"), false);
  assert.equal(sectionsSource.includes("preview-"), false);
  assert.equal(panelSource.includes("setInterval"), false);
  assert.equal(panelSource.includes("previewStates"), false);
});

test("partitionLocalSpeechModels keeps installed, downloading, and paused models above the divider and splits remaining by language coverage", () => {
  const models: Model[] = [
    speechFixture({
      id: "sense-voice-small-int8",
      name: "SenseVoice Small",
      state: "installed",
      languages: ["zh", "en", "ja", "ko", "yue"],
    }),
    speechFixture({
      id: "whisper-large-v3-turbo-int8",
      name: "Whisper Large v3 Turbo",
      state: "downloading",
      languages: ["zh", "en"],
    }),
    speechFixture({
      id: "qwen3-asr-0.6b-int8",
      name: "Qwen3-ASR 0.6B",
      state: "paused",
      downloadedBytes: 200_000_000,
      languages: ["zh", "en"],
    }),
    speechFixture({
      id: "whisper-small-int8",
      name: "Whisper Small",
      state: "notInstalled",
      languages: ["zh", "en"],
    }),
    speechFixture({
      id: "parakeet-tdt-0.6b-v2-int8",
      name: "Parakeet TDT v2",
      state: "notInstalled",
      languages: ["en"],
      languageMixing: { kind: "one" },
    }),
  ];
  const partitions = partitionLocalSpeechModels({
    models,
    chosenId: "sense-voice-small-int8",
    userLanguages: ["zh", "en"],
    progressById: {
      "whisper-large-v3-turbo-int8": {
        model: "whisper-large-v3-turbo-int8",
        downloadedBytes: 100,
        totalBytes: 1000,
        phase: "downloading",
      },
    },
    importingById: {},
  });

  assert.deepEqual(
    partitions.onThisComputer.map((m) => m.id),
    ["sense-voice-small-int8", "whisper-large-v3-turbo-int8", "qwen3-asr-0.6b-int8"],
  );
  assert.deepEqual(
    partitions.matchingLanguages.map((m) => m.id),
    ["whisper-small-int8"],
  );
  assert.deepEqual(
    partitions.partialLanguages.map((m) => m.id),
    ["parakeet-tdt-0.6b-v2-int8"],
  );
});

test("partitionLocalLlmModels places paused local language models in onThisComputer", () => {
  const partitions = partitionLocalLlmModels({
    models: [
      { id: "m-installed", state: "installed" as const, capabilities: ["translate" as const] },
      { id: "m-paused", state: "paused" as const, capabilities: ["correct" as const] },
      { id: "m-available", state: "notInstalled" as const, capabilities: ["correct" as const] },
    ],
    progressById: {},
    importingById: {},
  });
  assert.deepEqual(
    partitions.onThisComputer.map((m) => m.id),
    ["m-installed", "m-paused"],
  );
  assert.deepEqual(
    partitions.available.map((m) => m.id),
    ["m-available"],
  );
});

test("system speech provider exposes a static first-language-only note outside the card in all three locales", () => {
  const dictationModels = readFileSync(
    new URL("../src/components/settings/DictationModelsSection.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(
    dictationModels.includes("settings.models.systemAssets.firstLanguageOnly"),
    true,
    "DictationModelsSection must render the static first-language-only note for system speech",
  );

  for (const code of ["en", "zh-CN", "zh-TW"]) {
    const locale = JSON.parse(
      readFileSync(new URL(`../src/i18n/locales/${code}.json`, import.meta.url), "utf8"),
    ) as {
      settings: { models: { systemAssets: { firstLanguageOnly?: string } } };
    };
    const note = locale.settings.models.systemAssets.firstLanguageOnly;
    assert.equal(typeof note, "string", `${code}: missing firstLanguageOnly`);
    assert.ok(note && note.trim().length > 0, `${code}: empty firstLanguageOnly`);
  }
});
