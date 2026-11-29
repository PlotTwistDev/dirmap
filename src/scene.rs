//! 3D scene and material descriptions read as text: USD scenes (`.usda`, text `.usd`, and the
//! text layer of a `.usdz` package) as a tree of their prims, and MaterialX documents (`.mtlx`) as
//! each material's node graph traced back from the shader. Referenced files are listed and marked
//! when missing, but never opened or followed; nothing is compiled or run.

use crate::structview::{Node, Shape, Tree};
use std::collections::HashSet;
use std::path::Path;

/// The largest text read.
const MAX_TEXT: u64 = 32 << 20;
/// Nesting followed, in a scene or a material's graph.
const MAX_DEPTH: usize = 48;
/// Properties listed on one prim; more are counted.
const MAX_PROPS: usize = 40;

/// Whether this reader shows a file of this name as a tree beside its text.
pub fn claims(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".usda") || n.ends_with(".mtlx")
}

/// A USD (`.usda`, `.usd`, `.usdc`, `.usdz`) or MaterialX file as a tree.
pub fn read(path: &Path) -> Result<Tree, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_ascii_lowercase();
    let dir = path.parent().unwrap_or(Path::new("."));
    if lower.ends_with(".usdz") {
        return usdz(path, &name);
    }
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_TEXT {
        return Err(format!("Too large to read as a scene ({})", crate::scan::human(len)));
    }
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    if lower.ends_with(".mtlx") {
        let text = std::str::from_utf8(&b).map_err(|_| "The MaterialX file isn't UTF-8 text".to_string())?;
        return materialx(text, &name, Some(dir));
    }
    if b.starts_with(b"PXR-USDC") {
        return Ok(usdc(&b, &name));
    }
    let text = std::str::from_utf8(&b).map_err(|_| "Not a USD text file".to_string())?;
    usda(text, &name, Some(dir))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", n, if n == 1 { one } else { many })
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s }
}

/// Files a scene or material names, each marked when it isn't where it says (relative paths are
/// looked for beside the file; search paths and variables aren't resolved).
fn files_node(files: &[String], dir: Option<&Path>, missing: &mut usize) -> Option<Node> {
    if files.is_empty() {
        return None;
    }
    let kids = files
        .iter()
        .map(|f| {
            let gone = dir.is_some_and(|d| {
                let checkable = !f.contains('<') && !f.contains('{') && !f.contains("://") && !f.starts_with("anon:");
                checkable && !(if Path::new(f).is_absolute() { Path::new(f).to_path_buf() } else { d.join(f) }).exists()
            });
            *missing += usize::from(gone);
            Node::leaf(f.clone(), if gone { "missing" } else { "" }, Shape::Text)
        })
        .collect();
    Some(Node::group("Files it uses", Some(plural(files.len(), "file", "files")), kids))
}

// ---------- USD text ----------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Str(String),
    Asset(String),
    Path(String),
    Punct(char),
    Line,
}

fn tokens(s: &str) -> Vec<Tok> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\n' => {
                out.push(Tok::Line);
                i += 1;
            }
            b' ' | b'\t' | b'\r' => i += 1,
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let triple = b.get(i..i + 3) == Some(&[c, c, c][..]);
                let (open, close): (usize, &[u8]) = if triple { (3, &b[i..i + 3]) } else { (1, &b[i..i + 1]) };
                let close = close.to_vec();
                let start = i + open;
                let mut j = start;
                while j < b.len() && b.get(j..j + close.len()) != Some(&close[..]) {
                    if b[j] == b'\\' {
                        j += 1;
                    }
                    j += 1;
                }
                out.push(Tok::Str(String::from_utf8_lossy(&b[start..j.min(b.len())]).into_owned()));
                i = (j + close.len()).min(b.len());
            }
            b'@' => {
                let triple = b.get(i..i + 3) == Some(b"@@@");
                let (open, close): (usize, &[u8]) = if triple { (3, b"@@@") } else { (1, b"@") };
                let start = i + open;
                let mut j = start;
                while j < b.len() && b.get(j..j + close.len()) != Some(close) && b[j] != b'\n' {
                    j += 1;
                }
                out.push(Tok::Asset(String::from_utf8_lossy(&b[start..j.min(b.len())]).into_owned()));
                i = (j + close.len()).min(b.len());
            }
            b'<' => {
                let start = i + 1;
                let mut j = start;
                while j < b.len() && b[j] != b'>' && b[j] != b'\n' {
                    j += 1;
                }
                out.push(Tok::Path(String::from_utf8_lossy(&b[start..j.min(b.len())]).into_owned()));
                i = (j + 1).min(b.len());
            }
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'=' | b',' | b';' => {
                out.push(Tok::Punct(c as char));
                i += 1;
            }
            _ => {
                let start = i;
                while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\r' | b'\n' | b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'=' | b',' | b';' | b'"' | b'\'' | b'@' | b'<' | b'#') {
                    i += 1;
                }
                if i == start {
                    i += 1;
                    continue;
                }
                out.push(Tok::Word(String::from_utf8_lossy(&b[start..i]).into_owned()));
            }
        }
    }
    out
}

