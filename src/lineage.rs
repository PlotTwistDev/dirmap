//! Where a model came from and what was done to it: the model it was made from, the changes its
//! files declare (fine-tuned, merged, LoRA, quantised, distilled, pruned, converted, refusal
//! changes), and Filescape's own record of the changes it made itself.
//!
//! Every claim says where it comes from, strongest first: Filescape's own record, the model file,
//! the publisher's files beside it, and last its name. A name is never taken as proof: a file
//! called "abliterated" may not be, and a modified model may have an ordinary name.
//!
//! Filescape's record is a small JSON file beside the model (`<model file>.lineage.json`, or
//! `filescape_lineage.json` in a model's own folder). Each model Filescape makes copies its
//! source's history and adds one step, so the history reads from the original to this model.

use crate::gguf;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Where a lineage claim comes from, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Basis {
    /// Filescape's own record of a change it made.
    Record,
    /// Written in the model file's metadata.
    File,
    /// Stated in the publisher's files beside the model (README, adapter or merge settings).
    Publisher,
    /// Only words in the model's name.
    Name,
}

impl Basis {
    pub fn label(self) -> &'static str {
        match self {
            Basis::Record => "Filescape",
            Basis::File => "file",
            Basis::Publisher => "publisher",
            Basis::Name => "name only",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Basis::Record => "Filescape made this change itself and recorded it beside the model.",
            Basis::File => "Written in the model file's own metadata by whoever made it. Not checked against the weights.",
            Basis::Publisher => "Stated in the publisher's files beside the model (README, adapter or merge settings). Not checked against the weights.",
            Basis::Name => "Only suggested by the model's name. Names are often wrong, so treat this as a guess.",
        }
    }
}

/// A kind of change made to a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    FineTuned,
    Merged,
    Adapter,
    Quantised,
    Distilled,
    Pruned,
    Converted,
    /// Changed to refuse less (abliterated, "uncensored", orthogonalised, or Filescape's
    /// targeted false-refusal reduction).
    Refusals,
}

impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Change::FineTuned => "Fine-tuned",
            Change::Merged => "Merged",
            Change::Adapter => "LoRA adapter",
            Change::Quantised => "Quantised",
            Change::Distilled => "Distilled",
            Change::Pruned => "Pruned",
            Change::Converted => "Converted",
            Change::Refusals => "Refusals changed",
        }
    }

    pub fn explain(self) -> &'static str {
        match self {
            Change::FineTuned => "Trained further on new examples, which changes how it answers.",
            Change::Merged => "Made by combining the weights of two or more models.",
            Change::Adapter => "A LoRA adapter: a small add-on trained for one base model, or a model with one merged in.",
            Change::Quantised => "Its numbers are stored with fewer bits, so it's smaller and faster but may be a little less accurate.",
            Change::Distilled => "A smaller model trained to imitate a larger one.",
            Change::Pruned => "Parts of the model (layers or weights) were removed to make it smaller.",
            Change::Converted => "Converted from another format without changing its weights.",
            Change::Refusals => "Changed to decline fewer requests. It may answer requests the original would decline.",
        }
    }
}

/// One declared change.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub change: Change,
    /// More about it, such as the merge method or the adapter's rank. May be empty.
    pub detail: String,
    pub from: Basis,
}

/// A model this one was made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Parent {
    pub name: String,
    pub link: Option<String>,
    pub from: Basis,
}

/// One step in Filescape's record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// What was done, such as "false-refusal-reduction" or "quantise".
    pub operation: String,
    /// When, as RFC 3339.
    pub date: String,
    /// The Filescape version that did it.
    pub app: String,
    /// The model it started from.
    pub source: Source,
    /// The settings it used, as shown to the user.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    /// Measured results, such as evaluation scores before and after.
    #[serde(default)]
    pub results: BTreeMap<String, String>,
}

/// The model a step started from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    #[serde(default)]
    pub path: String,
    /// SHA-256 of the source's file, when it was worked out.
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub licence: String,
}

