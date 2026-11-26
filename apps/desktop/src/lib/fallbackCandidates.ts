import type {
  AsrEngineKind,
  CloudAsrProvider,
  DictationSettings,
  Model,
  SavedFallback,
} from "../services/dictation.ts";
import {
  cloudProviderSavedConfig,
  effectiveSecretForConfig,
  localizedRegionName,
} from "./cloudAsr.ts";
import { ENGINE_KINDS, isModelAvailable, type EngineUnavailableReason } from "./models.ts";
import {
  fallbackIdentityKey,
  normalizeFallbacks,
  primaryFallbackIdentity,
} from "./recognitionOrder.ts";

export type FallbackContext = {
  settings: Pick<
    DictationSettings,
    "engine" | "localModel" | "cloudAsr" | "cloudAsrProviders" | "fallbacks"
  >;
  models: readonly Pick<Model, "id" | "name" | "providedBySystem" | "runsInCloud" | "state">[];
  cloudProviders: readonly Pick<
    CloudAsrProvider,
    "id" | "name" | "secretKey" | "hasSecret" | "defaultEndpoint" | "regions" | "presetModels"
  >[];
  supportsSystemAssets: boolean;
  systemAssetsAvailable: boolean | null;
  locale: string;
};

export type FallbackLabels = {
  engineNames: Record<AsrEngineKind, string>;
  engineTags: Record<AsrEngineKind, string>;
};

export type FallbackEntryView = {
  id: string;
  index: number;
  entry: SavedFallback;
  kind: AsrEngineKind;
  label: string;
  available: boolean;
  unavailableReason: EngineUnavailableReason | null;
};

export type FallbackEngineStepOption = {
  kind: AsrEngineKind;
  requiresModelSelection: boolean;
  canSelect: boolean;
  disabledReason: EngineUnavailableReason | null;
  directEntry: SavedFallback | null;
};

export type FallbackModelChoice = {
  id: string;
  entry: SavedFallback;
  label: string;
  canAdd: boolean;
  disabledReason: EngineUnavailableReason | null;
};

function evaluateSystemSupport(
  context: FallbackContext,
): { available: true; reason: null } | { available: false; reason: EngineUnavailableReason } {
  const hasSystemModel = context.models.some((model) => model.providedBySystem);
  if (!hasSystemModel) {
    return { available: false, reason: "unsupportedPlatform" };
  }
  if (context.supportsSystemAssets && context.systemAssetsAvailable === false) {
    return { available: false, reason: "osVersionTooOld" };
  }
  return { available: true, reason: null };
}

function formatCloudLabel(
  entry: Extract<SavedFallback, { engine: "cloud" }>,
  context: FallbackContext,
): {
  modelPart: string;
  available: boolean;
  unavailableReason: EngineUnavailableReason | null;
} {
  const provider = context.cloudProviders.find((item) => item.id === entry.provider) ?? null;
  const providerName = provider?.name ?? entry.provider;
  const modelName = entry.model.trim();
  const matchedRegion = provider
    ? ((entry.region
        ? provider.regions.find((item) => item.id.toLowerCase() === entry.region!.toLowerCase())
        : null) ??
      (entry.endpoint
        ? provider.regions.find((item) => item.endpoint === entry.endpoint!.trim())
        : null))
    : null;
  const regionLabel = matchedRegion
    ? localizedRegionName(matchedRegion, context.locale)
    : entry.region?.trim() || null;

  const parts = [providerName];
  if (regionLabel) parts.push(regionLabel);
  if (modelName) parts.push(modelName);
  const modelPart = parts.join(" · ");

  if (!provider) {
    return { modelPart, available: false, unavailableReason: "cloudNotConfigured" };
  }
  if (!modelName) {
    return { modelPart, available: false, unavailableReason: "cloudModelNotSelected" };
  }
  const secretState = effectiveSecretForConfig(provider, entry.region, entry.endpoint);
  if (!secretState.hasSecret) {
    return { modelPart, available: false, unavailableReason: "needsSecret" };
  }
  return { modelPart, available: true, unavailableReason: null };
}

