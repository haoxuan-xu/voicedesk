import { load, type Store } from "@tauri-apps/plugin-store";

export type SavedSettings = {
  theme: "system" | "light" | "dark";
  language: string;
};

const DEFAULTS: SavedSettings = {
  theme: "system",
  language: "system",
};

let store: Store | undefined;
let values = DEFAULTS;
let loading: Promise<void> | undefined;
const listeners = new Set<(key: keyof SavedSettings) => void>();

export function loadSettings() {
  loading ??= (async () => {
    try {
      store = await load("settings.json");
      for (const key of Object.keys(DEFAULTS) as (keyof SavedSettings)[]) {
        const saved = await store.get(key);
        if (typeof saved === typeof DEFAULTS[key]) values = { ...values, [key]: saved };
      }
    } catch (error) {
      console.error(error);
    }
  })();
  return loading;
}

export function getSettings(): SavedSettings {
  return values;
}

export function getSetting<Key extends keyof SavedSettings>(key: Key): SavedSettings[Key] {
  return values[key];
}

export function setSetting<Key extends keyof SavedSettings>(key: Key, value: SavedSettings[Key]) {
  if (values[key] === value) return;
  values = { ...values, [key]: value };
  store?.set(key, value).catch(console.error);
  for (const listener of listeners) listener(key);
}

export function resetSettings() {
  for (const key of Object.keys(DEFAULTS) as (keyof SavedSettings)[]) {
    setSetting(key, DEFAULTS[key]);
  }
}

export function subscribeSettings(listener: (key: keyof SavedSettings) => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
