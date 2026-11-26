import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import {
  MODEL_MISSING_TOAST_ID,
  MODE_NOT_READY_TOAST_ID,
  SETTINGS_SECTIONS,
  normalizeOpenSettingsTarget,
  noticeToastId,
  settingsTargetForNotice,
} from "../src/lib/settingsSections.ts";

type LocaleJson = {
  home: { stats: { learned: { label: string } } };
  dictionary: {
    filters: { learned: string; learnedWithPending: string };
    sources: { learned: string };
  };
  settings: {
    sections: Record<string, string>;
    groups: Record<string, string>;
    models: { llm: Record<string, unknown> };
    correction: { model: Record<string, string> };
    dictation: { languages: { title: string } };
    learning: { enabled: { title: string; description: string } };
  };
};

function readLocale(code: string): LocaleJson {
  return JSON.parse(
    readFileSync(new URL(`../src/i18n/locales/${code}.json`, import.meta.url), "utf8"),
  ) as LocaleJson;
}

test("settings sidebar has the six top-level sections in exact order with matching localized labels", () => {
  assert.deepEqual(SETTINGS_SECTIONS, [
    "general",
    "dictation",
    "speech",
    "llm",
    "advanced",
    "about",
  ]);

  for (const code of ["en", "zh-CN", "zh-TW"]) {
    const locale = readLocale(code);
    assert.deepEqual(Object.keys(locale.settings.sections), [...SETTINGS_SECTIONS]);
    for (const id of SETTINGS_SECTIONS) {
      const label = locale.settings.sections[id];
      assert.equal(typeof label, "string");
      assert.ok(label.trim().length > 0, `${code}: section ${id} label must not be empty`);
    }
  }
});

test("learning terminology and recognition language titles are updated consistently across locales", () => {
  const en = readLocale("en");
  const zhCN = readLocale("zh-CN");
  const zhTW = readLocale("zh-TW");

  assert.equal(en.settings.dictation.languages.title, "Recognition languages");
  assert.equal(zhCN.settings.dictation.languages.title, "识别语言");
  assert.equal(zhTW.settings.dictation.languages.title, "辨識語言");

  assert.equal(en.settings.learning.enabled.title, "Vocabulary learning");
  assert.equal(zhCN.settings.learning.enabled.title, "词汇学习");
  assert.equal(zhTW.settings.learning.enabled.title, "詞彙學習");

  assert.ok(
    en.settings.learning.enabled.description.toLowerCase().includes("without uploading"),
    "en learning description must preserve privacy statement",
  );
  assert.ok(
    zhCN.settings.learning.enabled.description.includes("不上传任何文字"),
    "zh-CN learning description must preserve privacy statement",
  );
  assert.ok(
    zhTW.settings.learning.enabled.description.includes("不上傳任何文字"),
    "zh-TW learning description must preserve privacy statement",
  );

  for (const locale of [en, zhCN, zhTW]) {
    assert.equal("fillers" in locale.settings.groups, false);
    assert.equal("allUnavailable" in locale.settings.correction.model, false);
    assert.equal("description" in locale.settings.models.llm, false);
  }

  assert.equal(en.dictionary.filters.learned, "Learned");
  assert.equal(zhCN.dictionary.filters.learned, "学习");
  assert.equal(zhTW.dictionary.filters.learned, "學習");

  assert.equal(en.dictionary.sources.learned, "Learned");
  assert.equal(zhCN.dictionary.sources.learned, "学习");
  assert.equal(zhTW.dictionary.sources.learned, "學習");

  assert.equal(zhCN.home.stats.learned.label, "已学词条");
  assert.equal(zhTW.home.stats.learned.label, "已學詞條");

  for (const code of ["en", "zh-CN", "zh-TW"]) {
    const raw = readFileSync(new URL(`../src/i18n/locales/${code}.json`, import.meta.url), "utf8");
    assert.equal(raw.includes("自动学习"), false, `${code} must not contain "自动学习"`);
    assert.equal(raw.includes("自動學習"), false, `${code} must not contain "自動學習"`);
    assert.equal(
      raw.toLowerCase().includes("automatic learning"),
      false,
      `${code} must not contain "automatic learning"`,
    );
  }
});

test("LlmModelList is rendered only inside SmartProcessing", () => {
  const settingsDir = new URL("../src/components/settings/", import.meta.url);
  const files = readdirSync(settingsDir).filter((name) => name.endsWith(".tsx"));
  const callers = files.filter((file) => {
    if (file === "LlmModelList.tsx") return false;
    const content = readFileSync(new URL(file, settingsDir), "utf8");
    return content.includes("LlmModelList");
  });
  assert.deepEqual(callers, ["SmartProcessing.tsx"]);
});

