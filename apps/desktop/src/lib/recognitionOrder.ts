import type {
  AsrEngineKind,
  CloudAsrProvider,
  DictationSettings,
  SavedCloudAsr,
  SavedFallback,
} from "../services/dictation.ts";

export type PrimaryAsrConfig = Pick<DictationSettings, "engine" | "localModel" | "cloudAsr">;

export type CloudProviderLookup = Pick<CloudAsrProvider, "id" | "defaultEndpoint" | "regions">;

function canonicalCloudTarget(
  providerId: string,
  region: string | null | undefined,
  endpoint: string | null | undefined,
  cloudProviders?: readonly CloudProviderLookup[],
): string {
  const trimmedEndpoint = endpoint?.trim() ?? "";
  const trimmedRegion = region?.trim() ?? "";
  const provider = cloudProviders?.find((item) => item.id === providerId) ?? null;
  if (provider) {
    if (trimmedEndpoint) return trimmedEndpoint;
    if (trimmedRegion) {
      const matched = provider.regions.find(
        (item) => item.id.toLowerCase() === trimmedRegion.toLowerCase(),
      );
      if (matched) return matched.endpoint;
    }
    if (provider.defaultEndpoint?.trim()) return provider.defaultEndpoint.trim();
  }
  if (trimmedEndpoint) return trimmedEndpoint;
  if (trimmedRegion) return trimmedRegion.toLowerCase();
  return "";
}

export function fallbackIdentityKey(
  entry: SavedFallback,
  cloudProviders?: readonly CloudProviderLookup[],
): string | null {
  if (entry.engine === "system") return "system";
  if (entry.engine === "local") {
    const modelId = entry.modelId.trim();
    return modelId ? `local:${modelId}` : null;
  }
  const provider = entry.provider.trim();
  const model = entry.model.trim();
  if (!provider || !model) return null;
  const target = canonicalCloudTarget(provider, entry.region, entry.endpoint, cloudProviders);
  return `cloud:${provider}:${model}:${target}`;
}

export function cloudSelectionToFallback(
  cloud: SavedCloudAsr | null | undefined,
): SavedFallback | null {
  if (!cloud) return null;
  const provider = cloud.provider.trim();
  const model = cloud.model.trim();
  if (!provider || !model) return null;
  return {
    engine: "cloud",
    provider,
    model,
    region: cloud.region?.trim() || null,
    endpoint: cloud.endpoint?.trim() || null,
  };
}

export function primaryFallbackIdentity(
  primary: PrimaryAsrConfig,
  cloudProviders?: readonly CloudProviderLookup[],
): string | null {
  if (primary.engine === "system") return "system";
  if (primary.engine === "local") {
    const modelId = primary.localModel?.trim() ?? "";
    return modelId ? `local:${modelId}` : null;
  }
  if (primary.engine === "cloud") {
    const asFallback = cloudSelectionToFallback(primary.cloudAsr);
    return asFallback ? fallbackIdentityKey(asFallback, cloudProviders) : null;
  }
  return null;
}

export function normalizeFallbacks(
  settings: PrimaryAsrConfig & Pick<DictationSettings, "fallbacks">,
  cloudProviders?: readonly CloudProviderLookup[],
): SavedFallback[] {
  const primaryKey = primaryFallbackIdentity(settings, cloudProviders);
  const seen = new Set<string>();
  const normalized: SavedFallback[] = [];
  for (const entry of settings.fallbacks) {
    const key = fallbackIdentityKey(entry, cloudProviders);
    if (!key || key === primaryKey || seen.has(key)) continue;
    seen.add(key);
    normalized.push(entry);
  }
  return normalized;
}

export function filterFallbacksForPrimary(
  nextPrimary: PrimaryAsrConfig,
  fallbacks: readonly SavedFallback[],
  cloudProviders?: readonly CloudProviderLookup[],
): { fallbacks: SavedFallback[]; removedFromFallbacks: boolean } {
  const primaryKey = primaryFallbackIdentity(nextPrimary, cloudProviders);
  const nextFallbacks = fallbacks.filter((entry) => {
    const key = fallbackIdentityKey(entry, cloudProviders);
    return key !== null && key !== primaryKey;
  });
  return {
    fallbacks: nextFallbacks,
    removedFromFallbacks: nextFallbacks.length !== fallbacks.length,
  };
}

export function addFallbackEntry(
  settings: PrimaryAsrConfig & Pick<DictationSettings, "fallbacks">,
  entry: SavedFallback,
  cloudProviders?: readonly CloudProviderLookup[],
): SavedFallback[] | null {
  const key = fallbackIdentityKey(entry, cloudProviders);
  if (!key) return null;
  const primaryKey = primaryFallbackIdentity(settings, cloudProviders);
  if (key === primaryKey) return null;
  const current = normalizeFallbacks(settings, cloudProviders);
  if (current.some((item) => fallbackIdentityKey(item, cloudProviders) === key)) {
    return null;
  }
  return [...current, entry];
}

export function removeFallbackAt(
  fallbacks: readonly SavedFallback[],
  index: number,
): SavedFallback[] | null {
  if (index < 0 || index >= fallbacks.length) return null;
  return [...fallbacks.slice(0, index), ...fallbacks.slice(index + 1)];
}

export function moveFallbackAt(
  fallbacks: readonly SavedFallback[],
  index: number,
  direction: "up" | "down",
): SavedFallback[] | null {
  const targetIndex = direction === "up" ? index - 1 : index + 1;
  if (
    index < 0 ||
    index >= fallbacks.length ||
    targetIndex < 0 ||
    targetIndex >= fallbacks.length
  ) {
    return null;
  }
  const next = [...fallbacks];
  const [moved] = next.splice(index, 1);
  next.splice(targetIndex, 0, moved);
  return next;
}

export function planPostLocalInstall(
  settings: Pick<DictationSettings, "engine" | "localModel" | "fallbacks"> & {
    cloudAsr?: SavedCloudAsr | null;
  },
  modelId: string,
  activateAsPrimary = false,
): Pick<DictationSettings, "engine" | "localModel" | "fallbacks"> | null {
  const shouldActivate =
    activateAsPrimary || !settings.engine || (settings.engine === "local" && !settings.localModel);
  if (!shouldActivate) return null;

  const nextEngine: AsrEngineKind = "local";
  const filtered = filterFallbacksForPrimary(
    { engine: nextEngine, localModel: modelId, cloudAsr: settings.cloudAsr ?? null },
    settings.fallbacks,
  );
  return {
    engine: nextEngine,
    localModel: modelId,
    fallbacks: filtered.fallbacks,
  };
}
