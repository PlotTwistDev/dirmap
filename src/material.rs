//! Materials from MaterialX documents (`.mtlx`) and USD text scenes (`.usda`), drawn on the
//! reference objects like shaders. A material's surface (standard_surface, OpenPBR,
//! UsdPreviewSurface, glTF PBR or unlit) is read into a few physically based inputs, each a
//! value or a picture next to the file, and turned into a WGSL fragment shader lit by the
//! studio ([`wgsl`]). Node graphs are followed only through pictures and simple steps (convert,
//! extract, normal maps, a multiply by a value); anything else is drawn at the surface's
//! default and said so. Nothing here runs: drawing happens in the shader helper, when asked.

use std::path::Path;

/// The most text read from a file to find its materials.
const TEXT_MAX: u64 = 4 << 20;
/// The most pictures a material is drawn with.
pub const TEXTURES_MAX: usize = 8;

/// What the surface does with a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    BaseColor,
    BaseWeight,
    Metallic,
    Roughness,
    Specular,
    Coat,
    CoatRoughness,
    EmissionColor,
    EmissionWeight,
    Opacity,
    Normal,
    Occlusion,
}

impl Slot {
    fn colour(self) -> bool {
        matches!(self, Slot::BaseColor | Slot::EmissionColor)
    }
}

/// Where a value comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A value in the file, under the input's own name.
    Value { name: String, v: Vec<f32> },
    /// A picture: its file (relative to the material's folder), the channel used (None for
    /// colour), whether it holds colour (sRGB) rather than data, how often it repeats, and
    /// a value it's multiplied by.
    Picture { file: String, channel: Option<usize>, colour: bool, tiling: [f32; 2], scale: Option<Vec<f32>> },
}

/// A material, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: String,
    /// The surface it uses ("standard_surface", "UsdPreviewSurface"…).
    pub model: String,
    pub unlit: bool,
    pub inputs: Vec<(Slot, Source)>,
    /// What the preview couldn't follow, and other things to know.
    pub notes: Vec<String>,
    /// Materials in the file (only the first is drawn).
    pub count: usize,
}

/// Whether the name says it could hold materials.
pub fn claims(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".mtlx") || n.ends_with(".usda")
}

/// The first material in the file at `path` that can be drawn. `text`: its text, if read already.
pub fn read(path: &Path, text: Option<&str>) -> Option<Material> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let owned;
    let text = match text {
        Some(t) => t,
        None => {
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(path).ok()?.take(TEXT_MAX).read_to_end(&mut buf).ok()?;
            owned = String::from_utf8(buf).ok()?;
            &owned
        }
    };
    if name.ends_with(".mtlx") { materialx(text) } else { usda(text) }
}

/// The surfaces understood: each input's name, what it does, and the surface's defaults for
/// what the file leaves out.
struct Model {
    name: &'static str,
    inputs: &'static [(&'static str, Slot)],
    defaults: &'static [(Slot, &'static [f32])],
    unlit: bool,
}

