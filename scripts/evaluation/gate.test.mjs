import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import {
  evaluateGate,
  formatReport,
  loadJson,
  parseArgs,
  parseBaseline,
  parseSummary,
  root,
  runGate,
} from "./gate.mjs";

function metric(unit, errors, total) {
  return { unit, errors, total, rate: total === 0 ? null : errors / total };
}

function summary(model, dataset, languages, source = "summary.json") {
  return parseSummary({ model, dataset, languages }, source);
}

function langStats({ recordings = 10, failed = 0, word = [5, 100], character = [2, 100] } = {}) {
  return {
    recordings,
    failed,
    errorRates: {
      word: metric("word", word[0], word[1]),
      character: metric("character", character[0], character[1]),
    },
  };
}

function withTempDir(fn) {
  const dir = mkdtempSync(join(tmpdir(), "evaluation-gate-"));
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("passes when every baseline entry stays within global and per-entry thresholds", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [
      { model: "model-a", dataset: "set-1", language: "l1", unit: "word", rate: 0.15 },
      {
        model: "model-a",
        dataset: "set-1",
        language: "l2",
        unit: "character",
        rate: 0.05,
        maxErrorRateIncrease: 0.04,
      },
      {
        model: "model-b",
        dataset: "set-2",
        language: "l1+l2",
        unit: "word",
        rate: 0.2,
        maxFailed: 1,
      },
    ],
  });
  const summaries = [
    summary("model-a", "set-1", {
      l1: langStats({ word: [17, 100], character: [1, 100] }),
      l2: langStats({ word: [50, 100], character: [9, 100] }),
    }),
    summary("model-b", "set-2", {
      "l1+l2": langStats({ failed: 1, word: [18, 100] }),
    }),
  ];

  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, true);
  assert.equal(report.passedCount, 3);
  assert.equal(report.failedCount, 0);
  assert.equal(report.warningCount, 0);
  assert.match(formatReport(report), /Gate passed: 3 passed, 0 failed, 0 warning\(s\)/);
});

test("fails when an entry exceeds its error rate or failed recording threshold", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [
      { model: "model-a", dataset: "set-1", language: "l1", unit: "word", rate: 0.05 },
      {
        model: "model-a",
        dataset: "set-1",
        language: "l2",
        unit: "character",
        rate: 0.04,
        maxErrorRateIncrease: 0.01,
      },
      { model: "model-a", dataset: "set-1", language: "l3", unit: "word", rate: 0.1 },
    ],
  });
  const summaries = [
    summary("model-a", "set-1", {
      l1: langStats({ word: [8, 100] }),
      l2: langStats({ character: [6, 100] }),
      l3: langStats({ failed: 1, word: [10, 100] }),
    }),
  ];

  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, false);
  assert.equal(report.passedCount, 0);
  assert.equal(report.failedCount, 3);
  assert.match(report.results[0].reasons[0], /exceeds limit \+2\.00 pp/);
  assert.match(report.results[1].reasons[0], /exceeds limit \+1\.00 pp/);
  assert.match(report.results[2].reasons[0], /failed recordings 1 exceeds limit 0/);
});

test("fails when a summary entry has no usable error rate for the baseline unit", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 5 },
    entries: [{ model: "model-a", dataset: "set-1", language: "l1", unit: "word", rate: 0.1 }],
  });
  const summaries = [
    summary("model-a", "set-1", {
      l1: langStats({ recordings: 0, failed: 2, word: [0, 0], character: [0, 0] }),
    }),
  ];

  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, false);
  assert.match(report.results[0].reasons[0], /word error rate is unavailable/);
});

test("fails when a baseline entry is missing from all summaries", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [
      { model: "model-a", dataset: "set-1", language: "l1", unit: "word", rate: 0.05 },
      { model: "model-a", dataset: "set-1", language: "l2", unit: "character", rate: 0.03 },
    ],
  });
  const summaries = [summary("model-a", "set-1", { l1: langStats({ word: [5, 100] }) })];

  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, false);
  assert.equal(report.passedCount, 1);
  assert.equal(report.failedCount, 1);
  assert.deepEqual(report.results[1].reasons, ["missing from summary"]);
  assert.match(formatReport(report), /FAIL\s+model-a\s+set-1\s+l2\s+character\s+missing from summary/);
});

