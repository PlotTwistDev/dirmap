//! AI model files read as data for the Files preview: GGUF and safetensors weights (their
//! metadata, and every tensor in a tree by its dotted name), ONNX graphs and Core ML models
//! (inputs, outputs and which operations they use). Weights are never loaded and nothing is run:
//! only the headers and the graph's description are read, skipping over the weights.

use crate::structview::{Node, Shape, Tree};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

/// Tensors put in the tree; a model with more lists this many.
const MAX_TENSORS: usize = 20_000;

/// Whether the first bytes fit a model of this name.
pub fn signed(name: &str, head: &[u8]) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "gguf" => head.starts_with(b"GGUF"),
        // An 8-byte header length, then the JSON header.
        "safetensors" => head.len() < 9 || head[8] == b'{',
        // Protobuf with a small first field (ir_version; specificationVersion).
        "onnx" | "mlmodel" => head.first().is_none_or(|&b| b == 0x08),
        _ => true,
    }
}

/// A Core ML package's model file, inside the folder.
pub fn package_model(dir: &Path) -> PathBuf {
    let data = dir.join("Data/com.apple.CoreML");
    // The manifest names it; it's always model.mlmodel in packages Xcode and coremltools write.
    if let Ok(m) = std::fs::read(dir.join("Manifest.json")) {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&m) {
            let root = v.get("rootModelIdentifier").and_then(|r| r.as_str());
            if let Some(path) = root.and_then(|r| v.get("itemInfoEntries")?.get(r)?.get("path")?.as_str()) {
                if !path.contains("..") {
                    return data.join(path);
                }
            }
        }
    }
    data.join("model.mlmodel")
}

pub fn read(path: &Path) -> Result<Tree, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    if path.is_dir() && lower.ends_with(".mlpackage") {
        let mut t = coreml(&package_model(path), &name)?;
        t.facts[0].1 = format!("{} (package)", t.facts[0].1);
        return Ok(t);
    }
    match lower.rsplit('.').next().unwrap_or("") {
        "gguf" => gguf(path, &name),
        "safetensors" => safetensors(path, &name),
        "onnx" => onnx(path, &name),
        "mlmodel" => coreml(path, &name),
        _ => Err("Not a model file Filescape can read".into()),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "4096 × 11008".
fn shape(dims: &[u64]) -> String {
    if dims.is_empty() { "scalar".into() } else { dims.iter().map(u64::to_string).collect::<Vec<_>>().join(" × ") }
}

/// Tensors in a tree by their dotted names ("model.layers.0.mlp.up_proj.weight"), each group
/// saying how many tensors and bytes are under it. Numbered parts sort as numbers.
struct Tensors {
    root: TNode,
    count: usize,
}

#[derive(Default)]
struct TNode {
    kids: Vec<(String, TNode)>,
    leaf: Option<String>,
    bytes: u64,
    tensors: usize,
}

impl Tensors {
    fn new() -> Tensors {
        Tensors { root: TNode::default(), count: 0 }
    }

    fn add(&mut self, name: &str, value: String, bytes: u64) {
        self.count += 1;
        if self.count > MAX_TENSORS {
            return;
        }
        let mut n = &mut self.root;
        n.bytes += bytes;
        n.tensors += 1;
        for part in name.split('.') {
            let i = match n.kids.iter().position(|(k, _)| k == part) {
                Some(i) => i,
                None => {
                    n.kids.push((part.to_string(), TNode::default()));
                    n.kids.len() - 1
                }
            };
            n = &mut n.kids[i].1;
            n.bytes += bytes;
            n.tensors += 1;
        }
        n.leaf = Some(value);
    }

    fn node(self, key: &str) -> Node {
        fn build(key: String, mut t: TNode) -> Node {
            if t.kids.is_empty() {
                return Node::leaf(key, t.leaf.unwrap_or_default(), Shape::Text);
            }
            if t.kids.iter().all(|k| k.0.parse::<u64>().is_ok()) {
                t.kids.sort_by_key(|k| k.0.parse::<u64>().unwrap_or(0));
            }
            let value = format!("{}, {}", plural(t.tensors, "tensor", "tensors"), crate::scan::human(t.bytes));
            let mut kids: Vec<Node> = t.kids.into_iter().map(|(k, v)| build(k, v)).collect();
            if let Some(l) = t.leaf {
                kids.insert(0, Node::leaf("(itself)", l, Shape::Text));
            }
            Node::group(key, Some(value), kids)
        }
        let count = self.count;
        let mut n = build(key.to_string(), self.root);
        if count > MAX_TENSORS {
            n.value = format!("{} ({} listed)", plural(count, "tensor", "tensors"), grouped(MAX_TENSORS as u64));
        }
        n
    }
}

// ---------- GGUF ----------

fn gguf(path: &Path, name: &str) -> Result<Tree, String> {
    let h = crate::gguf::read(path, true).map_err(|e| e.to_string())?;
    let info = crate::models::info_of(&h);
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("GGUF model (version {})", h.version))];
    let mut put = |k: &'static str, v: Option<String>| {
        if let Some(v) = v {
            facts.push((k, v));
        }
    };
    put("Name", info.name.clone());
    put("Family", info.arch.clone());
    put("Size", info.params.clone());
    put("Weights", info.quant.clone());
    put("Context", info.context.map(|c| format!("{} tokens", grouped(c))));
    let total: u64 = h.tensors.iter().map(|t| t.elements()).sum();
    if info.params.is_none() && total > 0 {
        facts.push(("Size", format!("{} parameters", crate::models::params_label(total))));
    }
    facts.push(("Tensors", grouped(h.tensors.len() as u64)));
    if let Some(n) = h.get("tokenizer.ggml.tokens").and_then(|v| v.len()) {
        facts.push(("Vocabulary", format!("{} tokens", grouped(n))));
    }
    if h.get("tokenizer.chat_template").is_some() {
        facts.push(("Chat template", "Included".into()));
    }
    if info.companion {
        facts.push(("Add-on", "Goes with a model (a vision projector or adapter); it doesn't run alone".into()));
    }
    // Weight types, largest share first.
    let mut types: Vec<(&'static str, u64, usize)> = Vec::new();
    for t in &h.tensors {
        let n = crate::gguf::type_name(t.kind);
        match types.iter_mut().find(|x| x.0 == n) {
            Some(x) => {
                x.1 += t.bytes;
                x.2 += 1;
            }
            None => types.push((n, t.bytes, 1)),
        }
    }
    types.sort_by(|a, b| b.1.cmp(&a.1));
    let mut tensors = Tensors::new();
    for t in &h.tensors {
        // GGUF keeps the innermost dimension first; shown outermost first, as elsewhere.
        let dims: Vec<u64> = t.dims.iter().rev().copied().collect();
        tensors.add(&t.name, format!("{} · {} · {}", crate::gguf::type_name(t.kind), shape(&dims), crate::scan::human(t.bytes)), t.bytes);
    }
    let meta: Vec<Node> = h.meta.iter().map(|(k, v)| Node::leaf(k.clone(), v.show(), if matches!(v, crate::gguf::Value::Str(_)) { Shape::Text } else { Shape::Number })).collect();
    let mut nodes = vec![Node::group("Metadata", None, meta)];
    // A vocabulary-only file has no tensors.
    if tensors.count > 0 {
        let kinds = types.iter().map(|(n, b, c)| Node::leaf(*n, format!("{} · {}", plural(*c, "tensor", "tensors"), crate::scan::human(*b)), Shape::Number)).collect();
        nodes.push(Node::group("Weight types", None, kinds));
        nodes.push(tensors.node("Tensors"));
    }
    Ok(Tree::made(name, nodes, facts))
}

