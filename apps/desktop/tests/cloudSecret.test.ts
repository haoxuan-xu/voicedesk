import assert from "node:assert/strict";
import { test } from "node:test";
import {
  canSubmitCloudSecret,
  hasSavedSecret,
  openCloudSecretEditor,
  removeCloudSecret,
  submitCloudSecret,
  updateCloudSecretDraft,
  type CloudSecretApi,
} from "../src/lib/cloudSecret.ts";
import type { LlmModel, Model } from "../src/services/dictation.ts";

function makeCloudModel(overrides: Partial<Model> = {}): Model {
  return {
    id: "cloud-a",
    name: "Cloud Model A",
    engine: "cloud-engine",
    providedBySystem: false,
    runsInCloud: true,
    secretKey: "cloud-a.api_key",
    group: null,
    sizeBytes: 0,
    languages: ["en", "zh"],
    languageMixing: { kind: "mixed", maxLanguages: null },
    supportsHotwords: true,
    state: "needsSecret",
    downloadedBytes: 0,
    ...overrides,
  };
}

test("opens a blank editor for add and replace without ever echoing a stored secret", () => {
  const needsSecret = makeCloudModel({ state: "needsSecret" });
  const saved = makeCloudModel({ state: "installed" });
  const local = makeCloudModel({ runsInCloud: false, secretKey: null, state: "installed" });
  const missingKey = makeCloudModel({ secretKey: null });

  assert.equal(hasSavedSecret(needsSecret), false);
  assert.equal(hasSavedSecret(saved), true);
  assert.equal(hasSavedSecret(local), false);

  const addEditor = openCloudSecretEditor(needsSecret);
  assert.ok(addEditor);
  assert.equal(addEditor.mode, "add");
  assert.equal(addEditor.draft, "");
  assert.equal(canSubmitCloudSecret(addEditor), false);

  const replaceEditor = openCloudSecretEditor(saved);
  assert.ok(replaceEditor);
  assert.equal(replaceEditor.mode, "replace");
  assert.equal(replaceEditor.draft, "");
  assert.equal(canSubmitCloudSecret(replaceEditor), false);

  assert.equal(openCloudSecretEditor(local), null);
  assert.equal(openCloudSecretEditor(missingKey), null);
});

test("submitting trims and stores the secret, refreshes models, and clears the editor", async () => {
  const calls: string[] = [];
  const stored = new Map<string, string>();
  const api: Pick<CloudSecretApi, "setCloudSecret" | "refreshModels"> = {
    async setCloudSecret(key, secret) {
      calls.push(`set:${key}`);
      stored.set(key, secret);
    },
    async refreshModels() {
      calls.push("refresh");
    },
  };

  const model = makeCloudModel({ state: "needsSecret" });
  const opened = openCloudSecretEditor(model);
  assert.ok(opened);

  const whitespaceOnly = updateCloudSecretDraft(opened, "   \t\n ");
  assert.equal(canSubmitCloudSecret(whitespaceOnly), false);
  const skipped = await submitCloudSecret(whitespaceOnly, api);
  assert.equal(skipped.saved, false);
  assert.deepEqual(calls, []);

  const typed = updateCloudSecretDraft(opened, "  sk-test-secret-value  ");
  assert.equal(canSubmitCloudSecret(typed), true);
  const result = await submitCloudSecret(typed, api);
  assert.equal(result.saved, true);
  assert.equal(result.nextEditor, null);
  assert.equal(stored.get("cloud-a.api_key"), "sk-test-secret-value");
  assert.deepEqual(calls, ["set:cloud-a.api_key", "refresh"]);

  const reopened = openCloudSecretEditor(makeCloudModel({ state: "installed" }));
  assert.ok(reopened);
  assert.equal(reopened.mode, "replace");
  assert.equal(reopened.draft, "");
});

test("propagates backend errors when saving a secret is rejected", async () => {
  const refreshed: boolean[] = [];
  const backendProblem = { reason: "secretStore", permission: null };
  const api: Pick<CloudSecretApi, "setCloudSecret" | "refreshModels"> = {
    async setCloudSecret() {
      throw backendProblem;
    },
    async refreshModels() {
      refreshed.push(true);
    },
  };

  const opened = openCloudSecretEditor(makeCloudModel());
  assert.ok(opened);
  const typed = updateCloudSecretDraft(opened, "sk-rejected");

  await assert.rejects(() => submitCloudSecret(typed, api), {
    reason: "secretStore",
    permission: null,
  });
  assert.deepEqual(refreshed, []);
});

