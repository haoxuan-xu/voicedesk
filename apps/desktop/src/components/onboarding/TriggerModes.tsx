import { HugeiconsIcon } from "@hugeicons/react";
import { CheckmarkCircle02Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { Group } from "@/components/settings/Group";
import { ROW } from "@/components/shared/RowList";
import { Item, ItemActions, ItemContent, ItemTitle } from "@/components/ui/item";
import { cn } from "@/lib/utils";
import type { TriggerMode } from "@/services/dictation";

export function TriggerModes({
  modes,
  value,
  onValueChange,
}: {
  modes: readonly TriggerMode[];
  value: TriggerMode;
  onValueChange: (mode: TriggerMode) => void;
}) {
  const { t } = useTranslation();

  return (
    <Group title={t("onboarding.shortcut.group")}>
      {modes.map((mode) => (
        <Item
          key={mode}
          size="sm"
          render={<button type="button" aria-pressed={mode === value} />}
          onClick={() => onValueChange(mode)}
          className={cn(ROW, "cursor-default text-left hover:bg-foreground/3")}
        >
          <ItemContent className="gap-0.5">
            <ItemTitle className="font-normal">
              {t(`settings.dictation.shortcut.modes.${mode}`)}
            </ItemTitle>
          </ItemContent>
          <ItemActions>
            {mode === value ? (
              <HugeiconsIcon
                icon={CheckmarkCircle02Icon}
                strokeWidth={1.8}
                className="size-5 text-primary"
              />
            ) : (
              <span className="size-5 rounded-full ring-1 ring-foreground/20 ring-inset" />
            )}
          </ItemActions>
        </Item>
      ))}
    </Group>
  );
}
