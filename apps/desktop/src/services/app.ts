import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";

export function getAppVersion(): Promise<string> {
  return getVersion();
}

export function setNativeLanguage(language: string, followsSystem: boolean): Promise<void> {
  return invoke("set_language", { language, followsSystem });
}

export function getUses12HourClock(): Promise<boolean | null> {
  return invoke("uses_12_hour_clock");
}

export function getNativeSystemLanguage(): Promise<string> {
  return invoke("get_system_language");
}

export function restoreNativeDefaults(): Promise<void> {
  return invoke("restore_defaults");
}
