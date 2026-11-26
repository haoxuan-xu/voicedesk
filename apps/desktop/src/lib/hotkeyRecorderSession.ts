import {
  ASK_SHORTCUT_ID,
  DICTATE_SHORTCUT_ID,
  TRANSLATE_SHORTCUT_ID,
  findHotkeyById,
} from "./homeShortcuts.ts";
import type { RecordedShortcut } from "./hotkeyRecorder.ts";
import {
  isModifierName,
  type ModifierName,
  type PlatformCapabilities,
} from "./platformCapabilities.ts";
import { resolvePlatformInitialHotkeys, type PlatformInitialHotkeys } from "./translation.ts";
import type { Hotkey } from "../services/dictation.ts";

export type ShortcutActionId = "dictate" | "translate" | "ask";

export type ShortcutRowEntry = {
  id: ShortcutActionId;
  savedHotkey: Hotkey | null;
  hotkey: Hotkey;
  otherHotkeys: Hotkey[];
};

export type ShortcutPresetId = ModifierName | "fn+left-shift" | "fn+space";

export type ShortcutPreset = {
  id: ShortcutPresetId;
  shortcut: RecordedShortcut;
};

export function specialShortcutPresets(
  capabilities: Pick<PlatformCapabilities, "globeKey" | "shortcuts">,
): ShortcutPreset[] {
  if (
    capabilities.shortcuts.nativeRecording ||
    !capabilities.globeKey ||
    !capabilities.shortcuts.standaloneModifier
  ) {
    return [];
  }
  return [
    { id: "fn", shortcut: { modifiers: ["fn"], key: null } },
    {
      id: "fn+left-shift",
      shortcut: { modifiers: ["fn", "left-shift"], key: null },
    },
    {
      id: "fn+space",
      shortcut: { modifiers: ["fn"], key: "space" },
    },
  ];
}

export function availableShortcutPresets(
  capabilities: Pick<PlatformCapabilities, "globeKey" | "shortcuts">,
  otherHotkeys: readonly Pick<Hotkey, "modifiers" | "key">[],
): ShortcutPreset[] {
  return specialShortcutPresets(capabilities).filter(
    (preset) => !collidesWithAnyShortcut(preset.shortcut, otherHotkeys, capabilities),
  );
}

const SHORTCUT_ACTION_IDS: readonly ShortcutActionId[] = [
  DICTATE_SHORTCUT_ID,
  TRANSLATE_SHORTCUT_ID,
  ASK_SHORTCUT_ID,
];

function isConfiguredHotkey(hotkey: Hotkey | null): hotkey is Hotkey {
  return Boolean(hotkey && (hotkey.modifiers.length > 0 || hotkey.key !== null));
}

export function resolveShortcutRows(
  hotkeys: readonly Hotkey[],
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): ShortcutRowEntry[] {
  const platformDefaults = resolvePlatformInitialHotkeys(initialHotkeys, capabilities);

  return SHORTCUT_ACTION_IDS.map((id) => {
    const matched =
      id === DICTATE_SHORTCUT_ID
        ? (findHotkeyById(hotkeys, DICTATE_SHORTCUT_ID) ??
          hotkeys.find(
            (each) => each.id !== TRANSLATE_SHORTCUT_ID && each.id !== ASK_SHORTCUT_ID,
          ) ??
          null)
        : findHotkeyById(hotkeys, id);
    const savedHotkey = isConfiguredHotkey(matched) ? matched : null;
    const defaultTriggerMode =
      platformDefaults?.find((each) => each.id === id)?.triggerMode ?? "toggle-on-press";
    const hotkey: Hotkey = savedHotkey ?? {
      id: matched?.id ?? id,
      modifiers: [],
      key: null,
      triggerMode: matched?.triggerMode ?? defaultTriggerMode,
    };
    const otherHotkeys = hotkeys.filter((each) => each.id !== hotkey.id);
    return { id, savedHotkey, hotkey, otherHotkeys };
  });
}

export function defaultShortcutForAction(
  id: ShortcutActionId,
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): RecordedShortcut | null {
  const platformDefaults = resolvePlatformInitialHotkeys(initialHotkeys, capabilities);
  const found = platformDefaults?.find((each) => each.id === id);
  if (!found) return null;
  const modifiers = found.modifiers.filter(isModifierName);
  if (modifiers.length === 0 && found.key === null) return null;
  return { modifiers, key: found.key };
}

