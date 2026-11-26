import { memo, useEffect, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  ArrowDown01Icon,
  BubbleChatSparkIcon,
  Copy01Icon,
  Delete02Icon,
  Download01Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  RefreshIcon,
  Tick02Icon,
  TranslateIcon,
} from "@hugeicons/core-free-icons";
import { AudioPlayer } from "@/components/history/AudioPlayer";
import { Deferred } from "@/components/shared/Deferred";
import { IconButton } from "@/components/shared/IconButton";
import { MenuButton } from "@/components/shared/MenuButton";
import { ROW } from "@/components/shared/RowList";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ButtonGroup } from "@/components/ui/button-group";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { Item, ItemActions, ItemContent, ItemMedia } from "@/components/ui/item";
import {
  canEditHistoryEntry,
  hasOriginalText,
  historyCopyText,
  isFailedHistoryEntry,
  resolveHistoryRowLayout,
  shouldShowNotInsertedBadge,
} from "@/lib/history";
import { cn } from "@/lib/utils";
import type { HistoryEntry } from "@/services/history";

type EntryLabels = {
  answer: string;
  translateBadge: string;
  originalLabel: string;
  copyOriginal: string;
  more: string;
  edit: string;
  copy: string;
  copied: string;
  retranscribe: string;
  retranscribing: string;
  exportRecording: string;
  delete: string;
  showMore: string;
  showLess: string;
  play: string;
  pause: string;
  position: string;
  notInserted: string;
  transcriptionFailed: string;
  transcriptionFailedNoAudio: string;
  interrupted: string;
  interruptedNoAudio: string;
};

