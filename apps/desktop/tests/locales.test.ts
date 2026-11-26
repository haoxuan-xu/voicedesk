import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const OPTIONAL_MACOS_OVERRIDE_SECTION = "nativeOnMacos";

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function flattenLeaves(
  value: Record<string, unknown>,
  prefix = "",
  out = new Map<string, unknown>(),
): Map<string, unknown> {
  for (const [key, entry] of Object.entries(value)) {
    const path = prefix ? `${prefix}.${key}` : key;
    if (isPlainObject(entry)) {
      flattenLeaves(entry, path, out);
    } else {
      out.set(path, entry);
    }
  }
  return out;
}

function extractPlaceholders(text: string): string[] {
  return [...text.matchAll(/\{\{\s*([^{}]+?)\s*\}\}/g)].map((match) => match[1]).sort();
}

function normalizeCountPlaceholders(placeholders: string[]): string[] {
  return placeholders.map((name) => (name === "rest" ? "count" : name)).sort();
}

function validateLocaleDictionaries(dictionaries: Map<string, Record<string, unknown>>): string[] {
  const issues: string[] = [];
  const entries = [...dictionaries.entries()].sort(([a], [b]) => a.localeCompare(b));
  if (entries.length === 0) {
    return issues;
  }

  const flattened = new Map<string, Map<string, unknown>>();
  const macosOverrides = new Map<string, Map<string, unknown>>();

  for (const [locale, raw] of entries) {
    const common: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(raw)) {
      if (key === OPTIONAL_MACOS_OVERRIDE_SECTION) {
        if (!isPlainObject(value)) {
          issues.push(`${locale}: ${OPTIONAL_MACOS_OVERRIDE_SECTION} must be an object`);
        } else {
          macosOverrides.set(locale, flattenLeaves(value));
        }
      } else {
        common[key] = value;
      }
    }
    flattened.set(locale, flattenLeaves(common));
  }

  const [referenceLocale, referenceLeaves] = [...flattened.entries()][0];

  for (const [locale, leaves] of flattened.entries()) {
    for (const [key, value] of leaves.entries()) {
      if (typeof value !== "string" || value.trim().length === 0) {
        issues.push(`${locale}: ${key} must be a non-empty string`);
      }
      if (!referenceLeaves.has(key)) {
        issues.push(`${locale}: extra key ${key} (absent in ${referenceLocale})`);
      }
    }

    for (const [key, referenceValue] of referenceLeaves.entries()) {
      if (!leaves.has(key)) {
        issues.push(`${locale}: missing key ${key} (present in ${referenceLocale})`);
        continue;
      }
      const value = leaves.get(key);
      if (typeof referenceValue === "string" && typeof value === "string") {
        const expected = normalizeCountPlaceholders(extractPlaceholders(referenceValue));
        const actual = normalizeCountPlaceholders(extractPlaceholders(value));
        if (JSON.stringify(actual) !== JSON.stringify(expected)) {
          issues.push(
            `${locale}: placeholder mismatch for ${key} (expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)})`,
          );
        }
      }
    }

    const overrides = macosOverrides.get(locale);
    if (overrides) {
      for (const [overrideKey, overrideValue] of overrides.entries()) {
        const nativeKey = `native.${overrideKey}`;
        if (!leaves.has(nativeKey)) {
          issues.push(
            `${locale}: ${OPTIONAL_MACOS_OVERRIDE_SECTION}.${overrideKey} does not match any key under native`,
          );
          continue;
        }
        if (typeof overrideValue !== "string" || overrideValue.trim().length === 0) {
          issues.push(
            `${locale}: ${OPTIONAL_MACOS_OVERRIDE_SECTION}.${overrideKey} must be a non-empty string`,
          );
          continue;
        }
        const nativeValue = leaves.get(nativeKey);
        if (typeof nativeValue === "string") {
          const expected = extractPlaceholders(nativeValue);
          const actual = extractPlaceholders(overrideValue);
          if (JSON.stringify(actual) !== JSON.stringify(expected)) {
            issues.push(
              `${locale}: placeholder mismatch for ${OPTIONAL_MACOS_OVERRIDE_SECTION}.${overrideKey} (expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)})`,
            );
          }
        }
      }
    }
  }

  return issues;
}

test("every locale file in i18n/locales shares identical keys, non-empty strings, and placeholders", () => {
  const localesDir = new URL("../src/i18n/locales/", import.meta.url);
  const files = readdirSync(localesDir)
    .filter((name) => name.endsWith(".json"))
    .sort();

  const languagesManifest = JSON.parse(
    readFileSync(new URL("../src/i18n/languages.json", import.meta.url), "utf8"),
  ) as Record<string, unknown>;
  const localeCodes = files.map((name) => name.slice(0, -".json".length));
  assert.deepEqual(
    localeCodes,
    Object.keys(languagesManifest).sort(),
    "locales directory and languages.json must list the exact same language codes",
  );

  const dictionaries = new Map<string, Record<string, unknown>>();
  for (const file of files) {
    const code = file.slice(0, -".json".length);
    const parsed = JSON.parse(readFileSync(new URL(file, localesDir), "utf8")) as unknown;
    assert.ok(isPlainObject(parsed), `${file} must contain a JSON object`);
    dictionaries.set(code, parsed);
  }

  const issues = validateLocaleDictionaries(dictionaries);
  assert.deepEqual(issues, [], `locale dictionary inconsistencies:\n${issues.join("\n")}`);
});

