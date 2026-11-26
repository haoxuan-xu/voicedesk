import { Fragment, useState, type ReactNode } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  Cancel01Icon,
  Delete02Icon,
  Loading03Icon,
  Search01Icon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { filterModelsByQuery } from "@/lib/models";
import { cn } from "@/lib/utils";

const PROGRESS_RING_RADIUS = 5.5;
const PROGRESS_RING_CIRCUMFERENCE = 2 * Math.PI * PROGRESS_RING_RADIUS;
const MIN_VISIBLE_PROGRESS_PERCENT = 6;

export type ModelStatusIndicator =
  | { kind: "active" }
  | { kind: "ready" }
  | { kind: "idle" }
  | { kind: "unavailable" }
  | { kind: "downloading"; percent: number }
  | { kind: "paused"; percent: number }
  | { kind: "busy" };

export type ModelCatalogDeleteAction = {
  ariaLabel: string;
  confirmLabel?: string;
  cancelLabel?: string;
  onConfirm: () => void;
};

export type ModelCatalogRow = {
  id: string;
  name: string;
  searchTexts?: readonly (string | null | undefined)[];
  /** Optional leading indicator; omitted for lists that are not single-select. */
  indicator?: ModelStatusIndicator | null;
  meta?: string | null;
  metaTone?: "default" | "progress" | "muted";
  dimmed?: boolean;
  statusLabel?: string | null;
  statusTone?: "active" | "ready" | "muted";
  onActivate?: () => void;
  activateLabel?: string;
  trailingActions?: ReactNode;
  deleteAction?: ModelCatalogDeleteAction;
};

export type ModelCatalogSection = {
  id: string;
  title: string;
  rows: readonly ModelCatalogRow[];
};

export function ModelStatusDot({ indicator }: { indicator: ModelStatusIndicator }) {
  if (indicator.kind === "active") {
    return (
      <span
        aria-hidden="true"
        className="flex size-4 shrink-0 items-center justify-center"
        data-indicator="active"
      >
        <span className="size-2.5 rounded-full bg-tone-green" />
      </span>
    );
  }
  if (indicator.kind === "ready") {
    return (
      <span
        aria-hidden="true"
        className="flex size-4 shrink-0 items-center justify-center"
        data-indicator="ready"
      >
        <span className="size-2.5 rounded-full border-[1.75px] border-foreground/45" />
      </span>
    );
  }
  if (indicator.kind === "idle") {
    return (
      <span
        aria-hidden="true"
        className="flex size-4 shrink-0 items-center justify-center"
        data-indicator="idle"
      >
        <span className="size-2.5 rounded-full border-[1.5px] border-muted-foreground/45" />
      </span>
    );
  }
  if (indicator.kind === "unavailable") {
    return (
      <span
        aria-hidden="true"
        className="flex size-4 shrink-0 items-center justify-center"
        data-indicator="unavailable"
      >
        <span className="size-2.5 rounded-full border-[1.5px] border-muted-foreground/25" />
      </span>
    );
  }
  if (indicator.kind === "downloading" || indicator.kind === "paused") {
    const clamped = Math.max(
      MIN_VISIBLE_PROGRESS_PERCENT,
      Math.min(100, Math.round(indicator.percent)),
    );
    const dashOffset = PROGRESS_RING_CIRCUMFERENCE * (1 - clamped / 100);
    return (
      <span
        aria-hidden="true"
        className="flex size-4 shrink-0 items-center justify-center"
        data-indicator={indicator.kind}
      >
        <svg viewBox="0 0 16 16" className="size-4 -rotate-90">
          <circle
            cx="8"
            cy="8"
            r={PROGRESS_RING_RADIUS}
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            className="text-foreground/15"
          />
          <circle
            cx="8"
            cy="8"
            r={PROGRESS_RING_RADIUS}
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeDasharray={PROGRESS_RING_CIRCUMFERENCE}
            strokeDashoffset={dashOffset}
            className={cn(
              "transition-[stroke-dashoffset] duration-200",
              indicator.kind === "paused" ? "text-muted-foreground" : "text-tone-blue",
            )}
          />
        </svg>
      </span>
    );
  }
  return (
    <span
      aria-hidden="true"
      className="flex size-4 shrink-0 items-center justify-center text-tone-blue"
      data-indicator="busy"
    >
      <HugeiconsIcon icon={Loading03Icon} strokeWidth={2} className="size-3.5 animate-spin" />
    </span>
  );
}

