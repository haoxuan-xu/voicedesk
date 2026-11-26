import { useEffect, useState } from "react";
import { Trans, useTranslation } from "react-i18next";
import { HotkeyKeys } from "@/components/shared/HotkeyKeys";
import { DEMO_BEAT_MS } from "@/lib/motion";
import { cn } from "@/lib/utils";
import type { Hotkey } from "@/services/dictation";

export function DemoSteps({ hotkey }: { hotkey: Hotkey }) {
  const { t } = useTranslation();
  const [lit, setLit] = useState(0);
  const mode = hotkey.triggerMode;
  const steps = [
    t("onboarding.shortcut.steps.click"),
    <Trans
      key="start"
      i18nKey={`onboarding.shortcut.steps.start.${mode}`}
      components={{ keys: <HotkeyKeys hotkey={hotkey} /> }}
    />,
    t(`onboarding.shortcut.steps.end.${mode}`),
  ];
  const count = steps.length;

  useEffect(() => {
    const timer = setInterval(() => setLit((step) => (step + 1) % count), DEMO_BEAT_MS);
    return () => clearInterval(timer);
  }, [count]);

  return (
    <ol className="grid grid-cols-3 gap-4 px-1">
      {steps.map((step, index) => (
        <li
          key={index}
          className={cn(
            "flex items-center gap-2 text-[13px] leading-[18px] transition-colors duration-300",
            index === lit ? "text-foreground" : "text-muted-foreground",
          )}
        >
          <span
            className={cn(
              "flex size-[18px] shrink-0 items-center justify-center rounded-full text-[11px] font-semibold transition-colors duration-300",
              index === lit ? "bg-primary text-primary-foreground" : "bg-foreground/8",
            )}
          >
            {index + 1}
          </span>
          {/* Even lines if it has to wrap, never one word alone on the second. */}
          <span className="inline-flex flex-wrap items-center gap-1 text-balance">{step}</span>
        </li>
      ))}
    </ol>
  );
}
