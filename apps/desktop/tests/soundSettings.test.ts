import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  DEFAULT_SOUND_DEVICE,
  buildOutputDeviceOptions,
  clampSoundCueVolume,
  resolveSoundSettings,
} from "../src/lib/soundSettings.ts";

function readJson(relativePath: string): Record<string, unknown> {
  return JSON.parse(readFileSync(new URL(relativePath, import.meta.url), "utf8")) as Record<
    string,
    unknown
  >;
}

test("product.conf.json declares valid initial sound settings", () => {
  const product = readJson("../../../product.conf.json") as {
    dictation: {
      initialSettings: {
        muteOtherAudioWhileRecording: unknown;
        soundCueEnabled: unknown;
        soundCueVolume: unknown;
      };
    };
  };
  const initial = product.dictation.initialSettings;
  assert.equal(typeof initial.muteOtherAudioWhileRecording, "boolean");
  assert.equal(typeof initial.soundCueEnabled, "boolean");
  assert.equal(typeof initial.soundCueVolume, "number");
  assert.ok(
    (initial.soundCueVolume as number) >= 0 && (initial.soundCueVolume as number) <= 100,
    "initial soundCueVolume must be within 0..=100",
  );
});

test("resolveSoundSettings reads persisted values, falls back to defaults, and clamps volume", () => {
  const defaults = {
    muteOtherAudioWhileRecording: false,
    soundCueEnabled: true,
    soundCueVolume: 70,
  };

  assert.deepEqual(resolveSoundSettings({}, defaults), {
    muteOtherAudioWhileRecording: false,
    soundCueEnabled: true,
    outputDevice: null,
    soundCueVolume: 70,
  });

  assert.deepEqual(
    resolveSoundSettings(
      {
        muteOtherAudioWhileRecording: true,
        soundCueEnabled: false,
        outputDevice: "usb-headset-1",
        soundCueVolume: 42,
      },
      defaults,
    ),
    {
      muteOtherAudioWhileRecording: true,
      soundCueEnabled: false,
      outputDevice: "usb-headset-1",
      soundCueVolume: 42,
    },
  );

  assert.deepEqual(
    resolveSoundSettings(
      {
        muteOtherAudioWhileRecording: null,
        soundCueEnabled: null,
        outputDevice: "   ",
        soundCueVolume: 140,
      },
      defaults,
    ),
    {
      muteOtherAudioWhileRecording: false,
      soundCueEnabled: true,
      outputDevice: null,
      soundCueVolume: 100,
    },
  );
  assert.equal(clampSoundCueVolume(-15), 0);
  assert.equal(clampSoundCueVolume(Number.NaN), 0);
  assert.equal(clampSoundCueVolume(64.6), 65);
});

test("buildOutputDeviceOptions preserves verbatim system names and appends disconnected fallback", () => {
  const devices = [
    { id: "dev-1", name: "MacBook Pro Speakers", isDefault: true },
    { id: "dev-2", name: "USB-C DAC (24-bit / 96kHz)", isDefault: false },
  ];
  const labels = {
    system: "System default",
    disconnected: "Disconnected output device",
  };

  assert.deepEqual(buildOutputDeviceOptions(devices, null, labels), [
    { value: DEFAULT_SOUND_DEVICE, label: "System default" },
    { value: "dev-1", label: "MacBook Pro Speakers" },
    { value: "dev-2", label: "USB-C DAC (24-bit / 96kHz)" },
  ]);

  assert.deepEqual(buildOutputDeviceOptions(devices, "dev-2", labels), [
    { value: DEFAULT_SOUND_DEVICE, label: "System default" },
    { value: "dev-1", label: "MacBook Pro Speakers" },
    { value: "dev-2", label: "USB-C DAC (24-bit / 96kHz)" },
  ]);

  assert.deepEqual(buildOutputDeviceOptions(devices, "removed-bluetooth-id", labels), [
    { value: DEFAULT_SOUND_DEVICE, label: "System default" },
    { value: "dev-1", label: "MacBook Pro Speakers" },
    { value: "dev-2", label: "USB-C DAC (24-bit / 96kHz)" },
    { value: "removed-bluetooth-id", label: "Disconnected output device" },
  ]);
});

test("Recording.tsx wires all four sound controls to persisted backend settings without preview placeholders", () => {
  const source = readFileSync(
    new URL("../src/components/settings/Recording.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(source.includes("DEFAULT_CUE_VOLUME"), false);
  assert.equal(source.includes("UI-only preview"), false);
  assert.equal(source.includes("muteOtherAudioWhileRecording"), true);
  assert.equal(source.includes("soundCueEnabled"), true);
  assert.equal(source.includes("outputDevice"), true);
  assert.equal(source.includes("soundCueVolume"), true);
  assert.equal(source.includes("refreshOutputDevices"), true);
  assert.equal(source.includes("previewSoundCue"), true);
  assert.equal(source.includes("{displayedVolume}%"), true);
});

test("every locale dictionary defines all sound settings keys including disconnected output device", () => {
  for (const code of ["en", "zh-CN", "zh-TW"]) {
    const locale = readJson(`../src/i18n/locales/${code}.json`) as {
      settings: {
        sound: {
          muteWhileRecording: { title: string; description: string };
          cue: { title: string; description: string };
          outputDevice: {
            title: string;
            description: string;
            system: string;
            disconnected: string;
          };
          volume: { title: string; description: string };
        };
      };
    };
    const { sound } = locale.settings;
    assert.ok(sound.muteWhileRecording.title.trim().length > 0, code);
    assert.ok(sound.cue.title.trim().length > 0, code);
    assert.ok(sound.outputDevice.system.trim().length > 0, code);
    assert.ok(sound.outputDevice.disconnected.trim().length > 0, code);
    assert.ok(sound.volume.title.trim().length > 0, code);
  }
});
