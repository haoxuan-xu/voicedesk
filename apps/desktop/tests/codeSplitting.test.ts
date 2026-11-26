import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

test("vite config splits large vendors via codeSplitting without raising chunkSizeWarningLimit", () => {
  const viteConfig = readFileSync(new URL("../vite.config.ts", import.meta.url), "utf8");
  assert.equal(
    viteConfig.includes("chunkSizeWarningLimit"),
    false,
    "vite.config.ts must not raise chunkSizeWarningLimit to silence bundle warnings",
  );
  assert.equal(
    viteConfig.includes("codeSplitting"),
    true,
    "vite.config.ts must configure build.rolldownOptions.output.codeSplitting",
  );
});

test("App lazily loads primary pages, onboarding, and settings panel", () => {
  const appSource = readFileSync(new URL("../src/App.tsx", import.meta.url), "utf8");
  for (const specifier of [
    "@/pages/Home",
    "@/pages/History",
    "@/pages/Dictionary",
    "@/components/onboarding/Onboarding",
    "@/components/settings/SettingsPanel",
  ]) {
    assert.equal(
      appSource.includes(`import("${specifier}")`),
      true,
      `App.tsx must lazily import ${specifier}`,
    );
  }
});
