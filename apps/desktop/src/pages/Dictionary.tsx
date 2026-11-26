import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  Add01Icon,
  Cancel01Icon,
  CheckmarkSquare02Icon,
  Delete02Icon,
  Eraser01Icon,
  FileExportIcon,
  FileImportIcon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  SparklesIcon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { DictionaryStatus } from "@/components/dictionary/DictionaryStatus";
import { ImportPreviewDialog } from "@/components/dictionary/ImportPreviewDialog";
import { PendingReviewList } from "@/components/dictionary/PendingReviewList";
import { WordDialog } from "@/components/dictionary/WordDialog";
import { Page } from "@/components/layout/Page";
import { Deferred } from "@/components/shared/Deferred";
import { Filter } from "@/components/shared/Filter";
import { IconButton } from "@/components/shared/IconButton";
import { MenuButton } from "@/components/shared/MenuButton";
import { CONFIRM_DESTRUCTIVE, MessageDialog } from "@/components/shared/MessageDialog";
import { ROW, RowList } from "@/components/shared/RowList";
import { SearchField } from "@/components/shared/SearchField";
import { ON_BAR, ON_BAR_DANGER, SelectionBar } from "@/components/shared/SelectionBar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemMedia,
  ItemTitle,
} from "@/components/ui/item";
import { useDictionary, type DictionaryFilter } from "@/hooks/useDictionary";
import {
  defaultDictionaryExportFilename,
  summarizeImportOutcome,
  type DictionaryFileFormat,
} from "@/lib/dictionaryIo";
import { languageName } from "@/lib/languageName";
import { isAcceptAliasConflictProblem } from "@/lib/learning";
import { describeProblem } from "@/lib/problem";
import { cn } from "@/lib/utils";
import type { DictionaryWord } from "@/services/dictionary";

const FILTERS: readonly DictionaryFilter[] = ["all", "manual", "learned"];

function SourceBadge({ source, label }: { source: DictionaryWord["source"]; label: string }) {
  return (
    <Badge
      variant="secondary"
      className={cn("source-badge h-6 px-2.5 text-[11.5px]", `source-${source}`)}
    >
      <HugeiconsIcon
        icon={source === "manual" ? PencilEdit02Icon : SparklesIcon}
        strokeWidth={1.8}
        data-icon="inline-start"
      />
      {label}
    </Badge>
  );
}

