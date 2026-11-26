import type {
  AsrEngineKind,
  CloudAsrProvider,
  DictationSettings,
  Model,
  ModelProgress,
} from "../services/dictation.ts";
import { effectiveSecretForConfig, isCloudProviderConfigured } from "./cloudAsr.ts";

export type ModelGroupKind = AsrEngineKind;

export type ModelGroup<T extends Pick<Model, "providedBySystem" | "runsInCloud"> = Model> = {
  kind: ModelGroupKind;
  models: T[];
};

export type ModelActionState =
  | { kind: "downloading"; percent: number }
  | { kind: "paused"; percent: number; downloadedBytes: number; totalBytes: number }
  | { kind: "verifying" }
  | { kind: "unpacking" }
  | { kind: "importing" }
  | { kind: "download" }
  | { kind: "inUse" }
  | { kind: "use"; canDelete: boolean };

export const ENGINE_KINDS: readonly ModelGroupKind[] = ["system", "local", "cloud"];

export type EngineUnavailableReason =
  | "unsupportedPlatform"
  | "osVersionTooOld"
  | "noModels"
  | "notDownloaded"
  | "localModelNotSelected"
  | "cloudNotConfigured"
  | "cloudModelNotSelected"
  | "needsSecret"
  | "sameAsPrimary"
  | "alreadyInFallback"
  | "noReadyModel";

export type EngineOption<
  T extends Pick<Model, "id" | "providedBySystem" | "runsInCloud" | "state"> = Model,
> = {
  kind: ModelGroupKind;
  available: boolean;
  unavailableReason: EngineUnavailableReason | null;
  models: T[];
  readyModels: T[];
};

export type ModelImportErrorKey =
  | "missingFiles"
  | "notFound"
  | "checksumMismatch"
  | "alreadyExists"
  | "modelStore"
  | "storage"
  | "unsupported";

export type ModelImportFailureCopy = {
  key: ModelImportErrorKey;
  params?: Record<string, string>;
};

export type ModelLanguageIssue =
  | { kind: "unsupportedLanguages"; languages: string[] }
  | { kind: "tooManyLanguages"; max: number }
  | { kind: "unsupportedCombination" };

type ParsedTag = {
  primary: string;
  primaryKey: string;
  script: string | null;
  region: string | null;
  normalized: string;
};

function parseLanguageTag(raw: string): ParsedTag | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const subtags = trimmed.split(/[-_]/);
  const first = subtags[0]?.toLowerCase() ?? "";
  if (!/^[a-z]{2,8}$/.test(first)) return null;

  const extlangs: string[] = [];
  let script: string | null = null;
  let region: string | null = null;
  const variants: string[] = [];
  let inExtension = false;

  for (const subtag of subtags.slice(1)) {
    if (!subtag || subtag.length > 8 || !/^[a-zA-Z0-9]+$/.test(subtag)) return null;
    if (inExtension || subtag.length === 1) {
      inExtension = true;
      variants.push(subtag.toLowerCase());
      continue;
    }
    const isAlpha = /^[a-zA-Z]+$/.test(subtag);
    const isDigits = /^[0-9]+$/.test(subtag);
    const beforeRegion = region === null && variants.length === 0;
    const beforeScript = script === null && beforeRegion;

    if (subtag.length === 3 && isAlpha && beforeScript && extlangs.length < 3) {
      extlangs.push(subtag.toLowerCase());
    } else if (subtag.length === 4 && isAlpha && beforeScript) {
      script = subtag.slice(0, 1).toUpperCase() + subtag.slice(1).toLowerCase();
    } else if (
      beforeRegion &&
      ((subtag.length === 2 && isAlpha) || (subtag.length === 3 && isDigits))
    ) {
      region = subtag.toUpperCase();
    } else {
      variants.push(subtag.toLowerCase());
    }
  }

  const parts = [first, ...extlangs];
  if (script) parts.push(script);
  if (region) parts.push(region);
  parts.push(...variants);
  return {
    primary: first,
    primaryKey: extlangs[0] ?? first,
    script,
    region,
    normalized: parts.join("-"),
  };
}

function lookupKeys(parsed: ParsedTag): string[] {
  const keys: string[] = [];
  const push = (key: string) => {
    if (!keys.includes(key)) keys.push(key);
  };
  push(parsed.normalized);
  const heads =
    parsed.primaryKey === parsed.primary ? [parsed.primary] : [parsed.primary, parsed.primaryKey];
  if (parsed.script && parsed.region) {
    for (const head of heads) push(`${head}-${parsed.script}-${parsed.region}`);
    for (const head of heads) push(`${head}-${parsed.script}`);
    for (const head of heads) push(`${head}-${parsed.region}`);
  } else if (parsed.script) {
    for (const head of heads) push(`${head}-${parsed.script}`);
  } else if (parsed.region) {
    for (const head of heads) push(`${head}-${parsed.region}`);
  }
  push(parsed.primaryKey);
  return keys;
}