/// Filescape's record of how it made a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// Always "filescape-lineage".
    pub format: String,
    pub version: u32,
    /// Made by an experimental Workshop operation that hasn't been fully validated.
    #[serde(default)]
    pub experimental: bool,
    /// Size of the model file it describes when written, to notice a record that's been copied
    /// beside another file.
    #[serde(default)]
    pub size: u64,
    /// Oldest first.
    pub steps: Vec<Step>,
}

pub const RECORD_FORMAT: &str = "filescape-lineage";

impl Record {
    /// A record for a new model made from `source` (whose own record, if any, is carried over).
    pub fn derived(source_record: Option<&Record>, step: Step, experimental: bool) -> Record {
        let mut steps = source_record.map(|r| r.steps.clone()).unwrap_or_default();
        steps.push(step);
        Record { format: RECORD_FORMAT.into(), version: 1, experimental: experimental || source_record.is_some_and(|r| r.experimental), size: 0, steps }
    }

    /// Writes the record beside `model` (a model file), noting the file's size.
    pub fn write(&self, model: &Path) -> std::io::Result<PathBuf> {
        let mut r = self.clone();
        r.size = std::fs::metadata(model)?.len();
        let path = record_path(model);
        let tmp = path.with_extension("json.part");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&r).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }
}

/// Where the record for a model file is kept.
pub fn record_path(model: &Path) -> PathBuf {
    let mut name = model.file_name().unwrap_or_default().to_os_string();
    name.push(".lineage.json");
    model.with_file_name(name)
}

/// Everything known about where a model came from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lineage {
    pub parents: Vec<Parent>,
    /// One per kind of change, from the strongest source that claims it.
    pub changes: Vec<Claim>,
    /// Filescape's record, when there is one.
    pub record: Option<Record>,
    /// Things to know: licence rules that pass to derived models, a record that doesn't fit.
    pub notes: Vec<String>,
}

impl Lineage {
    pub fn is_empty(&self) -> bool {
        self.parents.is_empty() && self.changes.is_empty() && self.record.is_none() && self.notes.is_empty()
    }

    pub fn has(&self, c: Change) -> bool {
        self.changes.iter().any(|x| x.change == c)
    }

    fn claim(&mut self, change: Change, detail: impl Into<String>, from: Basis) {
        let detail = detail.into();
        match self.changes.iter_mut().find(|x| x.change == change) {
            // A stronger source wins; an equal one may add detail.
            Some(x) if from < x.from || (from == x.from && x.detail.is_empty()) => {
                x.from = from;
                x.detail = detail;
            }
            Some(_) => {}
            None => self.changes.push(Claim { change, detail, from }),
        }
    }

    fn parent(&mut self, name: &str, link: Option<String>, from: Basis) {
        let name = name.trim().trim_matches(|c| c == '"' || c == '\'');
        if name.is_empty() {
            return;
        }
        match self.parents.iter_mut().find(|p| p.name.eq_ignore_ascii_case(name) || tail(&p.name).eq_ignore_ascii_case(tail(name))) {
            Some(p) => {
                if from < p.from {
                    p.from = from;
                }
                if p.link.is_none() {
                    p.link = link;
                }
            }
            None => self.parents.push(Parent { name: name.to_string(), link, from }),
        }
    }
}

