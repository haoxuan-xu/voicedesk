import type {
  CloudAsrProvider,
  CloudAsrRegion,
  DictationSettings,
  SaveCloudAsrProviderInput,
  SavedCloudAsrProviderConfig,
} from "../services/dictation.ts";

export const CUSTOM_REGION_VALUE = "__custom_region__";

export type CloudAsrProviderDraft = {
  providerId: string;
  model: string;
  region: string | null;
  endpoint: string;
  apiKey: string;
  hasStoredSecret: boolean;
  clearApiKey: boolean;
};

export type CloudAsrEndpointValidation =
  | { ok: true; url: string }
  | { ok: false; reason: "empty" | "invalid" };

export type EffectiveCloudSecret = {
  secretKey: string;
  hasSecret: boolean;
};

export function cloudProviderSavedConfig(
  providerId: string,
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null | undefined,
): SavedCloudAsrProviderConfig | null {
  if (!settings) return null;
  const fromMap = settings.cloudAsrProviders?.[providerId];
  if (fromMap) return fromMap;
  if (settings.cloudAsr && settings.cloudAsr.provider === providerId) {
    return {
      model: settings.cloudAsr.model,
      region: settings.cloudAsr.region,
      endpoint: settings.cloudAsr.endpoint,
    };
  }
  return null;
}

export function effectiveSecretForConfig(
  provider: Pick<CloudAsrProvider, "secretKey" | "hasSecret" | "regions">,
  regionId: string | null | undefined,
  endpoint: string | null | undefined,
): EffectiveCloudSecret {
  const trimmedEndpoint = endpoint?.trim() ?? "";
  const byEndpoint = trimmedEndpoint
    ? (provider.regions.find((item) => item.endpoint === trimmedEndpoint) ?? null)
    : null;
  const byId = regionId ? (provider.regions.find((item) => item.id === regionId) ?? null) : null;
  const matched =
    byId && (!trimmedEndpoint || byId.endpoint === trimmedEndpoint) ? byId : byEndpoint;
  if (matched) {
    return { secretKey: matched.secretKey, hasSecret: matched.hasSecret };
  }
  return { secretKey: provider.secretKey, hasSecret: provider.hasSecret };
}

export function providerHasAnySecret(
  provider: Pick<CloudAsrProvider, "hasSecret" | "regions">,
): boolean {
  return provider.hasSecret || provider.regions.some((region) => region.hasSecret);
}

export function removableSecretKeyForProvider(
  provider: Pick<CloudAsrProvider, "id" | "secretKey" | "hasSecret" | "regions">,
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null | undefined,
): string | null {
  const saved = cloudProviderSavedConfig(provider.id, settings);
  if (saved) {
    const active = effectiveSecretForConfig(provider, saved.region, saved.endpoint);
    if (active.hasSecret) return active.secretKey;
  }
  if (provider.hasSecret) return provider.secretKey;
  const regional = provider.regions.find((region) => region.hasSecret);
  return regional ? regional.secretKey : null;
}

export function isCloudProviderConfigured(
  provider: Pick<CloudAsrProvider, "id" | "secretKey" | "hasSecret" | "regions">,
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null | undefined,
): boolean {
  const config = cloudProviderSavedConfig(provider.id, settings);
  if (!config?.model?.trim()) return false;
  return effectiveSecretForConfig(provider, config.region, config.endpoint).hasSecret;
}

export function isCloudProviderActive(
  provider: Pick<CloudAsrProvider, "id" | "secretKey" | "hasSecret" | "regions">,
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null | undefined,
): boolean {
  return (
    isCloudProviderConfigured(provider, settings) && settings?.cloudAsr?.provider === provider.id
  );
}

export function localizedRegionName(region: CloudAsrRegion, locale: string): string {
  const names = region.localizedNames ?? {};
  const entries = Object.entries(names);
  if (entries.length === 0) return region.name;

  const normalizedLocale = locale.trim().replace(/_/g, "-").toLowerCase();
  if (normalizedLocale) {
    const exact = entries.find(
      ([tag]) => tag.trim().replace(/_/g, "-").toLowerCase() === normalizedLocale,
    );
    if (exact?.[1]?.trim()) return exact[1].trim();

    const primary = normalizedLocale.split("-")[0];
    const byPrimary = entries.find(
      ([tag]) => tag.trim().replace(/_/g, "-").toLowerCase().split("-")[0] === primary,
    );
    if (byPrimary?.[1]?.trim()) return byPrimary[1].trim();
  }
  return region.name;
}

