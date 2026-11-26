import { HugeiconsIcon } from "@hugeicons/react";
import { Cancel01Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { parseAliasInput, type DictionaryEditorDraft } from "@/lib/dictionary";

const FORM_ID = "dictionary-word-form";

export function WordDialog({
  editor,
  submitting,
  isConflict,
  canSubmit,
  onTextChange,
  onAliasInputChange,
  onCommitAlias,
  onRemoveAlias,
  onDismiss,
  onSubmit,
}: {
  editor: DictionaryEditorDraft | null;
  submitting: boolean;
  isConflict: boolean;
  canSubmit: boolean;
  onTextChange: (text: string) => void;
  onAliasInputChange: (value: string) => void;
  onCommitAlias: () => void;
  onRemoveAlias: (alias: string) => void;
  onDismiss: () => void;
  onSubmit: () => void;
}) {
  const { t } = useTranslation();
  const isEditing = editor !== null && editor.id !== null;
  const canAddAlias = editor !== null && parseAliasInput(editor.aliasInput).length > 0;

  return (
    <MessageDialog
      open={editor !== null}
      onDismiss={submitting ? undefined : onDismiss}
      title={isEditing ? t("dictionary.editing.title") : t("dictionary.adding.title")}
      description={
        isEditing ? t("dictionary.editing.description") : t("dictionary.adding.description")
      }
      actions={
        <>
          <Button variant="outline" disabled={submitting} onClick={onDismiss}>
            {t("dictionary.adding.cancel")}
          </Button>
          <Button form={FORM_ID} type="submit" disabled={!canSubmit || submitting}>
            {isEditing ? t("dictionary.editing.save") : t("dictionary.add")}
          </Button>
        </>
      }
    >
      <form
        id={FORM_ID}
        className="flex flex-col gap-3.5"
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit();
        }}
      >
        <div className="flex flex-col gap-1.5">
          <label
            htmlFor="dictionary-word-text"
            className="px-0.5 text-[12.5px] font-medium text-muted-foreground"
          >
            {t("dictionary.adding.field")}
          </label>
          <Input
            id="dictionary-word-text"
            autoFocus
            disabled={submitting}
            placeholder={t("dictionary.adding.field")}
            value={editor?.text ?? ""}
            onChange={(event) => onTextChange(event.target.value)}
          />
          {isConflict && (
            <p className="px-1 text-[12.5px] text-destructive">{t("dictionary.adding.known")}</p>
          )}
        </div>

        <div className="flex flex-col gap-1.5">
          <div className="flex flex-col gap-0.5 px-0.5">
            <label
              htmlFor="dictionary-word-alias"
              className="text-[12.5px] font-medium text-muted-foreground"
            >
              {t("dictionary.aliases.label")}
            </label>
            <p className="text-[12px] text-muted-foreground/85">
              {t("dictionary.aliases.description")}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <Input
              id="dictionary-word-alias"
              disabled={submitting}
              placeholder={t("dictionary.aliases.placeholder")}
              value={editor?.aliasInput ?? ""}
              onChange={(event) => onAliasInputChange(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  onCommitAlias();
                }
              }}
            />
            <Button
              type="button"
              variant="secondary"
              disabled={!canAddAlias || submitting}
              onClick={onCommitAlias}
            >
              {t("dictionary.aliases.add")}
            </Button>
          </div>
          {editor && editor.aliases.length > 0 && (
            <div className="flex flex-wrap gap-1.5 pt-1">
              {editor.aliases.map((alias) => (
                <Badge
                  key={alias}
                  variant="secondary"
                  className="h-7 gap-1 pr-1.5 pl-2.5 text-[12.5px] font-normal"
                >
                  <span className="max-w-52 truncate">{alias}</span>
                  <button
                    type="button"
                    disabled={submitting}
                    aria-label={t("dictionary.aliases.remove", { alias })}
                    className="inline-flex size-4 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-foreground/10 hover:text-foreground"
                    onClick={() => onRemoveAlias(alias)}
                  >
                    <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.8} className="size-3" />
                  </button>
                </Badge>
              ))}
            </div>
          )}
        </div>
      </form>
    </MessageDialog>
  );
}
