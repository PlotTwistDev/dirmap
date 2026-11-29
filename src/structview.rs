//! Structured files as trees and tables: property lists (XML and binary), JSON and XML as a tree
//! of keys and values to fold open, and Apple strings tables (`.strings`, `.loctable`) as a table
//! of keys and translations.
//!
//! Everything is read into memory with a cap on the file size and on the number of nodes kept,
//! and nothing in a file is followed, fetched or run.

use std::path::Path;

/// The largest file read as a tree.
pub const MAX_FILE: u64 = 16 << 20;
/// The most nodes kept; the rest are counted and left out.
pub const MAX_NODES: usize = 100_000;
/// The deepest nesting kept.
const MAX_DEPTH: usize = 64;
/// The longest value shown in full.
const MAX_VALUE: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Dict,
    List,
    Text,
    Number,
    Bool,
    Date,
    Data,
    Null,
    /// An XML element.
    Element,
}

#[derive(Clone, Debug)]
pub struct Node {
    /// Its key in a dictionary, index in a list, or element name.
    pub key: String,
    /// A leaf's value, or a short summary of what's inside ("12 items").
    pub value: String,
    pub shape: Shape,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug)]
pub struct Tree {
    pub root: Node,
    /// Nodes kept, and nodes left out past [`MAX_NODES`] or [`MAX_DEPTH`].
    pub entries: usize,
    pub dropped: usize,
    pub facts: Vec<(&'static str, String)>,
    /// Made by another reader (a program or model): its groups start folded, except short
    /// lists, rather than opening everything in a small file.
    pub compact: bool,
}

struct Budget {
    used: usize,
    dropped: usize,
}

impl Budget {
    fn take(&mut self) -> bool {
        if self.used >= MAX_NODES {
            self.dropped += 1;
            false
        } else {
            self.used += 1;
            true
        }
    }
}

fn clip(s: &str) -> String {
    if s.len() <= MAX_VALUE {
        return s.to_string();
    }
    let mut end = MAX_VALUE;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What a file is, from its name and first bytes, when it can be shown as a tree.
pub fn wants_tree(name: &str, head: &[u8]) -> bool {
    let n = name.to_ascii_lowercase();
    if head.starts_with(b"bplist00") {
        return true;
    }
    let ext = n.rsplit('.').next().unwrap_or("");
    matches!(ext, "plist" | "stringsdict" | "json" | "xml" | "entitlements" | "xcprivacy" | "mobileconfig" | "geojson" | "jsonc" | "webmanifest" | "aupreset" | "rematerial" | "rematerialdefinition")
}

/// Whether a file of this name is an Apple strings table, shown as a table.
pub fn is_strings_table(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".strings") || n.ends_with(".loctable")
}

fn read_capped(path: &Path) -> Result<Vec<u8>, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE {
        return Err(format!("Too large to show as a tree ({})", crate::scan::human(len)));
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// Read a property list, JSON or XML file as a tree.
pub fn read(path: &Path) -> Result<Tree, String> {
    let b = read_capped(path)?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    parse(&name, &b)
}

pub fn parse(name: &str, b: &[u8]) -> Result<Tree, String> {
    // UTF-16 text (Xcode writes some .stringsdict files this way): read as UTF-8.
    let utf8;
    let b = if b.starts_with(b"\xFF\xFE") || b.starts_with(b"\xFE\xFF") {
        let t = decode_text(b).ok_or("Not text")?;
        utf8 = t.replacen("encoding=\"UTF-16\"", "encoding=\"UTF-8\"", 1).replacen("encoding=\"utf-16\"", "encoding=\"UTF-8\"", 1).into_bytes();
        &utf8[..]
    } else {
        b
    };
    let trimmed = trim_start(b);
    let mut budget = Budget { used: 0, dropped: 0 };
    let (root, format) = if b.starts_with(b"bplist00") {
        let v = plist::Value::from_reader(std::io::Cursor::new(b)).map_err(|e| format!("Couldn't read the property list: {e}"))?;
        (from_plist(name.to_string(), &v, 0, &mut budget), "Property list (binary)")
    } else if trimmed.starts_with(b"<") && is_plist_xml(trimmed) {
        let v = plist::Value::from_reader_xml(std::io::Cursor::new(b)).map_err(|e| format!("Couldn't read the property list: {e}"))?;
        (from_plist(name.to_string(), &v, 0, &mut budget), "Property list (XML)")
    } else if trimmed.starts_with(b"<") {
        let text = std::str::from_utf8(b).map_err(|_| "The XML isn't UTF-8 text".to_string())?;
        let doc = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).map_err(|e| format!("Couldn't read the XML: {e}"))?;
        (from_xml(doc.root_element(), 0, &mut budget), "XML")
    } else if trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
        let v: serde_json::Value = serde_json::from_slice(b).map_err(|e| format!("Couldn't read the JSON: {e}"))?;
        (from_json(name.to_string(), &v, 0, &mut budget), "JSON")
    } else {
        return Err("Not a property list, JSON or XML file".into());
    };
    let mut facts = vec![("Format", format.to_string())];
    facts.push(("Top level", root.value.clone()));
    facts.push(("Entries", if budget.dropped > 0 { format!("{} ({} more not shown)", budget.used, budget.dropped) } else { budget.used.to_string() }));
    let depth = depth_of(&root);
    facts.push(("Deepest nesting", depth.to_string()));
    preset_facts(&root, &mut facts);
    if name.to_ascii_lowercase().contains(".rematerial") {
        rematerial_facts(&root, &mut facts);
    }
    Ok(Tree { root, entries: budget.used, dropped: budget.dropped, facts, compact: false })
}

