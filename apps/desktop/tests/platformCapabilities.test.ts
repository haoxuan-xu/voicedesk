import assert from "node:assert/strict";
import { test } from "node:test";
import {
  EMPTY_PLATFORM_CAPABILITIES,
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
  ONBOARDING_STEPS,
  availableTriggerModes,
  canRetryPortalPermission,
  canSelectInsertMethod,
  canSelectTriggerMode,
  distinguishesModifierSides,
  insertMethodOptionState,
  isModifierName,
  mainKeyTranslation,
  modifierKeyTranslation,
  onboardingPermissionCopyKeys,
  onboardingPermissionPluralForm,
  onboardingSteps,
  resolveTriggerModeForHotkey,
  shortcutsStoppedPermission,
  showsBackgroundClipboardNotice,
  showsConflictNoticeSetting,
  showsGlobeEmojiHint,
  showsGlobeIcon,
  showsShortcutLimitationNotice,
  supportsBackgroundClipboard,
  supportsDoubleTapShortcut,
  supportsEscapeCancel,
  supportsMouseSideButtonShortcut,
  supportsNativeShortcutRecording,
  supportsStandaloneModifierShortcut,
  supportsSystemSpeechAssets,
  type PlatformCapabilities,
} from "../src/lib/platformCapabilities.ts";
import type { InsertMethod, TriggerMode } from "../src/services/dictation.ts";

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

