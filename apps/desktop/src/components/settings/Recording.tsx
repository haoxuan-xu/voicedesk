import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Slider } from "@/components/ui/slider";
import { Switch } from "@/components/ui/switch";
import { useDictation } from "@/hooks/useDictation";
import { describeProblem } from "@/lib/problem";
import {
  DEFAULT_SOUND_DEVICE,
  buildOutputDeviceOptions,
  clampSoundCueVolume,
  resolveSoundSettings,
} from "@/lib/soundSettings";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { Row } from "./Row";

export function Recording() {
  const { t } = useTranslation();
  const {
    state,
    actions,
    initialMuteOtherAudioWhileRecording,
    initialSoundCueEnabled,
    initialSoundCueVolume,
  } = useDictation();
  const { settings } = state;

  const [draggingVolume, setDraggingVolume] = useState<number | null>(null);

  useEffect(() => {
    actions.refreshMicrophones().catch(console.error);
    actions.refreshOutputDevices().catch(console.error);
  }, [actions]);

  if (!settings) return null;

  const sound = resolveSoundSettings(settings, {
    muteOtherAudioWhileRecording: initialMuteOtherAudioWhileRecording,
    soundCueEnabled: initialSoundCueEnabled,
    soundCueVolume: initialSoundCueVolume,
  });
  const displayedVolume = draggingVolume ?? sound.soundCueVolume;
  const outputOptions = buildOutputDeviceOptions(state.outputDevices, sound.outputDevice, {
    system: t("settings.sound.outputDevice.system"),
    disconnected: t("settings.sound.outputDevice.disconnected"),
  });

  const report = (promise: Promise<unknown>) =>
    promise.catch((error: unknown) => toast.error(describeProblem(error)));

  const previewCue = (device: string | null, volume: number) => {
    if (volume <= 0) return;
    void report(actions.previewSoundCue(device, volume));
  };

  return (
    <Group title={t("settings.groups.sound")}>
      <Row
        key="sound:microphone"
        title={t("settings.dictation.microphone.title")}
        description={t("settings.dictation.microphone.description")}
      >
        <Choice
          label={t("settings.dictation.microphone.title")}
          value={settings.microphone ?? DEFAULT_SOUND_DEVICE}
          options={[
            {
              value: DEFAULT_SOUND_DEVICE,
              label: t("settings.dictation.microphone.system"),
            },
            ...state.microphones.map((microphone) => ({
              value: microphone.id,
              label: microphone.name,
            })),
            ...(settings.microphone &&
            !state.microphones.some((microphone) => microphone.id === settings.microphone)
              ? [
                  {
                    value: settings.microphone,
                    label: t("settings.dictation.microphone.disconnected"),
                  },
                ]
              : []),
          ]}
          onValueChange={(microphone) =>
            void report(
              actions.update({
                microphone: microphone === DEFAULT_SOUND_DEVICE ? null : microphone,
              }),
            )
          }
        />
      </Row>
      <Row
        key="sound:mute"
        title={t("settings.sound.muteWhileRecording.title")}
        description={t("settings.sound.muteWhileRecording.description")}
      >
        <Switch
          aria-label={t("settings.sound.muteWhileRecording.title")}
          checked={sound.muteOtherAudioWhileRecording}
          onCheckedChange={(checked) =>
            void report(actions.update({ muteOtherAudioWhileRecording: checked }))
          }
        />
      </Row>
      <Row
        key="sound:cue"
        title={t("settings.sound.cue.title")}
        description={t("settings.sound.cue.description")}
      >
        <Switch
          aria-label={t("settings.sound.cue.title")}
          checked={sound.soundCueEnabled}
          onCheckedChange={(checked) => void report(actions.update({ soundCueEnabled: checked }))}
        />
      </Row>
      {sound.soundCueEnabled && (
        <Row
          key="sound:output-device"
          title={t("settings.sound.outputDevice.title")}
          description={t("settings.sound.outputDevice.description")}
        >
          <Choice
            label={t("settings.sound.outputDevice.title")}
            value={sound.outputDevice ?? DEFAULT_SOUND_DEVICE}
            options={outputOptions}
            onValueChange={(device) => {
              const nextDevice = device === DEFAULT_SOUND_DEVICE ? null : device;
              void report(
                actions.update({ outputDevice: nextDevice }).then(() => {
                  previewCue(nextDevice, sound.soundCueVolume);
                }),
              );
            }}
          />
        </Row>
      )}
      {sound.soundCueEnabled && (
        <Row
          key="sound:volume"
          title={t("settings.sound.volume.title")}
          description={t("settings.sound.volume.description")}
        >
          <div className="flex items-center gap-3">
            <div className="w-32 shrink-0">
              <Slider
                aria-label={t("settings.sound.volume.title")}
                className="settings-volume-slider w-full"
                min={0}
                max={100}
                step={1}
                value={[displayedVolume]}
                onValueChange={(next) => {
                  const value = Array.isArray(next) ? next[0] : next;
                  if (typeof value === "number") setDraggingVolume(clampSoundCueVolume(value));
                }}
                onValueCommitted={(next) => {
                  const value = Array.isArray(next) ? next[0] : next;
                  setDraggingVolume(null);
                  if (typeof value !== "number") return;
                  const committed = clampSoundCueVolume(value);
                  void report(
                    actions.update({ soundCueVolume: committed }).then(() => {
                      previewCue(sound.outputDevice, committed);
                    }),
                  );
                }}
              />
            </div>
            <span className="w-9 text-right text-[13px] text-muted-foreground tabular-nums">
              {displayedVolume}%
            </span>
          </div>
        </Row>
      )}
    </Group>
  );
}
