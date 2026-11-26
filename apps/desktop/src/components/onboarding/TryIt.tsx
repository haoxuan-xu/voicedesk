import { useCallback, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { HotkeyKeys } from "@/components/shared/HotkeyKeys";
import { Status } from "@/components/shared/Status";
import { Textarea } from "@/components/ui/textarea";
import { useDictation, useDictationEvents } from "@/hooks/useDictation";
import { resolveActiveAsrSelection } from "@/lib/models";
import { cn } from "@/lib/utils";
import type { DictationEvent, Hotkey } from "@/services/dictation";
import { describeProblem } from "@/lib/problem";

type Outcome =
  | { kind: "none" }
  | { kind: "done" }
  | { kind: "silent" }
  | { kind: "notTyped" }
  | { kind: "failed"; message: string };

export function TryIt({ hotkey }: { hotkey: Hotkey }) {
  const { t } = useTranslation();
  const { state } = useDictation();
  const [outcome, setOutcome] = useState<Outcome>({ kind: "none" });

  useDictationEvents(
    useCallback((event: DictationEvent) => {
      if (event.kind === "state" && event.state === "recording") setOutcome({ kind: "none" });
      else if (event.kind === "completed" && !event.text.trim()) setOutcome({ kind: "silent" });
      else if (event.kind === "completed") setOutcome({ kind: event.copied ? "notTyped" : "done" });
      else if (event.kind === "failed")
        setOutcome({ kind: "failed", message: describeProblem(event.problem) });
    }, []),
  );

  const mode = hotkey.triggerMode;
  const keys = <HotkeyKeys hotkey={hotkey} />;
  const selection = resolveActiveAsrSelection(
    state.settings,
    state.models,
    state.cloudAsrProviders,
    t,
  );
  const downloading = Object.values(state.progress)[0];
  const line = (() => {
    if (!selection?.ready) {
      if (!downloading) return { text: t("onboarding.try.noModel") };
      const percent = downloading.totalBytes
        ? Math.floor((downloading.downloadedBytes / downloading.totalBytes) * 100)
        : 0;
      return { text: t("onboarding.try.progress", { percent }) };
    }
    if (state.status === "recording") {
      return {
        text: <Trans i18nKey={`onboarding.try.speaking.${mode}`} components={{ keys }} />,
      };
    }
    if (state.status === "processing") return { text: t("onboarding.try.working") };
    if (outcome.kind === "done") return { text: t("onboarding.try.done"), done: true };
    if (outcome.kind === "silent") return { text: t("onboarding.try.silent"), wrong: true };
    if (outcome.kind === "notTyped") return { text: t("onboarding.try.notTyped"), wrong: true };
    if (outcome.kind === "failed") {
      return { text: t("onboarding.try.failed", { message: outcome.message }), wrong: true };
    }
    return { text: <Trans i18nKey={`onboarding.try.start.${mode}`} components={{ keys }} /> };
  })();

  return (
    <div className="flex flex-col gap-3">
      {/* One line tall whatever it says, so the box below never moves. */}
      <div className="flex h-8 items-center text-sm">
        {line.done ? (
          <Status>{line.text as string}</Status>
        ) : (
          <span
            className={cn(
              "inline-flex items-center gap-1",
              line.wrong ? "text-destructive" : "text-muted-foreground",
            )}
          >
            {line.text}
          </span>
        )}
      </div>
      <Textarea
        autoFocus
        aria-label={t("onboarding.try.title")}
        placeholder={t("onboarding.try.placeholder")}
        className="min-h-32"
      />
    </div>
  );
}
