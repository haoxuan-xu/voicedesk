import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { hostTarget, root } from "../engine-library/fetch.mjs";

const SYSTEM_HELPERS_CONFIG_PATH = join(root, "helpers/system-helpers.json");
const systemHelpersConfig = JSON.parse(readFileSync(SYSTEM_HELPERS_CONFIG_PATH, "utf8"));
if (
  typeof systemHelpersConfig?.minimumMacosVersion !== "string" ||
  !systemHelpersConfig.minimumMacosVersion.trim()
) {
  throw new Error("helpers/system-helpers.json must define a non-empty minimumMacosVersion");
}

export const MINIMUM_MACOS_VERSION = systemHelpersConfig.minimumMacosVersion.trim();

export const HELPERS = [
  {
    name: "system-speech",
    sourceDir: "helpers/system-speech",
    frameworks: ["Speech", "AVFAudio", "CoreMedia", "Foundation"],
    infoPlist: "helpers/system-speech/Info.plist",
  },
  {
    name: "system-llm",
    sourceDir: "helpers/system-llm",
    frameworks: ["FoundationModels", "Foundation"],
  },
  {
    name: "system-translate",
    sourceDir: "helpers/system-translate",
    frameworks: ["Translation", "NaturalLanguage", "Foundation"],
  },
];

const MACOS_SWIFT_ARCH = {
  "aarch64-apple-darwin": "arm64",
  "x86_64-apple-darwin": "x86_64",
};

export function swiftTargetFor(target, minVersion = MINIMUM_MACOS_VERSION) {
  if (typeof target !== "string" || !target.trim()) {
    throw new Error("build target must be a non-empty target triple");
  }
  if (!target.includes("apple-darwin")) {
    return null;
  }
  const arch = MACOS_SWIFT_ARCH[target];
  if (!arch) {
    throw new Error(`unsupported macOS target triple: ${target}`);
  }
  return `${arch}-apple-macosx${minVersion}`;
}

export function helperOutputPath(name, target, outDir = join(root, "target/installer")) {
  if (typeof name !== "string" || !name.trim()) {
    throw new Error("helper name must be a non-empty string");
  }
  return join(outDir, `${name}-${target}`);
}

export function collectSwiftSources(sourceDir) {
  const files = readdirSync(sourceDir)
    .filter((name) => name.endsWith(".swift"))
    .sort()
    .map((name) => join(sourceDir, name));
  if (files.length === 0) {
    throw new Error(`no Swift source files found in ${sourceDir}`);
  }
  return files;
}

export function buildPlan({
  helper,
  target,
  platform = process.platform,
  sources,
  infoPlistPath,
  outDir = join(root, "target/installer"),
  minVersion = MINIMUM_MACOS_VERSION,
}) {
  if (!helper || typeof helper.name !== "string" || !helper.name.trim()) {
    throw new Error("helper definition must include a non-empty name");
  }
  if (!Array.isArray(helper.frameworks)) {
    throw new Error(`helper ${helper.name} must define a frameworks array`);
  }
  const swiftTarget = swiftTargetFor(target, minVersion);
  if (swiftTarget === null) {
    return {
      skip: true,
      name: helper.name,
      reason: `skipping ${helper.name}: target ${target} is not macOS`,
    };
  }
  if (platform !== "darwin") {
    throw new Error(
      `cannot build ${helper.name} for ${target} on ${platform}; macOS is required`,
    );
  }
  if (!Array.isArray(sources) || sources.length === 0) {
    throw new Error("at least one Swift source file is required");
  }
  const resolvedInfoPlist =
    infoPlistPath ?? (helper.infoPlist ? join(root, helper.infoPlist) : null);
  const infoPlistArgs = resolvedInfoPlist
    ? [
        "-Xlinker",
        "-sectcreate",
        "-Xlinker",
        "__TEXT",
        "-Xlinker",
        "__info_plist",
        "-Xlinker",
        resolvedInfoPlist,
      ]
    : [];
  const output = helperOutputPath(helper.name, target, outDir);
  const args = [
    "-O",
    "-parse-as-library",
    "-target",
    swiftTarget,
    ...helper.frameworks.flatMap((framework) => ["-framework", framework]),
    ...infoPlistArgs,
    "-o",
    output,
    ...sources,
  ];
  return { skip: false, name: helper.name, output, swiftTarget, args };
}

export function buildSystemHelpers(target, helpers = HELPERS) {
  const swiftTarget = swiftTargetFor(target);
  if (swiftTarget === null) {
    for (const helper of helpers) {
      console.log(`skipping ${helper.name}: target ${target} is not macOS`);
    }
    return [];
  }
  const outDir = join(root, "target/installer");
  mkdirSync(outDir, { recursive: true });
  const outputs = [];
  for (const helper of helpers) {
    const sources = collectSwiftSources(join(root, helper.sourceDir));
    const plan = buildPlan({ helper, target, sources, outDir });
    execFileSync("swiftc", plan.args, { cwd: root, stdio: "inherit" });
    outputs.push(plan.output);
  }
  return outputs;
}

if (import.meta.main) {
  const target = process.argv[2] ?? process.env.TAURI_ENV_TARGET_TRIPLE ?? hostTarget();
  for (const output of buildSystemHelpers(target)) {
    console.log(output);
  }
}
