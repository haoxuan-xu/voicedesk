import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import {
  applyPresetToDraft,
  canSaveCustomLlm,
  canTestCustomLlm,
  createCustomLlmDraft,
  editCustomLlmDraft,
  toSaveCustomLlmInput,
  toTestLlmConnectionInput,
  type CustomLlmDraft,
} from "@/lib/customLlm";
import { describeProblem } from "@/lib/problem";
import type {
  LlmConnectionTestResult,
  LlmModel,
  LlmPreset,
  SaveCustomLlmInput,
  TestLlmConnectionInput,
} from "@/services/dictation";
import { CUSTOM_LLM_FORM_ID, CustomLlmForm, type ProbeFeedback } from "./CustomLlmForm";

export type CustomLlmDialogMode =
  | { kind: "create"; preset?: LlmPreset | null }
  | { kind: "edit"; model: LlmModel }
  | null;

function buildInitialDraft(mode: CustomLlmDialogMode): CustomLlmDraft {
  if (mode?.kind === "edit") return editCustomLlmDraft(mode.model);
  const base = createCustomLlmDraft();
  if (mode?.kind === "create" && mode.preset) {
    return applyPresetToDraft(base, mode.preset);
  }
  return base;
}

export function CustomLlmDialog({
  dialog,
  presets,
  onDismiss,
  onSave,
  onTest,
  onCancelTest,
}: {
  dialog: CustomLlmDialogMode;
  presets: readonly LlmPreset[];
  onDismiss: () => void;
  onSave: (input: SaveCustomLlmInput) => Promise<LlmModel>;
  onTest: (input: TestLlmConnectionInput) => Promise<LlmConnectionTestResult>;
  onCancelTest: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const open = dialog !== null;
  const formKey =
    dialog === null
      ? "closed"
      : dialog.kind === "create"
        ? `create:${dialog.preset?.id ?? "custom"}`
        : `edit:${dialog.model.id}:${dialog.model.hasSecret ? "k" : "n"}`;

  const [syncedKey, setSyncedKey] = useState(formKey);
  const [draftSnapshot, setDraftSnapshot] = useState<CustomLlmDraft>(() =>
    buildInitialDraft(dialog),
  );
  const [submitting, setSubmitting] = useState(false);
  const [feedback, setFeedback] = useState<ProbeFeedback>({ kind: "idle" });
  const probeSeqRef = useRef(0);

  if (syncedKey !== formKey) {
    setSyncedKey(formKey);
    setDraftSnapshot(buildInitialDraft(dialog));
    setSubmitting(false);
    setFeedback({ kind: "idle" });
  }

  const cancelRunningProbe = useCallback(() => {
    probeSeqRef.current += 1;
    void onCancelTest().catch(() => {});
  }, [onCancelTest]);

  useEffect(() => {
    probeSeqRef.current += 1;
  }, [formKey]);

  useEffect(() => {
    return () => {
      cancelRunningProbe();
    };
  }, [cancelRunningProbe]);

  const testing = feedback.kind === "testing";
  const canTest = canTestCustomLlm(draftSnapshot);
  const canSave = canSaveCustomLlm(draftSnapshot);

  const handleDismiss = () => {
    if (submitting) return;
    if (testing) cancelRunningProbe();
    setFeedback({ kind: "idle" });
    onDismiss();
  };

  const handleDraftChange = (next: CustomLlmDraft, resetTest: boolean) => {
    setDraftSnapshot(next);
    if (resetTest) {
      if (feedback.kind === "testing") {
        cancelRunningProbe();
      }
      if (feedback.kind !== "idle") {
        setFeedback({ kind: "idle" });
      }
    }
  };

  const handleTest = async () => {
    if (!canTest || submitting) return;
    const seq = probeSeqRef.current + 1;
    probeSeqRef.current = seq;
    setFeedback({ kind: "testing" });
    try {
      const result = await onTest(toTestLlmConnectionInput(draftSnapshot));
      if (probeSeqRef.current !== seq) return;
      if (result.ok) {
        setFeedback({ kind: "ok", latencyMs: result.latencyMs });
      } else {
        const reason = result.failureReason ?? "serviceError";
        const detail = result.serviceMessage?.trim();
        const message =
          reason === "serviceError" && detail
            ? t("settings.models.llm.custom.testErrors.serviceErrorWithDetail", { detail })
            : t(`settings.models.llm.custom.testErrors.${reason}`);
        setFeedback({ kind: "error", message });
      }
    } catch (error) {
      if (probeSeqRef.current !== seq) return;
      setFeedback({ kind: "error", message: describeProblem(error) });
    }
  };

  const handleCancelProbe = () => {
    cancelRunningProbe();
    setFeedback({ kind: "idle" });
  };

  const handleSubmit = async (currentDraft: CustomLlmDraft, clearSecret: () => void) => {
    if (testing) cancelRunningProbe();
    setSubmitting(true);
    try {
      const saved = await onSave(toSaveCustomLlmInput(currentDraft));
      clearSecret();
      setFeedback({ kind: "idle" });
      toast.success(
        currentDraft.mode === "edit"
          ? t("settings.models.llm.custom.updated", { name: saved.name })
          : t("settings.models.llm.custom.added", { name: saved.name }),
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
        dialog?.kind === "edit"
          ? t("settings.models.llm.custom.editTitle")
          : t("settings.models.llm.custom.addTitle")
      }
      description={
        dialog?.kind === "edit"
          ? t("settings.models.llm.custom.editDescription")
          : t("settings.models.llm.custom.addDialogDescription")
      }
      actions={
        <div className="flex w-full flex-wrap items-center justify-between gap-2">
          {testing ? (
            <Button type="button" variant="outline" onClick={handleCancelProbe}>
              {t("settings.models.llm.custom.cancelTest")}
            </Button>
          ) : (
            <Button
              type="button"
              variant="outline"
              disabled={!canTest || submitting}
              onClick={() => void handleTest()}
            >
              {t("settings.models.llm.custom.testConnection")}
            </Button>
          )}
          <div className="flex items-center gap-2">
            <Button type="button" variant="outline" disabled={submitting} onClick={handleDismiss}>
              {t("settings.models.llm.custom.cancel")}
            </Button>
            <Button
              form={CUSTOM_LLM_FORM_ID}
              type="submit"
              disabled={!canSave || submitting || testing}
            >
              {t("settings.models.llm.custom.save")}
            </Button>
          </div>
        </div>
      }
    >
      {dialog && (
        <CustomLlmForm
          key={formKey}
          initialDraft={buildInitialDraft(dialog)}
          open={open}
          presets={presets}
          submitting={submitting}
          testing={testing}
          feedback={feedback}
          onDraftChange={handleDraftChange}
          onSubmit={handleSubmit}
        />
      )}
    </MessageDialog>
  );
}
