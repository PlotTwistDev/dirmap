//! How a model is compressed, and how far Filescape can go with it.
//!
//! Read only from what is already at hand: GGUF tensor types, and the small config files
//! publishers put beside safetensors weights (`config.json`'s `quantization_config` or MLX's
//! `quantization`, an older GPTQ `quantize_config.json`, LittleBit's `littlebit_config.json`).
//! Weights are never read.
//!
//! Recognising a format says nothing about running it: [`ladder`] keeps the steps apart
//! (identified, inspected, estimated, benchmarked, convertible, runs in Filescape), and a step is
//! only ticked when Filescape has actually done it for that model.

use crate::inspect::{How, Inspection};
use crate::models::{Format, Model};
use std::path::{Path, PathBuf};

/// The quantisation method a publisher's config names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Gptq,
    Awq,
    Exl2,
    Exl3,
    Mlx,
    BitsAndBytes,
    Hqq,
    CompressedTensors,
    Fp8,
    BitNet,
    LittleBit,
    /// Another method the config names (torchao, quanto, aqlm, ...): its name is kept.
    Other,
}

impl Method {
    pub fn label(self) -> &'static str {
        match self {
            Method::Gptq => "GPTQ",
            Method::Awq => "AWQ",
            Method::Exl2 => "EXL2",
            Method::Exl3 => "EXL3",
            Method::Mlx => "MLX",
            Method::BitsAndBytes => "bitsandbytes",
            Method::Hqq => "HQQ",
            Method::CompressedTensors => "compressed-tensors",
            Method::Fp8 => "FP8",
            Method::BitNet => "BitNet",
            Method::LittleBit => "LittleBit",
            Method::Other => "Other",
        }
    }

    /// What runs models saved this way, in a few words.
    pub fn runtime(self) -> &'static str {
        match self {
            Method::Gptq | Method::Awq | Method::CompressedTensors | Method::Fp8 | Method::BitsAndBytes | Method::Hqq => {
                "Python runtimes such as Transformers or vLLM, mostly on NVIDIA graphics cards"
            }
            Method::Exl2 | Method::Exl3 => "ExLlama, on NVIDIA or AMD graphics cards",
            Method::Mlx => "MLX, on Apple silicon Macs",
            Method::BitNet => "Microsoft's bitnet.cpp, or a GGUF build in llama.cpp",
            Method::LittleBit => "The research code only (PyTorch with CUDA)",
            Method::Other => "The runtime its publisher names",
        }
    }
}

/// A quantisation config beside a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub method: Method,
    /// The method's own name, as written (kept for [`Method::Other`]).
    pub name: String,
    /// Bits per weight the config states. Fractional for EXL2 (4.65) and BitNet (1.58).
    pub bits: Option<f32>,
    pub group_size: Option<u64>,
    /// Further detail worth showing: "NF4", "desc_act", "pack-quantized".
    pub detail: Option<String>,
    /// The file it was read from.
    pub file: &'static str,
}

impl Config {
    /// "GPTQ 4-bit", "EXL2 4.65-bit", "LittleBit".
    pub fn label(&self) -> String {
        let name = if self.method == Method::Other { self.name.clone() } else { self.method.label().to_string() };
        match self.bits {
            Some(b) => format!("{name} {}-bit", trim(b)),
            None => name,
        }
    }

    /// How many weights one stored number holds, for the number type `dtype`: GPTQ, AWQ and MLX
    /// pack several low-bit weights into each 32-bit integer, bitsandbytes and BitNet into bytes.
    /// None when the packing isn't known, so the weights can't be counted from the shapes.
    fn per_number(&self, dtype: &str) -> Option<u64> {
        let bits = self.bits? as f64;
        let per = |width: f64| (width / bits).floor().max(1.0) as u64;
        match (self.method, dtype) {
            (Method::Gptq | Method::Awq | Method::Mlx | Method::CompressedTensors, "I32" | "U32") => Some(per(32.0)),
            (Method::BitsAndBytes, "U8") if bits <= 4.0 => Some(2),
            (Method::BitNet, "U8" | "I8") => Some(4),
            (_, "I32" | "U32" | "U8" | "I8") if bits >= 8.0 => Some(1),
            (_, "F16" | "BF16" | "F32" | "F8_E4M3" | "F8_E5M2") => Some(1),
            _ => None,
        }
    }
}

