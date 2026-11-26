import type {
  SystemSpeechAssetItem,
  SystemSpeechAssetProgress,
  SystemSpeechAssets,
  SystemSpeechAssetState,
} from "../services/dictation.ts";

export function isQuotaFullProblem(error: unknown): boolean {
  return (
    typeof error === "object" &&
    error !== null &&
    "reason" in error &&
    (error as { reason: unknown }).reason === "systemSpeechQuotaFull"
  );
}

export function isQuotaFullForLocale(
  assets: Pick<SystemSpeechAssets, "maxReservedLocales" | "reservedLocales"> | null | undefined,
  locale: string,
): boolean {
  if (!assets || assets.maxReservedLocales <= 0) return false;
  if (assets.reservedLocales.includes(locale)) return false;
  return assets.reservedLocales.length >= assets.maxReservedLocales;
}

export function canStartDownloadAfterRelease(
  assets: Pick<SystemSpeechAssets, "maxReservedLocales" | "reservedLocales"> | null | undefined,
  pendingLocale: string | null,
): boolean {
  if (!assets || !pendingLocale) return false;
  return !isQuotaFullForLocale(assets, pendingLocale);
}

export function effectiveAssetState(
  item: Pick<SystemSpeechAssetItem, "locale" | "state">,
  activeDownloads: Readonly<Record<string, SystemSpeechAssetProgress | null>>,
): SystemSpeechAssetState {
  if (item.locale && Object.prototype.hasOwnProperty.call(activeDownloads, item.locale)) {
    return "downloading";
  }
  return item.state;
}

export function localeDisplayTag(locale: string): string {
  return locale.trim().replace(/_/g, "-");
}

export function determinateProgressPercent(
  progress: Pick<SystemSpeechAssetProgress, "percent" | "indeterminate"> | null | undefined,
): number | null {
  if (!progress || progress.indeterminate || progress.percent === null) return null;
  return Math.max(0, Math.min(100, Math.round(progress.percent)));
}
