import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  parseEditActionPayload,
  parseNavigatePagePayload,
  parseOpenSettingsPayload,
  resolveAppBehaviorFlags,
  revealStartupWindowIfNeeded,
} from "../src/lib/appBehavior.ts";

const product = JSON.parse(
  readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
);

test("product.conf.json declares initial app behavior defaults for startup and tray", () => {
  assert.equal(product.app.initialSettings.startHidden, false);
  assert.equal(product.app.initialSettings.launchAtLogin, false);
  assert.equal(product.app.initialSettings.showTrayIcon, true);
});

test("resolveAppBehaviorFlags resolves explicit booleans and falls back to initial defaults", () => {
  const defaults = {
    startHidden: false,
    launchAtLogin: false,
    showTrayIcon: true,
  };

  assert.deepEqual(resolveAppBehaviorFlags(null, defaults), defaults);
  assert.deepEqual(
    resolveAppBehaviorFlags(
      { startHidden: null, launchAtLogin: undefined, showTrayIcon: null },
      defaults,
    ),
    defaults,
  );
  assert.deepEqual(
    resolveAppBehaviorFlags(
      { startHidden: true, launchAtLogin: true, showTrayIcon: false },
      defaults,
    ),
    {
      startHidden: true,
      launchAtLogin: true,
      showTrayIcon: false,
    },
  );
});

test("revealStartupWindowIfNeeded keeps the main window hidden when startHidden is enabled", async () => {
  let shown = 0;
  const revealedHidden = await revealStartupWindowIfNeeded({
    shouldStartHidden: async () => true,
    showWindow: async () => {
      shown += 1;
    },
  });
  assert.equal(revealedHidden, false);
  assert.equal(shown, 0);

  const revealedVisible = await revealStartupWindowIfNeeded({
    shouldStartHidden: async () => false,
    showWindow: async () => {
      shown += 1;
    },
  });
  assert.equal(revealedVisible, true);
  assert.equal(shown, 1);

  const revealedFallback = await revealStartupWindowIfNeeded({
    shouldStartHidden: async () => {
      throw new Error("no native bridge");
    },
    showWindow: async () => {
      shown += 1;
    },
  });
  assert.equal(revealedFallback, true);
  assert.equal(shown, 2);
});

test("native event payload parsers validate page, settings section, and edit commands", () => {
  assert.equal(parseNavigatePagePayload("home"), "home");
  assert.equal(parseNavigatePagePayload("history"), "history");
  assert.equal(parseNavigatePagePayload("dictionary"), "dictionary");
  assert.equal(parseNavigatePagePayload("other"), null);
  assert.equal(parseNavigatePagePayload(null), null);

  assert.deepEqual(parseOpenSettingsPayload({ section: "about" }), { section: "about" });
  assert.deepEqual(parseOpenSettingsPayload({ section: "advanced" }), { section: "advanced" });
  assert.equal(parseOpenSettingsPayload({}), undefined);
  assert.equal(parseOpenSettingsPayload({ section: "unknown" }), undefined);

  assert.equal(parseEditActionPayload("undo"), "undo");
  assert.equal(parseEditActionPayload("redo"), "redo");
  assert.equal(parseEditActionPayload("cut"), null);
});

test("Advanced.tsx wires startup and tray controls to persisted settings and main.tsx respects startHidden", () => {
  const advanced = readFileSync(
    new URL("../src/components/settings/Advanced.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(advanced.includes("setStartHidden"), false);
  assert.equal(advanced.includes("setLaunchAtLogin"), false);
  assert.equal(advanced.includes("setShowTrayIcon"), false);
  assert.equal(advanced.includes("actions.update({ startHidden"), true);
  assert.equal(advanced.includes("actions.update({ launchAtLogin"), true);
  assert.equal(advanced.includes("actions.update({ showTrayIcon"), true);

  const mainTsx = readFileSync(new URL("../src/main.tsx", import.meta.url), "utf8");
  assert.equal(mainTsx.includes("revealStartupWindowIfNeeded"), true);
});

test("window.ts routes showWindow through the backend show_main_window command", () => {
  const windowService = readFileSync(new URL("../src/services/window.ts", import.meta.url), "utf8");
  assert.equal(windowService.includes('invoke<void>("show_main_window")'), true);
  assert.equal(windowService.includes("window.show()"), false);
  assert.equal(windowService.includes("window.setFocus()"), false);
});