export function createCloudAsrDraft(
  provider: CloudAsrProvider,
  savedConfig: SavedCloudAsrProviderConfig | null,
): CloudAsrProviderDraft {
  const savedRegion = savedConfig?.region
    ? (provider.regions.find((item) => item.id === savedConfig.region)?.id ?? null)
    : null;
  const regionEndpoint = savedRegion
    ? (provider.regions.find((item) => item.id === savedRegion)?.endpoint ?? null)
    : null;
  const endpoint =
    savedConfig?.endpoint?.trim() || regionEndpoint || provider.defaultEndpoint?.trim() || "";
  const matchedRegion =
    savedRegion ?? provider.regions.find((item) => item.endpoint === endpoint)?.id ?? null;
  const secretState = effectiveSecretForConfig(provider, matchedRegion, endpoint);

  return {
    providerId: provider.id,
    model: savedConfig?.model ?? "",
    region: matchedRegion,
    endpoint,
    apiKey: "",
    hasStoredSecret: secretState.hasSecret,
    clearApiKey: false,
  };
}

function hasControlChars(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

export function validateCloudAsrEndpoint(raw: string): CloudAsrEndpointValidation {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: false, reason: "empty" };
  if (hasControlChars(trimmed) || /\s/.test(trimmed)) {
    return { ok: false, reason: "invalid" };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, reason: "invalid" };
  }
  if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
    return { ok: false, reason: "invalid" };
  }
  if (!parsed.hostname || parsed.username || parsed.password) {
    return { ok: false, reason: "invalid" };
  }
  return { ok: true, url: trimmed };
}

export function selectedRegionValue(
  draft: Pick<CloudAsrProviderDraft, "region" | "endpoint">,
  provider: Pick<CloudAsrProvider, "regions">,
): string {
  const trimmedEndpoint = draft.endpoint.trim();
  const matched = provider.regions.find((item) => item.endpoint === trimmedEndpoint);
  if (matched) return matched.id;
  if (trimmedEndpoint) return CUSTOM_REGION_VALUE;
  if (draft.region && provider.regions.some((item) => item.id === draft.region)) {
    return draft.region;
  }
  return "";
}

export function applyRegionChoice(
  draft: CloudAsrProviderDraft,
  provider: Pick<CloudAsrProvider, "secretKey" | "hasSecret" | "regions">,
  choice: string,
): CloudAsrProviderDraft {
  if (choice === CUSTOM_REGION_VALUE) {
    const secretState = effectiveSecretForConfig(provider, null, null);
    return {
      ...draft,
      region: null,
      hasStoredSecret: secretState.hasSecret,
      clearApiKey: false,
    };
  }
  const region = provider.regions.find((item) => item.id === choice);
  if (!region) return draft;
  const secretState = effectiveSecretForConfig(provider, region.id, region.endpoint);
  return {
    ...draft,
    region: region.id,
    endpoint: region.endpoint,
    hasStoredSecret: secretState.hasSecret,
    clearApiKey: false,
  };
}

export function updateDraftEndpoint(
  draft: CloudAsrProviderDraft,
  provider: Pick<CloudAsrProvider, "secretKey" | "hasSecret" | "regions">,
  endpoint: string,
): CloudAsrProviderDraft {
  const trimmed = endpoint.trim();
  const matched = provider.regions.find((item) => item.endpoint === trimmed);
  const region = matched ? matched.id : null;
  const secretState = effectiveSecretForConfig(provider, region, trimmed);
  return {
    ...draft,
    endpoint,
    region,
    hasStoredSecret: secretState.hasSecret,
    clearApiKey: draft.clearApiKey && secretState.hasSecret,
  };
}

export function canSaveCloudAsrDraft(draft: CloudAsrProviderDraft): boolean {
  const modelValid = draft.model.trim().length > 0 && !hasControlChars(draft.model);
  if (!modelValid) return false;
  if (!validateCloudAsrEndpoint(draft.endpoint).ok) return false;
  if (draft.clearApiKey) {
    return draft.hasStoredSecret;
  }
  return draft.hasStoredSecret || draft.apiKey.trim().length > 0;
}

export function toSaveCloudAsrInput(
  draft: CloudAsrProviderDraft,
  options: { activateAsCloudModel: boolean; activateAsPrimaryEngine: boolean },
): SaveCloudAsrProviderInput {
  const trimmedKey = draft.apiKey.trim();
  return {
    provider: draft.providerId,
    model: draft.model.trim(),
    region: draft.region,
    endpoint: draft.endpoint.trim(),
    apiKey: draft.clearApiKey ? null : trimmedKey.length > 0 ? trimmedKey : null,
    clearApiKey: draft.clearApiKey,
    activateAsCloudModel: options.activateAsCloudModel,
    activateAsPrimaryEngine: options.activateAsPrimaryEngine,
  };
}
