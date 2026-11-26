import type { InsertMethod } from "../services/dictation.ts";

export type OutputMode = "paste" | "typing" | "copy";

export const OUTPUT_MODES: readonly OutputMode[] = ["paste", "typing", "copy"];

export function splitInsertMethod(method: InsertMethod): {
  mode: OutputMode;
  keepInClipboard: boolean;
} {
  switch (method) {
    case "paste-keeping-text":
      return { mode: "paste", keepInClipboard: true };
    case "paste-with-clipboard-restore":
      return { mode: "paste", keepInClipboard: false };
    case "simulated-typing":
      return { mode: "typing", keepInClipboard: false };
    case "copy-only":
      return { mode: "copy", keepInClipboard: false };
  }
}

export function combineInsertMethod(mode: OutputMode, keepInClipboard: boolean): InsertMethod {
  if (mode === "paste") {
    return keepInClipboard ? "paste-keeping-text" : "paste-with-clipboard-restore";
  }
  if (mode === "typing") {
    return "simulated-typing";
  }
  return "copy-only";
}