export function buildFallbackEntryViews(
  context: FallbackContext,
  labels: FallbackLabels,
): FallbackEntryView[] {
  const localModels = context.models.filter(
    (model) => !model.providedBySystem && !model.runsInCloud,
  );
  const primaryKey = primaryFallbackIdentity(context.settings, context.cloudProviders);
  const seen = new Set<string>();
  const views: FallbackEntryView[] = [];

  context.settings.fallbacks.forEach((entry, index) => {
    const key = fallbackIdentityKey(entry, context.cloudProviders);
    if (!key || key === primaryKey || seen.has(key)) return;
    seen.add(key);

    if (entry.engine === "system") {
      const support = evaluateSystemSupport(context);
      views.push({
        id: key,
        index,
        entry,
        kind: "system",
        label: labels.engineNames.system,
        available: support.available,
        unavailableReason: support.reason,
      });
      return;
    }

    if (entry.engine === "local") {
      const model = localModels.find((item) => item.id === entry.modelId) ?? null;
      const modelName = model?.name ?? entry.modelId;
      const installed = Boolean(model && isModelAvailable(model));
      views.push({
        id: key,
        index,
        entry,
        kind: "local",
        label: `${labels.engineTags.local} · ${modelName}`,
        available: installed,
        unavailableReason: !model ? "noModels" : installed ? null : "notDownloaded",
      });
      return;
    }

    const cloudInfo = formatCloudLabel(entry, context);
    views.push({
      id: key,
      index,
      entry,
      kind: "cloud",
      label: `${labels.engineTags.cloud} · ${cloudInfo.modelPart}`,
      available: cloudInfo.available,
      unavailableReason: cloudInfo.unavailableReason,
    });
  });

  return views;
}

function uniqueModelNames(candidates: readonly (string | null | undefined)[]): string[] {
  const out: string[] = [];
  for (const raw of candidates) {
    const trimmed = raw?.trim() ?? "";
    if (trimmed && !out.includes(trimmed)) {
      out.push(trimmed);
    }
  }
  return out;
}

