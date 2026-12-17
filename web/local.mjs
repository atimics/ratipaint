import { asset, threads } from "./cache.mjs";

const runtime = "https://cdn.jsdelivr.net/npm/onnxruntime-web@1.22.0/dist/";
const models =
  "https://huggingface.co/olmeange/pictility-models/resolve/4564d9e7f6212a3eb770bafae75e123a55538cd9/models/";
const files = {
  runtime: [
    runtime + "ort.wasm.min.mjs",
    "6ef726f355b791129f7ddf3f62e7877a16b9b777abe87004b8ab306e6b9cf265",
    48259,
  ],
  loader: [
    runtime + "ort-wasm-simd-threaded.mjs",
    "30dd851d9c00622940500f71ddd2ff8820c5cb65270816080175b958705385a8",
    20856,
  ],
  wasm: [
    runtime + "ort-wasm-simd-threaded.wasm",
    "blocks:52489c4ef1241e595d032043c927cd8ee7bb04c5208b813a91775df17b627ba2",
    11210254,
  ],
  cutout: [
    models + "u2netp.onnx",
    "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8",
    4574861,
  ],
  heal: [
    models + "migan_pipeline_v2.onnx",
    "blocks:c788c006f2de4acc2726efb6e7d5a9309e5d8b7c5dee76402ca77ec5e0e02280",
    28079181,
  ],
  upscale: [
    models + "realesr_general_x4v3.onnx",
    "f788518cc66e302bc9b6946016e989dd9374f1012d5b6c0c7e753904ef3f99e4",
    4866396,
  ],
};
const names = { cutout: "U²-NetP", heal: "MI-GAN", upscale: "Real-ESRGAN" };
const status = (status) => postMessage({ status });
const clamp = (v, hi) => Math.min(hi, Math.max(0, v));
const byte = (v) => clamp(Math.round(v), 255);

async function load(task) {
  status("Checking local files");
  const keys = ["runtime", "loader", "wasm", task];
  let loading = false;
  const downloading = () => {
    if (!loading) status("Downloading files for " + names[task]);
    loading = true;
  };
  const [entry, loader, wasm, weights] = await Promise.all(
    keys.map((key) => asset(key, ...files[key], downloading)),
  );
  const script = (bytes) => URL.createObjectURL(new Blob([bytes], { type: "text/javascript" }));
  const moduleURL = script(entry);
  const loaderURL = script(loader);
  const wasmURL = URL.createObjectURL(new Blob([wasm], { type: "application/wasm" }));
  wasm.buffer.transfer?.(0);
  try {
    const ort = await import(moduleURL);
    ort.env.wasm.numThreads = threads();
    ort.env.wasm.wasmPaths = { mjs: loaderURL, wasm: wasmURL };
    status("Running " + names[task]);
    const session = await ort.InferenceSession.create(weights, { executionProviders: ["wasm"] });
    weights.buffer.transfer?.(0);
    return { session, Tensor: ort.Tensor };
  } finally {
    URL.revokeObjectURL(moduleURL);
    URL.revokeObjectURL(loaderURL);
    URL.revokeObjectURL(wasmURL);
  }
}

function sample(data, w, h, x, y, stride = 1, start = 0) {
  x = clamp(x, w - 1);
  y = clamp(y, h - 1);
  const left = Math.floor(x),
    top = Math.floor(y);
  const a = (top * w + left) * stride + start;
  const b = left + 1 < w ? a + stride : a;
  const dy = top + 1 < h ? w * stride : 0;
  const t = x - left,
    u = y - top;
  return (data[a] * (1 - t) + data[b] * t) * (1 - u) + (data[a + dy] * (1 - t) + data[b + dy] * t) * u;
}

async function cutout({ pixels }, { session, Tensor }) {
  const input = new Float32Array(pixels.buffer, pixels.byteOffset, 3 * 320 * 320);
  const [name] = session.outputNames;
  const feed = { [session.inputNames[0]]: new Tensor("float32", input, [1, 3, 320, 320]) };
  const mask = (await session.run(feed, [name]))[name].data;
  if (!(mask instanceof Float32Array) || mask.length !== 320 * 320)
    throw Error("Invalid cutout mask.");
  return new Uint8Array(mask.buffer, mask.byteOffset, mask.byteLength);
}

