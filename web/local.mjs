import { asset } from "./cache.mjs";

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
    "71aef04959c5c1b6de461b6538e2058e306610034a85aad2742d0c7fd4533fe4",
    11210254,
  ],
  cutout: [
    models + "u2netp.onnx",
    "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8",
    4574861,
  ],
  heal: [
    models + "migan_pipeline_v2.onnx",
    "6f1f3530a1a2324b19752018ce756088b07973cda8d7d890034ace5c8a48c40b",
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
  try {
    const ort = await import(moduleURL);
    ort.env.wasm.numThreads = 1;
    ort.env.wasm.wasmPaths = { mjs: loaderURL, wasm: wasmURL };
    status("Running " + names[task]);
    const session = await ort.InferenceSession.create(weights, { executionProviders: ["wasm"] });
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

async function cutout({ width, height, pixels }, { session, Tensor }) {
  const n = 320,
    area = n * n;
  const input = new Float32Array(3 * area);
  const mean = [0.485, 0.456, 0.406],
    std = [0.229, 0.224, 0.225];
  for (let y = 0; y < n; y++) {
    for (let x = 0; x < n; x++) {
      const sx = ((x + 0.5) * width) / n - 0.5,
        sy = ((y + 0.5) * height) / n - 0.5;
      const alpha = sample(pixels, width, height, sx, sy, 4, 3) / 255;
      for (let c = 0; c < 3; c++) {
        const v = sample(pixels, width, height, sx, sy, 4, c) / 255;
        input[c * area + y * n + x] = (alpha * v + 1 - alpha - mean[c]) / std[c];
      }
    }
  }
  const [name] = session.outputNames;
  const feed = { [session.inputNames[0]]: new Tensor("float32", input, [1, 3, n, n]) };
  const mask = (await session.run(feed, [name]))[name].data;
  let low = 1,
    high = 0;
  for (const v of mask) {
    low = Math.min(low, v);
    high = Math.max(high, v);
  }
  if (!(high - low > 0.1)) throw new Error("No distinct subject found.");
  let retained = 0;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const v = sample(mask, n, n, ((x + 0.5) * n) / width - 0.5, ((y + 0.5) * n) / height - 0.5);
      const i = (y * width + x) * 4 + 3;
      pixels[i] = byte(pixels[i] * clamp(((v - low) / (high - low) - 0.035) / 0.93, 1));
      retained += pixels[i];
    }
  }
  if (!retained) throw new Error("No visible subject found.");
  return { width, height, pixels };
}

async function heal({ width, height, pixels, selection }, { session, Tensor }) {
  const [x, y, w, h] = selection;
  const side = Math.max(384, Math.max(w, h) * 2);
  const cw = Math.min(width, side),
    ch = Math.min(height, side);
  const left = clamp(x - Math.floor((cw - w) / 2), width - cw);
  const top = clamp(y - Math.floor((ch - h) / 2), height - ch);
  const scale = Math.min(1, 1024 / Math.max(cw, ch));
  const cols = Math.max(1, Math.round(cw * scale)),
    rows = Math.max(1, Math.round(ch * scale));
  const area = cols * rows;
  const rgb = new Uint8Array(area * 3);
  const known = new Uint8Array(area).fill(255);
  const x0 = Math.floor(((x - left) * cols) / cw),
    y0 = Math.floor(((y - top) * rows) / ch);
  const x1 = Math.ceil(((x + w - left) * cols) / cw),
    y1 = Math.ceil(((y + h - top) * rows) / ch);
  if ((x1 - x0) * (y1 - y0) === area) throw new Error("Leave more context outside the selection.");
  for (let j = 0; j < rows; j++) {
    if (j >= y0 && j < y1) known.fill(0, j * cols + x0, j * cols + x1);
    for (let i = 0; i < cols; i++) {
      const sx = left + ((i + 0.5) * cw) / cols - 0.5,
        sy = top + ((j + 0.5) * ch) / rows - 0.5;
      for (let c = 0; c < 3; c++) {
        rgb[c * area + j * cols + i] = byte(sample(pixels, width, height, sx, sy, 4, c));
      }
    }
  }
  const { result } = await session.run({
    image: new Tensor("uint8", rgb, [1, 3, rows, cols]),
    mask: new Tensor("uint8", known, [1, 1, rows, cols]),
  });
  for (let j = y; j < y + h; j++) {
    for (let i = x; i < x + w; i++) {
      const sx = ((i - left + 0.5) * cols) / cw - 0.5,
        sy = ((j - top + 0.5) * rows) / ch - 0.5;
      for (let c = 0; c < 3; c++) {
        pixels[(j * width + i) * 4 + c] = byte(sample(result.data, cols, rows, sx, sy, 1, c * area));
      }
    }
  }
  return { width, height, pixels };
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
  return { width: width * 2, height: height * 2, pixels: result };
}

const operations = { cutout, heal, upscale };
function validate({ task, width, height, pixels, selection }) {
  const max = task === "upscale" ? 4096 : 8192;
  if (
    typeof task !== "string" ||
    !Object.hasOwn(operations, task) ||
    ![width, height].every((n) => Number.isInteger(n) && n > 0 && n <= max) ||
    width * height > (task === "upscale" ? 2097152 : 16777216) ||
    !(pixels instanceof Uint8Array) ||
    pixels.length !== width * height * 4
  ) {
    throw new Error("Unsupported image size for local editing.");
  }
  if (task === "heal") {
    const [x, y, w, h] = selection ?? [];
    if (
      ![x, y, w, h].every(Number.isInteger) ||
      x < 0 ||
      y < 0 ||
      w < 1 ||
      h < 1 ||
      x + w > width ||
      y + h > height ||
      (w === width && h === height)
    ) {
      throw new Error("Select an object with some space around it.");
    }
  }
}

let running = false;
self.onmessage = async ({ data }) => {
  if (running) return;
  running = true;
  let model;
  try {
    validate(data);
    model = await load(data.task);
    const result = await operations[data.task](data, model);
    postMessage(result, [result.pixels.buffer]);
  } catch (e) {
    const error =
      e instanceof TypeError
        ? "Local files unavailable. Reconnect and try again."
        : e?.message?.length < 100
          ? e.message
          : "Local inference failed. Try a smaller image.";
    postMessage({ error });
  } finally {
    await model?.session.release();
    running = false;
  }
};
