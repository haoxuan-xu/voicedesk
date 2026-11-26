import { Children, useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { InformationCircleIcon } from "@hugeicons/core-free-icons";
import { AnimatePresence, motion } from "motion/react";
import { Card } from "@/components/ui/card";
import { ItemGroup, ItemSeparator } from "@/components/ui/item";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

export const ROW = "min-h-12 flex-nowrap rounded-none border-0 px-4 py-2";

const EASE = [0.22, 1, 0.36, 1] as const;

function TitleHint({ text }: { text: string }) {
  const [hovered, setHovered] = useState(false);
  const [pinned, setPinned] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!pinned) return;
    const handlePointerDown = (event: PointerEvent) => {
      if (triggerRef.current?.contains(event.target as Node)) return;
      setPinned(false);
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setPinned(false);
    };
    window.addEventListener("pointerdown", handlePointerDown, true);
    window.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", handlePointerDown, true);
      window.removeEventListener("keydown", handleKeyDown, true);
    };
  }, [pinned]);

  return (
    <Tooltip open={pinned || hovered} onOpenChange={setHovered}>
      <TooltipTrigger
        ref={triggerRef}
        type="button"
        aria-label={text}
        aria-expanded={pinned || hovered}
        onClick={() => setPinned((current) => !current)}
        className="inline-flex size-4 shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground/80 transition-colors hover:text-foreground focus-visible:outline-none"
      >
        <HugeiconsIcon icon={InformationCircleIcon} strokeWidth={1.7} className="size-3.5" />
      </TooltipTrigger>
      <TooltipContent
        side="top"
        align="start"
        className="max-w-72 rounded-xl px-3 py-2 text-xs leading-relaxed"
      >
        {text}
      </TooltipContent>
    </Tooltip>
  );
}

export function RowList({
  title,
  titleHint,
  description,
  action,
  className,
  children,
}: {
  title?: string;
  titleHint?: string;
  description?: string;
  action?: ReactNode;
  className?: string;
  children: ReactNode;
}) {
  const rows = Children.toArray(children) as ReactElement[];

  return (
    <motion.section
      layout="position"
      className={cn("flex flex-col gap-2", className)}
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -4 }}
      transition={{ duration: 0.24, ease: EASE }}
    >
      {title && (
        <div className="flex min-h-5 items-center justify-between gap-3 px-4">
          <div className={cn("min-w-0", description && "flex flex-col gap-0.5")}>
            <div className="flex items-center gap-1.5">
              <h2 className="truncate text-[13px] font-medium text-muted-foreground">{title}</h2>
              {titleHint && <TitleHint text={titleHint} />}
            </div>
            {description && (
              <p className="text-[12px] leading-[17px] text-muted-foreground/80">{description}</p>
            )}
          </div>
          {action && <div className="shrink-0">{action}</div>}
        </div>
      )}
      <Card size="sm" className="list-card gap-0 py-0">
        {/* The group spaces small rows apart by itself; here the lines do that. */}
        <ItemGroup className="gap-0 has-data-[size=sm]:gap-0">
          <AnimatePresence initial={true}>
            {rows.map((row, index) => (
              <motion.div
                key={row.key}
                layout="position"
                className="overflow-hidden"
                initial={{ opacity: 0, y: 4 }}
                animate={{
                  opacity: 1,
                  y: 0,
                  height: "auto",
                  transition: { duration: 0.22, ease: EASE, delay: Math.min(index, 7) * 0.02 },
                }}
                exit={{ opacity: 0, height: 0 }}
                transition={{ duration: 0.18, ease: EASE }}
              >
                {index > 0 && (
                  <div className="pl-4">
                    <ItemSeparator className="my-0 bg-foreground/6" />
                  </div>
                )}
                {row}
              </motion.div>
            ))}
          </AnimatePresence>
        </ItemGroup>
      </Card>
    </motion.section>
  );
}