// ---------- safetensors ----------

fn dtype_bytes(t: &str) -> f64 {
    match t {
        "F64" | "I64" | "U64" => 8.0,
        "F32" | "I32" | "U32" => 4.0,
        "F16" | "BF16" | "I16" | "U16" => 2.0,
        "F4" | "F4_E2M1" => 0.5,
        _ => 1.0,
    }
}

fn safetensors(path: &Path, name: &str) -> Result<Tree, String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let file_len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut b8 = [0u8; 8];
    f.read_exact(&mut b8).map_err(|_| "Too short to be a safetensors file".to_string())?;
    let len = u64::from_le_bytes(b8);
    if len > 100 << 20 || len + 8 > file_len {
        return Err("The header's length doesn't fit the file: it isn't a safetensors file, or it's damaged".into());
    }
    let mut b = vec![0u8; len as usize];
    f.read_exact(&mut b).map_err(|e| e.to_string())?;
    let json: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&b).map_err(|e| format!("Couldn't read the header: {e}"))?;
    let mut meta = Vec::new();
    let mut tensors = Tensors::new();
    let mut total = 0u64;
    let mut types: Vec<(String, u64)> = Vec::new();
    let mut names: Vec<&String> = json.keys().filter(|k| *k != "__metadata__").collect();
    names.sort_by(|a, b| natural(a, b));
    for k in names {
        let t = &json[k];
        let dtype = t.get("dtype").and_then(|d| d.as_str()).unwrap_or("?").to_string();
        let dims: Vec<u64> = t.get("shape").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
        let n: u64 = dims.iter().product();
        let bytes = match t.get("data_offsets").and_then(|o| o.as_array()).map(|o| o.iter().filter_map(|x| x.as_u64()).collect::<Vec<_>>()) {
            Some(o) if o.len() == 2 && o[1] >= o[0] => o[1] - o[0],
            _ => (n as f64 * dtype_bytes(&dtype)) as u64,
        };
        total += n;
        match types.iter_mut().find(|x| x.0 == dtype) {
            Some(x) => x.1 += bytes,
            None => types.push((dtype.clone(), bytes)),
        }
        tensors.add(k, format!("{dtype} · {} · {}", shape(&dims), crate::scan::human(bytes)), bytes);
    }
    if let Some(m) = json.get("__metadata__").and_then(|m| m.as_object()) {
        for (k, v) in m {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            let s = if s.chars().count() > 300 { format!("{}… ({} characters)", s.chars().take(300).collect::<String>(), s.chars().count()) } else { s };
            meta.push(Node::leaf(k.clone(), s, Shape::Text));
        }
    }
    types.sort_by(|a, b| b.1.cmp(&a.1));
    let all: u64 = types.iter().map(|t| t.1).sum::<u64>().max(1);
    let mut facts: Vec<(&'static str, String)> = vec![("Format", "safetensors weights".into()), ("Tensors", grouped(tensors.count as u64))];
    if total > 0 {
        facts.push(("Parameters", format!("{} ({})", crate::models::params_label(total), grouped(total))));
    }
    if !types.is_empty() {
        facts.push(("Precision", types.iter().take(3).map(|(t, b)| format!("{t} {}%", (b * 100 / all).max(1))).collect::<Vec<_>>().join(", ")));
    }
    if let Some(fmt) = json.get("__metadata__").and_then(|m| m.get("format")).and_then(|f| f.as_str()) {
        facts.push(("Saved by", match fmt { "pt" => "PyTorch".into(), "tf" => "TensorFlow".into(), "flax" => "Flax (JAX)".into(), "mlx" => "MLX".into(), o => o.to_string() }));
    }
    let mut nodes = Vec::new();
    if !meta.is_empty() {
        nodes.push(Node::group("Metadata", None, meta));
    }
    let kinds = types.iter().map(|(t, b)| Node::leaf(t.clone(), crate::scan::human(*b), Shape::Number)).collect();
    nodes.push(Node::group("Weight types", None, kinds));
    nodes.push(tensors.node("Tensors"));
    Ok(Tree::made(name, nodes, facts))
}

