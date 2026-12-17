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

test("worker modules initialize and reject malformed image tensors", async t => {
  const messages = [];
  globalThis.self = {};
  globalThis.postMessage = value => messages.push(value);
  t.after(() => {
    delete globalThis.self;
    delete globalThis.postMessage;
  });
  await import("../web/generate.mjs");
  assert.equal(typeof self.onmessage, "function");
  await import("../web/local.mjs");
  for (const task of ["cutout","heal","upscale"]) {
    await self.onmessage({data:{task,width:320,height:320,pixels:new Uint8Array(8)}});
    assert.match(messages.pop().error, /Unsupported image size/);
  }
});

test("only a threaded generation schedules a cleanup window on the following run", async t => {
  const ai = await import("../web/ai.mjs");
  const jobs = [];
  const original = globalThis.Worker;
  t.after(() => {
    if (original === undefined) delete globalThis.Worker;
    else globalThis.Worker = original;
  });
  globalThis.Worker = class {
    postMessage(data) {
      jobs.push(data);
      this.onmessage({data:{status:"Running",threadedGeneration:jobs.length === 1}});
      this.onmessage({data:{pixels:new Uint8Array(4)}});
    }
    terminate() {}
  };
  t.mock.method(Date, "now", () => 5000);
  for (let i=0; i<3; i++) {
    await ai.run("generate", 1, 1, new Uint8Array(), "test", "");
    assert.equal(ai.take().length, 4);
  }
  assert.deepEqual(jobs.map(j => j.cpuReleasedAt), [0, 7000, 7000]);
});
