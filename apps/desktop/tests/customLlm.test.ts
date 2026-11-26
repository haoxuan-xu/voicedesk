import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { llmModelRowState } from "../src/lib/correction.ts";
import {
  ALL_LLM_CAPABILITIES,
  applyPresetToDraft,
  canSaveCustomLlm,
  canTestCustomLlm,
  createCustomLlmDraft,
  editCustomLlmDraft,
  extractEndpointHost,
  normalizeEndpointPreview,
  orderLlmCapabilities,
  toSaveCustomLlmInput,
  toTestLlmConnectionInput,
  toggleLlmCapability,
} from "../src/lib/customLlm.ts";
import type { LlmModel, LlmPreset } from "../src/services/dictation.ts";

test("new custom LLM draft enables all three capabilities and validates required fields", () => {
  const draft = createCustomLlmDraft();
  assert.deepEqual(draft.capabilities, ["correct", "translate", "ask"]);
  assert.equal(canTestCustomLlm(draft), false);
  assert.equal(canSaveCustomLlm(draft), false);

  const preset: LlmPreset = {
    id: "provider-a",
    name: "Provider A",
    endpoint: "https://api.example.invalid/v1",
    recommendedModel: "starter-model",
    isLocalService: false,
  };
  const fromPreset = applyPresetToDraft(draft, preset);
  assert.equal(fromPreset.presetId, "provider-a");
  assert.equal(fromPreset.endpoint, "https://api.example.invalid/v1");
  assert.equal(fromPreset.remoteModel, "starter-model");
  assert.equal(canTestCustomLlm(fromPreset), true);
  assert.equal(canSaveCustomLlm(fromPreset), true);

  const overridden = { ...fromPreset, remoteModel: "strongest-model" };
  const saveInput = toSaveCustomLlmInput(overridden);
  assert.equal(saveInput.id, null);
  assert.equal(saveInput.name, "");
  assert.equal(saveInput.remoteModel, "strongest-model");
  assert.equal(saveInput.apiKey, null);
  assert.equal(saveInput.clearApiKey, false);
  assert.deepEqual(saveInput.capabilities, ["correct", "translate", "ask"]);

  const backToCustom = applyPresetToDraft(overridden, null);
  assert.equal(backToCustom.presetId, null);
  assert.equal(backToCustom.remoteModel, "strongest-model");
});

test("endpoint preview matches backend normalization and detects loopback local servers", () => {
  assert.deepEqual(normalizeEndpointPreview("http://localhost:11434"), {
    ok: true,
    url: "http://localhost:11434/v1/chat/completions",
    host: "localhost:11434",
    isLocal: true,
  });
  assert.deepEqual(normalizeEndpointPreview("http://127.0.0.1:1234/v1/"), {
    ok: true,
    url: "http://127.0.0.1:1234/v1/chat/completions",
    host: "127.0.0.1:1234",
    isLocal: true,
  });
  assert.deepEqual(normalizeEndpointPreview("https://api.example.invalid/v1beta/compat"), {
    ok: true,
    url: "https://api.example.invalid/v1beta/compat/chat/completions",
    host: "api.example.invalid",
    isLocal: false,
  });
  assert.deepEqual(normalizeEndpointPreview("https://api.example.invalid/chat/completions#frag"), {
    ok: true,
    url: "https://api.example.invalid/chat/completions",
    host: "api.example.invalid",
    isLocal: false,
  });
  assert.equal(extractEndpointHost("http://localhost:11434/v1"), "localhost:11434");
  assert.equal(extractEndpointHost("not a url"), null);

  assert.deepEqual(normalizeEndpointPreview("   "), { ok: false, reason: "empty" });
  for (const invalid of [
    "ftp://api.example.invalid/v1",
    "wss://api.example.invalid/v1",
    "https://user:pass@api.example.invalid/v1",
    "https://api.example.invalid/v1\n",
    "not-a-url",
  ]) {
    assert.deepEqual(normalizeEndpointPreview(invalid), { ok: false, reason: "invalid" }, invalid);
  }
});

