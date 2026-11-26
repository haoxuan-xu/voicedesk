import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CUSTOM_REGION_VALUE,
  applyRegionChoice,
  canSaveCloudAsrDraft,
  createCloudAsrDraft,
  effectiveSecretForConfig,
  isCloudProviderConfigured,
  localizedRegionName,
  removableSecretKeyForProvider,
  selectedRegionValue,
  toSaveCloudAsrInput,
  updateDraftEndpoint,
  validateCloudAsrEndpoint,
} from "../src/lib/cloudAsr.ts";
import type { CloudAsrProvider } from "../src/services/dictation.ts";

const SINGLE_PROVIDER: CloudAsrProvider = {
  id: "provider-single",
  name: "Single Provider",
  protocol: "token-stream-ws",
  secretKey: "cloud_asr.provider-single.api_key",
  hasSecret: false,
  defaultEndpoint: "wss://speech.example.invalid/ws",
  regions: [],
  presetModels: ["rt-v1", "rt-v2"],
  languages: ["en", "zh"],
  languageMixing: { kind: "mixed", maxLanguages: null },
  supportsHotwords: true,
};

const REGIONAL_PROVIDER: CloudAsrProvider = {
  id: "provider-regional",
  name: "Regional Provider",
  protocol: "task-duplex-ws",
  secretKey: "cloud_asr.provider-regional.api_key",
  hasSecret: false,
  defaultEndpoint: null,
  regions: [
    {
      id: "region-a",
      name: "Region A",
      localizedNames: { en: "Region A", "zh-CN": "区域甲", "zh-TW": "區域甲" },
      endpoint: "wss://a.example.invalid/ws",
      secretKey: "cloud_asr.provider-regional.region-a.api_key",
      hasSecret: true,
    },
    {
      id: "region-b",
      name: "Region B",
      localizedNames: { en: "Region B", "zh-CN": "区域乙", "zh-TW": "區域乙" },
      endpoint: "wss://b.example.invalid/ws",
      secretKey: "cloud_asr.provider-regional.region-b.api_key",
      hasSecret: false,
    },
  ],
  presetModels: ["stream-1"],
  languages: ["zh", "en"],
  languageMixing: { kind: "mixed", maxLanguages: 4 },
  supportsHotwords: true,
};

test("new provider draft shows default endpoint when present and never chooses a default model or region", () => {
  const singleDraft = createCloudAsrDraft(SINGLE_PROVIDER, null);
  assert.equal(singleDraft.model, "");
  assert.equal(singleDraft.region, null);
  assert.equal(singleDraft.endpoint, "wss://speech.example.invalid/ws");
  assert.equal(singleDraft.apiKey, "");
  assert.equal(canSaveCloudAsrDraft(singleDraft), false);

  const regionalDraft = createCloudAsrDraft(REGIONAL_PROVIDER, null);
  assert.equal(regionalDraft.model, "");
  assert.equal(regionalDraft.region, null);
  assert.equal(regionalDraft.endpoint, "");
  assert.equal(regionalDraft.apiKey, "");
  assert.equal(regionalDraft.hasStoredSecret, false);
  assert.equal(canSaveCloudAsrDraft(regionalDraft), false);
});

test("region switching and endpoint overrides track region-scoped secrets accurately", () => {
  let draft = createCloudAsrDraft(REGIONAL_PROVIDER, null);
  assert.equal(selectedRegionValue(draft, REGIONAL_PROVIDER), "");

  draft = applyRegionChoice(draft, REGIONAL_PROVIDER, "region-a");
  draft = { ...draft, model: "stream-1" };
  assert.equal(draft.region, "region-a");
  assert.equal(draft.endpoint, "wss://a.example.invalid/ws");
  assert.equal(draft.hasStoredSecret, true);
  assert.equal(selectedRegionValue(draft, REGIONAL_PROVIDER), "region-a");
  assert.equal(canSaveCloudAsrDraft(draft), true);

  draft = applyRegionChoice(draft, REGIONAL_PROVIDER, "region-b");
  assert.equal(draft.region, "region-b");
  assert.equal(draft.endpoint, "wss://b.example.invalid/ws");
  assert.equal(draft.hasStoredSecret, false);
  assert.equal(canSaveCloudAsrDraft(draft), false);

  draft = updateDraftEndpoint(draft, REGIONAL_PROVIDER, "wss://proxy.example.invalid/ws");
  assert.equal(draft.region, null);
  assert.equal(selectedRegionValue(draft, REGIONAL_PROVIDER), CUSTOM_REGION_VALUE);
  assert.equal(draft.hasStoredSecret, false);

  draft = { ...draft, model: "custom-model-v3", apiKey: "  sk-custom  " };
  assert.equal(canSaveCloudAsrDraft(draft), true);
  const input = toSaveCloudAsrInput(draft, {
    activateAsCloudModel: true,
    activateAsPrimaryEngine: true,
  });
  assert.deepEqual(input, {
    provider: "provider-regional",
    model: "custom-model-v3",
    region: null,
    endpoint: "wss://proxy.example.invalid/ws",
    apiKey: "sk-custom",
    clearApiKey: false,
    activateAsCloudModel: true,
    activateAsPrimaryEngine: true,
  });

  const configuredSettings = {
    cloudAsr: null,
    cloudAsrProviders: {
      "provider-regional": {
        model: "stream-1",
        region: "region-a",
        endpoint: "wss://a.example.invalid/ws",
      },
    },
  };
  assert.equal(isCloudProviderConfigured(REGIONAL_PROVIDER, configuredSettings), true);
  assert.equal(
    removableSecretKeyForProvider(REGIONAL_PROVIDER, configuredSettings),
    "cloud_asr.provider-regional.region-a.api_key",
  );
  assert.deepEqual(
    effectiveSecretForConfig(REGIONAL_PROVIDER, "region-b", "wss://b.example.invalid/ws"),
    { secretKey: "cloud_asr.provider-regional.region-b.api_key", hasSecret: false },
  );
});

test("validates WebSocket endpoints strictly and localizes region names without language special-casing", () => {
  assert.deepEqual(validateCloudAsrEndpoint("wss://speech.example.invalid/ws"), {
    ok: true,
    url: "wss://speech.example.invalid/ws",
  });
  assert.deepEqual(validateCloudAsrEndpoint("ws://127.0.0.1:8080/listen"), {
    ok: true,
    url: "ws://127.0.0.1:8080/listen",
  });
  for (const invalid of [
    "https://speech.example.invalid/ws",
    "wss://user:pass@speech.example.invalid/ws",
    "wss://speech.example.invalid/has space",
    "not a url",
  ]) {
    assert.deepEqual(validateCloudAsrEndpoint(invalid), { ok: false, reason: "invalid" }, invalid);
  }
  assert.deepEqual(validateCloudAsrEndpoint("   "), { ok: false, reason: "empty" });

  assert.equal(localizedRegionName(REGIONAL_PROVIDER.regions[0], "zh-CN"), "区域甲");
  assert.equal(localizedRegionName(REGIONAL_PROVIDER.regions[0], "zh-TW"), "區域甲");
  assert.equal(localizedRegionName(REGIONAL_PROVIDER.regions[0], "zh-Hant-HK"), "区域甲");
  assert.equal(localizedRegionName(REGIONAL_PROVIDER.regions[0], "en-US"), "Region A");
  assert.equal(localizedRegionName(REGIONAL_PROVIDER.regions[0], "fr-FR"), "Region A");
});
