import assert from "node:assert/strict";
import { test } from "node:test";
import {
  filterLlmModelsByCapability,
  isDownloadableLocalLlm,
  isLlmModelInUse,
  llmModelRowState,
  llmModelUsageRoles,
  llmPickerState,
  summarizeLlmCapabilities,
} from "../src/lib/correction.ts";
import type { LlmModel } from "../src/services/dictation.ts";

function makeLlmModel(overrides: Partial<LlmModel> & Pick<LlmModel, "id">): LlmModel {
  return {
    name: overrides.id,
    customName: null,
    engine: "engine-a",
    providedBySystem: true,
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

test("llmPickerState filters strictly to available models and tracks empty or unavailable selections", () => {
  const readySystem = makeLlmModel({ id: "sys-ready", available: true, providedBySystem: true });
  const readyCloud = makeLlmModel({
    id: "cloud-ready",
    available: true,
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "provider.api_key",
  });
  const missingKeyCloud = makeLlmModel({
    id: "cloud-needs-key",
    available: false,
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "provider_b.api_key",
    unavailableReason: "secretMissing",
  });
  const disabledSystem = makeLlmModel({
    id: "sys-disabled",
    available: false,
    unavailableReason: "featureDisabled",
  });

  assert.deepEqual(llmPickerState([], null), { kind: "empty", reason: "none" });
  assert.deepEqual(llmPickerState([missingKeyCloud, disabledSystem], "cloud-needs-key"), {
    kind: "empty",
    reason: "allUnavailable",
  });

  const mixed = [readySystem, missingKeyCloud, readyCloud, disabledSystem];

  assert.deepEqual(llmPickerState(mixed, null), {
    kind: "ready",
    availableModels: [readySystem, readyCloud],
    selectedValue: null,
    selectedUnavailable: false,
  });

  assert.deepEqual(llmPickerState(mixed, "   "), {
    kind: "ready",
    availableModels: [readySystem, readyCloud],
    selectedValue: null,
    selectedUnavailable: false,
  });

  assert.deepEqual(llmPickerState(mixed, "cloud-ready"), {
    kind: "ready",
    availableModels: [readySystem, readyCloud],
    selectedValue: "cloud-ready",
    selectedUnavailable: false,
  });

  assert.deepEqual(llmPickerState(mixed, "cloud-needs-key"), {
    kind: "ready",
    availableModels: [readySystem, readyCloud],
    selectedValue: null,
    selectedUnavailable: true,
  });

  assert.deepEqual(llmPickerState(mixed, "removed-model"), {
    kind: "ready",
    availableModels: [readySystem, readyCloud],
    selectedValue: null,
    selectedUnavailable: true,
  });
});

test("downloadable local LLMs report download, progress, import, installed, and hard-unavailable states", () => {
  const notInstalled = makeLlmModel({
    id: "hy-mt2-1.8b-q4-k-m",
    engine: "llama-cpp",
    providedBySystem: false,
    runsInCloud: false,
    sizeBytes: 1_133_080_448,
    files: ["Hy-MT2-1.8B-Q4_K_M.gguf"],
    state: "notInstalled",
    license: "Apache-2.0",
    capabilities: ["translate"],
    recommendedFor: ["translate"],
    available: false,
    unavailableReason: "modelNotReady",
  });
  assert.equal(isDownloadableLocalLlm(notInstalled), true);
  assert.deepEqual(llmModelRowState(notInstalled, null), { kind: "localDownload" });
  assert.deepEqual(
    llmModelRowState(notInstalled, null, { downloadedBytes: 250, totalBytes: 1000 }, false),
    { kind: "localDownloading", percent: 25 },
  );
  assert.deepEqual(
    llmModelRowState(
      notInstalled,
      null,
      { phase: "verifying", downloadedBytes: 1000, totalBytes: 1000 },
      false,
    ),
    { kind: "localVerifying" },
  );
  assert.deepEqual(
    llmModelRowState(
      notInstalled,
      null,
      { phase: "unpacking", downloadedBytes: 1000, totalBytes: 1000 },
      false,
    ),
    { kind: "localUnpacking" },
  );
  assert.deepEqual(llmModelRowState(notInstalled, null, undefined, true), {
    kind: "localImporting",
  });

  const paused = {
    ...notInstalled,
    state: "paused" as const,
    downloadedBytes: 250_000_000,
    sizeBytes: 1_000_000_000,
  };
  assert.deepEqual(llmModelRowState(paused, null), {
    kind: "localPaused",
    percent: 25,
    downloadedBytes: 250_000_000,
    totalBytes: 1_000_000_000,
  });

  const installed = {
    ...notInstalled,
    state: "installed" as const,
    downloadedBytes: notInstalled.sizeBytes,
    available: true,
    unavailableReason: null,
  };
  assert.deepEqual(llmModelRowState(installed, null), { kind: "localInstalled" });

  const missingHelper = {
    ...notInstalled,
    unavailableReason: "helperMissing" as const,
  };
  assert.deepEqual(llmModelRowState(missingHelper, null), {
    kind: "unavailable",
    reason: "helperMissing",
  });

  const unsupportedHardware = {
    ...installed,
    available: false,
    unavailableReason: "unsupportedHardware" as const,
  };
  assert.deepEqual(llmModelRowState(unsupportedHardware, null), {
    kind: "unavailable",
    reason: "unsupportedHardware",
  });
});

test("filters language models by capability so translate-only models never appear in correction pickers", () => {
  const translatorOnly = makeLlmModel({
    id: "hy-mt2-1.8b-q4-k-m",
    providedBySystem: false,
    runsInCloud: false,
    state: "installed",
    capabilities: ["translate"],
    recommendedFor: ["translate"],
    available: true,
  });
  const generalLocal = makeLlmModel({
    id: "qwen3.5-4b-q4-k-m",
    providedBySystem: false,
    runsInCloud: false,
    state: "notInstalled",
    capabilities: ["correct", "translate"],
    recommendedFor: ["correct"],
    available: false,
    unavailableReason: "modelNotReady",
  });
  const all = [translatorOnly, generalLocal];

  assert.deepEqual(
    filterLlmModelsByCapability(all, "correct").map((m) => m.id),
    ["qwen3.5-4b-q4-k-m"],
  );
  assert.deepEqual(
    filterLlmModelsByCapability(all, "translate").map((m) => m.id),
    ["hy-mt2-1.8b-q4-k-m", "qwen3.5-4b-q4-k-m"],
  );

  assert.equal(summarizeLlmCapabilities([]), null);
  assert.equal(summarizeLlmCapabilities(["translate"]), "translate");
  assert.equal(summarizeLlmCapabilities(["correct"]), "correct");
  assert.equal(summarizeLlmCapabilities(["correct", "translate"]), "both");

  assert.deepEqual(llmPickerState(filterLlmModelsByCapability(all, "correct"), null), {
    kind: "empty",
    reason: "allUnavailable",
  });
  assert.deepEqual(llmPickerState(filterLlmModelsByCapability(all, "translate"), null), {
    kind: "ready",
    availableModels: [translatorOnly],
    selectedValue: null,
    selectedUnavailable: false,
  });

  const oldMacTranslate = makeLlmModel({
    id: "system-translate",
    engine: "system-translate",
    capabilities: ["translate"],
    available: false,
    unavailableReason: "systemTranslationUnsupportedOsVersion",
  });
  assert.deepEqual(llmModelRowState(oldMacTranslate, null), {
    kind: "unavailable",
    reason: "systemTranslationUnsupportedOsVersion",
  });
});

test("llmModelUsageRoles lists active roles in display order and powers isLlmModelInUse", () => {
  const settings = {
    llmModel: "model-shared",
    translationLlmModel: "  model-translate  ",
    askLlmModel: "model-shared",
  };
  assert.deepEqual(llmModelUsageRoles("model-translate", settings), ["translate"]);
  assert.deepEqual(llmModelUsageRoles("model-shared", settings), ["correct", "ask"]);
  assert.deepEqual(
    llmModelUsageRoles("model-all", {
      llmModel: "model-all",
      translationLlmModel: "model-all",
      askLlmModel: "model-all",
    }),
    ["translate", "correct", "ask"],
  );
  assert.deepEqual(llmModelUsageRoles("model-other", settings), []);
  assert.deepEqual(llmModelUsageRoles("model-shared", null), []);

  assert.equal(isLlmModelInUse("model-shared", settings), true);
  assert.equal(isLlmModelInUse("model-translate", settings), true);
  assert.equal(isLlmModelInUse("model-other", settings), false);
  assert.equal(isLlmModelInUse("model-shared", null), false);
});