export function Dictionary({ onOpenHistory }: { onOpenHistory?: (historyId: string) => void }) {
  const { state, actions } = useDictionary();
  const { t, i18n } = useTranslation();
  const [isConfirmingDeleteAll, setIsConfirmingDeleteAll] = useState(false);
  const [isConfirmingDelete, setIsConfirmingDelete] = useState(false);
  const [isConfirmingClearLearning, setIsConfirmingClearLearning] = useState(false);

  const isLearnedTab = state.filter === "learned";
  const { selection } = state;
  const isPicking = selection !== null;

  const report = (promise: Promise<unknown>) =>
    promise.catch((error: unknown) => toast.error(describeProblem(error)));

  const handleImport = () => {
    void actions
      .startImport(t("dictionary.import.dialogTitle"), t("dictionary.import.filterName"))
      .then((result) => {
        if (result.kind === "rejected") {
          toast.error(t(`dictionary.import.errors.${result.reason}`));
        }
      })
      .catch((error: unknown) => toast.error(describeProblem(error)));
  };

  const handleConfirmImport = () => {
    void actions
      .confirmImport()
      .then((outcome) => {
        if (!outcome) return;
        const summary = summarizeImportOutcome(outcome);
        if (!summary) return;
        if (summary.key === "addedAndMerged") {
          toast.success(
            t("dictionary.import.succeeded.addedAndMerged", {
              added: summary.added,
              merged: summary.merged,
            }),
          );
        } else {
          toast.success(t(`dictionary.import.succeeded.${summary.key}`, { count: summary.count }));
        }
      })
      .catch((error: unknown) => toast.error(describeProblem(error)));
  };

  const handleExport = (format: DictionaryFileFormat) => {
    const title = t(`dictionary.export.${format}Title`);
    const filterName = t(`dictionary.export.${format}Filter`);
    void actions
      .exportWords(format, {
        title,
        defaultName: defaultDictionaryExportFilename(format),
        filterName,
      })
      .then((saved) => {
        if (saved) toast.success(t("dictionary.export.exported"));
      })
      .catch((error: unknown) => toast.error(describeProblem(error)));
  };

  return (
    <Page
      title={t("nav.dictionary")}
      actions={
        <>
          {/* Always there, so the top of the page is the same with and without words. */}
          <DropdownMenu>
            <MenuButton icon={MoreHorizontalIcon} label={t("dictionary.more")} />
            <DropdownMenuContent align="end" className="min-w-48">
              <DropdownMenuItem
                disabled={state.counts.all === 0}
                onClick={isPicking ? actions.stopSelecting : actions.startSelecting}
              >
                <HugeiconsIcon icon={CheckmarkSquare02Icon} strokeWidth={1.5} />
                {isPicking ? t("dictionary.stopSelecting") : t("dictionary.select")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem onClick={handleImport}>
                <HugeiconsIcon icon={FileImportIcon} strokeWidth={1.5} />
                {t("dictionary.import.action")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={state.counts.all === 0}
                onClick={() => handleExport("csv")}
              >
                <HugeiconsIcon icon={FileExportIcon} strokeWidth={1.5} />
                {t("dictionary.export.csv")}
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={state.counts.all === 0}
                onClick={() => handleExport("txt")}
              >
                <HugeiconsIcon icon={FileExportIcon} strokeWidth={1.5} />
                {t("dictionary.export.txt")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                variant="destructive"
                disabled={!state.canClearLearning}
                onClick={() => setIsConfirmingClearLearning(true)}
              >
                <HugeiconsIcon icon={Eraser01Icon} strokeWidth={1.5} />
                {t("dictionary.clearLearning.action")}
              </DropdownMenuItem>
              <DropdownMenuItem
                variant="destructive"
                disabled={state.counts.all === 0}
                onClick={() => setIsConfirmingDeleteAll(true)}
              >
                <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} />
                {t("dictionary.deleteAll.action")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <IconButton
            variant="secondary"
            icon={Add01Icon}
            label={t("dictionary.add")}
            className="ml-1 text-primary min-[900px]:hidden"
            onClick={actions.startAdding}
          />
          <Button
            variant="secondary"
            className="ml-1 max-[899px]:hidden"
            onClick={actions.startAdding}
          >
            <HugeiconsIcon
              icon={Add01Icon}
              strokeWidth={1.8}
              data-icon="inline-start"
              className="text-primary"
            />
            {t("dictionary.add")}
          </Button>
        </>
      }
      filters={
        <Filter
          aria-label={t("dictionary.filter")}
          value={state.filter}
          onValueChange={actions.filter}
          options={FILTERS.map((value) => ({
            value,
            label:
              value === "learned" && state.pendingCount > 0
                ? t("dictionary.filters.learnedWithPending", { count: state.pendingCount })
                : t(`dictionary.filters.${value}`),
          }))}
        />
      }
      search={
        <SearchField
          label={t("dictionary.search")}
          clearLabel={t("dictionary.closeSearch")}
          value={state.query}
          onChange={actions.search}
        />
      }
      floating={
        <SelectionBar
          open={isPicking}
          label={t("dictionary.selected", { count: selection?.size ?? 0 })}
        >
          <Button variant="ghost" size="sm" className={ON_BAR} onClick={actions.toggleAll}>
            {state.isAllSelected ? t("dictionary.deselectAll") : t("dictionary.selectAll")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className={cn(ON_BAR, ON_BAR_DANGER)}
            disabled={!selection?.size}
            onClick={() => setIsConfirmingDelete(true)}
          >
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} data-icon="inline-start" />
            {t("dictionary.delete")}
          </Button>
          <IconButton
            size="icon-sm"
            icon={Cancel01Icon}
            label={t("dictionary.stopSelecting")}
            className={ON_BAR}
            onClick={actions.stopSelecting}
          />
        </SelectionBar>
      }
    >
      <DictionaryStatus
        filter={state.filter}
        emptyView={state.emptyView}
        dictionaryFailure={state.dictionaryFailure}
        learningFailure={state.learningFailure}
        showLearningUnavailableBanner={state.showLearningUnavailableBanner}
      />
      {isLearnedTab && state.pending.length > 0 && (
        <PendingReviewList
          candidates={state.pending}
          busyId={state.pendingBusyId}
          onAccept={(id) =>
            void actions.acceptCandidate(id).catch((error: unknown) => {
              toast.error(
                isAcceptAliasConflictProblem(error)
                  ? t("dictionary.pending.aliasConflict")
                  : describeProblem(error),
              );
            })
          }
          onReject={(id) => void report(actions.rejectCandidate(id))}
          onOpenHistory={onOpenHistory}
        />
      )}
      {state.words.length > 0 && (
        <RowList
          key={state.filter}
          title={
            isLearnedTab && state.pending.length > 0
              ? t("dictionary.learnedWords.title", { count: state.words.length })
              : undefined
          }
        >
          {state.words.map((word) => {
            const isSelected = selection?.has(word.id) ?? false;
            return (
              <Item
                key={word.id}
                size="sm"
                className={cn(ROW, isPicking && "cursor-pointer", isSelected && "bg-foreground/6")}
                onClick={isPicking ? () => actions.toggle(word.id) : undefined}
              >
                {isPicking && (
                  <ItemMedia className="translate-y-0! self-center!">
                    <Checkbox
                      aria-label={word.text}
                      checked={isSelected}
                      onCheckedChange={() => actions.toggle(word.id)}
                      onClick={(event) => event.stopPropagation()}
                    />
                  </ItemMedia>
                )}
                <ItemContent className="min-w-0 gap-0.5">
                  <ItemTitle className="block w-full truncate font-normal select-text">
                    {word.text}
                  </ItemTitle>
                  {word.aliases.length > 0 && (
                    <ItemDescription className="truncate text-[12.5px] leading-[17px] select-text">
                      {word.aliases.join(", ")}
                    </ItemDescription>
                  )}
                </ItemContent>
                {word.language && (
                  <Badge
                    variant="secondary"
                    className="dictionary-language-badge h-6 px-2.5 text-[11.5px] font-normal text-muted-foreground"
                  >
                    {languageName(word.language, i18n.language)}
                  </Badge>
                )}
                {/* With one kind listed, every row is of that kind and need not say so. */}
                {state.filter === "all" && (
                  <SourceBadge
                    source={word.source}
                    label={t(`dictionary.sources.${word.source}`)}
                  />
                )}
                <ItemActions
                  className={cn(
                    "-mr-2 gap-0.5 opacity-0 transition-opacity duration-150 group-hover/item:opacity-100 focus-within:opacity-100",
                    isPicking && "invisible",
                  )}
                >
                  {/* A tooltip for every row is costly to build, and no row shows it until it is
                      pointed at. */}
                  <Deferred>
                    <IconButton
                      size="icon-sm"
                      icon={PencilEdit02Icon}
                      label={t("dictionary.edit", { word: word.text })}
                      onClick={() => actions.startEditing(word)}
                    />
                    <IconButton
                      size="icon-sm"
                      icon={Cancel01Icon}
                      label={t("dictionary.remove", { word: word.text })}
                      onClick={() => void report(actions.remove(word.id))}
                    />
                  </Deferred>
                </ItemActions>
              </Item>
            );
          })}
        </RowList>
      )}
      {isLearnedTab && state.canClearLearning && (
        <div className="flex justify-end px-1 pt-1">
          <Button
            variant="ghost"
            size="sm"
            className="text-muted-foreground hover:text-destructive"
            onClick={() => setIsConfirmingClearLearning(true)}
          >
            <HugeiconsIcon icon={Eraser01Icon} strokeWidth={1.6} data-icon="inline-start" />
            {t("dictionary.clearLearning.button")}
          </Button>
        </div>
      )}

      {/* Room for the bar that floats over the bottom while words are picked. */}
      {isPicking && <div className="h-10" />}

      <WordDialog
        editor={state.editor}
        submitting={state.submitting}
        isConflict={state.isEditorConflict}
        canSubmit={state.canSubmitEditor}
        onTextChange={actions.setEditorText}
        onAliasInputChange={actions.setAliasInput}
        onCommitAlias={actions.commitAliasInput}
        onRemoveAlias={actions.removeAlias}
        onDismiss={actions.closeEditor}
        onSubmit={() => void report(actions.saveEditor())}
      />

      <ImportPreviewDialog
        preview={state.importPreview}
        confirming={state.importConfirming}
        onDismiss={actions.cancelImport}
        onConfirm={handleConfirmImport}
      />

      <MessageDialog
        open={isConfirmingClearLearning}
        onDismiss={() => setIsConfirmingClearLearning(false)}
        title={t("dictionary.clearLearning.title")}
        description={t("dictionary.clearLearning.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingClearLearning(false)}>
              {t("dictionary.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                void report(actions.clearLearning());
                setIsConfirmingClearLearning(false);
              }}
            >
              {t("dictionary.clearLearning.confirm")}
            </Button>
          </>
        }
      />

      <MessageDialog
        open={isConfirmingDeleteAll}
        onDismiss={() => setIsConfirmingDeleteAll(false)}
        title={t("dictionary.deleteAll.title")}
        description={t("dictionary.deleteAll.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingDeleteAll(false)}>
              {t("dictionary.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                void report(actions.removeAll());
                setIsConfirmingDeleteAll(false);
              }}
            >
              {t("dictionary.deleteAll.confirm")}
            </Button>
          </>
        }
      />

      <MessageDialog
        open={isConfirmingDelete}
        onDismiss={() => setIsConfirmingDelete(false)}
        title={t("dictionary.deleteSelected.title", { count: selection?.size ?? 0 })}
        description={t("dictionary.deleteSelected.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingDelete(false)}>
              {t("dictionary.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                void report(actions.removeSelected());
                setIsConfirmingDelete(false);
              }}
            >
              {t("dictionary.delete")}
            </Button>
          </>
        }
      />
    </Page>
  );
}
