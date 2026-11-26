import { useEffect, useId, useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import {
  AlertCircleIcon,
  CheckmarkCircle02Icon,
  InformationCircleIcon,
} from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import {
  ALL_LLM_CAPABILITIES,
  CUSTOM_PRESET_ID,
  applyPresetToDraft,
  canSaveCustomLlm,
  extractEndpointHost,
  normalizeEndpointPreview,
  toggleLlmCapability,
  type CustomLlmDraft,
} from "@/lib/customLlm";
import type { LlmPreset } from "@/services/dictation";
import { Choice } from "./Choice";

export const CUSTOM_LLM_FORM_ID = "custom-llm-form";

export type ProbeFeedback =
  | { kind: "idle" }
  | { kind: "testing" }
  | { kind: "ok"; latencyMs: number | null }
  | { kind: "error"; message: string };

export function CustomLlmForm({
  initialDraft,
  open,
  presets,
  submitting,
  testing,
  feedback,
  onDraftChange,
  onSubmit,
}: {
  initialDraft: CustomLlmDraft;
  open: boolean;
  presets: readonly LlmPreset[];
  submitting: boolean;
  testing: boolean;
  feedback: ProbeFeedback;
  onDraftChange: (draft: CustomLlmDraft, resetTest: boolean) => void;
  onSubmit: (draft: CustomLlmDraft, clearSecret: () => void) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState<CustomLlmDraft>(initialDraft);
  const nameId = useId();
  const endpointId = useId();
  const modelId = useId();
  const apiKeyId = useId();

  useEffect(() => {
    if (!open) {
      setDraft((prev) => ({ ...prev, apiKey: "" }));
    }
  }, [open]);

  const updateDraft = (next: CustomLlmDraft, resetTest: boolean) => {
    setDraft(next);
    onDraftChange(next, resetTest);
  };

  const endpointPreview = normalizeEndpointPreview(draft.endpoint);
  const busy = submitting || testing;
  const presetValue = draft.presetId ?? CUSTOM_PRESET_ID;

  const presetOptions = [
    {
      value: CUSTOM_PRESET_ID,
      label: t("settings.models.llm.custom.presetCustom"),
      description: t("settings.models.llm.custom.presetCustomDescription"),
    },
    ...presets.map((preset) => {
      const host = extractEndpointHost(preset.endpoint) ?? preset.endpoint;
      return {
        value: preset.id,
        label: preset.name,
        description: preset.isLocalService
          ? t("settings.models.detailsWithStatus", {
              details: t("settings.models.llm.custom.localServiceTag"),
              status: host,
            })
          : host,
      };
    }),
  ];

  const handlePresetChange = (selectedId: string) => {
    const preset =
      selectedId === CUSTOM_PRESET_ID
        ? null
        : (presets.find((item) => item.id === selectedId) ?? null);
    updateDraft(applyPresetToDraft(draft, preset), true);
  };

  const apiKeyPlaceholder =
    draft.mode === "edit" && draft.hasStoredSecret
      ? draft.clearApiKey
        ? t("settings.models.llm.custom.apiKeyClearedPlaceholder")
        : t("settings.models.llm.custom.apiKeySavedPlaceholder")
      : t("settings.models.llm.custom.apiKeyPlaceholder");

  return (
    <form
      id={CUSTOM_LLM_FORM_ID}
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (!canSaveCustomLlm(draft) || busy) return;
        void onSubmit(draft, () => setDraft((prev) => ({ ...prev, apiKey: "" })));
      }}
    >
      {draft.mode === "create" && (
        <div className="flex items-center justify-between gap-3">
          <span className="text-[13px] font-medium text-foreground">
            {t("settings.models.llm.custom.presetLabel")}
          </span>
          <Choice
            label={t("settings.models.llm.custom.presetLabel")}
            value={presetValue}
            options={presetOptions}
            onValueChange={handlePresetChange}
          />
        </div>
      )}

      <div className="flex flex-col gap-1">
        <label htmlFor={endpointId} className="text-[13px] font-medium text-foreground">
          {t("settings.models.llm.custom.endpointLabel")}
        </label>
        <Input
          id={endpointId}
          autoFocus={draft.mode === "create"}
          autoComplete="off"
          spellCheck={false}
          className="font-mono text-[13px]"
          placeholder={t("settings.models.llm.custom.endpointPlaceholder")}
          value={draft.endpoint}
          disabled={submitting}
          onChange={(event) => updateDraft({ ...draft, endpoint: event.currentTarget.value }, true)}
        />
        {endpointPreview.ok ? (
          <p
            title={endpointPreview.url}
            className="truncate text-[12px] leading-4 text-muted-foreground"
          >
            {t("settings.models.llm.custom.endpointPreview", { url: endpointPreview.url })}
          </p>
        ) : endpointPreview.reason === "invalid" ? (
          <p className="text-[12px] leading-4 text-destructive">
            {t("settings.models.llm.custom.endpointInvalid")}
          </p>
        ) : null}
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="flex flex-col gap-1">
          <label htmlFor={modelId} className="text-[13px] font-medium text-foreground">
            {t("settings.models.llm.custom.modelLabel")}
          </label>
          <Input
            id={modelId}
            autoComplete="off"
            spellCheck={false}
            className="font-mono text-[13px]"
            placeholder={t("settings.models.llm.custom.modelPlaceholder")}
            value={draft.remoteModel}
            disabled={submitting}
            onChange={(event) =>
              updateDraft({ ...draft, remoteModel: event.currentTarget.value }, true)
            }
          />
        </div>

        <div className="flex flex-col gap-1">
          <label htmlFor={nameId} className="text-[13px] font-medium text-foreground">
            {t("settings.models.llm.custom.nameLabel")}
          </label>
          <Input
            id={nameId}
            autoComplete="off"
            spellCheck={false}
            placeholder={
              draft.remoteModel.trim() || t("settings.models.llm.custom.namePlaceholder")
            }
            value={draft.name}
            disabled={submitting}
            onChange={(event) => updateDraft({ ...draft, name: event.currentTarget.value }, false)}
          />
        </div>
      </div>

      <div className="flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2">
          <label htmlFor={apiKeyId} className="text-[13px] font-medium text-foreground">
            {t("settings.models.llm.custom.apiKeyLabel")}
          </label>
          {draft.mode === "edit" && draft.hasStoredSecret && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-6 px-2 text-[12px]"
              disabled={submitting}
              onClick={() =>
                updateDraft(
                  {
                    ...draft,
                    clearApiKey: !draft.clearApiKey,
                    apiKey: !draft.clearApiKey ? "" : draft.apiKey,
                  },
                  true,
                )
              }
            >
              {draft.clearApiKey
                ? t("settings.models.llm.custom.keepApiKey")
                : t("settings.models.llm.custom.clearApiKey")}
            </Button>
          )}
        </div>
        <Input
          id={apiKeyId}
          type="password"
          autoComplete="off"
          spellCheck={false}
          placeholder={apiKeyPlaceholder}
          value={draft.apiKey}
          disabled={submitting || draft.clearApiKey}
          onChange={(event) =>
            updateDraft(
              {
                ...draft,
                apiKey: event.currentTarget.value,
                clearApiKey: false,
              },
              true,
            )
          }
        />
        <p className="text-[12px] leading-4 text-muted-foreground">
          {draft.clearApiKey
            ? t("settings.models.llm.custom.apiKeyClearHint")
            : t("settings.models.llm.custom.apiKeyHint")}
        </p>
      </div>

      <div className="flex flex-col gap-1.5">
        <span className="text-[13px] font-medium text-foreground">
          {t("settings.models.llm.custom.capabilitiesLabel")}
        </span>
        <div className="flex flex-wrap items-center gap-4">
          {ALL_LLM_CAPABILITIES.map((capability) => {
            const checked = draft.capabilities.includes(capability);
            return (
              <label
                key={capability}
                className="flex cursor-default items-center gap-2 text-[13px] text-foreground select-none"
              >
                <Checkbox
                  checked={checked}
                  disabled={submitting}
                  onCheckedChange={() =>
                    updateDraft(
                      {
                        ...draft,
                        capabilities: toggleLlmCapability(draft.capabilities, capability),
                      },
                      false,
                    )
                  }
                />
                <span>{t(`settings.models.llm.capabilities.${capability}`)}</span>
              </label>
            );
          })}
        </div>
        {draft.capabilities.length === 0 && (
          <p className="text-[12px] leading-4 text-destructive">
            {t("settings.models.llm.custom.capabilitiesRequired")}
          </p>
        )}
      </div>

      {feedback.kind === "testing" && (
        <p
          role="status"
          className="llm-test-pending flex items-center gap-2 rounded-xl px-3 py-2 text-[13px] leading-[18px]"
        >
          <HugeiconsIcon
            icon={InformationCircleIcon}
            strokeWidth={1.6}
            className="size-4 shrink-0"
          />
          <span>{t("settings.models.llm.custom.testing")}</span>
        </p>
      )}
      {feedback.kind === "ok" && (
        <p
          role="status"
          className="llm-test-success flex items-center gap-2 rounded-xl px-3 py-2 text-[13px] leading-[18px]"
        >
          <HugeiconsIcon
            icon={CheckmarkCircle02Icon}
            strokeWidth={1.6}
            className="size-4 shrink-0"
          />
          <span>
            {feedback.latencyMs !== null
              ? t("settings.models.llm.custom.testSucceededWithLatency", {
                  ms: feedback.latencyMs,
                })
              : t("settings.models.llm.custom.testSucceeded")}
          </span>
        </p>
      )}
      {feedback.kind === "error" && (
        <p
          role="alert"
          className="llm-test-error flex items-center gap-2 rounded-xl px-3 py-2 text-[13px] leading-[18px]"
        >
          <HugeiconsIcon icon={AlertCircleIcon} strokeWidth={1.6} className="size-4 shrink-0" />
          <span>{feedback.message}</span>
        </p>
      )}
    </form>
  );
}
