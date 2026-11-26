import { useEffect, useState } from "react";
import {
  createCapsuleState,
  expireCapsuleNotice,
  stepCapsuleState,
  type CapsuleNotice,
  type CapsuleView,
} from "@/lib/capsule";
import {
  CAPSULE_BAR_MIN_HEIGHT_PX,
  CAPSULE_BARS,
  CAPSULE_DOT_DELAY_MS,
  CAPSULE_LEVEL_FLOOR_DB,
  CAPSULE_LEVEL_FULL_DB,
  CAPSULE_NOTICE_MS,
  capsuleReady,
  getPlatformCapabilities,
  hideCapsule,
  listenToDictation,
  onCapsuleLevel,
  type DictationEvent,
} from "@/services/dictation";

function fill(level: number) {
  if (level <= 0) return 0;
  const decibels = 20 * Math.log10(level);
  const share =
    (decibels - CAPSULE_LEVEL_FLOOR_DB) / (CAPSULE_LEVEL_FULL_DB - CAPSULE_LEVEL_FLOOR_DB);
  return Math.min(1, Math.max(0, share));
}

export function useCapsule() {
  const [view, setView] = useState<CapsuleView>({ kind: "hidden" });

  useEffect(() => {
    let noticeTimer: ReturnType<typeof setTimeout> | undefined;
    const state = createCapsuleState();
    let latestLevels: number[] = Array(CAPSULE_BARS).fill(0);
    getPlatformCapabilities()
      .then((capabilities) => {
        state.platform = capabilities.platform;
      })
      .catch(console.error);
    const showNotice = (notice: CapsuleNotice, persistent = false) => {
      clearTimeout(noticeTimer);
      setView({ kind: "notice", notice });
      if (persistent) return;
      noticeTimer = setTimeout(() => {
        const next = expireCapsuleNotice(state);
        if (next.kind === "listening") {
          setView({ kind: "listening", levels: [...latestLevels] });
        } else if (next.kind === "transcribing") {
          setView(
            next.label ? { kind: "transcribing", label: next.label } : { kind: "transcribing" },
          );
        } else {
          setView({ kind: "hidden" });
          hideCapsule().catch(console.error);
        }
      }, CAPSULE_NOTICE_MS);
    };
    const onEvent = (event: DictationEvent) => {
      const effect = stepCapsuleState(state, event);
      switch (effect.kind) {
        case "listening":
          clearTimeout(noticeTimer);
          if (!effect.preserveLevels) {
            latestLevels = Array(CAPSULE_BARS).fill(0);
          }
          setView({ kind: "listening", levels: [...latestLevels] });
          break;
        case "transcribing":
          clearTimeout(noticeTimer);
          setView(
            effect.label ? { kind: "transcribing", label: effect.label } : { kind: "transcribing" },
          );
          break;
        case "notice":
          showNotice(effect.notice, effect.persistent);
          break;
        case "hide":
          clearTimeout(noticeTimer);
          setView({ kind: "hidden" });
          break;
        case "none":
          break;
      }
    };
    let stopEvents: (() => void) | undefined;
    let stopped = false;
    listenToDictation(onEvent)
      .then((stop) => {
        if (stopped) return stop();
        stopEvents = stop;
        return capsuleReady();
      })
      .catch(console.error);
    const stopLevels = onCapsuleLevel((level) => {
      latestLevels = [...latestLevels.slice(1), fill(level)];
      setView((current) =>
        current.kind === "listening" ? { kind: "listening", levels: [...latestLevels] } : current,
      );
    });
    return () => {
      stopped = true;
      clearTimeout(noticeTimer);
      stopEvents?.();
      stopLevels();
    };
  }, []);

  return { view, barMinHeightPx: CAPSULE_BAR_MIN_HEIGHT_PX, dotDelayMs: CAPSULE_DOT_DELAY_MS };
}