/// What a scene holds, gathered while its prims are read.
#[derive(Default)]
struct Usd {
    types: Vec<(String, usize)>,
    prims: usize,
    files: Vec<String>,
    bindings: usize,
    variants: usize,
    meta: Vec<(String, String)>,
}

impl Usd {
    fn count(&mut self, t: &str) {
        match self.types.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 += 1,
            None => self.types.push((t.to_string(), 1)),
        }
    }
    fn file(&mut self, f: &str) {
        if !f.is_empty() && !self.files.iter().any(|x| x == f) && self.files.len() < 5000 {
            self.files.push(f.to_string());
        }
    }
}

struct Parser<'a> {
    t: &'a [Tok],
    i: usize,
    usd: Usd,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn skip_lines(&mut self) {
        while self.peek() == Some(&Tok::Line) {
            self.i += 1;
        }
    }
    /// A bracketed group from its opening `(`, `[` or `{`, gathering file names; returns the
    /// words and strings in it as `key = value` pairs at its top level (for metadata).
    fn group(&mut self) -> Vec<(String, String)> {
        let mut depth = 0i32;
        let mut pairs = Vec::new();
        let mut key: Option<String> = None;
        let mut last_word: Option<String> = None;
        let mut value = String::new();
        let mut in_value = false;
        while let Some(t) = self.t.get(self.i) {
            self.i += 1;
            match t {
                Tok::Punct('(' | '[' | '{') => {
                    depth += 1;
                    if depth > 1 && in_value {
                        value.push(match t {
                            Tok::Punct(c) => *c,
                            _ => ' ',
                        });
                    }
                }
                Tok::Punct(')' | ']' | '}') => {
                    depth -= 1;
                    if depth <= 0 {
                        if let Some(k) = key.take() {
                            pairs.push((k, value.trim().to_string()));
                        }
                        return pairs;
                    }
                    if in_value {
                        value.push(match t {
                            Tok::Punct(c) => *c,
                            _ => ' ',
                        });
                    }
                }
                Tok::Asset(a) => {
                    self.usd.file(a);
                    if in_value {
                        value.push_str(&format!("@{a}@ "));
                    }
                }
                Tok::Punct('=') if depth == 1 => {
                    key = last_word.take();
                    value.clear();
                    in_value = true;
                }
                Tok::Line if depth == 1 => {
                    if let Some(k) = key.take() {
                        pairs.push((k, value.trim().to_string()));
                    }
                    in_value = false;
                }
                Tok::Word(w) => {
                    if in_value {
                        value.push_str(w);
                        value.push(' ');
                    } else if depth == 1 {
                        last_word = Some(w.clone());
                    }
                }
                Tok::Str(s) if in_value => {
                    value.push_str(s);
                    value.push(' ');
                }
                Tok::Path(p) if in_value => {
                    value.push_str(&format!("<{p}> "));
                }
                Tok::Punct(',') if in_value => value.push_str(", "),
                _ => {}
            }
        }
        pairs
    }

    /// A prim from its specifier (`def`, `over`, `class`).
    fn prim(&mut self, depth: usize) -> Option<Node> {
        let spec = match self.peek()? {
            Tok::Word(w) => w.clone(),
            _ => return None,
        };
        self.i += 1;
        let mut ty = String::new();
        let name;
        loop {
            match self.peek()? {
                Tok::Word(w) => {
                    ty = w.clone();
                    self.i += 1;
                }
                Tok::Str(s) => {
                    name = s.clone();
                    self.i += 1;
                    break;
                }
                _ => return None,
            }
        }
        self.skip_lines();
        let mut meta = Vec::new();
        if self.peek() == Some(&Tok::Punct('(')) {
            meta = self.group();
            self.skip_lines();
        }
        self.usd.prims += 1;
        self.usd.count(if ty.is_empty() { "(no type)" } else { &ty });
        let mut kids = Vec::new();
        let mut props = Vec::new();
        let mut nprops = 0usize;
        if self.peek() == Some(&Tok::Punct('{')) {
            self.i += 1;
            self.body(depth + 1, &mut kids, &mut props, &mut nprops);
        }
        let mut value = match spec.as_str() {
            "over" => format!("over {ty}").trim().to_string(),
            "class" => format!("class {ty}").trim().to_string(),
            _ => ty.clone(),
        };
        for (k, v) in &meta {
            match k.as_str() {
                "kind" => value = format!("{value} ({})", v.trim_matches('"')),
                "references" | "payload" if !v.is_empty() => {}
                _ => {}
            }
        }
        let mut children = Vec::new();
        for (k, v) in meta.into_iter().filter(|(k, _)| matches!(k.as_str(), "references" | "payload" | "inherits" | "specializes" | "instanceable" | "variants" | "apiSchemas")) {
            children.push(Node::leaf(k, clip(&v, 200), Shape::Text));
        }
        children.extend(props);
        if nprops > MAX_PROPS {
            children.push(Node::leaf("…", format!("{} more properties", nprops - MAX_PROPS), Shape::Null));
        }
        children.extend(kids);
        Some(Node { key: name, value, shape: Shape::Dict, children })
    }

    /// A prim's body, after its `{`, to the matching `}`.
    fn body(&mut self, depth: usize, kids: &mut Vec<Node>, props: &mut Vec<Node>, nprops: &mut usize) {
        while let Some(t) = self.peek().cloned() {
            match t {
                Tok::Punct('}') => {
                    self.i += 1;
                    return;
                }
                Tok::Line | Tok::Punct(';') => self.i += 1,
                Tok::Word(w) if matches!(w.as_str(), "def" | "over" | "class") && depth < MAX_DEPTH => match self.prim(depth) {
                    Some(n) => kids.push(n),
                    None => self.statement(),
                },
                Tok::Word(w) if w == "variantSet" => {
                    self.i += 1;
                    let name = match self.peek() {
                        Some(Tok::Str(s)) => s.clone(),
                        _ => String::new(),
                    };
                    while !matches!(self.peek(), Some(Tok::Punct('{')) | None) {
                        self.i += 1;
                    }
                    self.i += 1;
                    let mut variants = Vec::new();
                    loop {
                        self.skip_lines();
                        match self.peek().cloned() {
                            Some(Tok::Str(v)) => {
                                self.i += 1;
                                self.skip_lines();
                                if self.peek() == Some(&Tok::Punct('(')) {
                                    self.group();
                                    self.skip_lines();
                                }
                                let (mut vk, mut vp, mut vn) = (Vec::new(), Vec::new(), 0);
                                if self.peek() == Some(&Tok::Punct('{')) {
                                    self.i += 1;
                                    self.body(depth + 1, &mut vk, &mut vp, &mut vn);
                                }
                                vp.truncate(MAX_PROPS);
                                vp.extend(vk);
                                self.usd.variants += 1;
                                variants.push(Node::group(v, Some(plural(vp.len(), "item", "items")), vp));
                            }
                            Some(Tok::Punct('}')) => {
                                self.i += 1;
                                break;
                            }
                            None => break,
                            _ => self.i += 1,
                        }
                    }
                    kids.push(Node::group(format!("{{{name}}}"), Some(format!("variant set, {}", plural(variants.len(), "variant", "variants"))), variants));
                }
                _ => {
                    // A property: its name and value, to the end of the line (brackets may span lines).
                    let start = self.i;
                    let (name, value) = self.property();
                    if self.i == start {
                        self.i += 1;
                    }
                    if let Some(name) = name {
                        if name.starts_with("material:binding") {
                            self.usd.bindings += 1;
                        }
                        *nprops += 1;
                        if props.len() < MAX_PROPS {
                            props.push(Node::leaf(name, clip(&value, 120), Shape::Number));
                        }
                    }
                }
            }
        }
    }

    /// Skips one statement.
    fn statement(&mut self) {
        let _ = self.property();
    }

    /// `[custom] [uniform] type name[.connect] [= value] [( metadata )]` to the end of its line.
    fn property(&mut self) -> (Option<String>, String) {
        let mut words: Vec<String> = Vec::new();
        let mut value = String::new();
        let mut depth = 0i32;
        let mut after_eq = false;
        while let Some(t) = self.peek().cloned() {
            match &t {
                Tok::Line if depth == 0 => break,
                Tok::Punct('}') if depth == 0 => break,
                // `float3[] name`: the brackets belong to the type.
                Tok::Punct('[') if depth == 0 && !after_eq && self.t.get(self.i + 1) == Some(&Tok::Punct(']')) => {
                    if let Some(w) = words.last_mut() {
                        w.push_str("[]");
                    }
                    self.i += 2;
                    continue;
                }
                // Metadata after the value (or after a name with no value): read for file names.
                Tok::Punct('(') if depth == 0 && (!after_eq || !value.is_empty()) => {
                    self.group();
                    continue;
                }
                Tok::Punct('(' | '[' | '{') => {
                    depth += 1;
                    if after_eq {
                        value.push(if let Tok::Punct(c) = t { c } else { ' ' });
                    }
                }
                Tok::Punct(')' | ']' | '}') => {
                    depth -= 1;
                    if after_eq {
                        value.push(if let Tok::Punct(c) = t { c } else { ' ' });
                    }
                }
                Tok::Punct('=') if depth == 0 => after_eq = true,
                Tok::Punct(',') if after_eq => value.push_str(", "),
                Tok::Word(w) if after_eq => value.push_str(w),
                Tok::Word(w) => words.push(w.clone()),
                Tok::Str(s) if after_eq => value.push_str(&format!("\"{s}\"")),
                Tok::Asset(a) => {
                    self.usd.file(a);
                    if after_eq {
                        value.push_str(&format!("@{a}@"));
                    }
                }
                Tok::Path(p) if after_eq => value.push_str(&format!("<{p}>")),
                _ => {}
            }
            self.i += 1;
        }
        // The last word before "=" is the name; those before it are the type and qualifiers.
        let name = words.last().cloned();
        let ty: Vec<&String> = words.iter().take(words.len().saturating_sub(1)).filter(|w| !matches!(w.as_str(), "custom" | "uniform" | "varying" | "prepend" | "append" | "delete" | "add" | "reorder")).collect();
        let shown = match (ty.first(), value.is_empty()) {
            (Some(t), true) => (*t).clone(),
            (Some(t), false) => format!("{t} = {value}"),
            (None, _) => value,
        };
        (name, shown)
    }
}