fn trim(b: f32) -> String {
    let s = format!("{b:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The folder a model's publisher files are in: a Hugging Face blob's newest snapshot, or the
/// model file's own folder. None for Ollama's store, which holds no publisher files.
pub fn publisher_dir(first: &Path, ollama: bool) -> Option<PathBuf> {
    let dir = first.parent()?;
    if dir.file_name().is_some_and(|n| n == "blobs") {
        let snaps = dir.parent()?.join("snapshots");
        let newest = std::fs::read_dir(&snaps)
            .ok()?
            .flatten()
            .filter(|e| e.path().is_dir())
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
        return Some(newest.path());
    }
    (!ollama).then(|| dir.to_path_buf())
}

/// A JSON file of at most 1 MB.
fn small_json(p: &Path) -> Option<serde_json::Value> {
    let md = std::fs::metadata(p).ok()?;
    if !md.is_file() || md.len() > 1 << 20 {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// The quantisation config in `dir`, if there is one.
pub fn read_config(dir: &Path) -> Option<Config> {
    // LittleBit names its own file; its keys aren't documented, so only a stated effective
    // bit rate is taken from it.
    if let Some(j) = small_json(&dir.join("littlebit_config.json")) {
        let bits = num(&j, &["eff_bit", "effective_bits", "bpw"]);
        return Some(Config { method: Method::LittleBit, name: "LittleBit".into(), bits, group_size: None, detail: None, file: "littlebit_config.json" });
    }
    if dir.join("littlebit_config.json").is_file() {
        return Some(Config { method: Method::LittleBit, name: "LittleBit".into(), bits: None, group_size: None, detail: None, file: "littlebit_config.json" });
    }
    let config = small_json(&dir.join("config.json"));
    if let Some(c) = &config {
        if let Some(q) = c.get("quantization_config").filter(|q| q.is_object()) {
            return Some(from_quantization_config(q));
        }
        // mlx-lm writes a `quantization` block with bits and group size.
        if let Some(q) = c.get("quantization").filter(|q| q.is_object()) {
            return Some(Config {
                method: Method::Mlx,
                name: "MLX".into(),
                bits: num(q, &["bits"]),
                group_size: num(q, &["group_size"]).map(|g| g as u64),
                detail: None,
                file: "config.json",
            });
        }
    }
    // Older GPTQ tools wrote their settings to a file of their own.
    if let Some(q) = small_json(&dir.join("quantize_config.json")) {
        let method = match q.get("quant_method").and_then(|v| v.as_str()) {
            Some(m) if m.eq_ignore_ascii_case("awq") => Method::Awq,
            _ => Method::Gptq,
        };
        return Some(Config {
            method,
            name: method.label().into(),
            bits: num(&q, &["bits", "w_bit"]),
            group_size: num(&q, &["group_size", "q_group_size"]).map(|g| g as u64),
            detail: None,
            file: "quantize_config.json",
        });
    }
    // BitNet checkpoints may name their class without a quantisation block.
    if let Some(c) = &config
        && c["architectures"].as_array().is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|s| s.starts_with("BitNet"))))
    {
        return Some(Config { method: Method::BitNet, name: "BitNet".into(), bits: Some(1.58), group_size: None, detail: None, file: "config.json" });
    }
    None
}

fn from_quantization_config(q: &serde_json::Value) -> Config {
    let name = q.get("quant_method").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let method = match name.to_ascii_lowercase().as_str() {
        "gptq" => Method::Gptq,
        "awq" => Method::Awq,
        "exl2" => Method::Exl2,
        "exl3" => Method::Exl3,
        "bitsandbytes" => Method::BitsAndBytes,
        "hqq" => Method::Hqq,
        "compressed-tensors" | "compressed_tensors" => Method::CompressedTensors,
        "fp8" | "fbgemm_fp8" => Method::Fp8,
        "bitnet" => Method::BitNet,
        // mlx-lm also copies its settings here, without a method name.
        "" if q.get("bits").is_some() && q.get("group_size").is_some() => Method::Mlx,
        _ => Method::Other,
    };
    let mut bits = num(q, &["bits", "w_bit", "num_bits", "nbits"]);
    let mut detail = None;
    match method {
        Method::BitsAndBytes => {
            if q.get("load_in_4bit").and_then(|v| v.as_bool()) == Some(true) {
                bits = Some(4.0);
                detail = q.get("bnb_4bit_quant_type").and_then(|v| v.as_str()).map(|s| s.to_ascii_uppercase());
            } else if q.get("load_in_8bit").and_then(|v| v.as_bool()) == Some(true) {
                bits = Some(8.0);
            }
        }
        Method::CompressedTensors => {
            // The bits are inside the first config group's weights.
            bits = bits.or_else(|| {
                q.get("config_groups")?.as_object()?.values().find_map(|g| g.get("weights").and_then(|w| num(w, &["num_bits"])))
            });
            detail = q.get("format").and_then(|v| v.as_str()).map(str::to_string);
        }
        Method::Hqq => {
            bits = bits.or_else(|| find_num(q, "nbits", 3));
        }
        Method::Fp8 => bits = bits.or(Some(8.0)),
        Method::BitNet => bits = bits.or(Some(1.58)),
        Method::Gptq => {
            if q.get("desc_act").and_then(|v| v.as_bool()) == Some(true) {
                detail = Some("act-order".into());
            }
        }
        Method::Awq => detail = q.get("version").and_then(|v| v.as_str()).map(|s| s.to_ascii_uppercase()),
        _ => {}
    }
    Config {
        method,
        name: if name.is_empty() { method.label().to_string() } else { name },
        bits,
        group_size: num(q, &["group_size", "q_group_size"]).filter(|&g| g > 0.0).map(|g| g as u64),
        detail,
        file: "config.json",
    }
}

fn num(v: &serde_json::Value, keys: &[&str]) -> Option<f32> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_f64())).map(|x| x as f32).filter(|x| x.is_finite() && *x > 0.0)
}

