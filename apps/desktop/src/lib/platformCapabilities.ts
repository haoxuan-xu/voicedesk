import type { Hotkey, InsertMethod, PermissionKind, TriggerMode } from "../services/dictation.ts";

export const PASTE_SHORTCUTS = ["standard", "ctrl-shift-v", "shift-insert"] as const;

export type PasteShortcut = (typeof PASTE_SHORTCUTS)[number];

export type ShortcutCapabilities = {
  escapeCancel: boolean;
  standaloneModifier: boolean;
  doubleTap: boolean;
  mouseSideButtons: boolean;
  sidedModifiers: boolean;
  nativeRecording: boolean;
};

export type PlatformCapabilities = {
  platform: string;
  conflictDetection: boolean;
  globeKey: boolean;
  requiredPermissions: PermissionKind[];
  shortcutPermission: PermissionKind | null;
  shortcuts: ShortcutCapabilities;
  backgroundClipboard: boolean;
  pasteShortcuts: PasteShortcut[];
  systemSpeechAssets: boolean;
};

export const FULL_SHORTCUT_CAPABILITIES: ShortcutCapabilities = {
  escapeCancel: true,
  standaloneModifier: true,
  doubleTap: true,
  mouseSideButtons: true,
  sidedModifiers: true,
  nativeRecording: true,
};

export const EMPTY_SHORTCUT_CAPABILITIES: ShortcutCapabilities = {
  escapeCancel: false,
  standaloneModifier: false,
  doubleTap: false,
  mouseSideButtons: false,
  sidedModifiers: false,
  nativeRecording: false,
};

export const EMPTY_PLATFORM_CAPABILITIES: PlatformCapabilities = {
  platform: "",
  conflictDetection: false,
  globeKey: false,
  requiredPermissions: [],
  shortcutPermission: null,
  shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
  backgroundClipboard: false,
  pasteShortcuts: [],
  systemSpeechAssets: false,
};

export const ONBOARDING_STEPS = [
  "language",
  "permissions",
  "shortcut",
  "model",
  "try",
  "done",
] as const;

export type OnboardingStep = (typeof ONBOARDING_STEPS)[number];

export const MODIFIER_NAMES = [
  "fn",
  "caps-lock",
  "left-shift",
  "right-shift",
  "left-control",
  "right-control",
  "left-alt",
  "right-alt",
  "left-meta",
  "right-meta",
  "mouse-side-forward",
  "mouse-side-back",
] as const;

export type ModifierName = (typeof MODIFIER_NAMES)[number];

const MODIFIER_NAME_SET: ReadonlySet<string> = new Set(MODIFIER_NAMES);

export function isModifierName(value: string): value is ModifierName {
  return MODIFIER_NAME_SET.has(value);
}

export const NAMED_MAIN_KEYS = [
  "space",
  "return",
  "tab",
  "escape",
  "backspace",
  "delete",
  "insert",
  "home",
  "end",
  "pageup",
  "pagedown",
  "arrowleft",
  "arrowright",
  "arrowup",
  "arrowdown",
  "printscreen",
  "scrolllock",
  "pause",
  "contextmenu",
  "help",
] as const;

export type NamedMainKey = (typeof NAMED_MAIN_KEYS)[number];

const NAMED_MAIN_KEY_SET: ReadonlySet<string> = new Set(NAMED_MAIN_KEYS);

export type UnsidedModifierGroup = "control" | "alt" | "shift" | "meta";

const UNSIDED_MODIFIER_GROUP: Partial<Record<ModifierName, UnsidedModifierGroup>> = {
  "left-control": "control",
  "right-control": "control",
  "left-alt": "alt",
  "right-alt": "alt",
  "left-shift": "shift",
  "right-shift": "shift",
  "left-meta": "meta",
  "right-meta": "meta",
};

export type PluralForm = "one" | "other";

export type OnboardingPermissionCopyKeys = {
  title: `onboarding.permissions.title_${PluralForm}`;
  description: `onboarding.permissions.description_${PluralForm}`;
  group: `onboarding.permissions.group_${PluralForm}`;
  missing: `onboarding.permissions.missing_${PluralForm}`;
};