async function heal({ width, height, pixels }, { session, Tensor }) {
  const end = width * height * 3;
  const { result } = await session.run({
    image: new Tensor("uint8", pixels.subarray(0, end), [1, 3, height, width]),
    mask: new Tensor("uint8", pixels.subarray(end), [1, 1, height, width]),
  });
  if (!(result.data instanceof Uint8Array) || result.data.length !== end)
    throw Error("Invalid repair result.");
  return result.data;
}

async function upscale({ width, height, pixels }, { session, Tensor }) {
  const result = new Uint8Array(width * height * 16);
  const tile = 176,
    pad = 16;
  const total = Math.ceil(width / tile) * Math.ceil(height / tile);
  let completed = 0;
  for (let top = 0; top < height; top += tile) {
    for (let left = 0; left < width; left += tile) {
      status("Upscaling tile " + ++completed + " of " + total);
      const w = Math.min(tile, width - left),
        h = Math.min(tile, height - top);
      const cols = w + 2 * pad,
        rows = h + 2 * pad,
        area = cols * rows;
      const input = new Float32Array(area * 3);
      for (let j = 0; j < rows; j++) {
        for (let i = 0; i < cols; i++) {
          const x = clamp(left + i - pad, width - 1),
            y = clamp(top + j - pad, height - 1);
          const k = 4 * (y * width + x);
          for (let c = 0; c < 3; c++) {
            input[c * area + j * cols + i] = pixels[k + 3] ? pixels[k + c] / 255 : 0;
          }
        }
      }
      const { output } = await session.run({ input: new Tensor("float32", input, [1, 3, rows, cols]) });
      const data = output.data,
        pitch = cols * 4;
      for (let j = 0; j < 2 * h; j++) {
        for (let i = 0; i < 2 * w; i++) {
          const x = left * 2 + i,
            y = top * 2 + j;
          const k = 4 * (y * width * 2 + x);
          result[k + 3] = byte(sample(pixels, width, height, x * 0.5 - 0.25, y * 0.5 - 0.25, 4, 3));
          for (let c = 0; c < 3; c++) {
            const p = 16 * c * area + (j * 2 + pad * 4) * pitch + i * 2 + pad * 4;
            result[k + c] = byte(
              (data[p] + data[p + 1] + data[p + pitch] + data[p + pitch + 1]) * 63.75,
            );
          }
        }
      }
      output.dispose();
    }
  }
  return result;
}

const operations = { cutout, heal, upscale };
function validate({ task, width, height, pixels }) {
  if (typeof task !== "string" || !Object.hasOwn(operations, task) ||
      ![width, height].every(n => Number.isInteger(n) && n > 0 && n <= 4096) ||
      !(pixels instanceof Uint8Array) ||
      (task === "cutout" && (width !== 320 || height !== 320 || pixels.byteOffset % 4)) ||
      (task === "heal" && Math.max(width, height) > 1024) ||
      (task === "upscale" && width * height > 2097152) ||
      pixels.length !== width * height * (task === "cutout" ? 12 : 4))
    throw Error("Unsupported image size for local editing.");
}

let running = false;
self.onmessage = async ({ data }) => {
  if (running) return;
  running = true;
  try {
    validate(data);
    const model = await load(data.task);
    let pixels;
    try {
      pixels = await operations[data.task](data, model);
    } finally {
      await model.session.release();
    }
    postMessage({ pixels }, [pixels.buffer]);
  } catch (e) {
    const error =
      e instanceof TypeError
        ? "Local files unavailable. Reconnect and try again."
        : e?.message?.length < 100
          ? e.message
          : "Local inference failed. Try a smaller image.";
    postMessage({ error });
  } finally {
    running = false;
  }
};