/// A number under `key` anywhere up to `depth` levels down.
fn find_num(v: &serde_json::Value, key: &str, depth: u32) -> Option<f32> {
    if let Some(x) = num(v, &[key]) {
        return Some(x);
    }
    if depth == 0 {
        return None;
    }
    v.as_object()?.values().find_map(|c| find_num(c, key, depth - 1))
}

/// Tensors that hold a quantised layer's helpers (scales, zero points, group order), not
/// weights.
fn is_helper(name: &str) -> bool {
    const ENDS: [&str; 16] = [
        ".qzeros", ".scales", ".g_idx", ".biases", ".absmax", ".quant_map", ".nested_absmax", ".nested_quant_map", ".quant_state", ".weight_scale",
        ".weight_zero_point", ".weight_shape", ".weight_g_idx", ".q_scale", ".q_scale_max", ".q_groups",
    ];
    ENDS.iter().any(|e| name.ends_with(e)) || name.contains(".quant_state.") || name.ends_with(".q_invperm") || name.ends_with(".q_perm")
}

/// How many of the model's weights one tensor holds, unpacking packed formats. Some(0) for a
/// helper tensor; None when its packing isn't known (then no count is better than a wrong one).
pub fn weights_in(name: &str, dtype: &str, elements: u64, cfg: Option<&Config>) -> Option<u64> {
    let Some(cfg) = cfg else { return Some(elements) };
    if is_helper(name) {
        return Some(0);
    }
    if cfg.method == Method::LittleBit {
        // Factorised: what's stored isn't the original weights, in number or shape.
        return None;
    }
    if matches!(cfg.method, Method::Exl2 | Method::Exl3 | Method::Hqq | Method::Other) {
        // Variable-rate storage: what's stored isn't the original weight count.
        return match dtype {
            "F16" | "BF16" | "F32" if !name.contains("q_weight") => Some(elements),
            _ => None,
        };
    }
    Some(elements * cfg.per_number(dtype)?)
}

/// The original weight count over a model's tensors, as (name, dtype, elements).
pub fn count_weights<'a>(tensors: impl Iterator<Item = (&'a str, &'a str, u64)>, cfg: Option<&Config>) -> Option<u64> {
    let mut total = 0u64;
    for (name, dtype, n) in tensors {
        total += weights_in(name, dtype, n, cfg)?;
    }
    Some(total)
}

/// Broadly how small each weight is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// 16 or 32-bit floating point.
    Full,
    /// 6 to 8 bits.
    Eight,
    /// About 3.5 to 6 bits.
    Four,
    /// About 2 to 3.5 bits.
    Two,
    /// Ternary weights (-1, 0, +1): about 1.6 to 2 bits.
    Ternary,
    /// Under 2 bits, not ternary.
    OneBit,
    /// Under 1 bit per weight: factorised or shared storage.
    SubOneBit,
    Unknown,
}

impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Class::Full => "Full precision",
            Class::Eight => "8-bit class",
            Class::Four => "4-bit class",
            Class::Two => "2 to 3-bit class",
            Class::Ternary => "Ternary (1.58-bit)",
            Class::OneBit => "1-bit class",
            Class::SubOneBit => "Under 1 bit",
            Class::Unknown => "Unknown",
        }
    }

    pub fn of_bits(bits: f32) -> Class {
        match bits {
            b if b >= 12.0 => Class::Full,
            b if b >= 6.0 => Class::Eight,
            b if b >= 3.5 => Class::Four,
            b if b >= 2.0 => Class::Two,
            b if b >= 1.0 => Class::OneBit,
            b if b > 0.0 => Class::SubOneBit,
            _ => Class::Unknown,
        }
    }
}

/// Two tensors of one layer that look like a low-rank factor pair: [a, r] and [r, b] (either
/// way round), with r much smaller than a and b.
pub fn low_rank(d: &Inspection) -> Option<(usize, u64)> {
    use std::collections::HashMap;
    let mut by_layer: HashMap<&str, Vec<&[u64]>> = HashMap::new();
    for t in &d.tensors {
        // Quantisation helpers (scales, zero points) are thin too, but aren't factors.
        let float = matches!(t.kind.as_str(), "F32" | "F16" | "BF16");
        if t.shape.len() == 2 && float && !t.name.contains("lora_") && !is_helper(&t.name) {
            let parent = t.name.rsplit_once('.').map_or("", |(p, _)| p);
            by_layer.entry(parent).or_default().push(&t.shape);
        }
    }
    let mut pairs = 0usize;
    let mut rank = 0u64;
    for shapes in by_layer.values() {
        'found: for (i, a) in shapes.iter().enumerate() {
            for b in &shapes[i + 1..] {
                for r in [a[0], a[1]] {
                    let others: Vec<u64> = a.iter().chain(b.iter()).copied().filter(|&x| x != r).collect();
                    let shares = (a.contains(&r)) && (b.contains(&r));
                    if shares && others.len() == 2 && r >= 1 && others.iter().all(|&o| o >= 8 * r && o >= 256) {
                        pairs += 1;
                        rank = rank.max(r);
                        break 'found;
                    }
                }
            }
        }
    }
    (pairs >= 4).then_some((pairs, rank))
}

/// What is known about how a model is compressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Compression {
    /// "GGUF Q4_K_M", "GPTQ 4-bit", "BF16".
    pub method: String,
    pub method_how: How,
    /// Average bits per weight over the whole file, embeddings included.
    pub bits: Option<f32>,
    pub bits_how: How,
    pub class: Class,
    pub group_size: Option<u64>,
    /// The original weight count, when the packing is understood.
    pub weights: Option<u64>,
    /// Low-rank factor pairs found in the shapes: (pairs, largest rank).
    pub factorised: Option<(usize, u64)>,
    /// Of `weights`, those in the token embeddings and output layer, which most compression
    /// methods keep at higher precision.
    pub edge_weights: Option<u64>,
    pub config: Option<Config>,
    /// What runs it.
    pub runtime: &'static str,
}