const MODELS: &[Model] = &[
    Model {
        name: "standard_surface",
        inputs: &[
            ("base", Slot::BaseWeight),
            ("base_color", Slot::BaseColor),
            ("metalness", Slot::Metallic),
            ("specular", Slot::Specular),
            ("specular_roughness", Slot::Roughness),
            ("coat", Slot::Coat),
            ("coat_roughness", Slot::CoatRoughness),
            ("emission", Slot::EmissionWeight),
            ("emission_color", Slot::EmissionColor),
            ("opacity", Slot::Opacity),
            ("normal", Slot::Normal),
        ],
        defaults: &[(Slot::BaseWeight, &[0.8]), (Slot::BaseColor, &[1.0, 1.0, 1.0]), (Slot::Roughness, &[0.2]), (Slot::Specular, &[1.0]), (Slot::CoatRoughness, &[0.1])],
        unlit: false,
    },
    Model {
        name: "open_pbr_surface",
        inputs: &[
            ("base_weight", Slot::BaseWeight),
            ("base_color", Slot::BaseColor),
            ("base_metalness", Slot::Metallic),
            ("specular_weight", Slot::Specular),
            ("specular_roughness", Slot::Roughness),
            ("coat_weight", Slot::Coat),
            ("coat_roughness", Slot::CoatRoughness),
            ("emission_luminance", Slot::EmissionWeight),
            ("emission_color", Slot::EmissionColor),
            ("geometry_opacity", Slot::Opacity),
            ("geometry_normal", Slot::Normal),
        ],
        defaults: &[(Slot::BaseWeight, &[1.0]), (Slot::BaseColor, &[0.8, 0.8, 0.8]), (Slot::Roughness, &[0.3]), (Slot::Specular, &[1.0])],
        unlit: false,
    },
    Model {
        name: "UsdPreviewSurface",
        inputs: &[
            ("diffuseColor", Slot::BaseColor),
            ("metallic", Slot::Metallic),
            ("roughness", Slot::Roughness),
            ("clearcoat", Slot::Coat),
            ("clearcoatRoughness", Slot::CoatRoughness),
            ("emissiveColor", Slot::EmissionColor),
            ("opacity", Slot::Opacity),
            ("normal", Slot::Normal),
            ("occlusion", Slot::Occlusion),
        ],
        defaults: &[(Slot::BaseColor, &[0.18, 0.18, 0.18]), (Slot::Roughness, &[0.5]), (Slot::CoatRoughness, &[0.01])],
        unlit: false,
    },
    Model {
        name: "gltf_pbr",
        inputs: &[
            ("base_color", Slot::BaseColor),
            ("metallic", Slot::Metallic),
            ("roughness", Slot::Roughness),
            ("clearcoat", Slot::Coat),
            ("clearcoat_roughness", Slot::CoatRoughness),
            ("emissive", Slot::EmissionColor),
            ("emissive_strength", Slot::EmissionWeight),
            ("alpha", Slot::Opacity),
            ("normal", Slot::Normal),
            ("occlusion", Slot::Occlusion),
        ],
        defaults: &[(Slot::BaseColor, &[1.0, 1.0, 1.0]), (Slot::Metallic, &[1.0]), (Slot::Roughness, &[1.0])],
        unlit: false,
    },
    Model {
        name: "surface_unlit",
        inputs: &[("emission", Slot::EmissionWeight), ("emission_color", Slot::EmissionColor), ("opacity", Slot::Opacity)],
        defaults: &[(Slot::EmissionWeight, &[1.0]), (Slot::EmissionColor, &[1.0, 1.0, 1.0])],
        unlit: true,
    },
];

fn model(name: &str) -> Option<&'static Model> {
    // MaterialX names a surface by its node; glTF's is also written "gltf_pbr_surfaceshader"…
    MODELS.iter().find(|m| name == m.name || name.trim_start_matches("ND_").starts_with(m.name))
}

fn floats(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c == '(' || c == ')' || c.is_whitespace()).filter_map(|x| x.trim().parse::<f32>().ok()).collect()
}

/// A name the shader can use for a value: the file's own (so the sliders say what the file
/// says), unless WGSL keeps it for itself.
fn ident(name: &str) -> String {
    const KEPT: &[&str] = &["alias", "break", "case", "const", "continue", "default", "diagnostic", "discard", "else", "enable", "false", "fn", "for", "if", "let", "loop", "override", "return", "struct", "switch", "true", "var", "while", "sc", "material", "uv", "normal", "world_pos"];
    let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit()) && !name.starts_with("__");
    if !ok {
        return format!("m_{}", name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>());
    }
    if KEPT.contains(&name) { format!("m_{name}") } else { name.to_string() }
}

// ---- MaterialX ----

fn materialx(text: &str) -> Option<Material> {
    let doc = roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "materialx" {
        return None;
    }
    let top: Vec<_> = root.children().filter(|c| c.is_element()).collect();
    let doc_space = root.attribute("colorspace").unwrap_or("");
    let materials: Vec<_> = top.iter().filter(|n| n.attribute("type") == Some("material")).copied().collect();
    let shaders: Vec<_> = top.iter().filter(|n| n.attribute("type") == Some("surfaceshader") && model(n.tag_name().name()).is_some()).copied().collect();
    let mut notes = Vec::new();
    // The surface of the first material that has one we understand, or a lone surface.
    let mut found = None;
    for m in &materials {
        let Some(i) = m.children().find(|c| c.is_element() && c.tag_name().name() == "input" && c.attribute("name") == Some("surfaceshader")) else { continue };
        if let Some(s) = follow(&top, &top, i).and_then(|(n, _)| model(n.tag_name().name()).map(|md| (n, md))) {
            found = Some((m.attribute("name").unwrap_or("material").to_string(), s));
            break;
        }
    }
    if found.is_none()
        && let Some(s) = shaders.first()
    {
        found = Some((s.attribute("name").unwrap_or("surface").to_string(), (*s, model(s.tag_name().name())?)));
    }
    let (name, (surface, md)) = found?;
    let mut inputs = Vec::new();
    for i in surface.children().filter(|c| c.is_element() && c.tag_name().name() == "input") {
        let Some(iname) = i.attribute("name") else { continue };
        let Some(&(_, slot)) = md.inputs.iter().find(|(n, _)| *n == iname) else {
            // Parts of the surface the preview leaves out, when the file uses them.
            const LEFT_OUT: &[&str] = &["transmission", "subsurface", "sheen", "thin_film", "anisotropy", "fuzz"];
            let used = i.attribute("nodename").is_some() || i.attribute("nodegraph").is_some() || i.attribute("value").is_some_and(|v| floats(v).iter().any(|x| *x != 0.0));
            if used && LEFT_OUT.iter().any(|w| iname.contains(w)) && !iname.ends_with("_color") && !iname.ends_with("_roughness") {
                notes.push(format!("{iname} isn't drawn"));
            }
            continue;
        };
        match input_source(&top, &top, i, iname, slot, doc_space, 0) {
            Ok(s) => inputs.push((slot, s)),
            Err(why) => notes.push(why),
        }
    }
    let count = materials.len().max(shaders.len()).max(1);
    Some(Material { name, model: md.name.to_string(), unlit: md.unlit, inputs, notes, count })
}

