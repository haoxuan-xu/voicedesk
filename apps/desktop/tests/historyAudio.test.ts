import assert from "node:assert/strict";
import { test } from "node:test";
import {
  PlaybackController,
  type AudioPlaybackEngine,
  type DecodedAudio,
  type PlaybackHandle,
} from "../src/lib/audioPlayback.ts";
import { extractWaveform, flatWaveform, parseWavPcm16 } from "../src/lib/audioWaveform.ts";

function buildWavPcm16(
  samples: number[],
  sampleRate = 16_000,
  channels = 1,
  extraChunk?: { id: string; payload: Uint8Array },
): ArrayBuffer {
  const dataBytes = samples.length * 2;
  const extraLen = extraChunk
    ? 8 + extraChunk.payload.byteLength + (extraChunk.payload.byteLength % 2)
    : 0;
  const totalBytes = 44 + extraLen + dataBytes;
  const buffer = new ArrayBuffer(totalBytes);
  const view = new DataView(buffer);
  const writeAscii = (offset: number, text: string) => {
    for (let i = 0; i < text.length; i += 1) view.setUint8(offset + i, text.charCodeAt(i));
  };

  writeAscii(0, "RIFF");
  view.setUint32(4, totalBytes - 8, true);
  writeAscii(8, "WAVE");
  writeAscii(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, channels, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * channels * 2, true);
  view.setUint16(32, channels * 2, true);
  view.setUint16(34, 16, true);

  let offset = 36;
  if (extraChunk) {
    writeAscii(offset, extraChunk.id);
    view.setUint32(offset + 4, extraChunk.payload.byteLength, true);
    new Uint8Array(buffer, offset + 8, extraChunk.payload.byteLength).set(extraChunk.payload);
    offset += extraLen;
  }

  writeAscii(offset, "data");
  view.setUint32(offset + 4, dataBytes, true);
  let cursor = offset + 8;
  for (const sample of samples) {
    const pcm = Math.round(Math.max(-1, Math.min(1, sample)) * 32767);
    view.setInt16(cursor, pcm, true);
    cursor += 2;
  }
  return buffer;
}

class FakeEngine implements AudioPlaybackEngine {
  clockMs = 0;
  decodeCalls = 0;
  starts: { offsetMs: number; durationMs: number }[] = [];
  stops = 0;
  activeOnEnded: (() => void) | null = null;
  failDecode = false;

  async decode(bytes: ArrayBuffer): Promise<DecodedAudio> {
    this.decodeCalls += 1;
    if (this.failDecode) throw new Error("decode failed");
    const wav = parseWavPcm16(bytes);
    if (wav) {
      return {
        durationMs: wav.durationMs,
        waveform: extractWaveform(wav.samples, 8, 0.2),
      };
    }
    return {
      durationMs: 2_000,
      waveform: [0.3, 0.7, 1, 0.6, 0.4, 0.8, 0.5, 0.2],
    };
  }

  start(audio: DecodedAudio, offsetMs: number, onEnded: () => void): PlaybackHandle {
    this.starts.push({ offsetMs, durationMs: audio.durationMs });
    let stopped = false;
    this.activeOnEnded = () => {
      if (!stopped) onEnded();
    };
    return {
      stop: () => {
        if (!stopped) {
          stopped = true;
          this.stops += 1;
        }
      },
    };
  }

  nowMs(): number {
    return this.clockMs;
  }
}

test("parseWavPcm16 decodes mono, stereo, and extra chunks while rejecting invalid containers", () => {
  const mono = buildWavPcm16([0, 0.5, -0.5, 1], 8_000, 1);
  const parsedMono = parseWavPcm16(mono);
  assert.ok(parsedMono);
  assert.equal(parsedMono.sampleRate, 8_000);
  assert.equal(parsedMono.samples.length, 4);
  assert.ok(Math.abs(parsedMono.samples[1] - 0.5) < 0.001);
  assert.ok(Math.abs(parsedMono.samples[2] + 0.5) < 0.001);

  const withExtra = buildWavPcm16([0.5, -0.5, 0.5, 0.5], 16_000, 2, {
    id: "JUNK",
    payload: new Uint8Array([1, 2, 3]),
  });
  const parsedStereo = parseWavPcm16(withExtra);
  assert.ok(parsedStereo);
  assert.equal(parsedStereo.samples.length, 2);
  assert.ok(Math.abs(parsedStereo.samples[0]) < 0.001);
  assert.ok(Math.abs(parsedStereo.samples[1] - 0.5) < 0.001);

  assert.equal(parseWavPcm16(new ArrayBuffer(12)), null);
  assert.equal(parseWavPcm16(new TextEncoder().encode("not a wave file").buffer), null);
});

test("extractWaveform reflects real audio amplitude envelope and keeps silence flat", () => {
  assert.deepEqual(flatWaveform(4, 0.16), [0.16, 0.16, 0.16, 0.16]);
  assert.deepEqual(extractWaveform(new Float32Array(100), 6, 0.16), flatWaveform(6, 0.16));

  const samples = new Float32Array(400);
  for (let i = 0; i < 200; i += 1) samples[i] = i % 2 === 0 ? 0.8 : -0.8;
  const bars = extractWaveform(samples, 8, 0.2);
  assert.equal(bars.length, 8);
  for (let i = 0; i < 4; i += 1) assert.ok(bars[i] > 0.99, `expected peak on bar ${i}`);
  for (let i = 4; i < 8; i += 1) assert.equal(bars[i], 0.2);

  const reversed = new Float32Array(400);
  for (let i = 200; i < 400; i += 1) reversed[i] = i % 2 === 0 ? 0.8 : -0.8;
  assert.notDeepEqual(bars, extractWaveform(reversed, 8, 0.2));
});

