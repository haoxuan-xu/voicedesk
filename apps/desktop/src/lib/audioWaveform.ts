const WAV_MIN_BYTES = 44;
const PCM_FORMAT_TAG = 1;
const PCM16_BITS_PER_SAMPLE = 16;
const PCM16_MAX_MAGNITUDE = 32768;
const SILENCE_EPSILON = 1e-6;

export type ParsedWav = {
  samples: Float32Array;
  sampleRate: number;
  durationMs: number;
};

function readFourCc(view: DataView, offset: number): string {
  return String.fromCharCode(
    view.getUint8(offset),
    view.getUint8(offset + 1),
    view.getUint8(offset + 2),
    view.getUint8(offset + 3),
  );
}

export function parseWavPcm16(buffer: ArrayBuffer): ParsedWav | null {
  if (buffer.byteLength < WAV_MIN_BYTES) return null;
  const view = new DataView(buffer);
  if (readFourCc(view, 0) !== "RIFF" || readFourCc(view, 8) !== "WAVE") return null;

  let audioFormat = 0;
  let channels = 0;
  let sampleRate = 0;
  let bitsPerSample = 0;
  let dataOffset = -1;
  let dataBytes = 0;

  let offset = 12;
  while (offset + 8 <= buffer.byteLength) {
    const chunkId = readFourCc(view, offset);
    const chunkSize = view.getUint32(offset + 4, true);
    const bodyOffset = offset + 8;
    const available = buffer.byteLength - bodyOffset;
    const boundedSize = Math.min(chunkSize, available);

    if (chunkId === "fmt " && boundedSize >= 16) {
      audioFormat = view.getUint16(bodyOffset, true);
      channels = view.getUint16(bodyOffset + 2, true);
      sampleRate = view.getUint32(bodyOffset + 4, true);
      bitsPerSample = view.getUint16(bodyOffset + 14, true);
    } else if (chunkId === "data") {
      dataOffset = bodyOffset;
      dataBytes = boundedSize;
      break;
    }

    const advance = 8 + chunkSize + (chunkSize % 2);
    if (advance <= 0 || offset + advance > buffer.byteLength) break;
    offset += advance;
  }

  if (
    audioFormat !== PCM_FORMAT_TAG ||
    bitsPerSample !== PCM16_BITS_PER_SAMPLE ||
    channels < 1 ||
    sampleRate < 1 ||
    dataOffset < 0
  ) {
    return null;
  }

  const bytesPerFrame = channels * 2;
  const frameCount = Math.floor(dataBytes / bytesPerFrame);
  const samples = new Float32Array(frameCount);

  for (let frame = 0; frame < frameCount; frame += 1) {
    let sum = 0;
    const frameOffset = dataOffset + frame * bytesPerFrame;
    for (let channel = 0; channel < channels; channel += 1) {
      sum += view.getInt16(frameOffset + channel * 2, true) / PCM16_MAX_MAGNITUDE;
    }
    samples[frame] = sum / channels;
  }

  const durationMs = Math.round((frameCount / sampleRate) * 1000);
  return { samples, sampleRate, durationMs };
}

export function flatWaveform(bars: number, minHeight: number): number[] {
  const count = Math.max(0, Math.floor(bars));
  const clampedMin = Math.max(0, Math.min(1, minHeight));
  return Array.from({ length: count }, () => clampedMin);
}

export function extractWaveform(
  samples: ArrayLike<number>,
  bars: number,
  minHeight: number,
): number[] {
  const count = Math.max(0, Math.floor(bars));
  if (count === 0) return [];
  const clampedMin = Math.max(0, Math.min(1, minHeight));
  const total = samples.length;
  if (total === 0) return flatWaveform(count, clampedMin);

  const buckets = new Float64Array(count);
  let maxRms = 0;

  for (let index = 0; index < count; index += 1) {
    const start = Math.floor((index * total) / count);
    const end = Math.min(total, Math.max(start + 1, Math.floor(((index + 1) * total) / count)));
    let sumSquares = 0;
    let bucketCount = 0;
    for (let cursor = start; cursor < end; cursor += 1) {
      const value = samples[cursor];
      if (Number.isFinite(value)) {
        const clamped = Math.max(-1, Math.min(1, value));
        sumSquares += clamped * clamped;
      }
      bucketCount += 1;
    }
    const rms = bucketCount > 0 ? Math.sqrt(sumSquares / bucketCount) : 0;
    buckets[index] = rms;
    if (rms > maxRms) maxRms = rms;
  }

  if (maxRms <= SILENCE_EPSILON) return flatWaveform(count, clampedMin);

  const span = 1 - clampedMin;
  return Array.from(buckets, (rms) =>
    Math.max(clampedMin, Math.min(1, clampedMin + span * (rms / maxRms))),
  );
}
