import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { hostTarget, root } from "../engine-library/fetch.mjs";
import {
  HELPERS,
  MINIMUM_MACOS_VERSION,
  buildPlan,
  collectSwiftSources,
  helperOutputPath,
  swiftTargetFor,
} from "./build.mjs";

const speechHelper = HELPERS.find((helper) => helper.name === "system-speech");
const llmHelper = HELPERS.find((helper) => helper.name === "system-llm");
const translateHelper = HELPERS.find((helper) => helper.name === "system-translate");

test("HELPERS registers system-speech, system-llm, and system-translate with their source directories and frameworks", () => {
  assert.deepEqual(
    HELPERS.map((helper) => helper.name),
    ["system-speech", "system-llm", "system-translate"],
  );
  assert.equal(speechHelper.sourceDir, "helpers/system-speech");
  assert.deepEqual(speechHelper.frameworks, ["Speech", "AVFAudio", "CoreMedia", "Foundation"]);
  assert.equal(speechHelper.infoPlist, "helpers/system-speech/Info.plist");
  assert.equal(llmHelper.sourceDir, "helpers/system-llm");
  assert.deepEqual(llmHelper.frameworks, ["FoundationModels", "Foundation"]);
  assert.equal(llmHelper.infoPlist, undefined);
  assert.equal(translateHelper.sourceDir, "helpers/system-translate");
  assert.deepEqual(translateHelper.frameworks, ["Translation", "NaturalLanguage", "Foundation"]);
  assert.equal(translateHelper.infoPlist, undefined);
});

test("MINIMUM_MACOS_VERSION is read from helpers/system-helpers.json", () => {
  const config = JSON.parse(readFileSync(join(root, "helpers/system-helpers.json"), "utf8"));
  assert.equal(MINIMUM_MACOS_VERSION, config.minimumMacosVersion);
});

test("swiftTargetFor maps macOS Rust triples to macOS 26 Swift targets", () => {
  assert.equal(swiftTargetFor("aarch64-apple-darwin"), `arm64-apple-macosx${MINIMUM_MACOS_VERSION}`);
  assert.equal(swiftTargetFor("x86_64-apple-darwin"), `x86_64-apple-macosx${MINIMUM_MACOS_VERSION}`);
  assert.equal(swiftTargetFor("x86_64-pc-windows-msvc"), null);
  assert.equal(swiftTargetFor("x86_64-unknown-linux-gnu"), null);
});

test("swiftTargetFor rejects empty and unknown macOS triples", () => {
  assert.throws(() => swiftTargetFor(""), /non-empty/);
  assert.throws(() => swiftTargetFor("riscv64-apple-darwin"), /unsupported macOS target/);
});

test("helperOutputPath appends the target triple under the requested output directory", () => {
  assert.equal(
    helperOutputPath("system-speech", "aarch64-apple-darwin", "out"),
    join("out", "system-speech-aarch64-apple-darwin"),
  );
  assert.equal(
    helperOutputPath("system-llm", "x86_64-apple-darwin", "out"),
    join("out", "system-llm-x86_64-apple-darwin"),
  );
  assert.equal(
    helperOutputPath("system-translate", "aarch64-apple-darwin", "out"),
    join("out", "system-translate-aarch64-apple-darwin"),
  );
  assert.throws(() => helperOutputPath("", "aarch64-apple-darwin", "out"), /non-empty/);
});

