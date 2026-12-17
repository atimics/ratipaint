import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { asset } from "../web/cache.mjs";

const digest = data => createHash("sha256").update(data).digest();

test("verify bounded model blocks from network and cache, including the last byte", async t => {
  const block = 8 * 1024 * 1024;
  const bytes = new Uint8Array(block + 1).fill(123);
  const root = digest(Buffer.concat([digest(bytes.subarray(0, block)), digest(bytes.subarray(block))]));
  const hash = "blocks:" + root.toString("hex");
  let cached;
  const store = {
    match: () => cached && new Response(cached),
    put: async (_, response) => { cached = new Uint8Array(await response.arrayBuffer()); },
    delete: () => { cached = undefined; }
  };
  const original = globalThis.caches;
  globalThis.caches = { open: async () => store };
  t.after(() => {
    if (original === undefined) delete globalThis.caches;
    else globalThis.caches = original;
  });
  const network = t.mock.method(globalThis, "fetch", () => new Response(bytes));
  const load = () => asset("test", "/test", hash, bytes.length);
  assert.ok(Buffer.from(await load()).equals(bytes));
  assert.ok(Buffer.from(await load()).equals(bytes));
  assert.equal(network.mock.callCount(), 1);
  cached[block] ^= 1;
  assert.ok(Buffer.from(await load()).equals(bytes));
  assert.equal(network.mock.callCount(), 2);
  cached[0] ^= 1;
  bytes[1] ^= 1;
  await assert.rejects(load(), /failed verification/);
  assert.equal(cached, undefined);
});

test("whole-file SHA-256 stays compatible and length checks reject partial files", async t => {
  const bytes = new Uint8Array([1, 2, 3]);
  const hash = digest(bytes).toString("hex");
  t.mock.method(globalThis, "fetch", () => new Response(bytes));
  assert.deepEqual(await asset("test", "/test", hash, 3), bytes);
  for (const n of [2, 4]) await assert.rejects(asset("test", "/test", hash, n), /failed verification/);
});

test("read streams without support for caller-provided buffers", async t => {
  const bytes = Uint8Array.of(1, 2, 3);
  t.mock.method(globalThis, "fetch", () => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(bytes.subarray(0, 2));
      controller.enqueue(bytes.subarray(2));
      controller.close();
    }
  })));
  assert.deepEqual(await asset("test", "/test", digest(bytes).toString("hex"), 3), bytes);
});