export function sameShortcutKeys(
  left: Pick<Hotkey, "modifiers" | "key"> | null,
  right: Pick<Hotkey, "modifiers" | "key"> | null,
): boolean {
  if (!left || !right) return left === right;
  const leftKey = left.key ? left.key.toLowerCase() : null;
  const rightKey = right.key ? right.key.toLowerCase() : null;
  if (leftKey !== rightKey) return false;
  const leftMods = [...new Set(left.modifiers)].sort();
  const rightMods = [...new Set(right.modifiers)].sort();
  return (
    leftMods.length === rightMods.length &&
    leftMods.every((modifier, index) => modifier === rightMods[index])
  );
}

export function activePresetId(
  hotkey: Pick<Hotkey, "modifiers" | "key">,
  presets: readonly ShortcutPreset[],
): ShortcutPresetId | null {
  const sorted = [...new Set(hotkey.modifiers)].sort();
  const normalizedKey = hotkey.key ? hotkey.key.toLowerCase() : null;
  return (
    presets.find((preset) => {
      const presetKey = preset.shortcut.key ? preset.shortcut.key.toLowerCase() : null;
      if (presetKey !== normalizedKey) return false;
      const presetMods = [...new Set(preset.shortcut.modifiers)].sort();
      return (
        presetMods.length === sorted.length &&
        presetMods.every((modifier, index) => modifier === sorted[index])
      );
    })?.id ?? null
  );
}

const UNSIDED_MODIFIER_FAMILY: Readonly<Record<string, string>> = {
  "left-control": "control",
  "right-control": "control",
  "left-alt": "alt",
  "right-alt": "alt",
  "left-shift": "shift",
  "right-shift": "shift",
  "left-meta": "meta",
  "right-meta": "meta",
};

function shortcutSignature(
  shortcut: Pick<Hotkey, "modifiers" | "key">,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): string {
  const mods = [
    ...new Set(
      shortcut.modifiers.map((modifier) =>
        capabilities.shortcuts.sidedModifiers
          ? modifier
          : (UNSIDED_MODIFIER_FAMILY[modifier] ?? modifier),
      ),
    ),
  ].sort();
  const key = shortcut.key ? shortcut.key.toLowerCase() : "";
  return `${mods.join("+")}|${key}`;
}

export function shortcutsCollide(
  first: Pick<Hotkey, "modifiers" | "key">,
  second: Pick<Hotkey, "modifiers" | "key">,
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  if (first.modifiers.length === 0 && !first.key) return false;
  if (second.modifiers.length === 0 && !second.key) return false;
  return shortcutSignature(first, capabilities) === shortcutSignature(second, capabilities);
}

export function collidesWithAnyShortcut(
  candidate: Pick<Hotkey, "modifiers" | "key">,
  others: readonly Pick<Hotkey, "modifiers" | "key">[],
  capabilities: Pick<PlatformCapabilities, "shortcuts">,
): boolean {
  return others.some((other) => shortcutsCollide(candidate, other, capabilities));
}

export type ShortcutWatcherControl = {
  pauseShortcuts: () => Promise<void>;
  resumeShortcuts: () => Promise<void>;
  onBeginError?: (error: unknown) => void;
};

export type ShortcutRecordingSession = {
  begin: () => Promise<boolean>;
  commit: (save: () => Promise<unknown>) => Promise<void>;
  cancel: () => Promise<void>;
  dispose: () => Promise<void>;
};

export function createShortcutRecordingSession(
  control: ShortcutWatcherControl,
): ShortcutRecordingSession {
  let needsResume = false;
  let desiredPaused = false;
  let queue: Promise<void> = Promise.resolve();

  const enqueue = <T>(task: () => Promise<T>): Promise<T> => {
    const next = queue.then(task, task);
    queue = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  };

  const sync = async (): Promise<boolean> => {
    if (desiredPaused && !needsResume) {
      needsResume = true;
      try {
        await control.pauseShortcuts();
        return true;
      } catch (error) {
        if (control.onBeginError) {
          control.onBeginError(error);
        } else {
          console.error(error);
        }
        return false;
      }
    } else if (!desiredPaused && needsResume) {
      try {
        await control.resumeShortcuts();
        needsResume = false;
      } catch (error) {
        console.error(error);
      }
    }
    return false;
  };

  const begin = () => {
    desiredPaused = true;
    return enqueue(sync);
  };

  const cancel = () => {
    desiredPaused = false;
    return enqueue(async () => {
      await sync();
    });
  };

  const commit = (save: () => Promise<unknown>) =>
    enqueue(async () => {
      await sync();
      try {
        await save();
      } finally {
        desiredPaused = false;
        await sync();
      }
    });

  return { begin, commit, cancel, dispose: cancel };
}