/// How a model is compressed, from its inspection (and config, for safetensors).
pub fn of(m: &Model, d: &Inspection, cfg: Option<&Config>) -> Compression {
    let bytes: u64 = d.tensors.iter().map(|t| t.bytes).sum();
    let weights = count_weights(d.tensors.iter().map(|t| (t.name.as_str(), t.kind.as_str(), t.elements)), cfg).filter(|&n| n > 0);
    let measured = weights.filter(|_| bytes > 0).map(|n| (bytes as f64 * 8.0 / n as f64) as f32);
    let ternary = d.kinds.first().is_some_and(|k| k.kind.starts_with("TQ"));
    let (method, method_how, runtime) = match (m.format, cfg) {
        (Format::Gguf, _) => {
            let q = m.info.quant.clone().or_else(|| d.kinds.first().map(|k| k.kind.clone())).unwrap_or_else(|| "unknown type".into());
            (format!("GGUF {q}"), How::Verified, "llama.cpp, built into Filescape")
        }
        (_, Some(c)) => (c.label(), How::Documented, c.method.runtime()),
        (_, None) => {
            let main = d.kinds.first().map(|k| k.kind.clone()).or_else(|| m.info.quant.clone()).unwrap_or_else(|| "Unknown".into());
            (main, How::Verified, "Python runtimes such as Transformers; Filescape runs GGUF builds")
        }
    };
    let (bits, bits_how) = match (measured, cfg.and_then(|c| c.bits)) {
        (Some(b), _) => (Some(b), How::Calculated),
        (None, Some(b)) => (Some(b), How::Documented),
        _ => (None, How::Calculated),
    };
    let factorised = low_rank(d);
    let edge_weights = count_weights(
        d.tensors
            .iter()
            .filter(|t| matches!(crate::inspect::part_of(&t.name), crate::inspect::Part::Embeddings | crate::inspect::Part::Output))
            .map(|t| (t.name.as_str(), t.kind.as_str(), t.elements)),
        cfg,
    );
    let class = if cfg.is_some_and(|c| c.method == Method::LittleBit) || bits.is_some_and(|b| b < 1.0) {
        Class::SubOneBit
    } else if ternary || cfg.is_some_and(|c| c.method == Method::BitNet) {
        Class::Ternary
    } else {
        // The precision the publisher declares sets the class; the average (which counts scales and
        // layers kept at higher precision) is only used when nothing is declared.
        cfg.and_then(|c| c.bits).or(bits).map_or(Class::Unknown, Class::of_bits)
    };
    Compression {
        method,
        method_how,
        bits,
        bits_how,
        class,
        group_size: cfg.and_then(|c| c.group_size),
        weights,
        factorised,
        edge_weights,
        config: cfg.cloned(),
        runtime,
    }
}

/// Weight sizes at the usual precisions, before any overhead: (label, bits, bytes).
pub fn theoretical(weights: u64) -> [(&'static str, f32, u64); 4] {
    let at = |bits: f32| (weights as f64 * bits as f64 / 8.0) as u64;
    [("16-bit", 16.0, at(16.0)), ("8-bit", 8.0, at(8.0)), ("4-bit", 4.0, at(4.0)), ("2-bit", 2.0, at(2.0))]
}

/// What LittleBit's published method would make of these weights at 0.1 bits per weight, with
/// the embeddings and output layer left at 16 bits as its paper does (Llama 2 13B: about 0.8 GB,
/// the paper's "under 0.9 GB"). A research reference: nothing can make or run one here.
pub fn research_size(weights: u64, edge: u64) -> u64 {
    let edge = edge.min(weights);
    edge * 2 + ((weights - edge) as f64 * 0.1 / 8.0) as u64
}

/// One step of what Filescape can do with a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Identify,
    Inspect,
    Estimate,
    Benchmark,
    Convert,
    Run,
}

impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Step::Identify => "Identified",
            Step::Inspect => "Inspected",
            Step::Estimate => "Memory estimated",
            Step::Benchmark => "Benchmarked",
            Step::Convert => "Can convert",
            Step::Run => "Runs in Filescape",
        }
    }

    /// The same step, not done.
    pub fn missing(self) -> &'static str {
        match self {
            Step::Identify => "Not identified",
            Step::Inspect => "Not inspected",
            Step::Estimate => "No memory estimate",
            Step::Benchmark => "Not benchmarked",
            Step::Convert => "Can't convert",
            Step::Run => "Doesn't run in Filescape",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rung {
    pub step: Step,
    pub done: bool,
    /// Why, in a sentence.
    pub why: String,
}

/// Number types Filescape's llama.cpp doesn't know (from another fork, such as bitnet.cpp).
pub fn unknown_kinds(d: &Inspection) -> bool {
    d.kinds.iter().any(|k| k.kind == "unknown")
}

/// Each step, done or not, and why. `benchmarked` when the Lab has measured this model.
pub fn ladder(m: &Model, d: Option<&Inspection>, c: Option<&Compression>, benchmarked: bool) -> Vec<Rung> {
    let mut v = Vec::new();
    let mut push = |step, done, why: String| v.push(Rung { step, done, why });
    let identified = m.format != Format::Other || c.is_some_and(|c| c.config.is_some());
    push(
        Step::Identify,
        identified,
        if identified { format!("A {} model{}.", m.format.label(), c.map(|c| format!(", stored as {}", c.method)).unwrap_or_default()) } else { "Filescape doesn't recognise this format.".into() },
    );
    let inspected = d.is_some_and(|d| d.unread.is_none() && !d.tensors.is_empty());
    push(
        Step::Inspect,
        inspected,
        match d.and_then(|d| d.unread.clone()) {
            Some(why) => why,
            None if inspected => "Its tensors and settings were read from the file.".into(),
            None => "Not inspected yet.".into(),
        },
    );
    let estimated = d.is_some_and(|d| d.shape.kv_per_token(2.0).is_some()) && m.size > 0;
    push(
        Step::Estimate,
        estimated,
        if estimated { "Its memory needs at each context length are worked out in Will it run?.".into() } else { "Its layer and head counts aren't known, so memory can't be worked out.".into() },
    );
    push(
        Step::Benchmark,
        benchmarked,
        if benchmarked { "The Lab has measured its speed on this computer.".into() } else { "Not measured on this computer. The Lab's Speed page can test it.".into() },
    );
    let odd = d.is_some_and(unknown_kinds);
    let runnable = m.runnable() && !odd;
    let shrinkable = runnable && c.and_then(|c| c.bits).is_none_or(|b| b > 3.5);
    push(
        Step::Convert,
        shrinkable,
        if shrinkable {
            "Optimise size can make a smaller GGUF copy (Professional).".into()
        } else if runnable {
            "It's already stored small; shrinking further would cost a lot of quality.".into()
        } else if m.format == Format::Gguf {
            "Filescape's llama.cpp can't read this file, so it can't convert it.".into()
        } else {
            format!("Filescape converts GGUF models only. Look for a GGUF build of this model instead of converting the {} files.", m.format.label())
        },
    );
    push(
        Step::Run,
        runnable,
        if runnable {
            "Ask AI and the Lab can load it.".into()
        } else if odd {
            "It uses a number type this version of llama.cpp doesn't know, such as the I2_S of Microsoft's bitnet.cpp.".into()
        } else if m.format == Format::Gguf && m.info.companion {
            "It's an add-on (a vision projector or adapter) that goes with another model.".into()
        } else if m.format == Format::Gguf {
            "Some of its files are missing or only in the cloud.".into()
        } else {
            format!("Filescape runs GGUF models only. This one needs {}.", c.map_or("another runtime", |c| c.runtime))
        },
    );
    v
}

/// What a model's licence allows for commercial use, from its id or name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commercial {
    Allowed,
    /// Allowed under conditions (user caps, acceptable-use rules, attribution of the model).
    Conditions,
    NotAllowed,
    Unknown,
}

impl Commercial {
    pub fn label(self) -> &'static str {
        match self {
            Commercial::Allowed => "Allowed",
            Commercial::Conditions => "Allowed, with conditions",
            Commercial::NotAllowed => "Not allowed",
            Commercial::Unknown => "Unknown: read the licence",
        }
    }
}

