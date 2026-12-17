export function threads() {
  if (
    !globalThis.crossOriginIsolated ||
    typeof SharedArrayBuffer === "undefined" ||
    typeof Worker === "undefined"
  )
    return 1;
  const cores = navigator.hardwareConcurrency || 2;
  return Math.max(1, Math.min(4, Math.floor(cores / 2)));
}

const partSize = 64 * 1024 * 1024;

const block = 8 * 1024 * 1024;

function download(url) {
  return fetch(url, {
    credentials: "omit",
    referrerPolicy: "no-referrer",
    cache: "no-store",
  });
}

async function* chunks(response, size = block) {
  if (!response?.ok || !response.body) return;
  let reader, scratch;
  try {
    reader = response.body.getReader({ mode: "byob" });
    scratch = new Uint8Array(Math.min(size, 1024 * 1024));
  } catch {
    reader = response.body.getReader();
  }
  try {
    for (;;) {
      const { done, value } = await reader.read(scratch);
      if (done) return;
      yield value;
      if (scratch) scratch = new Uint8Array(value.buffer);
    }
  } finally {
    await reader.cancel();
  }
}

async function read(response, bytes) {
  let offset = 0;
  for await (const value of chunks(response, bytes.length)) {
    if (value.byteLength > bytes.length - offset) return false;
    bytes.set(value, offset);
    offset += value.byteLength;
  }
  return offset === bytes.length;
}

async function verified(bytes, hash) {
  let input = bytes;
  if (hash.startsWith("blocks:")) {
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
        if (!(await read(part, bytes.subarray(i, i + partSize)))) {
          complete = false;
          break;
        }
      }
      const valid = complete && (await verified(bytes, sha256));
      if (valid) return valid;
      await cache.delete(path);
    }
  } catch {
    cache = null;
  }
  downloading?.();
  const response = await download(url);
  const bytes = new Uint8Array(size);
  if (!(await read(response, bytes)) || !(await verified(bytes, sha256)))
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

async function weightStore() {
  const db = await new Promise((resolve, reject) => {
    const req = indexedDB.open("ratipaint-weights-v1", 1);
    req.onupgradeneeded = () => req.result.createObjectStore("weights");
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
  db.onversionchange = () => db.close();
  return (key, bytes) =>
    new Promise((resolve, reject) => {
      const tx = db.transaction("weights", bytes ? "readwrite" : "readonly");
      const store = tx.objectStore("weights");
      const req = bytes ? store.put(bytes, key) : store.get(key);
      tx.oncomplete = () => resolve(req.result);
      tx.onabort = () => reject(tx.error);
    });
}

export async function pagedAsset(key, url, hash, size, downloading) {
  const path = "/__ratipaint_ai/" + key;
  const page = (index) => path + "/page-" + index;
  const marker = "application/x-ratipaint-blocks";
  if (!hash.startsWith("blocks:")) throw Error("Missing block verification data.");
  const digests = new Uint8Array(Math.ceil(size / block) * 32);
  const valid = () => verified(digests, hash.slice(7));
  const invalid = () => Error("Model file failed verification. Retry to download it again.");
  let cache;
  try {
    cache = await caches.open("ratipaint-models-v1");
  } catch {
    throw Error("Allow website storage to load this model in smaller parts.");
  }

  const db = globalThis.indexedDB && (await weightStore());
  async function store(response, start, end) {
    const data = new Uint8Array(block);
    let offset = start;
    for await (const chunk of chunks(response)) {
      if (chunk.length > end - offset) throw invalid();
      for (let i = 0; i < chunk.length; ) {
        const n = Math.min(block - (offset % block), chunk.length - i);
        data.set(chunk.subarray(i, i + n), offset % block);
        i += n;
        offset += n;
        if (offset % block === 0 || offset === size) {
          const index = Math.floor((offset - 1) / block);
          const part = data.subarray(0, offset % block || block);
          digests.set(new Uint8Array(await crypto.subtle.digest("SHA-256", part)), index * 32);
          if (db) await db(page(index), part);
          else await cache.put(page(index), new Response(part));
        }
      }
    }
    if (offset !== end) throw invalid();
  }

  const cached = await cache.match(path);
  const index = db && (await db(path));
  const indexed = index ? true : cached?.headers.get("Content-Type") === marker;
  if (index?.length === digests.length) digests.set(index);
  if (!indexed || (!db && !(await read(cached, digests))) || !(await valid())) {
    let migrated = false;
    if (cached && !indexed) {
      try {
        for (let i = 0; i < size; i += partSize) {
          const part = i ? await cache.match(path + "/" + i) : cached;
          await store(part, i, Math.min(size, i + partSize));
        }
        migrated = !!(await valid());
      } catch (e) {
        if (e.name === "QuotaExceededError") throw e;
      }
    }
    if (!migrated) {
      downloading?.();
      await store(await download(url), 0, size);
      if (!(await valid())) throw invalid();
    }
    if (db) await db(path, digests);
    await cache.put(path, new Response(digests, { headers: { "Content-Type": marker } }));
    if (cached && !indexed)
      for (let i = partSize; i < size; i += partSize) await cache.delete(path + "/" + i);
  }

  return async (ranges, dest) => {
    const pages = new Map();
    for (const { offset, length, start } of ranges) {
      if (
        ![offset, length, start].every((v) => Number.isSafeInteger(v) && v >= 0) ||
        offset + length > size ||
        start + length > dest.length
      )
        throw Error("Invalid weight range.");
      for (let pos = offset; pos < offset + length; ) {
        const index = Math.floor(pos / block);
        const n = Math.min(block - (pos % block), offset + length - pos);
        if (!pages.has(index)) pages.set(index, []);
        pages.get(index).push([pos % block, n, start + pos - offset]);
        pos += n;
      }
    }
    const data = db ? null : new Uint8Array(block);
    for (const [index, copies] of pages) {
      const n = Math.min(block, size - index * block);
      const part = db ? await db(page(index)) : data.subarray(0, n);
      const ok = db ? part?.length === n : await read(await cache.match(page(index)), part);
      const digest = ok && new Uint8Array(await crypto.subtle.digest("SHA-256", part));
      if (!ok || digest.some((b, i) => b !== digests[index * 32 + i])) {
        await cache.delete(path);
        if (db) await db(path, new Uint8Array());
        throw invalid();
      }
      for (const [pos, n, start] of copies) dest.set(part.subarray(pos, pos + n), start);
      if (db) part.buffer.transfer?.(0);
    }
  };
}
