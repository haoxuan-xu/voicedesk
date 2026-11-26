import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useDictation } from "@/hooks/useDictation";
import { defaultShortcutForAction, resolveShortcutRows } from "@/lib/hotkeyRecorderSession";
import { availableTriggerModes, canSelectTriggerMode } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import { upsertHotkey } from "@/lib/translation";
import type { TriggerMode } from "@/services/dictation";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { LlmRoleModelControl } from "./LlmRoleModelControl";
import { Row } from "./Row";

export function AskSection({ onConfigureModels }: { onConfigureModels?: () => void }) {
  const { t } = useTranslation();
  const { state, actions, triggerModes, initialHotkeys } = useDictation();
  const { settings } = state;

  if (!settings) return null;

  const report = (promise: Promise<unknown>) =>
    promise.catch((error: unknown) => toast.error(describeProblem(error)));

  const askShortcut = resolveShortcutRows(
    settings.hotkeys,
    initialHotkeys,
    state.capabilities,
  ).find((row) => row.id === "ask");
  const askTriggerModes = askShortcut
    ? availableTriggerModes(triggerModes, askShortcut.hotkey, state.capabilities)
    : [];

  return (
    <Group title={t("settings.groups.ask")}>
      {askShortcut && (
        <Row
          key="ask:hotkey"
          title={t("settings.ask.shortcut.title")}
          description={t("settings.ask.shortcut.description")}
        >
          <HotkeyRecorder
            actionLabel={t("settings.shortcuts.actions.ask")}
            hotkey={askShortcut.hotkey}
            defaultShortcut={defaultShortcutForAction("ask", initialHotkeys, state.capabilities)}
            otherHotkeys={askShortcut.otherHotkeys}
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
      {askShortcut?.savedHotkey && (
        <Row
          key="ask:trigger-mode"
          title={t("settings.dictation.shortcut.behaviorRow.title")}
          description={t("settings.dictation.shortcut.behaviorRow.description")}
        >
          <Choice<TriggerMode>
            label={t("settings.shortcuts.triggerModeLabel", {
              action: t("settings.shortcuts.actions.ask"),
            })}
            value={askShortcut.savedHotkey.triggerMode}
            options={askTriggerModes.map((mode) => ({
              value: mode,
              label: t(`settings.shortcuts.modeLabels.${mode}`),
              description: t(`settings.dictation.shortcut.modes.${mode}`),
            }))}
            onValueChange={(triggerMode) => {
              const current = askShortcut.savedHotkey;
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
        key="ask:model"
        title={t("settings.ask.model.title")}
        description={t("settings.ask.model.description")}
      >
        <LlmRoleModelControl
          capability="ask"
          label={t("settings.ask.model.title")}
          models={state.llmModels}
          loaded={state.llmModelsLoaded}
          selectedId={settings.askLlmModel}
          onSelect={(askLlmModel) => void report(actions.update({ askLlmModel }))}
          onConfigureModels={onConfigureModels}
        />
      </Row>
    </Group>
  );
}
