export type DictionaryFileFormat = "txt" | "csv";

export type ImportFormatErrorReason =
  | "malformedCsv"
  | "tooManyColumns"
  | "emptyCanonical"
  | "invalidLanguage"
  | "invalidSource";

export type ImportFormatError = {
  line: number;
  reason: ImportFormatErrorReason;
};

export type ImportFileRejectReason = "invalidEncoding" | "fileTooLarge" | "unsupportedFormat";

export type ImportPreviewEntry = {
  line: number;
  canonical: string;
  aliases: string[];
  language: string | null;
};

export type DictionaryImportPreview = {
  token: string;
  fileName: string;
  format: DictionaryFileFormat;
  totalRows: number;
  newCount: number;
  duplicateCount: number;
  mergedCount: number;
  errorCount: number;
  firstEntry: ImportPreviewEntry | null;
  errors: ImportFormatError[];
};

export type DictionaryImportPickResult =
  | { kind: "cancelled" }
  | { kind: "rejected"; reason: ImportFileRejectReason }
  | { kind: "ready"; preview: DictionaryImportPreview };

export type DictionaryImportOutcome = {
  addedCount: number;
  mergedCount: number;
  duplicateCount: number;
};

export type ImportOutcomeSummary =
  | { key: "added"; count: number }
  | { key: "merged"; count: number }
  | { key: "addedAndMerged"; added: number; merged: number };

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function defaultDictionaryExportFilename(
  format: DictionaryFileFormat,
  nowMs = Date.now(),
): string {
  const date = new Date(nowMs);
  const stamp = `${date.getFullYear()}${pad2(date.getMonth() + 1)}${pad2(date.getDate())}-${pad2(date.getHours())}${pad2(date.getMinutes())}${pad2(date.getSeconds())}`;
  return `voicedeck-dictionary-${stamp}.${format}`;
}

export function canConfirmDictionaryImport(
  preview: Pick<DictionaryImportPreview, "newCount" | "mergedCount"> | null,
): boolean {
  return preview !== null && (preview.newCount > 0 || preview.mergedCount > 0);
}

export function remainingPreviewErrorCount(
  preview: Pick<DictionaryImportPreview, "errorCount" | "errors">,
): number {
  return Math.max(0, preview.errorCount - preview.errors.length);
}

export function summarizeImportOutcome(
  outcome: Pick<DictionaryImportOutcome, "addedCount" | "mergedCount">,
): ImportOutcomeSummary | null {
  if (outcome.addedCount > 0 && outcome.mergedCount > 0) {
    return {
      key: "addedAndMerged",
      added: outcome.addedCount,
      merged: outcome.mergedCount,
    };
  }
  if (outcome.addedCount > 0) {
    return { key: "added", count: outcome.addedCount };
  }
  if (outcome.mergedCount > 0) {
    return { key: "merged", count: outcome.mergedCount };
  }
  return null;
}
