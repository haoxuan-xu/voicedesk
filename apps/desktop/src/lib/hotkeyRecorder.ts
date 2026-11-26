import {
  resolveTriggerModeForHotkey,
  type ModifierName,
  type PlatformCapabilities,
} from "./platformCapabilities.ts";
import type { Hotkey } from "../services/dictation.ts";

export type RecordedKeyInput = {
  code: string;
  key: string;
  location: number;
  repeat: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
};

export type RecordedMouseInput = {
  button: number;
};

export type NativeKeyCaptureEvent =
  | {
      kind: "modifier";
      modifier: ModifierName;
      pressed: boolean;
      heldModifiers: ModifierName[];
      repeat: boolean;
    }
  | {
      kind: "key";
      key: string;
      pressed: boolean;
      heldModifiers: ModifierName[];
      repeat: boolean;
    }
  | {
      kind: "stopped";
    };

export const SHORTCUT_REJECT_REASONS = [
  "modifierOnlyUnsupported",
  "needsModifier",
  "needsNonShiftModifier",
  "capsLockOnlyAlone",
  "shiftAloneUnsupported",
  "fnUnsupported",
  "fnReplacedKey",
  "keyUnsupportedOnPlatform",
  "duplicateModifierSide",
  "mouseSideUnsupported",
  "bareEscapeUnsupported",
  "duplicateShortcut",
] as const;

export type ShortcutRejectReason = (typeof SHORTCUT_REJECT_REASONS)[number];

export type RecordedShortcut = {
  modifiers: ModifierName[];
  key: string | null;
};

export type ShortcutValidation = { ok: true } | { ok: false; reason: ShortcutRejectReason };

export type RecorderState = {
  heldModifiers: ModifierName[];
  recordedModifiers: ModifierName[];
  releasingModifiers: boolean;
};

export type RecorderStep =
  | { kind: "continue"; state: RecorderState }
  | { kind: "cancel" }
  | { kind: "reject"; reason: ShortcutRejectReason; state: RecorderState }
  | { kind: "commit"; shortcut: RecordedShortcut };

const MODIFIER_ORDER: readonly ModifierName[] = [
  "fn",
  "left-control",
  "right-control",
  "left-alt",
  "right-alt",
  "left-shift",
  "right-shift",
  "left-meta",
  "right-meta",
  "caps-lock",
  "mouse-side-back",
  "mouse-side-forward",
];

const MODIFIER_RANK = new Map<ModifierName, number>(
  MODIFIER_ORDER.map((modifier, index) => [modifier, index]),
);

const CODE_TO_MODIFIER: Readonly<Record<string, ModifierName>> = {
  ControlLeft: "left-control",
  ControlRight: "right-control",
  AltLeft: "left-alt",
  AltRight: "right-alt",
  ShiftLeft: "left-shift",
  ShiftRight: "right-shift",
  MetaLeft: "left-meta",
  MetaRight: "right-meta",
  OSLeft: "left-meta",
  OSRight: "right-meta",
  CapsLock: "caps-lock",
  Fn: "fn",
};

const CODE_TO_MAIN_KEY: Readonly<Record<string, string>> = {
  Space: "space",
  Enter: "return",
  Tab: "tab",
  Escape: "escape",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Backquote: "`",
  Comma: ",",
  Period: ".",
  Slash: "/",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowLeft: "ArrowLeft",
  ArrowRight: "ArrowRight",
  ArrowUp: "ArrowUp",
  ArrowDown: "ArrowDown",
  PrintScreen: "PrintScreen",
  ScrollLock: "ScrollLock",
  Pause: "Pause",
  ContextMenu: "ContextMenu",
  Help: "Help",
};

const EDITING_KEYS: ReadonlySet<string> = new Set([
  "Backspace",
  "Delete",
  "Insert",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "ArrowLeft",
  "ArrowRight",
  "ArrowUp",
  "ArrowDown",
]);

const MACOS_FN_REPLACED_KEYS: ReadonlySet<string> = new Set([
  "Backspace",
  "return",
  "ArrowLeft",
  "ArrowRight",
  "ArrowUp",
  "ArrowDown",
]);

const SHIFT_ONLY_OR_NON_CHORD_MODIFIERS: ReadonlySet<ModifierName> = new Set([
  "left-shift",
  "right-shift",
  "caps-lock",
  "mouse-side-back",
  "mouse-side-forward",
]);

