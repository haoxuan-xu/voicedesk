import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  buildArchiveExportItems,
  defaultArchiveExportFilename,
  defaultAudioExportFilename,
  defaultTextExportFilename,
  formatExportedText,
  formatLocalTimestamp,
  recordingFilterKeyForExtension,
} from "../src/lib/historyExport.ts";

function readJson(relativePath: string): Record<string, unknown> {
  const url = new URL(relativePath, import.meta.url);
  return JSON.parse(readFileSync(url, "utf8")) as Record<string, unknown>;
}

test("formatExportedText writes clean text for one entry and chronological blocks for many", () => {
  assert.equal(formatExportedText([]), "");

  const single = {
    id: "h-1",
    text: "Ship the release notes before noon.",
    createdAt: new Date(2026, 4, 1, 9, 15, 30).getTime(),
  };
  assert.equal(formatExportedText([single]), "Ship the release notes before noon.\n");

  const singleWithAnswer = {
    id: "h-2",
    text: "Summarize the outline.",
    answer: "Three milestones remain.",
    createdAt: new Date(2026, 4, 1, 10, 0, 0).getTime(),
  };
  assert.equal(
    formatExportedText([singleWithAnswer]),
    "Summarize the outline.\n\nThree milestones remain.\n",
  );

  const newer = {
    id: "h-b",
    text: "Second remark",
    createdAt: new Date(2026, 4, 1, 14, 30, 0).getTime(),
  };
  const older = {
    id: "h-a",
    text: "First remark",
    createdAt: new Date(2026, 4, 1, 14, 5, 0).getTime(),
  };
  assert.equal(
    formatExportedText([newer, older]),
    `[${formatLocalTimestamp(older.createdAt)}]\nFirst remark\n\n[${formatLocalTimestamp(newer.createdAt)}]\nSecond remark\n`,
  );
});

test("formatExportedText preserves original text for translated entries in single and batch exports", () => {
  const translated = {
    id: "h-tr-1",
    kind: "translate" as const,
    text: "Meet at noon.",
    originalText: "Noon ni aimashou.",
    createdAt: new Date(2026, 4, 1, 11, 0, 0).getTime(),
  };
  const plain = {
    id: "h-plain-2",
    kind: "dictation" as const,
    text: "Plain dictation.",
    originalText: null,
    createdAt: new Date(2026, 4, 1, 11, 5, 0).getTime(),
  };
  const withLabel = (original: string) => `Original: ${original}`;

  assert.equal(
    formatExportedText([translated], { formatOriginal: withLabel }),
    "Meet at noon.\nOriginal: Noon ni aimashou.\n",
  );
  assert.equal(
    formatExportedText([plain, translated], { formatOriginal: withLabel }),
    `[${formatLocalTimestamp(translated.createdAt)}]\nMeet at noon.\nOriginal: Noon ni aimashou.\n\n[${formatLocalTimestamp(plain.createdAt)}]\nPlain dictation.\n`,
  );
  assert.equal(formatExportedText([translated]), "Meet at noon.\nNoon ni aimashou.\n");
});

test("default export filenames are safe across platforms and omit hardcoded audio extensions", () => {
  const ts = new Date(2026, 4, 1, 14, 5, 9).getTime();
  const audioName = defaultAudioExportFilename(ts);
  assert.equal(audioName, "voicedeck-20260501-140509");
  assert.equal(audioName.includes(":"), false);
  assert.equal(audioName.includes("."), false);

  const singleText = defaultTextExportFilename([{ id: "1", text: "Hi", createdAt: ts }], ts);
  assert.equal(singleText, "voicedeck-20260501-140509.txt");

  const batchTs = new Date(2026, 4, 2, 8, 0, 0).getTime();
  const multiText = defaultTextExportFilename(
    [
      { id: "1", text: "One", createdAt: ts },
      { id: "2", text: "Two", createdAt: ts + 1000 },
    ],
    batchTs,
  );
  assert.equal(multiText, "voicedeck-history-20260502-080000.txt");

  const archiveName = defaultArchiveExportFilename(batchTs);
  assert.equal(archiveName, "voicedeck-history-20260502-080000.zip");
  assert.equal(archiveName.includes(":"), false);
});

test("buildArchiveExportItems orders entries chronologically with local filename timestamps", () => {
  const earlier = new Date(2026, 4, 1, 14, 5, 9, 100).getTime();
  const sameSecond = new Date(2026, 4, 1, 14, 5, 9, 900).getTime();
  const later = new Date(2026, 4, 1, 14, 5, 10, 0).getTime();

  const items = buildArchiveExportItems([
    { id: "h-3", text: "Later", createdAt: later },
    { id: "h-2", text: "Second in same second", createdAt: sameSecond },
    { id: "h-1", text: "First in same second", createdAt: earlier },
  ]);

  assert.deepEqual(items, [
    { id: "h-1", timestamp: "20260501-140509" },
    { id: "h-2", timestamp: "20260501-140509" },
    { id: "h-3", timestamp: "20260501-140510" },
  ]);
});

