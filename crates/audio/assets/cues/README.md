# Dictation Sound Cues

These three 48 kHz mono 16-bit PCM WAV files are originally synthesized for this repository:

- `start.wav` (95 ms): rising D5 -> A5 cue played when dictation recording starts.
- `stop.wav` (95 ms): falling A5 -> D5 cue played when dictation recording stops.
- `error.wav` (140 ms): low E4 -> B3 double pulse played on dictation errors.

## Provenance and License

- Source: generated deterministically by `scripts/sound-cues/generate.mjs` (no third-party audio samples).
- License: `AGPL-3.0-only` (same as the repository root `LICENSE`).