export function resolveLocaleFromMap(
  tag: string,
  localeMap: Readonly<Record<string, string>>,
): string | null {
  const parsed = parseLanguageTag(tag);
  if (!parsed) return null;
  const normalizedEntries = new Map<string, string>();
  for (const [key, value] of Object.entries(localeMap)) {
    const parsedKey = parseLanguageTag(key);
    if (parsedKey && value.trim()) {
      normalizedEntries.set(parsedKey.normalized, value.trim());
    }
  }
  for (const key of lookupKeys(parsed)) {
    const hit = normalizedEntries.get(key);
    if (hit) return hit;
  }
  return null;
}

function canonicalPrimaryLanguage(tag: string): string {
  const parsed = parseLanguageTag(tag);
  if (parsed) return parsed.primaryKey;
  const normalized = tag.trim().replace(/_/g, "-");
  if (!normalized) return "";
  try {
    return new Intl.Locale(normalized).language.toLowerCase();
  } catch {
    return normalized.toLowerCase().split("-")[0] ?? "";
  }
}

export function checkModelLanguages(
  model:
    | (Pick<Model, "languages" | "languageMixing"> & Partial<Pick<Model, "localeMap">>)
    | null
    | undefined,
  languages: readonly string[],
): ModelLanguageIssue | null {
  if (!model || languages.length === 0) return null;

  const supported = new Set(model.languages.map(canonicalPrimaryLanguage).filter(Boolean));
  const unsupported = languages.filter((tag) => !supported.has(canonicalPrimaryLanguage(tag)));
  if (unsupported.length > 0) {
    return { kind: "unsupportedLanguages", languages: unsupported };
  }

  const localeMap = model.localeMap;
  if (localeMap && Object.keys(localeMap).length > 0) {
    const tagsToCheck =
      model.languageMixing?.kind === "firstOnly" ? languages.slice(0, 1) : languages;
    const unmapped = tagsToCheck.filter((tag) => !resolveLocaleFromMap(tag, localeMap));
    if (unmapped.length > 0) {
      return { kind: "unsupportedLanguages", languages: unmapped };
    }
  }

  const distinct = [...new Set(languages.map(canonicalPrimaryLanguage).filter(Boolean))];
  if (!model.languageMixing || distinct.length <= 1) return null;

  switch (model.languageMixing.kind) {
    case "one":
    case "firstOnly":
    case "autoDetectOne":
      return null;
    case "mixed":
      if (
        model.languageMixing.maxLanguages !== null &&
        distinct.length > model.languageMixing.maxLanguages
      ) {
        return { kind: "tooManyLanguages", max: model.languageMixing.maxLanguages };
      }
      return null;
    case "mixedWithinGroups": {
      const fits = model.languageMixing.groups.some((group) => {
        const members = new Set(group.map(canonicalPrimaryLanguage).filter(Boolean));
        return distinct.every((code) => members.has(code));
      });
      return fits ? null : { kind: "unsupportedCombination" };
    }
  }
}

export function modelKind(model: Pick<Model, "providedBySystem" | "runsInCloud">): ModelGroupKind {
  if (model.providedBySystem) return "system";
  if (model.runsInCloud) return "cloud";
  return "local";
}

export function groupModels<T extends Pick<Model, "providedBySystem" | "runsInCloud">>(
  models: readonly T[],
): ModelGroup<T>[] {
  const local: T[] = [];
  const system: T[] = [];
  const cloud: T[] = [];
  for (const model of models) {
    const kind = modelKind(model);
    if (kind === "system") system.push(model);
    else if (kind === "cloud") cloud.push(model);
    else local.push(model);
  }
  const groups: ModelGroup<T>[] = [];
  if (local.length > 0) groups.push({ kind: "local", models: local });
  if (system.length > 0) groups.push({ kind: "system", models: system });
  if (cloud.length > 0) groups.push({ kind: "cloud", models: cloud });
  return groups;
}

