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
import { llmModelRowState, llmModelUsageRoles } from "@/lib/correction";
import { extractEndpointHost, orderLlmCapabilities } from "@/lib/customLlm";
import { displayModelName, formatModelSize, formatTransferSize } from "@/lib/models";
import { describeLlmUnavailable } from "@/lib/problem";
import type {
  DictationSettings,
  LlmCapability,
  LlmModel,
  LlmPreset,
  ModelProgress,
} from "@/services/dictation";
import type { ModelCatalogRow, ModelStatusIndicator } from "./ModelCatalogList";

export function buildLlmModelRows({
  models,
  settings,
  progressById,
  importingById,
  t,
  onInstallLocal,
  onPauseInstall,
  onCancelInstall,
  onDiscardDownload,
  onRemoveLocal,
  onEditCustom,
  onDeleteCustom,
  onEditSecret,
  onRemoveSecret,
}: {
  models: readonly LlmModel[];
  settings: DictationSettings | null;
  progressById: Readonly<Record<string, ModelProgress>>;
  importingById: Readonly<Record<string, boolean>>;
  t: TFunction;
  onInstallLocal: (model: LlmModel) => void;
  onPauseInstall: (modelId: string) => void;
  onCancelInstall: (modelId: string) => void;
  onDiscardDownload: (modelId: string) => void;
  onRemoveLocal: (model: LlmModel, displayName: string) => void;
  onEditCustom: (model: LlmModel) => void;
  onDeleteCustom: (model: LlmModel) => void;
  onEditSecret: (model: LlmModel) => void;
  onRemoveSecret: (model: LlmModel) => void;
}): ModelCatalogRow[] {
  const formatCapabilities = (capabilities: readonly LlmCapability[]) => {
    const ordered = orderLlmCapabilities(capabilities);
    if (ordered.length === 0) return null;
    if (ordered.length === 1) {
      return t(`settings.models.llm.shortUsage.${ordered[0]}`);
    }
    return ordered
      .map((capability) => t(`settings.models.llm.capabilities.${capability}`))
      .join(t("settings.dictation.languages.separator"));
  };

  const formatUsedBy = (roles: readonly LlmCapability[]) => {
    if (roles.length === 0) return null;
    const joined = roles
      .map((role) => t(`settings.models.llm.capabilities.${role}`))
      .join(t("settings.dictation.languages.separator"));
    return t("settings.models.llm.usedBy", { roles: joined });
  };

  return models.map((model) => {
    const progress = progressById[model.id];
    const importing = Boolean(importingById[model.id]);
    const row = llmModelRowState(model, null, progress, importing);
    const name = displayModelName(model, t);
    const usedRoles = model.available ? llmModelUsageRoles(model.id, settings) : [];
    const usedByLabel = formatUsedBy(usedRoles);
    const readyStatusLabel = usedByLabel ?? t("settings.models.status.available");
    const readyStatusTone: ModelCatalogRow["statusTone"] = usedByLabel ? "active" : "ready";
    const readyIndicator: ModelStatusIndicator = usedByLabel
      ? { kind: "active" }
      : { kind: "ready" };
    const usage = formatCapabilities(model.capabilities);

    if (row.kind === "localDownloading") {
      const totalBytes = progress?.totalBytes || model.sizeBytes;
      const meta =
        totalBytes > 0
          ? t("settings.models.progress.downloadingWithTotal", {
              percent: row.percent,
              total: formatModelSize(totalBytes),
            })
          : t("settings.models.progress.downloading", { percent: row.percent });
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "downloading", percent: row.percent },
        meta,
        metaTone: "progress",
        trailingActions: (
          <>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("settings.models.localSections.pause")}
              title={t("settings.models.localSections.pause")}
              className="size-7 text-muted-foreground hover:text-foreground"
              onClick={() => onPauseInstall(model.id)}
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
              onClick={() => onCancelInstall(model.id)}
            >
              <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
            </Button>
          </>
        ),
      };
    }

    if (row.kind === "localPaused") {
      const meta =
        row.totalBytes > 0
          ? t("settings.models.localSections.pausedWithBytes", {
              percent: row.percent,
              downloaded: formatTransferSize(row.downloadedBytes),
              total: formatModelSize(row.totalBytes),
            })
          : t("settings.models.localSections.pausedBytesOnly", {
              downloaded: formatTransferSize(row.downloadedBytes),
            });
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "paused", percent: row.percent },
        meta,
        metaTone: "muted",
        onActivate: () => onInstallLocal(model),
        trailingActions: (
          <>
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("settings.models.localSections.resume")}
              title={t("settings.models.localSections.resume")}
              className="size-7 text-muted-foreground hover:text-foreground"
              onClick={() => onInstallLocal(model)}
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
              onClick={() => onDiscardDownload(model.id)}
            >
              <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.6} className="size-4" />
            </Button>
          </>
        ),
      };
    }

    if (row.kind === "localVerifying" || row.kind === "localUnpacking") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "busy" },
        meta:
          row.kind === "localVerifying"
            ? t("settings.models.progress.verifying")
            : t("settings.models.progress.unpacking"),
        metaTone: "progress",
        trailingActions: (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.cancel")}
            title={t("settings.models.cancel")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onPauseInstall(model.id)}
          >
            <HugeiconsIcon icon={Cancel01Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        ),
      };
    }

    if (row.kind === "localImporting") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "busy" },
        meta: t("settings.models.import.importing"),
        metaTone: "progress",
      };
    }

    if (row.kind === "localDownload") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "idle" },
        meta: [formatModelSize(model.sizeBytes), usage].filter(Boolean).join(" · "),
        onActivate: () => onInstallLocal(model),
        trailingActions: (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.download")}
            title={t("settings.models.download")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onInstallLocal(model)}
          >
            <HugeiconsIcon icon={Download04Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        ),
      };
    }

    if (row.kind === "localInstalled") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: readyIndicator,
        meta: [formatModelSize(model.sizeBytes), usage].filter(Boolean).join(" · "),
        statusLabel: readyStatusLabel,
        statusTone: readyStatusTone,
        deleteAction: {
          ariaLabel: t("settings.models.delete"),
          onConfirm: () => onRemoveLocal(model, name),
        },
      };
    }

    if (row.kind === "custom") {
      const host = extractEndpointHost(model.endpoint);
      const metaParts: string[] = [];
      if (model.remoteModel && model.remoteModel !== name) {
        metaParts.push(model.remoteModel);
      }
      if (host) metaParts.push(host);
      if (usage) metaParts.push(usage);
      if (!row.available && row.unavailableReason) {
        metaParts.push(describeLlmUnavailable(row.unavailableReason));
      }
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.customName, model.remoteModel, host],
        indicator: row.available ? readyIndicator : { kind: "unavailable" },
        dimmed: !row.available,
        meta: metaParts.join(" · "),
        statusLabel: !row.available ? t("settings.correction.model.unavailable") : readyStatusLabel,
        statusTone: !row.available ? "muted" : readyStatusTone,
        onActivate: () => onEditCustom(model),
        trailingActions: (
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="h-7 px-2 text-[12.5px] text-muted-foreground hover:text-foreground"
            onClick={() => onEditCustom(model)}
          >
            {t("settings.models.llm.custom.edit")}
          </Button>
        ),
        deleteAction: {
          ariaLabel: t("settings.models.delete"),
          onConfirm: () => onDeleteCustom(model),
        },
      };
    }

    if (row.kind === "cloudNeedsSecret") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "idle" },
        meta: [t("settings.models.cloud"), usage, t("settings.models.status.needsSecret")]
          .filter(Boolean)
          .join(" · "),
        onActivate: model.secretKey ? () => onEditSecret(model) : undefined,
        trailingActions: model.secretKey ? (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.secret.add")}
            title={t("settings.models.secret.add")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onEditSecret(model)}
          >
            <HugeiconsIcon icon={Key01Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        ) : undefined,
      };
    }

    if (row.kind === "cloudReady") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: readyIndicator,
        meta: [t("settings.models.cloud"), usage, t("settings.models.status.keySaved")]
          .filter(Boolean)
          .join(" · "),
        statusLabel: readyStatusLabel,
        statusTone: readyStatusTone,
        trailingActions: model.secretKey ? (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.secret.replace")}
            title={t("settings.models.secret.replace")}
            className="size-7 text-muted-foreground hover:text-foreground"
            onClick={() => onEditSecret(model)}
          >
            <HugeiconsIcon icon={Key01Icon} strokeWidth={1.6} className="size-4" />
          </Button>
        ) : undefined,
        deleteAction: model.secretKey
          ? {
              ariaLabel: t("settings.models.secret.remove"),
              onConfirm: () => onRemoveSecret(model),
            }
          : undefined,
      };
    }

    if (row.kind === "unavailable") {
      return {
        id: model.id,
        name,
        searchTexts: [model.name, model.id],
        indicator: { kind: "unavailable" },
        dimmed: true,
        meta: describeLlmUnavailable(row.reason),
        statusLabel: t("settings.correction.model.unavailable"),
        statusTone: "muted",
      };
    }

    const origin = model.providedBySystem
      ? t("settings.models.systemProvidedShort")
      : t("settings.correction.model.local");
    return {
      id: model.id,
      name,
      searchTexts: [model.name, model.id],
      indicator: readyIndicator,
      meta: [origin, usage].filter(Boolean).join(" · "),
      statusLabel: readyStatusLabel,
      statusTone: readyStatusTone,
    };
  });
}

