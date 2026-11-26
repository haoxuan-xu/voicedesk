import { copiedCapsuleNotice, type CopiedCapsuleNotice } from "./platformCapabilities.ts";
import type { PermissionKind } from "./permissions.ts";
import type { Problem } from "./problem.ts";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "./systemHelpers.ts";
import type { DictationEvent } from "../services/dictation.ts";

export type CapsuleNoticeKey =
  | CopiedCapsuleNotice
  | "noModel"
  | "modeNotReady"
  | "modeNotReadyAsk"
  | "llmModelLoading"
  | "microphoneNoSignal"
  | "shared";

export type CapsuleNotice =
  | { kind: "key"; key: CapsuleNoticeKey }
  | { kind: "problem"; problem: Problem };

export type CapsuleProcessingLabel = "polishing" | "translating";

export type CapsuleView =
  | { kind: "listening"; levels: number[] }
  | { kind: "transcribing"; label?: CapsuleProcessingLabel }
  | { kind: "notice"; notice: CapsuleNotice }
  | { kind: "hidden" };

export type CapsuleEffect =
  | { kind: "listening"; preserveLevels?: boolean }
  | { kind: "transcribing"; label?: CapsuleProcessingLabel }
  | { kind: "notice"; notice: CapsuleNotice; persistent?: boolean }
  | { kind: "hide" }
  | { kind: "none" };

export type CapsuleNoticeExpiry =
  | { kind: "listening" }
  | { kind: "transcribing"; label?: CapsuleProcessingLabel }
  | { kind: "hideAndClose" };

export type CapsulePhase = "idle" | "recording" | "processing";

export type CapsuleState = {
  phase: CapsulePhase;
  platform: string;
  microphoneNoSignal: boolean;
  pendingRecordingEnded: Problem | null;
  processingLabel: CapsuleProcessingLabel | null;
};

export function createCapsuleState(platform = ""): CapsuleState {
  return {
    phase: "idle",
    platform,
    microphoneNoSignal: false,
    pendingRecordingEnded: null,
    processingLabel: null,
  };
}

export function stepCapsuleState(state: CapsuleState, event: DictationEvent): CapsuleEffect {
  if (event.kind === "state") {
    state.phase = event.state;
    if (event.state === "idle") {
      state.processingLabel = null;
    }
  }

  if (event.kind === "state" && event.state === "recording") {
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    return { kind: "listening" };
  }
  if (event.kind === "state" && event.state === "processing") {
    state.microphoneNoSignal = false;
    state.processingLabel = null;
    return { kind: "transcribing" };
  }
  if (event.kind === "llmProcessing") {
    if (state.phase !== "processing") return { kind: "none" };
    const label: CapsuleProcessingLabel = event.mode === "translate" ? "translating" : "polishing";
    state.processingLabel = label;
    return { kind: "transcribing", label };
  }
  if (event.kind === "microphoneNoSignal") {
    if (state.phase !== "recording") return { kind: "none" };
    if (event.active) {
      state.microphoneNoSignal = true;
      return {
        kind: "notice",
        notice: { kind: "key", key: "microphoneNoSignal" },
        persistent: true,
      };
    }
    if (!state.microphoneNoSignal) return { kind: "none" };
    state.microphoneNoSignal = false;
    return { kind: "listening", preserveLevels: true };
  }
  if (event.kind === "recordingEnded") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = event.problem;
    state.processingLabel = null;
    return {
      kind: "notice",
      notice: { kind: "problem", problem: event.problem },
    };
  }
  if (event.kind === "completed") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.processingLabel = null;
    const endedProblem = state.pendingRecordingEnded;
    state.pendingRecordingEnded = null;
    if (event.copied) {
      return {
        kind: "notice",
        notice: {
          kind: "key",
          key: copiedCapsuleNotice(state.platform, event.pasteShortcut ?? null),
        },
      };
    }
    if (event.mode === "ask" && event.text.trim()) {
      return { kind: "hide" };
    }
    if (endedProblem) {
      return {
        kind: "notice",
        notice: { kind: "problem", problem: endedProblem },
      };
    }
    return { kind: "hide" };
  }
  if (event.kind === "failed") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    if (event.mode === "ask" && event.text?.trim()) {
      return { kind: "hide" };
    }
    return {
      kind: "notice",
      notice: { kind: "problem", problem: event.problem },
    };
  }
  if (event.kind === "cancelled") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    return { kind: "hide" };
  }
  if (event.kind === "modelMissing") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    return { kind: "notice", notice: { kind: "key", key: "noModel" } };
  }
  if (event.kind === "modelUnavailable") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    return { kind: "notice", notice: { kind: "problem", problem: event.problem } };
  }
  if (event.kind === "modeNotReady") {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    const key: CapsuleNoticeKey =
      event.reason === "llmModelUnavailable" && event.unavailableReason === "modelNotReady"
        ? "llmModelLoading"
        : event.mode === "ask"
          ? "modeNotReadyAsk"
          : "modeNotReady";
    return {
      kind: "notice",
      notice: { kind: "key", key },
    };
  }
  if (event.kind === "error" && event.fromShortcut) {
    state.phase = "idle";
    state.microphoneNoSignal = false;
    state.pendingRecordingEnded = null;
    state.processingLabel = null;
    return {
      kind: "notice",
      notice: { kind: "problem", problem: event.problem },
    };
  }
  if (event.kind === "shortcutShared" && state.phase === "idle") {
    return { kind: "notice", notice: { kind: "key", key: "shared" } };
  }
  return { kind: "none" };
}

export function expireCapsuleNotice(state: CapsuleState): CapsuleNoticeExpiry {
  if (state.phase === "recording") return { kind: "listening" };
  if (state.phase === "processing") {
    return state.processingLabel
      ? { kind: "transcribing", label: state.processingLabel }
      : { kind: "transcribing" };
  }
  return { kind: "hideAndClose" };
}

export function reduceCapsuleEvent(
  event: DictationEvent,
  context: { dictating: boolean; platform: string },
): CapsuleEffect {
  const state = createCapsuleState(context.platform);
  state.phase = context.dictating ? "recording" : "idle";
  return stepCapsuleState(state, event);
}

export type CapsuleTranslation =
  | { key: `dictation.capsule.${CapsuleNoticeKey}` }
  | { key: `dictation.capsule.errors.permissions.${PermissionKind}` }
  | { key: `dictation.capsule.errors.${Problem["reason"]}`; options: { version: string } };

export function capsuleNoticeTranslation(notice: CapsuleNotice): CapsuleTranslation {
  if (notice.kind === "key") {
    return { key: `dictation.capsule.${notice.key}` };
  }
  if (notice.problem.permission) {
    return { key: `dictation.capsule.errors.permissions.${notice.problem.permission}` };
  }
  return {
    key: `dictation.capsule.errors.${notice.problem.reason}`,
    options: { version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION },
  };
}