test("buildPlan produces swiftc arguments for both helpers on macOS and skips non-macOS targets", () => {
  const speechPlan = buildPlan({
    helper: speechHelper,
    target: "aarch64-apple-darwin",
    platform: "darwin",
    sources: ["src/Main.swift", "src/Wire.swift"],
    infoPlistPath: "src/Info.plist",
    outDir: "out",
  });
  assert.equal(speechPlan.skip, false);
  assert.equal(speechPlan.name, "system-speech");
  assert.equal(speechPlan.output, join("out", "system-speech-aarch64-apple-darwin"));
  assert.equal(speechPlan.swiftTarget, "arm64-apple-macosx26.0");
  assert.deepEqual(speechPlan.args, [
    "-O",
    "-parse-as-library",
    "-target",
    "arm64-apple-macosx26.0",
    "-framework",
    "Speech",
    "-framework",
    "AVFAudio",
    "-framework",
    "CoreMedia",
    "-framework",
    "Foundation",
    "-Xlinker",
    "-sectcreate",
    "-Xlinker",
    "__TEXT",
    "-Xlinker",
    "__info_plist",
    "-Xlinker",
    "src/Info.plist",
    "-o",
    join("out", "system-speech-aarch64-apple-darwin"),
    "src/Main.swift",
    "src/Wire.swift",
  ]);

  const llmPlan = buildPlan({
    helper: llmHelper,
    target: "x86_64-apple-darwin",
    platform: "darwin",
    sources: ["llm/Main.swift", "llm/ModelSession.swift", "llm/Wire.swift"],
    outDir: "out",
  });
  assert.equal(llmPlan.skip, false);
  assert.equal(llmPlan.name, "system-llm");
  assert.equal(llmPlan.output, join("out", "system-llm-x86_64-apple-darwin"));
  assert.equal(llmPlan.swiftTarget, "x86_64-apple-macosx26.0");
  assert.deepEqual(llmPlan.args, [
    "-O",
    "-parse-as-library",
    "-target",
    "x86_64-apple-macosx26.0",
    "-framework",
    "FoundationModels",
    "-framework",
    "Foundation",
    "-o",
    join("out", "system-llm-x86_64-apple-darwin"),
    "llm/Main.swift",
    "llm/ModelSession.swift",
    "llm/Wire.swift",
  ]);

  const translatePlan = buildPlan({
    helper: translateHelper,
    target: "aarch64-apple-darwin",
    platform: "darwin",
    sources: ["tr/Main.swift", "tr/TranslationService.swift", "tr/Wire.swift"],
    outDir: "out",
  });
  assert.equal(translatePlan.skip, false);
  assert.equal(translatePlan.name, "system-translate");
  assert.equal(translatePlan.output, join("out", "system-translate-aarch64-apple-darwin"));
  assert.equal(translatePlan.swiftTarget, "arm64-apple-macosx26.0");
  assert.deepEqual(translatePlan.args, [
    "-O",
    "-parse-as-library",
    "-target",
    "arm64-apple-macosx26.0",
    "-framework",
    "Translation",
    "-framework",
    "NaturalLanguage",
    "-framework",
    "Foundation",
    "-o",
    join("out", "system-translate-aarch64-apple-darwin"),
    "tr/Main.swift",
    "tr/TranslationService.swift",
    "tr/Wire.swift",
  ]);

  const skipped = buildPlan({
    helper: llmHelper,
    target: "x86_64-pc-windows-msvc",
    platform: "win32",
    sources: ["llm/Main.swift"],
    outDir: "out",
  });
  assert.equal(skipped.skip, true);
  assert.equal(skipped.name, "system-llm");
  assert.match(skipped.reason, /system-llm.*not macOS/);
});

test("buildPlan refuses invalid helper definitions, non-macOS hosts, or empty sources", () => {
  assert.throws(
    () =>
      buildPlan({
        helper: { name: "", frameworks: [] },
        target: "aarch64-apple-darwin",
        platform: "darwin",
        sources: ["src/Main.swift"],
        outDir: "out",
      }),
    /non-empty name/,
  );
  assert.throws(
    () =>
      buildPlan({
        helper: { name: "system-llm", frameworks: "FoundationModels" },
        target: "aarch64-apple-darwin",
        platform: "darwin",
        sources: ["src/Main.swift"],
        outDir: "out",
      }),
    /frameworks array/,
  );
  assert.throws(
    () =>
      buildPlan({
        helper: llmHelper,
        target: "aarch64-apple-darwin",
        platform: "linux",
        sources: ["src/Main.swift"],
        outDir: "out",
      }),
    /macOS is required/,
  );
  assert.throws(
    () =>
      buildPlan({
        helper: llmHelper,
        target: "aarch64-apple-darwin",
        platform: "darwin",
        sources: [],
        outDir: "out",
      }),
    /source file/,
  );
});

