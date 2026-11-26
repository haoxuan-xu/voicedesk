import { extractWaveform, flatWaveform, parseWavPcm16 } from "./audioWaveform.ts";

export type DecodedAudio = {
  durationMs: number;
  waveform: number[];
  payload?: unknown;
};

export type PlaybackHandle = {
  stop: () => void;
};

export type AudioPlaybackEngine = {
  decode(bytes: ArrayBuffer): Promise<DecodedAudio>;
  start(
    audio: DecodedAudio,
    offsetMs: number,
    onEnded: () => void,
  ): Promise<PlaybackHandle> | PlaybackHandle;
  nowMs(): number;
};

export type PlaybackConfig = {
  waveformBars: number;
  waveformMinHeight: number;
  maxCachedEntries: number;
};

export type EntryPlaybackSnapshot = {
  isPlaying: boolean;
  isLoading: boolean;
  positionMs: number;
  durationMs: number;
  waveform: readonly number[];
};

function setBounded<K, V>(cache: Map<K, V>, key: K, value: V, maxEntries: number) {
  cache.delete(key);
  cache.set(key, value);
  while (cache.size > maxEntries) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

function touchBounded<K, V>(cache: Map<K, V>, key: K): V | undefined {
  const existing = cache.get(key);
  if (existing === undefined) return undefined;
  cache.delete(key);
  cache.set(key, existing);
  return existing;
}

export class PlaybackController {
  private readonly readAudio: (id: string) => Promise<ArrayBuffer>;
  private readonly engine: AudioPlaybackEngine;
  private readonly config: PlaybackConfig;
  private readonly defaultWaveform: readonly number[];

  private activeId: string | null = null;
  private loadingId: string | null = null;
  private activeHandle: PlaybackHandle | null = null;
  private startedAtMs = 0;
  private startedOffsetMs = 0;
  private generation = 0;

  private readonly positions = new Map<string, number>();
  private readonly durations = new Map<string, number>();
  private readonly waveforms = new Map<string, readonly number[]>();
  private readonly decodedCache = new Map<string, DecodedAudio>();
  private readonly rawBytesCache = new Map<string, ArrayBuffer>();
  private readonly pendingReads = new Map<string, Promise<ArrayBuffer>>();
  private readonly pendingWaveforms = new Map<string, Promise<void>>();
  private readonly listeners = new Set<() => void>();
  private readonly snapshots = new Map<string, EntryPlaybackSnapshot>();

  constructor(
    readAudio: (id: string) => Promise<ArrayBuffer>,
    engine: AudioPlaybackEngine,
    config: PlaybackConfig,
  ) {
    this.readAudio = readAudio;
    this.engine = engine;
    this.config = {
      waveformBars: Math.max(1, Math.floor(config.waveformBars)),
      waveformMinHeight: Math.max(0, Math.min(1, config.waveformMinHeight)),
      maxCachedEntries: Math.max(1, Math.floor(config.maxCachedEntries)),
    };
    this.defaultWaveform = flatWaveform(this.config.waveformBars, this.config.waveformMinHeight);
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private notify() {
    this.snapshots.clear();
    for (const listener of this.listeners) listener();
  }

  private durationFor(id: string, fallbackDurationMs = 0): number {
    return this.durations.get(id) ?? Math.max(0, fallbackDurationMs);
  }

  currentPositionMs(id: string, fallbackDurationMs = 0): number {
    const duration = this.durationFor(id, fallbackDurationMs);
    if (this.activeId === id && this.activeHandle !== null) {
      const elapsed = Math.max(0, this.engine.nowMs() - this.startedAtMs);
      const live = this.startedOffsetMs + elapsed;
      return duration > 0 ? Math.min(duration, live) : live;
    }
    const stored = this.positions.get(id) ?? 0;
    return duration > 0 ? Math.min(duration, stored) : stored;
  }

  getSnapshot(id: string, fallbackDurationMs: number): EntryPlaybackSnapshot {
    const cacheKey = `${id}:${fallbackDurationMs}`;
    const existing = this.snapshots.get(cacheKey);
    if (existing) return existing;
    const durationMs = this.durationFor(id, fallbackDurationMs);
    const snapshot: EntryPlaybackSnapshot = {
      isPlaying: this.activeId === id && this.activeHandle !== null,
      isLoading: this.loadingId === id,
      positionMs: this.currentPositionMs(id, fallbackDurationMs),
      durationMs,
      waveform: this.waveforms.get(id) ?? this.defaultWaveform,
    };
    this.snapshots.set(cacheKey, snapshot);
    return snapshot;
  }

  private fetchBytes(id: string): Promise<ArrayBuffer> {
    const cached = touchBounded(this.rawBytesCache, id);
    if (cached) return Promise.resolve(cached);
    const pending = this.pendingReads.get(id);
    if (pending) return pending;
    const request = this.readAudio(id)
      .then((bytes) => {
        setBounded(this.rawBytesCache, id, bytes, this.config.maxCachedEntries);
        return bytes;
      })
      .finally(() => {
        this.pendingReads.delete(id);
      });
    this.pendingReads.set(id, request);
    return request;
  }

  ensureWaveform(id: string): Promise<void> {
    if (this.waveforms.has(id)) return Promise.resolve();
    const pending = this.pendingWaveforms.get(id);
    if (pending) return pending;
    const task = (async () => {
      const bytes = await this.fetchBytes(id);
      if (this.waveforms.has(id)) return;
      const wav = parseWavPcm16(bytes);
      if (wav) {
        this.waveforms.set(
          id,
          extractWaveform(wav.samples, this.config.waveformBars, this.config.waveformMinHeight),
        );
        if (wav.durationMs > 0) this.durations.set(id, wav.durationMs);
        this.notify();
        return;
      }
      const decoded = await this.engine.decode(bytes);
      setBounded(this.decodedCache, id, decoded, this.config.maxCachedEntries);
      this.waveforms.set(id, decoded.waveform);
      if (decoded.durationMs > 0) this.durations.set(id, decoded.durationMs);
      this.notify();
    })().finally(() => {
      this.pendingWaveforms.delete(id);
    });
    this.pendingWaveforms.set(id, task);
    return task;
  }

  private async loadDecoded(id: string): Promise<DecodedAudio> {
    const cached = touchBounded(this.decodedCache, id);
    if (cached) return cached;
    const bytes = await this.fetchBytes(id);
    const decoded = await this.engine.decode(bytes);
    setBounded(this.decodedCache, id, decoded, this.config.maxCachedEntries);
    this.waveforms.set(id, decoded.waveform);
    if (decoded.durationMs > 0) this.durations.set(id, decoded.durationMs);
    return decoded;
  }

  private stopActive(preservePosition: boolean) {
    const id = this.activeId;
    const handle = this.activeHandle;
    if (id !== null && handle !== null && preservePosition) {
      this.positions.set(id, this.currentPositionMs(id));
    }
    this.activeId = null;
    this.activeHandle = null;
    if (handle) handle.stop();
  }

  pause(id?: string) {
    if (id !== undefined && this.activeId !== id && this.loadingId !== id) return;
    this.generation += 1;
    this.loadingId = null;
    this.stopActive(true);
    this.notify();
  }

  async toggle(id: string): Promise<void> {
    if (this.activeId === id && this.activeHandle !== null) {
      this.pause(id);
      return;
    }
    if (this.loadingId === id) {
      this.pause(id);
      return;
    }

    const generation = ++this.generation;
    this.stopActive(true);
    this.loadingId = id;
    this.notify();

    try {
      const decoded = await this.loadDecoded(id);
      if (this.generation !== generation) return;

      const duration = decoded.durationMs;
      const saved = this.positions.get(id) ?? 0;
      const offsetMs = duration > 0 && saved >= duration ? 0 : Math.max(0, saved);
      this.positions.set(id, offsetMs);

      const handle = await this.engine.start(decoded, offsetMs, () => {
        if (this.generation !== generation || this.activeId !== id) return;
        this.activeId = null;
        this.activeHandle = null;
        this.positions.set(id, 0);
        this.notify();
      });

      if (this.generation !== generation) {
        handle.stop();
        return;
      }

      this.activeId = id;
      this.activeHandle = handle;
      this.loadingId = null;
      this.startedOffsetMs = offsetMs;
      this.startedAtMs = this.engine.nowMs();
      this.notify();
    } catch (error) {
      if (this.generation === generation) {
        this.loadingId = null;
        this.activeId = null;
        this.activeHandle = null;
        this.notify();
      }
      throw error;
    }
  }

  async seek(id: string, positionMs: number, fallbackDurationMs = 0): Promise<void> {
    const duration = this.durationFor(id, fallbackDurationMs);
    const clamped = Math.max(0, duration > 0 ? Math.min(duration, positionMs) : positionMs);
    const wasPlaying = this.activeId === id && this.activeHandle !== null;

    if (!wasPlaying) {
      this.positions.set(id, clamped);
      this.notify();
      return;
    }

    const generation = ++this.generation;
    this.stopActive(false);

    if (duration > 0 && clamped >= duration) {
      this.positions.set(id, 0);
      this.notify();
      return;
    }

    this.positions.set(id, clamped);
    const decoded = await this.loadDecoded(id);
    if (this.generation !== generation) return;

    const handle = await this.engine.start(decoded, clamped, () => {
      if (this.generation !== generation || this.activeId !== id) return;
      this.activeId = null;
      this.activeHandle = null;
      this.positions.set(id, 0);
      this.notify();
    });

    if (this.generation !== generation) {
      handle.stop();
      return;
    }

    this.activeId = id;
    this.activeHandle = handle;
    this.startedOffsetMs = clamped;
    this.startedAtMs = this.engine.nowMs();
    this.notify();
  }

  evict(ids?: Iterable<string>) {
    if (!ids) {
      this.generation += 1;
      this.loadingId = null;
      this.stopActive(false);
      this.positions.clear();
      this.durations.clear();
      this.waveforms.clear();
      this.decodedCache.clear();
      this.rawBytesCache.clear();
      this.pendingReads.clear();
      this.pendingWaveforms.clear();
      this.notify();
      return;
    }
    let changed = false;
    for (const id of ids) {
      if (this.activeId === id || this.loadingId === id) {
        this.generation += 1;
        this.loadingId = null;
        this.stopActive(false);
        changed = true;
      }
      changed = this.positions.delete(id) || changed;
      changed = this.durations.delete(id) || changed;
      changed = this.waveforms.delete(id) || changed;
      changed = this.decodedCache.delete(id) || changed;
      changed = this.rawBytesCache.delete(id) || changed;
      changed = this.pendingReads.delete(id) || changed;
      changed = this.pendingWaveforms.delete(id) || changed;
    }
    if (changed) this.notify();
  }
}

export function createWebAudioEngine(
  config: Pick<PlaybackConfig, "waveformBars" | "waveformMinHeight">,
): AudioPlaybackEngine {
  let context: AudioContext | null = null;
  const getContext = () => {
    context ??= new AudioContext();
    return context;
  };

  return {
    async decode(bytes: ArrayBuffer): Promise<DecodedAudio> {
      const ctx = getContext();
      const buffer = await ctx.decodeAudioData(bytes.slice(0));
      const samples = buffer.numberOfChannels > 0 ? buffer.getChannelData(0) : new Float32Array(0);
      return {
        durationMs: Math.round(buffer.duration * 1000),
        waveform: extractWaveform(samples, config.waveformBars, config.waveformMinHeight),
        payload: buffer,
      };
    },
    async start(
      audio: DecodedAudio,
      offsetMs: number,
      onEnded: () => void,
    ): Promise<PlaybackHandle> {
      const ctx = getContext();
      if (ctx.state === "suspended") await ctx.resume();
      const buffer = audio.payload as AudioBuffer;
      const source = ctx.createBufferSource();
      source.buffer = buffer;
      source.connect(ctx.destination);
      let stoppedManually = false;
      source.onended = () => {
        source.disconnect();
        if (!stoppedManually) onEnded();
      };
      source.start(0, Math.max(0, offsetMs / 1000));
      return {
        stop() {
          stoppedManually = true;
          try {
            source.stop();
          } catch {}
          source.disconnect();
        },
      };
    },
    nowMs(): number {
      return context ? context.currentTime * 1000 : 0;
    },
  };
}
