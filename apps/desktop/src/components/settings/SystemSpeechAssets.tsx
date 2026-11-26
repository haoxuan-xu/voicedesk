import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useSystemSpeechAssets } from "@/hooks/useSystemSpeechAssets";
import { languageName } from "@/lib/languageName";
import { describeProblem } from "@/lib/problem";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "@/lib/systemHelpers";
import {
  canStartDownloadAfterRelease,
  determinateProgressPercent,
  effectiveAssetState,
  localeDisplayTag,
} from "@/lib/systemSpeechAssets";
import { cn } from "@/lib/utils";
import type { Model, PlatformCapabilities, SystemSpeechAssetItem } from "@/services/dictation";

type PendingDownload = {
  language: string;
  locale: string;
};

type SlotsDialogState = { kind: "manage" } | { kind: "quotaFull"; pending: PendingDownload } | null;

export function SystemSpeechAssets({
  model,
  languages,
  capabilities,
}: {
  model: Model;
  languages: readonly string[];
  capabilities: PlatformCapabilities;
}) {
  const { t, i18n } = useTranslation();
  const [slotsDialog, setSlotsDialog] = useState<SlotsDialogState>(null);
  const {
    enabled,
    assets,
    loading,
    activeDownloads,
    cancellingLocales,
    releasingLocale,
    download,
    cancel,
    release,
  } = useSystemSpeechAssets(model.id, languages, capabilities, (error) => {
    toast.error(describeProblem(error));
  });

  if (!enabled) return null;

  const formatLanguage = (tag: string) => languageName(tag, i18n.language);
  const formatLocale = (locale: string) => languageName(localeDisplayTag(locale), i18n.language);

  const startDownload = async (language: string, locale: string) => {
    const result = await download(locale);
    if (!result) return;
    if (result.kind === "quotaFull") {
      setSlotsDialog({ kind: "quotaFull", pending: { language, locale } });
      return;
    }
    if (result.outcome.status === "installed") {
      toast.success(
        t("settings.models.systemAssets.installed", {
          language: formatLanguage(language),
        }),
      );
    }
  };

  const releaseSlot = async (locale: string) => {
    const result = await release(locale);
    if (result?.released) {
      toast.success(
        t("settings.models.systemAssets.slots.released", {
          language: formatLocale(locale),
        }),
      );
    }
  };

  const renderBadge = (state: SystemSpeechAssetItem["state"]) => {
    const toneClass =
      state === "installed"
        ? "model-state-available"
        : state === "downloadable"
          ? "model-state-needs-secret"
          : state === "downloading"
            ? "model-state-downloading"
            : "";
    return (
      <Badge
        variant="secondary"
        className={cn("model-state-badge h-5 px-2 text-[11px]", toneClass)}
      >
        {t(`settings.models.systemAssets.status.${state}`)}
      </Badge>
    );
  };

  const reservedCount = assets?.reservedLocales.length ?? 0;
  const maxReserved = assets?.maxReservedLocales ?? 0;
  const slotsAvailableForPending =
    slotsDialog?.kind === "quotaFull"
      ? canStartDownloadAfterRelease(assets, slotsDialog.pending.locale)
      : false;

  return (
    <div className="system-assets-panel flex flex-col gap-2 rounded-xl px-3 py-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-[12px] font-medium text-muted-foreground">
          {t("settings.models.systemAssets.title")}
        </span>
        {assets?.available && maxReserved > 0 && (
          <div className="flex items-center gap-2">
            <span className="text-[12px] text-muted-foreground tabular-nums">
              {t("settings.models.systemAssets.slots.summary", {
                used: reservedCount,
                max: maxReserved,
              })}
            </span>
            {reservedCount > 0 && (
              <Button
                variant="ghost"
                size="sm"
                className="h-6 px-2 text-[12px]"
                onClick={() => setSlotsDialog({ kind: "manage" })}
              >
                {t("settings.models.systemAssets.slots.manage")}
              </Button>
            )}
          </div>
        )}
      </div>

      {loading && !assets ? (
        <p className="text-[12px] text-muted-foreground">
          {t("settings.models.systemAssets.checking")}
        </p>
      ) : assets && !assets.available ? (
        <p className="text-[12px] text-muted-foreground">
          {t("settings.models.systemAssets.unavailable", {
            version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
          })}
        </p>
      ) : languages.length === 0 ? (
        <p className="text-[12px] text-muted-foreground">
          {t("settings.models.systemAssets.noLanguages")}
        </p>
      ) : (
        <ul className="flex flex-col gap-1.5">
          {(assets?.items ?? []).map((item) => {
            const state = effectiveAssetState(item, activeDownloads);
            const progress = item.locale ? activeDownloads[item.locale] : undefined;
            const percent = determinateProgressPercent(progress);
            const cancelling = item.locale ? Boolean(cancellingLocales[item.locale]) : false;

            return (
              <li
                key={item.language}
                className="flex min-h-7 flex-wrap items-center justify-between gap-2 text-[13px]"
              >
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate">{formatLanguage(item.language)}</span>
                  {renderBadge(state)}
                </div>
                {state === "downloading" && item.locale && (
                  <div className="flex items-center gap-2">
                    {percent !== null ? (
                      <span className="w-10 text-right text-[12px] text-muted-foreground tabular-nums">
                        {percent}%
                      </span>
                    ) : (
                      <div className="flex items-center gap-1.5">
                        <span
                          aria-hidden="true"
                          className="system-asset-progress-bar h-1.5 w-12 overflow-hidden rounded-full"
                        />
                        <span className="text-[12px] text-muted-foreground">
                          {t("settings.models.systemAssets.downloadingLabel")}
                        </span>
                      </div>
                    )}
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={cancelling}
                      onClick={() => void cancel(item.locale!)}
                    >
                      {t("settings.models.cancel")}
                    </Button>
                  </div>
                )}
                {state === "downloadable" && item.locale && (
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => void startDownload(item.language, item.locale!)}
                  >
                    {t("settings.models.download")}
                  </Button>
                )}
              </li>
            );
          })}
        </ul>
      )}

      <MessageDialog
        open={slotsDialog !== null}
        onDismiss={releasingLocale ? undefined : () => setSlotsDialog(null)}
        title={
          slotsDialog?.kind === "quotaFull"
            ? t("settings.models.systemAssets.slots.fullTitle")
            : t("settings.models.systemAssets.slots.manageTitle")
        }
        description={
          slotsDialog?.kind === "quotaFull"
            ? slotsAvailableForPending
              ? t("settings.models.systemAssets.slots.readyToDownload", {
                  language: formatLanguage(slotsDialog.pending.language),
                  used: reservedCount,
                  max: maxReserved,
                })
              : t("settings.models.systemAssets.slots.fullDescription", {
                  language: formatLanguage(slotsDialog.pending.language),
                  used: reservedCount,
                  max: maxReserved,
                })
            : t("settings.models.systemAssets.slots.manageDescription", {
                used: reservedCount,
                max: maxReserved,
              })
        }
        actions={
          <>
            <Button
              variant="outline"
              disabled={releasingLocale !== null}
              onClick={() => setSlotsDialog(null)}
            >
              {t("settings.models.systemAssets.slots.close")}
            </Button>
            {slotsDialog?.kind === "quotaFull" && slotsAvailableForPending && (
              <Button
                disabled={releasingLocale !== null}
                onClick={() => {
                  const target = slotsDialog.pending;
                  setSlotsDialog(null);
                  void startDownload(target.language, target.locale);
                }}
              >
                {t("settings.models.systemAssets.slots.continueDownload", {
                  language: formatLanguage(slotsDialog.pending.language),
                })}
              </Button>
            )}
          </>
        }
      >
        {(assets?.reservedLocales.length ?? 0) === 0 ? (
          <p className="text-[13px] text-muted-foreground">
            {t("settings.models.systemAssets.slots.empty")}
          </p>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {(assets?.reservedLocales ?? []).map((locale) => (
              <li
                key={locale}
                className="flex items-center justify-between gap-3 rounded-lg bg-foreground/[0.03] px-3 py-2 text-[13px]"
              >
                <span className="truncate">{formatLocale(locale)}</span>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={releasingLocale !== null}
                  onClick={() => void releaseSlot(locale)}
                >
                  {t("settings.models.systemAssets.slots.release")}
                </Button>
              </li>
            ))}
          </ul>
        )}
      </MessageDialog>
    </div>
  );
}