/// Names compared with runs of digits as numbers ("layers.2" before "layers.10").
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |s: &str| -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let d = c.is_ascii_digit();
            match out.last_mut() {
                Some((was, run)) if *was == d => run.push(c),
                _ => out.push((d, c.to_string())),
            }
        }
        out
    };
    let (x, y) = (split(a), split(b));
    for (p, q) in x.iter().zip(&y) {
        let o = if p.0 && q.0 { p.1.len().cmp(&q.1.len()).then_with(|| p.1.cmp(&q.1)) } else { p.1.cmp(&q.1) };
        if o.is_ne() {
            return o;
        }
    }
    x.len().cmp(&y.len())
}

// ---------- Protocol buffers (ONNX, Core ML) ----------

/// A protobuf message read from a file field by field, skipping what isn't wanted (the weights)
/// without reading it.
struct Pb {
    r: BufReader<std::fs::File>,
    pos: u64,
    len: u64,
}

/// One field's value: a number, or the span of a length-delimited field.
enum Val {
    Num(u64),
    Len(u64),
}

const MAX_DEPTH: usize = 32;

impl Pb {
    fn open(path: &Path) -> Result<Pb, String> {
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        Ok(Pb { r: BufReader::with_capacity(1 << 16, f), pos: 0, len })
    }

    fn byte(&mut self) -> Option<u8> {
        let mut b = [0u8];
        self.r.read_exact(&mut b).ok()?;
        self.pos += 1;
        Some(b[0])
    }

    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn goto(&mut self, to: u64) -> Option<()> {
        if to < self.pos || to > self.len {
            return None;
        }
        self.r.seek_relative((to - self.pos) as i64).ok()?;
        self.pos = to;
        Some(())
    }

    /// Bytes of a length-delimited field the callback was handed; long ones are cut at `cap`.
    fn bytes(&mut self, n: u64, cap: u64) -> Option<Vec<u8>> {
        let mut b = vec![0u8; n.min(cap) as usize];
        self.r.read_exact(&mut b).ok()?;
        self.pos += b.len() as u64;
        Some(b)
    }

    fn string(&mut self, n: u64) -> String {
        self.bytes(n, 4096).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    /// Every field from here to `end`: `f(self, field number, value)`. After each, whatever the
    /// callback didn't read of a length-delimited field is skipped.
    fn fields(&mut self, end: u64, f: &mut dyn FnMut(&mut Pb, u64, Val) -> Option<()>) -> Option<()> {
        let end = end.min(self.len);
        while self.pos < end {
            let key = self.varint()?;
            let (field, wire) = (key >> 3, key & 7);
            match wire {
                0 => {
                    let v = self.varint()?;
                    f(self, field, Val::Num(v))?;
                }
                1 => {
                    let mut b = [0u8; 8];
                    self.r.read_exact(&mut b).ok()?;
                    self.pos += 8;
                    f(self, field, Val::Num(u64::from_le_bytes(b)))?;
                }
                5 => {
                    let mut b = [0u8; 4];
                    self.r.read_exact(&mut b).ok()?;
                    self.pos += 4;
                    f(self, field, Val::Num(u32::from_le_bytes(b) as u64))?;
                }
                2 => {
                    let n = self.varint()?;
                    let stop = self.pos.checked_add(n)?;
                    if stop > end {
                        return None;
                    }
                    f(self, field, Val::Len(n))?;
                    self.goto(stop)?;
                }
                _ => return None,
            }
        }
        Some(())
    }

    /// The end of a length-delimited field of `n` bytes starting here.
    fn end(&self, n: u64) -> u64 {
        self.pos + n
    }

    /// Repeated varints, packed or not.
    fn ints(&mut self, v: Val, out: &mut Vec<u64>) -> Option<()> {
        match v {
            Val::Num(x) => out.push(x),
            Val::Len(n) => {
                let end = self.end(n);
                while self.pos < end && out.len() < 64 {
                    out.push(self.varint()?);
                }
            }
        }
        Some(())
    }
}

/// Counts of names, in first-seen order, shown most common first.
#[derive(Default)]
struct Counts(Vec<(String, usize)>);

impl Counts {
    fn add(&mut self, k: &str) {
        match self.0.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += 1,
            None => self.0.push((k.to_string(), 1)),
        }
    }
    fn total(&self) -> usize {
        self.0.iter().map(|x| x.1).sum()
    }
    fn node(mut self, key: &str, one: &str, many: &str) -> Node {
        self.0.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let total = self.total();
        let value = format!("{} in {} kinds", plural(total, one, many), self.0.len());
        Node::group(key, Some(value), self.0.into_iter().map(|(k, n)| Node::leaf(k, grouped(n as u64), Shape::Number)).collect())
    }
}