const LINUX_WAYLAND_WITH_CLIPBOARD: PlatformCapabilities = {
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

const LINUX_WAYLAND_NO_CLIPBOARD: PlatformCapabilities = {
  ...LINUX_WAYLAND_WITH_CLIPBOARD,
  backgroundClipboard: false,
};

const ALL_TRIGGER_MODES: readonly TriggerMode[] = [
  "toggle-on-press",
  "hold-to-talk",
  "double-tap-toggle",
];

const ALL_INSERT_METHODS: readonly InsertMethod[] = [
  "paste-with-clipboard-restore",
  "paste-keeping-text",
  "simulated-typing",
  "copy-only",
];

test("hides shortcut conflict alert setting unless conflict detection is supported", () => {
  assert.equal(showsConflictNoticeSetting(MACOS), true);
  assert.equal(showsConflictNoticeSetting(WINDOWS), false);
  assert.equal(showsConflictNoticeSetting(LINUX_X11), false);
  assert.equal(showsConflictNoticeSetting(LINUX_WAYLAND_NO_CLIPBOARD), false);
  assert.equal(showsConflictNoticeSetting(EMPTY_PLATFORM_CAPABILITIES), false);
});

test("gates system speech asset management strictly on the systemSpeechAssets capability", () => {
  assert.equal(supportsSystemSpeechAssets(MACOS), true);
  assert.equal(supportsSystemSpeechAssets(WINDOWS), false);
  assert.equal(supportsSystemSpeechAssets(LINUX_X11), false);
  assert.equal(supportsSystemSpeechAssets(LINUX_WAYLAND_NO_CLIPBOARD), false);
  assert.equal(supportsSystemSpeechAssets(EMPTY_PLATFORM_CAPABILITIES), false);
});

test("resolves the shortcut settings button permission per platform capability", () => {
  assert.equal(shortcutsStoppedPermission(MACOS), "accessibility");
  assert.equal(shortcutsStoppedPermission(WINDOWS), null);
  assert.equal(shortcutsStoppedPermission(LINUX_X11), null);
  assert.equal(shortcutsStoppedPermission(LINUX_WAYLAND_NO_CLIPBOARD), null);

  const customShortcutPermission: PlatformCapabilities = {
    ...LINUX_X11,
    requiredPermissions: ["inputMonitoring"],
    shortcutPermission: "inputMonitoring",
  };
  assert.equal(shortcutsStoppedPermission(customShortcutPermission), "inputMonitoring");
});

test("skips the onboarding permissions step only when no permissions are required", () => {
  assert.deepEqual(onboardingSteps(MACOS), ONBOARDING_STEPS);
  assert.deepEqual(onboardingSteps(WINDOWS), ONBOARDING_STEPS);
  assert.deepEqual(onboardingSteps(LINUX_X11), ["language", "shortcut", "model", "try", "done"]);
  assert.deepEqual(onboardingSteps(LINUX_WAYLAND_NO_CLIPBOARD), [
    "language",
    "shortcut",
    "model",
    "try",
    "done",
  ]);
  assert.deepEqual(onboardingSteps(EMPTY_PLATFORM_CAPABILITIES), [
    "language",
    "shortcut",
    "model",
    "try",
    "done",
  ]);
});

test("selects singular and plural onboarding permission copy by permission count", () => {
  assert.equal(onboardingPermissionPluralForm(1), "one");
  assert.equal(onboardingPermissionPluralForm(2), "other");
  assert.equal(onboardingPermissionPluralForm(3), "other");

  const windowsCopy = onboardingPermissionCopyKeys(WINDOWS.requiredPermissions.length);
  assert.deepEqual(windowsCopy, {
    title: "onboarding.permissions.title_one",
    description: "onboarding.permissions.description_one",
    group: "onboarding.permissions.group_one",
    missing: "onboarding.permissions.missing_one",
  });

  const macosCopy = onboardingPermissionCopyKeys(MACOS.requiredPermissions.length);
  assert.deepEqual(macosCopy, {
    title: "onboarding.permissions.title_other",
    description: "onboarding.permissions.description_other",
    group: "onboarding.permissions.group_other",
    missing: "onboarding.permissions.missing_other",
  });
});

test("gates Globe icon and Fn + E emoji hint on the globeKey capability", () => {
  const standaloneFn = { modifiers: ["fn"], key: null };
  const fnCombo = { modifiers: ["fn"], key: "space" };
  const rightCtrl = { modifiers: ["right-control"], key: null };

  assert.equal(showsGlobeIcon("fn", MACOS), true);
  assert.equal(showsGlobeIcon("left-meta", MACOS), false);
  assert.equal(showsGlobeIcon("fn", WINDOWS), false);
  assert.equal(showsGlobeIcon("fn", LINUX_X11), false);

  assert.equal(showsGlobeEmojiHint(standaloneFn, MACOS), true);
  assert.equal(showsGlobeEmojiHint(fnCombo, MACOS), false);
  assert.equal(showsGlobeEmojiHint(rightCtrl, MACOS), false);
  assert.equal(showsGlobeEmojiHint(standaloneFn, WINDOWS), false);
  assert.equal(showsGlobeEmojiHint(standaloneFn, LINUX_X11), false);
});

test("filters trigger modes and exposes shortcut limitation flags by session capabilities", () => {
  const loneModifier = { key: null, modifiers: ["right-control"] };
  const modifierChord = { key: null, modifiers: ["left-control", "left-meta"] };
  const capsLock = { key: null, modifiers: ["caps-lock"] };
  const mouseSide = { key: null, modifiers: ["mouse-side-back"] };
  const chord = { key: "space", modifiers: ["left-control"] };

  for (const full of [MACOS, WINDOWS, LINUX_X11]) {
    assert.equal(supportsEscapeCancel(full), true);
    assert.equal(supportsStandaloneModifierShortcut(full), true);
    assert.equal(supportsDoubleTapShortcut(full), true);
    assert.equal(supportsMouseSideButtonShortcut(full), true);
    assert.equal(distinguishesModifierSides(full), true);
    assert.equal(supportsNativeShortcutRecording(full), true);
    assert.equal(showsShortcutLimitationNotice(full), false);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, loneModifier, full), [
      "toggle-on-press",
      "hold-to-talk",
      "double-tap-toggle",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, modifierChord, full), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, chord, full), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, capsLock, full), [
      "toggle-on-press",
      "double-tap-toggle",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, mouseSide, full), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.equal(canSelectTriggerMode("double-tap-toggle", loneModifier, full), true);
    assert.equal(canSelectTriggerMode("double-tap-toggle", modifierChord, full), false);
    assert.equal(canSelectTriggerMode("double-tap-toggle", chord, full), false);
    assert.equal(canSelectTriggerMode("hold-to-talk", capsLock, full), false);
    assert.equal(
      resolveTriggerModeForHotkey("double-tap-toggle", modifierChord, full),
      "toggle-on-press",
    );
    assert.equal(resolveTriggerModeForHotkey("hold-to-talk", modifierChord, full), "hold-to-talk");
    assert.equal(resolveTriggerModeForHotkey("hold-to-talk", capsLock, full), "toggle-on-press");
  }

  for (const wayland of [LINUX_WAYLAND_WITH_CLIPBOARD, LINUX_WAYLAND_NO_CLIPBOARD]) {
    assert.equal(supportsEscapeCancel(wayland), false);
    assert.equal(supportsStandaloneModifierShortcut(wayland), false);
    assert.equal(supportsDoubleTapShortcut(wayland), false);
    assert.equal(supportsMouseSideButtonShortcut(wayland), false);
    assert.equal(distinguishesModifierSides(wayland), false);
    assert.equal(supportsNativeShortcutRecording(wayland), false);
    assert.equal(showsShortcutLimitationNotice(wayland), true);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, loneModifier, wayland), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, modifierChord, wayland), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.deepEqual(availableTriggerModes(ALL_TRIGGER_MODES, chord, wayland), [
      "toggle-on-press",
      "hold-to-talk",
    ]);
    assert.equal(canSelectTriggerMode("double-tap-toggle", loneModifier, wayland), false);
    assert.equal(canSelectTriggerMode("toggle-on-press", chord, wayland), true);
    assert.equal(canSelectTriggerMode("hold-to-talk", chord, wayland), true);
  }
});

