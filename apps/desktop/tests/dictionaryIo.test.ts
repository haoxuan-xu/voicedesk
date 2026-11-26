import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  canConfirmDictionaryImport,
  defaultDictionaryExportFilename,
  remainingPreviewErrorCount,
  summarizeImportOutcome,
} from "../src/lib/dictionaryIo.ts";

test("defaultDictionaryExportFilename generates safe platform filenames for CSV and TXT", () => {
  const fixed = new Date(2026, 4, 9, 8, 5, 3).getTime();
  assert.equal(
    defaultDictionaryExportFilename("csv", fixed),
    "voicedeck-dictionary-20260509-080503.csv",
  );
  assert.equal(
    defaultDictionaryExportFilename("txt", fixed),
    "voicedeck-dictionary-20260509-080503.txt",
  );
});

test("import preview helpers govern confirm availability, error overflow, and result summaries", () => {
  assert.equal(canConfirmDictionaryImport(null), false);
  assert.equal(canConfirmDictionaryImport({ newCount: 0, mergedCount: 0 }), false);
  assert.equal(canConfirmDictionaryImport({ newCount: 2, mergedCount: 0 }), true);
  assert.equal(canConfirmDictionaryImport({ newCount: 0, mergedCount: 1 }), true);

  assert.equal(
    remainingPreviewErrorCount({
      errorCount: 65,
      errors: Array.from({ length: 50 }, (_, idx) => ({
        line: idx + 1,
        reason: "emptyCanonical" as const,
      })),
    }),
    15,
  );
  assert.equal(remainingPreviewErrorCount({ errorCount: 2, errors: [] }), 2);

  assert.deepEqual(summarizeImportOutcome({ addedCount: 3, mergedCount: 0 }), {
    key: "added",
    count: 3,
  });
  assert.deepEqual(summarizeImportOutcome({ addedCount: 0, mergedCount: 2 }), {
    key: "merged",
    count: 2,
  });
  assert.deepEqual(summarizeImportOutcome({ addedCount: 4, mergedCount: 2 }), {
    key: "addedAndMerged",
    added: 4,
    merged: 2,
  });
  assert.equal(summarizeImportOutcome({ addedCount: 0, mergedCount: 0 }), null);
});

test("product.conf.json defines valid dictionary import limits", () => {
  const product = JSON.parse(
    readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
  ) as {
    app: { dictionary: { maxImportBytes: number; maxPreviewErrors: number } };
  };
  assert.ok(product.app.dictionary.maxImportBytes > 0);
  assert.ok(product.app.dictionary.maxPreviewErrors > 0);
});
