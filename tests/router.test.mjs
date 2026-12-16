import { test, beforeEach, afterEach } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import * as router from "../web/router.mjs";

const origin = "https://paint.example";
const home = origin + "/ratipaint/";
const api = "https://openrouter.ai/api/v1";
const channels = new Set();
const calls = [];
let child, auth, reply;
const real = { fetch: globalThis.fetch, BroadcastChannel: globalThis.BroadcastChannel };

beforeEach(() => {
  calls.length = 0;
  auth = Promise.withResolvers();
  child = {
    location: { replace: target => auth.resolve(new URL(target)) },
    close() { this.closed = true; },
  };
  globalThis.window = {
    location: { href: home + "?example=afterglow#keep" },
    history: { replaceState(_state, _unused, url) { window.location.href = new URL(url, home).href; } },
    open(url, target) {
      assert.equal(url, "about:blank");
      assert.equal(target, "_blank");
      return child;
    },
  };
  globalThis.BroadcastChannel = class {
    constructor(name) { this.name = name; channels.add(this); }
    close() { channels.delete(this); }
    postMessage(data) {
      for (const ch of channels) {
        if (ch !== this && ch.name === this.name) ch.onmessage?.({ data, origin });
      }
    }
  };
  reply = () => Response.json({ key: "test-only" });
  globalThis.fetch = async (url, options) => {
    assert.ok(url.startsWith(api + "/"));
    assert.equal(options.credentials, "omit");
    assert.equal(options.referrerPolicy, "no-referrer");
    assert.equal(options.redirect, "error");
    assert.equal(options.cache, "no-store");
    calls.push({ url, ...options, json: options.body && JSON.parse(options.body) });
    return reply();
  };
});

afterEach(() => {
  router.disconnect();
  assert.equal(channels.size, 0);
  Object.assign(globalThis, real);
  delete globalThis.window;
  delete globalThis.document;
  delete globalThis.ImageData;
});

async function login() {
  const ready = router.connect();
  assert.equal(child.opener, null);
  const { origin: provider, pathname, searchParams: query } = await auth.promise;
  assert.equal(provider + pathname, "https://openrouter.ai/auth");
  const callback = new URL(query.get("callback_url"));
  assert.equal(callback.origin + callback.pathname, home);
  assert.equal(callback.searchParams.has("example"), false);
  assert.equal(callback.hash, "");
  assert.equal(query.get("code_challenge_method"), "S256");
  assert.equal(query.get("limit"), "1");
  assert.equal(query.get("expiration"), "1-day");
  const state = query.get("state");
  assert.match(state, /^[\w-]{43}$/);
  assert.equal(callback.searchParams.get("rp_auth"), state);
  const [channel] = channels;
  channel.onmessage({ origin: "https://wrong.example", data: { state, code: "bad" } });
  channel.onmessage({ origin, data: { state: "wrong", code: "bad" } });
  await Promise.resolve();
  assert.equal(calls.length, 0);
  callback.searchParams.set("state", state);
  callback.searchParams.set("code", "one-use");
  window.location.href = callback.href;
  assert.equal(router.handleCallback(), true);
  assert.equal(window.location.href, home);
  await ready;
  assert.equal(router.connected(), true);
  assert.equal(child.closed, true);
  const exchange = calls[0];
  assert.equal(exchange.url, api + "/auth/keys");
  assert.equal(exchange.json.code, "one-use");
  assert.equal(exchange.json.code_challenge_method, "S256");
  const verifier = exchange.json.code_verifier;
  assert.match(verifier, /^[\w-]{43}$/);
  assert.ok(!query.toString().includes(verifier));
  assert.equal(createHash("sha256").update(verifier).digest("base64url"), query.get("code_challenge"));
}

const model = (id, min, max) => ({
  id, name: id,
  architecture: { input_modalities: ["image", "text"], output_modalities: ["image"] },
  supported_parameters: { input_references: { min, max } },
});

async function catalog() {
  reply = () => Response.json({ data: [
    model("demo/normal", 0, 1), model("demo/edit", 1, 2),
    model("demo/text:free", 0, 0), model("demo/vector", 0, 0),
    model("demo/too-many", 2, 4), model("../invalid", 0, 0),
  ] });
  const list = await router.models();
  assert.equal(calls.at(-1).url, api + "/images/models");
  assert.equal(calls.at(-1).headers.Authorization, undefined);
  return list;
}

