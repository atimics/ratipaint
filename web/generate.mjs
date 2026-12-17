import { partition } from "./stages.mjs";
import { asset, threads, pagedAsset } from "./cache.mjs";

const base = "https://huggingface.co/utkucoban/NanoDiffuser/resolve/1ddd730293a25d47a4393a372c21c18f00c16dfa/";
const runtime = "https://cdn.jsdelivr.net/npm/onnxruntime-web@1.24.3/dist/";
const files = {
  "ort-wasm-simd-threaded.mjs": ["5687566b1bc1c8cf628d76c2ddb16b2a3b81a7997273d4666564880495088e57", 24274],
  "ort-wasm-simd-threaded.wasm": ["be0e129949062ad50290ef94683fac8be5bb6156f709e030b7a5f1661a2f6c17", 12361745],
  "ort.wasm.min.mjs": ["d5a6d7bc8ee587648fb3742dde8c0094d17cbd3822a68bbec8ddfcd4f2adb88e", 49997],
  "ort-wasm-simd-threaded.asyncify.mjs": ["dee69056fbfedf946ba0d9026e191c1361c5455895355e03f4346bf9308e58eb", 48533],
  "ort-wasm-simd-threaded.asyncify.wasm": ["blocks:8c4ce903e5743a92880a27620f6177edc9314754f512505dd4f6f174692a369c", 27190919],
  "ort.webgpu.min.mjs": ["c50f835ca8ee0999fef441f9319e507b0247923943aec034418b889904e94789", 67100],
  "text_encoder_q4.onnx": ["01d1fdf3d1639e7badb1f098488a22667642246afb7547b573d9aec9d9d12206", 165192],
  "text_encoder_q4.onnx.data": ["blocks:8b3b7069f365d9ec9bc175487059199bc53db26dbe09bce229c8fb16c2aeca91", 66276792],
  "tokenizer/tokenizer.json": ["6d9109cc838977f3ca94a379eec36aecc7c807e1785cd729660ca2fc0171fb35", 3642073],
  "unet_mixed_q4q8.onnx": ["blocks:c2d32acac9018e0c4968ffa239b9523921510c874254f0b161fd37917030c548", 58597136],
  "unet_mixed_q4q8.onnx.data": ["blocks:eb7a4888fe6c5ef1a2264370fce3600b61ca360a1d37455e1608b1fd7c5fa676", 269300480],
  "vae_decoder_fp16.onnx": ["815923524de29e78458f2a7d1bc11bbbd08de78530a6606a6cbf6fa33b30de28", 29879],
  "vae_decoder_fp16.onnx.data": ["d73caeb7485d734294055ecbe7be3306cb3af3cd87c1d812904508e5ff5db706", 2441088],
};
function load(name) {
  const prefix = name.startsWith("ort") ? runtime : base;
  return asset("nano-" + name.split("/").pop(), prefix + name, ...files[name], () => postMessage({status:"Downloading " + name}));
}

function tokenize(prompt, {model, pre_tokenizer}) {
  const ranks = new Map(model.merges.map(([a,b],i) => [a+" "+b,i]));
  let spare = 256;
  const map = Array.from({length:256}, (_,n) => String.fromCharCode(
    (n >= 33 && n <= 126) || (n >= 161 && n <= 172) || n >= 174 ? n : spare++
  ));
  const parts = new RegExp(pre_tokenizer.pretokenizers[0].pattern.Regex, "gu");
  const ids = new Int32Array(77).fill(49407);
  ids[0] = 49406;
  let pos = 1;
  for (const [word] of prompt.normalize().toLowerCase().matchAll(parts)) {
    let symbols = Array.from(new TextEncoder().encode(word), n => map[n]);
    symbols[symbols.length - 1] += "</w>";
    while (symbols.length > 1) {
      let best = Infinity, pair;
      for (let i=1; i<symbols.length; i++) {
        const key = symbols[i-1]+" "+symbols[i];
        const rank = ranks.get(key);
        if (rank < best) { best = rank; pair = key; }
      }
      if (!pair) break;
      const next = [];
      for (let i=0; i<symbols.length; i++) {
        if (symbols[i]+" "+symbols[i+1] === pair) next.push(symbols[i]+symbols[++i]);
        else next.push(symbols[i]);
      }
      symbols = next;
    }
    for (const symbol of symbols) {
      if (pos === 76) return ids;
      ids[pos++] = model.vocab[symbol] ?? 49407;
    }
  }
  return ids;
}

