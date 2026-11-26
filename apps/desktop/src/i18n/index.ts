import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { setClock } from "@/lib/format";
import { getUses12HourClock, setNativeLanguage } from "@/services/app";
import {
  FALLBACK_LANGUAGE,
  getLanguage,
  getLanguagePreference,
  loadSystemLanguage,
  type Language,
} from "@/services/language";
import { loadSettings, subscribeSettings } from "@/services/settings";
import en from "./locales/en.json";
import zhCN from "./locales/zh-CN.json";
import zhTW from "./locales/zh-TW.json";

const resources: Record<Language, { translation: typeof en }> = {
  en: { translation: en },
  "zh-CN": { translation: zhCN satisfies typeof en },
  "zh-TW": { translation: zhTW satisfies typeof en },
};

function applyLanguage() {
  const language = getLanguage();
  document.documentElement.lang = language;
  setNativeLanguage(language, getLanguagePreference() === "system").catch(console.error);
  return i18n.changeLanguage(language);
}

await Promise.all([
  loadSettings(),
  loadSystemLanguage(),
  getUses12HourClock().then(
    (uses12Hours) => uses12Hours !== null && setClock(uses12Hours),
    console.error,
  ),
]);

i18n
  .use(initReactI18next)
  .init({
    resources,
    lng: getLanguage(),
    fallbackLng: FALLBACK_LANGUAGE,
    interpolation: { escapeValue: false },
  })
  .then(applyLanguage)
  .catch(console.error);

subscribeSettings((key) => {
  if (key === "language") applyLanguage().catch(console.error);
});
addEventListener("languagechange", () => {
  loadSystemLanguage().then(applyLanguage).catch(console.error);
});
