import * as router from "./router.mjs";
import { protect, clearRecovery } from "./recovery.mjs";
export { stage, recoveryHeader, recoveryPart, recovered } from "./recovery.mjs";

const cacheName = "ratipaint-models-v1";
const state = { status:"", price:"", name:"", stored:"", ready:false };
let cpuReleasedAt = 0, completed;
let worker, job, output, catalog = [], available = [], index = 0, edit = false;

export function info(key) {
  if (key === "connected") return String(router.connected());
  if (key === "busy") return job?.task ?? "";
  if (key === "model") return available[index]?.id ?? "";
  return String(state[key] ?? "");
}

async function storage() {
  try {
    const keys = (await (await caches.open(cacheName)).keys()).map(k => new URL(k.url).pathname.split("/").pop());
    const shared = ["runtime","loader","wasm"].every(k => keys.includes(k));
    state.stored = keys.length ? ["files", shared ? "runtime" : "",
      ...["cutout","heal","upscale"].filter(k => shared && keys.includes(k)),
      keys.filter(k => k.startsWith("nano-")).length >= 10 ? "generate" : ""].join(" ") : "";
  } catch { state.stored = ""; }
}

async function select(delta) {
  available = catalog.filter(m => edit ? m.edit : m.generate);
  index = available.length ? (index+available.length+delta)%available.length : 0;
  const model = available[index];
  state.name = model?.name ?? "No compatible models";
  state.price = "";
  if (!model) return;
  const price = await router.pricing(model.id).catch(() => "Variable pricing · check OpenRouter");
  if (available[index] === model) state.price = price;
}

function stopWorker() {
  worker?.terminate();
  if (job !== completed) clearRecovery(job);
  if (job?.threadedGeneration) cpuReleasedAt = Date.now() + 2000;
  worker = job = null;
}

export function command(action) {
  switch (action) {
    case "cancel":
      if (job?.task === "connect") router.disconnect();
      job?.abort.abort();
      stopWorker();
      state.status = "Canceled";
      storage();
      break;
    case "disconnect":
      router.disconnect();
      catalog = available = [];
      state.name = state.price = state.status = "";
      edit = false;
      break;
    case "prev": select(-1); break;
    case "next": select(1); break;
    case "edit": case "create":
      edit = action === "edit";
      index = 0;
      select(0);
      break;
    case "storage": storage(); break;
    case "clear":
      if (job) return;
      const cleared = new Promise((resolve,reject) => {
        const req = indexedDB.deleteDatabase("ratipaint-weights-v1");
        req.onsuccess = resolve;
        req.onerror = req.onblocked = reject;
      });
      Promise.all([cleared, caches.delete(cacheName)]).then(() => {
        state.stored = "";
        state.status = "Model cache cleared";
      }).catch(() => { state.status = "Could not clear model cache"; });
      break;
    case "reset": state.status = ""; break;
  }
}

export function take() {
  const result = output;
  output = undefined;
  if (completed) {
    const snapshot = completed;
    completed = undefined;
    setTimeout(() => clearRecovery(snapshot), 0);
  }
  return result;
}

export async function run(task, width, height, rgba, prompt, model) {
  if (job || output) return;
  const current = {task, abort:new AbortController()};
  job = current;
  state.status = "Preparing";
  try {
    if (task === "connect" || task === "models") {
      if (!router.connected()) {
        state.status = "Waiting for OpenRouter";
        await router.connect();
      }
      state.status = "Loading image models";
      const list = await router.models();
      if (current !== job) return;
      catalog = list;
      index = 0;
      select(0);
      state.status = "";
    } else if (task === "cloud") {
      state.status = "Waiting for image";
      const image = rgba.length ? {width,height,rgba} : undefined;
      if (edit !== !!image || model !== available[index]?.id || !state.price)
        throw Error("Review the model and price first.");
      const result = await router.generate({model,prompt,image,signal:current.abort.signal});
      if (current !== job) return;
      output = result.bytes;
      state.status = result.cost == null ? "Image received" : "Request cost $" + result.cost.toFixed(5);
    } else {
      state.status = "Protecting project";
      await protect(current);
      if (current !== job) return;
      state.status = "Preparing";
      const url = new URL(task === "generate" ? "./generate.mjs" : "./local.mjs", import.meta.url);
      worker = new Worker(url,{type:"module"});
      const pixels = await new Promise((resolve,reject) => {
        current.abort.signal.onabort = () => reject(Error("Canceled"));
        worker.onmessage = ({data}) => {
          if (current !== job) return;
          if (data.threadedGeneration) current.threadedGeneration = true;
          if (data.status) state.status = data.status;
          else if (data.pixels instanceof Uint8Array || data.pixels instanceof Uint8ClampedArray) resolve(data.pixels);
          else reject(Error(data.error || "No image returned"));
        };
        worker.onerror = () => reject(Error("Cannot start the local model. Reload and try again."));
        worker.postMessage({task,width,height,pixels:rgba,prompt,cpuReleasedAt}, [rgba.buffer]);
      });
      if (current !== job) return;
      completed = current;
      output = pixels;
      state.status = "Done";
    }
  } catch (error) {
    if (current === job) state.status = error.message?.slice(0,150) || "Could not complete the request";
  } finally {
    if (current === job) {
      stopWorker();
      storage();
    }
  }
}
