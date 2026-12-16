async function verified(response, hash, size) {
  if (!response?.ok || !response.body) return null;
  const bytes = new Uint8Array(size);
  const reader = response.body.getReader();
  let offset = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (value.byteLength > size - offset) {
      await reader.cancel();
      return null;
    }
    bytes.set(value, offset);
    offset += value.byteLength;
  }
  if (offset !== size) return null;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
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
      const valid = await verified(cached, sha256, size);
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
  const bytes = await verified(response, sha256, size);
  if (!bytes) throw new Error("Model file failed verification. Check your connection and retry.");
  if (cache) await cache.put(path, new Response(bytes)).catch(() => {});
  return bytes;
}
