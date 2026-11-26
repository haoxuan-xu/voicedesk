export type OutputTiming = "live" | "while-speaking" | "at-the-end";

export const OUTPUT_TIMINGS: readonly OutputTiming[] = ["live", "while-speaking", "at-the-end"];

export function resolveOutputTiming(
  saved: OutputTiming | null,
  initial: OutputTiming,
): OutputTiming {
  return saved && OUTPUT_TIMINGS.includes(saved) ? saved : initial;
}

export function showsLiveOutputNotice(timing: OutputTiming): boolean {
  return timing === "live";
}