test("PlaybackController loads real waveforms, plays, pauses, resumes, seeks, and switches entries", async () => {
  const wavA = buildWavPcm16(
    Array.from({ length: 16_000 }, (_, i) => (i < 8_000 ? 0.6 : 0)),
    16_000,
    1,
  );
  const wavB = buildWavPcm16(
    Array.from({ length: 32_000 }, (_, i) => (i >= 16_000 ? 0.4 : 0)),
    16_000,
    1,
  );
  const reads: string[] = [];
  const engine = new FakeEngine();
  const controller = new PlaybackController(
    async (id) => {
      reads.push(id);
      if (id === "a") return wavA;
      if (id === "b") return wavB;
      throw new Error("missing");
    },
    engine,
    { waveformBars: 8, waveformMinHeight: 0.2, maxCachedEntries: 4 },
  );

  await Promise.all([controller.ensureWaveform("a"), controller.ensureWaveform("a")]);
  assert.deepEqual(reads, ["a"]);
  assert.equal(engine.decodeCalls, 0);
  const snapA = controller.getSnapshot("a", 1_000);
  assert.equal(snapA.waveform[0], 1);
  assert.equal(snapA.waveform[7], 0.2);

  engine.clockMs = 100;
  await controller.toggle("a");
  assert.deepEqual(reads, ["a"]);
  assert.equal(engine.decodeCalls, 1);
  assert.equal(controller.getSnapshot("a", 1_000).isPlaying, true);

  engine.clockMs = 450;
  assert.equal(controller.currentPositionMs("a", 1_000), 350);
  await controller.toggle("a");
  assert.equal(controller.getSnapshot("a", 1_000).isPlaying, false);
  assert.equal(controller.getSnapshot("a", 1_000).positionMs, 350);

  engine.clockMs = 500;
  await controller.toggle("a");
  assert.equal(engine.starts.at(-1)?.offsetMs, 350);
  await controller.seek("a", 600, 1_000);
  assert.equal(engine.starts.at(-1)?.offsetMs, 600);

  engine.clockMs = 650;
  await controller.toggle("b");
  assert.equal(controller.getSnapshot("a", 1_000).isPlaying, false);
  assert.equal(controller.getSnapshot("a", 1_000).positionMs, 750);
  assert.equal(controller.getSnapshot("b", 2_000).isPlaying, true);

  engine.activeOnEnded?.();
  assert.equal(controller.getSnapshot("b", 2_000).isPlaying, false);
  assert.equal(controller.getSnapshot("b", 2_000).positionMs, 0);

  await controller.seek("b", 900, 2_000);
  assert.equal(controller.getSnapshot("b", 2_000).isPlaying, false);
  assert.equal(controller.getSnapshot("b", 2_000).positionMs, 900);
});

test("PlaybackController handles non-WAV fallback, errors, eviction, cache bounds, and load races", async () => {
  const nonWav = new TextEncoder().encode("custom-container").buffer;
  const wav = buildWavPcm16(
    Array.from({ length: 8_000 }, () => 0.5),
    8_000,
    1,
  );

  let resolveSlowRead: ((bytes: ArrayBuffer) => void) | null = null;
  const engine = new FakeEngine();
  let readCount = 0;
  const controller = new PlaybackController(
    async (id) => {
      readCount += 1;
      if (id === "slow") {
        return await new Promise<ArrayBuffer>((resolve) => {
          resolveSlowRead = resolve;
        });
      }
      if (id === "other-format") return nonWav;
      if (id === "missing") throw { reason: "notFound", permission: null };
      return wav;
    },
    engine,
    { waveformBars: 8, waveformMinHeight: 0.2, maxCachedEntries: 1 },
  );

  await controller.ensureWaveform("other-format");
  assert.equal(engine.decodeCalls, 1);
  assert.equal(controller.getSnapshot("other-format", 0).durationMs, 2_000);

  await assert.rejects(() => controller.toggle("missing"));
  assert.equal(controller.getSnapshot("missing", 1_000).isPlaying, false);
  assert.equal(controller.getSnapshot("missing", 1_000).isLoading, false);

  const slowPlay = controller.toggle("slow");
  await controller.toggle("fast");
  assert.equal(controller.getSnapshot("fast", 500).isPlaying, true);
  resolveSlowRead?.(wav);
  await slowPlay;
  assert.equal(controller.getSnapshot("slow", 500).isPlaying, false);
  assert.equal(controller.getSnapshot("fast", 500).isPlaying, true);

  controller.evict(["fast"]);
  assert.equal(controller.getSnapshot("fast", 500).isPlaying, false);
  const readsBefore = readCount;
  await controller.ensureWaveform("fast");
  assert.equal(readCount, readsBefore + 1);
});
