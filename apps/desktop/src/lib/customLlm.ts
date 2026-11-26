import type {
  LlmCapability,
  LlmModel,
  LlmPreset,
  SaveCustomLlmInput,
  TestLlmConnectionInput,
} from "../services/dictation.ts";

export const ALL_LLM_CAPABILITIES: readonly LlmCapability[] = ["correct", "translate", "ask"];

export const CUSTOM_PRESET_ID = "__custom__";

const CHAT_COMPLETIONS_SUFFIX = "/chat/completions";
const DEFAULT_V1_CHAT_COMPLETIONS_PATH = "/v1/chat/completions";

export type CustomLlmDraft = {
  mode: "create" | "edit";
  id: string | null;
  presetId: string | null;
  name: string;
  endpoint: string;
  remoteModel: string;
  apiKey: string;
  hasStoredSecret: boolean;
  clearApiKey: boolean;
  capabilities: LlmCapability[];
};

export type EndpointPreview =
  | { ok: true; url: string; host: string; isLocal: boolean }
  | { ok: false; reason: "empty" | "invalid" };

export function createCustomLlmDraft(): CustomLlmDraft {
  return {
    mode: "create",
    id: null,
    presetId: null,
    name: "",
    endpoint: "",
    remoteModel: "",
    apiKey: "",
    hasStoredSecret: false,
    clearApiKey: false,
    capabilities: [...ALL_LLM_CAPABILITIES],
  };
}

export function editCustomLlmDraft(
  model: Pick<
    LlmModel,
    "id" | "customName" | "presetId" | "endpoint" | "remoteModel" | "hasSecret" | "capabilities"
  >,
): CustomLlmDraft {
  const ordered = orderLlmCapabilities(model.capabilities);
  return {
    mode: "edit",
    id: model.id,
    presetId: model.presetId,
    name: model.customName ?? "",
    endpoint: model.endpoint ?? "",
    remoteModel: model.remoteModel ?? "",
    apiKey: "",
    hasStoredSecret: model.hasSecret,
    clearApiKey: false,
    capabilities: ordered.length > 0 ? ordered : [...ALL_LLM_CAPABILITIES],
  };
}

export function applyPresetToDraft(
  draft: CustomLlmDraft,
  preset: LlmPreset | null,
): CustomLlmDraft {
  if (!preset) {
    return { ...draft, presetId: null };
  }
  return {
    ...draft,
    presetId: preset.id,
    endpoint: preset.endpoint,
    remoteModel: preset.recommendedModel,
  };
}

export function orderLlmCapabilities(items: readonly LlmCapability[]): LlmCapability[] {
  return ALL_LLM_CAPABILITIES.filter((capability) => items.includes(capability));
}

export function toggleLlmCapability(
  current: readonly LlmCapability[],
  capability: LlmCapability,
): LlmCapability[] {
  if (current.includes(capability)) {
    return orderLlmCapabilities(current.filter((item) => item !== capability));
  }
  return orderLlmCapabilities([...current, capability]);
}

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code < 0x20 || code === 0x7f) return true;
  }
  return false;
}

function isLoopbackHost(hostname: string): boolean {
  const normalized = hostname
    .replace(/^\[|\]$/g, "")
    .replace(/\.$/, "")
    .toLowerCase();
  if (normalized === "localhost" || normalized.endsWith(".localhost")) {
    return true;
  }
  if (normalized === "::1" || normalized === "0:0:0:0:0:0:0:1") {
    return true;
  }
  if (/^127\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.test(normalized)) {
    return true;
  }
  return false;
}

export function normalizeEndpointPreview(raw: string): EndpointPreview {
  if (hasControlChar(raw)) {
    return { ok: false, reason: "invalid" };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, reason: "empty" };
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return { ok: false, reason: "invalid" };
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return { ok: false, reason: "invalid" };
  }
  if (!parsed.hostname) {
    return { ok: false, reason: "invalid" };
  }
  if (parsed.username || parsed.password) {
    return { ok: false, reason: "invalid" };
  }
  parsed.hash = "";
  const cleanPath = parsed.pathname.replace(/\/+$/, "");
  if (!cleanPath) {
    parsed.pathname = DEFAULT_V1_CHAT_COMPLETIONS_PATH;
  } else if (cleanPath.endsWith(CHAT_COMPLETIONS_SUFFIX)) {
    parsed.pathname = cleanPath;
  } else {
    parsed.pathname = `${cleanPath}${CHAT_COMPLETIONS_SUFFIX}`;
  }
  return {
    ok: true,
    url: parsed.toString(),
    host: parsed.host,
    isLocal: isLoopbackHost(parsed.hostname),
  };
}

export function extractEndpointHost(endpoint: string | null): string | null {
  if (!endpoint) return null;
  const preview = normalizeEndpointPreview(endpoint);
  return preview.ok ? preview.host : null;
}

export function canTestCustomLlm(draft: Pick<CustomLlmDraft, "endpoint" | "remoteModel">): boolean {
  const endpoint = normalizeEndpointPreview(draft.endpoint);
  const model = draft.remoteModel.trim();
  return endpoint.ok && model.length > 0 && !hasControlChar(draft.remoteModel);
}

export function canSaveCustomLlm(
  draft: Pick<CustomLlmDraft, "endpoint" | "remoteModel" | "name" | "capabilities">,
): boolean {
  return (
    canTestCustomLlm(draft) &&
    !hasControlChar(draft.name) &&
    orderLlmCapabilities(draft.capabilities).length > 0
  );
}

export function toSaveCustomLlmInput(draft: CustomLlmDraft): SaveCustomLlmInput {
  const trimmedKey = draft.apiKey.trim();
  const clearApiKey = draft.mode === "edit" && draft.clearApiKey && trimmedKey.length === 0;
  return {
    id: draft.mode === "edit" ? draft.id : null,
    name: draft.name.trim(),
    presetId: draft.presetId,
    endpoint: draft.endpoint.trim(),
    remoteModel: draft.remoteModel.trim(),
    apiKey: trimmedKey.length > 0 ? trimmedKey : null,
    clearApiKey,
    capabilities: orderLlmCapabilities(draft.capabilities),
  };
}

export function toTestLlmConnectionInput(draft: CustomLlmDraft): TestLlmConnectionInput {
  const trimmedKey = draft.apiKey.trim();
  const clearApiKey = draft.mode === "edit" && draft.clearApiKey && trimmedKey.length === 0;
  return {
    endpoint: draft.endpoint.trim(),
    remoteModel: draft.remoteModel.trim(),
    presetId: draft.presetId,
    apiKey: trimmedKey.length > 0 ? trimmedKey : null,
    clearApiKey,
    existingModelId: draft.mode === "edit" ? draft.id : null,
  };
}