const MODIFIER_FAMILY: Partial<Record<ModifierName, "control" | "alt" | "shift" | "meta">> = {
  "left-control": "control",
  "right-control": "control",
  "left-alt": "alt",
  "right-alt": "alt",
  "left-shift": "shift",
  "right-shift": "shift",
  "left-meta": "meta",
  "right-meta": "meta",
};

const DOM_KEY_LOCATION_RIGHT = 2;

export function initialRecorderState(): RecorderState {
  return { heldModifiers: [], recordedModifiers: [], releasingModifiers: false };
}

export function sortModifiers(modifiers: readonly ModifierName[]): ModifierName[] {
  const unique = Array.from(new Set(modifiers));
  unique.sort((a, b) => (MODIFIER_RANK.get(a) ?? 99) - (MODIFIER_RANK.get(b) ?? 99));
  return unique;
}

export function modifierFromKeyInput(
  input: Pick<RecordedKeyInput, "code" | "key" | "location">,
): ModifierName | null {
  const fromCode = CODE_TO_MODIFIER[input.code];
  if (fromCode) return fromCode;
  const right = input.location === DOM_KEY_LOCATION_RIGHT;
  switch (input.key) {
    case "Control":
      return right ? "right-control" : "left-control";
    case "Alt":
      return right ? "right-alt" : "left-alt";
    case "Shift":
      return right ? "right-shift" : "left-shift";
    case "Meta":
    case "OS":
      return right ? "right-meta" : "left-meta";
    case "CapsLock":
      return "caps-lock";
    case "Fn":
      return "fn";
    default:
      return null;
  }
}

export function mainKeyFromKeyInput(input: Pick<RecordedKeyInput, "code">): string | null {
  const direct = CODE_TO_MAIN_KEY[input.code];
  if (direct) return direct;
  const letter = /^Key([A-Z])$/.exec(input.code);
  if (letter) return letter[1].toLowerCase();
  const digit = /^Digit([0-9])$/.exec(input.code);
  if (digit) return digit[1];
  const fnKey = /^F([1-9]|1[0-9]|2[0-4])$/.exec(input.code);
  if (fnKey) return `f${fnKey[1]}`;
  return null;
}

function isFunctionKey(key: string): boolean {
  return /^f([1-9]|1[0-9]|2[0-4])$/.test(key);
}

function functionKeyNumber(key: string): number | null {
  const match = /^f([1-9]|1[0-9]|2[0-4])$/.exec(key);
  return match ? Number(match[1]) : null;
}

function isTypingKey(key: string): boolean {
  if (key === "space" || key === "tab" || key === "return") return true;
  if (key.length === 1) return true;
  return EDITING_KEYS.has(key);
}

function isMouseSideModifier(modifier: ModifierName): boolean {
  return modifier === "mouse-side-back" || modifier === "mouse-side-forward";
}

function isFamilyPressed(
  modifier: ModifierName,
  input: Pick<RecordedKeyInput, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">,
): boolean {
  switch (MODIFIER_FAMILY[modifier]) {
    case "control":
      return input.ctrlKey;
    case "alt":
      return input.altKey;
    case "shift":
      return input.shiftKey;
    case "meta":
      return input.metaKey;
    default:
      return true;
  }
}

function syncHeldModifiers(
  held: readonly ModifierName[],
  input: Pick<RecordedKeyInput, "ctrlKey" | "altKey" | "shiftKey" | "metaKey">,
  keep?: ModifierName,
): ModifierName[] {
  return held.filter((modifier) => modifier === keep || isFamilyPressed(modifier, input));
}

