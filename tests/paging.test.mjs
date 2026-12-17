import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { pagedAsset } from "../web/cache.mjs";

const block = 8 << 20;
const path = "/__ratipaint_ai/test";
const digest = bytes => createHash("sha256").update(bytes).digest();

function fixture(t) {
  const input = new Uint8Array(block + 3).fill(8);
  input.set([1, 2, 3, 4, 5], block - 2);
  const root = digest(Buffer.concat([digest(input.subarray(0, block)), digest(input.subarray(block))]));
  const parts = new Map();
  const cache = {
    async put(key, response) {
      const data = new Uint8Array(await response.arrayBuffer());
      assert.ok(data.length <= block);
      parts.set(key, { data, headers: response.headers });
    },
    match: key => parts.has(key) ? new Response(parts.get(key).data, parts.get(key)) : undefined,
    delete: key => parts.delete(key),
  };
  const previous = globalThis.caches;
  globalThis.caches = { open: async () => cache };
  t.after(() => {
    if (previous === undefined) delete globalThis.caches;
    else globalThis.caches = previous;
  });
  const network = t.mock.method(globalThis, "fetch", () => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(input.subarray(0, 3));
      controller.enqueue(input.subarray(3));
      controller.close();
    },
  })));
  const load = () => pagedAsset("test", "/test", "blocks:" + root.toString("hex"), input.length);
  return { load, network, parts, input };
}

test("download once and read out-of-order ranges across pages", async t => {
  const { load, network, parts } = fixture(t);
  for (let i = 0; i < 2; i++) {
    const read = await load();
    const out = new Uint8Array(6);
    await read([{ offset: block + 2, length: 1, start: 5 }, { offset: block - 2, length: 5, start: 0 }], out);
    assert.deepEqual([...out], [1, 2, 3, 4, 5, 5]);
    await assert.rejects(read([{ offset: block + 3, length: 1, start: 0 }], out), /range/);
  }
  assert.equal(parts.size, 3);
  assert.equal(network.mock.callCount(), 1);
});

test("migrate a cached original without downloading and reject later tampering", async t => {
  const { load, network, parts, input } = fixture(t);
  parts.set(path, { data: input });
  const read = await load();
  assert.equal(network.mock.callCount(), 0);
  parts.get(path + "/page-1").data[2] ^= 1;
  const out = new Uint8Array(1);
  await assert.rejects(read([{ offset: block, length: 1, start: 0 }], out), /verification/);
  assert.equal(out[0], 0);
  assert.equal(parts.has(path), false);
  await load();
  assert.equal(network.mock.callCount(), 1);
});

test("untrusted downloads never commit the page index", async t => {
  const { load, parts, input } = fixture(t);
  input[block] ^= 1;
  await assert.rejects(load(), /verification/);
  assert.equal(parts.has(path), false);
  input[block] ^= 1;
  await load();
  assert.equal(parts.has(path), true);
});
