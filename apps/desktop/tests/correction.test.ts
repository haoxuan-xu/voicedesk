import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  correctionPromptUpdate,
  filterLlmModelsByCapability,
  isInitialCorrectionPrompt,
  llmModelRowState,
  llmPickerState,
  normalizeLlmModelId,
  resetCorrectionPromptUpdate,
  resolveCorrectionPrompt,
  summarizeCorrection,
  visibleCorrectionInactiveReason,
} from "../src/lib/correction.ts";
import type { LlmModel } from "../src/services/dictation.ts";

const INITIAL_PROMPT = "Fix recognition mistakes and keep the original meaning.";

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

test("reports noModels when no language models exist and warns only when enabled", () => {
  assert.deepEqual(
    summarizeCorrection({
      models: [],
      selectedModelId: null,
      enabled: false,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "none",
      activeModelId: null,
      inactiveReason: null,
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models: [],
      selectedModelId: "stale-model",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "none",
      activeModelId: null,
      inactiveReason: "noModels",
    },
  );
});

test("reports allUnavailable when every language model is unavailable and blocks selection", () => {
  const disabled = makeLlmModel({
    id: "llm-a",
    available: false,
    unavailableReason: "featureDisabled",
  });
  const hardware = makeLlmModel({
    id: "llm-b",
    available: false,
    unavailableReason: "unsupportedHardware",
  });
  const missingReason = makeLlmModel({
    id: "llm-c",
    available: false,
    unavailableReason: null,
  });

  assert.deepEqual(llmModelRowState(disabled, null), {
    kind: "unavailable",
    reason: "featureDisabled",
  });
  assert.deepEqual(llmModelRowState(hardware, "llm-b"), {
    kind: "unavailable",
    reason: "unsupportedHardware",
  });
  assert.deepEqual(llmModelRowState(missingReason, null), {
    kind: "unavailable",
    reason: "other",
  });

  assert.deepEqual(
    summarizeCorrection({
      models: [disabled, hardware],
      selectedModelId: "llm-a",
      enabled: false,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "allUnavailable",
      activeModelId: null,
      inactiveReason: null,
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models: [disabled, hardware],
      selectedModelId: null,
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "allUnavailable",
      activeModelId: null,
      inactiveReason: "allUnavailable",
    },
  );
});

test("distinguishes cloud LLM needs-secret, ready, in-use, and non-secret unavailable rows", () => {
  const cloudNeedsKey = makeLlmModel({
    id: "cloud-llm-a",
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "provider_a.api_key",
    available: false,
    unavailableReason: "secretMissing",
  });
  const cloudReady = makeLlmModel({
    id: "cloud-llm-b",
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "provider_b.api_key",
    available: true,
    unavailableReason: null,
  });
  const cloudOtherError = makeLlmModel({
    id: "cloud-llm-c",
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "provider_c.api_key",
    available: false,
    unavailableReason: "other",
  });

  assert.deepEqual(llmModelRowState(cloudNeedsKey, null), { kind: "cloudNeedsSecret" });
  assert.deepEqual(llmModelRowState(cloudNeedsKey, "cloud-llm-a"), { kind: "cloudNeedsSecret" });

  assert.deepEqual(llmModelRowState(cloudReady, null), { kind: "cloudReady", inUse: false });
  assert.deepEqual(llmModelRowState(cloudReady, "cloud-llm-b"), {
    kind: "cloudReady",
    inUse: true,
  });

  assert.deepEqual(llmModelRowState(cloudOtherError, null), {
    kind: "unavailable",
    reason: "other",
  });

  assert.deepEqual(
    summarizeCorrection({
      models: [cloudNeedsKey, cloudReady],
      selectedModelId: "cloud-llm-a",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      inactiveReason: "selectedUnavailable",
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models: [cloudNeedsKey, cloudReady],
      selectedModelId: "cloud-llm-b",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: "cloud-llm-b",
      inactiveReason: null,
    },
  );
});

test("distinguishes available models, selection states, and inactive reasons", () => {
  const ready = makeLlmModel({ id: "llm-ready", available: true });
  const backup = makeLlmModel({ id: "llm-backup", available: true, providedBySystem: true });
  const unavailable = makeLlmModel({
    id: "llm-old",
    available: false,
    unavailableReason: "unsupportedOsVersion",
  });
  const models = [ready, backup, unavailable];

  assert.deepEqual(llmModelRowState(ready, "llm-ready"), { kind: "inUse" });
  assert.deepEqual(llmModelRowState(backup, "llm-ready"), { kind: "use" });
  assert.deepEqual(llmModelRowState(unavailable, "llm-old"), {
    kind: "unavailable",
    reason: "unsupportedOsVersion",
  });

  assert.deepEqual(
    summarizeCorrection({
      models,
      selectedModelId: null,
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      inactiveReason: "noModelSelected",
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models,
      selectedModelId: "   ",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      inactiveReason: "noModelSelected",
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models,
      selectedModelId: "llm-old",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: null,
      inactiveReason: "selectedUnavailable",
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models,
      selectedModelId: "llm-ready",
      enabled: true,
      savedPrompt: null,
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: "llm-ready",
      inactiveReason: null,
    },
  );

  assert.deepEqual(
    summarizeCorrection({
      models,
      selectedModelId: "llm-ready",
      enabled: true,
      savedPrompt: "   ",
      initialPrompt: INITIAL_PROMPT,
    }),
    {
      availability: "hasAvailable",
      activeModelId: "llm-ready",
      inactiveReason: "emptyPrompt",
    },
  );
});

test("shows initial prompt when saved prompt is null and preserves explicit edits", () => {
  assert.equal(resolveCorrectionPrompt(null, INITIAL_PROMPT), INITIAL_PROMPT);
  assert.equal(resolveCorrectionPrompt("Custom prompt", INITIAL_PROMPT), "Custom prompt");
  assert.equal(resolveCorrectionPrompt("", INITIAL_PROMPT), "");
  assert.equal(normalizeLlmModelId("  llm-a  "), "llm-a");
  assert.equal(normalizeLlmModelId("   "), null);
});

test("tracks default prompt state and restores custom prompts back to null", () => {
  assert.equal(isInitialCorrectionPrompt(null, INITIAL_PROMPT, INITIAL_PROMPT), true);
  assert.equal(isInitialCorrectionPrompt(null, "Unsaved edit", INITIAL_PROMPT), false);
  assert.equal(isInitialCorrectionPrompt("Custom", "Custom", INITIAL_PROMPT), false);
  assert.equal(isInitialCorrectionPrompt("", "", INITIAL_PROMPT), false);
  assert.equal(isInitialCorrectionPrompt(INITIAL_PROMPT, INITIAL_PROMPT, INITIAL_PROMPT), false);

  assert.equal(correctionPromptUpdate(INITIAL_PROMPT, null, INITIAL_PROMPT), null);
  assert.equal(correctionPromptUpdate("Custom", "Custom", INITIAL_PROMPT), null);
  assert.deepEqual(correctionPromptUpdate("Custom", null, INITIAL_PROMPT), {
    correctionPrompt: "Custom",
  });
  assert.deepEqual(correctionPromptUpdate(INITIAL_PROMPT, "Custom", INITIAL_PROMPT), {
    correctionPrompt: null,
  });
  assert.deepEqual(correctionPromptUpdate("", "Custom", INITIAL_PROMPT), {
    correctionPrompt: "",
  });

  assert.equal(resetCorrectionPromptUpdate(null), null);
  assert.deepEqual(resetCorrectionPromptUpdate(INITIAL_PROMPT), {
    correctionPrompt: null,
  });
  assert.deepEqual(resetCorrectionPromptUpdate("Custom"), {
    correctionPrompt: null,
  });
  assert.deepEqual(resetCorrectionPromptUpdate(""), {
    correctionPrompt: null,
  });
});

test("default prompts follow interface language when untouched, keep user edits across language switches, and reset to current locale", () => {
  type LocalePrompts = {
    prompts?: {
      correction?: string;
      translation?: string;
      ask?: string;
    };
  };
  const readPrompts = (code: string) => {
    const parsed = JSON.parse(
      readFileSync(new URL(`../src/i18n/locales/${code}.json`, import.meta.url), "utf8"),
    ) as LocalePrompts;
    assert.ok(parsed.prompts, `${code}: missing prompts section`);
    assert.ok(parsed.prompts.correction?.trim(), `${code}: empty correction prompt`);
    assert.ok(parsed.prompts.translation?.trim(), `${code}: empty translation prompt`);
    assert.ok(
      parsed.prompts.translation?.includes("{target_language}"),
      `${code}: translation prompt must keep {target_language} placeholder`,
    );
    assert.ok(parsed.prompts.ask?.trim(), `${code}: empty ask prompt`);
    return {
      correction: parsed.prompts.correction!,
      translation: parsed.prompts.translation!,
      ask: parsed.prompts.ask!,
    };
  };

  const en = readPrompts("en");
  const zhCN = readPrompts("zh-CN");
  const zhTW = readPrompts("zh-TW");

  assert.notEqual(en.correction, zhCN.correction);
  assert.notEqual(zhCN.correction, zhTW.correction);
  assert.notEqual(en.translation, zhCN.translation);
  assert.notEqual(zhCN.translation, zhTW.translation);
  assert.notEqual(en.ask, zhCN.ask);
  assert.notEqual(zhCN.ask, zhTW.ask);

  assert.equal(resolveCorrectionPrompt(null, en.correction), en.correction);
  assert.equal(resolveCorrectionPrompt(null, zhCN.correction), zhCN.correction);
  assert.equal(resolveCorrectionPrompt(null, zhTW.correction), zhTW.correction);
  assert.equal(isInitialCorrectionPrompt(null, zhCN.correction, zhCN.correction), true);

  const editChange = correctionPromptUpdate("My custom rule", null, zhCN.correction);
  assert.deepEqual(editChange, { correctionPrompt: "My custom rule" });
  const savedCustom = editChange.correctionPrompt;
  assert.equal(resolveCorrectionPrompt(savedCustom, en.correction), "My custom rule");
  assert.equal(resolveCorrectionPrompt(savedCustom, zhCN.correction), "My custom rule");
  assert.equal(resolveCorrectionPrompt(savedCustom, zhTW.correction), "My custom rule");
  assert.equal(isInitialCorrectionPrompt(savedCustom, savedCustom, en.correction), false);

  const emptyChange = correctionPromptUpdate("", null, en.correction);
  assert.deepEqual(emptyChange, { correctionPrompt: "" });
  assert.equal(resolveCorrectionPrompt(emptyChange.correctionPrompt, zhTW.correction), "");

  const resetChange = resetCorrectionPromptUpdate(savedCustom);
  assert.deepEqual(resetChange, { correctionPrompt: null });
  assert.equal(
    resolveCorrectionPrompt(resetChange.correctionPrompt, zhTW.correction),
    zhTW.correction,
  );
  assert.equal(resolveCorrectionPrompt(resetChange.correctionPrompt, en.correction), en.correction);

  const correctionSource = readFileSync(
    new URL("../src/components/settings/Correction.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(correctionSource.includes('t("prompts.correction")'), true);
  assert.equal(correctionSource.includes("INITIAL_CORRECTION_PROMPT"), false);
});

test("correction notice banner omits model-absence and unavailable-model reasons surfaced by the picker", () => {
  const ready = makeLlmModel({ id: "llm-ready", available: true });
  const unavailable = makeLlmModel({
    id: "llm-off",
    available: false,
    unavailableReason: "secretMissing",
  });

  assert.equal(
    visibleCorrectionInactiveReason(
      summarizeCorrection({
        models: [],
        selectedModelId: null,
        enabled: true,
        savedPrompt: null,
        initialPrompt: INITIAL_PROMPT,
      }).inactiveReason,
    ),
    null,
  );
  assert.equal(
    visibleCorrectionInactiveReason(
      summarizeCorrection({
        models: [unavailable],
        selectedModelId: "llm-off",
        enabled: true,
        savedPrompt: null,
        initialPrompt: INITIAL_PROMPT,
      }).inactiveReason,
    ),
    null,
  );
  assert.equal(
    visibleCorrectionInactiveReason(
      summarizeCorrection({
        models: [ready, unavailable],
        selectedModelId: "llm-off",
        enabled: true,
        savedPrompt: null,
        initialPrompt: INITIAL_PROMPT,
      }).inactiveReason,
    ),
    null,
  );
  const removedSummary = summarizeCorrection({
    models: [ready],
    selectedModelId: "deleted-model",
    enabled: true,
    savedPrompt: null,
    initialPrompt: INITIAL_PROMPT,
  });
  assert.equal(removedSummary.inactiveReason, "selectedUnavailable");
  assert.equal(visibleCorrectionInactiveReason(removedSummary.inactiveReason), null);

  assert.equal(
    visibleCorrectionInactiveReason(
      summarizeCorrection({
        models: [ready],
        selectedModelId: null,
        enabled: true,
        savedPrompt: null,
        initialPrompt: INITIAL_PROMPT,
      }).inactiveReason,
    ),
    "noModelSelected",
  );
  assert.equal(
    visibleCorrectionInactiveReason(
      summarizeCorrection({
        models: [ready],
        selectedModelId: "llm-ready",
        enabled: true,
        savedPrompt: "   ",
        initialPrompt: INITIAL_PROMPT,
      }).inactiveReason,
    ),
    "emptyPrompt",
  );
});

test("filterLlmModelsByCapability excludes translate-only system-translate from correction picker", () => {
  const systemTranslate = makeLlmModel({
    id: "system-translate",
    engine: "system-translate",
    capabilities: ["translate"],
  });
  const systemLlm = makeLlmModel({ id: "system-llm", engine: "system-llm" });
  const cloud = makeLlmModel({ id: "cloud-a", providedBySystem: false, runsInCloud: true });

  const filtered = filterLlmModelsByCapability([systemTranslate, systemLlm, cloud], "correct");
  assert.deepEqual(
    filtered.map((m) => m.id),
    ["system-llm", "cloud-a"],
  );
  assert.deepEqual(llmPickerState(filtered, "system-translate"), {
    kind: "ready",
    availableModels: [systemLlm, cloud],
    selectedValue: null,
    selectedUnavailable: true,
  });
});
