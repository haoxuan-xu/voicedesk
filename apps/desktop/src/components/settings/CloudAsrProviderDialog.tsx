import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import {
  canSaveCloudAsrDraft,
  createCloudAsrDraft,
  toSaveCloudAsrInput,
  type CloudAsrProviderDraft,
} from "@/lib/cloudAsr";
import { describeProblem } from "@/lib/problem";
import type {
  CloudAsrProvider,
  SaveCloudAsrProviderInput,
  SavedCloudAsrProviderConfig,
} from "@/services/dictation";
import { CLOUD_ASR_PROVIDER_FORM_ID, CloudAsrProviderForm } from "./CloudAsrProviderForm";

export type CloudAsrProviderDialogTarget = {
  provider: CloudAsrProvider;
  savedConfig: SavedCloudAsrProviderConfig | null;
  activateAsPrimaryEngine: boolean;
} | null;

export function CloudAsrProviderDialog({
  target,
  onDismiss,
  onSave,
}: {
  target: CloudAsrProviderDialogTarget;
  onDismiss: () => void;
  onSave: (input: SaveCloudAsrProviderInput) => Promise<CloudAsrProvider>;
}) {
  const { t } = useTranslation();
  const open = target !== null;
  const formKey = target
    ? `${target.provider.id}:${target.provider.hasSecret ? "k" : "n"}:${target.provider.regions.map((r) => `${r.id}=${r.hasSecret ? "1" : "0"}`).join(",")}:${target.savedConfig?.model ?? ""}:${target.savedConfig?.endpoint ?? ""}`
    : "closed";

  const [syncedKey, setSyncedKey] = useState(formKey);
  const [draftSnapshot, setDraftSnapshot] = useState<CloudAsrProviderDraft | null>(() =>
    target ? createCloudAsrDraft(target.provider, target.savedConfig) : null,
  );
  const [submitting, setSubmitting] = useState(false);

  if (syncedKey !== formKey) {
    setSyncedKey(formKey);
    setDraftSnapshot(target ? createCloudAsrDraft(target.provider, target.savedConfig) : null);
    setSubmitting(false);
  }

  const canSave = draftSnapshot ? canSaveCloudAsrDraft(draftSnapshot) : false;

  const handleDismiss = () => {
    if (submitting) return;
    onDismiss();
  };

  const handleSubmit = async (currentDraft: CloudAsrProviderDraft, clearSecret: () => void) => {
    if (!target) return;
    setSubmitting(true);
    try {
      const saved = await onSave(
        toSaveCloudAsrInput(currentDraft, {
          activateAsCloudModel: !currentDraft.clearApiKey,
          activateAsPrimaryEngine: target.activateAsPrimaryEngine && !currentDraft.clearApiKey,
        }),
      );
      clearSecret();
      toast.success(
        currentDraft.clearApiKey
          ? t("settings.models.secret.removed", { name: saved.name })
          : t("settings.models.cloudProvider.saved", { name: saved.name }),
      );
      onDismiss();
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
      className="max-h-[calc(100vh-3rem)] w-[min(31rem,calc(100%-4rem))] gap-3 overflow-y-auto"
      title={
        target ? t("settings.models.cloudProvider.dialogTitle", { name: target.provider.name }) : ""
      }
      description={
        target
          ? t("settings.models.cloudProvider.dialogDescription", {
              count: target.provider.languages.length,
            })
          : ""
      }
      actions={
        <>
          <Button type="button" variant="outline" disabled={submitting} onClick={handleDismiss}>
            {t("settings.models.cloudProvider.cancel")}
          </Button>
          <Button form={CLOUD_ASR_PROVIDER_FORM_ID} type="submit" disabled={!canSave || submitting}>
            {t("settings.models.cloudProvider.save")}
          </Button>
        </>
      }
    >
      {target && draftSnapshot && (
        <CloudAsrProviderForm
          key={formKey}
          provider={target.provider}
          initialDraft={createCloudAsrDraft(target.provider, target.savedConfig)}
          open={open}
          submitting={submitting}
          onDraftChange={setDraftSnapshot}
          onSubmit={handleSubmit}
        />
      )}
    </MessageDialog>
  );
}
