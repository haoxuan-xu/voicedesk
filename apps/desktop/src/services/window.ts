import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  parseEditActionPayload,
  parseNavigatePagePayload,
  parseOpenSettingsPayload,
  type AppPageId,
  type EditAction,
} from "@/lib/appBehavior";
import type { SettingsTarget } from "@/lib/settingsSections";

export function showWindow(): Promise<void> {
  return invoke<void>("show_main_window");
}

export function shouldStartHidden(): Promise<boolean> {
  return invoke<boolean>("should_start_hidden");
}

export function onWindowFocused(listener: () => void) {
  const unlisten = getCurrentWebviewWindow().onFocusChanged(({ payload: focused }) => {
    if (focused) listener();
  });
  return () => {
    unlisten.then((stop) => stop()).catch(console.error);
  };
}

export function setWindowBackground(color: string): Promise<void> {
  return getCurrentWebviewWindow().setBackgroundColor(color);
}

export function setWindowTheme(theme: "light" | "dark" | null): Promise<void> {
  return getCurrentWebviewWindow().setTheme(theme);
}

export function setEditableFocused(focused: boolean): Promise<void> {
  return invoke("set_editable_focused", { focused });
}

export function onSettingsToggle(listener: () => void) {
  const unlisten = listen("toggle-settings", listener);
  return () => {
    unlisten.then((stop) => stop()).catch(console.error);
  };
}

export function onOpenSettings(listener: (target?: SettingsTarget) => void) {
  const unlisten = listen("open-settings", ({ payload }) => {
    listener(parseOpenSettingsPayload(payload));
  });
  return () => {
    unlisten.then((stop) => stop()).catch(console.error);
  };
}

export function onNavigatePage(listener: (page: AppPageId) => void) {
  const unlisten = listen("navigate-page", ({ payload }) => {
    const page = parseNavigatePagePayload(payload);
    if (page) listener(page);
  });
  return () => {
    unlisten.then((stop) => stop()).catch(console.error);
  };
}

export function onEditAction(listener: (action: EditAction) => void) {
  const unlisten = listen("edit-action", ({ payload }) => {
    const action = parseEditActionPayload(payload);
    if (action) listener(action);
  });
  return () => {
    unlisten.then((stop) => stop()).catch(console.error);
  };
}