/// The node an input is connected to (in the document or a node graph), with the scope its
/// own inputs are looked up in.
fn follow<'a, 'i>(top: &[roxmltree::Node<'a, 'i>], scope: &[roxmltree::Node<'a, 'i>], i: roxmltree::Node<'a, 'i>) -> Option<(roxmltree::Node<'a, 'i>, Vec<roxmltree::Node<'a, 'i>>)> {
    if let Some(src) = i.attribute("nodename") {
        let n = scope.iter().find(|n| n.attribute("name") == Some(src) && n.tag_name().name() != "output").copied()?;
        return Some((n, scope.to_vec()));
    }
    if let Some(g) = i.attribute("nodegraph") {
        let graph = top.iter().find(|n| n.tag_name().name() == "nodegraph" && n.attribute("name") == Some(g)).copied()?;
        let inner: Vec<_> = graph.children().filter(|c| c.is_element()).collect();
        let out = i.attribute("output");
        let o = inner.iter().find(|c| c.tag_name().name() == "output" && out.is_none_or(|o| c.attribute("name") == Some(o))).copied()?;
        let src = o.attribute("nodename")?;
        let n = inner.iter().find(|c| c.attribute("name") == Some(src) && c.tag_name().name() != "output").copied()?;
        return Some((n, inner));
    }
    None
}

