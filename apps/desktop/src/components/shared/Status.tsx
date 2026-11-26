import { HugeiconsIcon } from "@hugeicons/react";
import { CheckmarkCircle02Icon } from "@hugeicons/core-free-icons";

export function Status({ children }: { children: string }) {
  return (
    <span className="flex h-8 items-center gap-1.5 text-[13px] font-medium text-tone-green">
      <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={1.8} className="size-4" />
      {children}
    </span>
  );
}
