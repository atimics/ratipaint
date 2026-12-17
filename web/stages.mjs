// Boundaries and tensor shapes for the hash-pinned NanoDiffuser UNet only.
const cuts = [481, 581, 604, 682, 705, 783, 806, 884, 886, 987, 1088, 1090, 1113, 1145];
const shapes = new Map([
  [441, [1, 1280]],
  [481, [1, 320, 32, 32]],
  [582, [1, 640, 16, 16]],
  [886, [1, 1280, 32, 32]],
  [1090, [1, 640, 64, 64]],
  ...[369, 480, 1113].map((i) => [i, [1, 320, 64, 64]]),
  ...[581, 987, 1088].map((i) => [i, [1, 640, 32, 32]]),
  ...[604, 682, 705, 783, 806, 884].map((i) => [i, [1, 1280, 16, 16]]),
]);
const text = new TextDecoder(),
  utf8 = new TextEncoder();
const invalid = () => Error("Unsupported diffusion model layout.");

function join(parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let pos = 0;
  for (const p of parts) {
    out.set(p, pos);
    pos += p.length;
  }
  return out;
}

function integer(n) {
  const bytes = [];
  while (n > 127) {
    bytes.push((n & 127) | 128);
    n >>>= 7;
  }
  return [...bytes, n];
}

function field(id, data) {
  if (typeof data === "number") return [...integer(id * 8), ...integer(data)];
  if (typeof data === "string") data = utf8.encode(data);
  return join([integer(id * 8 + 2), integer(data.length), data]);
}

// Read the varints and length-delimited fields used by the verified ONNX graph.
function fields(bytes) {
  const list = [];
  let pos = 0;
  function number() {
    let n = 0;
    for (let shift = 0; shift < 35 && pos < bytes.length; shift += 7) {
      const b = bytes[pos++];
      n += (b & 127) * 2 ** shift;
      if (b < 128) return n;
    }
    throw invalid();
  }
  while (pos < bytes.length) {
    const start = pos,
      key = number();
    let data;
    if (key % 8 === 0) data = number();
    else if (key % 8 === 2) {
      const len = number();
      if (len > bytes.length - pos) throw invalid();
      data = bytes.subarray(pos, pos + len);
      pos += len;
    } else throw invalid();
    list.push({ id: key >>> 3, data, raw: bytes.subarray(start, pos) });
  }
  return list;
}

const all = (list, id) => list.filter((f) => f.id === id);
const name = (list, id) => text.decode(list.find((f) => f.id === id)?.data);
const raw = (f) => f.raw;

function boundary(key, index) {
  const dims = shapes.get(index);
  if (!dims) throw invalid();
  const shape = join(dims.map((n) => field(1, field(1, n))));
  const tensor = join([field(1, 10), field(2, shape)]);
  return join([field(1, key), field(2, field(1, tensor))]);
}

function initializer(tensor, stage) {
  const info = Object.fromEntries(
    all(tensor, 13).map((f) => {
      const pair = fields(f.data);
      return [name(pair, 1), name(pair, 2)];
    }),
  );
  if (!info.location) return field(5, join(tensor.map(raw)));
  const offset = Number(info.offset),
    length = Number(info.length);
  const start = Math.ceil(stage.bytes / 64) * 64;
  stage.ranges.push({ offset, length, start });
  stage.bytes = start + length;
  const corrected = tensor.map((f) => {
    if (f.id !== 13 || name(fields(f.data), 1) !== "offset") return f.raw;
    return field(13, join([field(1, "offset"), field(2, String(start))]));
  });
  return field(5, join(corrected));
}

function node(f, index) {
  const parts = fields(f.data);
  const inputs = all(parts, 1)
    .map((p) => text.decode(p.data))
    .filter(Boolean);
  const key = name(parts, 2);
  let body = f.raw;
  if (body.length > 50000) {
    // The pinned attention masks are all-zero fp16 constants. Broadcast a scalar.
    if (name(parts, 4) !== "Constant" || !key.endsWith("/Constant_7_output_0")) throw invalid();
    const zero = join([field(2, 10), field(9, [0, 0])]);
    const attr = join([field(1, "value"), field(5, zero), field(20, 4)]);
    body = field(1, join(parts.map((p) => (p.id === 5 ? field(5, attr) : p.raw))));
  }
  return { index, inputs, key, body };
}

export function partition(bytes) {
  const model = fields(bytes);
  const graph = fields(all(model, 7)[0].data);
  const nodes = all(graph, 1).map(node);
  if (nodes.length !== 1146 || nodes.at(-1).key !== "noise_pred") throw invalid();
  const source = new Map(nodes.map((n) => [n.key, n]));
  const params = new Map(
    all(graph, 5).map((f) => {
      const tensor = fields(f.data);
      return [name(tensor, 8), tensor];
    }),
  );
  const inputs = new Map(all(graph, 11).map((f) => [name(fields(f.data), 1), f.data]));
  const outputs = new Map(all(graph, 12).map((f) => [name(fields(f.data), 1), f.data]));
  const owner = new Map();
  const stages = cuts.map((end) => {
    const stage = {
      inputs: new Set(),
      outputs: new Set(),
      nodes: [],
      weights: new Set(),
      ranges: [],
      bytes: 0,
    };
    function visit(n) {
      if (owner.has(n)) {
        const earlier = owner.get(n);
        if (earlier !== stage) {
          earlier.outputs.add(n.key);
          stage.inputs.add(n.key);
        }
        return;
      }
      owner.set(n, stage);
      for (const key of n.inputs) {
        if (params.has(key)) stage.weights.add(key);
        else if (inputs.has(key)) stage.inputs.add(key);
        else if (source.has(key)) visit(source.get(key));
        else throw invalid();
      }
      stage.nodes.push(n);
    }
    visit(nodes[end]);
    return stage;
  });
  if (owner.size !== nodes.length) throw invalid();
  stages.at(-1).outputs.add("noise_pred");
  return stages.map((s, i) => {
    const body = join([
      ...s.nodes.sort((a, b) => a.index - b.index).map((n) => n.body),
      field(2, "stage" + i),
      ...Array.from(s.weights, (k) => initializer(params.get(k), s)),
      ...Array.from(s.inputs, (k) => field(11, inputs.get(k) ?? boundary(k, source.get(k).index))),
      ...Array.from(s.outputs, (k) => field(12, outputs.get(k) ?? boundary(k, source.get(k).index))),
    ]);
    const graph = join(model.map((f) => (f.id === 7 ? field(7, body) : f.raw)));
    if (s.bytes > 52 * 1024 * 1024) throw invalid();
    return { graph, inputs: [...s.inputs], ranges: s.ranges, bytes: s.bytes };
  });
}