fn usda(text: &str, name: &str, dir: Option<&Path>) -> Result<Tree, String> {
    let first = text.lines().next().unwrap_or("");
    if !first.starts_with("#usda") && !text.trim_start().starts_with("def ") && !text.contains("\ndef ") {
        return Err("Not a USD text file".into());
    }
    let toks = tokens(text);
    let mut p = Parser { t: &toks, i: 0, usd: Usd::default() };
    p.skip_lines();
    if p.peek() == Some(&Tok::Punct('(')) {
        p.usd.meta = p.group();
    }
    let mut prims = Vec::new();
    let mut props = Vec::new();
    let mut nprops = 0;
    // The layer's prims (and any stray top-level text, skipped).
    while p.i < toks.len() {
        let before = p.i;
        p.body(0, &mut prims, &mut props, &mut nprops);
        if p.i == before {
            p.i += 1;
        }
    }
    let usd = p.usd;
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("USD scene, text ({})", first.trim_start_matches('#').trim()).replace(" ()", ""))];
    let meta = |k: &str| usd.meta.iter().find(|m| m.0 == k).map(|m| m.1.trim().trim_matches('"').to_string());
    if let Some(d) = meta("defaultPrim") {
        facts.push(("Default prim", d));
    }
    if let Some(a) = meta("upAxis") {
        facts.push(("Up axis", a));
    }
    if let Some(m) = meta("metersPerUnit") {
        let unit = match m.parse::<f64>().unwrap_or(0.0) {
            x if (x - 0.01).abs() < 1e-9 => "centimetres".to_string(),
            x if (x - 1.0).abs() < 1e-9 => "metres".to_string(),
            x if (x - 0.001).abs() < 1e-9 => "millimetres".to_string(),
            x if (x - 0.0254).abs() < 1e-9 => "inches".to_string(),
            _ => format!("{m} metres per unit"),
        };
        facts.push(("Units", unit));
    }
    if let (Some(s), Some(e)) = (meta("startTimeCode"), meta("endTimeCode")) {
        let fps = meta("timeCodesPerSecond").or_else(|| meta("framesPerSecond"));
        facts.push(("Frames", match fps { Some(f) => format!("{s} to {e} at {f} per second"), None => format!("{s} to {e}") }));
    }
    let mut types = usd.types.clone();
    types.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let summary = types.iter().take(4).map(|(t, n)| format!("{n} {t}")).collect::<Vec<_>>().join(", ");
    facts.push(("Prims", if summary.is_empty() { "0".into() } else { format!("{} ({summary})", usd.prims) }));
    let materials = types.iter().find(|t| t.0 == "Material").map_or(0, |t| t.1);
    if materials > 0 {
        facts.push(("Materials", format!("{materials}, bound {}", plural(usd.bindings, "time", "times"))));
    }
    if usd.variants > 0 {
        facts.push(("Variants", usd.variants.to_string()));
    }
    let mut missing = 0;
    let files = files_node(&usd.files, dir, &mut missing);
    if !usd.files.is_empty() {
        facts.push(("Files it uses", if missing > 0 { format!("{} ({missing} missing)", usd.files.len()) } else { usd.files.len().to_string() }));
    }
    let n = prims.len();
    let mut nodes = vec![Node::group("Scene", Some(plural(n, "prim", "prims") + " at the top"), prims)];
    nodes.extend(files);
    if !usd.meta.is_empty() {
        nodes.push(Node::group("Layer", None, usd.meta.iter().map(|(k, v)| Node::leaf(k.clone(), clip(v, 200), Shape::Text)).collect()));
    }
    let types = types.into_iter().map(|(t, n)| Node::leaf(t, n.to_string(), Shape::Number)).collect();
    nodes.push(Node::group("Prim types", None, types));
    Ok(Tree::made(name, nodes, facts))
}

