import { HugeiconsIcon } from "@hugeicons/react";
import { Book02Icon, InformationCircleIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/shared/EmptyState";
import type { DictionaryFilter } from "@/hooks/useDictionary";
import type { DictionaryEmptyView } from "@/lib/dictionary";
import { describeProblem, type Problem } from "@/lib/problem";

export function DictionaryStatus({
  filter,
  emptyView,
  dictionaryFailure,
  learningFailure,
  showLearningUnavailableBanner,
}: {
  filter: DictionaryFilter;
  emptyView: DictionaryEmptyView;
  dictionaryFailure: Problem | null;
  learningFailure: Problem | null;
  showLearningUnavailableBanner: boolean;
}) {
  const { t } = useTranslation();

  return (
    <>
      {emptyView === "unavailable" && dictionaryFailure && (
        <EmptyState
          icon={Book02Icon}
          title={t("dictionary.unavailable.title")}
          description={t("dictionary.unavailable.description", {
            reason: describeProblem(dictionaryFailure),
          })}
        />
      )}
      {emptyView === "learningUnavailable" && learningFailure && (
        <EmptyState
          icon={Book02Icon}
          title={t("dictionary.learningUnavailable.title")}
          description={t("dictionary.learningUnavailable.description", {
            reason: describeProblem(learningFailure),
          })}
        />
      )}
      {emptyView === "empty" && (
        <EmptyState
          icon={Book02Icon}
          title={t(`dictionary.empty.${filter}.title`)}
          description={t(`dictionary.empty.${filter}.description`)}
        />
      )}
      {emptyView === "noMatch" && <EmptyState description={t("dictionary.noMatch")} />}
      {showLearningUnavailableBanner && learningFailure && (
        <p
          role="status"
          className="mb-3 flex items-center gap-2 rounded-xl bg-muted/60 px-3 py-2 text-[13px] leading-[18px] text-muted-foreground"
        >
          <HugeiconsIcon
            icon={InformationCircleIcon}
            strokeWidth={1.6}
            className="size-4 shrink-0"
          />
          <span>
            {t("dictionary.learningUnavailable.description", {
              reason: describeProblem(learningFailure),
            })}
          </span>
        </p>
      )}
    </>
  );
}