/// Where a surface input's value comes from, or why it can't be followed.
fn input_source<'a, 'i>(top: &[roxmltree::Node<'a, 'i>], scope: &[roxmltree::Node<'a, 'i>], i: roxmltree::Node<'a, 'i>, name: &str, slot: Slot, space: &str, depth: usize) -> Result<Source, String> {
    if depth > 12 {
        return Err(format!("{name} comes through too many nodes: shown at its default"));
    }
    if let Some(v) = i.attribute("value")
        && i.attribute("nodename").is_none()
        && i.attribute("nodegraph").is_none()
        && i.attribute("interfacename").is_none()
    {
        let v = floats(v);
        if v.is_empty() {
            return Err(format!("{name} has a value the preview can't read"));
        }
        return Ok(Source::Value { name: name.to_string(), v });
    }
    if let Some(f) = i.attribute("interfacename") {
        // A node graph's own input: its value is on the graph.
        let graph = i.ancestors().find(|a| a.tag_name().name() == "nodegraph");
        let gi = graph.and_then(|g| g.children().find(|c| c.is_element() && c.tag_name().name() == "input" && c.attribute("name") == Some(f)));
        return match gi {
            Some(gi) => input_source(top, scope, gi, name, slot, space, depth + 1),
            None => Err(format!("{name} comes from the graph input {f}, which has no value: shown at its default")),
        };
    }
    let Some((n, inner)) = follow(top, scope, i) else {
        return Err(format!("{name} is connected to something missing: shown at its default"));
    };
    let kind = n.tag_name().name();
    let space = n.attribute("colorspace").unwrap_or(space);
    let input = |k: &str| n.children().find(|c| c.is_element() && c.tag_name().name() == "input" && c.attribute("name") == Some(k));
    match kind {
        "image" | "tiledimage" | "gltf_image" | "gltf_colorimage" | "gltf_normalmap" | "UsdUVTexture" | "hextiledimage" => {
            let f = input("file").ok_or_else(|| format!("{name}'s picture names no file: shown at its default"))?;
            let v = f.attribute("value").unwrap_or("");
            if v.is_empty() {
                return Err(format!("{name}'s picture names no file: shown at its default"));
            }
            let prefix = f.ancestors().find_map(|a| a.attribute("fileprefix")).unwrap_or("");
            let fspace = f.attribute("colorspace").unwrap_or(space);
            let colour = slot.colour() && !matches!(fspace, "lin_rec709" | "raw" | "lin_srgb" | "linear" | "Linear");
            let tiling = input("uvtiling").and_then(|t| t.attribute("value")).map(floats).filter(|v| v.len() >= 2).map_or([1.0, 1.0], |v| [v[0], v[1]]);
            let ty = n.attribute("type").unwrap_or("");
            let channel = if slot.colour() || slot == Slot::Normal || ty.starts_with("color") || ty.starts_with("vector") { None } else { Some(0) };
            Ok(Source::Picture { file: format!("{prefix}{v}"), channel: if ty == "float" { Some(0) } else { channel }, colour, tiling, scale: None })
        }
        "normalmap" | "convert" | "dot" | "extract" | "swizzle" | "separate3" | "separate4" | "multiply" | "constant" => {
            if kind == "constant" {
                let v = input("value").ok_or_else(|| format!("{name}'s constant has no value"))?;
                return input_source(top, &inner, v, name, slot, space, depth + 1);
            }
            if kind == "multiply" {
                let (a, b) = (input("in1"), input("in2"));
                let (pic, val) = match (a, b) {
                    (Some(a), Some(b)) if a.attribute("value").is_some() && a.attribute("nodename").is_none() => (b, a),
                    (Some(a), Some(b)) => (a, b),
                    _ => return Err(format!("{name} comes from a multiply with a missing input: shown at its default")),
                };
                let mut s = input_source(top, &inner, pic, name, slot, space, depth + 1)?;
                if let (Source::Picture { scale, .. }, Some(v)) = (&mut s, val.attribute("value").filter(|_| val.attribute("nodename").is_none())) {
                    *scale = Some(floats(v));
                    return Ok(s);
                }
                return Err(format!("{name} comes from a multiply of two nodes, which the preview doesn't follow: shown at its default"));
            }
            let inp = input("in").ok_or_else(|| format!("{name} comes from a {kind} node with nothing going in: shown at its default"))?;
            let mut s = input_source(top, &inner, inp, name, slot, space, depth + 1)?;
            if kind == "extract"
                && let Source::Picture { channel, .. } = &mut s
            {
                *channel = Some(input("index").and_then(|x| x.attribute("value")).and_then(|v| v.trim().parse().ok()).unwrap_or(0).min(3));
            }
            if kind == "swizzle"
                && let Source::Picture { channel, .. } = &mut s
                && let Some(c) = input("channels").and_then(|x| x.attribute("value"))
                && c.len() == 1
            {
                *channel = "rgbaxyzw".find(c).map(|p| p % 4);
            }
            Ok(s)
        }
        other => Err(format!("{name} comes from a {other} node, which the preview doesn't follow: shown at its default")),
    }
}

// ---- USD text ----

/// One prim of a `.usda` scene, with what the preview needs.
#[derive(Default, Debug)]
struct Prim {
    kind: String,
    id: String,
    /// Inputs: name, a value or `</path.outputs:x>` it's connected to.
    inputs: Vec<(String, String, bool)>,
    surface: Option<String>,
}