/// "Qwen/Qwen2.5-7B" → "Qwen2.5-7B".
fn tail(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Works out a model's lineage. `gguf` is its first GGUF file's header, when it has one; `dir`
/// the folder with its publisher's files; `files` its own files; `licence` its licence as the
/// Inspector found it.
pub fn of(name: &str, files: &[PathBuf], gguf: Option<&gguf::Header>, dir: Option<&Path>, licence: Option<&str>) -> Lineage {
    let mut l = Lineage::default();
    if let Some(first) = files.first() {
        claim_record(first, dir, &mut l);
    }
    if let Some(h) = gguf {
        from_gguf(h, &mut l);
    }
    if let Some(d) = dir {
        from_dir(d, &mut l);
    }
    // Filescape's record names the model it started from; the file's own base model, when it
    // declares one, is the original that model came from and says it better.
    if l.parents.is_empty()
        && let Some(first) = l.record.as_ref().and_then(|r| r.steps.first())
    {
        let name = first.source.name.clone();
        l.parent(&name, None, Basis::Record);
    }
    let file_names: Vec<String> = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
    from_name(&format!("{name} {}", file_names.join(" ")), &mut l);
    licence_notes(licence, &mut l);
    if l.has(Change::Refusals) && !l.record.as_ref().is_some_and(|r| r.steps.iter().any(|s| s.operation == "false-refusal-reduction")) {
        l.notes.push(
            "This model is described as having its refusals changed. It may answer requests the original would decline, \
             including ones it should decline, so check its answers with care."
                .into(),
        );
    }
    l.changes.sort_by_key(|c| (c.from, c.change));
    l
}

/// Filescape's own record beside a model, when there is one it can read.
pub fn read_record(model: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(record_path(model)).ok()?;
    let r = serde_json::from_str::<Record>(&text).ok()?;
    (r.format == RECORD_FORMAT).then_some(r)
}

fn claim_record(first: &Path, dir: Option<&Path>, l: &mut Lineage) {
    let candidates = [Some(record_path(first)), dir.map(|d| d.join("filescape_lineage.json"))];
    for p in candidates.into_iter().flatten() {
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let Ok(r) = serde_json::from_str::<Record>(&text) else {
            l.notes.push(format!("{} isn't a record Filescape can read.", p.file_name().unwrap_or_default().to_string_lossy()));
            continue;
        };
        if r.format != RECORD_FORMAT {
            continue;
        }
        let size = std::fs::metadata(first).map(|m| m.len()).unwrap_or(0);
        if r.size != 0 && r.size != size {
            l.notes.push("Filescape's record beside this model was written for a file of another size, so it may belong to a different model. It's shown, but treat it with care.".into());
        }
        for s in &r.steps {
            if let Some(c) = operation_change(&s.operation) {
                l.claim(c, operation_label(&s.operation), Basis::Record);
            }
        }
        l.record = Some(r);
        return;
    }
}

/// The kind of change a Filescape operation is.
pub fn operation_change(op: &str) -> Option<Change> {
    Some(match op {
        "quantise" => Change::Quantised,
        "merge" => Change::Merged,
        "merge-lora" => Change::Adapter,
        "convert" => Change::Converted,
        "prune-layers" => Change::Pruned,
        "fine-tune" => Change::FineTuned,
        "false-refusal-reduction" => Change::Refusals,
        _ => return None,
    })
}

/// How a Filescape operation is named to the user.
pub fn operation_label(op: &str) -> String {
    match op {
        "quantise" => "Shrunk (quantised) by Filescape".into(),
        "merge" => "Merged by Filescape".into(),
        "merge-lora" => "LoRA adapter merged in by Filescape".into(),
        "convert" => "Converted by Filescape".into(),
        "prune-layers" => "Layers removed by Filescape".into(),
        "fine-tune" => "Fine-tuned by Filescape".into(),
        "false-refusal-reduction" => "Targeted false-refusal reduction by Filescape".into(),
        other => other.replace('-', " "),
    }
}

// ---------- the model file ----------

fn from_gguf(h: &gguf::Header, l: &mut Lineage) {
    let f = Basis::File;
    let n = h.u64("general.base_model.count").unwrap_or(0).min(16);
    for i in 0..n {
        let key = |k: &str| h.str(&format!("general.base_model.{i}.{k}")).map(str::to_string);
        let name = match (key("organization"), key("name")) {
            (Some(o), Some(n)) if !n.contains('/') => format!("{o}/{n}"),
            (_, Some(n)) => n,
            (Some(o), None) => o,
            _ => continue,
        };
        let name = match key("version") {
            Some(v) if !name.contains(&v) => format!("{name} {v}"),
            _ => name,
        };
        l.parent(&name, key("repo_url"), f);
    }
    if n > 1 {
        l.claim(Change::Merged, format!("From {n} models"), f);
    }
    if let Some(ft) = h.str("general.finetune").filter(|s| !s.trim().is_empty()) {
        // "Instruct" and "Chat" are how publishers name their own tuned releases, not a change
        // someone else made, so they only count when a base model is named too.
        if n > 0 || !matches!(ft.to_ascii_lowercase().as_str(), "instruct" | "chat" | "it" | "base") {
            l.claim(Change::FineTuned, ft, f);
        }
    }
    if h.str("general.type") == Some("adapter") || h.str("adapter.type").is_some() {
        let kind = h.str("adapter.type").unwrap_or("lora").to_ascii_uppercase();
        let detail = match h.get("adapter.lora.alpha") {
            Some(gguf::Value::Float(a)) => format!("{kind}, alpha {a}"),
            _ => kind,
        };
        l.claim(Change::Adapter, detail, f);
    }
    if let Some(t) = h.u64("general.file_type")
        && !matches!(t, 0 | 1 | 32)
    {
        let detail = crate::models::ftype_name(t).map(str::to_string).unwrap_or_default();
        let by = h.str("general.quantized_by").map(|b| format!(" by {b}")).unwrap_or_default();
        l.claim(Change::Quantised, format!("{detail}{by}").trim().to_string(), f);
    }
    if let Some(url) = h.str("general.source.repo_url").or_else(|| h.str("general.source.url")).or_else(|| h.str("general.source.huggingface.repository")) {
        l.claim(Change::Converted, format!("To GGUF from {url}"), f);
    }
    if let Some(gguf::Value::Array(tags)) = h.get("general.tags") {
        for t in tags.iter().filter_map(gguf::Value::as_str) {
            if let Some(c) = tag_change(t) {
                l.claim(c, String::new(), f);
            }
        }
    }
}

// ---------- the publisher's files ----------

fn from_dir(dir: &Path, l: &mut Lineage) {
    let p = Basis::Publisher;
    // A PEFT (LoRA) adapter.
    if let Some(a) = json(&dir.join("adapter_config.json")) {
        let kind = a["peft_type"].as_str().unwrap_or("LoRA").to_string();
        let mut detail = kind;
        if let Some(r) = a["r"].as_u64() {
            detail.push_str(&format!(", rank {r}"));
        }
        l.claim(Change::Adapter, detail, p);
        if let Some(b) = a["base_model_name_or_path"].as_str() {
            l.parent(b, None, p);
        }
    }
    // mergekit's settings, kept beside merged models.
    if let Some(t) = small(&dir.join("mergekit_config.yml")) {
        let method = yaml_scalar(&t, "merge_method").unwrap_or_default();
        l.claim(Change::Merged, if method.is_empty() { String::new() } else { format!("Method: {method}") }, p);
        for line in t.lines() {
            let s = line.trim().trim_start_matches("- ").trim();
            if let Some(m) = s.strip_prefix("model:").or_else(|| s.strip_prefix("base_model:")) {
                let m = m.trim();
                if !m.is_empty() && !m.starts_with('{') {
                    l.parent(m, None, p);
                }
            }
        }
    }
    // Hugging Face's quantisation settings.
    if let Some(c) = json(&dir.join("config.json"))
        && let Some(q) = c["quantization_config"]["quant_method"].as_str()
    {
        let bits = c["quantization_config"]["bits"].as_u64().map(|b| format!(", {b}-bit")).unwrap_or_default();
        l.claim(Change::Quantised, format!("{}{bits}", q.to_ascii_uppercase()), p);
    }
    // The README's front matter (the model card).
    if let Some(t) = small(&dir.join("README.md")) {
        let card = card(&t);
        let relation = card.get("base_model_relation").and_then(|v| v.first()).map(|s| s.to_ascii_lowercase());
        let bases = card.get("base_model").cloned().unwrap_or_default();
        for b in &bases {
            l.parent(b, Some(format!("https://huggingface.co/{b}")).filter(|_| b.contains('/') && !b.contains(' ')), p);
        }
        match relation.as_deref() {
            Some("finetune") => l.claim(Change::FineTuned, String::new(), p),
            Some("merge") => l.claim(Change::Merged, String::new(), p),
            Some("adapter") => l.claim(Change::Adapter, String::new(), p),
            Some("quantized") => l.claim(Change::Quantised, String::new(), p),
            _ if bases.len() > 1 => l.claim(Change::Merged, String::new(), p),
            _ => {}
        }
        for t in card.get("tags").into_iter().flatten() {
            if let Some(c) = tag_change(t) {
                l.claim(c, String::new(), p);
            }
        }
    }
}

/// The change a model-card tag declares.
fn tag_change(tag: &str) -> Option<Change> {
    let t = tag.trim().to_ascii_lowercase();
    Some(match t.as_str() {
        "abliterated" | "abliteration" | "uncensored" | "orthogonalized" | "orthogonalised" | "decensored" => Change::Refusals,
        "merge" | "mergekit" | "merged" => Change::Merged,
        "lora" | "peft" | "qlora" => Change::Adapter,
        "distillation" | "distilled" | "knowledge-distillation" => Change::Distilled,
        "pruned" | "pruning" => Change::Pruned,
        "sft" | "dpo" | "orpo" | "trl" | "fine-tuned" | "finetuned" | "unsloth" => Change::FineTuned,
        "gptq" | "awq" | "exl2" | "4-bit" | "8-bit" | "bitsandbytes" => Change::Quantised,
        _ => return None,
    })
}

/// A model card's front matter as key → values (a scalar is one value, a list several). Only
/// the simple YAML model cards use: `key: value`, `key: [a, b]` and `key:` then `- item` lines.
fn card(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let mut current: Option<String> = None;
    let clean = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if let Some(item) = line.trim_start().strip_prefix("- ") {
            if line.starts_with([' ', '-'])
                && let Some(k) = &current
            {
                out.entry(k.clone()).or_default().push(clean(item));
            }
            continue;
        }
        if line.starts_with(' ') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim().to_string(), v.trim());
        current = Some(k.clone());
        if v.is_empty() {
            continue;
        }
        let vals = match v.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            Some(inner) => inner.split(',').map(clean).filter(|s| !s.is_empty()).collect(),
            None => vec![clean(v)],
        };
        out.entry(k).or_default().extend(vals);
    }
    out
}

