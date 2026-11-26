import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { root } from "../engine-library/fetch.mjs";
import { isMacTarget } from "./bundle.mjs";

export const BASE_ENGINE_CONFIG = "src-tauri/tauri.engine.conf.json";
export const MACOS_ENGINE_CONFIG = "src-tauri/tauri.engine.macos.conf.json";
export const MACOS_ENTITLEMENTS_PATH = "src-tauri/Entitlements.plist";

function argsBeforePassthrough(args) {
  const separator = args.indexOf("--");
  return separator === -1 ? args : args.slice(0, separator);
}

export function targetFromArgs(args) {
  const ownArgs = argsBeforePassthrough(args);
  for (let index = 0; index < ownArgs.length; index += 1) {
    const arg = ownArgs[index];
    if (arg === "--target" || arg === "-t") {
      return ownArgs[index + 1] ?? null;
    }
    if (arg.startsWith("--target=")) {
      return arg.slice("--target=".length) || null;
    }
    if (arg.startsWith("-t=")) {
      return arg.slice("-t=".length) || null;
    }
  }
  return null;
}

export function hasNoSignFlag(args) {
  return argsBeforePassthrough(args).includes("--no-sign");
}

function hasNoBundleFlag(args) {
  return argsBeforePassthrough(args).includes("--no-bundle");
}

export function bundlesFromArgs(args) {
  const ownArgs = argsBeforePassthrough(args);
  const collected = [];
  let sawFlag = false;
  for (let index = 0; index < ownArgs.length; index += 1) {
    const arg = ownArgs[index];
    if (arg === "--bundles" || arg === "-b") {
      sawFlag = true;
      while (index + 1 < ownArgs.length && !ownArgs[index + 1].startsWith("-")) {
        index += 1;
        for (const item of ownArgs[index].split(",")) {
          const value = item.trim().toLowerCase();
          if (value) {
            collected.push(value);
          }
        }
      }
      continue;
    }
    if (arg.startsWith("--bundles=") || arg.startsWith("-b=")) {
      sawFlag = true;
      const raw = arg.slice(arg.indexOf("=") + 1);
      for (const item of raw.split(",")) {
        const value = item.trim().toLowerCase();
        if (value) {
          collected.push(value);
        }
      }
    }
  }
  return sawFlag ? collected : null;
}

export function includesAppBundle(args) {
  if (hasNoBundleFlag(args)) {
    return false;
  }
  const bundles = bundlesFromArgs(args);
  if (bundles === null) {
    return true;
  }
  return bundles.includes("all") || bundles.includes("app") || bundles.includes("dmg");
}

export function includesDmgBundle(args) {
  if (hasNoBundleFlag(args)) {
    return false;
  }
  const bundles = bundlesFromArgs(args);
  if (bundles === null) {
    return true;
  }
  return bundles.includes("all") || bundles.includes("dmg");
}

export function profileFromArgs(args) {
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--profile") {
      return args[index + 1] ?? "release";
    }
    if (arg.startsWith("--profile=")) {
      return arg.slice("--profile=".length) || "release";
    }
  }
  const ownArgs = argsBeforePassthrough(args);
  if (ownArgs.includes("--debug") || ownArgs.includes("-d")) {
    return "debug";
  }
  return "release";
}

export function hasRealSigningCredentials(env = process.env) {
  if (typeof env.APPLE_CERTIFICATE === "string" && env.APPLE_CERTIFICATE.trim() !== "") {
    return true;
  }
  if (typeof env.APPLE_SIGNING_IDENTITY === "string") {
    const identity = env.APPLE_SIGNING_IDENTITY.trim();
    return identity !== "" && identity !== "-";
  }
  return false;
}

export function configArgsFor({ target = null, platform = process.platform } = {}) {
  const configs = [BASE_ENGINE_CONFIG];
  const mac = target ? isMacTarget(target) : platform === "darwin";
  if (mac) {
    configs.push(MACOS_ENGINE_CONFIG);
  }
  return configs.flatMap((config) => ["--config", config]);
}