test("recordingFilterKeyForExtension picks matching WAV, MP3, or generic filter key", () => {
  assert.equal(recordingFilterKeyForExtension("wav"), "recordingFilterWav");
  assert.equal(recordingFilterKeyForExtension("WAV"), "recordingFilterWav");
  assert.equal(recordingFilterKeyForExtension("mp3"), "recordingFilterMp3");
  assert.equal(recordingFilterKeyForExtension(" MP3 "), "recordingFilterMp3");
  assert.equal(recordingFilterKeyForExtension(undefined), "recordingFilter");
  assert.equal(recordingFilterKeyForExtension(null), "recordingFilter");
  assert.equal(recordingFilterKeyForExtension("ogg"), "recordingFilter");
});

test("single-entry export text button is removed while batch export stays intact", () => {
  const entryRow = readFileSync(
    new URL("../src/components/history/EntryRow.tsx", import.meta.url),
    "utf8",
  );
  const historyPage = readFileSync(new URL("../src/pages/History.tsx", import.meta.url), "utf8");
  assert.equal(entryRow.includes("onExportText"), false);
  assert.equal(entryRow.includes("exportText"), false);
  assert.equal(entryRow.includes("exportRecording"), true);
  assert.equal(historyPage.includes("onExportText"), false);
  assert.equal(historyPage.includes("history.exportText"), false);
  assert.equal(historyPage.includes("actions.exportSelected"), true);
});

test("every locale names WAV, MP3, and ZIP formats in history export dialog filters and omits single-entry text export keys", () => {
  const languages = readJson("../src/i18n/languages.json");
  for (const code of Object.keys(languages)) {
    const locale = readJson(`../src/i18n/locales/${code}.json`) as {
      history: Record<string, unknown> & {
        export: string;
        exportRecording: string;
        exportedArchive: string;
        exportDialog: Record<string, unknown> & {
          recordingFilter: string;
          recordingFilterWav: string;
          recordingFilterMp3: string;
          archiveTitle: string;
          archiveFilter: string;
        };
      };
    };
    assert.ok(locale.history.export.trim().length > 0, `${code}: missing history.export`);
    assert.ok(
      locale.history.exportRecording.trim().length > 0,
      `${code}: missing history.exportRecording`,
    );
    assert.equal(
      "exportText" in locale.history,
      false,
      `${code}: history.exportText must be removed`,
    );
    assert.equal(
      "exportedText" in locale.history,
      false,
      `${code}: history.exportedText must be removed`,
    );
    assert.equal(
      "textTitle" in locale.history.exportDialog,
      false,
      `${code}: exportDialog.textTitle must be removed`,
    );
    assert.equal(
      "textFilter" in locale.history.exportDialog,
      false,
      `${code}: exportDialog.textFilter must be removed`,
    );
    assert.ok(
      locale.history.exportedArchive.trim().length > 0,
      `${code}: missing history.exportedArchive`,
    );
    assert.ok(
      locale.history.exportDialog.recordingFilter.trim().length > 0,
      `${code}: missing recordingFilter`,
    );
    assert.ok(
      locale.history.exportDialog.recordingFilterWav.includes("WAV"),
      `${code}: recordingFilterWav must name WAV format`,
    );
    assert.ok(
      locale.history.exportDialog.recordingFilterMp3.includes("MP3"),
      `${code}: recordingFilterMp3 must name MP3 format`,
    );
    assert.ok(
      locale.history.exportDialog.archiveFilter.includes("ZIP"),
      `${code}: archiveFilter must name ZIP format`,
    );
    assert.ok(
      locale.history.exportDialog.archiveTitle.trim().length > 0,
      `${code}: missing archiveTitle`,
    );
  }
});

test("product.conf.json defines valid history player configuration and audio format", () => {
  const product = readJson("../../../product.conf.json") as {
    app: {
      history: {
        waveformBars: number;
        waveformMinHeight: number;
        waveformPreloadMarginPx: number;
        highlightDurationMs: number;
        seekStepMs: number;
        seekLargeStepMs: number;
        audioCacheEntries: number;
      };
    };
    dictation: {
      initialSettings: {
        audioFormat: string;
      };
    };
  };
  assert.ok(product.app.history.waveformBars > 0);
  assert.ok(product.app.history.waveformMinHeight > 0 && product.app.history.waveformMinHeight < 1);
  assert.ok(product.app.history.waveformPreloadMarginPx > 0);
  assert.ok(product.app.history.highlightDurationMs > 0);
  assert.ok(product.app.history.seekStepMs > 0);
  assert.ok(product.app.history.seekLargeStepMs >= product.app.history.seekStepMs);
  assert.ok(product.app.history.audioCacheEntries > 0);
  assert.equal(product.dictation.initialSettings.audioFormat, "wav-pcm16");
});
