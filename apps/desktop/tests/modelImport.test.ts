import assert from "node:assert/strict";
import { test } from "node:test";
import { modelActionState, resolveModelImportFailure } from "../src/lib/models.ts";
import type { Model } from "../src/services/dictation.ts";

function makeModel(overrides: Partial<Model> & Pick<Model, "id">): Model {
  return {
    name: overrides.id,
    engine: "engine-a",
    providedBySystem: false,
    runsInCloud: false,
    secretKey: null,
    group: null,
    sizeBytes: 500_000_000,
    files: ["weights.bin"],
    languages: ["en"],
    localeMap: null,
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: false,
    state: "notInstalled",
    downloadedBytes: 0,
    ...overrides,
  };
}

test("modelActionState exposes importing state for local models only", () => {
  const local = makeModel({ id: "local-1", state: "notInstalled" });
  assert.deepEqual(modelActionState(local, null, undefined, true), { kind: "importing" });
  assert.deepEqual(modelActionState(local, null, undefined, false), { kind: "download" });

  const corrupted = makeModel({ id: "local-2", state: "corrupted" });
  assert.deepEqual(modelActionState(corrupted, null, undefined, false), { kind: "download" });
  assert.deepEqual(modelActionState(corrupted, null, undefined, true), { kind: "importing" });

  const system = makeModel({ id: "sys-1", providedBySystem: true, state: "installed" });
  assert.deepEqual(modelActionState(system, null, undefined, true), {
    kind: "use",
    canDelete: false,
  });
});

test("resolveModelImportFailure maps every backend import failure kind to specific copy", () => {
  const multiFile = { files: ["model.gguf", "mmproj.gguf"] };
  assert.deepEqual(resolveModelImportFailure({ reason: "notFound", permission: null }, multiFile), {
    key: "missingFiles",
    params: { files: "model.gguf, mmproj.gguf" },
  });
  assert.deepEqual(
    resolveModelImportFailure({ reason: "notFound", permission: null }, { files: [] }),
    { key: "notFound" },
  );
  assert.deepEqual(
    resolveModelImportFailure({ reason: "checksumMismatch", permission: null }, multiFile),
    { key: "checksumMismatch" },
  );
  assert.deepEqual(
    resolveModelImportFailure({ reason: "alreadyExists", permission: null }, multiFile),
    { key: "alreadyExists" },
  );
  assert.deepEqual(
    resolveModelImportFailure({ reason: "modelStore", permission: null }, multiFile),
    { key: "modelStore" },
  );
  assert.deepEqual(resolveModelImportFailure({ reason: "storage", permission: null }, multiFile), {
    key: "storage",
  });
  assert.deepEqual(
    resolveModelImportFailure({ reason: "unsupported", permission: null }, multiFile),
    { key: "unsupported" },
  );
  assert.equal(resolveModelImportFailure({ reason: "network", permission: null }, multiFile), null);
  assert.equal(resolveModelImportFailure(new Error("boom"), multiFile), null);
});
