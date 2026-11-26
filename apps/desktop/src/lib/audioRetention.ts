export const AUDIO_RETENTION_OFF = "off" as const;
export const AUDIO_RETENTION_FOREVER = "forever" as const;
export const HISTORY_RETENTION_FOREVER = "forever" as const;

export type AudioRetentionOptionValue =
  | typeof AUDIO_RETENTION_OFF
  | typeof AUDIO_RETENTION_FOREVER
  | `${number}`;

export type HistoryRetentionOptionValue = typeof HISTORY_RETENTION_FOREVER | `${number}`;

export type RecordingAudioFormat = "wav-pcm16" | "mp3";

export function resolveHistoryEnabled(
  saved: boolean | null | undefined,
  initial: boolean,
): boolean {
  return typeof saved === "boolean" ? saved : initial;
}

export function resolveHistoryRetentionDays(
  saved: number | null | undefined,
  initial: number | null,
): number | null {
  if (saved === undefined) return initial;
  if (saved === null) return null;
  if (Number.isInteger(saved) && saved > 0) return saved;
  return initial;
}

export function historyRetentionToChoice(days: number | null): HistoryRetentionOptionValue {
  if (days === null) return HISTORY_RETENTION_FOREVER;
  return `${days}`;
}

export function choiceToHistoryRetention(value: string, fallback: number | null): number | null {
  if (value === HISTORY_RETENTION_FOREVER) return null;
  const parsed = Number(value);
  if (Number.isInteger(parsed) && parsed > 0) return parsed;
  return fallback;
}

export function historyRetentionChoices(
  configuredDays: readonly number[],
  currentDays: number | null,
): HistoryRetentionOptionValue[] {
  const days = new Set<number>();
  for (const value of configuredDays) {
    if (Number.isInteger(value) && value > 0) days.add(value);
  }
  if (currentDays !== null && Number.isInteger(currentDays) && currentDays > 0) {
    days.add(currentDays);
  }
  const sorted = [...days].sort((a, b) => a - b).map((day) => `${day}` as `${number}`);
  return [...sorted, HISTORY_RETENTION_FOREVER];
}

export function resolveAudioFormat(
  saved: string | null | undefined,
  initial: RecordingAudioFormat,
): RecordingAudioFormat {
  if (saved === "wav-pcm16" || saved === "mp3") return saved;
  return initial;
}

export function resolveAudioRetentionDays(
  saved: number | null | undefined,
  initial: number | null,
): number | null {
  if (saved === undefined) return initial;
  if (saved === null) return null;
  if (Number.isInteger(saved) && saved >= 0) return saved;
  return initial;
}

export function audioRetentionToChoice(days: number | null): AudioRetentionOptionValue {
  if (days === null) return AUDIO_RETENTION_FOREVER;
  if (days === 0) return AUDIO_RETENTION_OFF;
  return `${days}`;
}

export function choiceToAudioRetention(value: string): number | null {
  if (value === AUDIO_RETENTION_FOREVER) return null;
  if (value === AUDIO_RETENTION_OFF) return 0;
  const parsed = Number(value);
  if (Number.isInteger(parsed) && parsed > 0) return parsed;
  return 0;
}

export function audioRetentionChoices(
  configuredDays: readonly number[],
  currentDays: number | null,
): AudioRetentionOptionValue[] {
  const days = new Set<number>();
  for (const value of configuredDays) {
    if (Number.isInteger(value) && value > 0) days.add(value);
  }
  if (currentDays !== null && Number.isInteger(currentDays) && currentDays > 0) {
    days.add(currentDays);
  }
  const sorted = [...days].sort((a, b) => a - b).map((day) => `${day}` as `${number}`);
  return [AUDIO_RETENTION_OFF, ...sorted, AUDIO_RETENTION_FOREVER];
}

export function needsDisableRetentionConfirmation(
  currentDays: number | null,
  nextDays: number | null,
): boolean {
  return currentDays !== 0 && nextDays === 0;
}

export function recordingsDirectoryFromModelsLocation(modelsLocation: string): string | null {
  const trimmed = modelsLocation.trim();
  if (!trimmed) return null;
  const separator = trimmed.includes("\\") ? "\\" : "/";
  const normalized = trimmed.replace(/[\\/]+$/, "");
  for (const suffix of [`${separator}models${separator}installed`, `${separator}models`]) {
    if (normalized.endsWith(suffix)) {
      return `${normalized.slice(0, -suffix.length)}${separator}recordings`;
    }
  }
  return null;
}

export function revealFolderActionKey(platform: string): "macos" | "windows" | "other" {
  if (platform === "macos") return "macos";
  if (platform === "windows") return "windows";
  return "other";
}
