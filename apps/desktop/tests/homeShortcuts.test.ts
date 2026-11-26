import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  ASK_SHORTCUT_ID,
  DICTATE_SHORTCUT_ID,
  TRANSLATE_SHORTCUT_ID,
  findHotkeyById,
  resolveHomeShortcutCards,
} from "../src/lib/homeShortcuts.ts";
import {
  EMPTY_SHORTCUT_CAPABILITIES,
  FULL_SHORTCUT_CAPABILITIES,
} from "../src/lib/platformCapabilities.ts";
import type { PlatformInitialHotkeys } from "../src/lib/translation.ts";
import type { Hotkey } from "../src/services/dictation.ts";

const SHIPPED_HOTKEYS = (
  JSON.parse(readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8")) as {
    dictation: { initialSettings: { hotkeys: PlatformInitialHotkeys } };
  }
).dictation.initialSettings.hotkeys;

const MACOS_CAPS = { platform: "macos", shortcuts: FULL_SHORTCUT_CAPABILITIES };
const WINDOWS_CAPS = { platform: "windows", shortcuts: FULL_SHORTCUT_CAPABILITIES };
const LINUX_X11_CAPS = { platform: "linux", shortcuts: FULL_SHORTCUT_CAPABILITIES };
const LINUX_WAYLAND_CAPS = { platform: "linux", shortcuts: EMPTY_SHORTCUT_CAPABILITIES };

test("resolves home shortcut cards strictly from saved user settings", () => {
  const macDictate: Hotkey = {
    id: DICTATE_SHORTCUT_ID,
    modifiers: ["fn"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  const macTranslate: Hotkey = {
    id: TRANSLATE_SHORTCUT_ID,
    modifiers: ["fn", "left-shift"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  const customAsk: Hotkey = {
    id: ASK_SHORTCUT_ID,
    modifiers: ["left-meta"],
    key: "k",
    triggerMode: "toggle-on-press",
  };

  assert.deepEqual(
    resolveHomeShortcutCards([macDictate, macTranslate], SHIPPED_HOTKEYS, MACOS_CAPS),
    [
      { id: "dictate", hotkey: macDictate },
      { id: "translate", hotkey: macTranslate },
      { id: "ask", hotkey: null },
    ],
  );

  const winDictate: Hotkey = {
    id: DICTATE_SHORTCUT_ID,
    modifiers: ["right-control"],
    key: null,
    triggerMode: "toggle-on-press",
  };
  assert.deepEqual(resolveHomeShortcutCards([winDictate], SHIPPED_HOTKEYS, WINDOWS_CAPS), [
    { id: "dictate", hotkey: winDictate },
    { id: "translate", hotkey: null },
    { id: "ask", hotkey: null },
  ]);

  assert.deepEqual(
    resolveHomeShortcutCards([macDictate, macTranslate, customAsk], SHIPPED_HOTKEYS, MACOS_CAPS),
    [
      { id: "dictate", hotkey: macDictate },
      { id: "translate", hotkey: macTranslate },
      { id: "ask", hotkey: customAsk },
    ],
  );

  assert.equal(findHotkeyById([macDictate, macTranslate], "translate"), macTranslate);
  assert.equal(findHotkeyById([winDictate], "ask"), null);
});

test("resolves all three cards from shipped platform initial values when settings are not saved yet and never guesses unknown platforms", () => {
  assert.deepEqual(resolveHomeShortcutCards(undefined, SHIPPED_HOTKEYS, MACOS_CAPS), [
    {
      id: "dictate",
      hotkey: { id: "dictate", modifiers: ["fn"], key: null, triggerMode: "toggle-on-press" },
    },
    {
      id: "translate",
      hotkey: {
        id: "translate",
        modifiers: ["fn", "left-shift"],
        key: null,
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "ask",
      hotkey: { id: "ask", modifiers: ["fn"], key: "space", triggerMode: "toggle-on-press" },
    },
  ]);

  assert.deepEqual(resolveHomeShortcutCards(undefined, SHIPPED_HOTKEYS, WINDOWS_CAPS), [
    {
      id: "dictate",
      hotkey: {
        id: "dictate",
        modifiers: ["right-alt"],
        key: null,
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "translate",
      hotkey: {
        id: "translate",
        modifiers: ["right-alt", "right-shift"],
        key: null,
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "ask",
      hotkey: {
        id: "ask",
        modifiers: ["right-alt"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
    },
  ]);

  assert.deepEqual(resolveHomeShortcutCards(undefined, SHIPPED_HOTKEYS, LINUX_X11_CAPS), [
    {
      id: "dictate",
      hotkey: {
        id: "dictate",
        modifiers: ["right-control"],
        key: null,
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "translate",
      hotkey: {
        id: "translate",
        modifiers: ["right-control", "right-shift"],
        key: null,
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "ask",
      hotkey: {
        id: "ask",
        modifiers: ["right-control"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
    },
  ]);

  assert.deepEqual(resolveHomeShortcutCards(undefined, SHIPPED_HOTKEYS, LINUX_WAYLAND_CAPS), [
    {
      id: "dictate",
      hotkey: {
        id: "dictate",
        modifiers: ["left-control", "left-alt"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "translate",
      hotkey: {
        id: "translate",
        modifiers: ["left-control", "left-alt", "left-shift"],
        key: "space",
        triggerMode: "toggle-on-press",
      },
    },
    {
      id: "ask",
      hotkey: {
        id: "ask",
        modifiers: ["left-control", "left-alt"],
        key: "return",
        triggerMode: "toggle-on-press",
      },
    },
  ]);

  assert.deepEqual(
    resolveHomeShortcutCards(undefined, SHIPPED_HOTKEYS, {
      platform: "",
      shortcuts: EMPTY_SHORTCUT_CAPABILITIES,
    }),
    [
      { id: "dictate", hotkey: null },
      { id: "translate", hotkey: null },
      { id: "ask", hotkey: null },
    ],
  );
});
