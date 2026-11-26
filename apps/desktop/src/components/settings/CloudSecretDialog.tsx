import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  canSubmitCloudSecret,
  openCloudSecretEditor,
  updateCloudSecretDraft,
  type CloudSecretEditor,
  type CloudSecretModel,
} from "@/lib/cloudSecret";
import { describeProblem } from "@/lib/problem";

const FORM_ID = "cloud-secret-form";

function CloudSecretForm({
  model,
  open,
  mode,
  submitting,
  onCanSubmitChange,
  onSubmit,
}: {
  model: CloudSecretModel;
  open: boolean;
  mode: "add" | "replace";
  submitting: boolean;
  onCanSubmitChange: (canSubmit: boolean) => void;
  onSubmit: (editor: CloudSecretEditor, clearDraft: () => void) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState("");
  const editor = openCloudSecretEditor(model);
  const currentEditor = editor ? { ...updateCloudSecretDraft(editor, draft), submitting } : null;
  const canSubmit = currentEditor ? canSubmitCloudSecret(currentEditor) : false;

  useEffect(() => {
    if (!open) setDraft("");
  }, [open]);

  useEffect(() => {
    onCanSubmitChange(canSubmit);
  }, [canSubmit, onCanSubmitChange]);

  return (
    <form
      id={FORM_ID}
      className="flex flex-col gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (!currentEditor || !canSubmit) return;
        void onSubmit(currentEditor, () => setDraft(""));
      }}
    >
      <Input
        autoFocus
        type="password"
        autoComplete="off"
        spellCheck={false}
        aria-label={t("settings.models.secret.field")}
        placeholder={
          mode === "replace"
            ? t("settings.models.secret.replacePlaceholder")
            : t("settings.models.secret.placeholder")
        }
        value={draft}
        disabled={submitting}
        onChange={(event) => setDraft(event.currentTarget.value)}
      />
    </form>
  );
}

export function CloudSecretDialog({
  model,
  onDismiss,
  onSave,
}: {
  model: CloudSecretModel | null;
  onDismiss: () => void;
  onSave: (editor: CloudSecretEditor) => Promise<{ saved: boolean }>;
}) {
  const { t } = useTranslation();
  const [submitting, setSubmitting] = useState(false);
  const [canSubmit, setCanSubmit] = useState(false);

  const editor = model ? openCloudSecretEditor(model) : null;
  const open = editor !== null;
  const mode = editor?.mode ?? "add";

  const handleDismiss = () => {
    if (submitting) return;
    setCanSubmit(false);
    onDismiss();
  };

  const handleSubmit = async (current: CloudSecretEditor, clearDraft: () => void) => {
    setSubmitting(true);
    try {
      const result = await onSave(current);
      if (result.saved) {
        clearDraft();
        setCanSubmit(false);
        toast.success(t("settings.models.secret.saved", { name: current.model.name }));
        onDismiss();
      }
    } catch (error) {
      toast.error(describeProblem(error));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <MessageDialog
      open={open}
      onDismiss={submitting ? undefined : handleDismiss}
      title={
        mode === "replace"
          ? t("settings.models.secret.replaceTitle", { name: model?.name })
          : t("settings.models.secret.addTitle", { name: model?.name })
      }
      description={
        mode === "replace"
          ? t("settings.models.secret.replaceDescription")
          : t("settings.models.secret.addDescription")
      }
      actions={
        <>
          <Button variant="outline" disabled={submitting} onClick={handleDismiss}>
            {t("settings.models.secret.cancel")}
          </Button>
          <Button form={FORM_ID} type="submit" disabled={!canSubmit || submitting}>
            {t("settings.models.secret.save")}
          </Button>
        </>
      }
    >
      {model && (
        <CloudSecretForm
          key={`${model.id}:${mode}`}
          model={model}
          open={open}
          mode={mode}
          submitting={submitting}
          onCanSubmitChange={setCanSubmit}
          onSubmit={handleSubmit}
        />
      )}
    </MessageDialog>
  );
}
