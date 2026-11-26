import { invoke } from "@tauri-apps/api/core";
import { app } from "../../../../product.conf.json";
import { PlaybackController, createWebAudioEngine } from "@/lib/audioPlayback";

export const HISTORY_WAVEFORM_BARS: number = app.history.waveformBars;
export const HISTORY_WAVEFORM_MIN_HEIGHT: number = app.history.waveformMinHeight;
export const HISTORY_WAVEFORM_PRELOAD_MARGIN_PX: number = app.history.waveformPreloadMarginPx;
export const HISTORY_SEEK_STEP_MS: number = app.history.seekStepMs;
export const HISTORY_SEEK_LARGE_STEP_MS: number = app.history.seekLargeStepMs;
export const HISTORY_AUDIO_CACHE_ENTRIES: number = app.history.audioCacheEntries;

export function readHistoryAudio(id: string): Promise<ArrayBuffer> {
  return invoke<ArrayBuffer>("read_history_audio", { id });
}

export const historyPlayback = new PlaybackController(
  readHistoryAudio,
  createWebAudioEngine({
    waveformBars: HISTORY_WAVEFORM_BARS,
    waveformMinHeight: HISTORY_WAVEFORM_MIN_HEIGHT,
  }),
  {
    waveformBars: HISTORY_WAVEFORM_BARS,
    waveformMinHeight: HISTORY_WAVEFORM_MIN_HEIGHT,
    maxCachedEntries: HISTORY_AUDIO_CACHE_ENTRIES,
  },
);
