import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  CUSTOM_REGION_VALUE,
  applyRegionChoice,
  canSaveCloudAsrDraft,
  localizedRegionName,
  selectedRegionValue,
  updateDraftEndpoint,
  validateCloudAsrEndpoint,
  type CloudAsrProviderDraft,
} from "@/lib/cloudAsr";
import { cn } from "@/lib/utils";
import type { CloudAsrProvider } from "@/services/dictation";
import { Choice } from "./Choice";

export const CLOUD_ASR_PROVIDER_FORM_ID = "cloud-asr-provider-form";

export function CloudAsrProviderForm({
  provider,
  initialDraft,
  open,
  submitting,
  onDraftChange,
  onSubmit,
}: {
  provider: CloudAsrProvider;
  initialDraft: CloudAsrProviderDraft;
  open: boolean;
  submitting: boolean;
  onDraftChange: (draft: CloudAsrProviderDraft) => void;
  onSubmit: (draft: CloudAsrProviderDraft, clearSecret: () => void) => Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const [draft, setDraft] = useState<CloudAsrProviderDraft>(initialDraft);
  const apiKeyId = useId();
  const modelId = useId();
  const endpointId = useId();

  useEffect(() => {
    if (!open) {
      setDraft((prev) => ({ ...prev, apiKey: "" }));
    }
  }, [open]);

  const updateDraft = (next: CloudAsrProviderDraft) => {
    setDraft(next);
    onDraftChange(next);
  };

  const hasRegions = provider.regions.length > 0;
  const regionChoiceValue = selectedRegionValue(draft, provider);
  const endpointCheck = validateCloudAsrEndpoint(draft.endpoint);
  const canRestoreDefaultEndpoint = Boolean(
    provider.defaultEndpoint && draft.endpoint.trim() !== provider.defaultEndpoint,
  );
  const trimmedModel = draft.model.trim();

  const regionOptions = [
    ...provider.regions.map((region) => ({
      value: region.id,
      label: localizedRegionName(region, i18n.language),
    })),
    {
      value: CUSTOM_REGION_VALUE,
      label: t("settings.models.cloudProvider.customRegionOption"),
    },
  ];

  const apiKeyPlaceholder = draft.hasStoredSecret
    ? draft.clearApiKey
      ? t("settings.models.cloudProvider.apiKeyClearedPlaceholder")
      : t("settings.models.cloudProvider.apiKeySavedPlaceholder")
    : t("settings.models.cloudProvider.apiKeyPlaceholder");

  return (
    <form
      id={CLOUD_ASR_PROVIDER_FORM_ID}
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (!canSaveCloudAsrDraft(draft) || submitting) return;
        void onSubmit(draft, () => setDraft((prev) => ({ ...prev, apiKey: "" })));
      }}
    >
      <div className="flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2">
          <label htmlFor={apiKeyId} className="text-[13px] font-medium text-foreground">
            {t("settings.models.cloudProvider.apiKeyLabel")}
          </label>
          {draft.hasStoredSecret && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-6 px-2 text-[12px]"
              disabled={submitting}
              onClick={() =>
                updateDraft({
                  ...draft,
                  clearApiKey: !draft.clearApiKey,
                  apiKey: !draft.clearApiKey ? "" : draft.apiKey,
                })
              }
            >
              {draft.clearApiKey
                ? t("settings.models.cloudProvider.keepApiKey")
                : t("settings.models.cloudProvider.clearApiKey")}
            </Button>
          )}
        </div>
        <Input
          id={apiKeyId}
          autoFocus={!draft.hasStoredSecret}
          type="password"
          autoComplete="off"
          spellCheck={false}
          placeholder={apiKeyPlaceholder}
          value={draft.apiKey}
          disabled={submitting || draft.clearApiKey}
          onChange={(event) =>
            updateDraft({
              ...draft,
              apiKey: event.currentTarget.value,
              clearApiKey: false,
            })
          }
        />
        <p className="text-[12px] leading-4 text-muted-foreground">
          {draft.clearApiKey
            ? t("settings.models.cloudProvider.apiKeyClearHint")
            : t("settings.models.cloudProvider.apiKeyHint")}
        </p>
      </div>

      <div className="flex flex-col gap-1.5">
        <label htmlFor={modelId} className="text-[13px] font-medium text-foreground">
          {t("settings.models.cloudProvider.modelLabel")}
        </label>
        <Input
          id={modelId}
          autoFocus={draft.hasStoredSecret}
          autoComplete="off"
          spellCheck={false}
          className="font-mono text-[13px]"
          placeholder={t("settings.models.cloudProvider.modelPlaceholder")}
          value={draft.model}
          disabled={submitting}
          onChange={(event) => updateDraft({ ...draft, model: event.currentTarget.value })}
        />
        {provider.presetModels.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="text-[12px] text-muted-foreground">
              {t("settings.models.cloudProvider.presetModelsLabel")}
            </span>
            {provider.presetModels.map((preset) => {
              const selected = trimmedModel === preset;
              return (
                <button
                  key={preset}
                  type="button"
                  disabled={submitting}
                  aria-pressed={selected}
                  onClick={() => updateDraft({ ...draft, model: preset })}
                  className={cn(
                    "cursor-pointer rounded-full border px-2.5 py-0.5 font-mono text-[12px] transition-colors",
                    selected
                      ? "border-primary/40 bg-primary/10 text-foreground"
                      : "border-foreground/10 bg-foreground/[0.03] text-muted-foreground hover:border-foreground/20 hover:text-foreground",
                  )}
                >
                  {preset}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {hasRegions && (
        <div className="flex items-center justify-between gap-3">
          <span className="text-[13px] font-medium text-foreground">
            {t("settings.models.cloudProvider.regionLabel")}
          </span>
          <Choice
            label={t("settings.models.cloudProvider.regionLabel")}
            value={regionChoiceValue}
            placeholder={t("settings.models.cloudProvider.regionPlaceholder")}
            options={regionOptions}
            onValueChange={(value) => updateDraft(applyRegionChoice(draft, provider, value))}
          />
        </div>
      )}

      <div className="flex flex-col gap-1">
        <div className="flex items-center justify-between gap-2">
          <label htmlFor={endpointId} className="text-[13px] font-medium text-foreground">
            {t("settings.models.cloudProvider.endpointLabel")}
          </label>
          {canRestoreDefaultEndpoint && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-6 px-2 text-[12px]"
              disabled={submitting}
              onClick={() =>
                updateDraft(updateDraftEndpoint(draft, provider, provider.defaultEndpoint ?? ""))
              }
            >
              {t("settings.models.cloudProvider.restoreDefaultEndpoint")}
            </Button>
          )}
        </div>
        <Input
          id={endpointId}
          autoComplete="off"
          spellCheck={false}
          className="font-mono text-[13px]"
          placeholder={
            provider.defaultEndpoint ?? t("settings.models.cloudProvider.endpointPlaceholder")
          }
          value={draft.endpoint}
          disabled={submitting}
          onChange={(event) =>
            updateDraft(updateDraftEndpoint(draft, provider, event.currentTarget.value))
          }
        />
        {!endpointCheck.ok && endpointCheck.reason === "invalid" && (
          <p className="text-[12px] leading-4 text-destructive">
            {t("settings.models.cloudProvider.endpointInvalid")}
          </p>
        )}
      </div>
    </form>
  );
}
