import { HugeiconsIcon } from "@hugeicons/react";
import {
  Cancel01Icon,
  Delete02Icon,
  Download04Icon,
  Key01Icon,
  PauseIcon,
  PlayIcon,
} from "@hugeicons/core-free-icons";
import type { TFunction } from "i18next";
import { Button } from "@/components/ui/button";
import {
  cloudProviderSavedConfig,
  isCloudProviderActive,
  isCloudProviderConfigured,
  localizedRegionName,
  providerHasAnySecret,
  removableSecretKeyForProvider,
} from "@/lib/cloudAsr";
import {
  displayModelName,
  formatModelSize,
  formatTransferSize,
  modelActionState,
} from "@/lib/models";
import type {
  CloudAsrProvider,
  DictationSettings,
  Model,
  ModelProgress,
} from "@/services/dictation";
import type { ModelCatalogRow, ModelStatusIndicator } from "./ModelCatalogList";

export function buildLocalSpeechRows({
  models,
  chosenId,
  hasSettings,
  progressById,
  importingById,
  t,
  onActivate,
  onDownload,
  onPause,
  onCancel,
  onDiscard,
  onDelete,
}: {
  models: readonly Model[];
  chosenId: string | null;
  hasSettings: boolean;
  progressById: Readonly<Record<string, ModelProgress>>;
  importingById: Readonly<Record<string, boolean>>;
  t: TFunction;
  onActivate: (model: Model) => void;
  onDownload: (model: Model) => void;
  onPause: (modelId: string) => void;
  onCancel: (modelId: string) => void;
  onDiscard: (modelId: string) => void;
  onDelete: (model: Model) => void;
}): ModelCatalogRow[] {
  return models.map((model) => {
    const progress = progressById[model.id];
    const importing = Boolean(importingById[model.id]);
    const action = modelActionState(model, chosenId, progress, importing);
    const name = displayModelName(model, t);

    let indicator: ModelStatusIndicator;
    let meta: string;
    let metaTone: ModelCatalogRow["metaTone"] = "default";
    let statusLabel: string | null = null;
    let statusTone: ModelCatalogRow["statusTone"];
    let activateHandler: (() => void) | undefined;
    let trailingActions: ModelCatalogRow["trailingActions"];
    let deleteAction: ModelCatalogRow["deleteAction"];

    const baseMeta = [
      formatModelSize(model.sizeBytes),
      model.languages.length > 0
        ? t("settings.models.languagesCount", { count: model.languages.length })
        : null,
    ]
      .filter(Boolean)
      .join(" · ");

    if (action.kind === "downloading") {
      indicator = { kind: "downloading", percent: action.percent };
      const totalBytes = progress?.totalBytes || model.sizeBytes;
      meta =
        totalBytes > 0
          ? t("settings.models.progress.downloadingWithTotal", {
              percent: action.percent,
              total: formatModelSize(totalBytes),
            })
          : t("settings.models.progress.downloading", { percent: action.percent });
      metaTone = "progress";
      trailingActions = (
        <>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.localSections.pause")}
            title={t("settings.models.localSections.pause")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onPause(model.id)}
          >
            <HugeiconsIcon icon={PauseIcon} strokeWidth={1.6} className="size-4" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.cancel")}
            title={t("settings.models.cancel")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onCancel(model.id)}
          >
            <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        </>
      );
    } else if (action.kind === "paused") {
      indicator = { kind: "paused", percent: action.percent };
      meta =
        action.totalBytes > 0
          ? t("settings.models.localSections.pausedWithBytes", {
              percent: action.percent,
              downloaded: formatTransferSize(action.downloadedBytes),
              total: formatModelSize(action.totalBytes),
            })
          : t("settings.models.localSections.pausedBytesOnly", {
              downloaded: formatTransferSize(action.downloadedBytes),
            });
      metaTone = "muted";
      activateHandler = () => onDownload(model);
      trailingActions = (
        <>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.localSections.resume")}
            title={t("settings.models.localSections.resume")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onDownload(model)}
          >
            <HugeiconsIcon icon={PlayIcon} strokeWidth={1.6} className="size-4" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.localSections.discard")}
            title={t("settings.models.localSections.discard")}
            className="size-7 text-muted-foreground hover:text-destructive"
            onClick={() => onDiscard(model.id)}
          >
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        </>
      );
    } else if (action.kind === "verifying" || action.kind === "unpacking") {
      indicator = { kind: "busy" };
      meta =
        action.kind === "verifying"
          ? t("settings.models.progress.verifying")
          : t("settings.models.progress.unpacking");
      metaTone = "progress";
      trailingActions = (
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t("settings.models.cancel")}
          title={t("settings.models.cancel")}
          className="size-7 text-muted-foreground hover:text-foreground"
          onClick={() => onPause(model.id)}
        >
          <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
        </Button>
      );
    } else if (action.kind === "importing") {
      indicator = { kind: "busy" };
      meta = t("settings.models.import.importing");
      metaTone = "progress";
    } else if (action.kind === "download") {
      indicator = { kind: "idle" };
      meta = baseMeta;
      activateHandler = () => onDownload(model);
      trailingActions = (
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t("settings.models.download")}
          title={t("settings.models.download")}
          className="size-7 text-muted-foreground hover:text-foreground"
          onClick={() => onDownload(model)}
        >
          <HugeiconsIcon icon={Download04Icon} strokeWidth={1.6} className="size-4" />
        </Button>
      );
    } else if (action.kind === "inUse") {
      indicator = { kind: "active" };
      meta = baseMeta;
      statusLabel = t("settings.models.inUse");
      statusTone = "active";
      deleteAction = {
        ariaLabel: t("settings.models.delete"),
        onConfirm: () => onDelete(model),
      };
    } else {
      indicator = { kind: "ready" };
      meta = baseMeta;
      activateHandler = hasSettings ? () => onActivate(model) : undefined;
      deleteAction = {
        ariaLabel: t("settings.models.delete"),
        onConfirm: () => onDelete(model),
      };
    }

    return {
      id: model.id,
      name,
      searchTexts: [model.name, model.id],
      indicator,
      meta,
      metaTone,
      statusLabel,
      statusTone,
      onActivate: activateHandler,
      trailingActions,
      deleteAction,
    };
  });
}

