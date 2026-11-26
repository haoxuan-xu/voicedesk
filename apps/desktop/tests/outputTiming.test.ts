import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  OUTPUT_TIMINGS,
  resolveOutputTiming,
  showsLiveOutputNotice,
  type OutputTiming,
} from "../src/lib/outputTiming.ts";

function readJson(relativePath: string): Record<string, unknown> {
  const url = new URL(relativePath, import.meta.url);
  return JSON.parse(readFileSync(url, "utf8")) as Record<string, unknown>;
}

test("resolves saved output timings and falls back to initial timing when missing or invalid", () => {
  assert.deepEqual(OUTPUT_TIMINGS, ["live", "while-speaking", "at-the-end"]);

  for (const timing of OUTPUT_TIMINGS) {
    assert.equal(resolveOutputTiming(timing, "at-the-end"), timing);
  }
  assert.equal(resolveOutputTiming(null, "at-the-end"), "at-the-end");
  assert.equal(resolveOutputTiming(null, "while-speaking"), "while-speaking");
  assert.equal(resolveOutputTiming("unknown" as OutputTiming, "at-the-end"), "at-the-end");

  const product = readJson("../../../product.conf.json") as {
    dictation: { initialSettings: { outputTiming: OutputTiming } };
  };
  assert.equal(OUTPUT_TIMINGS.includes(product.dictation.initialSettings.outputTiming), true);
});

test("shows the live output notice only when live mode is selected", () => {
  assert.equal(showsLiveOutputNotice("live"), true);
  assert.equal(showsLiveOutputNotice("while-speaking"), false);
  assert.equal(showsLiveOutputNotice("at-the-end"), false);
});