export type ModifierTranslationKey =
  | `settings.dictation.keys.${ModifierName}`
  | `settings.dictation.keysByName.${ModifierName}`
  | `settings.dictation.keysUnsided.${UnsidedModifierGroup}`
  | "settings.dictation.keysOnLinux.left-meta"
  | "settings.dictation.keysOnLinux.right-meta";

export type NamedMainKeyTranslationKey = `settings.dictation.namedKeys.${NamedMainKey}`;

export function showsConflictNoticeSetting(
  capabilities: Pick<PlatformCapabilities, "conflictDetection">,
): boolean {
  return capabilities.conflictDetection;
}

export function supportsSystemSpeechAssets(
  capabilities: Pick<PlatformCapabilities, "systemSpeechAssets">,
): boolean {
  return capabilities.systemSpeechAssets;
}

export function shortcutsStoppedPermission(
  capabilities: Pick<PlatformCapabilities, "shortcutPermission">,
): PermissionKind | null {
  return capabilities.shortcutPermission;
}

export function onboardingSteps(
  capabilities: Pick<PlatformCapabilities, "requiredPermissions">,
): readonly OnboardingStep[] {
  if (capabilities.requiredPermissions.length === 0) {
    return ONBOARDING_STEPS.filter((step) => step !== "permissions");
  }
  return ONBOARDING_STEPS;
}

export function onboardingPermissionPluralForm(permissionCount: number): PluralForm {
  return permissionCount === 1 ? "one" : "other";
}

export function onboardingPermissionCopyKeys(
  permissionCount: number,
): OnboardingPermissionCopyKeys {
  const form = onboardingPermissionPluralForm(permissionCount);
  return {
    title: `onboarding.permissions.title_${form}`,
    description: `onboarding.permissions.description_${form}`,
    group: `onboarding.permissions.group_${form}`,
    missing: `onboarding.permissions.missing_${form}`,
  };
}

export function showsGlobeIcon(
  modifier: string,
  capabilities: Pick<PlatformCapabilities, "globeKey">,
): boolean {
  return capabilities.globeKey && modifier === "fn";
}

export function showsGlobeEmojiHint(
  hotkey: Pick<Hotkey, "key" | "modifiers">,
  capabilities: Pick<PlatformCapabilities, "globeKey">,
): boolean {
  return (
    capabilities.globeKey &&
    !hotkey.key &&
    hotkey.modifiers.length === 1 &&
    hotkey.modifiers[0] === "fn"
  );
}

export function supportsEscapeCancel(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.escapeCancel;
}

export function supportsStandaloneModifierShortcut(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.standaloneModifier;
}

export function supportsDoubleTapShortcut(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.doubleTap;
}

export function supportsMouseSideButtonShortcut(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.mouseSideButtons;
}

export function distinguishesModifierSides(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.sidedModifiers;
}

export function supportsNativeShortcutRecording(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return capabilities.shortcuts.nativeRecording;
}

export function canSelectTriggerMode(
  mode: TriggerMode,
  hotkey: Pick<Hotkey, "key" | "modifiers">,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  const singleModifier = hotkey.key === null && hotkey.modifiers.length === 1;
  const soleModifier = singleModifier ? hotkey.modifiers[0] : null;
  if (mode === "double-tap-toggle") {
    const isMouseSide = soleModifier === "mouse-side-back" || soleModifier === "mouse-side-forward";
    return capabilities.shortcuts.doubleTap && singleModifier && !isMouseSide;
  }
  if (mode === "hold-to-talk") {
    return soleModifier !== "caps-lock";
  }
  return true;
}

export function availableTriggerModes(
  modes: readonly TriggerMode[],
  hotkey: Pick<Hotkey, "key" | "modifiers">,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): TriggerMode[] {
  return modes.filter((mode) => canSelectTriggerMode(mode, hotkey, capabilities));
}

export function resolveTriggerModeForHotkey(
  preferred: TriggerMode,
  hotkey: Pick<Hotkey, "key" | "modifiers">,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): TriggerMode {
  return canSelectTriggerMode(preferred, hotkey, capabilities) ? preferred : "toggle-on-press";
}

