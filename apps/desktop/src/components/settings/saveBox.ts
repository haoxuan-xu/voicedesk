import { toast } from "sonner";
import { describeProblem } from "@/lib/problem";
import type { DictationSettings } from "@/services/dictation";

export function saveBox(
  box: HTMLInputElement | HTMLTextAreaElement,
  saved: string,
  shown: string,
  change: Partial<DictationSettings>,
  update: (change: Partial<DictationSettings>) => Promise<void>,
) {
  box.value = shown;
  if (shown === saved) return;
  update(change).catch((error: unknown) => {
    box.value = saved;
    toast.error(describeProblem(error));
  });
}
