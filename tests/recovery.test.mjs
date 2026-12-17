import assert from "node:assert/strict";
import { test } from "node:test";
import { stage, protect } from "../web/recovery.mjs";
import worker from "../web/worker.mjs";

test("recovery module is available on the custom domain", async t => {
  t.mock.method(globalThis, "fetch", () => new Response("ok"));
  const r = await worker.fetch(new Request("https://paint.rati.chat/123456789abcdef0/recovery.mjs"));
  assert.equal(r.status, 200);
  assert.match(r.headers.get("Content-Type"), /^text\/javascript/);
});

test("interrupted protection frees the document and never publishes a partial snapshot", async () => {
  let released = 0;
  const project = {
    stripe: () => assert.fail("canceled snapshot should not encode any pixels"),
    free: () => released++,
  };
  const current = { abort: new AbortController() };
  current.abort.abort();
  stage(project, "", 200, true);
  await protect(current);
  assert.equal(current.recovery, undefined);
  assert.equal(released, 1);
});

test("storage errors stop AI on unsaved edits but allow a saved project", async () => {
  let released = 0;
  const project = {
    stripe: () => Uint8Array.of(1, 2),
    free: () => released++,
  };
  const current = { abort: new AbortController() };
  stage(project, "", 200, true);
  await assert.rejects(protect(current), /Save project first/);
  stage(project, "test.rpaint", 200, false);
  await protect(current);
  assert.equal(current.recovery, undefined);
  assert.equal(released, 2);
});