export function validateRecordedShortcut(
  shortcut: RecordedShortcut,
  capabilities: Pick<PlatformCapabilities, "platform" | "globeKey" | "shortcuts">,
): ShortcutValidation {
  const modifiers = sortModifiers(shortcut.modifiers);
  const { key } = shortcut;

  if (modifiers.includes("fn") && !capabilities.globeKey) {
    return { ok: false, reason: "fnUnsupported" };
  }

  if (modifiers.some(isMouseSideModifier)) {
    if (!capabilities.shortcuts.mouseSideButtons) {
      return { ok: false, reason: "mouseSideUnsupported" };
    }
    if (key !== null || modifiers.length > 1) {
      return { ok: false, reason: "mouseSideUnsupported" };
    }
    return { ok: true };
  }

  if (modifiers.includes("caps-lock") && (key !== null || modifiers.length > 1)) {
    return { ok: false, reason: "capsLockOnlyAlone" };
  }

  if (!capabilities.shortcuts.sidedModifiers) {
    const families = new Set<string>();
    for (const modifier of modifiers) {
      const family = MODIFIER_FAMILY[modifier];
      if (!family) continue;
      if (families.has(family)) {
        return { ok: false, reason: "duplicateModifierSide" };
      }
      families.add(family);
    }
  }

  if (key === null) {
    if (modifiers.length === 0 || !capabilities.shortcuts.standaloneModifier) {
      return { ok: false, reason: "modifierOnlyUnsupported" };
    }
    if (
      modifiers.length === 1 &&
      (modifiers[0] === "left-shift" || modifiers[0] === "right-shift")
    ) {
      return { ok: false, reason: "shiftAloneUnsupported" };
    }
    return { ok: true };
  }

  if (key === "escape" && modifiers.length === 0) {
    return { ok: false, reason: "bareEscapeUnsupported" };
  }

  if (capabilities.platform === "macos") {
    const fnNum = functionKeyNumber(key);
    if (key === "Insert" || (fnNum !== null && fnNum > 20)) {
      return { ok: false, reason: "keyUnsupportedOnPlatform" };
    }
    if (modifiers.includes("fn") && MACOS_FN_REPLACED_KEYS.has(key)) {
      return { ok: false, reason: "fnReplacedKey" };
    }
  }

  if (!isFunctionKey(key) && key !== "escape") {
    if (modifiers.length === 0) {
      return { ok: false, reason: "needsModifier" };
    }
    if (
      isTypingKey(key) &&
      modifiers.every((modifier) => SHIFT_ONLY_OR_NON_CHORD_MODIFIERS.has(modifier))
    ) {
      return { ok: false, reason: "needsNonShiftModifier" };
    }
  }

  return { ok: true };
}

export function recorderKeyDown(
  state: RecorderState,
  input: RecordedKeyInput,
  capabilities: Pick<PlatformCapabilities, "platform" | "globeKey" | "shortcuts">,
): RecorderStep {
  if (input.repeat) return { kind: "continue", state };

  const modifier = modifierFromKeyInput(input);
  const syncedHeld = syncHeldModifiers(state.heldModifiers, input, modifier ?? undefined);

  if (modifier) {
    const nextHeld = sortModifiers([...syncedHeld, modifier]);
    const baseRecorded =
      state.releasingModifiers && syncedHeld.length === 0 ? [] : state.recordedModifiers;
    const nextRecorded = sortModifiers([...baseRecorded, ...nextHeld]);
    return {
      kind: "continue",
      state: {
        heldModifiers: nextHeld,
        recordedModifiers: nextRecorded,
        releasingModifiers: false,
      },
    };
  }

  if (input.code === "Escape" && syncedHeld.length === 0 && state.recordedModifiers.length === 0) {
    return { kind: "cancel" };
  }

  const mainKey = mainKeyFromKeyInput(input);
  if (!mainKey) {
    return { kind: "continue", state: { ...state, heldModifiers: syncedHeld } };
  }

  const candidate: RecordedShortcut = { modifiers: syncedHeld, key: mainKey };
  const validation = validateRecordedShortcut(candidate, capabilities);
  if (!validation.ok) {
    return {
      kind: "reject",
      reason: validation.reason,
      state: {
        heldModifiers: syncedHeld,
        recordedModifiers: [],
        releasingModifiers: false,
      },
    };
  }
  return { kind: "commit", shortcut: candidate };
}

export function recorderKeyUp(
  state: RecorderState,
  input: RecordedKeyInput,
  capabilities: Pick<PlatformCapabilities, "platform" | "globeKey" | "shortcuts">,
): RecorderStep {
  const modifier = modifierFromKeyInput(input);
  if (!modifier) return { kind: "continue", state };

  const withoutReleased = state.heldModifiers.filter((held) => held !== modifier);
  const nextHeld = syncHeldModifiers(withoutReleased, input);

  if (state.recordedModifiers.length === 0) {
    return {
      kind: "continue",
      state: {
        heldModifiers: nextHeld,
        recordedModifiers: [],
        releasingModifiers: false,
      },
    };
  }

  if (nextHeld.length > 0) {
    return {
      kind: "continue",
      state: {
        heldModifiers: nextHeld,
        recordedModifiers: state.recordedModifiers,
        releasingModifiers: true,
      },
    };
  }

  const candidate: RecordedShortcut = {
    modifiers: sortModifiers(state.recordedModifiers),
    key: null,
  };
  const validation = validateRecordedShortcut(candidate, capabilities);
  if (!validation.ok) {
    return {
      kind: "reject",
      reason: validation.reason,
      state: initialRecorderState(),
    };
  }
  return { kind: "commit", shortcut: candidate };
}

