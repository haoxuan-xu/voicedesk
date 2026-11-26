import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { DictationLanguages } from "@/components/dictation/DictationLanguages";
import { ROW } from "@/components/shared/RowList";
import { Item, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { useDictation } from "@/hooks/useDictation";
import { defaultShortcutForAction, resolveShortcutRows } from "@/lib/hotkeyRecorderSession";
import { resolveLearningEnabled } from "@/lib/learning";
import {
  combineInsertMethod,
  OUTPUT_MODES,
  splitInsertMethod,
  type OutputMode,
} from "@/lib/outputMode";
import { resolveOutputTiming } from "@/lib/outputTiming";
import {
  availablePasteShortcuts,
  availableTriggerModes,
  canSelectInsertMethod,
  canSelectPasteShortcut,
  canSelectTriggerMode,
  insertMethodOptionState,
  resolvePasteShortcut,
  showsBackgroundClipboardNotice,
  showsPasteShortcutSetting,
  showsShortcutLimitationNotice,
} from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import { upsertHotkey } from "@/lib/translation";
import { cn } from "@/lib/utils";
import { writesChinese } from "@/lib/writesChinese";
import type { ChineseScript, OutputTiming, PasteShortcut, TriggerMode } from "@/services/dictation";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { Row } from "./Row";
import { saveBox } from "./saveBox";

const AS_TRANSCRIBED = "as-transcribed" as const;

export function Dictation() {
  const { t } = useTranslation();
  const {
    state,
    actions,
    outputTimings,
    initialOutputTiming,
    chineseScripts,
    initialLearningEnabled,
    triggerModes,
    initialHotkeys,
  } = useDictation();
  const { settings } = state;

  const report = (promise: Promise<unknown>) =>
    promise.catch((error: unknown) => toast.error(describeProblem(error)));

  if (!settings) {
    return (
      <Group title={t("settings.groups.language")}>
        <DictationLanguages />
      </Group>
    );
  }

  const outputTiming = resolveOutputTiming(settings.outputTiming, initialOutputTiming);
  const learningEnabled = resolveLearningEnabled(settings.learningEnabled, initialLearningEnabled);
  const fillers = settings.customFillers.map((filler) => filler.word).join("\n");

  const dictationShortcut = resolveShortcutRows(
    settings.hotkeys,
    initialHotkeys,
    state.capabilities,
  ).find((row) => row.id === "dictate");
  const dictationTriggerModes = dictationShortcut
    ? availableTriggerModes(triggerModes, dictationShortcut.hotkey, state.capabilities)
    : [];

  const { mode: outputMode, keepInClipboard } = splitInsertMethod(settings.insertMethod);
  const showClipboardNotice = showsBackgroundClipboardNotice(
    settings.insertMethod,
    state.capabilities,
  );
  const pasteShortcutOptions = availablePasteShortcuts(state.capabilities);
  const showPasteShortcut = outputMode === "paste" && showsPasteShortcutSetting(state.capabilities);
  const pasteShortcut = resolvePasteShortcut(settings.pasteShortcut, state.capabilities);
  const showPortalLimitations = showsShortcutLimitationNotice(state.capabilities);

  return (
    <>
      {dictationShortcut && (
        <div className="flex flex-col gap-2">
          <Group title={t("settings.groups.shortcuts")}>
            <Row
              key="dictation:hotkey"
              title={t("settings.dictation.shortcut.keyRow.title")}
              description={t("settings.dictation.shortcut.keyRow.description")}
            >
              <HotkeyRecorder
                actionLabel={t("settings.shortcuts.actions.dictate")}
                hotkey={dictationShortcut.hotkey}
                defaultShortcut={defaultShortcutForAction(
                  "dictate",
                  initialHotkeys,
                  state.capabilities,
                )}
                otherHotkeys={dictationShortcut.otherHotkeys}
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
            {dictationShortcut.savedHotkey && (
              <Row
                key="dictation:trigger-mode"
                title={t("settings.dictation.shortcut.behaviorRow.title")}
                description={t("settings.dictation.shortcut.behaviorRow.description")}
              >
                <Choice<TriggerMode>
                  label={t("settings.dictation.shortcut.behaviorRow.title")}
                  value={dictationShortcut.savedHotkey.triggerMode}
                  options={dictationTriggerModes.map((mode) => ({
                    value: mode,
                    label: t(`settings.shortcuts.modeLabels.${mode}`),
                    description: t(`settings.dictation.shortcut.modes.${mode}`),
                  }))}
                  onValueChange={(triggerMode) => {
                    const current = dictationShortcut.savedHotkey;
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
          </Group>
          {showPortalLimitations && (
            <p
              role="status"
              className="settings-external-note flex items-start gap-2 px-1 text-xs leading-[18px] text-muted-foreground"
            >
              <HugeiconsIcon
                icon={InformationCircleIcon}
                strokeWidth={1.6}
                className="mt-0.5 size-3.5 shrink-0"
              />
              <span>{t("settings.dictation.shortcut.portalLimitations")}</span>
            </p>
          )}
        </div>
      )}

      <Group title={t("settings.groups.language")}>
        <DictationLanguages />
        {settings.languages.some(writesChinese) && (
          <Row
            key="chinese-script"
            title={t("settings.dictation.chineseScript.title")}
            description={t("settings.dictation.chineseScript.description")}
          >
            <Choice<ChineseScript | typeof AS_TRANSCRIBED>
              label={t("settings.dictation.chineseScript.title")}
              value={settings.chineseScript ?? AS_TRANSCRIBED}
              options={[AS_TRANSCRIBED, ...chineseScripts].map((script) => ({
                value: script,
                label: t(`settings.dictation.chineseScript.options.${script}`),
              }))}
              onValueChange={(script) =>
                void report(
                  actions.update({ chineseScript: script === AS_TRANSCRIBED ? null : script }),
                )
              }
            />
          </Row>
        )}
      </Group>

      <div className="flex flex-col gap-2">
        <Group title={t("settings.groups.output")}>
          <Row
            key="output-timing"
            title={t("settings.dictation.output.title")}
            description={t("settings.dictation.output.description")}
          >
            <Choice<OutputTiming>
              label={t("settings.dictation.output.title")}
              value={outputTiming}
              options={outputTimings.map((timing) => ({
                value: timing,
                label: t(`settings.dictation.output.options.${timing}`),
                description: t(`settings.dictation.output.optionDescriptions.${timing}`),
              }))}
              onValueChange={(next) => void report(actions.update({ outputTiming: next }))}
            />
          </Row>
          <Row
            key="output-mode"
            title={t("settings.inserting.outputMode.title")}
            description={t("settings.inserting.outputMode.description")}
          >
            <Choice<OutputMode>
              label={t("settings.inserting.outputMode.title")}
              value={outputMode}
              options={OUTPUT_MODES.map((mode) => {
                const candidate = combineInsertMethod(mode, keepInClipboard);
                const option = insertMethodOptionState(candidate, state.capabilities);
                return {
                  value: mode,
                  label: t(`settings.inserting.outputMode.options.${mode}`),
                  description: option.copyUnavailable
                    ? t("settings.inserting.method.copyUnavailable")
                    : t(`settings.inserting.outputMode.optionDescriptions.${mode}`),
                  disabled: option.disabled,
                };
              })}
              onValueChange={(nextMode) => {
                const insertMethod = combineInsertMethod(nextMode, keepInClipboard);
                if (!canSelectInsertMethod(insertMethod, state.capabilities)) return;
                void report(actions.update({ insertMethod }));
              }}
            />
          </Row>
          {outputMode === "paste" && (
            <Row
              key="keep-in-clipboard"
              title={t("settings.inserting.keepInClipboard.title")}
              description={t("settings.inserting.keepInClipboard.description")}
            >
              <Switch
                aria-label={t("settings.inserting.keepInClipboard.title")}
                checked={keepInClipboard}
                onCheckedChange={(nextKeep) => {
                  const insertMethod = combineInsertMethod("paste", nextKeep);
                  void report(actions.update({ insertMethod }));
                }}
              />
            </Row>
          )}
          {showPasteShortcut && pasteShortcut && (
            <Row
              key="paste-shortcut"
              title={t("settings.inserting.pasteShortcut.title")}
              description={t("settings.inserting.pasteShortcut.description")}
            >
              <Choice<PasteShortcut>
                label={t("settings.inserting.pasteShortcut.title")}
                value={pasteShortcut}
                options={pasteShortcutOptions.map((shortcut) => ({
                  value: shortcut,
                  label: t(`settings.inserting.pasteShortcut.options.${shortcut}`),
                  description: t(`settings.inserting.pasteShortcut.optionDescriptions.${shortcut}`),
                }))}
                onValueChange={(next) => {
                  if (!canSelectPasteShortcut(next, state.capabilities)) return;
                  void report(actions.update({ pasteShortcut: next }));
                }}
              />
            </Row>
          )}
        </Group>
        {showClipboardNotice && (
          <p
            role="status"
            className="settings-external-note flex items-start gap-2 px-1 text-xs leading-[18px] text-muted-foreground"
          >
            <HugeiconsIcon
              icon={InformationCircleIcon}
              strokeWidth={1.6}
              className="mt-0.5 size-3.5 shrink-0"
            />
            <span>{t("settings.inserting.method.backgroundClipboardNotice")}</span>
          </p>
        )}
      </div>

      <Group title={t("settings.groups.textCleanup")}>
        <Row
          key="remove-fillers"
          title={t("settings.dictation.fillers.title")}
          description={t("settings.dictation.fillers.description")}
        >
          <Switch
            aria-label={t("settings.dictation.fillers.title")}
            checked={settings.removeFillers}
            onCheckedChange={(removeFillers) => void report(actions.update({ removeFillers }))}
          />
        </Row>
        {settings.removeFillers && (
          <Item
            key="custom-fillers"
            size="sm"
            className={cn(ROW, "flex-col items-stretch justify-center gap-2 py-3")}
          >
            <ItemContent className="gap-0.5">
              <ItemTitle className="font-normal">{t("settings.fillers.custom.title")}</ItemTitle>
              <ItemDescription className="text-[13px] leading-[18px]">
                {t("settings.fillers.custom.description")}
              </ItemDescription>
            </ItemContent>
            <Textarea
              aria-label={t("settings.fillers.custom.title")}
              placeholder={t("settings.fillers.custom.placeholder")}
              className="min-h-18 w-full resize-y text-[13px] leading-5"
              defaultValue={fillers}
              onBlur={(event) => {
                const words = [
                  ...new Set(
                    event.currentTarget.value
                      .split("\n")
                      .map((word) => word.trim())
                      .filter(Boolean),
                  ),
                ];
                saveBox(
                  event.currentTarget,
                  fillers,
                  words.join("\n"),
                  { customFillers: words.map((word) => ({ word })) },
                  actions.update,
                );
              }}
            />
          </Item>
        )}
        <Row
          key="vocabulary-learning"
          title={t("settings.learning.enabled.title")}
          description={t("settings.learning.enabled.description")}
        >
          <Switch
            aria-label={t("settings.learning.enabled.title")}
            checked={learningEnabled}
            onCheckedChange={(next) => void report(actions.update({ learningEnabled: next }))}
          />
        </Row>
      </Group>
    </>
  );
}
