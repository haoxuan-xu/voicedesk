import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  Cancel01Icon,
  Delete02Icon,
  Download04Icon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import type { useSystemSpeechAssets } from "@/hooks/useSystemSpeechAssets";
import { languageName, secondaryLanguageName } from "@/lib/languageName";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "@/lib/systemHelpers";
import {
  canStartDownloadAfterRelease,
  determinateProgressPercent,
  effectiveAssetState,
  localeDisplayTag,
} from "@/lib/systemSpeechAssets";
import { cn } from "@/lib/utils";

export type SystemSpeechAssetsController = ReturnType<typeof useSystemSpeechAssets>;

type PendingDownload = {
  language: string;
  locale: string;
};

const ASSET_STATUS_TOAST_ID = "system-speech-asset-status";

export function SystemSpeechAssetsPanel({
  controller,
  languages,
  embedded = false,
}: {
  controller: SystemSpeechAssetsController;
  languages: readonly string[];
  embedded?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const [query, setQuery] = useState("");
  const [hoveredLanguage, setHoveredLanguage] = useState<string | null>(null);
  const [quotaPending, setQuotaPending] = useState<PendingDownload | null>(null);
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
  } = controller;

  const formatLanguage = (tag: string) => languageName(tag, i18n.language);
  const formatLocale = (locale: string) => languageName(localeDisplayTag(locale), i18n.language);

  const startDownload = async (language: string, locale: string) => {
    const result = await download(locale);
    if (!result) return;
    if (result.kind === "quotaFull") {
      setQuotaPending({ language, locale });
      return;
    }
    if (result.outcome.status === "installed") {
      toast.success(
        t("settings.models.systemAssets.installed", {
          language: formatLanguage(language),
        }),
        { id: ASSET_STATUS_TOAST_ID },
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
        { id: ASSET_STATUS_TOAST_ID },
      );
    }
  };

  const reservedCount = assets?.reservedLocales.length ?? 0;
  const maxReserved = assets?.maxReservedLocales ?? 0;
  const slotsAvailableForPending = quotaPending
    ? canStartDownloadAfterRelease(assets, quotaPending.locale)
    : false;

  const emptyMessage = !enabled
    ? t("settings.models.engine.unavailable.unsupportedPlatform")
    : loading && !assets
      ? t("settings.models.systemAssets.checking")
      : assets && !assets.available
        ? t("settings.models.systemAssets.unavailable", {
            version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
          })
        : languages.length === 0
          ? t("settings.models.systemAssets.noLanguages")
          : null;

  const wanted = query.trim().toLowerCase();
  const preparedItems = (assets?.items ?? [])
    .map((item) => {
      const state = effectiveAssetState(item, activeDownloads);
      const label = formatLanguage(item.language);
      const nativeLabel = languageName(item.language, item.language);
      const englishLabel = languageName(item.language, "en");
      const secondaryLabel = secondaryLanguageName(item.language, i18n.language);
      return { item, state, label, nativeLabel, englishLabel, secondaryLabel };
    })
    .filter(({ item, label, nativeLabel, englishLabel }) => {
      if (!wanted) return true;
      return [label, nativeLabel, englishLabel, item.language, item.locale ?? ""].some((text) =>
        text.toLowerCase().includes(wanted),
      );
    })
    .sort((left, right) => left.label.localeCompare(right.label, i18n.language));

  return (
    <div className={cn(!embedded && "model-catalog-box overflow-hidden rounded-2xl")}>
      {!embedded && (
        <div className="flex h-9 items-center border-b border-foreground/6 px-3">
          <span className="text-[12.5px] font-medium text-muted-foreground">
            {t("settings.models.systemAssets.title")}
          </span>
        </div>
      )}

      {!emptyMessage && (
        <div className="model-catalog-search flex h-10 items-center gap-2 border-b border-foreground/6 px-3">
          <HugeiconsIcon
            icon={Search01Icon}
            strokeWidth={1.6}
            className="size-4 shrink-0 text-muted-foreground"
          />
          <input
            type="text"
            aria-label={t("settings.dictation.languages.search")}
            placeholder={t("settings.dictation.languages.search")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            className="h-full min-w-0 flex-1 bg-transparent text-[13.5px] text-foreground outline-none placeholder:text-muted-foreground"
          />
          {query.trim().length > 0 && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("settings.models.searchClear")}
              className="size-6 shrink-0 text-muted-foreground hover:text-foreground"
              onClick={() => setQuery("")}
            >
              <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-3.5" />
            </Button>
          )}
        </div>
      )}

      {emptyMessage ? (
        <p className="px-3.5 py-5 text-center text-[13px] text-muted-foreground">{emptyMessage}</p>
      ) : preparedItems.length === 0 ? (
        <p className="px-3.5 py-5 text-center text-[13px] text-muted-foreground">
          {t("settings.dictation.languages.noMatch")}
        </p>
      ) : (
        <ScrollArea className="settings-list-scroll">
          <ul
            onMouseLeave={() => setHoveredLanguage(null)}
            className="divide-y divide-foreground/6"
          >
            {preparedItems.map(({ item, state, label, secondaryLabel }) => {
              const progress = item.locale ? activeDownloads[item.locale] : undefined;
              const percent = determinateProgressPercent(progress);
              const cancelling = item.locale ? Boolean(cancellingLocales[item.locale]) : false;

              const statusText =
                state === "downloading"
                  ? percent !== null
                    ? t("settings.models.progress.downloading", { percent })
                    : t("settings.models.systemAssets.downloadingLabel")
                  : state === "installed"
                    ? t("settings.models.systemAssets.status.downloaded")
                    : t(`settings.models.systemAssets.status.${state}`);

              const isRowHovered = hoveredLanguage === item.language;

              return (
                <li
                  key={item.language}
                  data-system-asset-row={item.language}
                  onMouseEnter={() => setHoveredLanguage(item.language)}
                  onMouseLeave={() =>
                    setHoveredLanguage((current) => (current === item.language ? null : current))
                  }
                  className="model-catalog-row flex min-h-11 items-center justify-between gap-2 px-3 py-1.5"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-2.5 py-0.5">
                    <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2.5 gap-y-0.5">
                      <span
                        className={cn(
                          "min-w-0 truncate text-[13.5px] leading-5",
                          state === "unsupported" ? "text-muted-foreground" : "text-foreground",
                        )}
                      >
                        {label}
                      </span>
                      <span
                        lang="en"
                        className="min-w-0 truncate text-[12.5px] leading-5 text-muted-foreground"
                      >
                        {secondaryLabel}
                      </span>
                      {state === "downloading" && (
                        <span className="text-[12.5px] leading-5 font-medium text-tone-blue tabular-nums">
                          {statusText}
                        </span>
                      )}
                    </span>
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    {state === "installed" && (
                      <>
                        {item.reserved && item.locale && isRowHovered && (
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            disabled={releasingLocale !== null}
                            aria-label={`${t("settings.models.systemAssets.slots.release")} ${label}`}
                            title={t("settings.models.systemAssets.slots.release")}
                            className="size-7 cursor-pointer text-muted-foreground hover:text-destructive"
                            onClick={(event) => {
                              event.currentTarget.blur();
                              setHoveredLanguage(null);
                              void releaseSlot(item.locale!);
                            }}
                          >
                            <HugeiconsIcon
                              icon={Delete02Icon}
                              strokeWidth={1.6}
                              className="size-4"
                            />
                          </Button>
                        )}
                        <span className="px-1 text-[12.5px] font-medium whitespace-nowrap text-tone-green">
                          {statusText}
                        </span>
                      </>
                    )}
                    {state === "unsupported" && (
                      <span className="px-1 text-[12.5px] whitespace-nowrap text-muted-foreground">
                        {statusText}
                      </span>
                    )}
                    {state === "downloadable" && item.locale && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        aria-label={`${t("settings.models.download")} ${label}`}
                        title={t("settings.models.download")}
                        className="size-7 text-muted-foreground hover:text-foreground"
                        onClick={() => void startDownload(item.language, item.locale!)}
                      >
                        <HugeiconsIcon icon={Download04Icon} strokeWidth={1.6} className="size-4" />
                      </Button>
                    )}
                    {state === "downloading" && item.locale && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        disabled={cancelling}
                        aria-label={t("settings.models.cancel")}
                        title={t("settings.models.cancel")}
                        className="size-7 text-muted-foreground hover:text-foreground"
                        onClick={() => void cancel(item.locale!)}
                      >
                        <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
                      </Button>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </ScrollArea>
      )}

      <MessageDialog
        open={quotaPending !== null}
        onDismiss={releasingLocale ? undefined : () => setQuotaPending(null)}
        title={t("settings.models.systemAssets.slots.fullTitle")}
        description={
          quotaPending
            ? slotsAvailableForPending
              ? t("settings.models.systemAssets.slots.readyToDownload", {
                  language: formatLanguage(quotaPending.language),
                  used: reservedCount,
                  max: maxReserved,
                })
              : t("settings.models.systemAssets.slots.fullDescription", {
                  language: formatLanguage(quotaPending.language),
                  used: reservedCount,
                  max: maxReserved,
                })
            : undefined
        }
        actions={
          <>
            <Button
              variant="outline"
              disabled={releasingLocale !== null}
              onClick={() => setQuotaPending(null)}
            >
              {t("settings.models.systemAssets.slots.close")}
            </Button>
            {quotaPending && slotsAvailableForPending && (
              <Button
                disabled={releasingLocale !== null}
                onClick={() => {
                  const target = quotaPending;
                  setQuotaPending(null);
                  void startDownload(target.language, target.locale);
                }}
              >
                {t("settings.models.systemAssets.slots.continueDownload", {
                  language: formatLanguage(quotaPending.language),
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
