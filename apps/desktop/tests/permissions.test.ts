import assert from "node:assert/strict";
import { test } from "node:test";
import { PERMISSION_KINDS } from "../src/lib/permissions.ts";

test("permission kinds include camelCase desktop portal authorizations", () => {
  assert.deepEqual(PERMISSION_KINDS, [
    "microphone",
    "accessibility",
    "inputMonitoring",
    "systemAudio",
    "portalGlobalShortcuts",
    "portalRemoteInput",
  ]);
});
