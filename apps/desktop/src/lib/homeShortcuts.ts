import type { Hotkey } from "../services/dictation.ts";
import type { PlatformCapabilities } from "./platformCapabilities.ts";
import { resolvePlatformInitialHotkeys, type PlatformInitialHotkeys } from "./translation.ts";

export const DICTATE_SHORTCUT_ID = "dictate";
export const TRANSLATE_SHORTCUT_ID = "translate";
export const ASK_SHORTCUT_ID = "ask";

export type HomeModeId = "dictate" | "translate" | "ask";

export type HomeShortcutCard = {
  id: HomeModeId;
  hotkey: Hotkey | null;
};

export function findHotkeyById(hotkeys: readonly Hotkey[] | undefined, id: string): Hotkey | null {
  return hotkeys?.find((hotkey) => hotkey.id === id) ?? null;
}

export function resolveHomeShortcutCards(
  hotkeys: readonly Hotkey[] | undefined,
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): readonly HomeShortcutCard[] {
  const platformDefaults = resolvePlatformInitialHotkeys(initialHotkeys, capabilities) ?? undefined;
  const resolveConfiguredOrInitial = (id: string) =>
    hotkeys !== undefined ? findHotkeyById(hotkeys, id) : findHotkeyById(platformDefaults, id);

  return [
    { id: "dictate", hotkey: resolveConfiguredOrInitial(DICTATE_SHORTCUT_ID) },
    { id: "translate", hotkey: resolveConfiguredOrInitial(TRANSLATE_SHORTCUT_ID) },
    { id: "ask", hotkey: resolveConfiguredOrInitial(ASK_SHORTCUT_ID) },
  ];
}
