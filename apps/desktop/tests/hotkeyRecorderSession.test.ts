import assert from "node:assert/strict";
import { test } from "node:test";
import { applyRecordedShortcut } from "../src/lib/hotkeyRecorder.ts";
import {
  activePresetId,
  availableShortcutPresets,
  collidesWithAnyShortcut,
  createShortcutRecordingSession,
  resolveShortcutRows,
  shortcutsCollide,
  specialShortcutPresets,
} from "../src/lib/hotkeyRecorderSession.ts";
import {
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
  type PlatformCapabilities,
} from "../src/lib/platformCapabilities.ts";
import type { PlatformInitialHotkeys } from "../src/lib/translation.ts";
import type { Hotkey } from "../src/services/dictation.ts";

const MACOS: PlatformCapabilities = {
  platform: "macos",
  conflictDetection: true,
  globeKey: true,
  requiredPermissions: ["microphone", "accessibility"],
  shortcutPermission: "accessibility",
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard"],
  systemSpeechAssets: true,
};

const WINDOWS: PlatformCapabilities = {
  platform: "windows",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: ["microphone"],
  shortcutPermission: null,
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

const LINUX_X11: PlatformCapabilities = {
  platform: "linux",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: [],
  shortcutPermission: null,
  shortcuts: FULL_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

const LINUX_WAYLAND: PlatformCapabilities = {
  platform: "linux",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: [],
  shortcutPermission: null,
  shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
  backgroundClipboard: true,
  pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"],
  systemSpeechAssets: false,
};

const MACOS_WEB_FALLBACK: PlatformCapabilities = {
  ...MACOS,
  shortcuts: { ...FULL_SHORTCUT_CAPABILITIES, nativeRecording: false },
};

test("omits direct preset choices when native recording is available and offers Globe presets only in web fallback", () => {
  for (const caps of [MACOS, WINDOWS, LINUX_X11, LINUX_WAYLAND]) {
    assert.deepEqual(specialShortcutPresets(caps), []);
  }

  const fallbackPresets = specialShortcutPresets(MACOS_WEB_FALLBACK);
  assert.deepEqual(
    fallbackPresets.map((preset) => preset.id),
    ["fn", "fn+left-shift", "fn+space"],
  );
  assert.deepEqual(fallbackPresets[1].shortcut, {
    modifiers: ["fn", "left-shift"],
    key: null,
  });
  assert.deepEqual(fallbackPresets[2].shortcut, {
    modifiers: ["fn"],
    key: "space",
  });

  assert.equal(activePresetId({ modifiers: ["fn"], key: null }, fallbackPresets), "fn");
  assert.equal(
    activePresetId({ modifiers: ["fn", "left-shift"], key: null }, fallbackPresets),
    "fn+left-shift",
  );
  assert.equal(
    activePresetId({ modifiers: ["left-shift", "fn"], key: null }, fallbackPresets),
    "fn+left-shift",
  );
  assert.equal(activePresetId({ modifiers: ["fn"], key: "space" }, fallbackPresets), "fn+space");
  assert.equal(
    activePresetId({ modifiers: ["mouse-side-back"], key: null }, fallbackPresets),
    null,
  );
  assert.equal(
    activePresetId({ modifiers: ["fn", "left-control"], key: null }, fallbackPresets),
    null,
  );
  assert.equal(activePresetId({ modifiers: ["fn"], key: "return" }, fallbackPresets), null);
  assert.equal(
    activePresetId({ modifiers: ["fn", "left-shift"], key: "space" }, fallbackPresets),
    null,
  );

  const chord: Hotkey = {
    id: "dictate",
    modifiers: ["left-control", "left-meta"],
    key: null,
    triggerMode: "hold-to-talk",
  };
  assert.deepEqual(applyRecordedShortcut(chord, fallbackPresets[0].shortcut, MACOS), {
    id: "dictate",
    modifiers: ["fn"],
    key: null,
    triggerMode: "hold-to-talk",
  });

  const doubleTapFn: Hotkey = {
    id: "dictate",
    modifiers: ["fn"],
    key: null,
    triggerMode: "double-tap-toggle",
  };
  assert.deepEqual(applyRecordedShortcut(doubleTapFn, fallbackPresets[1].shortcut, MACOS), {
    id: "dictate",
    modifiers: ["fn", "left-shift"],
    key: null,
    triggerMode: "toggle-on-press",
  });
  assert.deepEqual(applyRecordedShortcut(chord, fallbackPresets[1].shortcut, MACOS), {
    id: "dictate",
    modifiers: ["fn", "left-shift"],
    key: null,
    triggerMode: "hold-to-talk",
  });

  assert.deepEqual(applyRecordedShortcut(doubleTapFn, fallbackPresets[2].shortcut, MACOS), {
    id: "dictate",
    modifiers: ["fn"],
    key: "space",
    triggerMode: "toggle-on-press",
  });
});

test("availableShortcutPresets excludes presets that collide with the other two shortcuts", () => {
  const dictateFn: Hotkey = {
    id: "dictate",
    modifiers: ["fn"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  const translateFnShift: Hotkey = {
    id: "translate",
    modifiers: ["fn", "left-shift"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  const askFnSpace: Hotkey = {
    id: "ask",
    modifiers: ["fn"],
    key: "space",
    triggerMode: "toggle-on-press",
  };
  const translateCustom: Hotkey = {
    id: "translate",
    modifiers: ["left-alt"],
    key: "t",
    triggerMode: "toggle-on-press",
  };

  assert.deepEqual(
    availableShortcutPresets(MACOS_WEB_FALLBACK, [translateFnShift, askFnSpace]).map(
      (preset) => preset.id,
    ),
    ["fn"],
  );
  assert.deepEqual(
    availableShortcutPresets(MACOS_WEB_FALLBACK, [translateCustom, askFnSpace]).map(
      (preset) => preset.id,
    ),
    ["fn", "fn+left-shift"],
  );
  assert.deepEqual(
    availableShortcutPresets(MACOS_WEB_FALLBACK, [dictateFn, translateCustom]).map(
      (preset) => preset.id,
    ),
    ["fn+left-shift", "fn+space"],
  );
  assert.deepEqual(
    availableShortcutPresets(MACOS_WEB_FALLBACK, []).map((preset) => preset.id),
    ["fn", "fn+left-shift", "fn+space"],
  );

  for (const caps of [MACOS, WINDOWS, LINUX_X11, LINUX_WAYLAND]) {
    assert.deepEqual(availableShortcutPresets(caps, []), []);
  }
});

test("resolveShortcutRows returns dictate, translate, and ask in order with fallback and non-self peers", () => {
  const initialHotkeys: PlatformInitialHotkeys = {
    macos: [
      { id: "dictate", modifiers: ["fn"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["fn", "left-shift"],
        key: null,
        triggerMode: "hold-to-talk",
      },
      { id: "ask", modifiers: ["fn"], key: "space", triggerMode: "toggle-on-press" },
    ],
    windows: [
      { id: "dictate", modifiers: ["right-alt"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["right-alt", "right-shift"],
        key: null,
        triggerMode: "toggle-on-press",
      },
      { id: "ask", modifiers: ["right-alt"], key: "space", triggerMode: "toggle-on-press" },
    ],
    linux: [
      { id: "dictate", modifiers: ["right-control"], key: null, triggerMode: "toggle-on-press" },
      {
        id: "translate",
        modifiers: ["right-control", "right-shift"],
        key: null,
        triggerMode: "toggle-on-press",
      },
      { id: "ask", modifiers: ["right-control"], key: "space", triggerMode: "toggle-on-press" },
    ],
    linuxWayland: [
      {
        id: "dictate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
      {
        id: "translate",
        modifiers: ["left-control", "left-alt", "left-shift"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
      {
        id: "ask",
        modifiers: ["left-control", "left-alt"],
        key: "return",
        triggerMode: "toggle-on-press",
      },
    ],
  };

  const fullRows = resolveShortcutRows(initialHotkeys.macos, initialHotkeys, MACOS);
  assert.deepEqual(
    fullRows.map((row) => row.id),
    ["dictate", "translate", "ask"],
  );
  assert.deepEqual(
    fullRows[0].otherHotkeys.map((each) => each.id),
    ["translate", "ask"],
  );
  assert.deepEqual(
    fullRows[1].otherHotkeys.map((each) => each.id),
    ["dictate", "ask"],
  );
  assert.deepEqual(
    fullRows[2].otherHotkeys.map((each) => each.id),
    ["dictate", "translate"],
  );

  const partialRows = resolveShortcutRows([initialHotkeys.macos[0]], initialHotkeys, MACOS);
  assert.equal(partialRows[0].savedHotkey?.id, "dictate");
  assert.equal(partialRows[1].savedHotkey, null);
  assert.deepEqual(partialRows[1].hotkey, {
    id: "translate",
    modifiers: [],
    key: null,
    triggerMode: "hold-to-talk",
  });
  assert.deepEqual(
    partialRows[1].otherHotkeys.map((each) => each.id),
    ["dictate"],
  );
  assert.equal(partialRows[2].savedHotkey, null);
  assert.deepEqual(partialRows[2].hotkey, {
    id: "ask",
    modifiers: [],
    key: null,
    triggerMode: "toggle-on-press",
  });

  const translateOnly = resolveShortcutRows([initialHotkeys.windows[1]], initialHotkeys, WINDOWS);
  assert.equal(translateOnly[0].savedHotkey, null);
  assert.equal(translateOnly[0].hotkey.id, "dictate");
  assert.equal(translateOnly[1].savedHotkey?.id, "translate");
});

test("pauses global shortcuts during recording and resumes on commit, save error, cancel, and unmount", async () => {
  const log: string[] = [];
  const session = createShortcutRecordingSession({
    pauseShortcuts: async () => {
      log.push("pause");
    },
    resumeShortcuts: async () => {
      log.push("resume");
    },
  });

  await session.begin();
  await session.commit(async () => {
    log.push("save");
  });
  assert.deepEqual(log, ["pause", "save", "resume"]);

  log.length = 0;
  await session.begin();
  await assert.rejects(
    session.commit(async () => {
      log.push("save-fail");
      throw new Error("rejected");
    }),
    /rejected/,
  );
  assert.deepEqual(log, ["pause", "save-fail", "resume"]);

  log.length = 0;
  await session.begin();
  await session.cancel();
  await session.cancel();
  await session.begin();
  await session.dispose();
  assert.deepEqual(log, ["pause", "resume", "pause", "resume"]);
});

test("cancelling before an in-flight pause resolves still resumes once pause completes", async () => {
  const log: string[] = [];
  let releasePause!: () => void;
  const session = createShortcutRecordingSession({
    pauseShortcuts: () =>
      new Promise<void>((resolve) => {
        log.push("pause-start");
        releasePause = () => {
          log.push("pause-done");
          resolve();
        };
      }),
    resumeShortcuts: async () => {
      log.push("resume");
    },
  });

  const beginPromise = session.begin();
  await Promise.resolve();
  const cancelPromise = session.cancel();
  releasePause();
  await Promise.all([beginPromise, cancelPromise]);
  assert.deepEqual(log, ["pause-start", "pause-done", "resume"]);
});

test("session still invokes resume/stop after a failed begin so shortcuts never remain paused", async () => {
  const log: string[] = [];
  const errors: unknown[] = [];
  const session = createShortcutRecordingSession({
    pauseShortcuts: async () => {
      log.push("start-fail");
      throw new Error("permission denied");
    },
    resumeShortcuts: async () => {
      log.push("stop");
    },
    onBeginError: (error) => {
      errors.push(error);
    },
  });

  const started = await session.begin();
  assert.equal(started, false);
  assert.equal(errors.length, 1);
  await session.cancel();
  assert.deepEqual(log, ["start-fail", "stop"]);
});

test("detects shortcut collisions respecting modifier order and Wayland unsided modifiers", () => {
  const chordA = { modifiers: ["left-control", "left-alt"], key: "space" };
  const chordAReversed = { modifiers: ["left-alt", "left-control"], key: "Space" };
  const chordRight = { modifiers: ["right-control", "right-alt"], key: "space" };
  const chordShift = { modifiers: ["left-control", "left-alt", "left-shift"], key: "space" };

  assert.equal(shortcutsCollide(chordA, chordAReversed, MACOS), true);
  assert.equal(shortcutsCollide(chordA, chordRight, WINDOWS), false);
  assert.equal(shortcutsCollide(chordA, chordRight, LINUX_X11), false);
  assert.equal(shortcutsCollide(chordA, chordRight, LINUX_WAYLAND), true);
  assert.equal(shortcutsCollide(chordA, chordShift, LINUX_WAYLAND), false);
  assert.equal(
    shortcutsCollide({ modifiers: [], key: null }, { modifiers: [], key: null }, MACOS),
    false,
  );

  assert.equal(collidesWithAnyShortcut(chordRight, [chordA], LINUX_WAYLAND), true);
  assert.equal(collidesWithAnyShortcut(chordRight, [chordA], LINUX_X11), false);
});
