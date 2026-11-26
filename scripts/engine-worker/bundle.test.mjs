import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { root } from "../engine-library/fetch.mjs";
import { HELPERS } from "../system-helpers/build.mjs";
import {
  ENGINE_FEATURES,
  LLM_HELPER_BIN,
  LLM_HELPER_FEATURES,
  LLM_HELPER_PACKAGE,
  MACOS_LIBRARIES,
  bundlePlan,
  isMacTarget,
} from "./bundle.mjs";
import {
  BASE_ENGINE_CONFIG,
  MACOS_ENGINE_CONFIG,
  bundlerArgs,
  configArgsFor,
  targetFromArgs,
} from "./bundle-app.mjs";

test("bundlePlan enables recognition and local LLM helpers on every platform and macOS assets only on macOS", () => {
  const mac = bundlePlan("aarch64-apple-darwin", { rootDir: "repo" });
  assert.equal(mac.isMac, true);
  assert.equal(mac.buildSystemHelpers, true);
  assert.deepEqual(mac.cargoArgs, [
    "build",
    "--release",
    "--package",
    "engine-worker",
    "--features",
    ENGINE_FEATURES,
    "--target",
    "aarch64-apple-darwin",
  ]);
  assert.deepEqual(mac.llmHelperCargoArgs, [
    "build",
    "--release",
    "--package",
    LLM_HELPER_PACKAGE,
    "--features",
    LLM_HELPER_FEATURES,
    "--bin",
    LLM_HELPER_BIN,
    "--target",
    "aarch64-apple-darwin",
  ]);
  assert.equal(mac.worker.from, join("repo", "target/aarch64-apple-darwin/release/engine-worker"));
  assert.equal(
    mac.worker.to,
    join("repo", "target/installer/engine-worker-aarch64-apple-darwin"),
  );
  assert.equal(
    mac.llmHelper.from,
    join("repo", `target/aarch64-apple-darwin/release/${LLM_HELPER_BIN}`),
  );
  assert.equal(
    mac.llmHelper.to,
    join("repo", `target/installer/${LLM_HELPER_BIN}-aarch64-apple-darwin`),
  );
  assert.deepEqual(
    mac.libraries,
    MACOS_LIBRARIES.map((library) => ({
      from: join("repo", "target/aarch64-apple-darwin/release", library),
      to: join("repo", "target/installer", library),
    })),
  );

  const windows = bundlePlan("x86_64-pc-windows-msvc", { rootDir: "repo" });
  assert.equal(windows.isMac, false);
  assert.equal(windows.buildSystemHelpers, false);
  assert.equal(windows.suffix, ".exe");
  assert.equal(
    windows.worker.from,
    join("repo", "target/x86_64-pc-windows-msvc/release/engine-worker.exe"),
  );
  assert.equal(
    windows.worker.to,
    join("repo", "target/installer/engine-worker-x86_64-pc-windows-msvc.exe"),
  );
  assert.equal(
    windows.llmHelper.from,
    join("repo", `target/x86_64-pc-windows-msvc/release/${LLM_HELPER_BIN}.exe`),
  );
  assert.equal(
    windows.llmHelper.to,
    join("repo", `target/installer/${LLM_HELPER_BIN}-x86_64-pc-windows-msvc.exe`),
  );
  assert.deepEqual(windows.libraries, []);

  const linux = bundlePlan("x86_64-unknown-linux-gnu", { rootDir: "repo" });
  assert.equal(linux.isMac, false);
  assert.equal(linux.buildSystemHelpers, false);
  assert.equal(linux.suffix, "");
  assert.equal(
    linux.llmHelper.from,
    join("repo", `target/x86_64-unknown-linux-gnu/release/${LLM_HELPER_BIN}`),
  );
  assert.equal(
    linux.llmHelper.to,
    join("repo", `target/installer/${LLM_HELPER_BIN}-x86_64-unknown-linux-gnu`),
  );
  assert.deepEqual(linux.libraries, []);
});

test("bundlePlan rejects empty targets and isMacTarget distinguishes Darwin triples", () => {
  assert.throws(() => bundlePlan(""), /non-empty/);
  assert.throws(() => bundlePlan("   "), /non-empty/);
  assert.equal(isMacTarget("aarch64-apple-darwin"), true);
  assert.equal(isMacTarget("x86_64-apple-darwin"), true);
  assert.equal(isMacTarget("x86_64-unknown-linux-gnu"), false);
  assert.equal(isMacTarget("x86_64-pc-windows-msvc"), false);
});

test("targetFromArgs reads target flags before the passthrough separator", () => {
  assert.equal(targetFromArgs([]), null);
  assert.equal(targetFromArgs(["--target", "x86_64-apple-darwin"]), "x86_64-apple-darwin");
  assert.equal(targetFromArgs(["-t", "x86_64-unknown-linux-gnu"]), "x86_64-unknown-linux-gnu");
  assert.equal(targetFromArgs(["--target=aarch64-apple-darwin"]), "aarch64-apple-darwin");
  assert.equal(targetFromArgs(["-t=x86_64-pc-windows-msvc"]), "x86_64-pc-windows-msvc");
  assert.equal(targetFromArgs(["--", "--target", "x86_64-apple-darwin"]), null);
});

test("bundlerArgs applies the macOS overlay only for macOS hosts or targets", () => {
  assert.deepEqual(configArgsFor({ platform: "darwin" }), [
    "--config",
    BASE_ENGINE_CONFIG,
    "--config",
    MACOS_ENGINE_CONFIG,
  ]);
  assert.deepEqual(configArgsFor({ platform: "linux" }), ["--config", BASE_ENGINE_CONFIG]);
  assert.deepEqual(configArgsFor({ platform: "win32" }), ["--config", BASE_ENGINE_CONFIG]);
  assert.deepEqual(
    bundlerArgs(["--target", "x86_64-unknown-linux-gnu", "--bundles", "deb"], {
      platform: "darwin",
    }),
    [
      "build",
      "--config",
      BASE_ENGINE_CONFIG,
      "--target",
      "x86_64-unknown-linux-gnu",
      "--bundles",
      "deb",
    ],
  );
  assert.deepEqual(bundlerArgs(["--target", "x86_64-apple-darwin"], { platform: "linux" }), [
    "build",
    "--config",
    BASE_ENGINE_CONFIG,
    "--config",
    MACOS_ENGINE_CONFIG,
    "--target",
    "x86_64-apple-darwin",
  ]);
});

test("shipped engine bundler configs include llama-cpp-llm cross-platform and macOS helpers only on macOS", () => {
  const base = JSON.parse(
    readFileSync(join(root, "apps/desktop", BASE_ENGINE_CONFIG), "utf8"),
  );
  const macos = JSON.parse(
    readFileSync(join(root, "apps/desktop", MACOS_ENGINE_CONFIG), "utf8"),
  );

  assert.deepEqual(base.bundle.externalBin, [
    "../../../target/installer/engine-worker",
    `../../../target/installer/${LLM_HELPER_BIN}`,
  ]);
  assert.equal(base.bundle.macOS, undefined);

  assert.deepEqual(macos.bundle.externalBin, [
    "../../../target/installer/engine-worker",
    `../../../target/installer/${LLM_HELPER_BIN}`,
    ...HELPERS.map((helper) => `../../../target/installer/${helper.name}`),
  ]);
  assert.deepEqual(
    macos.bundle.macOS.frameworks,
    MACOS_LIBRARIES.map((library) => `../../../target/installer/${library}`),
  );
});
