import systemHelpersConfig from "../../../../helpers/system-helpers.json" with { type: "json" };

export function formatMacosVersion(raw: string): string {
  const trimmed = raw.trim();
  return trimmed.endsWith(".0") ? trimmed.slice(0, -2) : trimmed;
}

export const MINIMUM_SYSTEM_HELPER_MACOS_VERSION: string = formatMacosVersion(
  systemHelpersConfig.minimumMacosVersion,
);
