import { useTranslation } from "react-i18next";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  canConfirmDictionaryImport,
  remainingPreviewErrorCount,
  type DictionaryImportPreview,
} from "@/lib/dictionaryIo";
import { languageName } from "@/lib/languageName";
import { cn } from "@/lib/utils";

export function ImportPreviewDialog({
  preview,
  confirming,
  onDismiss,
  onConfirm,
}: {
  preview: DictionaryImportPreview | null;
  confirming: boolean;
  onDismiss: () => void;
  onConfirm: () => void;
}) {
  const { t, i18n } = useTranslation();
  const canConfirm = !confirming && canConfirmDictionaryImport(preview);
  const moreErrors = preview ? remainingPreviewErrorCount(preview) : 0;

  return (
    <MessageDialog
      open={preview !== null}
      onDismiss={confirming ? undefined : onDismiss}
      title={t("dictionary.import.preview.title")}
      description={
        preview
          ? t("dictionary.import.preview.file", {
              name: preview.fileName,
              format: preview.format.toUpperCase(),
            })
          : undefined
      }
      actions={
        <>
          <Button variant="outline" disabled={confirming} onClick={onDismiss}>
            {t("dictionary.cancel")}
          </Button>
          <Button disabled={!canConfirm} onClick={onConfirm}>
            {confirming
              ? t("dictionary.import.preview.importing")
              : t("dictionary.import.preview.confirm")}
          </Button>
        </>
      }
    >
      {preview && (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-3 gap-2">
            <div className="import-stat import-stat-new flex flex-col gap-0.5 rounded-xl px-3 py-2">
              <span className="text-[11.5px] text-muted-foreground">
                {t("dictionary.import.preview.new")}
              </span>
              <span className="text-lg font-semibold tabular-nums">{preview.newCount}</span>
            </div>
            <div className="import-stat import-stat-duplicate flex flex-col gap-0.5 rounded-xl px-3 py-2">
              <span className="text-[11.5px] text-muted-foreground">
                {t("dictionary.import.preview.duplicate")}
              </span>
              <span className="text-lg font-semibold tabular-nums">{preview.duplicateCount}</span>
            </div>
            <div
              className={cn(
                "import-stat flex flex-col gap-0.5 rounded-xl px-3 py-2",
                preview.errorCount > 0 && "import-stat-error",
              )}
            >
              <span className="text-[11.5px] text-muted-foreground">
                {t("dictionary.import.preview.errors")}
              </span>
              <span className="text-lg font-semibold tabular-nums">{preview.errorCount}</span>
            </div>
          </div>

          {preview.firstEntry && (
            <div className="import-first-entry flex flex-col gap-1 rounded-xl px-3 py-2">
              <div className="flex items-center justify-between gap-2 text-[11.5px] text-muted-foreground">
                <span>{t("dictionary.import.preview.firstEntryTitle")}</span>
                <span className="tabular-nums">
                  {t("dictionary.import.preview.errorLine", { line: preview.firstEntry.line })}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1.5 text-[13px] leading-[18px]">
                <span className="font-medium text-foreground">{preview.firstEntry.canonical}</span>
                {preview.firstEntry.aliases.length > 0 && (
                  <span className="text-muted-foreground">
                    {preview.firstEntry.aliases.join(", ")}
                  </span>
                )}
                {preview.firstEntry.language && (
                  <Badge
                    variant="secondary"
                    className="dictionary-language-badge h-5 px-2 text-[11px] font-normal text-muted-foreground"
                  >
                    {languageName(preview.firstEntry.language, i18n.language)}
                  </Badge>
                )}
              </div>
            </div>
          )}

          {preview.duplicateCount > 0 && (
            <p className="text-[12.5px] leading-[18px] text-muted-foreground">
              {preview.mergedCount > 0
                ? t("dictionary.import.preview.duplicateMergeNote", {
                    merged: preview.mergedCount,
                  })
                : t("dictionary.import.preview.duplicateSkipNote")}
            </p>
          )}

          {preview.errorCount > 0 && (
            <div className="import-error-list flex flex-col gap-1.5 rounded-xl p-2.5">
              <span className="px-1 text-[12px] font-medium text-destructive">
                {t("dictionary.import.preview.errorListTitle")}
              </span>
              <ScrollArea className="max-h-36">
                <ul className="flex flex-col gap-1 pr-2 text-[12px] leading-[17px]">
                  {preview.errors.map((err, idx) => (
                    <li
                      key={`${err.line}-${err.reason}-${idx}`}
                      className="flex items-baseline gap-2 px-1"
                    >
                      <span className="shrink-0 font-medium text-destructive tabular-nums">
                        {t("dictionary.import.preview.errorLine", { line: err.line })}
                      </span>
                      <span className="text-muted-foreground">
                        {t(`dictionary.import.errors.${err.reason}`)}
                      </span>
                    </li>
                  ))}
                  {moreErrors > 0 && (
                    <li className="px-1 pt-0.5 text-muted-foreground">
                      {t("dictionary.import.preview.moreErrors", { count: moreErrors })}
                    </li>
                  )}
                </ul>
              </ScrollArea>
            </div>
          )}

          {!canConfirmDictionaryImport(preview) && (
            <p className="text-[12.5px] leading-[18px] text-muted-foreground">
              {t("dictionary.import.preview.nothingToImport")}
            </p>
          )}

          {preview.format === "csv" && (
            <p className="text-[11.5px] leading-[16px] text-muted-foreground/80">
              {t("dictionary.import.preview.formatHint")}
            </p>
          )}
        </div>
      )}
    </MessageDialog>
  );
}
