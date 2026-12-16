import { asset } from "./cache.mjs";

const base = "https://huggingface.co/utkucoban/NanoDiffuser/resolve/1ddd730293a25d47a4393a372c21c18f00c16dfa/";
const runtime = "https://cdn.jsdelivr.net/npm/onnxruntime-web@1.24.3/dist/";
const files = {
  "ort-wasm-simd-threaded.asyncify.mjs": ["dee69056fbfedf946ba0d9026e191c1361c5455895355e03f4346bf9308e58eb", 48533],
  "ort-wasm-simd-threaded.asyncify.wasm": ["f33595b9f7ea51aa6f646dd5a2bde6fbb1c7bcde0b9d2b5f240011a09c1830d0", 27190919],
  "ort.webgpu.min.mjs": ["c50f835ca8ee0999fef441f9319e507b0247923943aec034418b889904e94789", 67100],
  "text_encoder_q4.onnx": ["01d1fdf3d1639e7badb1f098488a22667642246afb7547b573d9aec9d9d12206", 165192],
  "text_encoder_q4.onnx.data": ["009d9c5a79ea3db9f8fc5983744d1bd48fd853cdd2f7bec2501793c7c30e2f3b", 66276792],
  "tokenizer/tokenizer.json": ["6d9109cc838977f3ca94a379eec36aecc7c807e1785cd729660ca2fc0171fb35", 3642073],
  "unet_mixed_q4q8.onnx": ["7c9a3d95a680e075dc3a968d9487612134cc61b98480aac075308ec754b5fe97", 58597136],
  "unet_mixed_q4q8.onnx.data": ["58139e40e882ada9f5b43b95ff2388fb10acff59a1ae14dcf84300665e235b04", 269300480],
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

async function generate(prompt) {
  const adapter = await navigator.gpu?.requestAdapter().catch(() => null);
  if (!globalThis.Float16Array)
    throw Error("Update your browser for float16 support.");
  const status = status => postMessage({status});
  const gpu = adapter?.features.has("shader-f16");
  status(gpu ? "Loading WebGPU runtime" : "Loading CPU runtime");
  async function script(name) {
    return URL.createObjectURL(new Blob([await load(name)], {type:"text/javascript"}));
  }
  const ort = await import(await script("ort.webgpu.min.mjs"));
  ort.env.wasm.numThreads = 1;
  ort.env.wasm.wasmPaths = {mjs: await script("ort-wasm-simd-threaded.asyncify.mjs")};
  ort.env.wasm.wasmBinary = await load("ort-wasm-simd-threaded.asyncify.wasm");
  async function run(name, feeds, label) {
    status("Loading " + label);
    const path = name + ".onnx.data";
    const session = await ort.InferenceSession.create(await load(name+".onnx"), {
      executionProviders: gpu ? ["webgpu", "wasm"] : ["wasm"],
      externalData: [{path, data:await load(path)}]
    });
    try {
      status("Running " + label);
      return (await session.run(feeds))[session.outputNames[0]].data;
    } finally { await session.release(); }
  }
  const vocabulary = JSON.parse(new TextDecoder().decode(await load("tokenizer/tokenizer.json")));
  const hidden = await run("text_encoder_q4", {
    input_ids: new ort.Tensor("int32", tokenize(prompt, vocabulary), [1,77])
  }, "text encoder");
  const noise = Float32Array.from({length:16384}, () =>
    Math.sqrt(-2*Math.log(1-Math.random()))*Math.cos(2*Math.PI*Math.random()));
  const half = (values, dims=[1,4,64,64]) => new ort.Tensor("float16", new Float16Array(values), dims);
  const pred = await run("unet_mixed_q4q8", {
    sample:half(noise), timestep:new ort.Tensor("float32", Float32Array.of(999), [1]),
    encoder_hidden_states:half(hidden,[1,77,768])
  }, "diffusion model");
  const estimate = new Float16Array(pred.buffer, pred.byteOffset, pred.length);
  const latent = half(noise.map((n,i) => 14.642590522766113*n - 14.579278945922852*estimate[i]));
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
self.onmessage = ({data}) => generate(data.prompt).catch(e => postMessage({error:e.message}));
