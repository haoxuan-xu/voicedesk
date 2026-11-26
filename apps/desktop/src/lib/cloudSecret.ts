import type { LlmModel, Model } from "../services/dictation.ts";

export type CloudSecretModel =
  | Pick<Model, "id" | "name" | "runsInCloud" | "secretKey" | "state">
  | Pick<LlmModel, "id" | "name" | "runsInCloud" | "secretKey" | "available">;

export type CloudSecretMode = "add" | "replace";

export type CloudSecretEditor = {
  model: CloudSecretModel;
  mode: CloudSecretMode;
  draft: string;
  submitting: boolean;
};

export type CloudSecretApi = {
  setCloudSecret: (key: string, secret: string) => Promise<void>;
  deleteCloudSecret: (key: string) => Promise<boolean>;
  refreshModels: () => Promise<void>;
};

export function hasSavedSecret(
  model: Pick<Model, "runsInCloud" | "state"> | Pick<LlmModel, "runsInCloud" | "available">,
): boolean {
  if (!model.runsInCloud) return false;
  return "state" in model ? model.state === "installed" : model.available;
}

export function openCloudSecretEditor(model: CloudSecretModel): CloudSecretEditor | null {
  if (!model.runsInCloud || !model.secretKey) return null;
  return {
    model,
    mode: hasSavedSecret(model) ? "replace" : "add",
    draft: "",
    submitting: false,
  };
}

export function updateCloudSecretDraft(
  editor: CloudSecretEditor,
  draft: string,
): CloudSecretEditor {
  return { ...editor, draft };
}

export function canSubmitCloudSecret(
  editor: Pick<CloudSecretEditor, "model" | "draft" | "submitting">,
): boolean {
  return Boolean(editor.model.secretKey) && editor.draft.trim().length > 0 && !editor.submitting;
}

export async function submitCloudSecret(
  editor: CloudSecretEditor,
  api: Pick<CloudSecretApi, "setCloudSecret" | "refreshModels">,
): Promise<{ saved: boolean; nextEditor: CloudSecretEditor | null }> {
  const key = editor.model.secretKey;
  const secret = editor.draft.trim();
  if (!key || !secret || editor.submitting) {
    return { saved: false, nextEditor: editor };
  }
  await api.setCloudSecret(key, secret);
  await api.refreshModels();
  return { saved: true, nextEditor: null };
}

export async function removeCloudSecret(
  model: Pick<CloudSecretModel, "runsInCloud" | "secretKey">,
  api: Pick<CloudSecretApi, "deleteCloudSecret" | "refreshModels">,
): Promise<boolean> {
  if (!model.runsInCloud || !model.secretKey) return false;
  const removed = await api.deleteCloudSecret(model.secretKey);
  await api.refreshModels();
  return removed;
}
