import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { root } from "../engine-library/fetch.mjs";
import {
  MACOS_ENTITLEMENTS_PATH,
  appBundlePathFor,
  bundlerEnvFor,
  bundlesFromArgs,
  ensureMacosAppSigned,
  hasNoSignFlag,
  hasRealSigningCredentials,
  includesAppBundle,
  includesDmgBundle,
  insideOutSignPlan,
  parseEntitlementKeys,
  profileFromArgs,
} from "./bundle-app.mjs";

test("macOS bundle configuration points to an entitlements plist with audio-input and library-validation exceptions", () => {
  const desktopTauriDir = join(root, "apps/desktop/src-tauri");
  const config = JSON.parse(readFileSync(join(desktopTauriDir, "tauri.conf.json"), "utf8"));
  assert.equal(config.bundle?.macOS?.entitlements, "./Entitlements.plist");

  const entitlementsFile = resolve(desktopTauriDir, config.bundle.macOS.entitlements);
  assert.equal(entitlementsFile, join(root, "apps/desktop", MACOS_ENTITLEMENTS_PATH));
  const plistXml = readFileSync(entitlementsFile, "utf8");
  const keys = parseEntitlementKeys(plistXml);
  assert.deepEqual(keys, [
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.device.audio-input",
  ]);

  const infoPlist = readFileSync(join(desktopTauriDir, "Info.plist"), "utf8");
  assert.match(infoPlist, /<key>NSMicrophoneUsageDescription<\/key>/);
  assert.match(infoPlist, /<key>NSAudioCaptureUsageDescription<\/key>/);
});

test("desktop Cargo manifest inherits tauri from workspace so the bundler never mutates non-macOS features", () => {
  const workspaceManifest = readFileSync(join(root, "Cargo.toml"), "utf8");
  assert.match(workspaceManifest, /^tauri\s*=\s*"2"/m);

  const desktopManifest = readFileSync(join(root, "apps/desktop/src-tauri/Cargo.toml"), "utf8");
  const tauriLines = desktopManifest.split(/\r?\n/).filter((line) => /^\s*tauri\s*=/.test(line));
  assert.ok(
    tauriLines.length >= 2,
    `expected at least 2 workspace-inherited tauri entries, got ${tauriLines.length}`,
  );
  for (const line of tauriLines) {
    assert.match(line, /workspace\s*=\s*true/, `expected workspace inheritance in: ${line}`);
  }
  const nonMacLine = tauriLines.find((line) => line.includes("tray-icon"));
  assert.ok(nonMacLine, "expected non-macOS tray-icon tauri dependency");
  assert.doesNotMatch(nonMacLine, /macos-private-api/);
});

