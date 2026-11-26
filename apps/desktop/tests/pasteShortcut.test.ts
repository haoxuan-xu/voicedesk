import assert from "node:assert/strict";
import { test } from "node:test";
import {
  EMPTY_PLATFORM_CAPABILITIES,
  PASTE_SHORTCUTS,
  availablePasteShortcuts,
  canSelectPasteShortcut,
  copiedCapsuleNotice,
  resolvePasteShortcut,
  showsPasteShortcutSetting,
} from "../src/lib/platformCapabilities.ts";

test("gates paste shortcut UI strictly on reported platform capabilities", () => {
  const singleOption = { pasteShortcuts: ["standard"] as const };
  const multiOption = {
    pasteShortcuts: ["standard", "ctrl-shift-v", "shift-insert"] as const,
  };

  assert.equal(showsPasteShortcutSetting(EMPTY_PLATFORM_CAPABILITIES), false);
  assert.equal(
    showsPasteShortcutSetting({ pasteShortcuts: [...singleOption.pasteShortcuts] }),
    false,
  );
  assert.equal(
    showsPasteShortcutSetting({ pasteShortcuts: [...multiOption.pasteShortcuts] }),
    true,
  );

  assert.deepEqual(availablePasteShortcuts({ pasteShortcuts: [...singleOption.pasteShortcuts] }), [
    "standard",
  ]);
  assert.deepEqual(availablePasteShortcuts({ pasteShortcuts: [...multiOption.pasteShortcuts] }), [
    "standard",
    "ctrl-shift-v",
    "shift-insert",
  ]);

  assert.equal(canSelectPasteShortcut("standard", { pasteShortcuts: ["standard"] }), true);
  assert.equal(canSelectPasteShortcut("ctrl-shift-v", { pasteShortcuts: ["standard"] }), false);
  assert.equal(canSelectPasteShortcut("shift-insert", { pasteShortcuts: ["standard"] }), false);
  assert.equal(
    canSelectPasteShortcut("ctrl-shift-v", { pasteShortcuts: [...multiOption.pasteShortcuts] }),
    true,
  );
  assert.equal(
    canSelectPasteShortcut("shift-insert", { pasteShortcuts: [...multiOption.pasteShortcuts] }),
    true,
  );
});

test("resolves saved paste shortcuts against available platform options", () => {
  const all = { pasteShortcuts: [...PASTE_SHORTCUTS] };
  const standardOnly = {
    pasteShortcuts: ["standard"] as ("standard" | "ctrl-shift-v" | "shift-insert")[],
  };

  assert.equal(resolvePasteShortcut("ctrl-shift-v", all), "ctrl-shift-v");
  assert.equal(resolvePasteShortcut("shift-insert", all), "shift-insert");
  assert.equal(resolvePasteShortcut(null, all), "standard");

  assert.equal(resolvePasteShortcut("ctrl-shift-v", standardOnly), "standard");
  assert.equal(resolvePasteShortcut(null, standardOnly), "standard");
  assert.equal(resolvePasteShortcut("standard", EMPTY_PLATFORM_CAPABILITIES), null);
});

test("capsule copied notice selects platform and user paste shortcut keys", () => {
  assert.equal(copiedCapsuleNotice("macos", "standard"), "copiedCommandV");
  assert.equal(copiedCapsuleNotice("macos", null), "copiedCommandV");
  assert.equal(copiedCapsuleNotice("windows", "standard"), "copiedCtrlV");
  assert.equal(copiedCapsuleNotice("linux", "standard"), "copiedCtrlV");
  assert.equal(copiedCapsuleNotice("windows", "ctrl-shift-v"), "copiedCtrlShiftV");
  assert.equal(copiedCapsuleNotice("linux", "ctrl-shift-v"), "copiedCtrlShiftV");
  assert.equal(copiedCapsuleNotice("windows", "shift-insert"), "copiedShiftInsert");
  assert.equal(copiedCapsuleNotice("linux", "shift-insert"), "copiedShiftInsert");
  assert.equal(copiedCapsuleNotice("", "standard"), "copied");
  assert.equal(copiedCapsuleNotice("", null), "copied");
});