fn yaml_scalar(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix(':').map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())).filter(|v| !v.is_empty())
}

fn small(p: &Path) -> Option<String> {
    if std::fs::metadata(p).ok()?.len() > 1 << 20 {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

fn json(p: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&small(p)?).ok()
}

// ---------- the name ----------

fn from_name(text: &str, l: &mut Lineage) {
    let t = text.to_ascii_lowercase();
    // Words, split on anything that isn't a letter or digit.
    let words: Vec<&str> = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let word = |ws: &[&str]| words.iter().any(|w| ws.contains(w));
    let rules: [(Change, bool); 6] = [
        (Change::Refusals, word(&["abliterated", "uncensored", "orthogonalized", "orthogonalised", "decensored"]) || t.contains("abliterat")),
        (Change::Merged, word(&["merge", "merged", "slerp", "ties", "dare", "frankenmerge", "passthrough"])),
        (Change::Adapter, word(&["lora", "qlora", "adapter"])),
        (Change::Distilled, word(&["distill", "distilled"]) || t.contains("distil")),
        (Change::Pruned, word(&["pruned", "minitron"])),
        (Change::FineTuned, word(&["sft", "dpo", "orpo", "finetune", "finetuned", "ft"])),
    ];
    for (c, yes) in rules {
        // A name only adds a change nothing stronger already claims.
        if yes && !l.has(c) {
            l.claim(c, String::new(), Basis::Name);
        }
    }
}

// ---------- licences ----------

fn licence_notes(licence: Option<&str>, l: &mut Lineage) {
    let Some(lic) = licence else { return };
    let s = lic.to_ascii_lowercase();
    let derived = !l.changes.is_empty() || !l.parents.is_empty();
    if s.contains("llama") {
        l.notes.push(
            "Llama licence: models made from this one carry the same licence and its acceptable use policy, and Meta asks \
             that their names start with \"Llama\"."
                .into(),
        );
    } else if s.contains("gemma") {
        l.notes.push("Gemma terms: models made from this one carry the same terms and Google's prohibited use policy.".into());
    }
    if s.contains("-nc") || s.contains("non-commercial") || s.contains("noncommercial") {
        l.notes.push("Non-commercial licence: this model, and anything made from it, can't be used commercially.".into());
    }
    if derived && !l.parents.is_empty() {
        l.notes.push("A model made from another usually has to follow its original's licence too. Check the original's licence as well as this one.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Tmp {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let d = std::env::temp_dir().join(format!("filescape-lineage-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn claim(l: &Lineage, c: Change) -> Option<&Claim> {
        l.changes.iter().find(|x| x.change == c)
    }

    #[test]
    fn a_plain_model_has_no_lineage() {
        let l = of("Qwen3 1.7B Instruct", &[PathBuf::from("/x/Qwen3-1.7B-Instruct-F16.gguf")], None, None, Some("apache-2.0"));
        assert!(l.is_empty(), "{l:?}");
    }

    #[test]
    fn gguf_base_models_and_quantisation() {
        let d = Tmp::new();
        let p = d.0.join("m.gguf");
        gguf::write_test(
            &p,
            &[
                ("general.architecture", "qwen2"),
                ("general.base_model.0.name", "Qwen2.5 7B Instruct"),
                ("general.base_model.0.organization", "Qwen"),
                ("general.base_model.0.repo_url", "https://huggingface.co/Qwen/Qwen2.5-7B-Instruct"),
                ("general.finetune", "Instruct"),
                ("general.quantized_by", "someone"),
            ],
            &[("general.base_model.count", 1), ("general.file_type", 15)],
            &[],
            0,
        );
        let h = gguf::read(&p, false).unwrap();
        let l = of("m", &[p.clone()], Some(&h), None, None);
        assert_eq!(l.parents.len(), 1);
        assert_eq!(l.parents[0].name, "Qwen/Qwen2.5 7B Instruct");
        assert_eq!(l.parents[0].from, Basis::File);
        assert!(l.parents[0].link.as_deref().unwrap().contains("Qwen2.5-7B"));
        // With a base model named, "Instruct" is a fine-tune of it.
        assert_eq!(claim(&l, Change::FineTuned).unwrap().from, Basis::File);
        let q = claim(&l, Change::Quantised).unwrap();
        assert!(q.detail.ends_with("by someone"), "{q:?}");
    }

    #[test]
    fn a_publishers_own_instruct_release_is_not_a_fine_tune() {
        let d = Tmp::new();
        let p = d.0.join("m.gguf");
        gguf::write_test(&p, &[("general.architecture", "llama"), ("general.finetune", "Instruct")], &[("general.file_type", 1)], &[], 0);
        let h = gguf::read(&p, false).unwrap();
        let l = of("m", &[p.clone()], Some(&h), None, None);
        assert!(l.is_empty(), "{l:?}");
    }

    #[test]
    fn model_card_lists_tags_and_relation() {
        let d = Tmp::new();
        std::fs::write(
            d.0.join("README.md"),
            "---\nlicense: llama3.1\nbase_model:\n- meta-llama/Llama-3.1-8B-Instruct\nbase_model_relation: finetune\ntags:\n  - abliterated\n  - text-generation\n---\n# Card\n",
        )
        .unwrap();
        let l = of("Some model", &[d.0.join("model.safetensors")], None, Some(&d.0), Some("llama3.1"));
        assert_eq!(l.parents[0].name, "meta-llama/Llama-3.1-8B-Instruct");
        assert_eq!(l.parents[0].from, Basis::Publisher);
        assert_eq!(claim(&l, Change::FineTuned).unwrap().from, Basis::Publisher);
        assert_eq!(claim(&l, Change::Refusals).unwrap().from, Basis::Publisher);
        assert!(l.notes.iter().any(|n| n.contains("Llama licence")));
        assert!(l.notes.iter().any(|n| n.contains("decline")));
    }

    #[test]
    fn inline_list_front_matter() {
        let c = card("---\nbase_model: [a/one, \"b/two\"]\ntags: [merge, mergekit]\n---\n");
        assert_eq!(c["base_model"], vec!["a/one", "b/two"]);
        let d = Tmp::new();
        std::fs::write(d.0.join("README.md"), "---\nbase_model: [a/one, b/two]\n---\n").unwrap();
        let l = of("x", &[d.0.join("x.safetensors")], None, Some(&d.0), None);
        assert_eq!(l.parents.len(), 2);
        assert!(l.has(Change::Merged));
    }

    #[test]
    fn adapter_and_merge_settings() {
        let d = Tmp::new();
        std::fs::write(d.0.join("adapter_config.json"), r#"{"peft_type":"LORA","r":16,"base_model_name_or_path":"mistralai/Mistral-7B-v0.1"}"#).unwrap();
        std::fs::write(d.0.join("mergekit_config.yml"), "merge_method: slerp\nslices:\n  - sources:\n      - model: org/a\n      - model: org/b\nbase_model: org/a\n").unwrap();
        let l = of("x", &[d.0.join("adapter_model.safetensors")], None, Some(&d.0), None);
        assert_eq!(claim(&l, Change::Adapter).unwrap().detail, "LORA, rank 16");
        assert_eq!(claim(&l, Change::Merged).unwrap().detail, "Method: slerp");
        let names: Vec<&str> = l.parents.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["mistralai/Mistral-7B-v0.1", "org/a", "org/b"]);
    }

    #[test]
    fn names_are_only_a_guess_and_never_override() {
        let l = of("Llama-3-8B-Instruct-abliterated-v3", &[PathBuf::from("/m/llama-3-8b-abliterated.Q4_K_M.gguf")], None, None, None);
        assert_eq!(claim(&l, Change::Refusals).unwrap().from, Basis::Name);
        // "ft" inside a word, "draft", isn't a fine-tune; "Q4_K_M" doesn't claim anything here.
        let l = of("draft-model", &[PathBuf::from("/m/draft-model.gguf")], None, None, None);
        assert!(l.changes.is_empty(), "{l:?}");
    }

    #[test]
    fn record_round_trip_and_carries_history() {
        let d = Tmp::new();
        let src = d.0.join("src.gguf");
        let out = d.0.join("out.gguf");
        std::fs::write(&src, b"source").unwrap();
        std::fs::write(&out, b"modified model").unwrap();
        let step = |op: &str| Step { operation: op.into(), date: "2026-11-30T07:00:00Z".into(), app: "Filescape test".into(), source: Source { name: "Qwen 7B".into(), ..Default::default() }, ..Default::default() };
        let first = Record::derived(None, step("quantise"), false);
        let second = Record::derived(Some(&first), step("false-refusal-reduction"), true);
        second.write(&out).unwrap();
        assert!(record_path(&out).ends_with("out.gguf.lineage.json"));
        let l = of("out", &[out.clone()], None, Some(&d.0), None);
        let r = l.record.as_ref().unwrap();
        assert_eq!(r.steps.len(), 2);
        assert!(r.experimental);
        assert_eq!(claim(&l, Change::Refusals).unwrap().from, Basis::Record);
        assert_eq!(claim(&l, Change::Quantised).unwrap().from, Basis::Record);
        // Filescape's own targeted change doesn't get the general warning.
        assert!(!l.notes.iter().any(|n| n.contains("check its answers")));
        // A record beside a file of another size is flagged.
        std::fs::write(&out, b"changed after").unwrap();
        let l = of("out", &[out.clone()], None, Some(&d.0), None);
        assert!(l.notes.iter().any(|n| n.contains("another size")));
    }
}
