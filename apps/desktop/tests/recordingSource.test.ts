import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";
import type { RecordingSource } from "../src/lib/recordingSource.ts";

function readJson(relativePath: string): Record<string, unknown> {
  const url = new URL(relativePath, import.meta.url);
  return JSON.parse(readFileSync(url, "utf8")) as Record<string, unknown>;
}

test("product.conf.json initializes recordingSource to microphone", () => {
  const product = readJson("../../../product.conf.json") as {
    dictation: { initialSettings: { recordingSource: RecordingSource } };
  };
  assert.equal(product.dictation.initialSettings.recordingSource, "microphone");
});

test("recording settings UI omits recording source picker and preserves raw microphone names", () => {
  const settingsDir = new URL("../src/components/settings/", import.meta.url);
  const files = readdirSync(settingsDir).filter((name) => name.endsWith(".tsx"));
  for (const file of files) {
    const content = readFileSync(new URL(file, settingsDir), "utf8");
    assert.equal(
      content.includes("recordingSource"),
      false,
      `${file} must not reference recordingSource`,
    );
    assert.equal(
      content.includes("recording-source-notice"),
      false,
      `${file} must not render recording-source-notice`,
    );
    assert.equal(
      content.includes("describeSystemAudioUnavailable"),
      false,
      `${file} must not display system audio unavailable copy`,
    );
  }

  const recordingTsx = readFileSync(new URL("Recording.tsx", settingsDir), "utf8");
  assert.equal(recordingTsx.includes("label: microphone.name"), true);

  const appCss = readFileSync(new URL("../src/App.css", import.meta.url), "utf8");
  assert.equal(appCss.includes(".recording-source-notice"), false);

  const useDictation = readFileSync(
    new URL("../src/hooks/useDictation.ts", import.meta.url),
    "utf8",
  );
  assert.equal(useDictation.includes("getSystemAudioAvailability"), false);
});

test("locale dictionaries remove recordingSource copy and point audioDevice error to microphone", () => {
  const expectedAudioDevice: Record<string, string> = {
    en: "The microphone cannot be used. Check the microphone",
    "zh-CN": "麦克风用不了，请检查麦克风",
    "zh-TW": "麥克風用不了，請檢查麥克風",
  };

  for (const [code, expected] of Object.entries(expectedAudioDevice)) {
    const locale = readJson(`../src/i18n/locales/${code}.json`) as {
      settings: { dictation: Record<string, unknown> };
      errors: { audioDevice: string };
    };
    assert.equal(
      "recordingSource" in locale.settings.dictation,
      false,
      `${code} must not keep settings.dictation.recordingSource`,
    );
    assert.equal(locale.errors.audioDevice, expected, `${code} errors.audioDevice mismatch`);
  }
});
