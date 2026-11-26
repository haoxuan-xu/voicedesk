import { useCallback, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { useDictation, useDictationEvents, useOpenSettingsRequests } from "@/hooks/useDictation";
import { resolveShowOverlay, shouldShowPermissionToast } from "@/lib/overlay";
import {
  canRetryPortalPermission,
  copiedCapsuleNotice,
  shortcutsStoppedPermission,
} from "@/lib/platformCapabilities";
import { describeLlmUnavailable, describeProblem } from "@/lib/problem";
import {
  normalizeOpenSettingsTarget,
  noticeToastId,
  settingsTargetForNotice,
  type SettingsTarget,
} from "@/lib/settingsSections";
import type { DictationEvent } from "@/services/dictation";

const UNAVAILABLE = "dictation-unavailable";
const HISTORY_UNAVAILABLE = "dictation-history-unavailable";

export function Notices({ onOpenSettings }: { onOpenSettings: (target?: SettingsTarget) => void }) {
  const { t } = useTranslation();
  const { state, actions, initialShowOverlay } = useDictation();
  const showOverlay = resolveShowOverlay(state.settings?.showOverlay, initialShowOverlay);

  useEffect(() => {
    if (state.failure) {
      toast.error(t("dictation.unavailable"), {
        id: UNAVAILABLE,
        description: describeProblem(state.failure),
        duration: Infinity,
      });
    }
  }, [state.failure, t]);

  useEffect(() => {
    if (state.historyFailure) {
      toast.warning(t("history.unavailable.title"), {
        id: HISTORY_UNAVAILABLE,
        description: t("history.unavailable.description", {
          reason: describeProblem(state.historyFailure),
        }),
      });
    }
  }, [state.historyFailure, t]);

  useOpenSettingsRequests(
    useCallback(
      (section) => {
        onOpenSettings(normalizeOpenSettingsTarget(section));
      },
      [onOpenSettings],
    ),
  );

  useDictationEvents(
    useCallback(
      (event: DictationEvent) => {
        switch (event.kind) {
          case "failed": {
            const recoverable = event.text?.trim() ? event.text : null;
            if (event.mode === "ask" && recoverable) {
              break;
            }
            const reason = describeProblem(event.problem);
            const title =
              event.problem.reason === "textInjection"
                ? t("dictation.failed")
                : recoverable
                  ? t("dictation.failedWithOriginal")
                  : t("dictation.error");
            const target = settingsTargetForNotice(event);
            toast.error(title, {
              description:
                recoverable && !state.historyFailure
                  ? t("dictation.savedToHistory", { reason })
                  : reason,
              action: recoverable
                ? {
                    label: t("dictation.copyOriginal"),
                    onClick: () => {
                      void actions
                        .copyText(recoverable)
                        .then(() => toast.success(t("dictation.originalCopied")))
                        .catch(console.error);
                    },
                  }
                : target
                  ? {
                      label: t("dictation.openSettings"),
                      onClick: () => onOpenSettings(target),
                    }
                  : undefined,
            });
            break;
          }
          case "modelMissing": {
            const target = settingsTargetForNotice(event);
            toast.warning(t("dictation.modelMissing"), {
              id: noticeToastId(event),
              action: {
                label: t("dictation.openSettings"),
                onClick: () => onOpenSettings(target ?? undefined),
              },
            });
            break;
          }
          case "modelUnavailable": {
            const target = settingsTargetForNotice(event);
            toast.warning(describeProblem(event.problem), {
              id: noticeToastId(event),
              action: {
                label: t("dictation.openSettings"),
                onClick: () => onOpenSettings(target ?? undefined),
              },
            });
            break;
          }
          case "modeNotReady": {
            const target = settingsTargetForNotice(event);
            const isLoading =
              event.reason === "llmModelUnavailable" && event.unavailableReason === "modelNotReady";
            const message = isLoading
              ? t("dictation.modeNotReady.llmModelLoading")
              : event.mode === "ask" &&
                  (event.reason === "llmModelMissing" || event.reason === "llmModelUnavailable")
                ? t(`dictation.modeNotReady.ask.${event.reason}`)
                : t(`dictation.modeNotReady.${event.reason}`);
            const description =
              !isLoading && event.reason === "llmModelUnavailable" && event.unavailableReason
                ? describeLlmUnavailable(event.unavailableReason)
                : undefined;
            toast.warning(message, {
              id: noticeToastId(event),
              description,
              action: target
                ? {
                    label: t("dictation.openSettings"),
                    onClick: () => onOpenSettings(target),
                  }
                : undefined,
            });
            break;
          }
          case "recordingEnded": {
            toast.error(t("dictation.error"), {
              description: describeProblem(event.problem),
            });
            break;
          }
          case "microphoneNoSignal": {
            if (!showOverlay && event.active) {
              toast.warning(t("dictation.capsule.microphoneNoSignal"));
            }
            break;
          }
          case "completed": {
            if (!showOverlay && event.copied) {
              const key = copiedCapsuleNotice(
                state.capabilities.platform,
                event.pasteShortcut ?? null,
              );
              toast.info(t(`dictation.capsule.${key}`));
            }
            break;
          }
          case "shortcutShared": {
            if (!showOverlay) {
              toast.warning(t("dictation.capsule.shared"));
            }
            break;
          }
          case "error": {
            const trackedPermission = Boolean(
              event.problem.permission &&
              state.permissions.some((permission) => permission.kind === event.problem.permission),
            );
            if (!shouldShowPermissionToast(event.fromShortcut, showOverlay, trackedPermission)) {
              break;
            }
            const target = settingsTargetForNotice(event);
            const openPermission =
              event.problem.permission && !canRetryPortalPermission(event.problem.permission)
                ? event.problem.permission
                : null;
            toast.error(t("dictation.error"), {
              description: describeProblem(event.problem),
              action: openPermission
                ? {
                    label: t("dictation.openSettings"),
                    onClick: () => void actions.openPermissionSettings(openPermission),
                  }
                : canRetryPortalPermission(event.problem.permission)
                  ? {
                      label: t("dictation.retry"),
                      onClick: () => void actions.restart().catch(console.error),
                    }
                  : target
                    ? {
                        label: t("dictation.openSettings"),
                        onClick: () => onOpenSettings(target),
                      }
                    : undefined,
            });
            break;
          }
          case "shortcutsStopped": {
            const permission = shortcutsStoppedPermission(state.capabilities);
            toast.warning(t("dictation.shortcutsStopped"), {
              action: permission
                ? {
                    label: t("dictation.openSettings"),
                    onClick: () => void actions.openPermissionSettings(permission),
                  }
                : undefined,
            });
            break;
          }
          default:
        }
      },
      [
        t,
        onOpenSettings,
        actions,
        state.capabilities,
        state.historyFailure,
        state.permissions,
        showOverlay,
      ],
    ),
  );

  return null;
}
