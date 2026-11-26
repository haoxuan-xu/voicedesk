import { useTranslation } from "react-i18next";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import type { HistoryEditDraft } from "@/lib/learning";

const FORM_ID = "history-edit-form";

export function EditEntryDialog({
  editor,
  saving,
  canSave,
  onTextChange,
  onDismiss,
  onSubmit,
}: {
  editor: HistoryEditDraft | null;
  saving: boolean;
  canSave: boolean;
  onTextChange: (text: string) => void;
  onDismiss: () => void;
  onSubmit: () => void;
}) {
  const { t } = useTranslation();

  return (
    <MessageDialog
      open={editor !== null}
      onDismiss={saving ? undefined : onDismiss}
      title={t("history.editing.title")}
      description={t("history.editing.description")}
      actions={
        <>
          <Button variant="outline" disabled={saving} onClick={onDismiss}>
            {t("history.cancel")}
          </Button>
          <Button form={FORM_ID} type="submit" disabled={!canSave || saving}>
            {t("history.editing.save")}
          </Button>
        </>
      }
    >
      <form
        id={FORM_ID}
        className="flex flex-col gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          onSubmit();
        }}
      >
        <Textarea
          autoFocus
          disabled={saving}
          aria-label={t("history.editing.field")}
          className="min-h-28 w-full leading-6"
          value={editor?.text ?? ""}
          onChange={(event) => onTextChange(event.currentTarget.value)}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && canSave && !saving) {
              event.preventDefault();
              onSubmit();
            }
          }}
        />
      </form>
    </MessageDialog>
  );
}