export function buildRemotePresetRows({
  presets,
  configuredModels,
  t,
  onConfigurePreset,
}: {
  presets: readonly LlmPreset[];
  configuredModels: readonly LlmModel[];
  t: TFunction;
  onConfigurePreset: (preset: LlmPreset) => void;
}): ModelCatalogRow[] {
  const configuredPresetIds = new Set(
    configuredModels.map((model) => model.presetId).filter((id): id is string => Boolean(id)),
  );
  return presets
    .filter((preset) => !configuredPresetIds.has(preset.id))
    .map((preset) => {
      const host = extractEndpointHost(preset.endpoint) ?? preset.endpoint;
      const metaParts = [
        preset.isLocalService
          ? t("settings.models.llm.custom.localServiceTag")
          : t("settings.models.cloud"),
        preset.recommendedModel || null,
        host,
      ].filter(Boolean);
      return {
        id: `preset:${preset.id}`,
        name: preset.name,
        searchTexts: [preset.name, preset.id, preset.recommendedModel, host],
        indicator: { kind: "idle" },
        meta: metaParts.join(" · "),
        onActivate: () => onConfigurePreset(preset),
        trailingActions: (
          <Button
            type="button"
            variant="ghost"
            size="xs"
            className="h-7 px-2 text-[12.5px] text-muted-foreground hover:text-foreground"
            onClick={() => onConfigurePreset(preset)}
          >
            {t("settings.models.cloudProvider.configure")}
          </Button>
        ),
      };
    });
}
