import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { partition } from "../web/stages.mjs";
import worker from "../web/worker.mjs";

test("serve the stage loader only under a versioned path", async (t) => {
  t.mock.method(globalThis, "fetch", () => new Response("ok"));
  for (const [path, code] of [
    ["/stages.mjs", 404],
    ["/0123456789abcdef/stages.mjs", 200],
  ]) {
    const response = await worker.fetch(new Request("https://paint.rati.chat" + path));
    assert.equal(response.status, code);
  }
});

test("reject truncated and unexpected ONNX graphs before allocating weights", () => {
  for (const data of [
    [58, 3, 10],
    [58, 0],
    [58, 1, 255],
    [58, 3, 10, 1, 1],
  ]) {
    assert.throws(() => partition(Uint8Array.from(data)), /Unsupported diffusion model layout/);
  }
});

if (process.env.RATIPAINT_UNET)
  test("all pinned UNet weights fit the stage budget", () => {
    const data = readFileSync(process.env.RATIPAINT_UNET);
    assert.equal(
      createHash("sha256").update(data).digest("hex"),
      "7c9a3d95a680e075dc3a968d9487612134cc61b98480aac075308ec754b5fe97",
    );
    const stages = partition(data);
    assert.equal(stages.length, 14);
    const ranges = new Set();
    for (const { graph, bytes, ranges: parts } of stages) {
      assert.ok(graph.length < 65536 && bytes < 49 * 1024 * 1024);
      for (const { offset, length, start } of parts) {
        assert.ok(start + length <= bytes && start % 64 === 0);
        assert.ok(offset + length <= 269300480);
        ranges.add(offset);
      }
    }
    assert.equal(ranges.size, 423);
  });
