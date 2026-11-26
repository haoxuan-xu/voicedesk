import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { FolderOpenIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { CONFIRM_DESTRUCTIVE, MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useDictation } from "@/hooks/useDictation";
import {
  AUDIO_RETENTION_FOREVER,
  AUDIO_RETENTION_OFF,
  HISTORY_RETENTION_FOREVER,
  audioRetentionChoices,
  audioRetentionToChoice,
  choiceToAudioRetention,
  choiceToHistoryRetention,
  historyRetentionChoices,
  historyRetentionToChoice,
  needsDisableRetentionConfirmation,
  recordingsDirectoryFromModelsLocation,
  resolveAudioFormat,
  resolveAudioRetentionDays,
  resolveHistoryEnabled,
  resolveHistoryRetentionDays,
  revealFolderActionKey,
  type AudioRetentionOptionValue,
  type HistoryRetentionOptionValue,
  type RecordingAudioFormat,
} from "@/lib/audioRetention";
import { describeProblem } from "@/lib/problem";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { Row } from "./Row";

export function HistorySettings() {
  const { t } = useTranslation();
  const {
    state,
    actions,
    initialHistoryEnabled,
    initialHistoryRetentionDays,
    historyRetentionChoicesDays,
    initialAudioRetentionDays,
    audioRetentionChoicesDays,
    initialAudioFormat,
  } = useDictation();
  const [isConfirmingDisableRetention, setIsConfirmingDisableRetention] = useState(false);
  const [isConfirmingClearHistory, setIsConfirmingClearHistory] = useState(false);
  const { settings } = state;

  if (!settings) return null;

  const report = (promise: Promise<unknown>) =>
    promise.catch((error: unknown) => toast.error(describeProblem(error)));

  const historyEnabled = resolveHistoryEnabled(settings.historyEnabled, initialHistoryEnabled);
  const historyRetentionDays = resolveHistoryRetentionDays(
    settings.historyRetentionDays,
    initialHistoryRetentionDays,
  );
  const historyRetentionChoice = historyRetentionToChoice(historyRetentionDays);
  const historyRetentionOptions = historyRetentionChoices(
    historyRetentionChoicesDays,
    historyRetentionDays,
  );

  const retentionDays = resolveAudioRetentionDays(
    settings.audioRetentionDays,
    initialAudioRetentionDays,
  );
  const retentionChoice = audioRetentionToChoice(retentionDays);
  const retentionOptions = audioRetentionChoices(audioRetentionChoicesDays, retentionDays);
  const audioFormat = resolveAudioFormat(settings.audioFormat, initialAudioFormat);

  const labelForAudioRetention = (value: AudioRetentionOptionValue) => {
    if (value === AUDIO_RETENTION_OFF) return t("settings.dictation.audioRetention.off");
    if (value === AUDIO_RETENTION_FOREVER) return t("settings.dictation.audioRetention.forever");
    return t("settings.dictation.audioRetention.days", { count: Number(value) });
  };

  const labelForHistoryRetention = (value: HistoryRetentionOptionValue) => {
    if (value === HISTORY_RETENTION_FOREVER) return t("settings.history.retention.forever");
    if (value === "365") return t("settings.history.retention.oneYear");
    return t("settings.history.retention.days", { count: Number(value) });
  };

  const recordingsDir = recordingsDirectoryFromModelsLocation(state.modelsLocation);
  const revealKey = revealFolderActionKey(state.capabilities.platform);

  return (
    <>
      <Group
        title={t("settings.groups.history")}
        action={
          <Button
            variant="outline"
            size="xs"
            title={recordingsDir ?? t("settings.history.recordingsFolder.defaultDescription")}
            className="h-7 gap-1.5 px-2.5 text-[12px]"
            onClick={() => void report(actions.openRecordingsFolder())}
          >
            <HugeiconsIcon icon={FolderOpenIcon} strokeWidth={1.6} className="size-3.5" />
            {t(`settings.history.recordingsFolder.reveal.${revealKey}`)}
          </Button>
        }
      >
        <Row
          key="history:enabled"
          title={t("settings.history.enabled.title")}
          description={t("settings.history.enabled.description")}
        >
          <Switch
            aria-label={t("settings.history.enabled.title")}
            checked={historyEnabled}
            onCheckedChange={(checked) => void report(actions.update({ historyEnabled: checked }))}
          />
        </Row>
        {historyEnabled && (
          <Row
            key="history:text-retention"
            title={t("settings.history.retention.title")}
            description={t("settings.history.retention.description")}
          >
            <Choice<HistoryRetentionOptionValue>
              label={t("settings.history.retention.title")}
              value={historyRetentionChoice}
              options={historyRetentionOptions.map((value) => ({
                value,
                label: labelForHistoryRetention(value),
              }))}
              onValueChange={(value) => {
                const nextDays = choiceToHistoryRetention(value, initialHistoryRetentionDays);
                void report(actions.update({ historyRetentionDays: nextDays }));
              }}
            />
          </Row>
        )}
        {historyEnabled && (
          <Row
            key="history:audio-retention"
            title={t("settings.dictation.audioRetention.title")}
            description={t("settings.dictation.audioRetention.description")}
          >
            <Choice<AudioRetentionOptionValue>
              label={t("settings.dictation.audioRetention.title")}
              value={retentionChoice}
              options={retentionOptions.map((value) => ({
                value,
                label: labelForAudioRetention(value),
              }))}
              onValueChange={(value) => {
                const nextDays = choiceToAudioRetention(value);
                if (needsDisableRetentionConfirmation(retentionDays, nextDays)) {
                  setIsConfirmingDisableRetention(true);
                  return;
                }
                void report(actions.update({ audioRetentionDays: nextDays }));
              }}
            />
          </Row>
        )}
        {historyEnabled && retentionDays !== 0 && (
          <Row
            key="history:export-format"
            title={t("settings.dictation.audioExportFormat.title")}
            description={t("settings.dictation.audioExportFormat.description")}
          >
            <Choice<RecordingAudioFormat>
              label={t("settings.dictation.audioExportFormat.title")}
              value={audioFormat}
              options={[
                {
                  value: "wav-pcm16",
                  label: t("settings.dictation.audioExportFormat.options.wav"),
                  description: t("settings.dictation.audioExportFormat.optionDescriptions.wav"),
                },
                {
                  value: "mp3",
                  label: t("settings.dictation.audioExportFormat.options.mp3"),
                  description: t("settings.dictation.audioExportFormat.optionDescriptions.mp3"),
                },
              ]}
              onValueChange={(value) => void report(actions.update({ audioFormat: value }))}
            />
          </Row>
        )}
        <Row
          key="history:clear"
          title={t("settings.history.clear.title")}
          description={t("settings.history.clear.description")}
        >
          <Button
            variant="outline"
            size="sm"
            className="text-destructive hover:text-destructive"
            onClick={() => setIsConfirmingClearHistory(true)}
          >
            {t("settings.history.clear.action")}
          </Button>
        </Row>
      </Group>

      <MessageDialog
        open={isConfirmingDisableRetention}
        onDismiss={() => setIsConfirmingDisableRetention(false)}
        title={t("settings.dictation.audioRetention.disableConfirm.title")}
        description={t("settings.dictation.audioRetention.disableConfirm.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingDisableRetention(false)}>
              {t("settings.dictation.audioRetention.disableConfirm.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                setIsConfirmingDisableRetention(false);
                void report(actions.update({ audioRetentionDays: 0 }));
              }}
            >
              {t("settings.dictation.audioRetention.disableConfirm.confirm")}
            </Button>
          </>
        }
      />

      <MessageDialog
        open={isConfirmingClearHistory}
        onDismiss={() => setIsConfirmingClearHistory(false)}
        title={t("settings.history.clear.confirmTitle")}
        description={t("settings.history.clear.confirmDescription")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingClearHistory(false)}>
              {t("settings.history.clear.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                setIsConfirmingClearHistory(false);
                void report(
                  actions
                    .clearHistory()
                    .then(() => toast.success(t("settings.history.clear.cleared"))),
                );
              }}
            >
              {t("settings.history.clear.confirm")}
            </Button>
          </>
        }
      />
    </>
  );
}
