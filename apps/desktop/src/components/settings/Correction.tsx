import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ROW } from "@/components/shared/RowList";
import { Button } from "@/components/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { useDictation } from "@/hooks/useDictation";
import {
  correctionPromptUpdate,
  filterLlmModelsByCapability,
  isInitialCorrectionPrompt,
  resetCorrectionPromptUpdate,
  resolveCorrectionPrompt,
  summarizeCorrection,
  visibleCorrectionInactiveReason,
} from "@/lib/correction";
import { describeProblem } from "@/lib/problem";
import { cn } from "@/lib/utils";
import { Group } from "./Group";
import { LlmRoleModelControl } from "./LlmRoleModelControl";
import { Row } from "./Row";

export function Correction({ onConfigureModels }: { onConfigureModels?: () => void }) {
  const { t } = useTranslation();
  const { state, actions } = useDictation();
  const { settings } = state;
  const initialCorrectionPrompt = t("prompts.correction");

  const savedPrompt = resolveCorrectionPrompt(
    settings?.correctionPrompt ?? null,
    initialCorrectionPrompt,
  );
  const [draftPrompt, setDraftPrompt] = useState(savedPrompt);
  const [syncedPrompt, setSyncedPrompt] = useState(savedPrompt);
  if (syncedPrompt !== savedPrompt) {
    setSyncedPrompt(savedPrompt);
    setDraftPrompt(savedPrompt);
  }

  if (!settings) return null;

  const fail = (error: unknown) => toast.error(describeProblem(error));
  const report = (promise: Promise<unknown>) => promise.catch(fail);

  const correctionModels = filterLlmModelsByCapability(state.llmModels, "correct");
  const summary = summarizeCorrection({
    models: correctionModels,
    selectedModelId: settings.llmModel,
    enabled: settings.correctionEnabled,
    savedPrompt: settings.correctionPrompt,
    initialPrompt: initialCorrectionPrompt,
  });
  const inactiveReason = state.llmModelsLoaded
    ? visibleCorrectionInactiveReason(summary.inactiveReason)
    : null;
  const promptAtInitial = isInitialCorrectionPrompt(
    settings.correctionPrompt,
    draftPrompt,
    initialCorrectionPrompt,
  );

  const commitPrompt = (next: string) => {
    const change = correctionPromptUpdate(next, settings.correctionPrompt, initialCorrectionPrompt);
    if (!change) return;
    actions.update(change).catch((error: unknown) => {
      setDraftPrompt(savedPrompt);
      fail(error);
    });
  };

  const resetPrompt = () => {
    setDraftPrompt(initialCorrectionPrompt);
    const change = resetCorrectionPromptUpdate(settings.correctionPrompt);
    if (!change) return;
    actions.update(change).catch((error: unknown) => {
      setDraftPrompt(savedPrompt);
      fail(error);
    });
  };

  return (
    <div className="flex flex-col gap-2">
      <Group title={t("settings.groups.correction")}>
        <Row
          key="enabled"
          title={t("settings.correction.enabled.title")}
          description={t("settings.correction.enabled.description")}
        >
          <Switch
            aria-label={t("settings.correction.enabled.title")}
            checked={settings.correctionEnabled}
            onCheckedChange={(correctionEnabled) =>
              void report(actions.update({ correctionEnabled }))
            }
          />
        </Row>
        {settings.correctionEnabled && (
          <Row
            key="model"
            title={t("settings.correction.model.title")}
            description={t("settings.correction.model.description")}
          >
            <LlmRoleModelControl
              capability="correct"
              label={t("settings.correction.model.title")}
              models={state.llmModels}
              loaded={state.llmModelsLoaded}
              selectedId={settings.llmModel}
              onSelect={(llmModel) => void report(actions.update({ llmModel }))}
              onConfigureModels={onConfigureModels}
            />
          </Row>
        )}
        {settings.correctionEnabled && (
          <Item
            key="prompt"
            size="sm"
            className={cn(ROW, "flex-col items-stretch justify-center gap-2.5 py-3")}
          >
            <div className="flex items-start justify-between gap-3.5">
              <ItemContent className="gap-0.5">
                <ItemTitle className="font-normal">
                  {t("settings.correction.prompt.title")}
                </ItemTitle>
                <ItemDescription className="text-[13px] leading-[18px]">
                  {t("settings.correction.prompt.description")}
                </ItemDescription>
              </ItemContent>
              <ItemActions>
                <Button variant="ghost" size="sm" disabled={promptAtInitial} onClick={resetPrompt}>
                  {t("settings.correction.prompt.reset")}
                </Button>
              </ItemActions>
            </div>
            <Textarea
              aria-label={t("settings.correction.prompt.title")}
              className="min-h-24 w-full resize-y text-[13px] leading-5"
              value={draftPrompt}
              onChange={(event) => setDraftPrompt(event.currentTarget.value)}
              onBlur={(event) => commitPrompt(event.currentTarget.value)}
            />
          </Item>
        )}
      </Group>
      {/* Kept outside the card so status copy never shifts rows inside the group. */}
      {inactiveReason && (
        <p
          role="status"
          className="settings-external-note flex items-start gap-2 px-1 text-xs leading-[18px] text-muted-foreground"
        >
          <HugeiconsIcon
            icon={InformationCircleIcon}
            strokeWidth={1.6}
            className="mt-0.5 size-3.5 shrink-0"
          />
          <span>{t(`settings.correction.inactive.${inactiveReason}`)}</span>
        </p>
      )}
    </div>
  );
}
