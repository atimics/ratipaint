import { test } from "node:test";
import assert from "node:assert/strict";
import worker from "../web/worker.mjs";
import { threads } from "../web/cache.mjs";

test("custom domain isolates both the editor and model workers", async t => {
  t.mock.method(globalThis, "fetch", () => new Response("ok"));
  for (const path of ["/", "/0123456789abcdef/local.mjs", "/0123456789abcdef/generate.mjs"]) {
    const r = await worker.fetch(new Request("https://paint.rati.chat" + path));
    assert.equal(r.status, 200);
    assert.equal(r.headers.get("Cross-Origin-Opener-Policy"), "same-origin");
    assert.equal(r.headers.get("Cross-Origin-Embedder-Policy"), "require-corp");
  }
});

test("inference stays single threaded without isolation or nested workers", t => {
  const previous = Object.getOwnPropertyDescriptors(globalThis);
  const set = (key, value) => Object.defineProperty(globalThis, key, { configurable: true, value });
  t.after(() => {
    for (const key of ["navigator", "crossOriginIsolated", "Worker"]) {
      if (previous[key]) Object.defineProperty(globalThis, key, previous[key]);
      else delete globalThis[key];
    }
  });
  set("navigator", { hardwareConcurrency: 16 });
  set("Worker", class {});
  set("crossOriginIsolated", false);
  assert.equal(threads(), 1);
  set("crossOriginIsolated", true);
  assert.equal(threads(), 4);
  set("navigator", { hardwareConcurrency: 4 });
  assert.equal(threads(), 2);
  set("Worker", undefined);
  assert.equal(threads(), 1);
});
