import { useCallback, useEffect, useRef, useState } from "react";
import type { SettingsAnchor, SettingsSection, SettingsTarget } from "@/lib/settingsSections";
import { getAppVersion, restoreNativeDefaults } from "@/services/app";
import {
  getLanguagePreference,
  getSystemLanguage,
  LANGUAGES,
  setLanguagePreference,
  type LanguagePreference,
} from "@/services/language";
import { resetSettings } from "@/services/settings";
import { getThemePreference, setThemePreference, type ThemePreference } from "@/services/theme";

export type { SettingsAnchor, SettingsSection, SettingsTarget };

export type PendingSettingsAnchor = {
  anchor: SettingsAnchor;
  token: number;
};

export function useSettings() {
  const [section, setSection] = useState<SettingsSection>("general");
  const [pendingAnchor, setPendingAnchor] = useState<PendingSettingsAnchor | null>(null);
  const [scrollToTopToken, setScrollToTopToken] = useState(0);
  const nextAnchorToken = useRef(0);
  const [version, setVersion] = useState("");

  useEffect(() => {
    getAppVersion().then(setVersion).catch(console.error);
  }, []);

  const selectSection = useCallback((next: SettingsSection) => {
    setPendingAnchor(null);
    setSection(next);
    setScrollToTopToken((token) => token + 1);
  }, []);

  const navigateTo = useCallback((target: SettingsTarget) => {
    setSection(target.section);
    if (target.anchor) {
      nextAnchorToken.current += 1;
      setPendingAnchor({ anchor: target.anchor, token: nextAnchorToken.current });
    } else {
      setPendingAnchor(null);
      setScrollToTopToken((token) => token + 1);
    }
  }, []);

  const clearPendingAnchor = useCallback((token: number) => {
    setPendingAnchor((current) => (current?.token === token ? null : current));
  }, []);

  return {
    state: {
      section,
      pendingAnchor,
      scrollToTopToken,
      language: getLanguagePreference(),
      languages: LANGUAGES,
      systemLanguage: getSystemLanguage(),
      theme: getThemePreference(),
      version,
    },
    actions: {
      selectSection,
      navigateTo,
      clearPendingAnchor,
      selectLanguage(next: LanguagePreference) {
        setLanguagePreference(next);
      },
      selectTheme(next: ThemePreference) {
        setThemePreference(next);
      },
      restoreDefaults() {
        resetSettings();
        restoreNativeDefaults().catch(console.error);
      },
    },
  };
}

export type SettingsPanelModel = ReturnType<typeof useSettings>;