/// A binary USD file: only its header is read.
fn usdc(b: &[u8], name: &str) -> Tree {
    let ver = b.get(8..11).map(|v| format!("{}.{}.{}", v[0], v[1], v[2])).unwrap_or_default();
    let facts = vec![("Format", format!("USD scene, binary (crate {ver})")), ("Note", "Binary USD isn't read yet: open it in a 3D app to see the scene".into())];
    Tree::made(name, Vec::new(), facts)
}

/// A USDZ package: its files, and the scene in its first layer when that's text.
fn usdz(path: &Path, name: &str) -> Result<Tree, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("Couldn't read the package: {e}"))?;
    let mut list = Vec::new();
    let mut total = 0u64;
    for i in 0..z.len().min(100_000) {
        if let Ok(e) = z.by_index_raw(i) {
            total += e.size();
            list.push((e.name().map(|n| n.to_string()).unwrap_or_default(), e.size(), e.compression() != zip::CompressionMethod::Stored));
        }
    }
    let root = list.first().map(|l| l.0.clone()).unwrap_or_default();
    let mut tree = None;
    if root.to_ascii_lowercase().ends_with(".usda") || root.to_ascii_lowercase().ends_with(".usd") {
        if let Ok(mut e) = z.by_index(0) {
            if e.size() <= MAX_TEXT {
                let mut s = String::new();
                if std::io::Read::read_to_string(&mut e, &mut s).is_ok() {
                    tree = usda(&s, name, None).ok();
                }
            }
        }
    }
    let packed = list.iter().filter(|l| l.2).count();
    let files = Node::group("Package", Some(format!("{}, {}", plural(list.len(), "file", "files"), crate::scan::human(total))), list.iter().take(5000).map(|(n, s, _)| Node::leaf(n.clone(), crate::scan::human(*s), Shape::Number)).collect());
    let mut t = tree.unwrap_or_else(|| {
        let mut facts = vec![("Format", "USD package (usdz)".to_string())];
        if root.to_ascii_lowercase().ends_with(".usdc") {
            facts.push(("Note", "Its scene is binary USD, which isn't read yet".into()));
        }
        Tree::made(name, Vec::new(), facts)
    });
    t.facts[0].1 = "USD package (usdz)".into();
    t.facts.insert(1, ("Root layer", root));
    if packed > 0 {
        t.facts.push(("Warning", format!("{} compressed: apps expect a usdz's files to be stored as they are", plural(packed, "file is", "files are"))));
    }
    let at = t.root.children.iter().position(|c| c.key == "Scene").map_or(0, |i| i + 1);
    t.root.children.insert(at, files);
    t.entries = t.root.size() - 1;
    Ok(t)
}