export function ModelCatalogList({
  rows = [],
  sections,
  searchable = true,
  searchPlaceholder,
  emptyText,
  noMatchText,
  embedded = false,
  maxHeightClass,
  className,
}: {
  rows?: readonly ModelCatalogRow[];
  sections?: readonly ModelCatalogSection[];
  searchable?: boolean;
  searchPlaceholder?: string;
  emptyText: string;
  noMatchText?: string;
  embedded?: boolean;
  maxHeightClass?: string;
  className?: string;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [confirmingDeleteId, setConfirmingDeleteId] = useState<string | null>(null);
  const [hoveredRowId, setHoveredRowId] = useState<string | null>(null);

  const filterList = (items: readonly ModelCatalogRow[]) =>
    searchable
      ? filterModelsByQuery(items, query, (row) => [row.name, ...(row.searchTexts ?? [])])
      : [...items];

  const visibleSections = sections
    ? sections
        .map((section) => ({ ...section, rows: filterList(section.rows) }))
        .filter((section) => section.rows.length > 0)
    : null;
  const visibleRows = visibleSections ? visibleSections.flatMap((s) => s.rows) : filterList(rows);
  const totalSourceRows = sections
    ? sections.reduce((sum, section) => sum + section.rows.length, 0)
    : rows.length;

  const hasQuery = query.trim().length > 0;
  const activeConfirmId =
    confirmingDeleteId && visibleRows.some((row) => row.id === confirmingDeleteId)
      ? confirmingDeleteId
      : null;

  const placeholder = searchPlaceholder ?? t("settings.models.searchPlaceholder");
  const clearLabel = t("settings.models.searchClear");
  const noResults = noMatchText ?? t("settings.models.noSearchResults");

  const renderRow = (row: ModelCatalogRow) => {
    const isConfirming = activeConfirmId === row.id && Boolean(row.deleteAction);
    const isClickable = Boolean(row.onActivate) && !isConfirming;
    const showDeleteTrigger = Boolean(row.deleteAction) && hoveredRowId === row.id;

    const bodyContent = (
      <>
        {row.indicator && <ModelStatusDot indicator={row.indicator} />}
        <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2.5 gap-y-0.5">
          <span
            className={cn(
              "min-w-0 truncate text-[13.5px] leading-5 font-normal",
              row.dimmed ? "text-muted-foreground" : "text-foreground",
            )}
            title={row.name}
          >
            {row.name}
          </span>
          {row.meta && (
            <span
              className={cn(
                "text-[12.5px] leading-5 tabular-nums",
                row.metaTone === "progress"
                  ? "font-medium text-tone-blue"
                  : "text-muted-foreground",
              )}
            >
              {row.meta}
            </span>
          )}
        </span>
      </>
    );

    return (
      <li
        key={row.id}
        data-model-row={row.id}
        onMouseEnter={() => setHoveredRowId(row.id)}
        onMouseLeave={() => setHoveredRowId((current) => (current === row.id ? null : current))}
        className={cn(
          "model-catalog-row flex min-h-11 items-center justify-between gap-2 px-3 py-1.5",
          isClickable && "model-catalog-row-interactive",
        )}
      >
        {isClickable ? (
          <button
            type="button"
            aria-label={row.activateLabel ?? row.name}
            onClick={() => {
              setConfirmingDeleteId(null);
              row.onActivate?.();
            }}
            className="flex min-w-0 flex-1 cursor-pointer items-center gap-2.5 rounded-lg py-0.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            {bodyContent}
          </button>
        ) : (
          <div className="flex min-w-0 flex-1 items-center gap-2.5 py-0.5">{bodyContent}</div>
        )}

        <div className="flex shrink-0 items-center gap-1.5">
          {isConfirming && row.deleteAction ? (
            <>
              <Button
                type="button"
                variant="destructive"
                size="xs"
                className="h-7 px-2.5 text-[12px]"
                onClick={() => {
                  setConfirmingDeleteId(null);
                  setHoveredRowId(null);
                  row.deleteAction?.onConfirm();
                }}
              >
                {row.deleteAction.confirmLabel ?? t("settings.models.inlineDelete.confirm")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                className="h-7 px-2 text-[12px] text-muted-foreground"
                onClick={() => setConfirmingDeleteId(null)}
              >
                {row.deleteAction.cancelLabel ?? t("settings.models.inlineDelete.cancel")}
              </Button>
            </>
          ) : (
            <>
              {row.trailingActions}
              {showDeleteTrigger && row.deleteAction && (
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={row.deleteAction.ariaLabel}
                  title={row.deleteAction.ariaLabel}
                  className="size-7 cursor-pointer text-muted-foreground hover:text-destructive"
                  onClick={() => setConfirmingDeleteId(row.id)}
                >
                  <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} className="size-4" />
                </Button>
              )}
              {row.statusLabel && (
                <span
                  className={cn(
                    "px-1 text-[12.5px] whitespace-nowrap",
                    row.statusTone === "active"
                      ? "font-medium text-tone-green"
                      : row.statusTone === "ready"
                        ? "text-tone-green"
                        : "text-muted-foreground",
                  )}
                >
                  {row.statusLabel}
                </span>
              )}
            </>
          )}
        </div>
      </li>
    );
  };

  return (
    <div className={cn(!embedded && "model-catalog-box overflow-hidden rounded-2xl", className)}>
      {searchable && (
        <div className="model-catalog-search flex h-10 items-center gap-2 border-b border-foreground/6 px-3">
          <HugeiconsIcon
            icon={Search01Icon}
            strokeWidth={1.6}
            className="size-4 shrink-0 text-muted-foreground"
          />
          <input
            type="text"
            aria-label={placeholder}
            placeholder={placeholder}
            value={query}
            onChange={(event) => {
              setQuery(event.currentTarget.value);
              setConfirmingDeleteId(null);
            }}
            onKeyDown={(event) => {
              if (event.key === "Escape" && query) {
                event.stopPropagation();
                setQuery("");
                setConfirmingDeleteId(null);
              }
            }}
            className="h-full min-w-0 flex-1 bg-transparent text-[13.5px] text-foreground outline-none placeholder:text-muted-foreground"
          />
          {query && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={clearLabel}
              className="text-muted-foreground"
              onClick={() => {
                setQuery("");
                setConfirmingDeleteId(null);
              }}
            >
              <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-3.5" />
            </Button>
          )}
        </div>
      )}

      {visibleRows.length === 0 ? (
        <p className="px-3.5 py-5 text-center text-[13px] text-muted-foreground">
          {totalSourceRows === 0 || !hasQuery ? emptyText : noResults}
        </p>
      ) : (
        (() => {
          const listBody = visibleSections ? (
            <div onMouseLeave={() => setHoveredRowId(null)}>
              {visibleSections.map((section, sectionIndex) => (
                <Fragment key={section.id}>
                  <div
                    data-model-section={section.id}
                    className={cn(
                      "flex items-center justify-between bg-foreground/[0.025] px-3 py-1.5 text-[11.5px] font-medium text-muted-foreground",
                      sectionIndex > 0 && "border-t border-foreground/8",
                      "border-b border-foreground/6",
                    )}
                  >
                    <span>{section.title}</span>
                    <span className="tabular-nums opacity-75">{section.rows.length}</span>
                  </div>
                  <ul className="divide-y divide-foreground/6">{section.rows.map(renderRow)}</ul>
                </Fragment>
              ))}
            </div>
          ) : (
            <ul onMouseLeave={() => setHoveredRowId(null)} className="divide-y divide-foreground/6">
              {visibleRows.map(renderRow)}
            </ul>
          );
          return maxHeightClass ? (
            <ScrollArea className={maxHeightClass}>{listBody}</ScrollArea>
          ) : (
            listBody
          );
        })()
      )}
    </div>
  );
}
