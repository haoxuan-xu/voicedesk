import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { ArrowDown01Icon, ArrowUp01Icon, Cancel01Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { ROW } from "@/components/shared/RowList";
import { Button } from "@/components/ui/button";
import { Item } from "@/components/ui/item";
import { Switch } from "@/components/ui/switch";
import type {
  FallbackEngineStepOption,
  FallbackEntryView,
  FallbackModelChoice,
} from "@/lib/fallbackCandidates";
import type { EngineUnavailableReason } from "@/lib/models";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "@/lib/systemHelpers";
import { cn } from "@/lib/utils";
import type { SavedFallback } from "@/services/dictation";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { Row } from "./Row";

export function FallbackEnginesSection({
  enabled,
  entries,
  engineOptions,
  localModelChoices,
  cloudModelChoices,
  onToggle,
  onAdd,
  onMove,
  onRemove,
}: {
  enabled: boolean;
  entries: readonly FallbackEntryView[];
  engineOptions: readonly FallbackEngineStepOption[];
  localModelChoices: readonly FallbackModelChoice[];
  cloudModelChoices: readonly FallbackModelChoice[];
  onToggle: (checked: boolean) => void;
  onAdd: (entry: SavedFallback) => void;
  onMove: (entry: FallbackEntryView, direction: "up" | "down") => void;
  onRemove: (entry: FallbackEntryView) => void;
}) {
  const { t } = useTranslation();
  const [pendingEngine, setPendingEngine] = useState<"local" | "cloud" | null>(null);

  const activeStepEngine =
    enabled &&
    pendingEngine !== null &&
    engineOptions.some((option) => option.kind === pendingEngine && option.canSelect)
      ? pendingEngine
      : null;

  const formatReason = (reason: EngineUnavailableReason) => {
    if (reason === "notDownloaded") {
      return t("settings.models.fallback.notDownloaded");
    }
    return t(`settings.models.engine.unavailable.${reason}`, {
      version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
    });
  };

  const stepOneOptions = engineOptions.map((option) => ({
    value: option.kind,
    label: t(`settings.models.engine.options.${option.kind}`),
    description: option.disabledReason ? formatReason(option.disabledReason) : undefined,
    disabled: !option.canSelect,
  }));

  const stepTwoChoices =
    activeStepEngine === "local"
      ? localModelChoices
      : activeStepEngine === "cloud"
        ? cloudModelChoices
        : [];
  const stepTwoLabel =
    activeStepEngine === "local"
      ? t("settings.models.fallback.chooseLocalModel")
      : t("settings.models.fallback.chooseCloudModel");
  const stepTwoOptions = stepTwoChoices.map((choice) => ({
    value: choice.id,
    label: choice.label,
    description: choice.disabledReason ? formatReason(choice.disabledReason) : undefined,
    disabled: !choice.canAdd,
  }));

  return (
    <Group title={t("settings.groups.fallbackRecognition")}>
      <Row
        key="dictation:fallback-toggle"
        title={t("settings.models.fallback.toggle")}
        description={t("settings.models.fallback.description")}
      >
        <Switch
          checked={enabled}
          aria-label={t("settings.models.fallback.toggle")}
          onCheckedChange={(checked) => {
            if (!checked) setPendingEngine(null);
            onToggle(checked);
          }}
        />
      </Row>

      {enabled && entries.length > 0 && (
        <Item key="dictation:fallback-list" size="sm" className={cn(ROW, "block py-3")}>
          <ol
            aria-label={t("settings.models.fallback.listLabel")}
            className="model-catalog-box divide-y divide-foreground/6 overflow-hidden rounded-2xl"
          >
            {entries.map((entry, index) => {
              const subtitle = !entry.available
                ? entry.unavailableReason
                  ? formatReason(entry.unavailableReason)
                  : t("settings.correction.model.unavailable")
                : null;
              return (
                <li
                  key={entry.id}
                  data-fallback-entry={entry.id}
                  className="model-catalog-row flex min-h-11 items-center justify-between gap-2 px-3 py-1.5"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-2.5 py-0.5">
                    <span
                      aria-hidden="true"
                      className={cn(
                        "flex size-5 shrink-0 items-center justify-center rounded-full text-[11.5px] font-medium tabular-nums",
                        entry.available
                          ? "bg-foreground/8 text-foreground"
                          : "bg-foreground/5 text-muted-foreground",
                      )}
                    >
                      {index + 1}
                    </span>
                    <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-0.5">
                      <span
                        className={cn(
                          "min-w-0 truncate text-[13.5px] leading-5 font-normal",
                          entry.available ? "text-foreground" : "text-muted-foreground",
                        )}
                      >
                        {entry.label}
                      </span>
                      {subtitle && (
                        <span className="min-w-0 truncate text-[12.5px] leading-5 text-muted-foreground">
                          {subtitle}
                        </span>
                      )}
                    </span>
                  </div>
                  <div className="flex shrink-0 items-center gap-0.5">
                    {entries.length > 1 && (
                      <>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          disabled={index <= 0}
                          aria-label={t("settings.models.fallback.moveUp", { name: entry.label })}
                          title={t("settings.models.fallback.moveUp", { name: entry.label })}
                          className="size-7 text-muted-foreground hover:text-foreground"
                          onClick={() => onMove(entry, "up")}
                        >
                          <HugeiconsIcon
                            icon={ArrowUp01Icon}
                            strokeWidth={1.6}
                            className="size-4"
                          />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          disabled={index === entries.length - 1}
                          aria-label={t("settings.models.fallback.moveDown", { name: entry.label })}
                          title={t("settings.models.fallback.moveDown", { name: entry.label })}
                          className="size-7 text-muted-foreground hover:text-foreground"
                          onClick={() => onMove(entry, "down")}
                        >
                          <HugeiconsIcon
                            icon={ArrowDown01Icon}
                            strokeWidth={1.6}
                            className="size-4"
                          />
                        </Button>
                      </>
                    )}
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("settings.models.fallback.remove", { name: entry.label })}
                      title={t("settings.models.fallback.remove", { name: entry.label })}
                      className="size-7 text-muted-foreground hover:text-destructive"
                      onClick={() => onRemove(entry)}
                    >
                      <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
                    </Button>
                  </div>
                </li>
              );
            })}
          </ol>
        </Item>
      )}

      {enabled && (
        <Row key="dictation:fallback-add" title={t("settings.models.fallback.addCandidate")}>
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Choice
              label={t("settings.models.fallback.chooseEngine")}
              value={activeStepEngine ?? ""}
              placeholder={t("settings.models.fallback.chooseEngine")}
              options={stepOneOptions}
              onValueChange={(value) => {
                const option = engineOptions.find((item) => item.kind === value);
                if (!option?.canSelect) return;
                if (option.directEntry) {
                  setPendingEngine(null);
                  onAdd(option.directEntry);
                  return;
                }
                if (option.kind === "local" || option.kind === "cloud") {
                  setPendingEngine(option.kind);
                }
              }}
            />
            {activeStepEngine && (
              <Choice
                label={stepTwoLabel}
                value=""
                placeholder={stepTwoLabel}
                options={stepTwoOptions}
                onValueChange={(value) => {
                  const choice = stepTwoChoices.find((item) => item.id === value);
                  if (!choice?.canAdd) return;
                  setPendingEngine(null);
                  onAdd(choice.entry);
                }}
              />
            )}
          </div>
        </Row>
      )}
    </Group>
  );
}
