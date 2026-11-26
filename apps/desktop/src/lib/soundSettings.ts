export const DEFAULT_SOUND_DEVICE = "default";

export type SoundOutputDevice = {
  id: string;
  name: string;
  isDefault: boolean;
};

export type SoundSettingsSlice = {
  muteOtherAudioWhileRecording?: boolean | null;
  soundCueEnabled?: boolean | null;
  outputDevice?: string | null;
  soundCueVolume?: number | null;
};

export type SoundSettingsDefaults = {
  muteOtherAudioWhileRecording: boolean;
  soundCueEnabled: boolean;
  soundCueVolume: number;
};

export type ResolvedSoundSettings = {
  muteOtherAudioWhileRecording: boolean;
  soundCueEnabled: boolean;
  outputDevice: string | null;
  soundCueVolume: number;
};

export function clampSoundCueVolume(volume: number): number {
  if (!Number.isFinite(volume)) return 0;
  return Math.max(0, Math.min(100, Math.round(volume)));
}

export function resolveSoundSettings(
  settings: SoundSettingsSlice,
  defaults: SoundSettingsDefaults,
): ResolvedSoundSettings {
  const outputDevice =
    typeof settings.outputDevice === "string" && settings.outputDevice.trim().length > 0
      ? settings.outputDevice
      : null;
  const rawVolume =
    typeof settings.soundCueVolume === "number" && Number.isFinite(settings.soundCueVolume)
      ? settings.soundCueVolume
      : defaults.soundCueVolume;
  return {
    muteOtherAudioWhileRecording:
      typeof settings.muteOtherAudioWhileRecording === "boolean"
        ? settings.muteOtherAudioWhileRecording
        : defaults.muteOtherAudioWhileRecording,
    soundCueEnabled:
      typeof settings.soundCueEnabled === "boolean"
        ? settings.soundCueEnabled
        : defaults.soundCueEnabled,
    outputDevice,
    soundCueVolume: clampSoundCueVolume(rawVolume),
  };
}

export function buildOutputDeviceOptions(
  devices: readonly SoundOutputDevice[],
  selectedDeviceId: string | null,
  labels: { system: string; disconnected: string },
): { value: string; label: string }[] {
  const options: { value: string; label: string }[] = [
    {
      value: DEFAULT_SOUND_DEVICE,
      label: labels.system,
    },
    ...devices.map((device) => ({
      value: device.id,
      label: device.name,
    })),
  ];
  if (selectedDeviceId && !devices.some((device) => device.id === selectedDeviceId)) {
    options.push({
      value: selectedDeviceId,
      label: labels.disconnected,
    });
  }
  return options;
}