export function modelActionState(
  model: Pick<Model, "id" | "providedBySystem" | "state"> &
    Partial<Pick<Model, "downloadedBytes" | "sizeBytes">>,
  chosenId: string | null,
  progress?: Pick<ModelProgress, "downloadedBytes" | "totalBytes"> &
    Partial<Pick<ModelProgress, "phase">>,
  importing = false,
): ModelActionState {
  if (model.providedBySystem) {
    return chosenId === model.id ? { kind: "inUse" } : { kind: "use", canDelete: false };
  }
  if (importing) {
    return { kind: "importing" };
  }
  if (progress?.phase === "verifying") {
    return { kind: "verifying" };
  }
  if (progress?.phase === "unpacking") {
    return { kind: "unpacking" };
  }
  if (progress || model.state === "downloading") {
    const downloaded = progress?.downloadedBytes ?? model.downloadedBytes ?? 0;
    const total = progress?.totalBytes ?? model.sizeBytes ?? 0;
    const percent = total > 0 ? Math.min(100, Math.floor((downloaded / total) * 100)) : 0;
    return { kind: "downloading", percent };
  }
  if (model.state === "paused") {
    const downloadedBytes = model.downloadedBytes ?? 0;
    const totalBytes = model.sizeBytes ?? 0;
    const percent =
      totalBytes > 0 ? Math.min(100, Math.floor((downloadedBytes / totalBytes) * 100)) : 0;
    return { kind: "paused", percent, downloadedBytes, totalBytes };
  }
  if (model.state !== "installed") {
    return { kind: "download" };
  }
  return chosenId === model.id ? { kind: "inUse" } : { kind: "use", canDelete: true };
}

export function resolveModelImportFailure(
  error: unknown,
  model: Pick<Model, "files">,
): ModelImportFailureCopy | null {
  if (typeof error !== "object" || error === null || !("reason" in error)) {
    return null;
  }
  const reason = (error as { reason: unknown }).reason;
  if (typeof reason !== "string") return null;
  switch (reason) {
    case "notFound": {
      const files = (model.files ?? []).filter((file) => file.trim().length > 0);
      return files.length > 0
        ? { key: "missingFiles", params: { files: files.join(", ") } }
        : { key: "notFound" };
    }
    case "checksumMismatch":
      return { key: "checksumMismatch" };
    case "alreadyExists":
      return { key: "alreadyExists" };
    case "modelStore":
      return { key: "modelStore" };
    case "storage":
      return { key: "storage" };
    case "unsupported":
      return { key: "unsupported" };
    default:
      return null;
  }
}

export const SYSTEM_MODEL_IDS = ["system-speech", "system-llm", "system-translate"] as const;

export type SystemModelId = (typeof SYSTEM_MODEL_IDS)[number];

export type SystemModelNameKey = `settings.models.systemNames.${SystemModelId}`;

export function systemModelNameKey(
  model: Pick<Model, "id" | "providedBySystem">,
): SystemModelNameKey | null {
  if (!model.providedBySystem) return null;
  if (
    model.id === "system-speech" ||
    model.id === "system-llm" ||
    model.id === "system-translate"
  ) {
    return `settings.models.systemNames.${model.id}`;
  }
  return null;
}

export function displayModelName(
  model: Pick<Model, "id" | "name" | "providedBySystem">,
  translate: (key: SystemModelNameKey) => string,
): string {
  const key = systemModelNameKey(model);
  return key ? translate(key) : model.name;
}

export function isModelAvailable(model: Pick<Model, "providedBySystem" | "state">): boolean {
  return model.providedBySystem || model.state === "installed";
}

export function hasReadyModel(
  models: readonly Pick<Model, "providedBySystem" | "state">[],
): boolean {
  return models.some(isModelAvailable);
}

const BYTES_PER_KB = 1_000;
const BYTES_PER_MB = 1_000_000;
const BYTES_PER_GB = 1_000_000_000;

export function megabytes(bytes: number): number {
  return Math.max(1, Math.round(bytes / BYTES_PER_MB));
}

export function formatModelSize(bytes: number): string {
  if (bytes >= BYTES_PER_GB) {
    return `${(bytes / BYTES_PER_GB).toFixed(1)} GB`;
  }
  return `${megabytes(bytes)} MB`;
}

export function formatTransferSize(bytes: number): string {
  if (bytes >= BYTES_PER_GB) {
    return `${(bytes / BYTES_PER_GB).toFixed(1)} GB`;
  }
  if (bytes >= BYTES_PER_MB) {
    return `${Math.round(bytes / BYTES_PER_MB)} MB`;
  }
  if (bytes >= BYTES_PER_KB) {
    return `${Math.round(bytes / BYTES_PER_KB)} KB`;
  }
  return `${Math.max(0, Math.round(bytes))} B`;
}