test("warns without failing when a summary contains items absent from the baseline", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [{ model: "model-a", dataset: "set-1", language: "l1", unit: "word", rate: 0.05 }],
  });
  const summaries = [
    summary("model-a", "set-1", {
      l1: langStats({ word: [5, 100] }),
      l2: langStats({ word: [9, 100], character: [3, 100] }),
    }),
  ];

  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, true);
  assert.equal(report.passedCount, 1);
  assert.equal(report.failedCount, 0);
  assert.equal(report.warningCount, 1);
  assert.equal(report.warnings[0].language, "l2");
  const text = formatReport(report);
  assert.match(text, /WARN\s+model-a\s+set-1\s+l2\s+missing from baseline/);
  assert.match(text, /Gate passed: 1 passed, 0 failed, 1 warning\(s\)/);
});

test("empty baseline entries warn on summary items and still pass", () => {
  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [],
  });
  const summaries = [summary("model-a", "set-1", { l1: langStats() })];
  const report = evaluateGate(baseline, summaries);
  assert.equal(report.passed, true);
  assert.equal(report.warningCount, 1);
});

test("rejects malformed baseline files and duplicate baseline entries", () => {
  assert.throws(() => parseBaseline(null, "b.json"), /top-level/);
  assert.throws(() => parseBaseline({ entries: [] }, "b.json"), /thresholds/);
  assert.throws(
    () => parseBaseline({ thresholds: { maxErrorRateIncrease: -0.01, maxFailed: 0 }, entries: [] }, "b.json"),
    /maxErrorRateIncrease/,
  );
  assert.throws(
    () => parseBaseline({ thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 1.5 }, entries: [] }, "b.json"),
    /maxFailed/,
  );
  assert.throws(
    () => parseBaseline({ thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 }, entries: {} }, "b.json"),
    /entries/,
  );
  assert.throws(
    () =>
      parseBaseline(
        {
          thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
          entries: [{ model: "m", dataset: "d", language: "l", unit: "syllable", rate: 0.1 }],
        },
        "b.json",
      ),
    /unit/,
  );
  assert.throws(
    () =>
      parseBaseline(
        {
          thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
          entries: [
            { model: "m", dataset: "d", language: "l", unit: "word", rate: 0.1 },
            { model: "m", dataset: "d", language: "l", unit: "character", rate: 0.05 },
          ],
        },
        "b.json",
      ),
    /duplicate/,
  );
});

test("rejects malformed summary files and duplicate summary entries", () => {
  assert.throws(() => parseSummary([], "s.json"), /top-level/);
  assert.throws(() => parseSummary({ model: "", dataset: "d", languages: {} }, "s.json"), /model/);
  assert.throws(() => parseSummary({ model: "m", dataset: "d", languages: [] }, "s.json"), /languages/);
  assert.throws(
    () =>
      parseSummary(
        {
          model: "m",
          dataset: "d",
          languages: {
            l1: {
              recordings: 1,
              failed: 0,
              errorRates: { word: { unit: "character", errors: 1, total: 10, rate: 0.1 } },
            },
          },
        },
        "s.json",
      ),
    /unit/,
  );
  assert.throws(
    () =>
      parseSummary(
        {
          model: "m",
          dataset: "d",
          languages: {
            l1: {
              recordings: 1,
              failed: 0,
              errorRates: { word: { unit: "word", errors: 1, total: 10, rate: null } },
            },
          },
        },
        "s.json",
      ),
    /cannot be null/,
  );
  assert.throws(
    () =>
      parseSummary(
        {
          model: "m",
          dataset: "d",
          languages: {
            l1: {
              recordings: 1,
              failed: 0,
              errorRates: { bad: { errors: 0, total: 0, rate: null } },
            },
          },
        },
        "s.json",
      ),
    /unknown unit/,
  );

  const baseline = parseBaseline({
    thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
    entries: [],
  });
  const first = summary("m", "d", { l1: langStats() }, "first.json");
  const second = summary("m", "d", { l1: langStats() }, "second.json");
  assert.throws(() => evaluateGate(baseline, [first, second]), /duplicate summary entry/);
});

