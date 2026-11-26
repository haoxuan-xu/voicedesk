export type ExportableHistoryEntry = {
  id: string;
  kind?: "dictation" | "translate" | "ask";
  text: string;
  originalText?: string | null;
  answer?: string;
  createdAt: number;
};

export type FormatExportedTextOptions = {
  formatOriginal?: (originalText: string) => string;
};

export type HistoryArchiveExportItem = {
  id: string;
  timestamp: string;
};

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function formatLocalTimestamp(ms: number): string {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function formatFilenameTimestamp(ms: number): string {
  const date = new Date(ms);
  return `${date.getFullYear()}${pad2(date.getMonth() + 1)}${pad2(date.getDate())}-${pad2(date.getHours())}${pad2(date.getMinutes())}${pad2(date.getSeconds())}`;
}

function entryBody(entry: ExportableHistoryEntry, options?: FormatExportedTextOptions): string {
  const original = entry.originalText?.trim();
  const includeOriginal =
    Boolean(original) &&
    (entry.kind === undefined || entry.kind === "translate") &&
    original !== entry.text.trim();
  const base = includeOriginal
    ? `${entry.text}\n${options?.formatOriginal ? options.formatOriginal(original!) : original!}`
    : entry.text;
  return entry.answer ? `${base}\n\n${entry.answer}` : base;
}

export function formatExportedText(
  entries: readonly ExportableHistoryEntry[],
  options?: FormatExportedTextOptions,
): string {
  if (entries.length === 0) return "";
  if (entries.length === 1) return `${entryBody(entries[0], options)}\n`;

  const ordered = [...entries].sort(
    (left, right) => left.createdAt - right.createdAt || left.id.localeCompare(right.id),
  );
  return `${ordered
    .map((entry) => `[${formatLocalTimestamp(entry.createdAt)}]\n${entryBody(entry, options)}`)
    .join("\n\n")}\n`;
}

export function defaultAudioExportFilename(createdAt: number): string {
  return `voicedeck-${formatFilenameTimestamp(createdAt)}`;
}

export type RecordingFilterKey = "recordingFilter" | "recordingFilterWav" | "recordingFilterMp3";

export function recordingFilterKeyForExtension(extension?: string | null): RecordingFilterKey {
  const normalized = extension?.trim().toLowerCase();
  if (normalized === "mp3") return "recordingFilterMp3";
  if (normalized === "wav") return "recordingFilterWav";
  return "recordingFilter";
}

export function defaultTextExportFilename(
  entries: readonly ExportableHistoryEntry[],
  nowMs = Date.now(),
): string {
  if (entries.length === 1) {
    return `voicedeck-${formatFilenameTimestamp(entries[0].createdAt)}.txt`;
  }
  return `voicedeck-history-${formatFilenameTimestamp(nowMs)}.txt`;
}

export function defaultArchiveExportFilename(nowMs = Date.now()): string {
  return `voicedeck-history-${formatFilenameTimestamp(nowMs)}.zip`;
}

export function buildArchiveExportItems(
  entries: readonly ExportableHistoryEntry[],
): HistoryArchiveExportItem[] {
  return [...entries]
    .sort((left, right) => left.createdAt - right.createdAt || left.id.localeCompare(right.id))
    .map((entry) => ({
      id: entry.id,
      timestamp: formatFilenameTimestamp(entry.createdAt),
    }));
}