test("deleting a cloud secret calls deleteCloudSecret and refreshes models without restarting dictation", async () => {
  const model = makeCloudModel({ state: "installed" });

  const calls: string[] = [];
  const removed = await removeCloudSecret(model, {
    async deleteCloudSecret(key) {
      calls.push(`delete:${key}`);
      return true;
    },
    async refreshModels() {
      calls.push("refresh");
    },
  });
  assert.equal(removed, true);
  assert.deepEqual(calls, ["delete:cloud-a.api_key", "refresh"]);

  const failedCalls: string[] = [];
  await assert.rejects(
    () =>
      removeCloudSecret(model, {
        async deleteCloudSecret() {
          throw { reason: "secretStore", permission: null };
        },
        async refreshModels() {
          failedCalls.push("refresh");
        },
      }),
    { reason: "secretStore", permission: null },
  );
  assert.deepEqual(failedCalls, []);

  const localCalls: string[] = [];
  const removedLocal = await removeCloudSecret(
    makeCloudModel({ runsInCloud: false, secretKey: null }),
    {
      async deleteCloudSecret() {
        localCalls.push("delete");
        return true;
      },
      async refreshModels() {
        localCalls.push("refresh");
      },
    },
  );
  assert.equal(removedLocal, false);
  assert.deepEqual(localCalls, []);
});

test("reuses the same secret editor and delete flow for cloud language models", async () => {
  const makeCloudLlm = (overrides: Partial<LlmModel> = {}): LlmModel => ({
    id: "cloud-llm-a",
    name: "Cloud LLM A",
    customName: null,
    engine: "cloud-llm",
    providedBySystem: false,
    runsInCloud: true,
    custom: false,
    presetId: null,
    endpoint: null,
    remoteModel: null,
    secretKey: "cloud_llm.api_key",
    hasSecret: Boolean(overrides.available),
    isLocalService: false,
    sizeBytes: 0,
    files: [],
    state: overrides.available ? "installed" : "needsSecret",
    downloadedBytes: 0,
    license: null,
    capabilities: ["correct", "translate"],
    recommendedFor: [],
    available: false,
    unavailableReason: "secretMissing",
    ...overrides,
  });

  const needsSecret = makeCloudLlm({ available: false });
  const ready = makeCloudLlm({ available: true, unavailableReason: null });
  const systemLlm = makeCloudLlm({
    providedBySystem: true,
    runsInCloud: false,
    secretKey: null,
    available: true,
    unavailableReason: null,
  });

  assert.equal(hasSavedSecret(needsSecret), false);
  assert.equal(hasSavedSecret(ready), true);
  assert.equal(hasSavedSecret(systemLlm), false);
  assert.equal(openCloudSecretEditor(systemLlm), null);

  const addEditor = openCloudSecretEditor(needsSecret);
  assert.ok(addEditor);
  assert.equal(addEditor.mode, "add");
  assert.equal(addEditor.draft, "");

  const replaceEditor = openCloudSecretEditor(ready);
  assert.ok(replaceEditor);
  assert.equal(replaceEditor.mode, "replace");
  assert.equal(replaceEditor.draft, "");

  const calls: string[] = [];
  const typed = updateCloudSecretDraft(addEditor, "  sk-llm-secret  ");
  const saved = await submitCloudSecret(typed, {
    async setCloudSecret(key, secret) {
      calls.push(`set:${key}:${secret}`);
    },
    async refreshModels() {
      calls.push("refresh");
    },
  });
  assert.equal(saved.saved, true);
  assert.equal(saved.nextEditor, null);
  assert.deepEqual(calls, ["set:cloud_llm.api_key:sk-llm-secret", "refresh"]);

  const removed = await removeCloudSecret(ready, {
    async deleteCloudSecret(key) {
      calls.push(`delete:${key}`);
      return true;
    },
    async refreshModels() {
      calls.push("refresh");
    },
  });
  assert.equal(removed, true);
  assert.deepEqual(calls, [
    "set:cloud_llm.api_key:sk-llm-secret",
    "refresh",
    "delete:cloud_llm.api_key",
    "refresh",
  ]);
});