// ---------- ONNX ----------

fn onnx_type(t: u64) -> &'static str {
    match t {
        1 => "float32",
        2 => "uint8",
        3 => "int8",
        4 => "uint16",
        5 => "int16",
        6 => "int32",
        7 => "int64",
        8 => "string",
        9 => "bool",
        10 => "float16",
        11 => "float64",
        12 => "uint32",
        13 => "uint64",
        14 => "complex64",
        15 => "complex128",
        16 => "bfloat16",
        17..=20 => "float8",
        21 => "uint4",
        22 => "int4",
        23 => "float4",
        _ => "unknown",
    }
}

fn onnx_bytes(t: u64) -> f64 {
    match t {
        11 | 7 | 13 | 14 => 8.0,
        1 | 6 | 12 => 4.0,
        10 | 16 | 4 | 5 => 2.0,
        15 => 16.0,
        21..=23 => 0.5,
        _ => 1.0,
    }
}

/// A graph input or output: "name: float32 [batch × 3 × 224 × 224]".
fn value_info(pb: &mut Pb, n: u64) -> Option<Node> {
    let end = pb.end(n);
    let mut name = String::new();
    let mut ty = String::new();
    pb.fields(end, &mut |pb, field, v| {
        match (field, v) {
            (1, Val::Len(n)) => name = pb.string(n),
            // TypeProto
            (2, Val::Len(n)) => {
                let end = pb.end(n);
                pb.fields(end, &mut |pb, field, v| {
                    if let (1, Val::Len(n)) = (field, v) {
                        // Tensor: elem_type, shape
                        let end = pb.end(n);
                        let mut elem = 0;
                        let mut dims: Vec<String> = Vec::new();
                        pb.fields(end, &mut |pb, field, v| {
                            match (field, v) {
                                (1, Val::Num(t)) => elem = t,
                                (2, Val::Len(n)) => {
                                    let end = pb.end(n);
                                    pb.fields(end, &mut |pb, field, v| {
                                        if let (1, Val::Len(n)) = (field, v) {
                                            let end = pb.end(n);
                                            let mut d = "?".to_string();
                                            pb.fields(end, &mut |pb, field, v| {
                                                match (field, v) {
                                                    (1, Val::Num(x)) => d = x.to_string(),
                                                    (2, Val::Len(n)) => d = pb.string(n),
                                                    _ => {}
                                                }
                                                Some(())
                                            })?;
                                            if dims.len() < 16 {
                                                dims.push(d);
                                            }
                                        }
                                        Some(())
                                    })?;
                                }
                                _ => {}
                            }
                            Some(())
                        })?;
                        ty = format!("{} [{}]", onnx_type(elem), dims.join(" × "));
                    }
                    Some(())
                })?;
            }
            _ => {}
        }
        Some(())
    })?;
    Some(Node::leaf(name, if ty.is_empty() { "(not a tensor)".to_string() } else { ty }, Shape::Text))
}