test("locale dictionary validator catches missing keys, extra keys, blank values, placeholder mismatches, and unknown macOS overrides", () => {
  const single = new Map<string, Record<string, unknown>>([
    ["lang-only", { greeting: "Hello {{name}}", native: { menu: { copy: "Copy" } } }],
  ]);
  assert.deepEqual(validateLocaleDictionaries(single), []);

  const valid = new Map<string, Record<string, unknown>>([
    [
      "lang-a",
      {
        greeting: "Hello {{name}}",
        summary: "{{first}} + {{rest}} more",
        native: { menu: { copy: "Copy" } },
      },
    ],
    [
      "lang-b",
      {
        greeting: "Salut {{name}}",
        summary: "{{first}} et {{count}} en tout",
        native: { menu: { copy: "Copier" } },
        nativeOnMacos: { menu: { copy: "Dupliquer" } },
      },
    ],
  ]);
  assert.deepEqual(validateLocaleDictionaries(valid), []);

  const broken = new Map<string, Record<string, unknown>>([
    [
      "lang-a",
      {
        greeting: "Hello {{name}}",
        onlyInA: "Present",
        native: { menu: { copy: "Copy {{count}}" } },
      },
    ],
    [
      "lang-b",
      {
        greeting: "Salut {{user}}",
        onlyInB: "   ",
        native: { menu: { copy: "Copier {{count}}" } },
        nativeOnMacos: {
          menu: {
            copy: "Copier",
            unknown: "Extra",
          },
        },
      },
    ],
  ]);
  const issues = validateLocaleDictionaries(broken);
  assert.ok(
    issues.some((msg) => msg.includes("missing key onlyInA")),
    `expected missing key error, got: ${issues.join("; ")}`,
  );
  assert.ok(
    issues.some((msg) => msg.includes("extra key onlyInB")),
    `expected extra key error, got: ${issues.join("; ")}`,
  );
  assert.ok(
    issues.some((msg) => msg.includes("onlyInB must be a non-empty string")),
    `expected blank value error, got: ${issues.join("; ")}`,
  );
  assert.ok(
    issues.some((msg) => msg.includes("placeholder mismatch for greeting")),
    `expected placeholder mismatch error, got: ${issues.join("; ")}`,
  );
  assert.ok(
    issues.some((msg) => msg.includes("placeholder mismatch for nativeOnMacos.menu.copy")),
    `expected macOS override placeholder mismatch error, got: ${issues.join("; ")}`,
  );
  assert.ok(
    issues.some((msg) => msg.includes("nativeOnMacos.menu.unknown")),
    `expected unknown macOS override key error, got: ${issues.join("; ")}`,
  );
});

test("download error copy distinguishes interrupted downloads from mismatched remote files and avoids speech-only modelStore wording", () => {
  const localesDir = new URL("../src/i18n/locales/", import.meta.url);
  const read = (code: string) =>
    JSON.parse(readFileSync(new URL(`${code}.json`, localesDir), "utf8")) as {
      errors: Record<string, string>;
      dictation: { capsule: { errors: Record<string, string> } };
    };

  const en = read("en");
  const zhCN = read("zh-CN");
  const zhTW = read("zh-TW");

  assert.equal(en.errors.modelStore.toLowerCase().includes("speech"), false);
  assert.equal(en.dictation.capsule.errors.modelStore.toLowerCase().includes("speech"), false);
  assert.equal(zhCN.errors.modelStore.includes("\u8bed\u97f3"), false);
  assert.equal(zhCN.dictation.capsule.errors.modelStore.includes("\u8bed\u97f3"), false);
  assert.equal(zhTW.errors.modelStore.includes("\u8a9e\u97f3"), false);
  assert.equal(zhTW.dictation.capsule.errors.modelStore.includes("\u8a9e\u97f3"), false);

  assert.equal(en.errors.checksumMismatch.toLowerCase().includes("update"), true);
  assert.equal(en.dictation.capsule.errors.checksumMismatch.toLowerCase().includes("update"), true);
  assert.equal(zhCN.errors.checksumMismatch.includes("\u66f4\u65b0"), true);
  assert.equal(zhCN.dictation.capsule.errors.checksumMismatch.includes("\u66f4\u65b0"), true);
  assert.equal(zhTW.errors.checksumMismatch.includes("\u66f4\u65b0"), true);
  assert.equal(zhTW.dictation.capsule.errors.checksumMismatch.includes("\u66f4\u65b0"), true);

  assert.equal(en.errors.network.toLowerCase().includes("interrupted"), true);
  assert.equal(en.errors.network.toLowerCase().includes("try again"), true);
  assert.equal(en.dictation.capsule.errors.network.toLowerCase().includes("retry"), true);
  assert.equal(zhCN.errors.network.includes("\u4e2d\u65ad"), true);
  assert.equal(zhCN.errors.network.includes("\u91cd\u8bd5"), true);
  assert.equal(zhCN.dictation.capsule.errors.network.includes("\u91cd\u8bd5"), true);
  assert.equal(zhTW.errors.network.includes("\u4e2d\u65b7"), true);
  assert.equal(zhTW.errors.network.includes("\u91cd\u8a66"), true);
  assert.equal(zhTW.dictation.capsule.errors.network.includes("\u91cd\u8a66"), true);
});
