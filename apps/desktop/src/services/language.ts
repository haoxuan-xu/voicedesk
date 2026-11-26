import languages from "@/i18n/languages.json";
import { getNativeSystemLanguage } from "@/services/app";
import { getSetting, setSetting } from "@/services/settings";

export type Language = keyof typeof languages;
export type LanguagePreference = "system" | Language;

const CODES = Object.keys(languages) as Language[];

export const FALLBACK_LANGUAGE = CODES[0];

export const LANGUAGES = CODES.map((value) => ({ value, label: languages[value].name }));

export function getLanguagePreference(): LanguagePreference {
  const saved = getSetting("language");
  return LANGUAGES.find(({ value }) => value === saved)?.value ?? "system";
}

export function setLanguagePreference(preference: LanguagePreference) {
  setSetting("language", preference);
}

export function getLanguage(): Language {
  const preference = getLanguagePreference();
  return preference === "system" ? getSystemLanguage() : preference;
}

let systemLanguage: Language = FALLBACK_LANGUAGE;

export async function loadSystemLanguage() {
  try {
    systemLanguage = (await getNativeSystemLanguage()) as Language;
  } catch (error) {
    console.error(error);
  }
}

export function getSystemLanguage(): Language {
  return systemLanguage;
}