/// Only well-known licence ids are judged; anything else is Unknown, never a guess.
pub fn commercial(licence: &str) -> Commercial {
    let l = licence.to_ascii_lowercase();
    let l = l.trim();
    if l.contains("-nc") || l.contains("noncommercial") || l.contains("non-commercial") || l.contains("research") {
        return Commercial::NotAllowed;
    }
    const OPEN: [&str; 12] = ["apache-2.0", "apache 2.0", "mit", "bsd-2-clause", "bsd-3-clause", "cc-by-4.0", "cc-by-sa-4.0", "cc0-1.0", "unlicense", "isc", "mpl-2.0", "openmdw"];
    if OPEN.iter().any(|o| l == *o || l.starts_with(&format!("{o} ")) || l.ends_with(&format!("({o})"))) {
        return Commercial::Allowed;
    }
    const CONDITIONS: [&str; 7] = ["llama", "gemma", "openrail", "qwen", "deepseek", "falcon", "tongyi"];
    if CONDITIONS.iter().any(|c| l.contains(c)) {
        return Commercial::Conditions;
    }
    Commercial::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("filescape-compress-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_the_usual_configs() {
        let d = dir("gptq");
        std::fs::write(d.join("config.json"), r#"{"architectures":["LlamaForCausalLM"],"quantization_config":{"quant_method":"gptq","bits":4,"group_size":128,"desc_act":true}}"#).unwrap();
        let c = read_config(&d).unwrap();
        assert_eq!((c.method, c.bits, c.group_size), (Method::Gptq, Some(4.0), Some(128)));
        assert_eq!(c.label(), "GPTQ 4-bit");

        std::fs::write(d.join("config.json"), r#"{"quantization":{"group_size":64,"bits":4}}"#).unwrap();
        assert_eq!(read_config(&d).unwrap().method, Method::Mlx);

        std::fs::write(d.join("config.json"), r#"{"quantization_config":{"quant_method":"exl2","bits":4.65,"head_bits":6}}"#).unwrap();
        assert_eq!(read_config(&d).unwrap().label(), "EXL2 4.65-bit");

        std::fs::write(d.join("config.json"), r#"{"quantization_config":{"quant_method":"bitsandbytes","load_in_4bit":true,"bnb_4bit_quant_type":"nf4"}}"#).unwrap();
        let c = read_config(&d).unwrap();
        assert_eq!((c.method, c.bits, c.detail.as_deref()), (Method::BitsAndBytes, Some(4.0), Some("NF4")));

        std::fs::write(d.join("config.json"), r#"{"quantization_config":{"quant_method":"compressed-tensors","format":"pack-quantized","config_groups":{"group_0":{"weights":{"num_bits":4}}}}}"#).unwrap();
        assert_eq!(read_config(&d).unwrap().bits, Some(4.0));

        std::fs::write(d.join("config.json"), r#"{"architectures":["BitNetForCausalLM"],"quantization_config":{"quant_method":"bitnet"}}"#).unwrap();
        assert_eq!(read_config(&d).unwrap().label(), "BitNet 1.58-bit");

        std::fs::write(d.join("config.json"), r#"{"architectures":["LlamaForCausalLM"],"torch_dtype":"float16"}"#).unwrap();
        assert!(read_config(&d).is_none());
        std::fs::write(d.join("quantize_config.json"), r#"{"bits":4,"group_size":128}"#).unwrap();
        assert_eq!(read_config(&d).unwrap().method, Method::Gptq);

        std::fs::write(d.join("littlebit_config.json"), r#"{"eff_bit":0.1}"#).unwrap();
        let c = read_config(&d).unwrap();
        assert_eq!((c.method, c.bits), (Method::LittleBit, Some(0.1)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn counts_packed_weights() {
        let gptq = Config { method: Method::Gptq, name: "gptq".into(), bits: Some(4.0), group_size: Some(128), detail: None, file: "config.json" };
        // A 4096 x 4096 layer: qweight packs 8 weights per I32.
        let tensors = [("l.q_proj.qweight", "I32", 512 * 4096), ("l.q_proj.qzeros", "I32", 32 * 512), ("l.q_proj.scales", "F16", 32 * 4096), ("l.q_proj.g_idx", "I32", 4096), ("embed.weight", "F16", 1000)];
        assert_eq!(count_weights(tensors.iter().map(|(a, b, c)| (*a, *b, *c as u64)), Some(&gptq)), Some(4096 * 4096 + 1000));
        // Unpacked, the same tensors would be miscounted.
        assert_ne!(count_weights(tensors.iter().map(|(a, b, c)| (*a, *b, *c as u64)), None), Some(4096 * 4096 + 1000));
        // EXL2 packs at varying rates: no count rather than a wrong one.
        let exl2 = Config { method: Method::Exl2, ..gptq.clone() };
        assert_eq!(count_weights([("l.q_weight", "I32", 100u64)].into_iter(), Some(&exl2)), None);
    }

    #[test]
    fn research_reference_matches_the_paper() {
        // Llama 2 13B: 13.0B weights, 2 x 32,000 x 5,120 in embeddings and output.
        let edge = 2 * 32_000 * 5_120;
        let gb = research_size(13_015_864_320, edge) as f64 / 1e9;
        assert!(gb > 0.7 && gb < 0.9, "{gb}");
        assert_eq!(theoretical(13_000_000_000)[0].2, 26_000_000_000);
    }

    #[test]
    fn classes_and_licences() {
        assert_eq!(Class::of_bits(16.0), Class::Full);
        assert_eq!(Class::of_bits(4.85), Class::Four);
        assert_eq!(Class::of_bits(2.6), Class::Two);
        assert_eq!(Class::of_bits(0.1), Class::SubOneBit);
        assert_eq!(commercial("apache-2.0"), Commercial::Allowed);
        assert_eq!(commercial("MIT"), Commercial::Allowed);
        assert_eq!(commercial("cc-by-nc-4.0"), Commercial::NotAllowed);
        assert_eq!(commercial("llama3.1"), Commercial::Conditions);
        assert_eq!(commercial("gemma"), Commercial::Conditions);
        assert_eq!(commercial("other"), Commercial::Unknown);
    }
}