export function buildFallbackModelChoices(
  engine: "local" | "cloud",
  context: FallbackContext,
): FallbackModelChoice[] {
  const primaryKey = primaryFallbackIdentity(context.settings, context.cloudProviders);
  const existingKeys = new Set(
    normalizeFallbacks(context.settings, context.cloudProviders)
      .map((entry) => fallbackIdentityKey(entry, context.cloudProviders))
      .filter((key): key is string => key !== null),
  );

  if (engine === "local") {
    const localModels = context.models.filter(
      (model) => !model.providedBySystem && !model.runsInCloud,
    );
    const ordered = [
      ...localModels.filter(isModelAvailable),
      ...localModels.filter((model) => !isModelAvailable(model)),
    ];
    return ordered.map((model) => {
      const entry: SavedFallback = { engine: "local", modelId: model.id };
      const id = fallbackIdentityKey(entry, context.cloudProviders)!;
      const installed = isModelAvailable(model);
      let disabledReason: EngineUnavailableReason | null = null;
      if (id === primaryKey) {
        disabledReason = "sameAsPrimary";
      } else if (existingKeys.has(id)) {
        disabledReason = "alreadyInFallback";
      } else if (!installed) {
        disabledReason = "notDownloaded";
      }
      return {
        id,
        entry,
        label: model.name,
        canAdd: disabledReason === null,
        disabledReason,
      };
    });
  }

  const seen = new Set<string>();
  const choices: FallbackModelChoice[] = [];
  const pushCloudChoice = (entry: Extract<SavedFallback, { engine: "cloud" }>, label: string) => {
    const id = fallbackIdentityKey(entry, context.cloudProviders);
    if (!id || seen.has(id)) return;
    seen.add(id);
    let disabledReason: EngineUnavailableReason | null = null;
    if (id === primaryKey) {
      disabledReason = "sameAsPrimary";
    } else if (existingKeys.has(id)) {
      disabledReason = "alreadyInFallback";
    }
    choices.push({
      id,
      entry,
      label,
      canAdd: disabledReason === null,
      disabledReason,
    });
  };

  for (const provider of context.cloudProviders) {
    const savedConfig = cloudProviderSavedConfig(provider.id, context.settings);
    if (provider.regions.length > 0) {
      for (const region of provider.regions) {
        if (!region.hasSecret) continue;
        const models = uniqueModelNames([
          savedConfig?.region === region.id ? savedConfig.model : null,
          ...provider.presetModels,
        ]);
        const regionLabel = localizedRegionName(region, context.locale);
        for (const model of models) {
          pushCloudChoice(
            {
              engine: "cloud",
              provider: provider.id,
              model,
              region: region.id,
              endpoint: region.endpoint,
            },
            `${provider.name} · ${regionLabel} · ${model}`,
          );
        }
      }
      const customEndpoint = savedConfig?.endpoint?.trim() ?? "";
      if (
        provider.hasSecret &&
        !savedConfig?.region &&
        customEndpoint &&
        !provider.regions.some((region) => region.endpoint === customEndpoint)
      ) {
        const models = uniqueModelNames([savedConfig?.model, ...provider.presetModels]);
        for (const model of models) {
          pushCloudChoice(
            {
              engine: "cloud",
              provider: provider.id,
              model,
              region: null,
              endpoint: customEndpoint,
            },
            `${provider.name} · ${model}`,
          );
        }
      }
      continue;
    }

    if (!provider.hasSecret) continue;
    const endpoint = savedConfig?.endpoint?.trim() || provider.defaultEndpoint?.trim() || null;
    if (!endpoint) continue;
    const models = uniqueModelNames([savedConfig?.model, ...provider.presetModels]);
    for (const model of models) {
      pushCloudChoice(
        {
          engine: "cloud",
          provider: provider.id,
          model,
          region: null,
          endpoint,
        },
        `${provider.name} · ${model}`,
      );
    }
  }

  return choices;
}

export function buildFallbackEngineStepOptions(
  context: FallbackContext,
): FallbackEngineStepOption[] {
  const primaryKey = primaryFallbackIdentity(context.settings, context.cloudProviders);
  const existingKeys = new Set(
    normalizeFallbacks(context.settings, context.cloudProviders)
      .map((entry) => fallbackIdentityKey(entry, context.cloudProviders))
      .filter((key): key is string => key !== null),
  );

  return ENGINE_KINDS.map((kind) => {
    if (kind === "system") {
      const support = evaluateSystemSupport(context);
      let disabledReason: EngineUnavailableReason | null = null;
      if (!support.available) {
        disabledReason = support.reason;
      } else if (primaryKey === "system") {
        disabledReason = "sameAsPrimary";
      } else if (existingKeys.has("system")) {
        disabledReason = "alreadyInFallback";
      }
      return {
        kind,
        requiresModelSelection: false,
        canSelect: disabledReason === null,
        disabledReason,
        directEntry: disabledReason === null ? { engine: "system" } : null,
      };
    }

    if (kind === "local") {
      const localModels = context.models.filter(
        (model) => !model.providedBySystem && !model.runsInCloud,
      );
      const disabledReason: EngineUnavailableReason | null =
        localModels.length === 0 ? "noModels" : null;
      return {
        kind,
        requiresModelSelection: true,
        canSelect: disabledReason === null,
        disabledReason,
        directEntry: null,
      };
    }

    if (context.cloudProviders.length === 0) {
      return {
        kind,
        requiresModelSelection: true,
        canSelect: false,
        disabledReason: "noModels",
        directEntry: null,
      };
    }
    const cloudChoices = buildFallbackModelChoices("cloud", context);
    if (cloudChoices.length === 0) {
      return {
        kind,
        requiresModelSelection: true,
        canSelect: false,
        disabledReason: "needsSecret",
        directEntry: null,
      };
    }
    return {
      kind,
      requiresModelSelection: true,
      canSelect: true,
      disabledReason: null,
      directEntry: null,
    };
  });
}
