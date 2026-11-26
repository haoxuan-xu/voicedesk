import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  MODEL_UNLOAD_ALWAYS,
  MODEL_UNLOAD_IMMEDIATE,
  OVERLAY_POSITIONS,
  buildModelUnloadChoices,
  isOverlayPosition,
  modelUnloadChoiceValue,
  parseModelUnloadChoice,
  resolveOverlayPosition,
  resolveShowOverlay,
  shouldShowPermissionToast,
} from "../src/lib/overlay.ts";

test("overlay visibility and position helpers resolve saved values and fall back cleanly", () => {
  assert.deepEqual(OVERLAY_POSITIONS, ["bottom", "top"]);
  assert.equal(isOverlayPosition("bottom"), true);
  assert.equal(isOverlayPosition("top"), true);
  assert.equal(isOverlayPosition("left"), false);
  assert.equal(isOverlayPosition(null), false);

  assert.equal(resolveShowOverlay(true, false), true);
  assert.equal(resolveShowOverlay(false, true), false);
  assert.equal(resolveShowOverlay(null, true), true);
  assert.equal(resolveShowOverlay(undefined, false), false);

  assert.equal(resolveOverlayPosition("top", "bottom"), "top");
  assert.equal(resolveOverlayPosition("bottom", "top"), "bottom");
  assert.equal(resolveOverlayPosition(null, "bottom"), "bottom");
  assert.equal(resolveOverlayPosition("invalid", "bottom"), "bottom");
});

test("model unload choice helpers round-trip always, immediate (0), and idle durations", () => {
  assert.equal(modelUnloadChoiceValue(null), MODEL_UNLOAD_ALWAYS);
  assert.equal(modelUnloadChoiceValue(undefined), MODEL_UNLOAD_ALWAYS);
  assert.equal(modelUnloadChoiceValue(0), MODEL_UNLOAD_IMMEDIATE);
  assert.equal(modelUnloadChoiceValue(300), "300");

  assert.equal(parseModelUnloadChoice(MODEL_UNLOAD_ALWAYS), null);
  assert.equal(parseModelUnloadChoice(MODEL_UNLOAD_IMMEDIATE), 0);
  assert.equal(parseModelUnloadChoice("900"), 900);

  assert.deepEqual(buildModelUnloadChoices([300, 900, 3600], "0"), [
    "always",
    "0",
    "300",
    "900",
    "3600",
  ]);
  assert.deepEqual(buildModelUnloadChoices([300, 900], "1800"), [
    "always",
    "0",
    "300",
    "900",
    "1800",
  ]);
});

test("shouldShowPermissionToast surfaces shortcut permission failures when overlay is disabled", () => {
  assert.equal(shouldShowPermissionToast(false, true, false), true);
  assert.equal(shouldShowPermissionToast(false, true, true), false);
  assert.equal(shouldShowPermissionToast(true, true, true), false);
  assert.equal(shouldShowPermissionToast(false, false, true), false);
  assert.equal(shouldShowPermissionToast(true, false, true), true);
});

test("product.conf.json configures overlay defaults and positive top offset, and Advanced wires real settings", () => {
  const product = JSON.parse(
    readFileSync(new URL("../../../product.conf.json", import.meta.url), "utf8"),
  ) as {
    app: {
      initialSettings: { showOverlay: unknown; overlayPosition: unknown };
      capsule: { bottomOffset: unknown; topOffset: unknown };
    };
  };
  assert.equal(typeof product.app.initialSettings.showOverlay, "boolean");
  assert.equal(isOverlayPosition(product.app.initialSettings.overlayPosition), true);
  assert.equal(typeof product.app.capsule.topOffset, "number");
  assert.ok((product.app.capsule.topOffset as number) > 0);
  assert.equal(typeof product.app.capsule.bottomOffset, "number");
  assert.ok((product.app.capsule.bottomOffset as number) > 0);

  const advanced = readFileSync(
    new URL("../src/components/settings/Advanced.tsx", import.meta.url),
    "utf8",
  );
  assert.equal(advanced.includes("immediateUnloadPreview"), false);
  assert.equal(advanced.includes("OverlayPositionPreview"), false);
  assert.equal(advanced.includes("resolveAppBehaviorFlags"), true);
  assert.equal(advanced.includes("startHidden"), true);
  assert.equal(advanced.includes("launchAtLogin"), true);
  assert.equal(advanced.includes("showTrayIcon"), true);
  assert.equal(advanced.includes("showOverlay:"), true);
  assert.equal(advanced.includes("overlayPosition:"), true);
  assert.equal(advanced.includes("parseModelUnloadChoice"), true);
});