export function showsShortcutLimitationNotice(
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  const { shortcuts } = capabilities;
  return (
    !shortcuts.escapeCancel ||
    !shortcuts.standaloneModifier ||
    !shortcuts.doubleTap ||
    !shortcuts.mouseSideButtons
  );
}

export function supportsBackgroundClipboard(
  capabilities: Pick<PlatformCapabilities, "backgroundClipboard">,
): boolean {
  return capabilities.backgroundClipboard;
}

export function canSelectInsertMethod(
  method: InsertMethod,
  capabilities: Pick<PlatformCapabilities, "backgroundClipboard">,
): boolean {
  return method !== "copy-only" || capabilities.backgroundClipboard;
}

export function insertMethodOptionState(
  method: InsertMethod,
  capabilities: Pick<PlatformCapabilities, "backgroundClipboard">,
): { disabled: boolean; copyUnavailable: boolean } {
  const unavailable = method === "copy-only" && !capabilities.backgroundClipboard;
  return { disabled: unavailable, copyUnavailable: unavailable };
}

export function showsBackgroundClipboardNotice(
  method: InsertMethod,
  capabilities: Pick<PlatformCapabilities, "backgroundClipboard">,
): boolean {
  return !capabilities.backgroundClipboard && method !== "simulated-typing";
}

export function availablePasteShortcuts(
  capabilities: Pick<PlatformCapabilities, "pasteShortcuts">,
): readonly PasteShortcut[] {
  return capabilities.pasteShortcuts;
}

export function showsPasteShortcutSetting(
  capabilities: Pick<PlatformCapabilities, "pasteShortcuts">,
): boolean {
  return capabilities.pasteShortcuts.length > 1;
}

export function canSelectPasteShortcut(
  shortcut: PasteShortcut,
  capabilities: Pick<PlatformCapabilities, "pasteShortcuts">,
): boolean {
  return capabilities.pasteShortcuts.includes(shortcut);
}

export function resolvePasteShortcut(
  saved: PasteShortcut | null,
  capabilities: Pick<PlatformCapabilities, "pasteShortcuts">,
): PasteShortcut | null {
  if (saved && capabilities.pasteShortcuts.includes(saved)) {
    return saved;
  }
  return capabilities.pasteShortcuts[0] ?? null;
}

export type CopiedCapsuleNotice =
  | "copied"
  | "copiedCommandV"
  | "copiedCtrlV"
  | "copiedCtrlShiftV"
  | "copiedShiftInsert";

export function copiedCapsuleNotice(
  platform: string,
  pasteShortcut: PasteShortcut | null,
): CopiedCapsuleNotice {
  if (pasteShortcut === "ctrl-shift-v") return "copiedCtrlShiftV";
  if (pasteShortcut === "shift-insert") return "copiedShiftInsert";
  if (platform === "macos") return "copiedCommandV";
  if (platform === "windows" || platform === "linux") return "copiedCtrlV";
  return "copied";
}

export function canRetryPortalPermission(permission: PermissionKind | null): boolean {
  return permission === "portalGlobalShortcuts";
}

export function modifierKeyTranslation(
  modifier: ModifierName,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): ModifierTranslationKey {
  if (!capabilities.shortcuts.sidedModifiers) {
    const unsided = UNSIDED_MODIFIER_GROUP[modifier];
    if (unsided) return `settings.dictation.keysUnsided.${unsided}`;
  }
  if (capabilities.platform === "macos") {
    return `settings.dictation.keys.${modifier}`;
  }
  if (
    capabilities.platform === "linux" &&
    (modifier === "left-meta" || modifier === "right-meta")
  ) {
    return `settings.dictation.keysOnLinux.${modifier}`;
  }
  return `settings.dictation.keysByName.${modifier}`;
}

export function mainKeyTranslation(key: string): NamedMainKeyTranslationKey | null {
  const lower = key.toLowerCase();
  if (NAMED_MAIN_KEY_SET.has(lower)) {
    return `settings.dictation.namedKeys.${lower as NamedMainKey}`;
  }
  return null;
}
