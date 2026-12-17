const marker = "ratipaint-recovery-v1";
let pending, restoring, database;

function db() {
  if (!database) {
    database = new Promise((resolve, reject) => {
      const request = indexedDB.open(marker, 1);
      request.onupgradeneeded = () => request.result.createObjectStore("parts");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  }
  return database;
}

async function store(mode, action) {
  const connection = await db();
  return new Promise((resolve, reject) => {
    const tx = connection.transaction("parts", mode);
    const request = action(tx.objectStore("parts"));
    tx.oncomplete = () => resolve(request.result);
    tx.onabort = () => reject(tx.error);
  });
}

export function stage(project, name, height, dirty) {
  pending?.project.free();
  pending = { project, name, height, dirty };
}

function forget(id) {
  if (!id) return;
  try {
    if (JSON.parse(sessionStorage.getItem(marker))?.id === id) sessionStorage.removeItem(marker);
  } catch {}
  store("readwrite", parts => parts.delete(IDBKeyRange.bound([id, 0], [id, 8192]))).catch(() => {});
}

export async function protect(current) {
  const snapshot = pending;
  pending = undefined;
  if (!snapshot) return;
  const { project, name, height, dirty } = snapshot;
  let id;
  try {
    id = Date.now() + "-" + crypto.randomUUID();
    let count = 0;
    while (!current.abort.signal.aborted) {
      const part = project.stripe();
      if (!part) {
        sessionStorage.setItem(marker, JSON.stringify({ id, name, height, count }));
        current.recovery = id;
        return;
      }
      await store("readwrite", parts => parts.put(part, [id, count++]));
    }
    forget(id);
  } catch {
    forget(id);
    if (dirty) throw Error("Save project first. Browser recovery storage is unavailable.");
  } finally {
    project.free();
  }
}

export function clearRecovery(current) {
  forget(current?.recovery);
}

export async function recoveryHeader() {
  let header;
  try {
    header = JSON.parse(sessionStorage.getItem(marker));
  } catch { return []; }
  if (!header || typeof header.id !== "string") {
    const expired = String(Date.now() - 86400000);
    store("readwrite", parts => parts.delete(IDBKeyRange.upperBound([expired]))).catch(() => {});
    return [];
  }
  restoring = header.id;
  return [header.name, header.height, header.count];
}

export async function recoveryPart(index) {
  const bytes = await store("readonly", parts => parts.get([restoring, index]));
  if (!(bytes instanceof Uint8Array) || bytes.length > 8 * 1024 * 1024) throw Error("Invalid project");
  return bytes;
}

export function recovered() {
  forget(restoring);
  restoring = undefined;
}