export function bundlerArgs(userArgs = [], options = {}) {
  const target = targetFromArgs(userArgs);
  return ["build", ...configArgsFor({ ...options, target }), ...userArgs];
}

export function bundlerEnvFor(userArgs = [], { env = process.env, platform = process.platform } = {}) {
  const nextEnv = { ...env };
  const target = targetFromArgs(userArgs);
  const mac = target ? isMacTarget(target) : platform === "darwin";
  if (
    mac &&
    !hasNoSignFlag(userArgs) &&
    !hasRealSigningCredentials(env) &&
    !(typeof env.APPLE_SIGNING_IDENTITY === "string" && env.APPLE_SIGNING_IDENTITY.trim() !== "") &&
    includesDmgBundle(userArgs)
  ) {
    nextEnv.APPLE_SIGNING_IDENTITY = "-";
  }
  return nextEnv;
}

export function appBundlePathFor(
  userArgs = [],
  { rootDir = root, env = process.env, productName } = {},
) {
  const resolvedName =
    productName ??
    JSON.parse(readFileSync(join(rootDir, "apps/desktop/src-tauri/tauri.conf.json"), "utf8"))
      .productName;
  const targetDir = env.CARGO_TARGET_DIR?.trim() || join(rootDir, "target");
  const target = targetFromArgs(userArgs);
  const profile = profileFromArgs(userArgs);
  const parts = [targetDir];
  if (target) {
    parts.push(target);
  }
  parts.push(profile, "bundle", "macos", `${resolvedName}.app`);
  return join(...parts);
}

export function parseEntitlementKeys(plistXml) {
  const withoutComments = plistXml.replace(/<!--[\s\S]*?-->/g, "");
  const keys = new Set();
  const pattern = /<key>\s*([^<]+?)\s*<\/key>\s*<true\s*\/>/g;
  for (const match of withoutComments.matchAll(pattern)) {
    const key = match[1].trim();
    if (key) {
      keys.add(key);
    }
  }
  return [...keys].sort();
}

function readMainExecutableName(appBundlePath) {
  const infoPlist = readFileSync(join(appBundlePath, "Contents", "Info.plist"), "utf8");
  const match = infoPlist.match(/<key>\s*CFBundleExecutable\s*<\/key>\s*<string>\s*([^<]+?)\s*<\/string>/);
  if (!match) {
    throw new Error(`CFBundleExecutable not found in ${join(appBundlePath, "Contents", "Info.plist")}`);
  }
  return match[1].trim();
}

function listVisibleEntries(dir) {
  if (!existsSync(dir)) {
    return [];
  }
  return readdirSync(dir, { withFileTypes: true })
    .filter((entry) => !entry.name.startsWith(".") && !entry.isSymbolicLink())
    .map((entry) => entry.name)
    .sort();
}

export function insideOutSignPlan(appBundlePath, entitlementsPath) {
  const mainExecutable = readMainExecutableName(appBundlePath);
  const frameworksDir = join(appBundlePath, "Contents", "Frameworks");
  const macosDir = join(appBundlePath, "Contents", "MacOS");

  const plan = [];
  for (const name of listVisibleEntries(frameworksDir)) {
    const libraryPath = join(frameworksDir, name);
    plan.push({
      path: libraryPath,
      args: ["--force", "--sign", "-", libraryPath],
    });
  }
  for (const name of listVisibleEntries(macosDir)) {
    if (name === mainExecutable) {
      continue;
    }
    const helperPath = join(macosDir, name);
    plan.push({
      path: helperPath,
      args: [
        "--force",
        "--sign",
        "-",
        "--options",
        "runtime",
        "--entitlements",
        entitlementsPath,
        helperPath,
      ],
    });
  }
  plan.push({
    path: appBundlePath,
    args: [
      "--force",
      "--sign",
      "-",
      "--options",
      "runtime",
      "--entitlements",
      entitlementsPath,
      appBundlePath,
    ],
  });
  return plan;
}

