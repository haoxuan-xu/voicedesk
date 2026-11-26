import { normalizeLlmModelId, type LlmAvailabilityState } from "./correction.ts";
import { ASK_SHORTCUT_ID } from "./homeShortcuts.ts";
import type { PlatformCapabilities } from "./platformCapabilities.ts";
import type { Problem } from "./problem.ts";
import { resolvePlatformInitialHotkeys, type PlatformInitialHotkeys } from "./translation.ts";
import type { AskCardEvent } from "../services/askCard.ts";
import type { Hotkey, LlmModel, TriggerMode } from "../services/dictation.ts";

export function resolveInitialAskTriggerMode(
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): TriggerMode | null {
  const hotkeys = resolvePlatformInitialHotkeys(initialHotkeys, capabilities);
  if (!hotkeys) return null;
  return hotkeys.find((each) => each.id === ASK_SHORTCUT_ID)?.triggerMode ?? null;
}

export function unsetAskHotkey(
  initialHotkeys: PlatformInitialHotkeys,
  capabilities: Pick<PlatformCapabilities, "platform" | "shortcuts">,
): Hotkey | null {
  const triggerMode = resolveInitialAskTriggerMode(initialHotkeys, capabilities);
  if (!triggerMode) return null;
  return {
    id: ASK_SHORTCUT_ID,
    modifiers: [],
    key: null,
    triggerMode,
  };
}

export type AskInactiveReason =
  | "noModels"
  | "allUnavailable"
  | "noModelSelected"
  | "selectedUnavailable";

export type VisibleAskInactiveReason = "noModelSelected";

export function visibleAskInactiveReason(
  reason: AskInactiveReason | null,
): VisibleAskInactiveReason | null {
  return reason === "noModelSelected" ? reason : null;
}

export type AskSummary = {
  availability: LlmAvailabilityState;
  activeModelId: string | null;
  inactiveReason: AskInactiveReason | null;
};

export function summarizeAsk({
  models,
  selectedModelId,
}: {
  models: readonly Pick<LlmModel, "id" | "available">[];
  selectedModelId: string | null;
}): AskSummary {
  const availableModels = models.filter((model) => model.available);
  const availability: LlmAvailabilityState =
    models.length === 0 ? "none" : availableModels.length === 0 ? "allUnavailable" : "hasAvailable";

  const normalizedModel = normalizeLlmModelId(selectedModelId);
  const selectedAvailable =
    normalizedModel !== null && availableModels.some((model) => model.id === normalizedModel);
  const activeModelId = selectedAvailable ? normalizedModel : null;

  let inactiveReason: AskInactiveReason | null = null;
  if (availability === "none") {
    inactiveReason = "noModels";
  } else if (availability === "allUnavailable") {
    inactiveReason = "allUnavailable";
  } else if (normalizedModel === null) {
    inactiveReason = "noModelSelected";
  } else if (!selectedAvailable) {
    inactiveReason = "selectedUnavailable";
  }

  return { availability, activeModelId, inactiveReason };
}

export function isAskCardGenerating(event: AskCardEvent): boolean {
  return event.kind === "thinking" || event.kind === "streaming";
}

export function shouldAutoScrollAskBody(metrics: {
  scrollTop: number;
  clientHeight: number;
  scrollHeight: number;
  thresholdPx: number;
}): boolean {
  return metrics.scrollHeight - (metrics.scrollTop + metrics.clientHeight) <= metrics.thresholdPx;
}

export type AskCardDragElement = {
  closest?: (selector: string) => unknown;
  parentElement?: AskCardDragElement | null;
  clientHeight?: number;
  scrollHeight?: number;
  clientWidth?: number;
  offsetWidth?: number;
  clientLeft?: number;
  getBoundingClientRect?: () => { left: number };
};

export type AskCardDragTarget = AskCardDragElement | null;

export type AskCardDragMouseEvent = {
  button: number;
  detail: number;
  clientX?: number;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  target: AskCardDragTarget;
  currentTarget?: AskCardDragTarget;
};

const ASK_CARD_NO_DRAG_SELECTOR =
  "button, a, input, select, textarea, [role='button'], [data-no-drag]";

function isOnVerticalScrollbar(
  start: AskCardDragElement | null,
  stopAt: AskCardDragTarget | undefined,
  clientX: number,
): boolean {
  let current: AskCardDragElement | null = start;
  while (current) {
    if (
      typeof current.scrollHeight === "number" &&
      typeof current.clientHeight === "number" &&
      typeof current.offsetWidth === "number" &&
      typeof current.clientWidth === "number" &&
      typeof current.getBoundingClientRect === "function" &&
      current.scrollHeight > current.clientHeight &&
      current.offsetWidth > current.clientWidth
    ) {
      const innerLeft = current.getBoundingClientRect().left + (current.clientLeft ?? 0);
      if (clientX < innerLeft || clientX >= innerLeft + current.clientWidth) {
        return true;
      }
    }
    if (current === stopAt) break;
    current = current.parentElement ?? null;
  }
  return false;
}

export function shouldStartAskCardDrag(event: AskCardDragMouseEvent): boolean {
  if (event.button !== 0 || event.detail !== 1) return false;
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return false;
  const target = event.target;
  const element =
    target && typeof target.closest === "function"
      ? target
      : target?.parentElement && typeof target.parentElement.closest === "function"
        ? target.parentElement
        : null;
  if (element?.closest?.(ASK_CARD_NO_DRAG_SELECTOR)) return false;
  if (
    typeof event.clientX === "number" &&
    isOnVerticalScrollbar(element, event.currentTarget, event.clientX)
  ) {
    return false;
  }
  return true;
}

export function parseAskCardPreviewState(search: string): AskCardEvent | null {
  const params = new URLSearchParams(search);
  const mode = params.get("preview");
  if (!mode) return null;
  const question = params.get("q") ?? "";
  const answer = params.get("a") ?? "";

  switch (mode) {
    case "thinking":
      return { kind: "thinking", question };
    case "streaming":
      return { kind: "streaming", question, answer };
    case "done":
      return { kind: "done", question, answer, truncated: false };
    case "truncated":
      return { kind: "done", question, answer, truncated: true };
    case "error":
      return {
        kind: "error",
        question,
        problem: {
          reason: (params.get("reason") as Problem["reason"] | null) ?? "secretMissing",
          permission: null,
        },
        canOpenSettings: params.get("openSettings") !== "false",
      };
    default:
      return null;
  }
}