export const EntryRow = memo(function EntryRow({
  entry,
  time,
  labels,
  isSelected,
  isFocused,
  isRetranscribing,
  onToggle,
  onShowAnswer,
  onEdit,
  onCopy,
  onCopyOriginal,
  onRetranscribe,
  onExportAudio,
  onAudioError,
  onDelete,
}: {
  entry: HistoryEntry;
  time: string;
  labels: EntryLabels;
  isSelected?: boolean;
  isFocused?: boolean;
  isRetranscribing?: boolean;
  onToggle: () => void;
  onShowAnswer: () => void;
  onEdit: () => void;
  onCopy: () => Promise<void>;
  onCopyOriginal: () => Promise<void>;
  onRetranscribe: () => void;
  onExportAudio: () => void;
  onAudioError: (error: unknown) => void;
  onDelete: () => void;
}) {
  const [isExpanded, setIsExpanded] = useState(false);
  const [isCopied, setIsCopied] = useState(false);

  useEffect(() => {
    if (!isCopied) return;
    const timer = setTimeout(() => setIsCopied(false), 1500);
    return () => clearTimeout(timer);
  }, [isCopied]);
  const showOriginal = hasOriginalText(entry);
  const isFailed = isFailedHistoryEntry(entry);
  const canCopy = Boolean(historyCopyText(entry).trim());
  const layout = resolveHistoryRowLayout(entry);
  const clamp = layout.isLong && !isExpanded ? "line-clamp-3" : undefined;

  const isPicking = isSelected !== undefined;

  const entryActions = (
    <ItemActions
      className={cn(
        "ml-auto shrink-0 opacity-0 transition-[opacity,translate] duration-150 ease-out translate-x-1 group-hover/item:translate-x-0 group-hover/item:opacity-100 focus-within:translate-x-0 focus-within:opacity-100 has-aria-expanded:translate-x-0 has-aria-expanded:opacity-100",
        isPicking && "invisible",
      )}
    >
      {/* Tooltips and a menu for every row are costly to build, and no row shows them until
          it is pointed at. */}
      <Deferred>
        <ButtonGroup className="entry-actions rounded-full p-0.5">
          <IconButton
            size="icon-xs"
            icon={isCopied ? Tick02Icon : Copy01Icon}
            label={isCopied ? labels.copied : labels.copy}
            disabled={!canCopy}
            className={cn("size-6 [&_svg]:size-3.5!", isCopied && "text-tone-green")}
            onClick={() => {
              onCopy().then(() => setIsCopied(true), console.error);
            }}
          />
          <DropdownMenu>
            <MenuButton
              size="icon-xs"
              icon={MoreHorizontalIcon}
              label={labels.more}
              className="size-6 [&_svg]:size-3.5!"
            />
            <DropdownMenuContent align="end" className="min-w-44">
              {canEditHistoryEntry(entry) && (
                <DropdownMenuItem onClick={onEdit}>
                  <HugeiconsIcon icon={PencilEdit02Icon} strokeWidth={1.5} />
                  {labels.edit}
                </DropdownMenuItem>
              )}
              {showOriginal && (
                <DropdownMenuItem
                  onClick={() => {
                    onCopyOriginal().then(() => setIsCopied(true), console.error);
                  }}
                >
                  <HugeiconsIcon icon={Copy01Icon} strokeWidth={1.5} />
                  {labels.copyOriginal}
                </DropdownMenuItem>
              )}
              <DropdownMenuItem
                disabled={!entry.hasAudio || isRetranscribing}
                onClick={onRetranscribe}
              >
                <HugeiconsIcon icon={RefreshIcon} strokeWidth={1.5} />
                {isRetranscribing ? labels.retranscribing : labels.retranscribe}
              </DropdownMenuItem>
              <DropdownMenuItem disabled={!entry.hasAudio} onClick={onExportAudio}>
                <HugeiconsIcon icon={Download01Icon} strokeWidth={1.5} />
                {labels.exportRecording}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem variant="destructive" onClick={onDelete}>
                <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} />
                {labels.delete}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </ButtonGroup>
      </Deferred>
    </ItemActions>
  );

  return (
    <Item
      size="sm"
      data-history-id={entry.id}
      className={cn(
        ROW,
        "relative items-start py-3 transition-colors duration-300",
        isPicking && "cursor-pointer",
        isSelected && "bg-foreground/6",
        isFocused && "history-entry-focused",
      )}
      onClick={isPicking ? onToggle : undefined}
    >
      {/* Wide enough for a 12-hour time with its marker, such as 10:45 PM. */}
      <ItemMedia className="w-18 justify-start pt-0.5 text-[13px] whitespace-nowrap text-muted-foreground tabular-nums">
        {isPicking ? (
          <Checkbox
            aria-label={`${time} ${entry.text.slice(0, 40)}`}
            checked={isSelected}
            onCheckedChange={onToggle}
            onClick={(event) => event.stopPropagation()}
          />
        ) : (
          time
        )}
      </ItemMedia>
      <ItemContent className="min-w-0 gap-1.5">
        {isFailed ? (
          <p className="text-sm leading-[22px] text-muted-foreground">
            {isRetranscribing
              ? labels.retranscribing
              : entry.failedReason === "interrupted"
                ? entry.hasAudio
                  ? labels.interrupted
                  : labels.interruptedNoAudio
                : entry.hasAudio
                  ? labels.transcriptionFailed
                  : labels.transcriptionFailedNoAudio}
          </p>
        ) : (
          <p className={cn("text-sm leading-[22px] select-text", clamp)}>{entry.text}</p>
        )}
        {showOriginal && (
          <p
            aria-label={labels.originalLabel}
            className={cn(
              "history-original border-l-2 pl-2.5 text-[13px] leading-5 text-muted-foreground select-text",
              clamp,
            )}
          >
            {entry.originalText}
          </p>
        )}
        {entry.hasAudio && (
          <div className="flex items-center gap-3">
            <AudioPlayer
              id={entry.id}
              durationMs={entry.durationMs}
              disabled={isPicking}
              labels={{ play: labels.play, pause: labels.pause, position: labels.position }}
              onError={onAudioError}
            />
            {layout.actionsPlacement === "audio" && entryActions}
          </div>
        )}
        {layout.showMetaRow && (
          /* While rows are being picked the links are hidden, not removed, so no row changes height. */
          <div className="flex h-7 items-center gap-3 text-xs text-muted-foreground tabular-nums">
            {entry.kind === "translate" && (
              <Badge
                variant="secondary"
                className="history-mode-badge history-mode-translate h-5 gap-1 px-2 text-[11px] font-medium"
              >
                <HugeiconsIcon icon={TranslateIcon} strokeWidth={1.8} className="size-3" />
                {labels.translateBadge}
              </Badge>
            )}
            {entry.app && <span>{entry.app}</span>}
            {shouldShowNotInsertedBadge(entry) && <span>{labels.notInserted}</span>}
            {entry.answer && (
              <Button
                variant="secondary"
                size="xs"
                className={cn("history-meta-action answer-action", isPicking && "invisible")}
                onClick={onShowAnswer}
              >
                <HugeiconsIcon
                  icon={BubbleChatSparkIcon}
                  strokeWidth={1.8}
                  data-icon="inline-start"
                />
                {labels.answer}
              </Button>
            )}
            {layout.isLong && (
              <Button
                variant="ghost"
                size="xs"
                aria-expanded={isExpanded}
                className={cn("history-meta-action expand-action", isPicking && "invisible")}
                onClick={() => setIsExpanded((current) => !current)}
              >
                {isExpanded ? labels.showLess : labels.showMore}
                <HugeiconsIcon
                  icon={ArrowDown01Icon}
                  strokeWidth={1.8}
                  data-icon="inline-end"
                  className={cn("transition-transform duration-150", isExpanded && "rotate-180")}
                />
              </Button>
            )}
            {layout.actionsPlacement === "meta" && entryActions}
          </div>
        )}
      </ItemContent>
    </Item>
  );
}, sameRow);

function sameRow(
  before: {
    entry: HistoryEntry;
    time: string;
    labels: EntryLabels;
    isSelected?: boolean;
    isFocused?: boolean;
    isRetranscribing?: boolean;
  },
  after: {
    entry: HistoryEntry;
    time: string;
    labels: EntryLabels;
    isSelected?: boolean;
    isFocused?: boolean;
    isRetranscribing?: boolean;
  },
) {
  return (
    before.entry === after.entry &&
    before.time === after.time &&
    before.labels === after.labels &&
    before.isSelected === after.isSelected &&
    before.isFocused === after.isFocused &&
    before.isRetranscribing === after.isRetranscribing
  );
}
