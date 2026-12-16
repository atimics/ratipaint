const base = "https://openrouter.ai/api/v1";
const channelName = state => "ratipaint-openrouter-" + state;
const token = bytes => btoa(String.fromCharCode(...bytes))
  .replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const random = () => token(crypto.getRandomValues(new Uint8Array(32)));
const catalog = new Map();
let key, login, active;

export function connected() {
  return Boolean(key);
}

export function disconnect() {
  key = undefined;
  login?.abort();
  active?.abort();
}

export function handleCallback() {
  const url = new URL(window.location.href);
  const params = url.searchParams;
  if (!params.has("rp_auth") && !params.has("code") && !params.has("error")) return false;
  window.history.replaceState(null, "", url.pathname);
  const state = params.get("state") ?? params.get("rp_auth");
  if (!/^[a-zA-Z0-9_-]{43}$/.test(state) || !globalThis.BroadcastChannel) return true;
  const code = params.get("code");
  const channel = new BroadcastChannel(channelName(state));
  const valid = !params.has("error") && params.get("state") === state &&
    (!params.has("rp_auth") || params.get("rp_auth") === state) &&
    params.getAll("code").length === 1 && code.length <= 2048;
  channel.postMessage({ state, code: valid ? code : null });
  channel.close();
  return true;
}

async function request(path, { body, auth, signal } = {}) {
  const headers = {};
  if (body) headers["Content-Type"] = "application/json";
  if (auth) headers.Authorization = "Bearer " + auth;
  const response = await fetch(base + path, {
    method: body ? "POST" : "GET", headers, signal,
    body: body ? JSON.stringify(body) : undefined,
    cache: "no-store", credentials: "omit", redirect: "error", referrerPolicy: "no-referrer",
  });
  if (!response.ok) {
    if (auth && response.status === 401 && key === auth) key = undefined;
    const errors = {
      400: "Check the model and input.",
      401: "Connect to OpenRouter again.",
      402: "Check your credits and key limit.",
      403: "Request denied by the provider.",
      429: "Rate limit reached. Try later.",
    };
    throw new Error("OpenRouter " + response.status + ". " + (errors[response.status] ?? "Request failed."));
  }
  if (Number(response.headers.get("content-length")) > 48 * 1024 * 1024)
    throw new Error("OpenRouter response is too large.");
  const data = await response.json().catch(() => null);
  if (!data || data.error) throw new Error("OpenRouter returned an invalid response.");
  return data;
}

export async function connect() {
  if (login || key) throw new Error("Already connecting or connected.");
  if (!globalThis.crypto?.subtle || !globalThis.BroadcastChannel)
    throw new Error("Use a secure browser tab to connect.");
  const callback = new URL(window.location.href);
  callback.search = callback.hash = "";
  const state = random();
  const verifier = random();
  callback.searchParams.set("rp_auth", state);
  const child = window.open("about:blank", "_blank");
  if (!child) throw new Error("Allow a new tab for OpenRouter and try again.");
  child.opener = null;
  const channel = new BroadcastChannel(channelName(state));
  const controller = new AbortController();
  login = controller;
  const timer = setTimeout(() => controller.abort(), 600_000);
  try {
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
    const url = new URL("https://openrouter.ai/auth");
    url.search = new URLSearchParams({
      callback_url: callback.href, state, code_challenge_method: "S256",
      code_challenge: token(new Uint8Array(digest)), key_label: "RatiPaint",
      limit: "1", expiration: "1-day",
    });
    const code = await new Promise((resolve, reject) => {
      const canceled = () => reject(new Error("OpenRouter sign-in canceled or expired."));
      if (controller.signal.aborted) return canceled();
      controller.signal.addEventListener("abort", canceled, { once: true });
      channel.onmessage = event => {
        if (event.origin !== callback.origin || event.data?.state !== state) return;
        const value = event.data.code;
        if (typeof value !== "string" || !value || value.length > 2048) return canceled();
        resolve(value);
      };
      child.location.replace(url.href);
    });
    channel.close();
    const data = await request("/auth/keys", {
      body: { code, code_verifier: verifier, code_challenge_method: "S256" },
      signal: controller.signal,
    });
    controller.signal.throwIfAborted();
    if (typeof data.key !== "string" || !data.key.trim()) throw new Error("No key received.");
    key = data.key;
  } finally {
    login = undefined;
    clearTimeout(timer);
    channel.close();
    child.close();
  }
}