export function filterModelsByQuery<T>(
  items: readonly T[],
  query: string,
  getTexts: (item: T) => readonly (string | null | undefined)[],
): T[] {
  const wanted = query.trim().toLowerCase();
  if (!wanted) return [...items];
  return items.filter((item) =>
    getTexts(item).some((text) => text != null && text.toLowerCase().includes(wanted)),
  );
}

export function buildPrimaryEngineOptions<
  T extends Pick<Model, "id" | "providedBySystem" | "runsInCloud" | "state">,
>(
  models: readonly T[],
  cloudProviders: readonly Pick<CloudAsrProvider, "id" | "hasSecret">[],
  supportsSystemAssets: boolean,
  systemAssetsAvailable: boolean | null,
): EngineOption<T>[] {
  return ENGINE_KINDS.map((kind) => {
    if (kind === "cloud") {
      if (cloudProviders.length === 0) {
        return {
          kind,
          available: false,
          unavailableReason: "noModels",
          models: [],
          readyModels: [],
        };
      }
      return {
        kind,
        available: true,
        unavailableReason: null,
        models: [],
        readyModels: [],
      };
    }
    const engineModels = models.filter((model) => modelKind(model) === kind);
    const readyModels = engineModels.filter(isModelAvailable);
    if (kind === "system") {
      if (engineModels.length === 0) {
        return {
          kind,
          available: false,
          unavailableReason: "unsupportedPlatform",
          models: engineModels,
          readyModels: [],
        };
      }
      if (supportsSystemAssets && systemAssetsAvailable === false) {
        return {
          kind,
          available: false,
          unavailableReason: "osVersionTooOld",
          models: engineModels,
          readyModels: [],
        };
      }
      return {
        kind,
        available: true,
        unavailableReason: null,
        models: engineModels,
        readyModels,
      };
    }
    if (engineModels.length === 0) {
      return {
        kind,
        available: false,
        unavailableReason: "noModels",
        models: engineModels,
        readyModels: [],
      };
    }
    return {
      kind,
      available: true,
      unavailableReason: null,
      models: engineModels,
      readyModels,
    };
  });
}

export type ActiveAsrSelection = {
  engine: AsrEngineKind;
  name: string;
  languages: string[];
  languageMixing: Model["languageMixing"];
  localeMap: Model["localeMap"];
  ready: boolean;
};

export function resolveActiveAsrSelection(
  settings: Pick<DictationSettings, "engine" | "localModel" | "cloudAsr"> | null | undefined,
  models: readonly Model[],
  cloudProviders: readonly CloudAsrProvider[],
  translateSystemName: (key: SystemModelNameKey) => string,
): ActiveAsrSelection | null {
  if (!settings?.engine) return null;
  if (settings.engine === "system") {
    const systemModel = models.find((model) => model.providedBySystem);
    if (!systemModel) return null;
    return {
      engine: "system",
      name: displayModelName(systemModel, translateSystemName),
      languages: systemModel.languages,
      languageMixing: systemModel.languageMixing,
      localeMap: systemModel.localeMap,
      ready: true,
    };
  }
  if (settings.engine === "local") {
    if (!settings.localModel) return null;
    const localModel = models.find(
      (model) => !model.providedBySystem && !model.runsInCloud && model.id === settings.localModel,
    );
    if (!localModel) return null;
    return {
      engine: "local",
      name: displayModelName(localModel, translateSystemName),
      languages: localModel.languages,
      languageMixing: localModel.languageMixing,
      localeMap: localModel.localeMap,
      ready: localModel.state === "installed",
    };
  }
  if (!settings.cloudAsr) return null;
  const provider = cloudProviders.find((item) => item.id === settings.cloudAsr?.provider);
  if (!provider || !settings.cloudAsr.model.trim()) return null;
  const secretState = effectiveSecretForConfig(
    provider,
    settings.cloudAsr.region,
    settings.cloudAsr.endpoint,
  );
  return {
    engine: "cloud",
    name: `${provider.name} · ${settings.cloudAsr.model}`,
    languages: provider.languages,
    languageMixing: provider.languageMixing,
    localeMap: null,
    ready: secretState.hasSecret,
  };
}

export function hasAnyReadySpeechOption(
  models: readonly Pick<Model, "providedBySystem" | "state">[],
  cloudProviders: readonly Pick<CloudAsrProvider, "id" | "secretKey" | "hasSecret" | "regions">[],
  settings: Pick<DictationSettings, "cloudAsr" | "cloudAsrProviders"> | null | undefined,
): boolean {
  if (hasReadyModel(models)) return true;
  return cloudProviders.some((provider) => isCloudProviderConfigured(provider, settings));
}