test("capability toggles preserve canonical order and require at least one task to save", () => {
  assert.deepEqual(orderLlmCapabilities(["ask", "correct", "ask"]), ["correct", "ask"]);
  let caps = [...ALL_LLM_CAPABILITIES];
  caps = toggleLlmCapability(caps, "correct");
  assert.deepEqual(caps, ["translate", "ask"]);
  caps = toggleLlmCapability(caps, "translate");
  caps = toggleLlmCapability(caps, "ask");
  assert.deepEqual(caps, []);

  const draft = {
    ...createCustomLlmDraft(),
    endpoint: "http://localhost:11434/v1",
    remoteModel: "local-qwen",
    capabilities: caps,
  };
  assert.equal(canTestCustomLlm(draft), true);
  assert.equal(canSaveCustomLlm(draft), false);

  caps = toggleLlmCapability(caps, "translate");
  assert.equal(canSaveCustomLlm({ ...draft, capabilities: caps }), true);
});

test("edit draft never echoes secrets, keeps blank customName empty, and forwards presetId", () => {
  const existing: LlmModel = {
    id: "custom-llm-1",
    name: "Remote Strong",
    customName: "Remote Strong",
    engine: "custom-llm",
    providedBySystem: false,
    runsInCloud: true,
    custom: true,
    presetId: "provider-a",
    endpoint: "https://api.example.invalid/v1",
    remoteModel: "model-v2",
    secretKey: "custom_llm.custom-llm-1.api_key",
    hasSecret: true,
    isLocalService: false,
    sizeBytes: 0,
    files: [],
    state: "installed",
    downloadedBytes: 0,
    license: null,
    capabilities: ["translate", "ask"],
    recommendedFor: [],
    available: true,
    unavailableReason: null,
  };

  const draft = editCustomLlmDraft(existing);
  assert.equal(draft.mode, "edit");
  assert.equal(draft.name, "Remote Strong");
  assert.equal(draft.apiKey, "");
  assert.equal(draft.hasStoredSecret, true);
  assert.equal(draft.clearApiKey, false);
  assert.deepEqual(draft.capabilities, ["translate", "ask"]);

  const unnamedDraft = editCustomLlmDraft({ ...existing, name: "model-v2", customName: null });
  assert.equal(unnamedDraft.name, "");
  assert.equal(toSaveCustomLlmInput({ ...unnamedDraft, remoteModel: "model-v3" }).name, "");

  assert.deepEqual(toTestLlmConnectionInput(draft), {
    endpoint: "https://api.example.invalid/v1",
    remoteModel: "model-v2",
    presetId: "provider-a",
    apiKey: null,
    clearApiKey: false,
    existingModelId: "custom-llm-1",
  });

  const replacing = { ...draft, apiKey: "  sk-new  ", clearApiKey: true };
  assert.equal(toSaveCustomLlmInput(replacing).apiKey, "sk-new");
  assert.equal(toSaveCustomLlmInput(replacing).clearApiKey, false);

  const clearing = { ...draft, apiKey: "", clearApiKey: true };
  assert.equal(toSaveCustomLlmInput(clearing).apiKey, null);
  assert.equal(toSaveCustomLlmInput(clearing).clearApiKey, true);
  assert.equal(toTestLlmConnectionInput(clearing).clearApiKey, true);

  assert.deepEqual(llmModelRowState(existing, null), {
    kind: "custom",
    available: true,
    isLocalService: false,
    hasSecret: true,
    unavailableReason: null,
  });
});

test("product.conf.json declares five valid LLM presets including local server presets", () => {
  const product = JSON.parse(
    readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
  ) as {
    app: {
      llmPresets: Array<{
        id: string;
        name: string;
        endpoint: string;
        recommendedModel: string;
        maxContextTokens?: number;
        reasoningEffort?: string;
        legacyModelId?: string;
        legacySecretKey?: string;
      }>;
    };
  };

  const presets = product.app.llmPresets;
  assert.equal(presets.length, 5);
  const localCount = presets.filter((preset) => {
    const preview = normalizeEndpointPreview(preset.endpoint);
    assert.equal(preview.ok, true, `preset ${preset.id} must have a valid endpoint`);
    return preview.ok && preview.isLocal;
  }).length;
  assert.equal(localCount, 2);

  const legacyPresets = presets.filter(
    (preset) => Boolean(preset.legacyModelId) && Boolean(preset.legacySecretKey),
  );
  assert.equal(legacyPresets.length, 3);
  for (const preset of legacyPresets) {
    assert.ok(preset.reasoningEffort, `preset ${preset.id} must keep reasoningEffort`);
    assert.ok(
      typeof preset.maxContextTokens === "number" && preset.maxContextTokens > 0,
      `preset ${preset.id} must keep maxContextTokens`,
    );
  }
});