test("idle editor makes no requests, blocked tab and canceled sign-in fail closed", async () => {
  assert.equal(router.handleCallback(), false);
  assert.equal(router.connected(), false);
  await assert.rejects(router.generate({}), /Connect/);
  const pending = router.connect();
  router.disconnect();
  await assert.rejects(pending, /canceled/);
  window.open = () => null;
  await assert.rejects(router.connect(), /Allow a new tab/);
  assert.equal(calls.length, 0);
});

test("same-origin S256 callback never exposes the verifier or saves the key", async () => {
  await login();
  router.disconnect();
  assert.equal(router.connected(), false);
  assert.equal(calls.length, 1);
});

test("denied, missing and mismatched state never trigger exchange", async () => {
  const pending = router.connect();
  const target = await auth.promise;
  window.location.href = target.searchParams.get("callback_url") + "&code=fake";
  assert.equal(router.handleCallback(), true);
  await assert.rejects(pending, /canceled/);
  assert.equal(window.location.href, home);
  assert.equal(calls.length, 0);
});

test("catalog filters by task and shows per-unit pricing from advertised rates", async () => {
  const list = await catalog();
  assert.deepEqual(list.map(m => [m.id, m.generate, m.edit]), [
    ["demo/text:free", true, false], ["demo/edit", false, true], ["demo/normal", true, true],
  ]);
  assert.match(await router.pricing("demo/text:free"), /Free variant/);
  reply = () => Response.json({ endpoints: [{ pricing: [
    { billable: "input_image", unit: "image", cost_usd: 0.01 },
    { billable: "output_image", unit: "image", cost_usd: 0.04 },
  ] }] });
  assert.match(await router.pricing("demo/normal"), /\$0\.04\/output image/);
  assert.equal(calls.at(-1).url, api + "/images/models/demo/normal/endpoints");
});

test("only an explicit edit sends pixels, and transparent RGB is removed", async () => {
  await login();
  await catalog();
  const prompt = "A sunlit window";
  const image = { width: 1, height: 1, rgba: new Uint8Array([11, 22, 33, 0]) };
  await assert.rejects(router.generate({ model: "demo/edit", prompt }), /compatible/);
  await assert.rejects(router.generate({ model: "demo/text:free", prompt, image }), /compatible/);
  assert.equal(calls.length, 2);
  const png = "iVBORw0KGgo=";
  reply = () => Response.json({ data: [{ b64_json: png, media_type: "image/png" }], usage: { cost: 0.04 } });
  const result = await router.generate({ model: "demo/normal", prompt });
  assert.equal(result.cost, 0.04);
  assert.equal(Buffer.from(result.bytes).toString("base64"), png);
  assert.equal(calls.at(-1).url, api + "/images");
  assert.equal(calls.at(-1).headers.Authorization, "Bearer test-only");
  assert.deepEqual(calls.at(-1).json, { model: "demo/normal", prompt, n: 1, response_format: "b64_json" });
  globalThis.ImageData = class { constructor(data) { assert.deepEqual([...data], [0,0,0,0]); } };
  const url = "data:image/png;base64," + png;
  globalThis.document = { createElement: () => ({
    getContext: () => ({ putImageData() {} }), toDataURL: () => url,
  }) };
  await router.generate({ model: "demo/edit", prompt, image });
  assert.equal(calls.at(-1).json.input_references[0].image_url.url, url);
  assert.equal(image.rgba[0], 11);
});

test("no retries, URL fetches, or secrets in provider errors", async () => {
  await login();
  await catalog();
  const input = { model: "demo/normal", prompt: "A lighthouse" };
  reply = () => Response.json({ data: [{ url: "https://bad.example" }] });
  await assert.rejects(router.generate(input), /No supported image/);
  reply = () => Response.json({ error: { message: "test-only" } }, { status: 401 });
  await assert.rejects(router.generate(input), /^Error: OpenRouter 401\. Connect to OpenRouter again\.$/);
  assert.equal(router.connected(), false);
  assert.equal(calls.length, 4);
});
