import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  AUDIO_RETENTION_FOREVER,
  AUDIO_RETENTION_OFF,
  HISTORY_RETENTION_FOREVER,
  audioRetentionChoices,
  audioRetentionToChoice,
  choiceToAudioRetention,
  choiceToHistoryRetention,
  historyRetentionChoices,
  historyRetentionToChoice,
  needsDisableRetentionConfirmation,
  resolveAudioFormat,
  resolveAudioRetentionDays,
  resolveHistoryEnabled,
  resolveHistoryRetentionDays,
} from "../src/lib/audioRetention.ts";

function readJson(relativePath: string): Record<string, unknown> {
  const url = new URL(relativePath, import.meta.url);
  return JSON.parse(readFileSync(url, "utf8")) as Record<string, unknown>;
}

test("resolves saved audio retention values while preserving explicit off and forever", () => {
  assert.equal(resolveAudioRetentionDays(undefined, 30), 30);
  assert.equal(resolveAudioRetentionDays(undefined, null), null);
  assert.equal(resolveAudioRetentionDays(null, 30), null);
  assert.equal(resolveAudioRetentionDays(0, 30), 0);
  assert.equal(resolveAudioRetentionDays(7, 30), 7);
  assert.equal(resolveAudioRetentionDays(-1, 30), 30);
  assert.equal(resolveAudioRetentionDays(1.5, 30), 30);
});

test("encodes and decodes choice values and orders options with custom day counts", () => {
  assert.equal(audioRetentionToChoice(0), AUDIO_RETENTION_OFF);
  assert.equal(audioRetentionToChoice(null), AUDIO_RETENTION_FOREVER);
  assert.equal(audioRetentionToChoice(30), "30");

  assert.equal(choiceToAudioRetention(AUDIO_RETENTION_OFF), 0);
  assert.equal(choiceToAudioRetention(AUDIO_RETENTION_FOREVER), null);
  assert.equal(choiceToAudioRetention("7"), 7);
  assert.equal(choiceToAudioRetention("90"), 90);
  assert.equal(choiceToAudioRetention("invalid"), 0);

  assert.deepEqual(audioRetentionChoices([30, 7, 90], 30), [
    AUDIO_RETENTION_OFF,
    "7",
    "30",
    "90",
    AUDIO_RETENTION_FOREVER,
  ]);
  assert.deepEqual(audioRetentionChoices([7, 30, 90], 14), [
    AUDIO_RETENTION_OFF,
    "7",
    "14",
    "30",
    "90",
    AUDIO_RETENTION_FOREVER,
  ]);
  assert.deepEqual(audioRetentionChoices([7, 30, 90], 0), [
    AUDIO_RETENTION_OFF,
    "7",
    "30",
    "90",
    AUDIO_RETENTION_FOREVER,
  ]);
  assert.deepEqual(audioRetentionChoices([7, 30, 90], null), [
    AUDIO_RETENTION_OFF,
    "7",
    "30",
    "90",
    AUDIO_RETENTION_FOREVER,
  ]);
});

test("requires confirmation only when switching from saving recordings to off", () => {
  assert.equal(needsDisableRetentionConfirmation(30, 0), true);
  assert.equal(needsDisableRetentionConfirmation(null, 0), true);
  assert.equal(needsDisableRetentionConfirmation(0, 0), false);
  assert.equal(needsDisableRetentionConfirmation(30, 7), false);
  assert.equal(needsDisableRetentionConfirmation(30, null), false);
  assert.equal(needsDisableRetentionConfirmation(0, 30), false);
});

test("resolves history toggle, text retention, choices, and recording audio format", () => {
  assert.equal(resolveHistoryEnabled(undefined, true), true);
  assert.equal(resolveHistoryEnabled(null, true), true);
  assert.equal(resolveHistoryEnabled(false, true), false);
  assert.equal(resolveHistoryEnabled(true, false), true);

  assert.equal(resolveHistoryRetentionDays(undefined, 90), 90);
  assert.equal(resolveHistoryRetentionDays(null, 90), null);
  assert.equal(resolveHistoryRetentionDays(30, 90), 30);
  assert.equal(resolveHistoryRetentionDays(0, 90), 90);
  assert.equal(resolveHistoryRetentionDays(-7, 90), 90);

  assert.equal(historyRetentionToChoice(null), HISTORY_RETENTION_FOREVER);
  assert.equal(historyRetentionToChoice(90), "90");

  assert.equal(choiceToHistoryRetention(HISTORY_RETENTION_FOREVER, 90), null);
  assert.equal(choiceToHistoryRetention("365", 90), 365);
  assert.equal(choiceToHistoryRetention("0", 90), 90);
  assert.equal(choiceToHistoryRetention("invalid", 90), 90);

  assert.deepEqual(historyRetentionChoices([90, 7, 365, 30], 90), [
    "7",
    "30",
    "90",
    "365",
    HISTORY_RETENTION_FOREVER,
  ]);
  assert.deepEqual(historyRetentionChoices([7, 30, 90, 365], 14), [
    "7",
    "14",
    "30",
    "90",
    "365",
    HISTORY_RETENTION_FOREVER,
  ]);

  assert.equal(resolveAudioFormat("mp3", "wav-pcm16"), "mp3");
  assert.equal(resolveAudioFormat("wav-pcm16", "mp3"), "wav-pcm16");
  assert.equal(resolveAudioFormat(null, "wav-pcm16"), "wav-pcm16");
  assert.equal(resolveAudioFormat("ogg", "wav-pcm16"), "wav-pcm16");
});

test("HistorySettings wires real backend commands and contains no preview placeholders", () => {
  const source = readFileSync(
    new URL("../src/components/settings/HistorySettings.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(source.includes("previewPending"), false);
  assert.equal(source.includes("openRecordingsFolder"), true);
  assert.equal(source.includes("clearHistory"), true);
  assert.equal(source.includes("historyEnabled"), true);
  assert.equal(source.includes("historyRetentionDays"), true);
  assert.equal(source.includes("audioFormat"), true);
});

test("product.conf.json lists positive retention day choices covering the initial setting", () => {
  const product = readJson("../../../product.conf.json") as {
    app: {
      audioRetentionChoicesDays: number[];
      historyRetentionChoicesDays: number[];
    };
    dictation: {
      initialSettings: {
        historyEnabled: boolean;
        historyRetentionDays: number | null;
        audioRetentionDays: number | null;
      };
    };
  };
  const choices = product.app.audioRetentionChoicesDays;
  assert.ok(Array.isArray(choices) && choices.length > 0);
  for (const days of choices) {
    assert.ok(Number.isInteger(days) && days > 0, `invalid retention choice: ${days}`);
  }
  const initial = product.dictation.initialSettings.audioRetentionDays;
  if (initial !== null) {
    assert.ok(choices.includes(initial), `initial retention ${initial} missing from choices`);
  }

  assert.equal(typeof product.dictation.initialSettings.historyEnabled, "boolean");
  const historyChoices = product.app.historyRetentionChoicesDays;
  assert.ok(Array.isArray(historyChoices) && historyChoices.length > 0);
  for (const days of historyChoices) {
    assert.ok(Number.isInteger(days) && days > 0, `invalid history retention choice: ${days}`);
  }
  const initialHistory = product.dictation.initialSettings.historyRetentionDays;
  if (initialHistory !== null) {
    assert.ok(
      historyChoices.includes(initialHistory),
      `initial history retention ${initialHistory} missing from choices`,
    );
  }
});
