import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { app } from "../../../../product.conf.json";
import type { Problem } from "@/lib/problem";

export type AskCardEvent =
  | { kind: "hidden" }
  | { kind: "thinking"; question: string }
  | { kind: "streaming"; question: string; answer: string }
  | { kind: "done"; question: string; answer: string; truncated: boolean }
  | { kind: "error"; question: string; problem: Problem; canOpenSettings: boolean };

export const ASK_CARD_WIDTH: number = app.askCard.width;
export const ASK_CARD_MIN_HEIGHT: number = app.askCard.minHeight;
export const ASK_CARD_MAX_HEIGHT: number = app.askCard.maxHeight;
export const ASK_CARD_QUESTION_MAX_HEIGHT: number = app.askCard.questionMaxHeight;
export const ASK_CARD_COPIED_FEEDBACK_MS: number = app.askCard.copiedFeedbackMs;
export const ASK_CARD_AUTO_SCROLL_THRESHOLD_PX: number = app.askCard.autoScrollThresholdPx;
export const ASK_CARD_DOT_DELAY_MS: number = app.capsule.dotDelayMs;

export function askCardReady() {
  return invoke<AskCardEvent>("ask_card_ready");
}

export function hideAskCard() {
  return invoke<void>("hide_ask_card");
}

export function resizeAskCard(height: number) {
  return invoke<void>("resize_ask_card", { height });
}

export function startAskCardDrag() {
  return invoke<void>("start_ask_card_drag");
}

export function copyAskCardText(text: string) {
  return invoke<void>("copy_ask_card_text", { text });
}

export function openAskSettings(section: "ask" | "models") {
  return invoke<void>("open_ask_settings", { section });
}

export function listenToAskCard(handler: (event: AskCardEvent) => void): Promise<() => void> {
  return listen<AskCardEvent>("ask-card", ({ payload }) => handler(payload));
}

export function onOpenSettingsRequest(handler: (section: "ask" | "models") => void) {
  const unlisten = listen<{ section: string }>("open-settings", ({ payload }) => {
    if (payload.section === "ask" || payload.section === "models") {
      handler(payload.section);
    }
  });
  return () => void unlisten.then((stop) => stop());
}