fn onnx(path: &Path, name: &str) -> Result<Tree, String> {
    let mut pb = Pb::open(path)?;
    let len = pb.len;
    let mut ir = None;
    let (mut producer, mut producer_ver) = (String::new(), String::new());
    let mut doc = String::new();
    let mut opsets: Vec<(String, u64)> = Vec::new();
    let mut meta: Vec<Node> = Vec::new();
    let mut graph_name = String::new();
    let mut ops = Counts::default();
    let mut inputs: Vec<Node> = Vec::new();
    let mut outputs: Vec<Node> = Vec::new();
    let mut weights = Tensors::new();
    let (mut params, mut wbytes) = (0u64, 0u64);
    let mut external = std::collections::BTreeSet::new();
    let mut init_names = std::collections::HashSet::new();
    let ok = pb.fields(len, &mut |pb, field, v| {
        match (field, v) {
            (1, Val::Num(x)) => ir = Some(x),
            (2, Val::Len(n)) => producer = pb.string(n),
            (3, Val::Len(n)) => producer_ver = pb.string(n),
            (6, Val::Len(n)) => doc = pb.string(n),
            (8, Val::Len(n)) => {
                let end = pb.end(n);
                let (mut d, mut ver) = (String::new(), 0);
                pb.fields(end, &mut |pb, field, v| {
                    match (field, v) {
                        (1, Val::Len(n)) => d = pb.string(n),
                        (2, Val::Num(x)) => ver = x,
                        _ => {}
                    }
                    Some(())
                })?;
                opsets.push((if d.is_empty() { "ai.onnx".into() } else { d }, ver));
            }
            (14, Val::Len(n)) => {
                let end = pb.end(n);
                let (mut k, mut val) = (String::new(), String::new());
                pb.fields(end, &mut |pb, field, v| {
                    match (field, v) {
                        (1, Val::Len(n)) => k = pb.string(n),
                        (2, Val::Len(n)) => val = pb.string(n),
                        _ => {}
                    }
                    Some(())
                })?;
                meta.push(Node::leaf(k, val, Shape::Text));
            }
            // The graph.
            (7, Val::Len(n)) => {
                let end = pb.end(n);
                pb.fields(end, &mut |pb, field, v| {
                    match (field, v) {
                        (1, Val::Len(n)) => {
                            // A node: just its operation (and domain), skipping its attributes.
                            let end = pb.end(n);
                            let (mut op, mut domain) = (String::new(), String::new());
                            pb.fields(end, &mut |pb, field, v| {
                                match (field, v) {
                                    (4, Val::Len(n)) => op = pb.string(n),
                                    (7, Val::Len(n)) => domain = pb.string(n),
                                    _ => {}
                                }
                                Some(())
                            })?;
                            ops.add(&if domain.is_empty() || domain == "ai.onnx" { op } else { format!("{domain}.{op}") });
                        }
                        (2, Val::Len(n)) => graph_name = pb.string(n),
                        (5, Val::Len(n)) => {
                            // A weight: its name, type and shape; its data is skipped.
                            let end = pb.end(n);
                            let (mut dims, mut ty, mut wname, mut loc) = (Vec::new(), 0, String::new(), None);
                            pb.fields(end, &mut |pb, field, v| {
                                match (field, v) {
                                    (1, v) => pb.ints(v, &mut dims)?,
                                    (2, Val::Num(t)) => ty = t,
                                    (8, Val::Len(n)) => wname = pb.string(n),
                                    (13, Val::Len(n)) => {
                                        let end = pb.end(n);
                                        let (mut k, mut val) = (String::new(), String::new());
                                        pb.fields(end, &mut |pb, field, v| {
                                            match (field, v) {
                                                (1, Val::Len(n)) => k = pb.string(n),
                                                (2, Val::Len(n)) => val = pb.string(n),
                                                _ => {}
                                            }
                                            Some(())
                                        })?;
                                        if k == "location" {
                                            loc = Some(val);
                                        }
                                    }
                                    _ => {}
                                }
                                Some(())
                            })?;
                            let count: u64 = dims.iter().product();
                            let bytes = (count as f64 * onnx_bytes(ty)) as u64;
                            params += count;
                            wbytes += bytes;
                            if let Some(l) = loc {
                                external.insert(l);
                            }
                            weights.add(&wname, format!("{} · {} · {}", onnx_type(ty), shape(&dims), crate::scan::human(bytes)), bytes);
                            init_names.insert(wname);
                        }
                        (11, Val::Len(n)) => {
                            if let Some(v) = value_info(pb, n) {
                                inputs.push(v);
                            }
                        }
                        (12, Val::Len(n)) => {
                            if let Some(v) = value_info(pb, n) {
                                outputs.push(v);
                            }
                        }
                        _ => {}
                    }
                    Some(())
                })?;
            }
            _ => {}
        }
        Some(())
    });
    if ok.is_none() && ops.total() == 0 && ir.is_none() {
        return Err("Couldn't read it as an ONNX model: it's damaged, or not one".into());
    }
    // Older models list their weights among the inputs too.
    inputs.retain(|i| !init_names.contains(&i.key));
    let mut facts: Vec<(&'static str, String)> = vec![("Format", "ONNX model".into())];
    if !producer.is_empty() {
        facts.push(("Made by", format!("{producer} {producer_ver}").trim().to_string()));
    }
    if let Some(ir) = ir {
        facts.push(("ONNX version", format!("IR {ir}")));
    }
    if let Some((_, v)) = opsets.iter().find(|o| o.0 == "ai.onnx") {
        facts.push(("Operator set", v.to_string()));
    }
    facts.push(("Operations", format!("{} in {} kinds", grouped(ops.total() as u64), ops.0.len())));
    if params > 0 {
        facts.push(("Parameters", format!("{} in {} weights ({})", crate::models::params_label(params), grouped(weights.count as u64), crate::scan::human(wbytes))));
    }
    if !external.is_empty() {
        facts.push(("Weights kept in", external.iter().take(3).cloned().collect::<Vec<_>>().join(", ")));
    }
    if ok.is_none() {
        facts.push(("Note", "Part of the file couldn't be read; what was read is shown".into()));
    }
    let mut nodes = Vec::new();
    if !graph_name.is_empty() {
        nodes.push(Node::leaf("Graph", graph_name, Shape::Text));
    }
    if !doc.is_empty() {
        nodes.push(Node::leaf("Description", doc, Shape::Text));
    }
    nodes.push(Node::group("Inputs", None, inputs));
    nodes.push(Node::group("Outputs", None, outputs));
    nodes.push(ops.node("Operations", "operation", "operations"));
    if weights.count > 0 {
        nodes.push(weights.node("Weights"));
    }
    if !opsets.is_empty() {
        nodes.push(Node::group("Operator sets", None, opsets.into_iter().map(|(d, v)| Node::leaf(d, v.to_string(), Shape::Number)).collect()));
    }
    if !meta.is_empty() {
        nodes.push(Node::group("Metadata", None, meta));
    }
    Ok(Tree::made(name, nodes, facts))
}

// ---------- Core ML ----------

fn coreml_kind(field: u64) -> &'static str {
    match field {
        200 => "Pipeline classifier",
        201 => "Pipeline regressor",
        202 => "Pipeline",
        300 => "Linear regressor",
        301 => "Support vector regressor",
        302 => "Tree ensemble regressor",
        303 => "Neural network regressor",
        304 => "Bayesian probit regressor",
        400 => "Linear classifier",
        401 => "Support vector classifier",
        402 => "Tree ensemble classifier",
        403 => "Neural network classifier",
        404 => "Nearest neighbours classifier",
        500 => "Neural network",
        501 => "Item similarity recommender",
        502 => "ML Program",
        555 => "Custom model",
        556 => "Linked model",
        600..=699 => "Feature engineering",
        900 => "Identity",
        2000 => "Text classifier",
        2001 => "Word tagger",
        2002 => "Vision feature print",
        2003 => "Sound analysis preprocessing",
        2004 => "Gazetteer",
        2005 => "Word embedding",
        2006 => "Audio feature print",
        _ => "Core ML model",
    }
}

