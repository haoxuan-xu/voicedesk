import type { ReactNode } from "react";
import { Kbd, KbdGroup } from "@/components/ui/kbd";
import { cn } from "@/lib/utils";

export function Keys({
  keys,
  variant = "default",
  size = "sm",
}: {
  keys: readonly ReactNode[];
  variant?: "default" | "chip";
  size?: "sm" | "lg";
}) {
  if (variant === "chip") {
    return (
      <KbdGroup className={cn("shrink-0", size === "lg" ? "gap-3" : "gap-1.5")}>
        {keys.map((key, index) => (
          <Kbd
            key={index}
            className={cn(
              "hotkey-chip font-medium shadow-none",
              size === "lg"
                ? "hotkey-chip-lg h-12 min-w-12 px-3.5 text-base"
                : "h-7 min-w-7 px-2 text-[13px]",
            )}
          >
            {key}
          </Kbd>
        ))}
      </KbdGroup>
    );
  }

  return (
    <KbdGroup className="shrink-0">
      {keys.map((key, index) => (
        <Kbd
          key={index}
          className="h-7 min-w-8 rounded-md border border-input bg-background px-2 text-foreground shadow-[0_1.5px_0_var(--color-input)]"
        >
          {key}
        </Kbd>
      ))}
    </KbdGroup>
  );
}
