import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  HISTORY_SEEK_LARGE_STEP_MS,
  HISTORY_SEEK_STEP_MS,
  HISTORY_WAVEFORM_PRELOAD_MARGIN_PX,
  historyPlayback,
} from "@/services/historyPlayback";

export function useAudioPlayback({
  id,
  durationMs,
  disabled,
  onError,
}: {
  id: string;
  durationMs: number;
  disabled: boolean;
  onError?: (error: unknown) => void;
}) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const snapshot = useSyncExternalStore(historyPlayback.subscribe, () =>
    historyPlayback.getSnapshot(id, durationMs),
  );
  const [livePositionMs, setLivePositionMs] = useState(snapshot.positionMs);
  const positionMs = snapshot.isPlaying ? livePositionMs : snapshot.positionMs;

  useEffect(() => {
    const load = () => {
      historyPlayback.ensureWaveform(id).catch(() => {});
    };
    const element = containerRef.current;
    if (!element || typeof IntersectionObserver === "undefined") {
      load();
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          observer.disconnect();
          load();
        }
      },
      { rootMargin: `${HISTORY_WAVEFORM_PRELOAD_MARGIN_PX}px` },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [id]);

  useEffect(() => {
    if (!snapshot.isPlaying) return;
    let frame = requestAnimationFrame(function step() {
      setLivePositionMs(historyPlayback.currentPositionMs(id, durationMs));
      frame = requestAnimationFrame(step);
    });
    return () => cancelAnimationFrame(frame);
  }, [snapshot.isPlaying, id, durationMs]);

  useEffect(() => {
    if (disabled) historyPlayback.pause(id);
  }, [disabled, id]);

  useEffect(
    () => () => {
      historyPlayback.pause(id);
    },
    [id],
  );

  const reportError = (error: unknown) => {
    if (onError) onError(error);
    else console.error(error);
  };

  const toggle = () => {
    setLivePositionMs(historyPlayback.currentPositionMs(id, durationMs));
    historyPlayback.toggle(id).catch(reportError);
  };

  const seek = (milliseconds: number) => {
    setLivePositionMs(milliseconds);
    historyPlayback.seek(id, milliseconds, durationMs).catch(reportError);
  };

  return {
    containerRef,
    isPlaying: snapshot.isPlaying,
    isLoading: snapshot.isLoading,
    positionMs,
    durationMs: snapshot.durationMs,
    waveform: snapshot.waveform,
    seekStepMs: HISTORY_SEEK_STEP_MS,
    seekLargeStepMs: HISTORY_SEEK_LARGE_STEP_MS,
    toggle,
    seek,
  };
}