impl Node {
    /// A leaf: a key and its value.
    pub fn leaf(key: impl Into<String>, value: impl Into<String>, shape: Shape) -> Node {
        Node { key: key.into(), value: value.into(), shape, children: Vec::new() }
    }

    /// A group of nodes, its value saying how many there are ("12 items"), or `value` when given.
    pub fn group(key: impl Into<String>, value: Option<String>, children: Vec<Node>) -> Node {
        let value = value.unwrap_or_else(|| count(children.len(), "item", "items"));
        Node { key: key.into(), value, shape: Shape::Dict, children }
    }

    /// How many nodes it holds, itself included.
    pub fn size(&self) -> usize {
        1 + self.children.iter().map(Node::size).sum::<usize>()
    }
}

impl Tree {
    /// A tree made by another reader (a program's or model's parts), with its facts.
    pub fn made(name: &str, children: Vec<Node>, facts: Vec<(&'static str, String)>) -> Tree {
        let root = Node::group(name, None, children);
        let entries = root.size() - 1;
        Tree { root, entries, dropped: 0, facts, compact: true }
    }

    /// The tree as indented "key: value" lines, for map tiles.
    pub fn outline(&self, max_lines: usize) -> String {
        fn walk(n: &Node, depth: usize, out: &mut Vec<String>, max: usize) {
            for c in &n.children {
                if out.len() >= max {
                    return;
                }
                let value: String = c.value.chars().take(120).collect::<String>().replace('\n', " ");
                out.push(format!("{}{}: {}", "  ".repeat(depth), c.key, value));
                walk(c, depth + 1, out, max);
            }
        }
        let mut out = Vec::new();
        walk(&self.root, 0, &mut out, max_lines);
        out.join("\n")
    }
}

/// An Audio Unit preset (.aupreset): which plug-in it's for, from its four-letter codes.
/// A RealityKit material (.rematerial, .rematerialdefinition): its name, the definition it
/// builds on, and how many constants, textures and buffers it sets.
fn rematerial_facts(root: &Node, facts: &mut Vec<(&'static str, String)>) {
    let get = |n: &Node, k: &str| n.children.iter().find(|c| c.key == k).cloned();
    if let Some(n) = get(root, "Name") {
        facts.push(("Material", n.value.clone()));
    }
    if let Some(d) = get(root, "MaterialDefinition").or_else(|| get(root, "OverrideMaterial")) {
        facts.push(("Built on", d.value.clone()));
    }
    if let Some(p) = get(root, "Parameters") {
        for (k, label) in [("Constants", "Constants"), ("Textures", "Textures"), ("Buffers", "Buffers")] {
            if let Some(g) = get(&p, k) {
                facts.push((label, g.children.len().to_string()));
            }
        }
        let colours = get(&p, "Constants").map_or(0, |c| c.children.iter().filter(|v| v.key.to_ascii_lowercase().contains("color") || v.key.to_ascii_lowercase().contains("tint")).count());
        if colours > 0 {
            facts.push(("Colours", colours.to_string()));
        }
    }
    if let Some(t) = get(root, "Techniques") {
        facts.push(("Techniques", t.children.len().to_string()));
    }
}

fn preset_facts(root: &Node, facts: &mut Vec<(&'static str, String)>) {
    let get = |k: &str| root.children.iter().find(|c| c.key == k);
    let code = |k: &str| {
        let v: i64 = get(k)?.value.trim().parse().ok()?;
        let b = (v as u32).to_be_bytes();
        b.iter().all(|c| c.is_ascii_graphic() || *c == b' ').then(|| String::from_utf8_lossy(&b).into_owned())
    };
    let (Some(ty), Some(sub), Some(maker)) = (code("type"), code("subtype"), code("manufacturer")) else { return };
    let kind = match ty.as_str() {
        "aufx" => "Effect",
        "aumu" => "Instrument",
        "aumf" => "Effect with MIDI",
        "aumi" => "MIDI processor",
        "augn" => "Generator",
        "aufc" => "Format converter",
        "aumx" => "Mixer",
        "aupn" => "Panner",
        _ => "Audio Unit",
    };
    facts.insert(0, ("Audio Unit", format!("{kind} ({ty}), subtype {sub}, by {}", if maker == "appl" { "Apple (appl)".to_string() } else { maker })));
    if let Some(n) = get("name").filter(|n| n.shape == Shape::Text) {
        facts.insert(0, ("Preset", n.value.clone()));
    }
    for (k, label) in [("jucePluginState", "Plug-in state"), ("vstdata", "Plug-in state"), ("data", "Plug-in state")] {
        if let Some(n) = get(k).filter(|n| n.shape == Shape::Data) {
            facts.push((label, n.value.clone()));
            break;
        }
    }
}

fn depth_of(n: &Node) -> usize {
    n.children.iter().map(depth_of).max().map_or(0, |d| d + 1)
}

fn trim_start(b: &[u8]) -> &[u8] {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    let i = b.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(b.len());
    &b[i..]
}

fn is_plist_xml(b: &[u8]) -> bool {
    let head = &b[..b.len().min(400)];
    head.windows(6).any(|w| w == b"<plist") || head.windows(14).any(|w| w == b"//DTD PLIST 1.")
}

fn from_plist(key: String, v: &plist::Value, depth: usize, budget: &mut Budget) -> Node {
    use plist::Value as V;
    let leaf = |value: String, shape| Node { key: key.clone(), value, shape, children: Vec::new() };
    match v {
        V::Dictionary(d) => {
            let mut children = Vec::new();
            if depth < MAX_DEPTH {
                for (k, v) in d {
                    if !budget.take() {
                        continue;
                    }
                    children.push(from_plist(k.clone(), v, depth + 1, budget));
                }
            } else {
                budget.dropped += d.len();
            }
            Node { key, value: count(d.len(), "key", "keys"), shape: Shape::Dict, children }
        }
        V::Array(a) => {
            let mut children = Vec::new();
            if depth < MAX_DEPTH {
                for (i, v) in a.iter().enumerate() {
                    if !budget.take() {
                        continue;
                    }
                    children.push(from_plist(i.to_string(), v, depth + 1, budget));
                }
            } else {
                budget.dropped += a.len();
            }
            Node { key, value: count(a.len(), "item", "items"), shape: Shape::List, children }
        }
        V::String(s) => leaf(clip(s), Shape::Text),
        V::Boolean(b) => leaf(b.to_string(), Shape::Bool),
        V::Integer(i) => leaf(i.as_signed().map(|i| i.to_string()).or(i.as_unsigned().map(|u| u.to_string())).unwrap_or_default(), Shape::Number),
        V::Real(r) => leaf(r.to_string(), Shape::Number),
        V::Date(d) => leaf(d.to_xml_format(), Shape::Date),
        V::Data(d) => leaf(data_summary(d), Shape::Data),
        V::Uid(u) => leaf(format!("UID {}", u.get()), Shape::Number),
        _ => leaf(String::new(), Shape::Null),
    }
}

/// A data value: its size and first bytes, or what it holds when that's recognisable.
fn data_summary(d: &[u8]) -> String {
    let size = crate::scan::human(d.len() as u64);
    if d.starts_with(b"bplist00") {
        return format!("{size} (a binary property list)");
    }
    if let Some(f) = crate::formats::sniff(d) {
        return format!("{size} ({})", f.name);
    }
    let hex: Vec<String> = d.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!("{size}: {}{}", hex.join(" "), if d.len() > 16 { " …" } else { "" })
}

fn from_json(key: String, v: &serde_json::Value, depth: usize, budget: &mut Budget) -> Node {
    use serde_json::Value as V;
    let leaf = |value: String, shape| Node { key: key.clone(), value, shape, children: Vec::new() };
    match v {
        V::Object(o) => {
            let mut children = Vec::new();
            if depth < MAX_DEPTH {
                for (k, v) in o {
                    if !budget.take() {
                        continue;
                    }
                    children.push(from_json(k.clone(), v, depth + 1, budget));
                }
            } else {
                budget.dropped += o.len();
            }
            Node { key, value: count(o.len(), "key", "keys"), shape: Shape::Dict, children }
        }
        V::Array(a) => {
            let mut children = Vec::new();
            if depth < MAX_DEPTH {
                for (i, v) in a.iter().enumerate() {
                    if !budget.take() {
                        continue;
                    }
                    children.push(from_json(i.to_string(), v, depth + 1, budget));
                }
            } else {
                budget.dropped += a.len();
            }
            Node { key, value: count(a.len(), "item", "items"), shape: Shape::List, children }
        }
        V::String(s) => leaf(clip(s), Shape::Text),
        V::Number(n) => leaf(n.to_string(), Shape::Number),
        V::Bool(b) => leaf(b.to_string(), Shape::Bool),
        V::Null => leaf("null".into(), Shape::Null),
    }
}

fn from_xml(e: roxmltree::Node, depth: usize, budget: &mut Budget) -> Node {
    let mut children = Vec::new();
    for a in e.attributes() {
        if !budget.take() {
            continue;
        }
        children.push(Node { key: format!("@{}", a.name()), value: clip(a.value()), shape: Shape::Text, children: Vec::new() });
    }
    let elements: Vec<_> = e.children().filter(|c| c.is_element()).collect();
    let text: String = e.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect::<String>();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if depth < MAX_DEPTH {
        for c in &elements {
            if !budget.take() {
                continue;
            }
            children.push(from_xml(*c, depth + 1, budget));
        }
    } else {
        budget.dropped += elements.len();
    }
    let value = if elements.is_empty() {
        clip(&text)
    } else if !text.is_empty() {
        format!("{} · {}", count(elements.len(), "element", "elements"), clip(&text))
    } else {
        count(elements.len(), "element", "elements")
    };
    Node { key: e.tag_name().name().to_string(), value, shape: Shape::Element, children }
}

/// An Apple strings table as a table: one sheet with Key and Value columns, or, for a
/// `.loctable` (every language in one file), one sheet per language.
pub fn read_strings(path: &Path) -> Result<crate::sheets::Book, String> {
    let b = read_capped(path)?;
    parse_strings(&b)
}

pub fn parse_strings(b: &[u8]) -> Result<crate::sheets::Book, String> {
    let sheet = |name: String, pairs: Vec<(String, String)>| crate::sheets::Sheet {
        name,
        size: (pairs.len(), 2),
        rows: pairs.into_iter().map(|(k, v)| vec![k, v]).collect(),
        heads: vec!["Key".into(), "Value".into()],
        rows_known: true,
        bytes: None,
    };
    let mut sheets = Vec::new();
    let mut format = "Strings table";
    if b.starts_with(b"bplist00") || trim_start(b).starts_with(b"<?xml") || trim_start(b).starts_with(b"<plist") {
        let v = plist::Value::from_reader(std::io::Cursor::new(b)).map_err(|e| format!("Couldn't read the strings table: {e}"))?;
        let d = v.as_dictionary().ok_or("Not a strings table")?;
        let flat = |d: &plist::Dictionary| -> Vec<(String, String)> {
            d.iter()
                .map(|(k, v)| (k.clone(), v.as_string().map(clip).unwrap_or_else(|| from_plist(String::new(), v, MAX_DEPTH, &mut Budget { used: 0, dropped: 0 }).value)))
                .collect()
        };
        // A .loctable: languages, each a dictionary of strings.
        let langs = d.iter().filter(|(k, _)| !k.starts_with("LocProvenance")).all(|(k, v)| v.as_dictionary().is_some() && looks_like_language(k));
        if langs && !d.is_empty() {
            format = "Strings table, every language (loctable)";
            let mut names: Vec<&String> = d.keys().filter(|k| !k.starts_with("LocProvenance")).collect();
            // English first, then the rest by name.
            names.sort_by_key(|k| (!(k.as_str() == "en" || k.starts_with("en_") || k.as_str() == "Base"), k.to_string()));
            for k in names.into_iter().take(500) {
                sheets.push(sheet(k.clone(), flat(d[k].as_dictionary().unwrap())));
            }
        } else {
            sheets.push(sheet("Strings".into(), flat(d)));
        }
    } else {
        let text = decode_text(b).ok_or("The strings table isn't text")?;
        sheets.push(sheet("Strings".into(), parse_openstep(&text)?));
    }
    let total = sheets.len();
    let mut facts = vec![("Format", format.to_string())];
    if total > 1 {
        facts.push(("Languages", total.to_string()));
    }
    facts.push(("Strings", sheets.first().map_or(0, |s| s.rows.len()).to_string()));
    Ok(crate::sheets::Book { sheets, total, noun: if total > 1 { "languages" } else { "tables" }, facts })
}

fn looks_like_language(k: &str) -> bool {
    k == "Base" || k.starts_with("LocProvenance") || (k.len() >= 2 && k.len() <= 12 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && k.chars().next().is_some_and(|c| c.is_ascii_lowercase()))
}

/// Text in UTF-16 (with a byte-order mark, as older strings files are) or UTF-8.
fn decode_text(b: &[u8]) -> Option<String> {
    let utf16 = |b: &[u8], be: bool| -> String {
        let units: Vec<u16> = b.chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(r) = b.strip_prefix(b"\xFF\xFE") {
        Some(utf16(r, false))
    } else if let Some(r) = b.strip_prefix(b"\xFE\xFF") {
        Some(utf16(r, true))
    } else {
        std::str::from_utf8(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).ok().map(str::to_string)
    }
}

/// The old-style `"key" = "value";` format, with comments.
fn parse_openstep(t: &str) -> Result<Vec<(String, String)>, String> {
    let c: Vec<char> = t.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    let skip = |i: &mut usize| loop {
        while *i < c.len() && c[*i].is_whitespace() {
            *i += 1;
        }
        if c.get(*i) == Some(&'/') && c.get(*i + 1) == Some(&'*') {
            *i += 2;
            while *i + 1 < c.len() && !(c[*i] == '*' && c[*i + 1] == '/') {
                *i += 1;
            }
            *i = (*i + 2).min(c.len());
        } else if c.get(*i) == Some(&'/') && c.get(*i + 1) == Some(&'/') {
            while *i < c.len() && c[*i] != '\n' {
                *i += 1;
            }
        } else {
            break;
        }
    };
    let word = |i: &mut usize| -> Option<String> {
        if c.get(*i) == Some(&'"') {
            *i += 1;
            let mut s = String::new();
            while *i < c.len() && c[*i] != '"' {
                if c[*i] == '\\' && *i + 1 < c.len() {
                    *i += 1;
                    match c[*i] {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        'U' | 'u' => {
                            let hex: String = c[*i + 1..(*i + 5).min(c.len())].iter().collect();
                            if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                s.push(ch);
                                *i += 4;
                            }
                        }
                        other => s.push(other),
                    }
                } else {
                    s.push(c[*i]);
                }
                *i += 1;
            }
            *i += 1;
            Some(s)
        } else {
            let start = *i;
            while *i < c.len() && (c[*i].is_alphanumeric() || "_.$:/-".contains(c[*i])) {
                *i += 1;
            }
            (*i > start).then(|| c[start..*i].iter().collect())
        }
    };
    loop {
        skip(&mut i);
        if i >= c.len() || out.len() >= MAX_NODES {
            break;
        }
        let Some(k) = word(&mut i) else { return if out.is_empty() { Err("Not a strings table".into()) } else { Ok(out) } };
        skip(&mut i);
        let v = if c.get(i) == Some(&'=') {
            i += 1;
            skip(&mut i);
            word(&mut i).unwrap_or_default()
        } else {
            k.clone()
        };
        skip(&mut i);
        if c.get(i) == Some(&';') {
            i += 1;
        } else if out.is_empty() {
            return Err("Not a strings table".into());
        }
        out.push((k, clip(&v)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(n: &'a Node, key: &str) -> Option<&'a Node> {
        n.children.iter().find(|c| c.key == key)
    }

    #[test]
    fn reads_binary_and_xml_property_lists() {
        let mut d = plist::Dictionary::new();
        d.insert("CFBundleName".into(), "Demo".into());
        d.insert("Count".into(), plist::Value::Integer(3.into()));
        d.insert("Flags".into(), plist::Value::Array(vec![true.into(), false.into()]));
        d.insert("Blob".into(), plist::Value::Data(b"\x89PNG\r\n\x1a\n0000".to_vec()));
        let v = plist::Value::Dictionary(d);
        let mut bin = Vec::new();
        v.to_writer_binary(&mut bin).unwrap();
        let t = parse("info.plist", &bin).unwrap();
        assert_eq!(t.root.value, "4 keys");
        assert_eq!(find(&t.root, "CFBundleName").unwrap().value, "Demo");
        assert_eq!(find(&t.root, "Flags").unwrap().children.len(), 2);
        assert!(find(&t.root, "Blob").unwrap().value.contains("PNG"));
        assert_eq!(t.facts[0].1, "Property list (binary)");
        let mut xml = Vec::new();
        v.to_writer_xml(&mut xml).unwrap();
        let t = parse("Info.plist", &xml).unwrap();
        assert_eq!(t.facts[0].1, "Property list (XML)");
        assert_eq!(find(&t.root, "Count").unwrap().value, "3");
        // Cut short: an error, not a panic.
        assert!(parse("x.plist", &bin[..20]).is_err());
        assert!(t.outline(10).lines().any(|l| l == "CFBundleName: Demo"));
        assert!(t.outline(10).lines().any(|l| l == "  0: true"));
    }

    #[test]
    fn reads_json_and_xml() {
        let t = parse("a.json", br#"{"name": "x", "list": [1, 2, {"deep": null}]}"#).unwrap();
        assert_eq!(find(&t.root, "list").unwrap().value, "3 items");
        assert_eq!(t.facts.iter().find(|f| f.0 == "Deepest nesting").unwrap().1, "3");
        let t = parse("a.xml", br#"<?xml version="1.0"?><root a="1"><item>one</item><item>two</item></root>"#).unwrap();
        assert_eq!(t.root.key, "root");
        assert_eq!(t.root.children[0].key, "@a");
        assert_eq!(t.root.children[2].value, "two");
        assert!(parse("a.json", b"{not json").is_err());
    }

    #[test]
    fn keeps_a_cap_on_nodes() {
        let big = format!("[{}]", vec!["0"; MAX_NODES + 10].join(","));
        let t = parse("big.json", big.as_bytes()).unwrap();
        assert_eq!(t.facts.iter().find(|f| f.0 == "Entries").unwrap().1, format!("{MAX_NODES} (10 more not shown)"));
        assert_eq!(t.dropped, 10);
        // Deep nesting doesn't overflow the stack.
        let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
        assert!(parse("deep.json", deep.as_bytes()).is_ok());
    }

    #[test]
    fn reads_strings_tables() {
        let t = "/* Title */\n\"Hello\" = \"Bonjour\";\n// line comment\n\"Quote\" = \"Il a dit \\\"oui\\\"\\n\";\nBare = word;\n";
        let b = parse_strings(t.as_bytes()).unwrap();
        assert_eq!(b.sheets[0].rows, vec![vec!["Hello".to_string(), "Bonjour".into()], vec!["Quote".into(), "Il a dit \"oui\"\n".into()], vec!["Bare".into(), "word".into()]]);
        // UTF-16 with a byte-order mark.
        let u: Vec<u8> = [0xFF, 0xFE].into_iter().chain("\"a\" = \"b\";".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(parse_strings(&u).unwrap().sheets[0].rows, vec![vec!["a".to_string(), "b".into()]]);
        assert!(parse_strings(b"\x00\x01binary").is_err());
    }

    #[test]
    fn reads_loctables_by_language() {
        let mut fr = plist::Dictionary::new();
        fr.insert("Hello".into(), "Bonjour".into());
        let mut en = plist::Dictionary::new();
        en.insert("Hello".into(), "Hello".into());
        let mut d = plist::Dictionary::new();
        d.insert("fr".into(), plist::Value::Dictionary(fr));
        d.insert("en".into(), plist::Value::Dictionary(en));
        let mut b = Vec::new();
        plist::Value::Dictionary(d).to_writer_binary(&mut b).unwrap();
        let book = parse_strings(&b).unwrap();
        assert_eq!(book.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["en", "fr"]);
        assert_eq!(book.sheets[1].rows[0][1], "Bonjour");
    }

    #[test]
    fn realitykit_materials_say_what_they_set() {
        let j = br#"{"Name": "throttleGhosted", "MaterialDefinition": "engine:pbr.rematerialdefinition", "Parameters": {"Constants": {"baseColorTint": "[0.5, 0.5, 0.5, 1.0, displayp3]", "roughnessScale": "1.0"}, "Textures": {"t0": "a"}}}"#;
        let t = parse("throttleGhosted.rematerial", j).unwrap();
        let f = |k: &str| t.facts.iter().find(|f| f.0 == k).map(|f| f.1.clone());
        assert_eq!(f("Built on").as_deref(), Some("engine:pbr.rematerialdefinition"));
        assert_eq!(f("Constants").as_deref(), Some("2"));
        assert_eq!(f("Textures").as_deref(), Some("1"));
        assert_eq!(f("Colours").as_deref(), Some("1"));
    }

    #[test]
    fn audio_unit_presets_name_their_plug_in() {
        let x = br#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>manufacturer</key><integer>1634758764</integer><key>name</key><string>Big Hall</string><key>subtype</key><integer>1836213622</integer><key>type</key><integer>1635083896</integer><key>version</key><integer>0</integer></dict></plist>"#;
        let t = parse("Big Hall.aupreset", x).unwrap();
        assert_eq!(t.facts[0], ("Preset", "Big Hall".to_string()));
        assert_eq!(t.facts[1].1, "Effect (aufx), subtype mrev, by Apple (appl)");
        assert!(wants_tree("Big Hall.aupreset", b""));
    }
}