fn usda(text: &str) -> Option<Material> {
    if !text.trim_start().starts_with("#usda") {
        return None;
    }
    let def = regex::Regex::new(r#"^\s*(?:def|over|class)\s+(?:(\w+)\s+)?"([^"]+)""#).ok()?;
    let prop = regex::Regex::new(r#"^\s*(?:(?:uniform|custom)\s+)*[\w\[\]]+\s+(inputs:\w+|info:id|outputs:surface|outputs:mtlx:surface)(\.connect)?\s*=\s*(.+?)\s*$"#).ok()?;
    let mut prims: Vec<(String, Prim)> = Vec::new();
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut pending: Option<(String, String)> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(c) = def.captures(line) {
            pending = Some((c.get(1).map_or("", |m| m.as_str()).to_string(), c[2].to_string()));
        }
        let current = stack.iter().rev().find_map(|x| *x);
        if let (Some(at), Some(c)) = (current, prop.captures(line))
            && pending.is_none()
        {
            let p = &mut prims[at].1;
            let (key, connect, value) = (&c[1], c.get(2).is_some(), c[3].trim().trim_end_matches(';').to_string());
            match key {
                "info:id" => p.id = value.trim_matches('"').to_string(),
                "outputs:surface" if connect => p.surface = Some(value),
                "outputs:mtlx:surface" if connect && p.surface.is_none() => p.surface = Some(value),
                k if k.starts_with("inputs:") => p.inputs.push((k["inputs:".len()..].to_string(), value, connect)),
                _ => {}
            }
        }
        for ch in t.chars() {
            match ch {
                '{' => match pending.take() {
                    Some((kind, name)) => {
                        path.push(name);
                        prims.push((format!("/{}", path.join("/")), Prim { kind, ..Default::default() }));
                        stack.push(Some(prims.len() - 1));
                    }
                    None => stack.push(None),
                },
                '}' => {
                    if let Some(Some(_)) = stack.pop() {
                        path.pop();
                    }
                }
                _ => {}
            }
        }
    }
    let find = |target: &str| -> Option<(&Prim, String)> {
        // "</World/Mat/Shader.outputs:rgb>"
        let t = target.trim().trim_start_matches('<').trim_end_matches('>');
        let (p, out) = t.split_once(".outputs:").unwrap_or((t, ""));
        prims.iter().find(|(path, _)| path == p || path.ends_with(p)).map(|(_, prim)| (prim, out.to_string()))
    };
    let materials: Vec<&(String, Prim)> = prims.iter().filter(|(_, p)| p.kind == "Material").collect();
    let mut notes = Vec::new();
    for (mpath, m) in &materials {
        let Some((surface, _)) = m.surface.as_deref().and_then(find) else { continue };
        let Some(md) = model(&surface.id) else { continue };
        let mut inputs = Vec::new();
        for (iname, value, connect) in &surface.inputs {
            let Some(&(_, slot)) = md.inputs.iter().find(|(n, _)| n == iname) else { continue };
            if !connect {
                let v = floats(value);
                if !v.is_empty() {
                    inputs.push((slot, Source::Value { name: iname.clone(), v }));
                }
                continue;
            }
            let Some((tex, out)) = find(value) else {
                notes.push(format!("{iname} is connected to something missing: shown at its default"));
                continue;
            };
            if tex.id != "UsdUVTexture" {
                notes.push(format!("{iname} comes from a {} shader, which the preview doesn't follow: shown at its default", if tex.id.is_empty() { "custom" } else { &tex.id }));
                continue;
            }
            let get = |k: &str| tex.inputs.iter().find(|(n, _, c)| n == k && !c).map(|x| x.1.clone());
            let Some(file) = get("file").map(|f| f.trim_matches('@').to_string()).filter(|f| !f.is_empty()) else {
                notes.push(format!("{iname}'s picture names no file: shown at its default"));
                continue;
            };
            let space = get("sourceColorSpace").unwrap_or_default();
            let colour = slot.colour() && !space.contains("raw");
            let channel = match out.as_str() {
                "r" => Some(0),
                "g" => Some(1),
                "b" => Some(2),
                "a" => Some(3),
                _ => None,
            };
            let scale = get("scale").map(|s| floats(&s)).filter(|v| v.iter().any(|x| (x - 1.0).abs() > 1e-4));
            inputs.push((slot, Source::Picture { file, channel, colour, tiling: [1.0, 1.0], scale }));
        }
        let name = mpath.rsplit('/').next().unwrap_or("material").to_string();
        return Some(Material { name, model: md.name.to_string(), unlit: md.unlit, inputs, notes, count: materials.len() });
    }
    None
}

// ---- The shader ----

/// The material as a WGSL fragment shader for the shader helper: its values in a uniform
/// block named after the file's inputs (so they can be changed), its pictures bound by name,
/// and physically based lighting from the studio. Returns the source, the values and their
/// ranges, and the pictures: (binding name, file).
pub fn wgsl(m: &Material, common: &str) -> (String, Vec<(String, Vec<f32>)>, Vec<(String, [f32; 2])>, Vec<(String, String)>) {
    let mut members = Vec::new();
    let mut values = Vec::new();
    let mut ranges = Vec::new();
    let mut textures: Vec<(String, String)> = Vec::new();
    let mut decls = String::new();
    let mut expr = |slot: Slot| -> Option<String> {
        let src = m.inputs.iter().find(|(s, _)| *s == slot).map(|x| &x.1)?;
        match src {
            Source::Value { name, v } => {
                let id = ident(name);
                let n = if slot.colour() { 3 } else { 1 };
                let mut v = v.clone();
                v.resize(n, *v.last().unwrap_or(&0.0));
                if !members.iter().any(|(x, _): &(String, usize)| *x == id) {
                    members.push((id.clone(), n));
                    values.push((id.clone(), v));
                    let r = match slot {
                        Slot::EmissionWeight if m.model == "open_pbr_surface" => [0.0, 2000.0],
                        Slot::EmissionWeight => [0.0, 10.0],
                        _ => [0.0, 1.0],
                    };
                    if !slot.colour() {
                        ranges.push((id.clone(), r));
                    }
                }
                Some(format!("material.{id}"))
            }
            Source::Picture { file, channel, colour, tiling, scale } => {
                let k = match textures.iter().position(|(_, f)| f == file) {
                    Some(k) => k,
                    None if textures.len() < TEXTURES_MAX => {
                        textures.push((format!("tex{}", textures.len()), file.clone()));
                        decls.push_str(&format!("@group(1) @binding({}) var tex{}: texture_2d<f32>;\n", textures.len() - 1, textures.len() - 1));
                        textures.len() - 1
                    }
                    None => return None,
                };
                let mut e = format!("textureSample(tex{k}, samp, vec2f(uv.x * {:.4}, 1.0 - uv.y * {:.4}))", tiling[0], tiling[1]);
                e = match channel {
                    Some(c) => format!("{e}.{}", ["x", "y", "z", "w"][*c]),
                    None if slot.colour() || slot == Slot::Normal => format!("{e}.xyz"),
                    None => format!("{e}.x"),
                };
                if *colour {
                    e = format!("pow({e}, vec3f(2.2))");
                }
                if let Some(s) = scale.as_ref().filter(|s| !s.is_empty()) {
                    let lit = if slot.colour() && s.len() >= 3 { format!("vec3f({:.5}, {:.5}, {:.5})", s[0], s[1], s[2]) } else { format!("{:.5}", s[0]) };
                    e = format!("({e} * {lit})");
                }
                if (slot.colour() || slot == Slot::Normal) && channel.is_some() {
                    e = format!("vec3f({e})");
                }
                Some(e)
            }
        }
    };
    let model = MODELS.iter().find(|x| x.name == m.model).unwrap_or(&MODELS[0]);
    let default = |slot: Slot| -> String {
        let v = model.defaults.iter().find(|(s, _)| *s == slot).map(|x| x.1).unwrap_or(match slot {
            Slot::BaseWeight | Slot::Specular | Slot::Opacity | Slot::Occlusion => &[1.0],
            Slot::BaseColor | Slot::EmissionColor => &[0.0, 0.0, 0.0],
            _ => &[0.0],
        });
        if slot.colour() { format!("vec3f({:.5}, {:.5}, {:.5})", v[0], v[1], v[2]) } else { format!("{:.5}", v[0]) }
    };
    let mut get = |slot: Slot| expr(slot).unwrap_or_else(|| default(slot));
    let base_color = get(Slot::BaseColor);
    let base_weight = get(Slot::BaseWeight);
    let metallic = get(Slot::Metallic);
    let roughness = get(Slot::Roughness);
    let specular = get(Slot::Specular);
    let coat = get(Slot::Coat);
    let coat_roughness = get(Slot::CoatRoughness);
    let emission_color = get(Slot::EmissionColor);
    let mut emission_weight = get(Slot::EmissionWeight);
    if m.model == "open_pbr_surface" {
        // Luminance in nits; the studio's lights are about 1000 nits bright.
        emission_weight = format!("({emission_weight} / 1000.0)");
    }
    let occlusion = get(Slot::Occlusion);
    let normal = expr(Slot::Normal);
    let mut s = String::from(common);
    s.push_str("\n@group(2) @binding(0) var<uniform> sc: Scene;\n@group(1) @binding(15) var samp: sampler;\n");
    s.push_str(&decls);
    s.push_str("struct Material {\n");
    for (id, n) in &members {
        s.push_str(&format!("    {id}: {},\n", if *n == 3 { "vec3f" } else { "f32" }));
    }
    if members.is_empty() {
        s.push_str("    fs_unused: f32,\n");
    }
    s.push_str("};\n@group(0) @binding(0) var<uniform> material: Material;\n");
    s.push_str(PBR_WGSL);
    s.push_str("@fragment fn fs(@location(0) world_pos: vec3f, @location(1) normal: vec3f, @location(2) uv: vec2f) -> @location(0) vec4f {\n");
    s.push_str(&format!("    let base_color = {base_color};\n    let emission = {emission_color} * {emission_weight};\n"));
    if m.unlit {
        s.push_str("    return vec4f(srgb(emission), 1.0);\n}\n");
    } else {
        s.push_str("    var n = normalize(normal);\n");
        if let Some(nm) = normal {
            // A tangent-space normal map, with the tangent frame worked out from how the
            // position and texture coordinates change across the frame.
            s.push_str(&format!("    n = perturb(n, world_pos, uv, {nm} * 2.0 - 1.0);\n"));
        }
        s.push_str(&format!(
            "    let c = pbr(base_color * {base_weight}, {metallic}, {roughness}, {specular}, {coat}, {coat_roughness}, {occlusion}, n, world_pos) + emission;\n    return vec4f(srgb(c), 1.0);\n}}\n"
        ));
    }
    (s, values, ranges, textures)
}

/// Physically based lighting by the studio's key and fill, a rim, and the sky and ground
/// around it for reflections (see `shadercommon.wgsl`).
const PBR_WGSL: &str = r#"
const PI: f32 = 3.14159265;

fn ggx(nh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

fn smith(nv: f32, nl: f32, rough: f32) -> f32 {
    let k = (rough + 1.0) * (rough + 1.0) / 8.0;
    return (nv / (nv * (1.0 - k) + k)) * (nl / (nl * (1.0 - k) + k));
}

fn lobe(l: Light, n: vec3f, v: vec3f, diffuse: vec3f, f0: vec3f, rough: f32) -> vec3f {
    let d = normalize(-l.dir.xyz);
    let nl = max(dot(n, d), 0.0);
    if (nl <= 0.0) { return vec3f(0.0); }
    let h = normalize(d + v);
    let nv = max(dot(n, v), 0.001);
    let a = max(rough * rough, 0.002);
    let f = f0 + (vec3f(1.0) - f0) * pow(1.0 - max(dot(h, v), 0.0), 5.0);
    let spec = ggx(max(dot(n, h), 0.0), a) * smith(nv, nl, rough) * f / (4.0 * nv * nl + 0.0001);
    return (diffuse * (vec3f(1.0) - f) + spec * PI) * nl * l.col.rgb * l.col.a;
}

fn env(dir: vec3f, rough: f32) -> vec3f {
    // The sky and ground, softer the rougher the surface.
    let sharp = ambient(dir);
    let soft = mix(sc.bounce.rgb, sc.sky.rgb, 0.6);
    return mix(sharp, soft, rough * rough);
}

fn pbr(base: vec3f, metal: f32, rough0: f32, spec: f32, coat: f32, coat_rough: f32, occ: f32, n0: vec3f, world: vec3f) -> vec3f {
    let v = normalize(sc.eye.xyz - world);
    var n = n0;
    if (dot(n, v) < 0.0) { n = -n; }
    let rough = clamp(rough0, 0.03, 1.0);
    let m = clamp(metal, 0.0, 1.0);
    let f0 = mix(vec3f(0.04 * spec), base, m);
    let diffuse = base * (1.0 - m);
    var c = diffuse * ambient(n) * 0.55 * occ;
    c += lobe(sc.key, n, v, diffuse, f0, rough);
    c += lobe(sc.fill, n, v, diffuse, f0, rough);
    let nv = max(dot(n, v), 0.0);
    let fr = f0 + (max(vec3f(1.0 - rough), f0) - f0) * pow(1.0 - nv, 5.0);
    c += env(reflect(-v, n), rough) * fr * occ * 0.8;
    let rim = pow(1.0 - nv, 3.0);
    c += rim * sc.rim.col.rgb * sc.rim.col.a * 0.25;
    if (coat > 0.0) {
        let cr = clamp(coat_rough, 0.03, 1.0);
        let cf = 0.04 + 0.96 * pow(1.0 - nv, 5.0);
        let top = lobe(sc.key, n, v, vec3f(0.0), vec3f(0.04), cr) + env(reflect(-v, n), cr) * cf * 0.8;
        c = mix(c, c * (1.0 - cf) + top, coat);
    }
    return c;
}

fn perturb(n: vec3f, p: vec3f, uv: vec2f, t: vec3f) -> vec3f {
    let dp1 = dpdx(p);
    let dp2 = dpdy(p);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, n);
    let dp1perp = cross(n, dp1);
    let tt = dp2perp * duv1.x + dp1perp * duv2.x;
    let bb = dp2perp * duv1.y + dp1perp * duv2.y;
    let invmax = inverseSqrt(max(dot(tt, tt), dot(bb, bb)) + 1e-12);
    // Texture rows run down; the picture's v runs up.
    return normalize(tt * invmax * t.x - bb * invmax * t.y + n * t.z);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    const MTLX: &str = r#"<?xml version="1.0"?>
<materialx version="1.38" colorspace="lin_rec709">
  <nodegraph name="NG_wood">
    <tiledimage name="color_tex" type="color3">
      <input name="file" type="filename" value="wood_color.png" colorspace="srgb_texture" />
      <input name="uvtiling" type="vector2" value="2.0, 2.0" />
    </tiledimage>
    <tiledimage name="rough_tex" type="float">
      <input name="file" type="filename" value="wood_rough.png" />
    </tiledimage>
    <noise3d name="n" type="float" />
    <output name="base_color_output" type="color3" nodename="color_tex" />
    <output name="rough_output" type="float" nodename="rough_tex" />
    <output name="spec_output" type="float" nodename="n" />
  </nodegraph>
  <standard_surface name="SR_wood" type="surfaceshader">
    <input name="base" type="float" value="0.9" />
    <input name="base_color" type="color3" nodegraph="NG_wood" output="base_color_output" />
    <input name="specular_roughness" type="float" nodegraph="NG_wood" output="rough_output" />
    <input name="specular" type="float" nodegraph="NG_wood" output="spec_output" />
    <input name="metalness" type="float" value="0.0" />
  </standard_surface>
  <surfacematerial name="Wood" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_wood" />
  </surfacematerial>
</materialx>"#;

    #[test]
    fn materialx_surfaces_and_pictures() {
        let m = materialx(MTLX).unwrap();
        assert_eq!((m.name.as_str(), m.model.as_str(), m.count), ("Wood", "standard_surface", 1));
        let get = |s: Slot| m.inputs.iter().find(|x| x.0 == s).map(|x| x.1.clone());
        assert_eq!(get(Slot::BaseWeight), Some(Source::Value { name: "base".into(), v: vec![0.9] }));
        assert_eq!(get(Slot::BaseColor), Some(Source::Picture { file: "wood_color.png".into(), channel: None, colour: true, tiling: [2.0, 2.0], scale: None }));
        assert!(matches!(get(Slot::Roughness), Some(Source::Picture { channel: Some(0), colour: false, .. })));
        assert!(m.notes.iter().any(|n| n.contains("noise3d")), "{:?}", m.notes);
        let (src, values, ranges, tex) = wgsl(&m, "");
        assert!(src.contains("base: f32") && src.contains("metalness: f32"));
        assert_eq!(values, vec![("base".to_string(), vec![0.9]), ("metalness".to_string(), vec![0.0])]);
        assert_eq!(ranges.len(), 2);
        assert_eq!(tex, vec![("tex0".into(), "wood_color.png".into()), ("tex1".into(), "wood_rough.png".into())]);
    }

    #[test]
    fn usda_preview_surfaces() {
        let text = r#"#usda 1.0
def Xform "World"
{
    def Material "Brick"
    {
        token outputs:surface.connect = </World/Brick/Surface.outputs:surface>

        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </World/Brick/Albedo.outputs:rgb>
            float inputs:roughness = 0.7
            float inputs:metallic.connect = </World/Brick/Mask.outputs:g>
            token outputs:surface
        }

        def Shader "Albedo"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @textures/brick.jpg@
            token inputs:sourceColorSpace = "sRGB"
            float3 outputs:rgb
        }

        def Shader "Mask"
        {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @textures/mask.png@
        }
    }
}
"#;
        let m = usda(text).unwrap();
        assert_eq!((m.name.as_str(), m.model.as_str()), ("Brick", "UsdPreviewSurface"));
        assert!(m.inputs.contains(&(Slot::Roughness, Source::Value { name: "roughness".into(), v: vec![0.7] })));
        assert!(m.inputs.contains(&(Slot::BaseColor, Source::Picture { file: "textures/brick.jpg".into(), channel: None, colour: true, tiling: [1.0, 1.0], scale: None })));
        assert!(m.inputs.contains(&(Slot::Metallic, Source::Picture { file: "textures/mask.png".into(), channel: Some(1), colour: false, tiling: [1.0, 1.0], scale: None })));
    }

    #[test]
    fn libraries_and_other_files_have_no_material() {
        assert!(materialx(r#"<materialx version="1.38"><nodedef name="ND_x" node="x"/></materialx>"#).is_none());
        assert!(usda("#usda 1.0\ndef Xform \"A\" {\n}\n").is_none());
        assert!(materialx("not xml").is_none());
        assert_eq!(ident("normal"), "m_normal");
        assert_eq!(ident("base_color"), "base_color");
        assert_eq!(ident("2x"), "m_2x");
    }
}
