import {
  SETTINGS_SECTIONS,
  type SettingsSection,
  type SettingsTarget,
} from "./settingsSections.ts";

export type AppBehaviorFlags = {
  startHidden: boolean;
  launchAtLogin: boolean;
  showTrayIcon: boolean;
};

export type AppBehaviorSource = {
  startHidden?: boolean | null;
  launchAtLogin?: boolean | null;
  showTrayIcon?: boolean | null;
};

export type AppPageId = "home" | "history" | "dictionary";

export type EditAction = "undo" | "redo";

const PAGE_IDS: readonly AppPageId[] = ["home", "history", "dictionary"];

export function resolveAppBehaviorFlags(
  settings: AppBehaviorSource | null | undefined,
  defaults: AppBehaviorFlags,
): AppBehaviorFlags {
  return {
    startHidden: settings?.startHidden ?? defaults.startHidden,
    launchAtLogin: settings?.launchAtLogin ?? defaults.launchAtLogin,
    showTrayIcon: settings?.showTrayIcon ?? defaults.showTrayIcon,
  };
}

export async function revealStartupWindowIfNeeded({
  shouldStartHidden,
  showWindow,
}: {
  shouldStartHidden: () => Promise<boolean>;
  showWindow: () => Promise<void>;
}): Promise<boolean> {
  let hidden = false;
  try {
    hidden = await shouldStartHidden();
  } catch {
    hidden = false;
  }
  if (hidden) return false;
  await showWindow();
  return true;
}

export function parseNavigatePagePayload(payload: unknown): AppPageId | null {
  if (typeof payload === "string" && (PAGE_IDS as readonly string[]).includes(payload)) {
    return payload as AppPageId;
  }
  return null;
}

export function parseOpenSettingsPayload(payload: unknown): SettingsTarget | undefined {
  if (typeof payload !== "object" || payload === null) return undefined;
  const section = (payload as { section?: unknown }).section;
  if (typeof section === "string" && (SETTINGS_SECTIONS as readonly string[]).includes(section)) {
    return { section: section as SettingsSection };
  }
  return undefined;
}

export function parseEditActionPayload(payload: unknown): EditAction | null {
  if (payload === "undo" || payload === "redo") return payload;
  return null;
}
