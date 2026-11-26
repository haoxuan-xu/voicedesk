import { HugeiconsIcon } from "@hugeicons/react";
import {
  ArrowRight02Icon,
  Cancel01Icon,
  Clock01Icon,
  Tick02Icon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { ROW, RowList } from "@/components/shared/RowList";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import { cn } from "@/lib/utils";
import type { LearningCandidate } from "@/services/learning";

export function PendingReviewList({
  candidates,
  busyId,
  onAccept,
  onReject,
  onOpenHistory,
}: {
  candidates: readonly LearningCandidate[];
  busyId: string | null;
  onAccept: (id: string) => void;
  onReject: (id: string) => void;
  onOpenHistory?: (historyId: string) => void;
}) {
  const { t } = useTranslation();

  if (candidates.length === 0) return null;

  return (
    <RowList
      title={t("dictionary.pending.title", { count: candidates.length })}
      description={t("dictionary.pending.description")}
    >
      {candidates.map((candidate) => {
        const isBusy = busyId === candidate.id;
        return (
          <Item key={candidate.id} size="sm" className={cn(ROW, "items-center gap-3 py-2.5")}>
            <ItemContent className="min-w-0 gap-1">
              <ItemTitle className="flex flex-wrap items-center gap-1.5 font-normal select-text">
                <span className="learning-pair-misheard truncate text-muted-foreground line-through decoration-muted-foreground/50">
                  {candidate.misheard}
                </span>
                <HugeiconsIcon
                  icon={ArrowRight02Icon}
                  strokeWidth={1.8}
                  className="size-3.5 shrink-0 text-muted-foreground/70"
                />
                <span className="truncate font-medium text-foreground">{candidate.canonical}</span>
              </ItemTitle>
              <ItemDescription className="flex flex-wrap items-center gap-2 text-[12px] leading-[17px]">
                <Badge
                  variant="secondary"
                  className="learning-pending-badge h-5 px-2 text-[11px] font-normal tabular-nums"
                >
                  {t("dictionary.pending.seenCount", { count: candidate.count })}
                </Badge>
                <span>{t(`dictionary.pending.sources.${candidate.source}`)}</span>
                {candidate.historyId && onOpenHistory && (
                  <button
                    type="button"
                    className="inline-flex items-center gap-1 text-primary transition-opacity hover:underline"
                    onClick={() => {
                      if (candidate.historyId) onOpenHistory(candidate.historyId);
                    }}
                  >
                    <HugeiconsIcon icon={Clock01Icon} strokeWidth={1.7} className="size-3" />
                    {t("dictionary.pending.sourceHistory")}
                  </button>
                )}
              </ItemDescription>
            </ItemContent>
            <ItemActions className="shrink-0 gap-1.5">
              <Button
                variant="outline"
                size="sm"
                disabled={isBusy}
                onClick={() => onReject(candidate.id)}
              >
                <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.7} data-icon="inline-start" />
                {t("dictionary.pending.reject")}
              </Button>
              <Button
                variant="secondary"
                size="sm"
                disabled={isBusy}
                className="text-primary"
                onClick={() => onAccept(candidate.id)}
              >
                <HugeiconsIcon icon={Tick02Icon} strokeWidth={1.9} data-icon="inline-start" />
                {t("dictionary.pending.accept")}
              </Button>
            </ItemActions>
          </Item>
        );
      })}
    </RowList>
  );
}
