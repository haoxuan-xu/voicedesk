import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";

export const root = resolve(import.meta.dirname, "../..");

const UNITS = new Set(["word", "character"]);

function isRecord(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function assertNonEmptyString(value, field, source) {
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new Error(`${source}: ${field} must be a non-empty string`);
  }
  return value;
}

function assertNonNegativeNumber(value, field, source) {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
    throw new Error(`${source}: ${field} must be a non-negative finite number`);
  }
  return value;
}

function assertNonNegativeInteger(value, field, source) {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new Error(`${source}: ${field} must be a non-negative integer`);
  }
  return value;
}

function entryKey(model, dataset, language) {
  return `${model}\0${dataset}\0${language}`;
}

export function loadJson(path) {
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch (error) {
    throw new Error(`${path}: failed to read file: ${error.message}`);
  }
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${path}: invalid JSON: ${error.message}`);
  }
}

export function parseBaseline(raw, source = "baseline") {
  if (!isRecord(raw)) {
    throw new Error(`${source}: top-level value must be an object`);
  }
  if (!isRecord(raw.thresholds)) {
    throw new Error(`${source}: thresholds must be an object`);
  }
  const thresholds = {
    maxErrorRateIncrease: assertNonNegativeNumber(
      raw.thresholds.maxErrorRateIncrease,
      "thresholds.maxErrorRateIncrease",
      source,
    ),
    maxFailed: assertNonNegativeInteger(raw.thresholds.maxFailed, "thresholds.maxFailed", source),
  };
  if (!Array.isArray(raw.entries)) {
    throw new Error(`${source}: entries must be an array`);
  }
  const seen = new Set();
  const entries = raw.entries.map((entry, index) => {
    const label = `entries[${index}]`;
    if (!isRecord(entry)) {
      throw new Error(`${source}: ${label} must be an object`);
    }
    const model = assertNonEmptyString(entry.model, `${label}.model`, source);
    const dataset = assertNonEmptyString(entry.dataset, `${label}.dataset`, source);
    const language = assertNonEmptyString(entry.language, `${label}.language`, source);
    if (typeof entry.unit !== "string" || !UNITS.has(entry.unit)) {
      throw new Error(`${source}: ${label}.unit must be 'word' or 'character'`);
    }
    const rate = assertNonNegativeNumber(entry.rate, `${label}.rate`, source);
    const maxErrorRateIncrease =
      entry.maxErrorRateIncrease === undefined
        ? undefined
        : assertNonNegativeNumber(
            entry.maxErrorRateIncrease,
            `${label}.maxErrorRateIncrease`,
            source,
          );
    const maxFailed =
      entry.maxFailed === undefined
        ? undefined
        : assertNonNegativeInteger(entry.maxFailed, `${label}.maxFailed`, source);
    for (const field of ["recordings", "errors", "total"]) {
      if (entry[field] !== undefined) {
        assertNonNegativeInteger(entry[field], `${label}.${field}`, source);
      }
    }
    const key = entryKey(model, dataset, language);
    if (seen.has(key)) {
      throw new Error(`${source}: duplicate baseline entry for ${model} / ${dataset} / ${language}`);
    }
    seen.add(key);
    return {
      model,
      dataset,
      language,
      unit: entry.unit,
      rate,
      maxErrorRateIncrease,
      maxFailed,
    };
  });
  return { thresholds, entries };
}

export function parseSummary(raw, source = "summary") {
  if (!isRecord(raw)) {
    throw new Error(`${source}: top-level value must be an object`);
  }
  const model = assertNonEmptyString(raw.model, "model", source);
  const dataset = assertNonEmptyString(raw.dataset, "dataset", source);
  if (!isRecord(raw.languages)) {
    throw new Error(`${source}: languages must be an object`);
  }
  const languages = {};
  for (const [language, stats] of Object.entries(raw.languages)) {
    assertNonEmptyString(language, "language key", source);
    const prefix = `languages.${language}`;
    if (!isRecord(stats)) {
      throw new Error(`${source}: ${prefix} must be an object`);
    }
    const recordings = assertNonNegativeInteger(stats.recordings, `${prefix}.recordings`, source);
    const failed = assertNonNegativeInteger(stats.failed, `${prefix}.failed`, source);
    if (!isRecord(stats.errorRates)) {
      throw new Error(`${source}: ${prefix}.errorRates must be an object`);
    }
    const errorRates = {};
    for (const [unit, metric] of Object.entries(stats.errorRates)) {
      if (!UNITS.has(unit)) {
        throw new Error(`${source}: ${prefix}.errorRates.${unit} has unknown unit '${unit}'`);
      }
      const metricPrefix = `${prefix}.errorRates.${unit}`;
      if (!isRecord(metric)) {
        throw new Error(`${source}: ${metricPrefix} must be an object`);
      }
      if (metric.unit !== undefined && metric.unit !== unit) {
        throw new Error(`${source}: ${metricPrefix}.unit must be '${unit}'`);
      }
      const errors = assertNonNegativeInteger(metric.errors, `${metricPrefix}.errors`, source);
      const total = assertNonNegativeInteger(metric.total, `${metricPrefix}.total`, source);
      let rate;
      if (metric.rate === null) {
        if (total > 0) {
          throw new Error(`${source}: ${metricPrefix}.rate cannot be null when total is ${total}`);
        }
        rate = null;
      } else {
        if (total === 0) {
          throw new Error(`${source}: ${metricPrefix}.rate must be null when total is 0`);
        }
        rate = assertNonNegativeNumber(metric.rate, `${metricPrefix}.rate`, source);
      }
      errorRates[unit] = { unit, errors, total, rate };
    }
    languages[language] = { recordings, failed, errorRates };
  }
  return { source, model, dataset, languages };
}

function exceedsLimit(actual, limit) {
  const tolerance = Number.EPSILON * Math.max(1, actual, limit) * 4;
  return actual > limit + tolerance;
}

export function evaluateGate(baseline, summaries) {
  const actual = new Map();
  for (const summary of summaries) {
    for (const [language, stats] of Object.entries(summary.languages)) {
      const key = entryKey(summary.model, summary.dataset, language);
      if (actual.has(key)) {
        throw new Error(
          `duplicate summary entry for ${summary.model} / ${summary.dataset} / ${language}`,
        );
      }
      actual.set(key, {
        model: summary.model,
        dataset: summary.dataset,
        language,
        ...stats,
      });
    }
  }

  const matched = new Set();
  const results = [];
  for (const entry of baseline.entries) {
    const key = entryKey(entry.model, entry.dataset, entry.language);
    const maxErrorRateIncrease =
      entry.maxErrorRateIncrease ?? baseline.thresholds.maxErrorRateIncrease;
    const maxFailed = entry.maxFailed ?? baseline.thresholds.maxFailed;
    const measured = actual.get(key);
    if (!measured) {
      results.push({
        status: "fail",
        model: entry.model,
        dataset: entry.dataset,
        language: entry.language,
        unit: entry.unit,
        baselineRate: entry.rate,
        actualRate: null,
        delta: null,
        maxErrorRateIncrease,
        failed: null,
        maxFailed,
        reasons: ["missing from summary"],
      });
      continue;
    }
    matched.add(key);
    const reasons = [];
    if (measured.failed > maxFailed) {
      reasons.push(`failed recordings ${measured.failed} exceeds limit ${maxFailed}`);
    }
    const metric = measured.errorRates[entry.unit];
    let actualRate = null;
    let delta = null;
    if (!metric) {
      reasons.push(`missing ${entry.unit} error rate`);
    } else if (metric.rate === null) {
      reasons.push(`${entry.unit} error rate is unavailable (total 0)`);
    } else {
      actualRate = metric.rate;
      delta = actualRate - entry.rate;
      const limit = entry.rate + maxErrorRateIncrease;
      if (exceedsLimit(actualRate, limit)) {
        reasons.push(
          `error rate +${(delta * 100).toFixed(2)} pp exceeds limit +${(maxErrorRateIncrease * 100).toFixed(2)} pp`,
        );
      }
    }
    results.push({
      status: reasons.length === 0 ? "pass" : "fail",
      model: entry.model,
      dataset: entry.dataset,
      language: entry.language,
      unit: entry.unit,
      baselineRate: entry.rate,
      actualRate,
      delta,
      maxErrorRateIncrease,
      failed: measured.failed,
      maxFailed,
      reasons,
    });
  }

  const warnings = [];
  for (const [key, measured] of actual.entries()) {
    if (matched.has(key)) continue;
    warnings.push({
      model: measured.model,
      dataset: measured.dataset,
      language: measured.language,
      failed: measured.failed,
      errorRates: measured.errorRates,
      message: "missing from baseline",
    });
  }

  const passedCount = results.filter((item) => item.status === "pass").length;
  const failedCount = results.length - passedCount;
  return {
    passed: failedCount === 0,
    passedCount,
    failedCount,
    warningCount: warnings.length,
    results,
    warnings,
  };
}

function formatPct(rate) {
  return `${(rate * 100).toFixed(2)}%`;
}

function formatDeltaPp(delta) {
  const sign = delta >= 0 ? "+" : "";
  return `${sign}${(delta * 100).toFixed(2)} pp`;
}

export function formatReport(report) {
  const lines = [];
  for (const item of report.results) {
    const tag = item.status === "pass" ? "PASS" : "FAIL";
    const id = `${item.model}  ${item.dataset}  ${item.language}  ${item.unit}`;
    if (item.actualRate === null) {
      lines.push(`${tag}  ${id}  ${item.reasons.join("; ")}`);
      continue;
    }
    const detail =
      `${formatPct(item.actualRate)} vs ${formatPct(item.baselineRate)} ` +
      `(${formatDeltaPp(item.delta)}, limit +${(item.maxErrorRateIncrease * 100).toFixed(2)} pp)  ` +
      `failed ${item.failed}/${item.maxFailed}`;
    const suffix = item.reasons.length > 0 ? `  [${item.reasons.join("; ")}]` : "";
    lines.push(`${tag}  ${id}  ${detail}${suffix}`);
  }
  for (const warning of report.warnings) {
    const rates = Object.entries(warning.errorRates)
      .map(([unit, metric]) => `${unit} ${metric.rate === null ? "-" : formatPct(metric.rate)}`)
      .join(", ");
    lines.push(
      `WARN  ${warning.model}  ${warning.dataset}  ${warning.language}  ` +
        `${warning.message} (${rates ? `${rates}, ` : ""}failed ${warning.failed})`,
    );
  }
  const verdict = report.passed ? "Gate passed" : "Gate failed";
  lines.push(
    `${verdict}: ${report.passedCount} passed, ${report.failedCount} failed, ${report.warningCount} warning(s)`,
  );
  return lines.join("\n");
}

export function parseArgs(argv) {
  let baselinePath;
  const summaryPaths = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--baseline") {
      if (baselinePath !== undefined) {
        throw new Error("--baseline may only be specified once");
      }
      if (i + 1 >= argv.length) {
        throw new Error("--baseline requires a file path");
      }
      baselinePath = argv[i + 1];
      i += 1;
    } else if (arg.startsWith("--")) {
      throw new Error(`unknown option '${arg}'`);
    } else {
      summaryPaths.push(arg);
    }
  }
  if (summaryPaths.length === 0) {
    throw new Error(
      "usage: node scripts/evaluation/gate.mjs [--baseline <file>] <summary.json> [summary.json ...]",
    );
  }
  return {
    baselinePath: baselinePath ?? join(root, "evaluation-baseline.json"),
    summaryPaths,
  };
}

export function runGate(argv) {
  const { baselinePath, summaryPaths } = parseArgs(argv);
  const baseline = parseBaseline(loadJson(baselinePath), baselinePath);
  const summaries = summaryPaths.map((path) => parseSummary(loadJson(path), path));
  const report = evaluateGate(baseline, summaries);
  return {
    exitCode: report.passed ? 0 : 1,
    report,
    output: formatReport(report),
  };
}

if (import.meta.main) {
  try {
    const { exitCode, output } = runGate(process.argv.slice(2));
    console.log(output);
    process.exitCode = exitCode;
  } catch (error) {
    console.error(`failed: ${error.message}`);
    process.exitCode = 1;
  }
}
