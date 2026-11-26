import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  formatMacosVersion,
  MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
} from "../src/lib/systemHelpers.ts";

test("formatMacosVersion trims redundant trailing .0 and preserves non-zero minor or patch versions", () => {
  assert.equal(formatMacosVersion("26.0"), "26");
  assert.equal(formatMacosVersion(" 26.0 "), "26");
  assert.equal(formatMacosVersion("26.4"), "26.4");
  assert.equal(formatMacosVersion("26.7.2"), "26.7.2");
  assert.equal(formatMacosVersion("27"), "27");
});

test("MINIMUM_SYSTEM_HELPER_MACOS_VERSION reads from helpers/system-helpers.json and locales interpolate version", () => {
  const shared = JSON.parse(
    readFileSync(new URL("../../../helpers/system-helpers.json", import.meta.url), "utf8"),
  ) as { minimumMacosVersion: string };
  assert.equal(MINIMUM_SYSTEM_HELPER_MACOS_VERSION, formatMacosVersion(shared.minimumMacosVersion));

  for (const locale of ["en", "zh-CN", "zh-TW"]) {
    const raw = readFileSync(
      new URL(`../src/i18n/locales/${locale}.json`, import.meta.url),
      "utf8",
    );
    assert.ok(
      !raw.includes("macOS 26"),
      `${locale}.json must interpolate {{version}} instead of hardcoding macOS 26`,
    );
    const dict = JSON.parse(raw) as {
      errors: {
        systemSpeechUnsupportedOsVersion: string;
        systemTranslationUnsupportedOsVersion: string;
        llmUnavailable: { systemTranslationUnsupportedOsVersion: string };
      };
      settings: { models: { systemAssets: { unavailable: string } } };
    };
    for (const copy of [
      dict.errors.systemSpeechUnsupportedOsVersion,
      dict.errors.systemTranslationUnsupportedOsVersion,
      dict.errors.llmUnavailable.systemTranslationUnsupportedOsVersion,
      dict.settings.models.systemAssets.unavailable,
    ]) {
      assert.ok(copy.includes("{{version}}"), `${locale}: missing {{version}} in ${copy}`);
    }
  }
});