test("gates copy-only insertion and clipboard notices on backgroundClipboard capability", () => {
  for (const supported of [MACOS, WINDOWS, LINUX_X11, LINUX_WAYLAND_WITH_CLIPBOARD]) {
    assert.equal(supportsBackgroundClipboard(supported), true);
    for (const method of ALL_INSERT_METHODS) {
      assert.equal(canSelectInsertMethod(method, supported), true);
      assert.deepEqual(insertMethodOptionState(method, supported), {
        disabled: false,
        copyUnavailable: false,
      });
      assert.equal(showsBackgroundClipboardNotice(method, supported), false);
    }
  }

  assert.equal(supportsBackgroundClipboard(LINUX_WAYLAND_NO_CLIPBOARD), false);
  assert.equal(canSelectInsertMethod("copy-only", LINUX_WAYLAND_NO_CLIPBOARD), false);
  assert.deepEqual(insertMethodOptionState("copy-only", LINUX_WAYLAND_NO_CLIPBOARD), {
    disabled: true,
    copyUnavailable: true,
  });
  assert.equal(canSelectInsertMethod("simulated-typing", LINUX_WAYLAND_NO_CLIPBOARD), true);
  assert.equal(
    canSelectInsertMethod("paste-with-clipboard-restore", LINUX_WAYLAND_NO_CLIPBOARD),
    true,
  );
  assert.equal(
    showsBackgroundClipboardNotice("paste-with-clipboard-restore", LINUX_WAYLAND_NO_CLIPBOARD),
    true,
  );
  assert.equal(
    showsBackgroundClipboardNotice("paste-keeping-text", LINUX_WAYLAND_NO_CLIPBOARD),
    true,
  );
  assert.equal(
    showsBackgroundClipboardNotice("simulated-typing", LINUX_WAYLAND_NO_CLIPBOARD),
    false,
  );
});

test("marks only portalGlobalShortcuts denials as retryable from the error toast", () => {
  assert.equal(canRetryPortalPermission("portalGlobalShortcuts"), true);
  assert.equal(canRetryPortalPermission("portalRemoteInput"), false);
  assert.equal(canRetryPortalPermission("accessibility"), false);
  assert.equal(canRetryPortalPermission(null), false);
});

test("resolves Meta, unsided Wayland modifiers, and named main keys", () => {
  assert.equal(isModifierName("left-meta"), true);
  assert.equal(isModifierName("unknown-key"), false);

  assert.equal(modifierKeyTranslation("left-meta", MACOS), "settings.dictation.keys.left-meta");
  assert.equal(modifierKeyTranslation("right-meta", MACOS), "settings.dictation.keys.right-meta");
  assert.equal(
    modifierKeyTranslation("left-meta", WINDOWS),
    "settings.dictation.keysByName.left-meta",
  );
  assert.equal(
    modifierKeyTranslation("right-meta", WINDOWS),
    "settings.dictation.keysByName.right-meta",
  );
  assert.equal(
    modifierKeyTranslation("left-meta", LINUX_X11),
    "settings.dictation.keysOnLinux.left-meta",
  );
  assert.equal(
    modifierKeyTranslation("right-meta", LINUX_X11),
    "settings.dictation.keysOnLinux.right-meta",
  );
  assert.equal(
    modifierKeyTranslation("right-control", LINUX_X11),
    "settings.dictation.keysByName.right-control",
  );
  assert.equal(
    modifierKeyTranslation("left-control", LINUX_WAYLAND_NO_CLIPBOARD),
    "settings.dictation.keysUnsided.control",
  );
  assert.equal(
    modifierKeyTranslation("left-alt", LINUX_WAYLAND_NO_CLIPBOARD),
    "settings.dictation.keysUnsided.alt",
  );
  assert.equal(
    modifierKeyTranslation("right-shift", LINUX_WAYLAND_NO_CLIPBOARD),
    "settings.dictation.keysUnsided.shift",
  );
  assert.equal(
    modifierKeyTranslation("left-meta", LINUX_WAYLAND_NO_CLIPBOARD),
    "settings.dictation.keysUnsided.meta",
  );

  assert.equal(mainKeyTranslation("space"), "settings.dictation.namedKeys.space");
  assert.equal(mainKeyTranslation("Space"), "settings.dictation.namedKeys.space");
  assert.equal(mainKeyTranslation("return"), "settings.dictation.namedKeys.return");
  assert.equal(mainKeyTranslation("tab"), "settings.dictation.namedKeys.tab");
  assert.equal(mainKeyTranslation("escape"), "settings.dictation.namedKeys.escape");
  assert.equal(mainKeyTranslation("a"), null);
});