test("collectSwiftSources returns sorted Swift files only and refuses an empty folder", () => {
  const dir = mkdtempSync(join(tmpdir(), "system-helpers-"));
  assert.throws(() => collectSwiftSources(dir), /no Swift source/);
  writeFileSync(join(dir, "Z.swift"), "");
  writeFileSync(join(dir, "A.swift"), "");
  writeFileSync(join(dir, "README.txt"), "");
  assert.deepEqual(collectSwiftSources(dir), [join(dir, "A.swift"), join(dir, "Z.swift")]);
});

test("Swift system-speech unit tests pass on macOS", { skip: process.platform !== "darwin" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "system-speech-swift-tests-"));
  try {
    const sources = collectSwiftSources(join(root, speechHelper.sourceDir)).filter(
      (file) => !file.endsWith("/Main.swift") && !file.endsWith("\\Main.swift"),
    );
    const testSources = collectSwiftSources(join(root, speechHelper.sourceDir, "tests"));
    const binary = join(dir, "system-speech-tests");
    const swiftTarget = swiftTargetFor(hostTarget());
    execFileSync(
      "swiftc",
      [
        "-parse-as-library",
        "-target",
        swiftTarget,
        ...speechHelper.frameworks.flatMap((framework) => ["-framework", framework]),
        "-o",
        binary,
        ...sources,
        ...testSources,
      ],
      { cwd: root, stdio: "inherit" },
    );
    execFileSync(binary, [], { cwd: root, stdio: "inherit" });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Swift system-llm unit tests pass on macOS", { skip: process.platform !== "darwin" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "system-llm-swift-tests-"));
  try {
    const sources = collectSwiftSources(join(root, llmHelper.sourceDir)).filter(
      (file) => !file.endsWith("/Main.swift") && !file.endsWith("\\Main.swift"),
    );
    const testSource = join(root, llmHelper.sourceDir, "tests/SnapshotDeltaTrackerTests.swift");
    const binary = join(dir, "system-llm-tests");
    const swiftTarget = swiftTargetFor(hostTarget());
    execFileSync(
      "swiftc",
      [
        "-parse-as-library",
        "-target",
        swiftTarget,
        ...llmHelper.frameworks.flatMap((framework) => ["-framework", framework]),
        "-o",
        binary,
        ...sources,
        testSource,
      ],
      { cwd: root, stdio: "inherit" },
    );
    execFileSync(binary, [], { cwd: root, stdio: "inherit" });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Swift system-translate unit tests pass on macOS", { skip: process.platform !== "darwin" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "system-translate-swift-tests-"));
  try {
    const sources = collectSwiftSources(join(root, translateHelper.sourceDir)).filter(
      (file) => !file.endsWith("/Main.swift") && !file.endsWith("\\Main.swift"),
    );
    const testSource = join(
      root,
      translateHelper.sourceDir,
      "tests/TranslationServiceTests.swift",
    );
    const binary = join(dir, "system-translate-tests");
    const swiftTarget = swiftTargetFor(hostTarget());
    execFileSync(
      "swiftc",
      [
        "-parse-as-library",
        "-target",
        swiftTarget,
        ...translateHelper.frameworks.flatMap((framework) => ["-framework", framework]),
        "-o",
        binary,
        ...sources,
        testSource,
      ],
      { cwd: root, stdio: "inherit" },
    );
    execFileSync(binary, [], { cwd: root, stdio: "inherit" });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