export function recorderMouseButton(
  state: RecorderState,
  input: RecordedMouseInput,
  capabilities: Pick<PlatformCapabilities, "platform" | "globeKey" | "shortcuts">,
): RecorderStep | null {
  const sideButton: ModifierName | null =
    input.button === 3 ? "mouse-side-back" : input.button === 4 ? "mouse-side-forward" : null;
  if (!sideButton) return null;

  const candidate: RecordedShortcut = {
    modifiers: sortModifiers([...state.heldModifiers, sideButton]),
    key: null,
  };
  const validation = validateRecordedShortcut(candidate, capabilities);
  if (!validation.ok) {
    return {
      kind: "reject",
      reason: validation.reason,
      state: initialRecorderState(),
    };
  }
  return { kind: "commit", shortcut: candidate };
}

function keyboardHeldModifiers(modifiers: readonly ModifierName[]): ModifierName[] {
  return sortModifiers(modifiers.filter((modifier) => !isMouseSideModifier(modifier)));
}

export function recorderNativeKeyEvent(
  state: RecorderState,
  event: NativeKeyCaptureEvent,
  capabilities: Pick<PlatformCapabilities, "platform" | "globeKey" | "shortcuts">,
): RecorderStep {
  if (event.kind === "stopped") {
    return { kind: "cancel" };
  }
  if (event.repeat) {
    return { kind: "continue", state };
  }

  const syncedHeld = keyboardHeldModifiers(event.heldModifiers);

  if (event.kind === "modifier") {
    if (isMouseSideModifier(event.modifier)) {
      return { kind: "continue", state };
    }
    if (event.pressed) {
      const nextHeld = sortModifiers([...syncedHeld, event.modifier]);
      const baseRecorded =
        state.releasingModifiers && state.heldModifiers.length === 0 ? [] : state.recordedModifiers;
      const nextRecorded = sortModifiers([...baseRecorded, ...nextHeld]);
      return {
        kind: "continue",
        state: {
          heldModifiers: nextHeld,
          recordedModifiers: nextRecorded,
          releasingModifiers: false,
        },
      };
    }

    const nextHeld = syncedHeld.filter((held) => held !== event.modifier);
    if (state.recordedModifiers.length === 0) {
      return {
        kind: "continue",
        state: {
          heldModifiers: nextHeld,
          recordedModifiers: [],
          releasingModifiers: false,
        },
      };
    }
    if (nextHeld.length > 0) {
      return {
        kind: "continue",
        state: {
          heldModifiers: nextHeld,
          recordedModifiers: state.recordedModifiers,
          releasingModifiers: true,
        },
      };
    }
    const candidate: RecordedShortcut = {
      modifiers: sortModifiers(state.recordedModifiers),
      key: null,
    };
    const validation = validateRecordedShortcut(candidate, capabilities);
    if (!validation.ok) {
      return {
        kind: "reject",
        reason: validation.reason,
        state: initialRecorderState(),
      };
    }
    return { kind: "commit", shortcut: candidate };
  }

  if (!event.pressed) {
    return { kind: "continue", state: { ...state, heldModifiers: syncedHeld } };
  }

  if (event.key === "escape" && syncedHeld.length === 0 && state.recordedModifiers.length === 0) {
    return { kind: "cancel" };
  }

  const candidate: RecordedShortcut = { modifiers: syncedHeld, key: event.key };
  const validation = validateRecordedShortcut(candidate, capabilities);
  if (!validation.ok) {
    return {
      kind: "reject",
      reason: validation.reason,
      state: {
        heldModifiers: syncedHeld,
        recordedModifiers: [],
        releasingModifiers: false,
      },
    };
  }
  return { kind: "commit", shortcut: candidate };
}

export function applyRecordedShortcut(
  current: Hotkey,
  recorded: RecordedShortcut,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): Hotkey {
  return {
    ...current,
    modifiers: recorded.modifiers,
    key: recorded.key,
    triggerMode: resolveTriggerModeForHotkey(current.triggerMode, recorded, capabilities),
  };
}