function runCommand(command, args) {
  const result = spawnSync(command, args, { encoding: "utf8" });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    const detail = [result.stderr, result.stdout].filter(Boolean).join("\n").trim();
    throw new Error(`${command} ${args.join(" ")} failed with status ${result.status}${detail ? `:\n${detail}` : ""}`);
  }
  return result;
}

function inspectSignature(targetPath) {
  const details = spawnSync("codesign", ["-dvvv", targetPath], { encoding: "utf8" });
  if (details.status !== 0) {
    return { signed: false, hasRuntime: false, infoPlistBound: false, entitlements: [] };
  }
  const output = details.stderr ?? "";
  const flagsMatch = output.match(/flags=0x[0-9a-fA-F]+\(([^)]*)\)/);
  const flags = flagsMatch ? flagsMatch[1].split(",").map((flag) => flag.trim()) : [];
  const hasRuntime = flags.includes("runtime") && !flags.includes("linker-signed");
  const infoPlistBound = !/Info\.plist=not bound/.test(output);

  const ent = spawnSync("codesign", ["-d", "--entitlements", "-", "--xml", targetPath], {
    encoding: "utf8",
  });
  const entitlements = ent.status === 0 ? parseEntitlementKeys(ent.stdout ?? "") : [];
  return { signed: true, hasRuntime, infoPlistBound, entitlements };
}

function hasAllEntitlements(actual, required) {
  return required.every((key) => actual.includes(key));
}

function bundleMeetsRequirements(appBundlePath, requiredKeys) {
  const bundleSig = inspectSignature(appBundlePath);
  if (
    !bundleSig.signed ||
    !bundleSig.hasRuntime ||
    !bundleSig.infoPlistBound ||
    !hasAllEntitlements(bundleSig.entitlements, requiredKeys)
  ) {
    return false;
  }

  const macosDir = join(appBundlePath, "Contents", "MacOS");
  for (const name of listVisibleEntries(macosDir)) {
    const sig = inspectSignature(join(macosDir, name));
    if (!sig.signed || !sig.hasRuntime || !hasAllEntitlements(sig.entitlements, requiredKeys)) {
      return false;
    }
  }

  const verify = spawnSync("codesign", ["--verify", "--deep", "--strict", appBundlePath], {
    encoding: "utf8",
  });
  return verify.status === 0;
}

export function ensureMacosAppSigned(appBundlePath, entitlementsPath, { requiredKeys } = {}) {
  const expected = requiredKeys ?? parseEntitlementKeys(readFileSync(entitlementsPath, "utf8"));
  if (bundleMeetsRequirements(appBundlePath, expected)) {
    return { resigned: false, targets: [] };
  }

  runCommand("xattr", ["-crs", appBundlePath]);
  const plan = insideOutSignPlan(appBundlePath, entitlementsPath);
  for (const step of plan) {
    runCommand("codesign", step.args);
  }
  runCommand("codesign", ["--verify", "--deep", "--strict", appBundlePath]);
  if (!bundleMeetsRequirements(appBundlePath, expected)) {
    throw new Error(`signed bundle still misses hardened runtime or entitlements: ${appBundlePath}`);
  }
  return { resigned: true, targets: plan.map((step) => step.path) };
}

if (import.meta.main) {
  const userArgs = process.argv.slice(2);
  const desktopDir = join(root, "apps/desktop");
  const cli = join(desktopDir, "node_modules/@tauri-apps/cli/tauri.js");
  execFileSync(process.execPath, [cli, ...bundlerArgs(userArgs)], {
    cwd: desktopDir,
    env: bundlerEnvFor(userArgs),
    stdio: "inherit",
  });

  const target = targetFromArgs(userArgs);
  const isMac = target ? isMacTarget(target) : process.platform === "darwin";
  if (isMac && !hasNoSignFlag(userArgs) && !hasRealSigningCredentials() && includesAppBundle(userArgs)) {
    const appBundlePath = appBundlePathFor(userArgs);
    if (existsSync(appBundlePath)) {
      const entitlementsPath = join(desktopDir, MACOS_ENTITLEMENTS_PATH);
      ensureMacosAppSigned(appBundlePath, entitlementsPath);
    }
  }
}
