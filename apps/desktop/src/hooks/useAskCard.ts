import { useCallback, useEffect, useState } from "react";
import { parseAskCardPreviewState } from "@/lib/ask";
import {
  ASK_CARD_AUTO_SCROLL_THRESHOLD_PX,
  ASK_CARD_COPIED_FEEDBACK_MS,
  ASK_CARD_DOT_DELAY_MS,
  ASK_CARD_MAX_HEIGHT,
  ASK_CARD_MIN_HEIGHT,
  ASK_CARD_QUESTION_MAX_HEIGHT,
  ASK_CARD_WIDTH,
  askCardReady,
  copyAskCardText,
  hideAskCard,
  listenToAskCard,
  openAskSettings,
  resizeAskCard,
  startAskCardDrag,
  type AskCardEvent,
} from "@/services/askCard";
import { copyText } from "@/services/clipboard";

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function useAskCard() {
  const preview = !isTauriRuntime() ? parseAskCardPreviewState(window.location.search) : null;
  const [view, setView] = useState<AskCardEvent>(() => preview ?? { kind: "hidden" });
  const [copied, setCopied] = useState(false);

  const dismiss = useCallback(() => {
    setView({ kind: "hidden" });
    if (isTauriRuntime()) {
      hideAskCard().catch(console.error);
    }
  }, []);

  const copy = useCallback(async (text: string) => {
    if (!text) return;
    if (isTauriRuntime()) {
      try {
        await copyAskCardText(text);
        setCopied(true);
        return;
      } catch {}
    }
    await copyText(text);
    setCopied(true);
  }, []);

  const openSettings = useCallback((section: "ask" | "models") => {
    if (isTauriRuntime()) {
      openAskSettings(section).catch(console.error);
    }
  }, []);

  const reportHeight = useCallback((height: number) => {
    if (isTauriRuntime()) {
      resizeAskCard(height).catch(console.error);
    }
  }, []);

  const startDrag = useCallback(() => {
    if (isTauriRuntime()) {
      startAskCardDrag().catch(console.error);
    }
  }, []);

  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(false), ASK_CARD_COPIED_FEEDBACK_MS);
    return () => clearTimeout(timer);
  }, [copied]);

  useEffect(() => {
    if (view.kind === "hidden" || view.kind === "thinking") {
      setCopied(false);
    }
  }, [view.kind]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let stop: (() => void) | undefined;
    let disposed = false;

    listenToAskCard((event) => {
      if (!disposed) setView(event);
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
          return;
        }
        stop = unlisten;
        return askCardReady();
      })
      .then((snapshot) => {
        if (!disposed && snapshot) setView(snapshot);
      })
      .catch(console.error);

    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  useEffect(() => {
    if (view.kind === "hidden") return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        dismiss();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [dismiss, view.kind]);

  return {
    view,
    copied,
    isPreview: preview !== null,
    width: ASK_CARD_WIDTH,
    minHeight: ASK_CARD_MIN_HEIGHT,
    maxHeight: ASK_CARD_MAX_HEIGHT,
    questionMaxHeight: ASK_CARD_QUESTION_MAX_HEIGHT,
    autoScrollThresholdPx: ASK_CARD_AUTO_SCROLL_THRESHOLD_PX,
    dotDelayMs: ASK_CARD_DOT_DELAY_MS,
    dismiss,
    copy,
    openSettings,
    reportHeight,
    startDrag,
  };
}