export async function models() {
  const { data } = await request("/images/models");
  if (!Array.isArray(data)) throw new Error("Image model list unavailable.");
  catalog.clear();
  for (const model of data) {
    const { id, name, architecture, supported_parameters: params } = model;
    if (typeof id !== "string" || !/^[\w-]+\/[\w.:-]+$/.test(id) || /vector|svg/i.test(id)) continue;
    if (!architecture?.input_modalities?.includes("text") ||
        !architecture?.output_modalities?.includes("image")) continue;
    const references = params?.input_references;
    const generate = !(references?.min > 0);
    const edit = references?.max >= 1 && !(references.min > 1);
    if (!generate && !edit) continue;
    const label = typeof name === "string" && name ? name : id;
    const free = id.endsWith(":free");
    catalog.set(id, { id, name: free ? label + " (free)" : label, generate, edit, references, free });
  }
  if (!catalog.size) throw new Error("No compatible OpenRouter image models found.");
  return [...catalog.values()].sort((a, b) => b.free - a.free || a.name.localeCompare(b.name))
    .map(({ id, name, generate, edit }) => ({ id, name, generate, edit }));
}

export async function pricing(id) {
  if (!catalog.has(id)) throw new Error("Choose an image model.");
  if (catalog.get(id).free) return "Free variant · rate limits apply";
  const { endpoints } = await request("/images/models/" + id + "/endpoints");
  const rates = endpoints?.flatMap(e => e.pricing ?? []) ?? [];
  for (const unit of ["image", "megapixel", "token"]) {
    const prices = rates.filter(r => r.billable === "output_image" && r.unit === unit)
      .map(r => r.cost_usd).filter(n => Number.isFinite(n) && n > 0);
    if (!prices.length) continue;
    const price = Math.min(...prices) * (unit === "token" ? 1e6 : 1);
    const amount = Number(price.toPrecision(5));
    const per = unit === "token" ? "1M output tokens" : "output " + unit;
    return "From $" + amount + "/" + per + " · total varies";
  }
  return "Variable pricing · check OpenRouter";
}

function reference({ width, height, rgba }, limits) {
  const pixels = width * height;
  if (![width, height].every(n => Number.isInteger(n) && n > 0 && n <= 8192) ||
      pixels > Math.min(limits.max_pixels ?? Infinity, 16777216) ||
      Math.min(width, height) < (limits.min_edge ?? 1) ||
      !ArrayBuffer.isView(rgba) || rgba.BYTES_PER_ELEMENT !== 1 || rgba.length !== 4 * pixels)
    throw new Error("Layer size unsupported. Resize the image first.");
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Cannot encode the active layer.");
  const data = new Uint8ClampedArray(rgba);
  for (let i = 3; i < data.length; i += 4) if (data[i] === 0) data.fill(0, i - 3, i);
  ctx.putImageData(new ImageData(data, width, height), 0, 0);
  const url = canvas.toDataURL("image/png");
  if (!url.startsWith("data:image/png;base64,") || url.length > 22_369_646)
    throw new Error("Resize the layer to a smaller PNG.");
  return { type: "image_url", image_url: { url } };
}

export async function generate({ model, prompt, image, signal }) {
  if (!key) throw new Error("Connect to OpenRouter first.");
  if (active) throw new Error("Another image request is running.");
  if (typeof prompt !== "string" || !prompt.trim()) throw new Error("Enter a prompt.");
  const selected = catalog.get(model);
  if (!selected?.[image ? "edit" : "generate"]) throw new Error("Choose a compatible model.");
  const controller = new AbortController();
  const cancel = () => controller.abort();
  signal?.throwIfAborted();
  signal?.addEventListener("abort", cancel, { once: true });
  active = controller;
  try {
    const body = { model, prompt: prompt.trim(), n: 1, response_format: "b64_json" };
    if (image) body.input_references = [reference(image, selected.references)];
    const result = await request("/images", { body, auth: key, signal: controller.signal });
    controller.signal.throwIfAborted();
    const output = result.data?.[0];
    const encoded = output?.b64_json;
    if (typeof encoded !== "string" || !encoded || encoded.length > 44_739_244 ||
        (output.media_type && !/^image\/(png|jpeg|webp)$/.test(output.media_type)))
      throw new Error("No supported image returned. Check OpenRouter activity before retrying.");
    const bytes = Uint8Array.fromBase64
      ? Uint8Array.fromBase64(encoded)
      : Uint8Array.from(atob(encoded), c => c.charCodeAt(0));
    const cost = result.usage?.cost;
    return { bytes, cost: Number.isFinite(cost) ? cost : null };
  } finally {
    signal?.removeEventListener("abort", cancel);
    active = undefined;
  }
}