test("macOS Frameworks rpath is scoped to engine-worker rather than global cargo flags", () => {
  const cargoConfig = readFileSync(join(root, ".cargo/config.toml"), "utf8");
  assert.match(cargoConfig, /@executable_path"/);
  assert.match(cargoConfig, /@executable_path\/\.\."/);
  assert.doesNotMatch(cargoConfig, /@executable_path\/\.\.\/Frameworks/);

  const workerBuildScript = readFileSync(join(root, "crates/engine-worker/build.rs"), "utf8");
  assert.match(
    workerBuildScript,
    /cargo:rustc-link-arg-bin=engine-worker=-Wl,-rpath,@executable_path\/\.\.\/Frameworks/,
  );
});

test("bundle-app argument helpers detect bundles, profiles, signing flags, and bundle paths", () => {
  assert.equal(hasNoSignFlag([]), false);
  assert.equal(hasNoSignFlag(["--no-sign"]), true);
  assert.equal(hasNoSignFlag(["--", "--no-sign"]), false);

  assert.equal(bundlesFromArgs([]), null);
  assert.deepEqual(bundlesFromArgs(["--bundles", "app"]), ["app"]);
  assert.deepEqual(bundlesFromArgs(["--bundles", "app", "dmg"]), ["app", "dmg"]);
  assert.deepEqual(bundlesFromArgs(["-b", "app,dmg"]), ["app", "dmg"]);
  assert.deepEqual(bundlesFromArgs(["--bundles=app", "-b=dmg"]), ["app", "dmg"]);
  assert.equal(bundlesFromArgs(["--", "--bundles", "app"]), null);

  assert.equal(includesAppBundle([]), true);
  assert.equal(includesAppBundle(["--bundles", "app"]), true);
  assert.equal(includesAppBundle(["--bundles", "dmg"]), true);
  assert.equal(includesAppBundle(["--bundles", "deb"]), false);
  assert.equal(includesAppBundle(["--no-bundle"]), false);

  assert.equal(includesDmgBundle([]), true);
  assert.equal(includesDmgBundle(["--bundles", "all"]), true);
  assert.equal(includesDmgBundle(["--bundles", "dmg"]), true);
  assert.equal(includesDmgBundle(["--bundles", "app"]), false);
  assert.equal(includesDmgBundle(["--no-bundle"]), false);

  assert.equal(profileFromArgs([]), "release");
  assert.equal(profileFromArgs(["--debug"]), "debug");
  assert.equal(profileFromArgs(["-d"]), "debug");
  assert.equal(profileFromArgs(["--profile", "custom"]), "custom");
  assert.equal(profileFromArgs(["--profile=staging"]), "staging");

  assert.equal(
    appBundlePathFor(["--bundles", "app"], { rootDir: "repo", env: {}, productName: "VoiceDeck" }),
    join("repo", "target/release/bundle/macos/VoiceDeck.app"),
  );
  assert.equal(
    appBundlePathFor(["--target", "aarch64-apple-darwin", "--debug"], {
      rootDir: "repo",
      env: {},
      productName: "VoiceDeck",
    }),
    join("repo", "target/aarch64-apple-darwin/debug/bundle/macos/VoiceDeck.app"),
  );
  assert.equal(
    appBundlePathFor(["--bundles", "app"], {
      rootDir: "repo",
      env: { CARGO_TARGET_DIR: "/custom/target" },
      productName: "VoiceDeck",
    }),
    join("/custom/target", "release/bundle/macos/VoiceDeck.app"),
  );
});

test("bundlerEnvFor injects ad-hoc signing only for unsigned macOS DMG builds and preserves real credentials", () => {
  assert.equal(hasRealSigningCredentials({}), false);
  assert.equal(hasRealSigningCredentials({ APPLE_SIGNING_IDENTITY: "-" }), false);
  assert.equal(
    hasRealSigningCredentials({ APPLE_SIGNING_IDENTITY: "Developer ID Application: Test" }),
    true,
  );
  assert.equal(hasRealSigningCredentials({ APPLE_CERTIFICATE: "base64cert" }), true);

  assert.equal(
    bundlerEnvFor(["--bundles", "app"], { env: {}, platform: "darwin" }).APPLE_SIGNING_IDENTITY,
    undefined,
  );
  assert.equal(bundlerEnvFor([], { env: {}, platform: "darwin" }).APPLE_SIGNING_IDENTITY, "-");
  assert.equal(
    bundlerEnvFor(["--bundles", "dmg"], { env: {}, platform: "darwin" }).APPLE_SIGNING_IDENTITY,
    "-",
  );
  assert.equal(
    bundlerEnvFor(["--bundles", "dmg", "--no-sign"], { env: {}, platform: "darwin" })
      .APPLE_SIGNING_IDENTITY,
    undefined,
  );
  assert.equal(
    bundlerEnvFor(["--bundles", "dmg"], {
      env: { APPLE_CERTIFICATE: "base64cert" },
      platform: "darwin",
    }).APPLE_SIGNING_IDENTITY,
    undefined,
  );
  assert.equal(
    bundlerEnvFor(["--bundles", "dmg"], {
      env: { APPLE_SIGNING_IDENTITY: "Developer ID Application: Test" },
      platform: "darwin",
    }).APPLE_SIGNING_IDENTITY,
    "Developer ID Application: Test",
  );
  assert.equal(
    bundlerEnvFor([], { env: {}, platform: "linux" }).APPLE_SIGNING_IDENTITY,
    undefined,
  );
});

test("insideOutSignPlan orders frameworks, helper executables, and the app bundle from inside out", () => {
  const dir = mkdtempSync(join(tmpdir(), "bundle-sign-plan-"));
  try {
    const appDir = join(dir, "Test.app");
    const contents = join(appDir, "Contents");
    const macosDir = join(contents, "MacOS");
    const frameworksDir = join(contents, "Frameworks");
    mkdirSync(macosDir, { recursive: true });
    mkdirSync(frameworksDir, { recursive: true });
    writeFileSync(
      join(contents, "Info.plist"),
      `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>voicedeck</string>
</dict></plist>`,
    );
    writeFileSync(join(frameworksDir, "libb.dylib"), "");
    writeFileSync(join(frameworksDir, "liba.dylib"), "");
    writeFileSync(join(macosDir, "voicedeck"), "");
    writeFileSync(join(macosDir, "engine-worker"), "");
    writeFileSync(join(macosDir, "system-speech"), "");

    const entitlements = join(dir, "Entitlements.plist");
    const plan = insideOutSignPlan(appDir, entitlements);
    assert.deepEqual(plan, [
      {
        path: join(frameworksDir, "liba.dylib"),
        args: ["--force", "--sign", "-", join(frameworksDir, "liba.dylib")],
      },
      {
        path: join(frameworksDir, "libb.dylib"),
        args: ["--force", "--sign", "-", join(frameworksDir, "libb.dylib")],
      },
      {
        path: join(macosDir, "engine-worker"),
        args: [
          "--force",
          "--sign",
          "-",
          "--options",
          "runtime",
          "--entitlements",
          entitlements,
          join(macosDir, "engine-worker"),
        ],
      },
      {
        path: join(macosDir, "system-speech"),
        args: [
          "--force",
          "--sign",
          "-",
          "--options",
          "runtime",
          "--entitlements",
          entitlements,
          join(macosDir, "system-speech"),
        ],
      },
      {
        path: appDir,
        args: [
          "--force",
          "--sign",
          "-",
          "--options",
          "runtime",
          "--entitlements",
          entitlements,
          appDir,
        ],
      },
    ]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test(
  "Entitlements.plist is valid and ensureMacosAppSigned signs helpers so a hardened-runtime worker loads bundled dylibs",
  { skip: process.platform !== "darwin" },
  () => {
    const entitlementsPath = join(root, "apps/desktop", MACOS_ENTITLEMENTS_PATH);
    execFileSync("plutil", ["-lint", entitlementsPath], { stdio: "pipe" });

    const dir = mkdtempSync(join(tmpdir(), "bundle-app-sign-e2e-"));
    try {
      const appDir = join(dir, "Sample.app");
      const contents = join(appDir, "Contents");
      const macosDir = join(contents, "MacOS");
      const frameworksDir = join(contents, "Frameworks");
      mkdirSync(macosDir, { recursive: true });
      mkdirSync(frameworksDir, { recursive: true });

      writeFileSync(
        join(contents, "Info.plist"),
        `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>sample</string>
  <key>CFBundleIdentifier</key>
  <string>dev.haoxuan.voicedeck.test</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
</dict>
</plist>
`,
      );

      const libSrc = join(dir, "lib.c");
      const mainSrc = join(dir, "main.c");
      const workerSrc = join(dir, "worker.c");
      writeFileSync(libSrc, "int answer(void) { return 42; }\n");
      writeFileSync(mainSrc, "int main(void) { return 0; }\n");
      writeFileSync(workerSrc, "int answer(void); int main(void) { return answer() == 42 ? 0 : 1; }\n");

      const dylibPath = join(frameworksDir, "libsample.dylib");
      const mainBin = join(macosDir, "sample");
      const workerBin = join(macosDir, "sample-worker");

      execFileSync(
        "cc",
        ["-dynamiclib", "-install_name", "@rpath/libsample.dylib", libSrc, "-o", dylibPath],
        { stdio: "pipe" },
      );
      execFileSync("cc", [mainSrc, "-o", mainBin], { stdio: "pipe" });
      execFileSync(
        "cc",
        [workerSrc, dylibPath, "-Wl,-rpath,@executable_path/../Frameworks", "-o", workerBin],
        { stdio: "pipe" },
      );
      chmodSync(mainBin, 0o755);
      chmodSync(workerBin, 0o755);

      execFileSync("codesign", ["--force", "--sign", "-", "--options", "runtime", workerBin], {
        stdio: "pipe",
      });
      assert.throws(() => execFileSync(workerBin, [], { stdio: "pipe" }));

      const first = ensureMacosAppSigned(appDir, entitlementsPath);
      assert.equal(first.resigned, true);
      execFileSync("codesign", ["--verify", "--deep", "--strict", appDir], { stdio: "pipe" });

      for (const executable of [mainBin, workerBin]) {
        const xml = execFileSync("codesign", ["-d", "--entitlements", "-", "--xml", executable], {
          encoding: "utf8",
          stdio: ["ignore", "pipe", "ignore"],
        });
        assert.deepEqual(parseEntitlementKeys(xml), [
          "com.apple.security.cs.disable-library-validation",
          "com.apple.security.device.audio-input",
        ]);
      }

      execFileSync(workerBin, [], { stdio: "pipe" });

      const second = ensureMacosAppSigned(appDir, entitlementsPath);
      assert.equal(second.resigned, false);

      execFileSync("codesign", ["--force", "--sign", "-", "--options", "runtime", workerBin], {
        stdio: "pipe",
      });
      const third = ensureMacosAppSigned(appDir, entitlementsPath);
      assert.equal(third.resigned, true);
      execFileSync("codesign", ["--verify", "--deep", "--strict", appDir], { stdio: "pipe" });
      execFileSync(workerBin, [], { stdio: "pipe" });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  },
);
