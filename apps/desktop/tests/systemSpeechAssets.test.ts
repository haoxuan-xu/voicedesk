import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  canStartDownloadAfterRelease,
  determinateProgressPercent,
  effectiveAssetState,
  isQuotaFullForLocale,
  isQuotaFullProblem,
  localeDisplayTag,
} from "../src/lib/systemSpeechAssets.ts";

test("detects quota-full backend problems and local slot saturation without auto-releasing", () => {
  assert.equal(isQuotaFullProblem({ reason: "systemSpeechQuotaFull", permission: null }), true);
  assert.equal(isQuotaFullProblem({ reason: "systemSpeechAssetMissing", permission: null }), false);
  assert.equal(isQuotaFullProblem(new Error("boom")), false);
  assert.equal(isQuotaFullProblem(null), false);

  const full = {
    maxReservedLocales: 5,
    reservedLocales: ["en_US", "yue_CN", "zh_CN", "zh_HK", "zh_TW"],
  };
  assert.equal(isQuotaFullForLocale(full, "ja_JP"), true);
  assert.equal(isQuotaFullForLocale(full, "zh_CN"), false);
  assert.equal(canStartDownloadAfterRelease(full, "ja_JP"), false);

  const afterRelease = {
    maxReservedLocales: 5,
    reservedLocales: ["en_US", "yue_CN", "zh_CN", "zh_HK"],
  };
  assert.equal(isQuotaFullForLocale(afterRelease, "ja_JP"), false);
  assert.equal(canStartDownloadAfterRelease(afterRelease, "ja_JP"), true);
  assert.equal(canStartDownloadAfterRelease(afterRelease, null), false);

  assert.equal(
    isQuotaFullForLocale({ maxReservedLocales: 0, reservedLocales: [] }, "ja_JP"),
    false,
  );
});

test("overlays active download progress and distinguishes determinate from indeterminate progress", () => {
  const downloadable = { locale: "ja_JP", state: "downloadable" as const };
  const unsupported = { locale: null, state: "unsupported" as const };

  assert.equal(effectiveAssetState(downloadable, {}), "downloadable");
  assert.equal(effectiveAssetState(downloadable, { ja_JP: null }), "downloading");
  assert.equal(effectiveAssetState(unsupported, { ja_JP: null }), "unsupported");

  assert.equal(determinateProgressPercent(null), null);
  assert.equal(determinateProgressPercent({ percent: null, indeterminate: true }), null);
  assert.equal(determinateProgressPercent({ percent: 0, indeterminate: true }), null);
  assert.equal(determinateProgressPercent({ percent: 42, indeterminate: false }), 42);
  assert.equal(determinateProgressPercent({ percent: 150, indeterminate: false }), 100);
  assert.equal(determinateProgressPercent({ percent: -5, indeterminate: false }), 0);

  assert.equal(localeDisplayTag("zh_CN"), "zh-CN");
  assert.equal(localeDisplayTag("  ja_JP "), "ja-JP");
});

test("removed partial-missing system speech notices do not linger in locales or frontend code", () => {
  for (const uiLang of ["zh-CN", "zh-TW", "en"] as const) {
    const dict = JSON.parse(
      readFileSync(new URL(`../src/i18n/locales/${uiLang}.json`, import.meta.url), "utf8"),
    ) as {
      dictation: Record<string, unknown> & { capsule: Record<string, unknown> };
    };
    assert.equal(
      "systemSpeechAssetsPartialMissing" in dict.dictation,
      false,
      `${uiLang}: dictation.systemSpeechAssetsPartialMissing must be removed`,
    );
    assert.equal(
      "systemSpeechAssetsPartialMissing" in dict.dictation.capsule,
      false,
      `${uiLang}: dictation.capsule.systemSpeechAssetsPartialMissing must be removed`,
    );
    assert.equal(
      "systemSpeechAssetsPartialMissingMany" in dict.dictation.capsule,
      false,
      `${uiLang}: dictation.capsule.systemSpeechAssetsPartialMissingMany must be removed`,
    );
  }

  for (const relPath of [
    "../src/services/dictation.ts",
    "../src/lib/capsule.ts",
    "../src/lib/settingsSections.ts",
    "../src/lib/systemSpeechAssets.ts",
    "../src/components/dictation/Notices.tsx",
    "../src/components/dictation/Capsule.tsx",
  ]) {
    const source = readFileSync(new URL(relPath, import.meta.url), "utf8");
    assert.equal(
      source.includes("systemSpeechAssetsPartialMissing"),
      false,
      `${relPath} must not reference systemSpeechAssetsPartialMissing`,
    );
  }
});