test("rejects invalid CLI arguments and unreadable or broken JSON files", () => {
  assert.throws(() => parseArgs([]), /usage:/);
  assert.throws(() => parseArgs(["--baseline"]), /requires a file path/);
  assert.throws(() => parseArgs(["--unknown", "a.json"]), /unknown option/);
  assert.throws(() => parseArgs(["--baseline", "a.json", "--baseline", "b.json", "s.json"]), /only be specified once/);

  withTempDir((dir) => {
    const broken = join(dir, "broken.json");
    writeFileSync(broken, "{not json");
    assert.throws(() => loadJson(broken), /invalid JSON/);
    assert.throws(() => loadJson(join(dir, "missing.json")), /failed to read/);

    const baselinePath = join(dir, "baseline.json");
    writeFileSync(
      baselinePath,
      JSON.stringify({ thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 }, entries: [] }),
    );
    assert.throws(() => runGate(["--baseline", baselinePath, broken]), /invalid JSON/);
  });
});

test("CLI exits 0 on pass and non-zero on failure or format error", () => {
  withTempDir((dir) => {
    const gateScript = join(root, "scripts/evaluation/gate.mjs");
    const baselinePath = join(dir, "baseline.json");
    const goodSummaryPath = join(dir, "good.json");
    const badSummaryPath = join(dir, "bad.json");
    const brokenSummaryPath = join(dir, "broken.json");

    writeFileSync(
      baselinePath,
      JSON.stringify({
        thresholds: { maxErrorRateIncrease: 0.02, maxFailed: 0 },
        entries: [{ model: "m", dataset: "d", language: "l1", unit: "word", rate: 0.1 }],
      }),
    );
    writeFileSync(
      goodSummaryPath,
      JSON.stringify({
        model: "m",
        dataset: "d",
        languages: { l1: langStats({ word: [11, 100] }) },
      }),
    );
    writeFileSync(
      badSummaryPath,
      JSON.stringify({
        model: "m",
        dataset: "d",
        languages: { l1: langStats({ word: [15, 100] }) },
      }),
    );
    writeFileSync(brokenSummaryPath, "not json");

    const passed = spawnSync(process.execPath, [gateScript, "--baseline", baselinePath, goodSummaryPath], {
      encoding: "utf8",
    });
    assert.equal(passed.status, 0, passed.stderr);
    assert.match(passed.stdout, /PASS/);

    const failed = spawnSync(process.execPath, [gateScript, "--baseline", baselinePath, badSummaryPath], {
      encoding: "utf8",
    });
    assert.equal(failed.status, 1);
    assert.match(failed.stdout, /FAIL/);

    const errored = spawnSync(process.execPath, [gateScript, "--baseline", baselinePath, brokenSummaryPath], {
      encoding: "utf8",
    });
    assert.equal(errored.status, 1);
    assert.match(errored.stderr, /invalid JSON/);
  });
});

test("shipped evaluation-baseline.json is well formed", () => {
  const baselinePath = join(root, "evaluation-baseline.json");
  const baseline = parseBaseline(loadJson(baselinePath), baselinePath);
  const sets = loadJson(join(root, "evaluation-sets.json"));
  const catalog = loadJson(join(root, "model-catalog.json"));
  const evalModels = loadJson(join(root, "evaluation-models.json"));
  const knownModels = new Set([...catalog.models, ...evalModels.models].map((model) => model.id));

  for (const entry of baseline.entries) {
    assert.ok(knownModels.has(entry.model), `unknown model '${entry.model}'`);
    assert.ok(sets[entry.dataset], `unknown dataset '${entry.dataset}'`);
  }
});
