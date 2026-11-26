import type { DictationEvent } from "../services/dictation.ts";

export const SETTINGS_SECTIONS = [
  "general",
  "dictation",
  "speech",
  "llm",
  "advanced",
  "about",
] as const;

export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

export type SettingsAnchor = "speechModels" | "languageModels";

export type SettingsTarget = {
  section: SettingsSection;
  anchor?: SettingsAnchor;
};

export const MODEL_MISSING_TOAST_ID = "dictation-model-missing";
export const MODE_NOT_READY_TOAST_ID = "dictation-mode-not-ready";

export function normalizeOpenSettingsTarget(section: string): SettingsTarget {
  if (section === "models" || section === "ask" || section === "llm" || section === "translation") {
    return { section: "llm" };
  }
  if (section === "shortcuts") {
    return { section: "dictation" };
  }
  if (section === "speech") {
    return { section: "speech" };
  }
  if ((SETTINGS_SECTIONS as readonly string[]).includes(section)) {
    return { section: section as SettingsSection };
  }
  return { section: "general" };
}

export function noticeToastId(event: DictationEvent): string | undefined {
  switch (event.kind) {
    case "modelMissing":
    case "modelUnavailable":
      return MODEL_MISSING_TOAST_ID;
    case "modeNotReady":
      return MODE_NOT_READY_TOAST_ID;
    default:
      return undefined;
  }
}

export function settingsTargetForNotice(event: DictationEvent): SettingsTarget | null {
  switch (event.kind) {
    case "modelMissing":
    case "modelUnavailable":
      return { section: "speech" };
    case "modeNotReady":
      return event.reason === "llmModelUnavailable" && event.unavailableReason === "modelNotReady"
        ? null
        : { section: "llm" };
    case "failed":
      return event.problem.reason === "systemSpeechAssetMissing" ? { section: "speech" } : null;
    case "error":
      if (
        event.problem.reason === "secretMissing" ||
        event.problem.reason === "authenticationFailed" ||
        event.problem.reason === "systemSpeechAssetMissing"
      ) {
        return { section: "speech" };
      }
      return null;
    default:
      return null;
  }
}
