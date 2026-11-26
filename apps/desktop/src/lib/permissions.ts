export type PermissionKind =
  | "microphone"
  | "accessibility"
  | "inputMonitoring"
  | "systemAudio"
  | "portalGlobalShortcuts"
  | "portalRemoteInput";

export const PERMISSION_KINDS: readonly PermissionKind[] = [
  "microphone",
  "accessibility",
  "inputMonitoring",
  "systemAudio",
  "portalGlobalShortcuts",
  "portalRemoteInput",
];

export type PermissionStatus = "granted" | "denied" | "notDetermined" | "restricted";

export type Permission = {
  kind: PermissionKind;
  status: PermissionStatus;
};
