#!/usr/bin/env node

import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SAMPLE_RATE = 48_000;
const PEAK_GAIN = 0.5; // -6 dBFS for gentle, non-fatiguing cues.
const FADE_OUT_MS = 5;

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const OUTPUT_DIR = resolve(REPO_ROOT, "crates", "audio", "assets", "cues");

function renderNote(buffer, { startMs, durationMs, freqHz, secondHarmonic, attackMs, decayTauMs, weight }) {
  const startSample = Math.round((startMs / 1000) * SAMPLE_RATE);
  const length = Math.round((durationMs / 1000) * SAMPLE_RATE);
  const attackSamples = Math.max(1, Math.round((attackMs / 1000) * SAMPLE_RATE));
  const decayTauSamples = (decayTauMs / 1000) * SAMPLE_RATE;

  for (let i = 0; i < length; i += 1) {
    const idx = startSample + i;
    if (idx < 0 || idx >= buffer.length) continue;
    const t = i / SAMPLE_RATE;
    const attack = i < attackSamples ? 0.5 * (1 - Math.cos((Math.PI * i) / attackSamples)) : 1;
    const decay = Math.exp(-i / decayTauSamples);
    const fundamental = Math.sin(2 * Math.PI * freqHz * t);
    const harmonic = Math.sin(2 * Math.PI * freqHz * 2 * t) * secondHarmonic;
    buffer[idx] += weight * attack * decay * (fundamental + harmonic);
  }
}

function synthesizeCue({ totalMs, notes }) {
  const length = Math.round((totalMs / 1000) * SAMPLE_RATE);
  const samples = new Float64Array(length);
  for (const note of notes) {
    renderNote(samples, note);
  }

  const fadeSamples = Math.min(length, Math.round((FADE_OUT_MS / 1000) * SAMPLE_RATE));
  for (let i = 0; i < fadeSamples; i += 1) {
    const idx = length - fadeSamples + i;
    const gain = 0.5 * (1 + Math.cos((Math.PI * (i + 1)) / fadeSamples));
    samples[idx] *= gain;
  }

  let sum = 0;
  for (let i = 0; i < length; i += 1) sum += samples[i];
  const mean = sum / length;
  let peak = 0;
  for (let i = 0; i < length; i += 1) {
    samples[i] -= mean;
    const mag = Math.abs(samples[i]);
    if (mag > peak) peak = mag;
  }
  const scale = peak > 0 ? PEAK_GAIN / peak : 0;
  for (let i = 0; i < length; i += 1) {
    samples[i] *= scale;
  }
  samples[0] = 0;
  samples[length - 1] = 0;
  return samples;
}

function encodeWavPcm16(samples) {
  const dataBytes = samples.length * 2;
  const buffer = Buffer.alloc(44 + dataBytes);
  buffer.write("RIFF", 0, "ascii");
  buffer.writeUInt32LE(36 + dataBytes, 4);
  buffer.write("WAVE", 8, "ascii");
  buffer.write("fmt ", 12, "ascii");
  buffer.writeUInt32LE(16, 16); // PCM format chunk size.
  buffer.writeUInt16LE(1, 20); // Linear PCM.
  buffer.writeUInt16LE(1, 22); // Mono.
  buffer.writeUInt32LE(SAMPLE_RATE, 24);
  buffer.writeUInt32LE(SAMPLE_RATE * 2, 28); // Byte rate.
  buffer.writeUInt16LE(2, 32); // Block align.
  buffer.writeUInt16LE(16, 34); // Bits per sample.
  buffer.write("data", 36, "ascii");
  buffer.writeUInt32LE(dataBytes, 40);

  for (let i = 0; i < samples.length; i += 1) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    const pcm = Math.round(clamped * 32767);
    buffer.writeInt16LE(pcm, 44 + i * 2);
  }
  return buffer;
}

const CUES = {
  start: {
    totalMs: 95,
    notes: [
      {
        startMs: 0,
        durationMs: 52,
        freqHz: 587.33,
        secondHarmonic: 0.14,
        attackMs: 2.5,
        decayTauMs: 24,
        weight: 0.85,
      },
      {
        startMs: 32,
        durationMs: 63,
        freqHz: 880.0,
        secondHarmonic: 0.1,
        attackMs: 2.5,
        decayTauMs: 30,
        weight: 1.0,
      },
    ],
  },
  stop: {
    totalMs: 95,
    notes: [
      {
        startMs: 0,
        durationMs: 50,
        freqHz: 880.0,
        secondHarmonic: 0.1,
        attackMs: 2.5,
        decayTauMs: 24,
        weight: 0.9,
      },
      {
        startMs: 32,
        durationMs: 63,
        freqHz: 587.33,
        secondHarmonic: 0.14,
        attackMs: 2.5,
        decayTauMs: 30,
        weight: 0.95,
      },
    ],
  },
  error: {
    totalMs: 140,
    notes: [
      {
        startMs: 0,
        durationMs: 56,
        freqHz: 329.63,
        secondHarmonic: 0.12,
        attackMs: 3,
        decayTauMs: 28,
        weight: 0.95,
      },
      {
        startMs: 72,
        durationMs: 68,
        freqHz: 246.94,
        secondHarmonic: 0.12,
        attackMs: 3,
        decayTauMs: 32,
        weight: 1.0,
      },
    ],
  },
};

mkdirSync(OUTPUT_DIR, { recursive: true });
for (const [name, spec] of Object.entries(CUES)) {
  const wav = encodeWavPcm16(synthesizeCue(spec));
  const outPath = resolve(OUTPUT_DIR, `${name}.wav`);
  writeFileSync(outPath, wav);
  console.log(`Generated ${name}.wav (${wav.length} bytes, ${spec.totalMs} ms)`);
}