async function generate(prompt, cpuReleasedAt = 0) {
  const webkit = /AppleWebKit/.test(navigator.userAgent) && !/(?:Chrome|Chromium)\//.test(navigator.userAgent);
  const adapter = !webkit && await navigator.gpu?.requestAdapter().catch(() => null);
  if (!globalThis.Float16Array)
    throw Error("Update your browser for float16 support.");
  const status = status => postMessage({status});
  const gpu = adapter && adapter.features.has("shader-f16");
  const threadCount = gpu ? 1 : threads();
  const wait = Math.min(2000, cpuReleasedAt - Date.now());
  if (threadCount > 1 && wait > 0) {
    status("Releasing previous model");
    await new Promise(resolve => setTimeout(resolve, wait));
  }
  postMessage({status:gpu ? "Loading WebGPU runtime" : "Loading CPU runtime", threadedGeneration:threadCount > 1});
  async function script(name) {
    return URL.createObjectURL(new Blob([await load(name)], {type:"text/javascript"}));
  }
  const entry = await script(gpu ? "ort.webgpu.min.mjs" : "ort.wasm.min.mjs");
  const ort = await import(entry);
  URL.revokeObjectURL(entry);
  ort.env.wasm.numThreads = threadCount;
  const loader = gpu ? "ort-wasm-simd-threaded.asyncify" : "ort-wasm-simd-threaded";
  ort.env.wasm.wasmPaths = {mjs: await script(loader + ".mjs")};
  ort.env.wasm.wasmBinary = await load(loader + ".wasm");
  async function sessionFor(graph, path, weights) {
    try {
      return await ort.InferenceSession.create(graph, {
        executionProviders: gpu ? ["webgpu", "wasm"] : ["wasm"],
        externalData: [{path, data:weights}]
      });
    } finally {
      graph.buffer.transfer?.(0);
      weights.buffer.transfer?.(0);
      if (ort.env.wasm.wasmBinary) {
        ort.env.wasm.wasmBinary.buffer.transfer?.(0);
        ort.env.wasm.wasmBinary = undefined;
        URL.revokeObjectURL(ort.env.wasm.wasmPaths.mjs);
      }
    }
  }

  async function run(name, feeds, label) {
    status("Loading " + label);
    const path = name + ".onnx.data";
    const session = await sessionFor(await load(name + ".onnx"), path, await load(path));
    try {
      status("Running " + label);
      const [output] = session.outputNames;
      const result = (await session.run(feeds, [output]))[output];
      const data = result.data;
      result.dispose();
      return data;
    } finally {
      for (const input of Object.values(feeds)) input.dispose();
      await session.release();
    }
  }

  async function diffuse(values) {
    if (gpu) return run("unet_mixed_q4q8",values,"diffusion model");
    status("Loading diffusion model");
    const name = "unet_mixed_q4q8.onnx";
    const path = name + ".data";
    const graph = await load(name);
    const stages = partition(graph);
    graph.buffer.transfer?.(0);
    const read = await pagedAsset("nano-" + path, base + path, ...files[path],
      () => status("Downloading diffusion weights"));
    try {
      for (const [i,stage] of stages.entries()) {
        status("Diffusion " + (i+1) + " of " + stages.length);
        const weights = new Uint8Array(stage.bytes);
        await read(stage.ranges,weights);
        const session = await sessionFor(stage.graph,path,weights);
        try {
          const feeds = Object.fromEntries(stage.inputs.map(key => [key,values[key]]));
          Object.assign(values,await session.run(feeds));
        } finally {
          await session.release();
        }
        for (const key of stage.inputs) {
          if (!stages.slice(i+1).some(next => next.inputs.includes(key))) {
            values[key].dispose();
            delete values[key];
          }
        }
      }
      return values.noise_pred.data;
    } finally {
      for (const value of Object.values(values)) value.dispose();
    }
  }
  const tokens = tokenize(prompt, JSON.parse(new TextDecoder().decode(await load("tokenizer/tokenizer.json"))));
  const hidden = await run("text_encoder_q4", {
    input_ids: new ort.Tensor("int32", tokens, [1,77])
  }, "text encoder");
  const noise = Float32Array.from({length:16384}, () =>
    Math.sqrt(-2*Math.log(1-Math.random()))*Math.cos(2*Math.PI*Math.random()));
  const half = (values, dims=[1,4,64,64]) => new ort.Tensor("float16", new Float16Array(values), dims);
  const pred = await diffuse({
    sample:half(noise), timestep:new ort.Tensor("float32", Float32Array.of(999), [1]),
    encoder_hidden_states:half(hidden,[1,77,768])
  });
  const estimate = new Float16Array(pred.buffer, pred.byteOffset, pred.length);
  for (let i = 0; i < noise.length; i++)
    noise[i] = 14.642590522766113 * noise[i] - 14.579278945922852 * estimate[i];
  const latent = half(noise);
  const rgb = await run("vae_decoder_fp16", {latent}, "image decoder");
  const values = new Float16Array(rgb.buffer, rgb.byteOffset, rgb.length);
  const count = 512*512;
  const pixels = new Uint8ClampedArray(count*4);
  for (let i=0;i<count;i++) {
    for (let c=0;c<3;c++) pixels[4*i+c] = values[c*count+i]*255;
    pixels[4*i+3] = 255;
  }
  if (!values.every(Number.isFinite)) throw Error("GPU returned invalid pixels.");
  postMessage({pixels:new Uint8Array(pixels.buffer),width:512,height:512},[pixels.buffer]);
}
self.onmessage = ({data}) => generate(data.prompt, data.cpuReleasedAt).catch(e => postMessage({error:e.message}));