test("HotkeyRecorder is used in Dictation, Translation, and AskSection, and shortcutSharedNotice lives in Advanced", () => {
  const settingsDir = new URL("../src/components/settings/", import.meta.url);
  const files = readdirSync(settingsDir)
    .filter((name) => name.endsWith(".tsx"))
    .sort();
  const recorderCallers = files.filter((file) => {
    if (file === "HotkeyRecorder.tsx") return false;
    const content = readFileSync(new URL(file, settingsDir), "utf8");
    return content.includes("HotkeyRecorder");
  });
  assert.deepEqual(recorderCallers, ["AskSection.tsx", "Dictation.tsx", "Translation.tsx"]);

  const conflictCallers = files.filter((file) => {
    const content = readFileSync(new URL(file, settingsDir), "utf8");
    return content.includes("shortcutSharedNotice");
  });
  assert.deepEqual(conflictCallers, ["Advanced.tsx"]);
});

test("normalizeOpenSettingsTarget maps legacy ask, models, and translation requests to llm section", () => {
  assert.deepEqual(normalizeOpenSettingsTarget("ask"), { section: "llm" });
  assert.deepEqual(normalizeOpenSettingsTarget("models"), { section: "llm" });
  assert.deepEqual(normalizeOpenSettingsTarget("translation"), { section: "llm" });
  assert.deepEqual(normalizeOpenSettingsTarget("speech"), { section: "speech" });
  assert.deepEqual(normalizeOpenSettingsTarget("shortcuts"), { section: "dictation" });
  assert.deepEqual(normalizeOpenSettingsTarget("unknown"), { section: "general" });
});

test("settingsTargetForNotice routes each notification action to the matching settings section", () => {
  assert.deepEqual(settingsTargetForNotice({ kind: "modelMissing" }), { section: "speech" });
  assert.equal(noticeToastId({ kind: "modelMissing" }), MODEL_MISSING_TOAST_ID);
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modelUnavailable",
      problem: { reason: "modelStore", permission: null },
    }),
    { section: "speech" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modelUnavailable",
      problem: { reason: "unsupported", permission: null },
    }),
    { section: "speech" },
  );
  assert.equal(
    noticeToastId({
      kind: "modelUnavailable",
      problem: { reason: "modelStore", permission: null },
    }),
    MODEL_MISSING_TOAST_ID,
  );
  assert.equal(
    noticeToastId({
      kind: "modeNotReady",
      mode: "translate",
      reason: "targetLanguageMissing",
    }),
    MODE_NOT_READY_TOAST_ID,
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "failed",
      problem: { reason: "systemSpeechAssetMissing", permission: null },
      text: null,
    }),
    { section: "speech" },
  );
  assert.equal(
    settingsTargetForNotice({
      kind: "failed",
      problem: { reason: "secretMissing", permission: null },
      text: null,
    }),
    null,
  );
  assert.equal(
    settingsTargetForNotice({
      kind: "failed",
      problem: { reason: "authenticationFailed", permission: null },
      text: null,
    }),
    null,
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "error",
      problem: { reason: "systemSpeechAssetMissing", permission: null },
      fromShortcut: true,
    }),
    { section: "speech" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modeNotReady",
      mode: "translate",
      reason: "targetLanguageMissing",
    }),
    { section: "llm" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modeNotReady",
      mode: "ask",
      reason: "llmModelMissing",
    }),
    { section: "llm" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modeNotReady",
      mode: "translate",
      reason: "llmModelMissing",
    }),
    { section: "llm" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "modeNotReady",
      mode: "translate",
      reason: "llmModelUnavailable",
    }),
    { section: "llm" },
  );
  assert.equal(
    settingsTargetForNotice({
      kind: "modeNotReady",
      mode: "translate",
      reason: "llmModelUnavailable",
      unavailableReason: "modelNotReady",
    }),
    null,
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "error",
      problem: { reason: "secretMissing", permission: null },
      fromShortcut: true,
    }),
    { section: "speech" },
  );
  assert.deepEqual(
    settingsTargetForNotice({
      kind: "error",
      problem: { reason: "authenticationFailed", permission: null },
      fromShortcut: false,
    }),
    { section: "speech" },
  );
  assert.equal(
    settingsTargetForNotice({
      kind: "error",
      problem: { reason: "asrEngine", permission: null },
      fromShortcut: true,
    }),
    null,
  );
  assert.equal(
    noticeToastId({
      kind: "error",
      problem: { reason: "asrEngine", permission: null },
      fromShortcut: true,
    }),
    undefined,
  );
  assert.equal(settingsTargetForNotice({ kind: "cancelled" }), null);
});
