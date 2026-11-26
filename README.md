# VoiceDeck

> **Proprietary Software · Portfolio Inspection Only — All Rights Reserved**
>
> Copyright © 2026 Haoxuan Xu. All Rights Reserved.
>
> This repository is a sanitized portfolio snapshot published **exclusively for source-code inspection, technical architecture review, and recruitment evaluation**.
>
> - **Viewing only**: Accessing this repository does not grant permission to copy, modify, redistribute, deploy, or commercially use any part of this codebase. See [LICENSE](./LICENSE) for full terms.
> - **Not open source / Read-only snapshot**: Issues, pull requests, and external contributions are not accepted, and no ongoing maintenance or support is offered here.

---

## Overview

**VoiceDeck** is a cross-platform local AI voice input and smart-processing desktop application (macOS, Windows, Linux) covering four end-to-end workflows:

1. **Voice Dictation** — Global shortcut trigger, VAD chunking during speech, local/system/cloud ASR with automatic fallback, filler cleanup, and active-window text insertion with on-demand clipboard restoration.
2. **Post-ASR Correction** — Local or cloud LLM cleanup with custom glossary injection and KV prefix caching.
3. **Voice Translation** — Local (`Hy-MT2-1.8B`), system, or cloud speech-to-text translation.
4. **Floating Ask Q&A** — Non-focus-stealing floating answer card with streaming LLM responses.

## Architecture

```text
Desktop UI (Tauri v2 · React 19 · TypeScript · Tailwind CSS)
        │  Tauri IPC & Events
┌───────▼────────────────────────────────────────────────────────────────┐
│ Rust Workspace (17 core crates + desktop shell)                        │
│  runtime ─► pipeline ─► audio (capture, resample, VAD, pause chunking) │
│                     ├─► text (cleanup, fillers, custom dictionary)     │
│                     ├─► storage (SQLite history + audio retention)     │
│                     └─► platform-{macos,windows,linux}                 │
│                         (global hotkeys, layout-aware paste, clipboard)│
└───────┬───────────────────────────────┬────────────────────────────────┘
        │ Subprocess IPC (isolated)     │ Native Bridge / HTTP
        ▼                               ▼
  engine-worker / llama-cpp-llm    Swift System Helpers (macOS)
  • sherpa-onnx (Qwen3-ASR,        • system-speech / system-translate
    SenseVoice, Whisper, Parakeet) • system-llm
  • llama.cpp (Qwen3-ASR 1.7B,     Cloud ASR / LLM fallback providers
    Qwen3.5-4B, Hy-MT2-1.8B, Metal)
```

### Key Engineering Decisions

- **Subprocess Engine Isolation**: Local ASR (`sherpa-onnx`, `llama.cpp`) and local LLM (`llama-cpp-llm`) run in dedicated worker processes so native runtime crashes or memory spikes never take down the desktop app.
- **KV Prefix Caching in `llama.cpp`**: System prompts and user dictionary terms are cached as reusable KV prefix snapshots across dictation turns, eliminating repeated prefill overhead on Metal GPU.
- **On-Demand Clipboard Restoration**: Instead of fixed-delay sleeps after simulated paste, the macOS platform layer watches pasteboard consumption and restores prior clipboard content only after the target app reads the text (or aborts restoration if another app overwrites the clipboard).
- **Layout-Aware Shortcut & Paste Handling**: Dynamically resolves the physical key for `Cmd+V` under non-QWERTY layouts and adapts shortcut/injection strategies across macOS, Windows, Linux X11, and Wayland.

## Measured Benchmarks (Apple M3, 24 GB Unified Memory)

### 1. Local LLM KV Prefix Caching (`Qwen3.5-4B-Q4_K_M`, Metal GPU)

| Scenario | Uncached TTFT | Cached TTFT (3 runs) | Reduction |
|---|---:|---|---:|
| Short sentence (15 chars) | 296.7 ms | 110.4 / 108.0 / 115.4 ms | **-62.5%** |
| Medium sentence (37 chars) | 357.2 ms | 216.3 / 216.6 / 237.9 ms | **-37.4%** |
| Short sentence + 50-term glossary | 1455.2 ms | 250.9 / 247.0 / 270.5 ms | **-82.4%** |
| Long paragraph + 50-term glossary | 2473.9 ms | 854.8 / 950.9 / 961.4 ms | **-62.7%** |

