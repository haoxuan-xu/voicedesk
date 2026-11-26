import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { filterLlmModelsByCapability, llmPickerState } from "@/lib/correction";
import { displayModelName } from "@/lib/models";
import type { LlmCapability, LlmModel } from "@/services/dictation";
import { Choice } from "./Choice";

export function LlmRoleModelControl({
  capability,
  label,
  models,
  loaded,
  selectedId,
  onSelect,
  onConfigureModels,
}: {
  capability: LlmCapability;
  label: string;
  models: readonly LlmModel[];
  loaded: boolean;
  selectedId: string | null;
  onSelect: (modelId: string) => void;
  onConfigureModels?: () => void;
}) {
  const { t } = useTranslation();

  if (!loaded) {
    return (
      <span className="text-[13px] text-muted-foreground">
        {t("settings.correction.model.loading")}
      </span>
    );
  }

  const eligible = filterLlmModelsByCapability(models, capability);
  const picker = llmPickerState(eligible, selectedId);

  if (picker.kind === "empty") {
    if (!onConfigureModels) {
      return (
        <span className="text-[13px] text-muted-foreground">
          {t("settings.models.llm.assignments.noneAvailable")}
        </span>
      );
    }
    return (
      <Button type="button" variant="outline" size="sm" onClick={onConfigureModels}>
        {t("settings.models.llm.library.configureAction")}
      </Button>
    );
  }

  const describeOrigin = (model: LlmModel) => {
    const origin = model.isLocalService
      ? t("settings.models.llm.custom.localServiceTag")
      : model.runsInCloud
        ? t("settings.models.cloud")
        : model.providedBySystem
          ? t("settings.models.providedBySystem")
          : t("settings.correction.model.local");
    if (model.recommendedFor.includes(capability)) {
      return t("settings.models.detailsWithStatus", {
        details: origin,
        status: t(`settings.models.llm.recommended.${capability}`),
      });
    }
    return origin;
  };

  return (
    <Choice
      label={label}
      value={picker.selectedValue ?? ""}
      placeholder={t("settings.models.llm.picker.placeholder")}
      options={picker.availableModels.map((model) => ({
        value: model.id,
        label: displayModelName(model, t),
        description: describeOrigin(model),
      }))}
      onValueChange={(nextId) => {
        if (nextId && nextId !== picker.selectedValue) {
          onSelect(nextId);
        }
      }}
    />
  );
}
