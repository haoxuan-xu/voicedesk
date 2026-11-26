import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { PencilEdit02Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { HotkeyKeys } from "@/components/shared/HotkeyKeys";
import { Button } from "@/components/ui/button";
import {
  applyRecordedShortcut,
  initialRecorderState,
  recorderKeyDown,
  recorderKeyUp,
  recorderNativeKeyEvent,
  type NativeKeyCaptureEvent,
  type RecordedShortcut,
  type RecorderState,
  type RecorderStep,
  type ShortcutRejectReason,
} from "@/lib/hotkeyRecorder";
import {
  availableShortcutPresets,
  collidesWithAnyShortcut,
  createShortcutRecordingSession,
  sameShortcutKeys,
} from "@/lib/hotkeyRecorderSession";
import {
  isModifierName,
  supportsNativeShortcutRecording,
  type PlatformCapabilities,
} from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import type { Hotkey } from "@/services/dictation";
import { ShortcutCaptureDialog } from "./ShortcutCaptureDialog";

const RECORDER_ERROR_TOAST_ID = "shortcut-recorder-error";

function toRecordedShortcut(hotkey: Pick<Hotkey, "modifiers" | "key">): RecordedShortcut | null {
  const modifiers = hotkey.modifiers.filter(isModifierName);
  if (modifiers.length === 0 && !hotkey.key) return null;
  return { modifiers, key: hotkey.key };
}

export function HotkeyRecorder({
  actionLabel,
  hotkey,
  defaultShortcut = null,
  otherHotkeys = [],
  capabilities,
  pauseShortcuts,
  resumeShortcuts,
  startShortcutRecording,
  stopShortcutRecording,
  listenToShortcutCapture,
  onChange,
}: {
  actionLabel: string;
  hotkey: Hotkey;
  defaultShortcut?: RecordedShortcut | null;
  otherHotkeys?: readonly Pick<Hotkey, "modifiers" | "key">[];
  capabilities: PlatformCapabilities;
  pauseShortcuts: () => Promise<void>;
  resumeShortcuts: () => Promise<void>;
  startShortcutRecording: () => Promise<void>;
  stopShortcutRecording: () => Promise<void>;
  listenToShortcutCapture: (handler: (event: NativeKeyCaptureEvent) => void) => Promise<() => void>;
  onChange: (next: Hotkey) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [recording, setRecording] = useState(false);
  const [nativeFallback, setNativeFallback] = useState(false);
  const [previewModifiers, setPreviewModifiers] = useState<string[]>([]);
  const [draft, setDraft] = useState<RecordedShortcut | null>(() => toRecordedShortcut(hotkey));
  const stateRef = useRef<RecorderState>(initialRecorderState());
  const nativeReadyRef = useRef(false);
  const buttonRef = useRef<HTMLButtonElement>(null);

  const nativeSupported = supportsNativeShortcutRecording(capabilities);
  const useNativeCapture = nativeSupported && !nativeFallback;

  const handleNativeBeginError = useCallback((error: unknown) => {
    nativeReadyRef.current = false;
    setNativeFallback(true);
    toast.error(describeProblem(error), { id: RECORDER_ERROR_TOAST_ID });
  }, []);

  const session = useMemo(
    () =>
      createShortcutRecordingSession(
        nativeSupported
          ? {
              pauseShortcuts: startShortcutRecording,
              resumeShortcuts: stopShortcutRecording,
              onBeginError: handleNativeBeginError,
            }
          : { pauseShortcuts, resumeShortcuts },
      ),
    [
      handleNativeBeginError,
      nativeSupported,
      pauseShortcuts,
      resumeShortcuts,
      startShortcutRecording,
      stopShortcutRecording,
    ],
  );

  const effectiveCapabilities = useMemo(
    () =>
      useNativeCapture
        ? capabilities
        : {
            ...capabilities,
            shortcuts: { ...capabilities.shortcuts, nativeRecording: false },
          },
    [capabilities, useNativeCapture],
  );

  const presets = useMemo(
    () => availableShortcutPresets(effectiveCapabilities, otherHotkeys),
    [effectiveCapabilities, otherHotkeys],
  );

  useEffect(() => {
    return () => {
      void session.dispose();
    };
  }, [session]);

  const showRejection = useCallback(
    (reason: ShortcutRejectReason) => {
      toast.error(t(`settings.dictation.shortcut.recorder.errors.${reason}`), {
        id: RECORDER_ERROR_TOAST_ID,
      });
    },
    [t],
  );

  const finishRecordingUi = useCallback(() => {
    stateRef.current = initialRecorderState();
    nativeReadyRef.current = false;
    setPreviewModifiers([]);
    setNativeFallback(false);
    setRecording(false);
    const blurTrigger = () => {
      if (buttonRef.current && document.activeElement === buttonRef.current) {
        buttonRef.current.blur();
      }
    };
    blurTrigger();
    requestAnimationFrame(blurTrigger);
  }, []);

  const cancelRecording = useCallback(() => {
    finishRecordingUi();
    void session.cancel();
  }, [finishRecordingUi, session]);

  const stageDraftShortcut = useCallback(
    (shortcut: RecordedShortcut) => {
      if (collidesWithAnyShortcut(shortcut, otherHotkeys, capabilities)) {
        stateRef.current = initialRecorderState();
        setPreviewModifiers([]);
        showRejection("duplicateShortcut");
        return;
      }
      stateRef.current = initialRecorderState();
      setPreviewModifiers([]);
      setDraft(shortcut);
    },
    [capabilities, otherHotkeys, showRejection],
  );

  const applyStep = useCallback(
    (step: RecorderStep) => {
      if (step.kind === "cancel") {
        cancelRecording();
        return;
      }
      if (step.kind === "continue") {
        stateRef.current = step.state;
        setPreviewModifiers(step.state.recordedModifiers);
        return;
      }
      if (step.kind === "reject") {
        stateRef.current = step.state;
        setPreviewModifiers(step.state.recordedModifiers);
        showRejection(step.reason);
        return;
      }
      stageDraftShortcut(step.shortcut);
    },
    [cancelRecording, showRejection, stageDraftShortcut],
  );

  const applyStepRef = useRef(applyStep);
  applyStepRef.current = applyStep;
  const capabilitiesRef = useRef(capabilities);
  capabilitiesRef.current = capabilities;

  const clearDraft = useCallback(() => {
    stateRef.current = initialRecorderState();
    setPreviewModifiers([]);
    setDraft(null);
  }, []);
  const clearDraftRef = useRef(clearDraft);
  clearDraftRef.current = clearDraft;

  const saveDraft = useCallback(() => {
    if (!draft) return;
    if (collidesWithAnyShortcut(draft, otherHotkeys, capabilities)) {
      showRejection("duplicateShortcut");
      return;
    }
    finishRecordingUi();
    const next = applyRecordedShortcut(hotkey, draft, capabilities);
    void session.commit(() => onChange(next));
  }, [
    capabilities,
    draft,
    finishRecordingUi,
    hotkey,
    onChange,
    otherHotkeys,
    session,
    showRejection,
  ]);

  const resetDraft = useCallback(() => {
    if (!defaultShortcut) return;
    if (collidesWithAnyShortcut(defaultShortcut, otherHotkeys, capabilities)) {
      showRejection("duplicateShortcut");
      return;
    }
    stateRef.current = initialRecorderState();
    setPreviewModifiers([]);
    setDraft({ modifiers: [...defaultShortcut.modifiers], key: defaultShortcut.key });
  }, [capabilities, defaultShortcut, otherHotkeys, showRejection]);

  useEffect(() => {
    if (!recording) return;

    if (!nativeSupported) {
      void session.begin();
      return;
    }

    let cancelled = false;
    let unlisten: (() => void) | undefined;

    void (async () => {
      try {
        const stop = await listenToShortcutCapture((event) => {
          if (cancelled) return;
          if (
            event.kind === "key" &&
            event.pressed &&
            event.key.toLowerCase() === "backspace" &&
            event.heldModifiers.length === 0 &&
            stateRef.current.recordedModifiers.length === 0
          ) {
            clearDraftRef.current();
            return;
          }
          const step = recorderNativeKeyEvent(stateRef.current, event, capabilitiesRef.current);
          applyStepRef.current(step);
        });
        if (cancelled) {
          stop();
          return;
        }
        unlisten = stop;
      } catch (error) {
        if (!cancelled) {
          handleNativeBeginError(error);
        }
        return;
      }

      const started = await session.begin();
      if (cancelled) {
        unlisten?.();
        unlisten = undefined;
        return;
      }
      if (started) {
        nativeReadyRef.current = true;
      } else {
        unlisten?.();
        unlisten = undefined;
      }
    })();

    return () => {
      cancelled = true;
      nativeReadyRef.current = false;
      unlisten?.();
    };
  }, [handleNativeBeginError, listenToShortcutCapture, nativeSupported, recording, session]);

  useEffect(() => {
    if (!recording) return;

    const handleBlur = () => {
      cancelRecording();
    };

    if (useNativeCapture) {
      const suppressKeyDown = (event: KeyboardEvent) => {
        event.preventDefault();
        event.stopPropagation();
        if (!nativeReadyRef.current && event.code === "Escape") {
          cancelRecording();
        }
      };
      const suppressKeyUp = (event: KeyboardEvent) => {
        event.preventDefault();
        event.stopPropagation();
      };
      window.addEventListener("keydown", suppressKeyDown, true);
      window.addEventListener("keyup", suppressKeyUp, true);
      window.addEventListener("blur", handleBlur);
      return () => {
        window.removeEventListener("keydown", suppressKeyDown, true);
        window.removeEventListener("keyup", suppressKeyUp, true);
        window.removeEventListener("blur", handleBlur);
      };
    }

    const handleKeyDown = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (
        event.code === "Backspace" &&
        !event.ctrlKey &&
        !event.altKey &&
        !event.shiftKey &&
        !event.metaKey &&
        stateRef.current.heldModifiers.length === 0
      ) {
        clearDraft();
        return;
      }
      const step = recorderKeyDown(
        stateRef.current,
        {
          code: event.code,
          key: event.key,
          location: event.location,
          repeat: event.repeat,
          ctrlKey: event.ctrlKey,
          altKey: event.altKey,
          shiftKey: event.shiftKey,
          metaKey: event.metaKey,
        },
        capabilities,
      );
      applyStep(step);
    };

    const handleKeyUp = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      const step = recorderKeyUp(
        stateRef.current,
        {
          code: event.code,
          key: event.key,
          location: event.location,
          repeat: event.repeat,
          ctrlKey: event.ctrlKey,
          altKey: event.altKey,
          shiftKey: event.shiftKey,
          metaKey: event.metaKey,
        },
        capabilities,
      );
      applyStep(step);
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("keyup", handleKeyUp, true);
    window.addEventListener("blur", handleBlur);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("keyup", handleKeyUp, true);
      window.removeEventListener("blur", handleBlur);
    };
  }, [applyStep, cancelRecording, capabilities, clearDraft, recording, useNativeCapture]);

  const savedShortcut = toRecordedShortcut(hotkey);
  const canSave = draft !== null && !sameShortcutKeys(draft, savedShortcut);
  const canReset = defaultShortcut !== null && !sameShortcutKeys(draft, defaultShortcut);

  const openEditor = () => {
    stateRef.current = initialRecorderState();
    nativeReadyRef.current = false;
    setPreviewModifiers([]);
    setNativeFallback(false);
    setDraft(toRecordedShortcut(hotkey));
    setRecording(true);
  };

  return (
    <>
      <div className="inline-flex max-w-full items-center gap-2">
        {savedShortcut ? (
          <HotkeyKeys hotkey={savedShortcut} variant="chip" size="sm" />
        ) : (
          <span className="px-1 text-xs text-muted-foreground">
            {t("settings.dictation.shortcut.recorder.notSet")}
          </span>
        )}
        <Button
          ref={buttonRef}
          type="button"
          variant="ghost"
          size="icon-sm"
          data-recording={recording ? "true" : undefined}
          aria-label={t("settings.dictation.shortcut.recorder.changeLabel")}
          title={t("settings.dictation.shortcut.recorder.changeLabel")}
          className="size-7 cursor-pointer text-muted-foreground hover:text-foreground"
          onClick={openEditor}
        >
          <HugeiconsIcon icon={PencilEdit02Icon} strokeWidth={1.6} className="size-4" />
        </Button>
      </div>

      <ShortcutCaptureDialog
        open={recording}
        actionLabel={actionLabel}
        previewModifiers={previewModifiers}
        draft={draft}
        presets={presets}
        capabilities={capabilities}
        canReset={canReset}
        canSave={canSave}
        onSelectPreset={stageDraftShortcut}
        onReset={resetDraft}
        onCancel={cancelRecording}
        onSave={saveDraft}
      />
    </>
  );
}
