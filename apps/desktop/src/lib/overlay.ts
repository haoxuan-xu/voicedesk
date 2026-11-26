export type OverlayPosition = "bottom" | "top";

export const OVERLAY_POSITIONS: readonly OverlayPosition[] = ["bottom", "top"];

export const MODEL_UNLOAD_ALWAYS = "always";
export const MODEL_UNLOAD_IMMEDIATE = "0";

export function isOverlayPosition(value: unknown): value is OverlayPosition {
  return value === "bottom" || value === "top";
}

export function resolveShowOverlay(saved: boolean | null | undefined, initial: boolean): boolean {
  return saved ?? initial;
}

export function resolveOverlayPosition(
  saved: string | null | undefined,
  initial: OverlayPosition,
): OverlayPosition {
  return isOverlayPosition(saved) ? saved : initial;
}

export function modelUnloadChoiceValue(secs: number | null | undefined): string {
  return secs == null ? MODEL_UNLOAD_ALWAYS : String(secs);
}

export function parseModelUnloadChoice(value: string): number | null {
  return value === MODEL_UNLOAD_ALWAYS ? null : Number(value);
}

export function buildModelUnloadChoices(
  choicesSecs: readonly number[],
  currentValue: string,
): string[] {
  const choices = [MODEL_UNLOAD_ALWAYS, MODEL_UNLOAD_IMMEDIATE, ...choicesSecs.map(String)];
  if (!choices.includes(currentValue)) choices.push(currentValue);
  return choices;
}

export function shouldShowPermissionToast(
  fromShortcut: boolean,
  showOverlay: boolean,
  trackedPermission: boolean,
): boolean {
  return !trackedPermission || (fromShortcut && !showOverlay);
}