// ---------- MaterialX ----------

fn materialx(text: &str, name: &str, dir: Option<&Path>) -> Result<Tree, String> {
    let doc = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| format!("Couldn't read the XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "materialx" {
        return Err("Not a MaterialX document".into());
    }
    let top: Vec<_> = root.children().filter(|c| c.is_element()).collect();
    let attr = |n: &roxmltree::Node<'_, '_>, k: &str| n.attribute(k).unwrap_or("").to_string();
    // Nodes by name within a scope (the document, or one node graph).
    let skip = ["nodedef", "nodegraph", "typedef", "look", "materialassign", "collection", "geominfo", "propertyset", "variantset", "backdrop", "implementation", "output", "input", "token", "unitdef", "unittypedef", "targetdef", "member", "xi:include", "include", "attributedef", "comment"];
    let is_node = |n: &roxmltree::Node<'_, '_>| !skip.contains(&n.tag_name().name()) && n.attribute("name").is_some();
    let mut files: Vec<String> = Vec::new();
    for n in root.descendants().filter(|n| n.is_element() && n.tag_name().name() == "input" && n.attribute("type") == Some("filename")) {
        if let Some(v) = n.attribute("value").filter(|v| !v.is_empty()) {
            let prefix = n.ancestors().find_map(|a| a.attribute("fileprefix")).unwrap_or("");
            let f = format!("{prefix}{v}");
            if !files.contains(&f) {
                files.push(f);
            }
        }
    }
    struct Ctx<'a, 'i> {
        graphs: Vec<roxmltree::Node<'a, 'i>>,
        count: usize,
    }
    fn trace<'a, 'i>(ctx: &mut Ctx<'a, 'i>, scope: &[roxmltree::Node<'a, 'i>], n: roxmltree::Node<'a, 'i>, key: String, depth: usize, seen: &mut HashSet<roxmltree::NodeId>) -> Node {
        ctx.count += 1;
        let ty = n.attribute("type").unwrap_or("");
        let value = format!("{} ({ty})", n.tag_name().name());
        if depth > MAX_DEPTH || !seen.insert(n.id()) || ctx.count > 20_000 {
            return Node::leaf(key, format!("{value}, shown above"), Shape::Text);
        }
        let mut kids = Vec::new();
        for i in n.children().filter(|c| c.is_element() && c.tag_name().name() == "input") {
            kids.push(input(ctx, scope, i, depth, seen));
        }
        seen.remove(&n.id());
        Node { key, value, shape: Shape::Dict, children: kids }
    }
    fn input<'a, 'i>(ctx: &mut Ctx<'a, 'i>, scope: &[roxmltree::Node<'a, 'i>], i: roxmltree::Node<'a, 'i>, depth: usize, seen: &mut HashSet<roxmltree::NodeId>) -> Node {
        let key = i.attribute("name").unwrap_or("?").to_string();
        let ty = i.attribute("type").unwrap_or("");
        if let Some(src) = i.attribute("nodename") {
            if let Some(n) = scope.iter().find(|n| n.attribute("name") == Some(src)).copied() {
                let mut t = trace(ctx, scope, n, key, depth + 1, seen);
                t.value = format!("from {src}: {}", t.value);
                return t;
            }
            return Node::leaf(key, format!("from {src} (not found)"), Shape::Null);
        }
        if let Some(g) = i.attribute("nodegraph") {
            let out = i.attribute("output").unwrap_or("out");
            let Some(graph) = ctx.graphs.iter().find(|n| n.attribute("name") == Some(g)).copied() else {
                return Node::leaf(key, format!("from graph {g} (not found)"), Shape::Null);
            };
            let inner: Vec<_> = graph.children().filter(|c| c.is_element()).collect();
            let o = inner.iter().find(|c| c.tag_name().name() == "output" && c.attribute("name") == Some(out)).copied();
            let src = o.and_then(|o| o.attribute("nodename"));
            if let Some(n) = src.and_then(|s| inner.iter().find(|c| c.attribute("name") == Some(s)).copied()) {
                let mut t = trace(ctx, &inner, n, key, depth + 1, seen);
                t.value = format!("from {g}.{out}: {}", t.value);
                return t;
            }
            return Node::leaf(key, format!("from graph {g}, output {out}"), Shape::Text);
        }
        if let Some(f) = i.attribute("interfacename") {
            return Node::leaf(key, format!("from graph input {f}"), Shape::Text);
        }
        let v = i.attribute("value").unwrap_or("");
        Node::leaf(key, if ty.is_empty() { v.to_string() } else { format!("{v} ({ty})") }, if ty == "filename" || ty == "string" { Shape::Text } else { Shape::Number })
    }
    let doc_nodes: Vec<_> = top.iter().filter(|n| is_node(n)).copied().collect();
    let graphs: Vec<_> = top.iter().filter(|n| n.tag_name().name() == "nodegraph").copied().collect();
    let defs: Vec<_> = top.iter().filter(|n| n.tag_name().name() == "nodedef").copied().collect();
    let includes = root.descendants().filter(|n| n.is_element() && matches!(n.tag_name().name(), "include")).count();
    let mut ctx = Ctx { graphs: graphs.clone(), count: 0 };
    let mut seen = HashSet::new();
    // Materials: each traced back through its shaders and the nodes feeding them.
    let materials: Vec<_> = doc_nodes.iter().filter(|n| n.attribute("type") == Some("material")).copied().collect();
    let mut shader_types: Vec<(String, usize)> = Vec::new();
    for n in doc_nodes.iter().filter(|n| n.attribute("type").is_some_and(|t| t.ends_with("shader"))) {
        let t = n.tag_name().name().to_string();
        match shader_types.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 += 1,
            None => shader_types.push((t, 1)),
        }
    }
    let mut nodes = Vec::new();
    if !materials.is_empty() {
        let kids = materials.iter().map(|m| trace(&mut ctx, &doc_nodes, *m, attr(m, "name"), 0, &mut seen)).collect::<Vec<_>>();
        nodes.push(Node::group("Materials", None, kids));
    } else {
        // No materials: the document's own outputs, or its loose nodes that nothing feeds from.
        let used: HashSet<&str> = root.descendants().filter_map(|n| n.attribute("nodename")).collect();
        let ends: Vec<_> = doc_nodes.iter().filter(|n| !used.contains(n.attribute("name").unwrap_or(""))).copied().collect();
        if !ends.is_empty() {
            let kids = ends.iter().map(|m| trace(&mut ctx, &doc_nodes, *m, attr(m, "name"), 0, &mut seen)).collect::<Vec<_>>();
            nodes.push(Node::group("Nodes", None, kids));
        }
    }
    if !graphs.is_empty() {
        let mut kids = Vec::new();
        for g in &graphs {
            let inner: Vec<_> = g.children().filter(|c| c.is_element()).collect();
            let mut outs = Vec::new();
            for o in inner.iter().filter(|c| c.tag_name().name() == "output") {
                let key = format!("output {}", attr(o, "name"));
                match o.attribute("nodename").and_then(|s| inner.iter().find(|c| c.attribute("name") == Some(s)).copied()) {
                    Some(n) => {
                        let mut t = trace(&mut ctx, &inner, n, key, 0, &mut seen);
                        t.value = format!("from {}: {}", attr(&n, "name"), t.value);
                        outs.push(t);
                    }
                    None => outs.push(Node::leaf(key, attr(o, "type"), Shape::Text)),
                }
            }
            let what = if g.attribute("nodedef").is_some() { format!("implements {}", attr(g, "nodedef")) } else { plural(inner.iter().filter(|n| is_node(n)).count(), "node", "nodes") };
            kids.push(Node::group(attr(g, "name"), Some(what), outs));
        }
        nodes.push(Node::group("Node graphs", None, kids));
    }
    if !defs.is_empty() {
        let kids = defs
            .iter()
            .take(5000)
            .map(|d| {
                let inputs: Vec<Node> = d.children().filter(|c| c.is_element() && c.tag_name().name() == "input").map(|i| Node::leaf(attr(&i, "name"), format!("{} ({})", attr(&i, "value"), attr(&i, "type")), Shape::Number)).collect();
                let doc = d.attribute("doc").map(|s| format!(": {}", clip(s, 80))).unwrap_or_default();
                Node::group(attr(d, "name"), Some(format!("{}{doc}", attr(d, "node"))), inputs)
            })
            .collect();
        nodes.push(Node::group("Node definitions", None, kids));
    }
    let mut missing = 0;
    nodes.extend(files_node(&files, dir, &mut missing));
    let mut facts: Vec<(&'static str, String)> = vec![("Format", format!("MaterialX {}", attr(&root, "version")).trim().to_string())];
    if let Some(cs) = root.attribute("colorspace") {
        facts.push(("Colour space", cs.into()));
    }
    if !materials.is_empty() {
        facts.push(("Materials", materials.len().to_string()));
    }
    if !shader_types.is_empty() {
        facts.push(("Shaders", shader_types.iter().map(|(t, n)| if *n == 1 { t.clone() } else { format!("{t} ×{n}") }).collect::<Vec<_>>().join(", ")));
    }
    let all_nodes = doc_nodes.len() + graphs.iter().map(|g| g.children().filter(|c| c.is_element() && is_node(c)).count()).sum::<usize>();
    facts.push(("Nodes", all_nodes.to_string()));
    if !graphs.is_empty() {
        facts.push(("Node graphs", graphs.len().to_string()));
    }
    if !defs.is_empty() {
        facts.push(("Node definitions", defs.len().to_string()));
    }
    if !files.is_empty() {
        facts.push(("Textures", if missing > 0 { format!("{} ({missing} missing)", files.len()) } else { files.len().to_string() }));
    }
    if includes > 0 {
        facts.push(("Includes", format!("{} (not followed)", includes)));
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
        n.children.iter().find(|c| c.key == k).unwrap_or_else(|| panic!("no {k} under {} in {:?}", n.key, n.children.iter().map(|c| &c.key).collect::<Vec<_>>()))
    }

    const SCENE: &str = r#"#usda 1.0
(
    defaultPrim = "World"
    upAxis = "Y"
    metersPerUnit = 0.01
    doc = """A test
scene"""
)

def Xform "World" (
    kind = "assembly"
)
{
    def Mesh "Floor"
    {
        float3[] extent = [(-1, 0, -1), (1, 0, 1)]
        int[] faceVertexCounts = [4]
        point3f[] points = [(-1, 0, -1), (1, 0, -1),
            (1, 0, 1), (-1, 0, 1)]
        rel material:binding = </World/Looks/Wood>
    }
    def "Chair" (
        prepend references = @./chair.usda@</Chair>
    )
    {
    }
    def Scope "Looks"
    {
        def Material "Wood"
        {
            token outputs:surface.connect = </World/Looks/Wood/Shader.outputs:surface>
            def Shader "Shader"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (0.6, 0.4, 0.2)
                asset inputs:file = @textures/wood.png@
            }
        }
    }
    variantSet "size" = {
        "small" {
            double radius = 1
        }
        "large" {
            def Sphere "Big" {}
        }
    }
}
"#;

    #[test]
    fn reads_usd_scenes() {
        let t = usda(SCENE, "scene.usda", None).unwrap();
        assert_eq!(fact(&t, "Default prim"), "World");
        assert_eq!(fact(&t, "Up axis"), "Y");
        assert_eq!(fact(&t, "Units"), "centimetres");
        assert!(fact(&t, "Prims").starts_with("7 ("), "{:?}", t.facts);
        assert_eq!(fact(&t, "Materials"), "1, bound 1 time");
        assert_eq!(fact(&t, "Variants"), "2");
        assert_eq!(fact(&t, "Files it uses"), "2");
        let world = child(child(&t.root, "Scene"), "World");
        assert_eq!(world.value, "Xform (assembly)");
        let floor = child(world, "Floor");
        assert_eq!(floor.value, "Mesh");
        assert_eq!(child(floor, "material:binding").value, "rel = </World/Looks/Wood>");
        assert!(child(floor, "points").value.starts_with("point3f[] = [(-1, 0, -1), (1, 0, -1), (1"));
        assert_eq!(child(child(world, "Chair"), "references").value, "@./chair.usda@ </Chair>");
        let shader = child(child(child(world, "Looks"), "Wood"), "Shader");
        assert_eq!(child(shader, "inputs:diffuseColor").value, "color3f = (0.6, 0.4, 0.2)");
        let size = child(world, "{size}");
        assert_eq!(child(size, "large").children[0].key, "Big");
        // Files beside it are checked.
        let dir = std::env::temp_dir().join(format!("fs-usda-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("textures")).unwrap();
        std::fs::write(dir.join("textures/wood.png"), b"x").unwrap();
        let t = usda(SCENE, "scene.usda", Some(&dir)).unwrap();
        assert_eq!(fact(&t, "Files it uses"), "2 (1 missing)");
        assert_eq!(child(child(&t.root, "Files it uses"), "./chair.usda").value, "missing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_usdz_packages() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("fs-usdz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("thing.usdz");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file("thing.usda", o).unwrap();
        z.write_all(SCENE.as_bytes()).unwrap();
        z.start_file("textures/wood.png", o).unwrap();
        z.write_all(b"png").unwrap();
        z.finish().unwrap();
        let t = read(&p).unwrap();
        assert_eq!(fact(&t, "Format"), "USD package (usdz)");
        assert_eq!(fact(&t, "Root layer"), "thing.usda");
        assert!(t.root.children.iter().any(|c| c.key == "Package"));
        assert!(child(&t.root, "Scene").children.iter().any(|c| c.key == "World"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn traces_materialx_graphs() {
        let doc = r#"<?xml version="1.0"?>
<materialx version="1.38" colorspace="lin_rec709">
  <nodegraph name="NG_wood">
    <image name="grain" type="color3">
      <input name="file" type="filename" value="wood.png" />
    </image>
    <multiply name="tint" type="color3">
      <input name="in1" type="color3" nodename="grain" />
      <input name="in2" type="color3" value="0.9, 0.7, 0.5" />
    </multiply>
    <output name="out" type="color3" nodename="tint" />
  </nodegraph>
  <standard_surface name="SR_wood" type="surfaceshader">
    <input name="base_color" type="color3" nodegraph="NG_wood" output="out" />
    <input name="specular_roughness" type="float" value="0.4" />
  </standard_surface>
  <surfacematerial name="M_wood" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_wood" />
  </surfacematerial>
</materialx>"#;
        let t = materialx(doc, "wood.mtlx", None).unwrap();
        assert_eq!(fact(&t, "Format"), "MaterialX 1.38");
        assert_eq!(fact(&t, "Materials"), "1");
        assert_eq!(fact(&t, "Shaders"), "standard_surface");
        assert_eq!(fact(&t, "Nodes"), "4");
        assert_eq!(fact(&t, "Textures"), "1");
        let m = child(child(&t.root, "Materials"), "M_wood");
        let shader = child(m, "surfaceshader");
        assert_eq!(shader.value, "from SR_wood: standard_surface (surfaceshader)");
        let base = child(shader, "base_color");
        assert_eq!(base.value, "from NG_wood.out: multiply (color3)");
        assert_eq!(child(child(base, "in1"), "file").value, "wood.png (filename)");
        assert_eq!(child(shader, "specular_roughness").value, "0.4 (float)");
        assert!(child(&t.root, "Node graphs").children[0].children[0].key == "output out");
    }
}