- **Hardware acceleration**: Metal GPU cuts 37-char TTFT by **3.5×** vs 4-thread CPU (`301.2 ms` cold / `199.2 ms` warm vs `1054.9 ms`).
- **End-to-end latency**: 10.4 s utterances complete in **0.70 s** post-speech wait via VAD chunking; `Hy-MT2-1.8B` warm translation runs at **66 tok/s** (**0.27–0.31 s** LLM time, sub-second end-to-end insertion).

### 2. Multilingual ASR Evaluation (FLEURS / ASCEND)

| Model / Engine | Mandarin | Cantonese | English |
|---|---:|---:|---:|
| `Qwen3-ASR 1.7B (Q8_0, llama.cpp)` | **2.59%** | **3.32%** | **3.83%** |
| `Qwen3-ASR 0.6B (int8, sherpa-onnx)` | 2.87% | 6.03% | 5.66% |
| macOS System Speech | 4.90% | 7.79% | 7.99% |

## Repository Structure

```text
voicedeck/
├── LICENSE                     # Portfolio Proprietary License v1.0 (All Rights Reserved)
├── README.md                   # Architecture overview and benchmarks
├── Cargo.toml                  # Rust workspace manifest
├── package.json                # pnpm workspace scripts
├── model-catalog.json          # Local ASR / LLM model catalog & SHA-256 metadata
├── product.conf.json           # Product configuration & prompt templates
├── apps/
│   └── desktop/                # Tauri v2 shell (src-tauri/) + React/TypeScript UI (src/)
├── crates/
│   ├── audio/                  # Microphone capture, resampling, VAD, pause chunking
│   ├── asr-local/              # Local ASR orchestration (sherpa-onnx, llama.cpp)
│   ├── asr-cloud/              # Cloud ASR adapters
│   ├── llm-local/              # Local LLM worker + KV prefix caching (llama.cpp)
│   ├── llm-cloud/              # OpenAI-compatible cloud LLM adapters
│   ├── engine-worker/          # Isolated ASR worker binary
│   ├── model-store/            # Model catalog, SHA-256 verification, cache reuse
│   ├── pipeline/               # End-to-end dictation / correction / translation pipeline
│   ├── runtime/                # Session lifecycle, hotkeys, fallback, history staging
│   ├── storage/                # SQLite history & dictionary persistence
│   ├── text/                   # Text cleanup, filler removal, glossary formatting
│   ├── configuration/          # Package & product configuration composition
│   ├── dictation-types/        # Shared domain types & error taxonomy
│   ├── dictation-api/          # Engine trait boundaries
│   └── platform-{macos,windows,linux}/ # OS-specific hotkeys, paste, clipboard, permissions
├── helpers/                    # macOS Swift bridges (system-speech, system-llm, system-translate)
└── scripts/                    # Engine library fetching, worker bundling, ASR evaluation scripts
```

## Tech Stack

- **Core & Systems**: Rust (Edition 2024), Tauri v2, Swift (macOS helpers), SQLite
- **Local AI Inference**: `llama.cpp` (Metal GPU, KV prefix caching), `sherpa-onnx`, GGUF quantization
- **Frontend**: React 19, TypeScript, Tailwind CSS v4, Vite, Node test runner

## Development, Testing & Packaging

### Prerequisites

- **Node.js** `24+` & **pnpm** `12`
- **Rust** stable toolchain (`cargo`, `rustfmt`, `clippy`)
- **macOS**: Xcode Command Line Tools (Swift compiler for `helpers/`)
- **Linux**: `libwebkit2gtk-4.1-dev`, `libasound2-dev`

### 1. Install Dependencies & Fetch Engine Libraries

```bash
pnpm install --frozen-lockfile
node scripts/engine-library/fetch.mjs
```

### 2. Run Desktop App in Dev Mode

```bash
# Builds engine-worker + llama-cpp-llm, starts Vite dev server and launches Tauri
pnpm dev
```

### 3. Lint, Format & Tests

```bash
# Frontend lint (oxlint), format check (oxfmt), JS/TS + Swift helper tests, and Vite build
pnpm check

# Rust format check, strict clippy, and full workspace unit/integration tests
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### 4. Build & Package Desktop Bundle

```bash
# macOS: build local VoiceDeck.app bundle (bundles workers, dylibs, Swift helpers & entitlements)
pnpm --filter ./apps/desktop bundle --bundles app

# Full platform installer bundle (macOS .app + .dmg, Windows NSIS/MSI, Linux AppImage/deb)
pnpm --filter ./apps/desktop bundle
```

Packaged outputs are written under `target/release/bundle/` (for example, `target/release/bundle/macos/VoiceDeck.app`).

---

*Disclaimer: This repository is NOT open source. Public visibility is strictly for portfolio review and recruitment assessment.*