/// A feature: "name: image 224 × 224" or "name: float32 array [1 × 512]".
fn feature(pb: &mut Pb, n: u64) -> Option<Node> {
    let end = pb.end(n);
    let (mut name, mut about, mut ty) = (String::new(), String::new(), String::new());
    pb.fields(end, &mut |pb, field, v| {
        match (field, v) {
            (1, Val::Len(n)) => name = pb.string(n),
            (2, Val::Len(n)) => about = pb.string(n),
            (3, Val::Len(n)) => {
                let end = pb.end(n);
                pb.fields(end, &mut |pb, field, v| {
                    match (field, v) {
                        (1, _) => ty = "integer".into(),
                        (2, _) => ty = "number".into(),
                        (3, _) => ty = "text".into(),
                        (6, _) => ty = "dictionary".into(),
                        (7, _) => ty = "sequence".into(),
                        (4, Val::Len(n)) => {
                            let end = pb.end(n);
                            let (mut w, mut h) = (0, 0);
                            pb.fields(end, &mut |_, field, v| {
                                match (field, v) {
                                    (1, Val::Num(x)) => w = x,
                                    (2, Val::Num(x)) => h = x,
                                    _ => {}
                                }
                                Some(())
                            })?;
                            ty = if w > 0 { format!("image {w} × {h}") } else { "image".into() };
                        }
                        (5, Val::Len(n)) => {
                            let end = pb.end(n);
                            let (mut dims, mut dt) = (Vec::new(), 0);
                            pb.fields(end, &mut |pb, field, v| {
                                match (field, v) {
                                    (1, v) => pb.ints(v, &mut dims)?,
                                    (2, Val::Num(x)) => dt = x,
                                    _ => {}
                                }
                                Some(())
                            })?;
                            let t = match dt {
                                65568 => "float32 ",
                                65600 => "float64 ",
                                65552 => "float16 ",
                                131104 => "int32 ",
                                131080 => "int8 ",
                                _ => "",
                            };
                            ty = if dims.is_empty() { format!("{t}array") } else { format!("{t}array [{}]", shape(&dims)) };
                        }
                        _ => {}
                    }
                    Some(())
                })?;
            }
            _ => {}
        }
        Some(())
    })?;
    let value = if about.is_empty() { ty } else { format!("{ty} ({about})") };
    Some(Node::leaf(name, value, Shape::Text))
}

/// Operations in an ML Program's blocks, nested blocks included.
fn mil_block(pb: &mut Pb, n: u64, ops: &mut Counts, depth: usize) -> Option<()> {
    if depth > MAX_DEPTH {
        return Some(());
    }
    let end = pb.end(n);
    pb.fields(end, &mut |pb, field, v| {
        if let (3, Val::Len(n)) = (field, v) {
            let end = pb.end(n);
            let mut ty = String::new();
            pb.fields(end, &mut |pb, field, v| {
                match (field, v) {
                    (1, Val::Len(n)) => ty = pb.string(n),
                    (4, Val::Len(n)) => mil_block(pb, n, ops, depth + 1)?,
                    _ => {}
                }
                Some(())
            })?;
            ops.add(&ty);
        }
        Some(())
    })
}

