import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon, Search01Icon, Tick02Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { InputGroup, InputGroupAddon, InputGroupInput } from "@/components/ui/input-group";
import { ScrollArea } from "@/components/ui/scroll-area";
import { useDictation } from "@/hooks/useDictation";
import { useSystemTranslationPairs } from "@/hooks/useSystemTranslationPairs";
import { filterLlmModelsByCapability } from "@/lib/correction";
import { defaultShortcutForAction, resolveShortcutRows } from "@/lib/hotkeyRecorderSession";
import { languageName, secondaryLanguageName } from "@/lib/languageName";
import { availableTriggerModes, canSelectTriggerMode } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import {
  collectTargetLanguages,
  normalizeTargetLanguage,
  shouldCheckSystemTranslationPairs,
  upsertHotkey,
} from "@/lib/translation";
import { cn } from "@/lib/utils";
import type { TriggerMode } from "@/services/dictation";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { LlmRoleModelControl } from "./LlmRoleModelControl";
import { Row } from "./Row";

function TargetLanguagePicker({
  languages,
  selected,
  onSelect,
}: {
  languages: readonly string[];
  selected: string | null;
  onSelect: (tag: string) => void;
}) {
  const { t, i18n } = useTranslation();
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  const name = (tag: string) => languageName(tag, i18n.language);
  const names = (tag: string) => [name(tag), languageName(tag, tag), languageName(tag, "en"), tag];
  const shown = [...languages]
    .filter((tag) => names(tag).some((text) => text.toLowerCase().includes(wanted)))
    .sort((a, b) => name(a).localeCompare(name(b), i18n.language));

  return (
    <div className="flex h-60 flex-col gap-3">
      <InputGroup className="h-9 shrink-0">
        <InputGroupAddon>
          <HugeiconsIcon icon={Search01Icon} strokeWidth={1.5} />
        </InputGroupAddon>
        <InputGroupInput
          autoFocus
          aria-label={t("settings.dictation.languages.search")}
          placeholder={t("settings.dictation.languages.search")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
      </InputGroup>
      <ScrollArea className="min-h-0 flex-1">
        {shown.length === 0 ? (
          <p className="py-6 text-center text-sm text-muted-foreground">
            {t("settings.dictation.languages.noMatch")}
          </p>
        ) : (
          <ul role="radiogroup" className="flex flex-col">
            {shown.map((tag) => {
              const isSelected = selected === tag;
              return (
                <li key={tag}>
                  <div
                    role="radio"
                    aria-checked={isSelected}
                    tabIndex={0}
                    onClick={() => onSelect(tag)}
                    onKeyDown={(event) => {
                      if (event.key === " " || event.key === "Enter") {
                        event.preventDefault();
                        onSelect(tag);
                      }
                    }}
                    className={cn(
                      "flex h-9 cursor-default items-center gap-3 rounded-lg px-2 text-sm outline-none hover:bg-muted/60",
                      isSelected && "bg-muted/80 font-medium",
                    )}
                  >
                    <span className="flex size-4 shrink-0 items-center justify-center text-primary">
                      {isSelected && (
                        <HugeiconsIcon icon={Tick02Icon} strokeWidth={2} className="size-4" />
                      )}
                    </span>
                    <span className="truncate">{name(tag)}</span>
                    <span lang="en" className="truncate font-normal text-muted-foreground">
                      {secondaryLanguageName(tag, i18n.language)}
                    </span>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </ScrollArea>
    </div>
  );
}

export function Translation({ onConfigureModels }: { onConfigureModels?: () => void }) {
  const { t, i18n } = useTranslation();
  const { state, actions, triggerModes, initialHotkeys } = useDictation();
  const { settings } = state;
  const [pickingLanguage, setPickingLanguage] = useState(false);

  const translationModels = filterLlmModelsByCapability(state.llmModels, "translate");
  const targetLanguage = normalizeTargetLanguage(settings?.translationTargetLanguage);
  const dictationLanguages = settings?.languages ?? [];
  const checkPairs =
    state.available &&
    state.llmModelsLoaded &&
    shouldCheckSystemTranslationPairs({
      models: translationModels,
      selectedModelId: settings?.translationLlmModel ?? null,
      targetLanguage,
      dictationLanguages,
    });
  const pairNotice = useSystemTranslationPairs(checkPairs, dictationLanguages, targetLanguage);

  if (!settings) return null;

  const fail = (error: unknown) => toast.error(describeProblem(error));
  const report = (promise: Promise<unknown>) => promise.catch(fail);

  const translateShortcut = resolveShortcutRows(
    settings.hotkeys,
    initialHotkeys,
    state.capabilities,
  ).find((row) => row.id === "translate");
  const translateTriggerModes = translateShortcut
    ? availableTriggerModes(triggerModes, translateShortcut.hotkey, state.capabilities)
    : [];

  const availableLanguages = collectTargetLanguages({
    models: state.models,
    dictationLanguages: settings.languages,
    selectedTarget: targetLanguage,
  });

  const formatLanguages = (tags: readonly string[]) =>
    tags
      .map((tag) => languageName(tag, i18n.language))
      .join(t("settings.dictation.languages.separator"));

  const systemPairNoticeText =
    checkPairs && pairNotice
      ? pairNotice.kind === "problem"
        ? pairNotice.message
        : pairNotice.kind === "notInstalled"
          ? t("settings.translation.systemNotice.notInstalled", {
              languages: formatLanguages(pairNotice.languages),
            })
          : pairNotice.kind === "unsupported"
            ? t("settings.translation.systemNotice.unsupported", {
                languages: formatLanguages(pairNotice.languages),
              })
            : t("settings.translation.systemNotice.notInstalledAndUnsupported", {
                missing: formatLanguages(pairNotice.missingLanguages),
                unsupported: formatLanguages(pairNotice.unsupportedLanguages),
              })
      : null;

  const targetSummary = targetLanguage
    ? languageName(targetLanguage, i18n.language)
    : t("settings.translation.targetLanguage.none");

  return (
    <>
      <div className="flex flex-col gap-2">
        <Group title={t("settings.groups.translation")}>
          {translateShortcut && (
            <Row
              key="translation:hotkey"
              title={t("settings.translation.shortcut.title")}
              description={t("settings.translation.shortcut.description")}
            >
              <HotkeyRecorder
                actionLabel={t("settings.shortcuts.actions.translate")}
                hotkey={translateShortcut.hotkey}
                defaultShortcut={defaultShortcutForAction(
                  "translate",
                  initialHotkeys,
                  state.capabilities,
                )}
                otherHotkeys={translateShortcut.otherHotkeys}
                capabilities={state.capabilities}
                pauseShortcuts={actions.pauseShortcuts}
                resumeShortcuts={actions.resumeShortcuts}
                startShortcutRecording={actions.startShortcutRecording}
                stopShortcutRecording={actions.stopShortcutRecording}
                listenToShortcutCapture={actions.listenToShortcutCapture}
                onChange={(next) =>
                  report(actions.update({ hotkeys: upsertHotkey(settings.hotkeys, next) })).then(
                    () => undefined,
                  )
                }
              />
            </Row>
          )}
          {translateShortcut?.savedHotkey && (
            <Row
              key="translation:trigger-mode"
              title={t("settings.dictation.shortcut.behaviorRow.title")}
              description={t("settings.dictation.shortcut.behaviorRow.description")}
            >
              <Choice<TriggerMode>
                label={t("settings.shortcuts.triggerModeLabel", {
                  action: t("settings.shortcuts.actions.translate"),
                })}
                value={translateShortcut.savedHotkey.triggerMode}
                options={translateTriggerModes.map((mode) => ({
                  value: mode,
                  label: t(`settings.shortcuts.modeLabels.${mode}`),
                  description: t(`settings.dictation.shortcut.modes.${mode}`),
                }))}
                onValueChange={(triggerMode) => {
                  const current = translateShortcut.savedHotkey;
                  if (!current || !canSelectTriggerMode(triggerMode, current, state.capabilities))
                    return;
                  void report(
                    actions.update({
                      hotkeys: upsertHotkey(settings.hotkeys, { ...current, triggerMode }),
                    }),
                  );
                }}
              />
            </Row>
          )}
          <Row
            key="translation:target"
            title={t("settings.translation.targetLanguage.title")}
            description={targetSummary}
          >
            <div className="flex items-center gap-2">
              {targetLanguage && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => void report(actions.update({ translationTargetLanguage: null }))}
                >
                  {t("settings.translation.targetLanguage.clear")}
                </Button>
              )}
              <Button variant="outline" size="sm" onClick={() => setPickingLanguage(true)}>
                {targetLanguage
                  ? t("settings.translation.targetLanguage.change")
                  : t("settings.translation.targetLanguage.choose")}
              </Button>
            </div>
          </Row>
          <Row
            key="translation:model"
            title={t("settings.translation.model.title")}
            description={t("settings.translation.model.description")}
          >
            <LlmRoleModelControl
              capability="translate"
              label={t("settings.translation.model.title")}
              models={state.llmModels}
              loaded={state.llmModelsLoaded}
              selectedId={settings.translationLlmModel}
              onSelect={(translationLlmModel) =>
                void report(actions.update({ translationLlmModel }))
              }
              onConfigureModels={onConfigureModels}
            />
          </Row>
        </Group>
        {/* Kept outside the card so language pack status never shifts rows inside the group. */}
        {systemPairNoticeText && (
          <p
            role="status"
            className="settings-external-note flex items-start gap-2 px-1 text-xs leading-[18px] text-muted-foreground"
          >
            <HugeiconsIcon
              icon={InformationCircleIcon}
              strokeWidth={1.6}
              className="mt-0.5 size-3.5 shrink-0"
            />
            <span>{systemPairNoticeText}</span>
          </p>
        )}
      </div>

      <MessageDialog
        open={pickingLanguage}
        onDismiss={() => setPickingLanguage(false)}
        title={t("settings.translation.targetLanguage.title")}
        description={t("settings.translation.targetLanguage.dialog")}
        actions={
          <Button variant="outline" onClick={() => setPickingLanguage(false)}>
            {t("settings.dictation.languages.cancel")}
          </Button>
        }
      >
        <TargetLanguagePicker
          languages={availableLanguages}
          selected={targetLanguage}
          onSelect={(tag) => {
            setPickingLanguage(false);
            if (tag !== targetLanguage) {
              void report(actions.update({ translationTargetLanguage: tag }));
            }
          }}
        />
      </MessageDialog>
    </>
  );
}
