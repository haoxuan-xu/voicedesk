import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { hostTarget, root } from "../engine-library/fetch.mjs";
import { buildSystemHelpers } from "../system-helpers/build.mjs";

export const ENGINE_FEATURES = "sherpa-onnx,llama-cpp";
export const LLM_HELPER_PACKAGE = "llm-local";
export const LLM_HELPER_BIN = "llama-cpp-llm";
export const LLM_HELPER_FEATURES = "llama-cpp";

export const MACOS_LIBRARIES = ["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"];

export function isMacTarget(target) {
  return typeof target === "string" && target.includes("apple-darwin");
}

export function bundlePlan(target, { rootDir = root } = {}) {
  if (typeof target !== "string" || !target.trim()) {
    throw new Error("build target must be a non-empty target triple");
  }
  const suffix = target.includes("windows") ? ".exe" : "";
  const isMac = isMacTarget(target);
  const builtDir = join(rootDir, "target", target, "release");
  const installerDir = join(rootDir, "target/installer");
  return {
    target,
    isMac,
    suffix,
    installerDir,
    cargoArgs: [
      "build",
      "--release",
      "--package",
      "engine-worker",
      "--features",
      ENGINE_FEATURES,
      "--target",
      target,
    ],
    llmHelperCargoArgs: [
      "build",
      "--release",
      "--package",
      LLM_HELPER_PACKAGE,
      "--features",
      LLM_HELPER_FEATURES,
      "--bin",
      LLM_HELPER_BIN,
      "--target",
      target,
    ],
    worker: {
      from: join(builtDir, `engine-worker${suffix}`),
      to: join(installerDir, `engine-worker-${target}${suffix}`),
    },
    llmHelper: {
      from: join(builtDir, `${LLM_HELPER_BIN}${suffix}`),
      to: join(installerDir, `${LLM_HELPER_BIN}-${target}${suffix}`),
    },
    libraries: isMac
      ? MACOS_LIBRARIES.map((library) => ({
          from: join(builtDir, library),
          to: join(installerDir, library),
        }))
      : [],
    buildSystemHelpers: isMac,
  };
}

export function bundleEngineWorker(target) {
  const plan = bundlePlan(target);
  const run = (command, args) => execFileSync(command, args, { cwd: root, stdio: "inherit" });

  run("node", [join(root, "scripts/engine-library/fetch.mjs"), plan.target]);
  run("cargo", plan.cargoArgs);
  run("cargo", plan.llmHelperCargoArgs);
  mkdirSync(plan.installerDir, { recursive: true });
  copyFileSync(plan.worker.from, plan.worker.to);
  copyFileSync(plan.llmHelper.from, plan.llmHelper.to);
  for (const library of plan.libraries) {
    copyFileSync(library.from, library.to);
  }
  if (plan.buildSystemHelpers) {
    buildSystemHelpers(plan.target);
  }
}

if (import.meta.main) {
  const target = process.argv[2] ?? process.env.TAURI_ENV_TARGET_TRIPLE ?? hostTarget();
  bundleEngineWorker(target);
}