fn coreml(path: &Path, name: &str) -> Result<Tree, String> {
    let mut pb = Pb::open(path)?;
    let len = pb.len;
    let mut spec = None;
    let mut kind = None;
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    let mut meta: Vec<Node> = Vec::new();
    let mut facts_meta: Vec<(&'static str, String)> = Vec::new();
    let mut layers = 0usize;
    let mut ops = Counts::default();
    let mut functions = Vec::new();
    let ok = pb.fields(len, &mut |pb, field, v| {
        match (field, v) {
            (1, Val::Num(x)) => spec = Some(x),
            (2, Val::Len(n)) => {
                let end = pb.end(n);
                pb.fields(end, &mut |pb, field, v| {
                    match (field, v) {
                        (1, Val::Len(n)) => inputs.extend(feature(pb, n)),
                        (10, Val::Len(n)) => outputs.extend(feature(pb, n)),
                        (100, Val::Len(n)) => {
                            let end = pb.end(n);
                            pb.fields(end, &mut |pb, field, v| {
                                match (field, v) {
                                    (1, Val::Len(n)) => facts_meta.push(("Description", pb.string(n))),
                                    (2, Val::Len(n)) => facts_meta.push(("Version", pb.string(n))),
                                    (3, Val::Len(n)) => facts_meta.push(("Author", pb.string(n))),
                                    (4, Val::Len(n)) => facts_meta.push(("Licence", pb.string(n))),
                                    (100, Val::Len(n)) => {
                                        let end = pb.end(n);
                                        let (mut k, mut val) = (String::new(), String::new());
                                        pb.fields(end, &mut |pb, field, v| {
                                            match (field, v) {
                                                (1, Val::Len(n)) => k = pb.string(n),
                                                (2, Val::Len(n)) => val = pb.string(n),
                                                _ => {}
                                            }
                                            Some(())
                                        })?;
                                        meta.push(Node::leaf(k, val, Shape::Text));
                                    }
                                    _ => {}
                                }
                                Some(())
                            })?;
                        }
                        _ => {}
                    }
                    Some(())
                })?;
            }
            (f, Val::Len(n)) if f >= 200 => {
                kind = Some(f);
                let end = pb.end(n);
                match f {
                    // Neural networks: their layers, each counted.
                    303 | 403 | 500 => pb.fields(end, &mut |_, field, v| {
                        if let (1, Val::Len(_)) = (field, v) {
                            layers += 1;
                        }
                        Some(())
                    })?,
                    // An ML Program: functions, each with blocks of operations.
                    502 => pb.fields(end, &mut |pb, field, v| {
                        if let (2, Val::Len(n)) = (field, v) {
                            let end = pb.end(n);
                            pb.fields(end, &mut |pb, field, v| {
                                match (field, v) {
                                    (1, Val::Len(n)) => functions.push(pb.string(n)),
                                    (2, Val::Len(n)) => {
                                        let end = pb.end(n);
                                        pb.fields(end, &mut |pb, field, v| {
                                            if let (3, Val::Len(n)) = (field, v) {
                                                let end = pb.end(n);
                                                pb.fields(end, &mut |pb, field, v| {
                                                    if let (2, Val::Len(n)) = (field, v) {
                                                        mil_block(pb, n, &mut ops, 0)?;
                                                    }
                                                    Some(())
                                                })?;
                                            }
                                            Some(())
                                        })?;
                                    }
                                    _ => {}
                                }
                                Some(())
                            })?;
                        }
                        Some(())
                    })?,
                    _ => {}
                }
            }
            _ => {}
        }
        Some(())
    });
    if spec.is_none() || (ok.is_none() && kind.is_none()) {
        return Err("Couldn't read it as a Core ML model: it's damaged, or not one".into());
    }
    let mut facts: Vec<(&'static str, String)> = vec![("Format", "Core ML model".into())];
    if let Some(k) = kind {
        facts.push(("Kind", coreml_kind(k).into()));
    }
    if let Some(s) = spec {
        facts.push(("Specification", format!("version {s}")));
    }
    facts.extend(facts_meta.into_iter().filter(|f| !f.1.is_empty()));
    if layers > 0 {
        facts.push(("Layers", grouped(layers as u64)));
    }
    if ops.total() > 0 {
        facts.push(("Operations", format!("{} in {} kinds", grouped(ops.total() as u64), ops.0.len())));
    }
    if ok.is_none() {
        facts.push(("Note", "Part of the file couldn't be read; what was read is shown".into()));
    }
    let mut nodes = vec![Node::group("Inputs", None, inputs), Node::group("Outputs", None, outputs)];
    if !functions.is_empty() {
        nodes.push(Node::group("Functions", None, functions.into_iter().map(|f| Node::leaf(f, "", Shape::Text)).collect()));
    }
    if ops.total() > 0 {
        nodes.push(ops.node("Operations", "operation", "operations"));
    }
    if !meta.is_empty() {
        nodes.push(Node::group("Metadata", None, meta));
    }
    Ok(Tree::made(name, nodes, facts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact<'a>(t: &'a Tree, k: &str) -> &'a str {
        t.facts.iter().find(|f| f.0 == k).map(|f| f.1.as_str()).unwrap_or_else(|| panic!("no {k} in {:?}", t.facts))
    }

    fn child<'a>(n: &'a Node, k: &str) -> &'a Node {
        n.children.iter().find(|c| c.key == k).unwrap_or_else(|| panic!("no {k} under {}", n.key))
    }

    // Protobuf writing, for the tests.
    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }
    fn num(field: u64, v: u64) -> Vec<u8> {
        let mut o = Vec::new();
        varint(field << 3, &mut o);
        varint(v, &mut o);
        o
    }
    fn bytes(field: u64, b: &[u8]) -> Vec<u8> {
        let mut o = Vec::new();
        varint(field << 3 | 2, &mut o);
        varint(b.len() as u64, &mut o);
        o.extend(b);
        o
    }

    fn tensor_type(elem: u64, dims: &[&str]) -> Vec<u8> {
        let mut shape = Vec::new();
        for d in dims {
            let dim = match d.parse::<u64>() {
                Ok(x) => num(1, x),
                Err(_) => bytes(2, d.as_bytes()),
            };
            shape.extend(bytes(1, &dim));
        }
        let tensor = [num(1, elem), bytes(2, &shape)].concat();
        bytes(1, &tensor)
    }

    #[test]
    fn reads_onnx_graphs() {
        let dir = std::env::temp_dir().join(format!("fs-onnx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let node = |op: &str| bytes(1, &[bytes(1, b"x"), bytes(2, b"y"), bytes(4, op.as_bytes())].concat());
        // A weight with 1 MB of data that must be skipped, not read.
        let weight = [num(1, 512), num(1, 512), num(2, 1), bytes(8, b"fc.weight"), bytes(9, &vec![0u8; 1 << 20])].concat();
        let input = [bytes(1, b"pixels"), bytes(2, &tensor_type(1, &["batch", "3", "224", "224"]))].concat();
        let output = [bytes(1, b"logits"), bytes(2, &tensor_type(1, &["batch", "1000"]))].concat();
        let graph = [node("Conv"), node("Relu"), node("Conv"), bytes(2, b"main"), bytes(5, &weight), bytes(11, &input), bytes(12, &output)].concat();
        let model = [num(1, 8), bytes(2, b"pytorch"), bytes(3, b"2.1.0"), bytes(7, &graph), bytes(8, &[bytes(1, b""), num(2, 17)].concat())].concat();
        let p = dir.join("demo.onnx");
        std::fs::write(&p, &model).unwrap();
        assert!(signed("demo.onnx", &model));
        let t = read(&p).unwrap();
        assert_eq!(fact(&t, "Made by"), "pytorch 2.1.0");
        assert_eq!(fact(&t, "Operator set"), "17");
        assert_eq!(fact(&t, "Operations"), "3 in 2 kinds");
        assert!(fact(&t, "Parameters").starts_with("262K in 1 weights"));
        assert_eq!(child(&t.root, "Inputs").children[0].value, "float32 [batch × 3 × 224 × 224]");
        assert_eq!(child(&t.root, "Operations").children[0].key, "Conv");
        assert_eq!(child(&child(&t.root, "Weights"), "fc").children[0].value, "float32 · 512 × 512 · 1.0 MB");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_core_ml_models() {
        let dir = std::env::temp_dir().join(format!("fs-coreml-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let image = bytes(4, &[num(1, 299), num(2, 299)].concat());
        let array = bytes(5, &[bytes(1, &[1u8, 0x80, 0x08]), num(2, 65568)].concat());
        let desc = [
            bytes(1, &[bytes(1, b"image"), bytes(3, &image)].concat()),
            bytes(10, &[bytes(1, b"features"), bytes(3, &array)].concat()),
            bytes(100, &[bytes(3, b"Someone"), bytes(4, b"MIT")].concat()),
        ]
        .concat();
        // An ML Program: one function "main" with a block of three operations.
        let op = |t: &str| bytes(3, &bytes(1, t.as_bytes()));
        let block = [op("conv"), op("relu"), op("conv")].concat();
        let function = bytes(3, &[bytes(1, b"CoreML5"), bytes(2, &block)].concat());
        let program = bytes(2, &[bytes(1, b"main"), bytes(2, &function)].concat());
        let model = [num(1, 7), bytes(2, &desc), bytes(502, &[num(1, 1), program].concat())].concat();
        let pkg = dir.join("Demo.mlpackage");
        std::fs::create_dir_all(pkg.join("Data/com.apple.CoreML")).unwrap();
        std::fs::write(pkg.join("Data/com.apple.CoreML/model.mlmodel"), &model).unwrap();
        let t = read(&pkg).unwrap();
        assert_eq!(fact(&t, "Format"), "Core ML model (package)");
        assert_eq!(fact(&t, "Kind"), "ML Program");
        assert_eq!(fact(&t, "Author"), "Someone");
        assert_eq!(fact(&t, "Operations"), "3 in 2 kinds");
        assert_eq!(child(&t.root, "Inputs").children[0].value, "image 299 × 299");
        assert_eq!(child(&t.root, "Outputs").children[0].value, "float32 array [1 × 1024]");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_safetensors_and_gguf() {
        let dir = std::env::temp_dir().join(format!("fs-st-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let header = br#"{"__metadata__":{"format":"pt"},"model.layers.10.w":{"dtype":"BF16","shape":[4,4],"data_offsets":[64,96]},"model.layers.2.w":{"dtype":"BF16","shape":[4,8],"data_offsets":[0,64]}}"#;
        let mut b = (header.len() as u64).to_le_bytes().to_vec();
        b.extend(header);
        b.extend([0u8; 96]);
        let p = dir.join("m.safetensors");
        std::fs::write(&p, &b).unwrap();
        assert!(signed("m.safetensors", &b));
        let t = read(&p).unwrap();
        assert_eq!(fact(&t, "Saved by"), "PyTorch");
        assert_eq!(fact(&t, "Precision"), "BF16 100%");
        let layers = child(&child(&child(&t.root, "Tensors"), "model"), "layers");
        assert_eq!(layers.children[0].key, "2");
        assert_eq!(layers.children[1].children[0].value, "BF16 · 4 × 4 · 32 B");

        let p = dir.join("m.gguf");
        crate::gguf::write_test(&p, &[("general.architecture", "llama"), ("general.name", "Demo")], &[("llama.context_length", 4096)], &[("blk.0.attn_q.weight", &[64u64, 32][..], 0)], 0);
        let t = read(&p).unwrap();
        assert_eq!(fact(&t, "Name"), "Demo");
        assert_eq!(fact(&t, "Context"), "4,096 tokens");
        let q = child(&child(&child(&t.root, "Tensors"), "blk"), "0");
        assert_eq!(child(q, "attn_q").children[0].value, "F32 · 32 × 64 · 8.0 KB");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
