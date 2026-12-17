export function threads() {
  if (!globalThis.crossOriginIsolated || typeof SharedArrayBuffer === "undefined" || typeof Worker === "undefined") return 1;
  const cores = navigator.hardwareConcurrency || 2;
  return Math.max(1, Math.min(4, Math.floor(cores / 2)));
}

const partSize = 64 * 1024 * 1024;

async function read(response, bytes) {
  if (!response?.ok || !response.body) return null;
  const size = bytes.length;
  let reader, scratch;
  try {
    reader = response.body.getReader({ mode: "byob" });
    scratch = new Uint8Array(Math.min(size, 1024 * 1024));
  } catch {
    reader = response.body.getReader();
  }
  let offset = 0;
  for (;;) {
    const { done, value } = await reader.read(scratch);
    if (done) break;
    if (value.byteLength > size - offset) {
      await reader.cancel();
      return null;
    }
    bytes.set(value, offset);
    offset += value.byteLength;
    if (scratch) scratch = new Uint8Array(value.buffer);
  }
  return offset === size;
}

async function verified(bytes, hash) {
  let input = bytes;
  if (hash.startsWith("blocks:")) {
    const block = 8 * 1024 * 1024;
    const digests = new Uint8Array(32 * Math.ceil(bytes.length / block));
    for (let i = 0; i < bytes.length; i += block) {
      const digest = await crypto.subtle.digest("SHA-256", bytes.subarray(i, i + block));
      digests.set(new Uint8Array(digest), 32 * (i / block));
    }
    input = digests;
    hash = hash.slice(7);
  }
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", input));
  const actual = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
  return actual === hash ? bytes : null;
}

export async function asset(key, url, sha256, size, downloading) {
  const path = "/__ratipaint_ai/" + key;
  let cache;
  try {
    cache = await caches.open("ratipaint-models-v1");
    const cached = await cache.match(path);
    if (cached) {
      const bytes = new Uint8Array(size);
      let complete = true;
      for (let i = 0; i < size; i += partSize) {
        const part = i === 0 ? cached : await cache.match(path + "/" + i);
        if (!await read(part, bytes.subarray(i, i + partSize))) {
          complete = false;
          break;
        }
      }
      const valid = complete && await verified(bytes, sha256);
      if (valid) return valid;
      await cache.delete(path);
    }
  } catch {
    cache = null;
  }
  downloading?.();
  const response = await fetch(url, {
    credentials: "omit",
    referrerPolicy: "no-referrer",
    cache: "no-store",
  });
  const bytes = new Uint8Array(size);
  if (!await read(response, bytes) || !await verified(bytes, sha256))
    throw new Error("Model file failed verification. Check your connection and retry.");
  if (cache) {
    try {
      for (let i = partSize; i < size; i += partSize)
        await cache.put(path + "/" + i, new Response(bytes.subarray(i, i + partSize)));
      await cache.put(path, new Response(bytes.subarray(0, partSize)));
    } catch {
      return bytes;
    }
  }
  return bytes;
}