export function buildCloudProviderRows({
  providers,
  settings,
  locale,
  t,
  onConfigure,
  onActivateProvider,
  onRemoveSecret,
}: {
  providers: readonly CloudAsrProvider[];
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null;
  locale: string;
  t: TFunction;
  onConfigure: (provider: CloudAsrProvider) => void;
  onActivateProvider: (provider: CloudAsrProvider) => void;
  onRemoveSecret: (provider: CloudAsrProvider, secretKey: string) => void;
}): ModelCatalogRow[] {
  return providers.map((provider) => {
    const savedConfig = cloudProviderSavedConfig(provider.id, settings);
    const configured = isCloudProviderConfigured(provider, settings);
    const active = isCloudProviderActive(provider, settings);
    const hasAnySecret = providerHasAnySecret(provider);
    const removableSecretKey = removableSecretKeyForProvider(provider, settings);
    const region = savedConfig?.region
      ? (provider.regions.find((item) => item.id === savedConfig.region) ?? null)
      : null;
    const regionLabel = region ? localizedRegionName(region, locale) : null;
    const languagesLabel =
      provider.languages.length > 0
        ? t("settings.models.languagesCount", { count: provider.languages.length })
        : null;

    let metaParts: (string | null | undefined)[];
    if (configured) {
      metaParts = [savedConfig?.model, regionLabel, languagesLabel];
    } else if (hasAnySecret) {
      metaParts = [
        t("settings.models.status.keySaved"),
        t("settings.models.cloudProvider.modelUnset"),
        languagesLabel,
      ];
    } else {
      metaParts = [
        savedConfig?.model || null,
        languagesLabel,
        t("settings.models.status.needsSecret"),
      ];
    }

    const onActivate = active
      ? undefined
      : configured
        ? settings
          ? () => onActivateProvider(provider)
          : undefined
        : () => onConfigure(provider);

    return {
      id: provider.id,
      name: provider.name,
      searchTexts: [provider.name, provider.id, savedConfig?.model, regionLabel],
      indicator: active ? { kind: "active" } : configured ? { kind: "ready" } : { kind: "idle" },
      meta: metaParts.filter(Boolean).join(" · "),
      statusLabel: active ? t("settings.models.inUse") : null,
      statusTone: active ? "active" : undefined,
      onActivate,
      trailingActions: (
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t("settings.models.cloudProvider.configure")}
          title={t("settings.models.cloudProvider.configure")}
          className="size-7 text-muted-foreground hover:text-foreground"
          onClick={() => onConfigure(provider)}
        >
          <HugeiconsIcon icon={Key01Icon} strokeWidth={1.6} className="size-4" />
        </Button>
      ),
      deleteAction: removableSecretKey
        ? {
            ariaLabel: t("settings.models.secret.remove"),
            onConfirm: () => onRemoveSecret(provider, removableSecretKey),
          }
        : undefined,
    };
  });
}
