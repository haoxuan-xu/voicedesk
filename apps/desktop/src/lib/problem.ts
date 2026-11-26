import i18n from "i18next";
import type en from "@/i18n/locales/en.json";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "@/lib/systemHelpers";
import type { PermissionKind } from "@/services/dictation";

export type Problem = {
  reason: Exclude<
    keyof typeof en.errors,
    "permissions" | "llmUnavailable" | "systemAudioUnavailable" | "unknown"
  >;
  permission: PermissionKind | null;
};

export type LlmUnavailableReason = keyof typeof en.errors.llmUnavailable;

export function isProblem(value: unknown): value is Problem {
  return typeof value === "object" && value !== null && "reason" in value;
}

export function describeProblem(error: unknown): string {
  if (!isProblem(error)) {
    console.error(error);
    return i18n.t("errors.unknown");
  }
  if (error.permission) return i18n.t(`errors.permissions.${error.permission}`);
  return i18n.t(`errors.${error.reason}`, { version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION });
}

export function describeLlmUnavailable(reason: LlmUnavailableReason): string {
  return i18n.t(`errors.llmUnavailable.${reason}`, {
    version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
  });
}
