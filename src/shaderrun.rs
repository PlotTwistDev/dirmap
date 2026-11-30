//! Getting a shader ready to draw: checking it with naga, adapting GLSL written for other hosts
//! (WebGL, glslCanvas, ShaderToy) into the GLSL naga reads, choosing how to show it, and the
//! reference values its inputs get. Nothing here runs a shader: drawing happens only in the
//! separate helper process ([`crate::shadergpu`]), and only when the user asks.
//!
//! Adding a language means: a way to turn its text into a naga module ([`module_for`]) and,
//! if needed, an adapter. Everything after that (the plan, the helper, the cache) works on the
//! naga module and the [`crate::shader::Info`] reading, whatever the language was.

use crate::shader::{Info, Lang, Stage, Standalone};
use naga::ShaderStage;
use std::path::{Path, PathBuf};

/// Where a line of the adapted text came from: (file, line from 1), None for lines the adapter
/// wrote. File 0 is the shader; the others are in [`Adapted::files`].
pub type Origin = Option<(usize, usize)>;

/// A shader turned into text naga can read.
#[derive(Debug, Clone)]
pub struct Adapted {
    pub text: String,
    pub origins: Vec<Origin>,
    /// File names: the shader, then its preamble and includes.
    pub files: Vec<String>,
    /// What the adapter changed, for the "adapted preview" label.
    pub notes: Vec<String>,
    /// Values the source gives its inputs (`uniform float speed = 2.0;`, or a `// 1.0, [0, 3]`
    /// comment as some engines write), by name.
    pub defaults: Vec<(String, Vec<f32>)>,
    /// Ranges the file gives for its inputs ("[0.0, 3.0]" after a default in a comment).
    pub ranges: Vec<(String, [f32; 2])>,
    /// Pictures for its textures: the texture's name, and the file (relative to the shader).
    pub textures: Vec<(String, String)>,
}

/// One problem naga found, placed in the user's file where possible.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub file: Option<String>,
    pub line: Option<usize>,
    pub message: String,
}

impl Problem {
    pub fn line(&self) -> String {
        match (&self.file, self.line) {
            (Some(f), Some(l)) => format!("{f}, line {l}: {}", self.message),
            _ => self.message.clone(),
        }
    }
}

/// What naga made of the shader.
#[derive(Debug, Clone)]
pub enum Checked {
    /// It parsed and validated; entry points with their stages.
    Valid(Vec<(String, ShaderStage)>),
    /// The problems, first first.
    Invalid(Vec<Problem>),
    /// Not a language naga reads (Metal, HLSL, OSL…).
    NotChecked,
}

/// How a shader can be shown.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Drawn: the views it can be shown in, best first.
    Draw(Vec<View>),
    /// Not drawn, and why (shown to the user).
    No(String),
}

/// A way to show a drawn shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum View {
    /// The shader's picture, filling the frame.
    Flat,
    /// A post-process: its picture with the reference picture as its input.
    Filter,
    /// On a reference object under studio light: the shader runs on the object's surface (it
    /// reads texture coordinates or normals), or its picture is wrapped onto it.
    Object,
}

impl View {
    pub fn label(self) -> &'static str {
        match self {
            View::Flat => "2D",
            View::Filter => "On the reference picture",
            View::Object => "3D",
        }
    }
}

/// The most source the helper takes, all files together.
pub const SOURCE_MAX: usize = 256 << 10;
/// Includes are followed this deep.
const INCLUDE_DEPTH: usize = 4;

// ---- Turning text into a naga module ----

fn naga_stage(info: &Info) -> Option<ShaderStage> {
    match info.stages.first()? {
        Stage::Fragment => Some(ShaderStage::Fragment),
        Stage::Vertex => Some(ShaderStage::Vertex),
        Stage::Compute => Some(ShaderStage::Compute),
        _ => None,
    }
}

/// The source of a shader made ready for naga: GLSL adapted, WGSL as it is. None for languages
/// naga doesn't read.
pub fn source_for(path: &Path, text: &str, info: &Info) -> Option<(String, Option<Adapted>)> {
    match info.lang {
        Lang::Glsl => {
            let stage = naga_stage(info)?;
            let dir = path.parent()?;
            let near = crate::shader::near_reader(dir);
            let pre = info.preamble.as_deref().and_then(|p| near(p).map(|t| (p.to_string(), t)));
            let name = path.file_name()?.to_string_lossy().into_owned();
            let a = adapt(&name, text, stage, pre, &near);
            Some((a.text.clone(), Some(a)))
        }
        Lang::Wgsl => Some((text.to_string(), None)),
        Lang::MaterialX | Lang::Usd => {
            // A material: Filescape's own shader for its surface, lit by the studio.
            let m = crate::material::read(path, Some(text))?;
            let (src, defaults, ranges, textures) = crate::material::wgsl(&m, crate::shaderhelper::COMMON_WGSL);
            let dir = path.parent()?;
            let mut notes = vec![format!("Drawn with Filescape's physically based version of {}, in its studio", m.model)];
            for (_, f) in &textures {
                if !dir.join(f).is_file() {
                    notes.push(format!("The picture {f} isn't there: the reference picture is used instead"));
                }
            }
            let name = path.file_name()?.to_string_lossy().into_owned();
            let origins = vec![None; src.lines().count()];
            Some((src.clone(), Some(Adapted { text: src, origins, files: vec![name], notes, defaults, ranges, textures })))
        }
        _ => None,
    }
}

/// Parse and validate. Runs in the app: naga only reads the text, nothing runs. Guarded
/// against panics in the parser.
pub fn check(info: &Info, source: &str, adapted: Option<&Adapted>) -> (Checked, Option<naga::Module>) {
    let run = || -> (Checked, Option<naga::Module>) {
        let parsed = match info.lang {
            Lang::Glsl => {
                let Some(stage) = naga_stage(info) else { return (Checked::NotChecked, None) };
                let mut fe = naga::front::glsl::Frontend::default();
                fe.parse(&naga::front::glsl::Options::from(stage), source).map_err(|e| {
                    e.errors.iter().take(5).map(|er| place(source, adapted, er.meta.location(source).line_number as usize, er.kind.to_string())).collect::<Vec<_>>()
                })
            }
            Lang::Wgsl | Lang::MaterialX | Lang::Usd => naga::front::wgsl::parse_str(source).map_err(|e| {
                let line = e.location(source).map(|l| l.line_number as usize);
                vec![Problem { file: None, line, message: e.message().to_string() }]
            }),
            _ => return (Checked::NotChecked, None),
        };
        match parsed {
            Err(p) => (Checked::Invalid(p), None),
            Ok(m) => match validate(&m) {
                Ok(()) => (Checked::Valid(m.entry_points.iter().map(|e| (e.name.clone(), e.stage)).collect()), Some(m)),
                Err((msg, line)) => {
                    let p = match line {
                        Some(l) if info.lang == Lang::Glsl => place(source, adapted, l, msg),
                        _ => Problem { file: None, line, message: msg },
                    };
                    (Checked::Invalid(vec![p]), None)
                }
            },
        }
    };
    std::panic::catch_unwind(run).unwrap_or_else(|_| (Checked::Invalid(vec![Problem { file: None, line: None, message: "The checker gave up on this file".into() }]), None))
}

/// A SPIR-V module read by naga: its entry points, or why it isn't valid.
pub fn check_spirv(bytes: &[u8]) -> Checked {
    let run = || match naga::front::spv::parse_u8_slice(bytes, &naga::front::spv::Options::default()) {
        Ok(m) => match validate(&m) {
            Ok(()) => Checked::Valid(m.entry_points.iter().map(|e| (e.name.clone(), e.stage)).collect()),
            Err((msg, _)) => Checked::Invalid(vec![Problem { file: None, line: None, message: msg }]),
        },
        Err(e) => Checked::Invalid(vec![Problem { file: None, line: None, message: e.to_string() }]),
    };
    std::panic::catch_unwind(run).unwrap_or(Checked::NotChecked)
}

/// Validate a module; the message and the line of the source it points at.
pub fn validate(m: &naga::Module) -> Result<(), (String, Option<usize>)> {
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(m).map(|_| ()).map_err(|e| {
        let mut msg = e.as_inner().to_string();
        let mut src: &dyn std::error::Error = e.as_inner();
        while let Some(s) = src.source() {
            msg.push_str(": ");
            msg.push_str(&s.to_string());
            src = s;
        }
        (msg, None)
    })
}

/// A problem at `line` of the adapted text, placed in the file it came from.
fn place(source: &str, adapted: Option<&Adapted>, line: usize, message: String) -> Problem {
    let _ = source;
    match adapted.and_then(|a| a.origins.get(line.wrapping_sub(1)).copied().flatten().map(|(f, l)| (a.files.get(f).cloned(), l))) {
        Some((file, l)) => Problem { file, line: Some(l), message },
        None if line > 0 => Problem { file: None, line: None, message: format!("{message} (in code Filescape added to adapt it)") },
        None => Problem { file: None, line: None, message },
    }
}

// ---- Adapting GLSL ----

fn re(p: &str) -> regex::Regex {
    regex::Regex::new(p).unwrap()
}

/// Turn desktop, ES, WebGL, glslCanvas or ShaderToy GLSL into the GLSL 450 naga reads: loose
/// uniforms gathered into a block, combined samplers split into textures and samplers,
/// `varying`s and `out`s given locations, `gl_FragColor` and `texture2D` mapped, ShaderToy's
/// `mainImage` called from a `main`. Every line keeps its origin, so problems are reported
/// in the user's own file and line.
pub fn adapt(name: &str, text: &str, stage: ShaderStage, preamble: Option<(String, String)>, near: &dyn Fn(&str) -> Option<String>) -> Adapted {
    let mut files = vec![name.to_string()];
    let mut lines: Vec<(String, Origin)> = Vec::new();
    let mut notes = Vec::new();
    if let Some((pname, ptext)) = preamble {
        notes.push(format!("{} joined on in front, as its app does", pname.trim_start_matches("../")));
        files.push(pname.trim_start_matches("../").to_string());
        let f = files.len() - 1;
        expand(&ptext, f, &mut files, &mut lines, near, 0);
    }
    expand(text, 0, &mut files, &mut lines, near, 0);
    if files.len() > 1 + usize::from(!notes.is_empty()) {
        notes.push("Includes joined in".into());
    }

    let all: String = lines.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>().join("\n");
    let code_only = crate::shader::strip_comments(&all);
    let shadertoy = code_only.contains("mainImage") && !re(r"\bvoid\s+main\s*\(").is_match(&code_only);
    let uni = re(r"^\s*(?:layout\s*\([^)]*\)\s*)?uniform\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+(\w+)\s*(\[\s*\w*\s*\])?\s*(?:=\s*([^;]+))?;\s*(?://\s*(.*))?$");
    let uni_multi = re(r"^\s*(?:layout\s*\([^)]*\)\s*)?uniform\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+([\w\s,]+);");
    let block = re(r"^\s*(layout\s*\(([^)]*)\)\s*)?uniform\s+(\w+)\s*(\{.*)?$");
    let number = re(r"-?\d+\.?\d*(?:[eE][-+]?\d+)?");

    let mut head: Vec<String> = vec!["#version 450".into()];
    let mut loose: Vec<String> = Vec::new();
    let mut defaults: Vec<(String, Vec<f32>)> = Vec::new();
    let mut ranges: Vec<(String, [f32; 2])> = Vec::new();
    let mut tex_binding = 0u32;
    let mut block_binding = 2u32;
    let mut loc_in = 0u32;
    let mut loc_out = 0u32;
    let mut out: Vec<(String, Origin)> = Vec::new();
    let mut sampler = |head: &mut Vec<String>, ty: &str, n: &str| {
        let (t, comb) = match ty {
            "samplerCube" => ("textureCube", "samplerCube"),
            "sampler3D" => ("texture3D", "sampler3D"),
            "sampler2DArray" => ("texture2DArray", "sampler2DArray"),
            _ => ("texture2D", "sampler2D"),
        };
        head.push(format!("layout(set=1, binding={}) uniform {t} {n}_fst;", tex_binding));
        head.push(format!("layout(set=1, binding={}) uniform sampler {n}_fss;", tex_binding + 1));
        head.push(format!("#define {n} {comb}({n}_fst, {n}_fss)"));
        tex_binding += 2;
    };
    let mut in_block = false;
    for (line, origin) in &lines {
        let t = line.trim_start();
        if t.starts_with("#version") || t.starts_with("precision ") || t.starts_with("#extension") || t.starts_with("#line") || t.starts_with("#pragma") {
            out.push((String::new(), *origin));
            continue;
        }
        if in_block {
            if t.contains('}') {
                in_block = false;
            }
            out.push((line.clone(), *origin));
            continue;
        }
        if let Some(c) = uni.captures(line) {
            let ty = c[1].to_string();
            let n = c[2].to_string();
            let arr = c.get(3).map(|m| m.as_str().replace(' ', "")).unwrap_or_default();
            if ty.starts_with("sampler") {
                sampler(&mut head, &ty, &n);
            } else {
                if let Some(v) = c.get(4).map(|m| m.as_str()) {
                    let vals: Vec<f32> = number.find_iter(v).filter_map(|x| x.as_str().parse().ok()).collect();
                    if !vals.is_empty() {
                        defaults.push((n.clone(), vals));
                    }
                } else if let Some(cm) = c.get(5).map(|m| m.as_str()) {
                    // "1.0, [0.25, 6.0]": a default, then a range.
                    let nums: Vec<f32> = number.find_iter(cm).filter_map(|x| x.as_str().parse().ok()).collect();
                    if let Some(&first) = nums.first() {
                        defaults.push((n.clone(), vec![first]));
                    }
                    if nums.len() >= 3 && cm.contains('[') && nums[1] < nums[2] {
                        ranges.push((n.clone(), [nums[1], nums[2]]));
                    }
                }
                if ty == "bool" {
                    loose.push(format!("int {n}_fsb{arr};"));
                    head.push(format!("#define {n} ({n}_fsb != 0)"));
                } else {
                    loose.push(format!("{ty} {n}{arr};"));
                }
            }
            out.push((String::new(), *origin));
            continue;
        }
        if let Some(c) = uni_multi.captures(line) {
            let ty = c[1].to_string();
            for n in c[2].split(',').map(str::trim).filter(|n| !n.is_empty()) {
                if ty.starts_with("sampler") {
                    sampler(&mut head, &ty, n);
                } else {
                    loose.push(format!("{ty} {n};"));
                }
            }
            out.push((String::new(), *origin));
            continue;
        }
        if let Some(c) = block.captures(line) {
            let layout = c.get(2).map(|m| m.as_str().to_string());
            if layout.as_deref().is_none_or(|l| !l.contains("binding")) {
                let mut parts: Vec<String> = layout.map(|l| l.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && !p.starts_with("set")).collect()).unwrap_or_default();
                if !parts.iter().any(|p| p.starts_with("std")) {
                    parts.push("std140".into());
                }
                parts.push(format!("set=2, binding={block_binding}"));
                block_binding += 1;
                let rest = c.get(4).map_or("", |m| m.as_str());
                in_block = !rest.contains('}');
                out.push((format!("layout({}) uniform {} {}", parts.join(", "), &c[3], rest), *origin));
                if rest.is_empty() {
                    in_block = true;
                }
                continue;
            }
        }
        let mut l = line.clone();
        if stage != ShaderStage::Compute && !t.contains('(') && t.ends_with(';') {
            let strip = |s: &str| s.replace("lowp ", "").replace("mediump ", "").replace("highp ", "").replace("flat ", "flat ");
            let indent = &line[..line.len() - t.len()];
            if let Some(rest) = t.strip_prefix("varying ") {
                let kw = if stage == ShaderStage::Fragment { "in" } else { "out" };
                l = format!("{indent}layout(location={loc_in}) {kw} {}", strip(rest));
                loc_in += 1;
            } else if let Some(rest) = t.strip_prefix("attribute ") {
                l = format!("{indent}layout(location={loc_in}) in {}", strip(rest));
                loc_in += 1;
            } else if t.starts_with("in ") || t.starts_with("smooth in ") || t.starts_with("flat in ") || t.starts_with("noperspective in ") {
                l = format!("{indent}layout(location={loc_in}) {}", strip(t));
                loc_in += 1;
            } else if t.starts_with("out ") && stage == ShaderStage::Fragment {
                l = format!("{indent}layout(location={loc_out}) {}", strip(t));
                loc_out += 1;
            }
        }
        if stage == ShaderStage::Fragment {
            for (from, to) in [("texture2D(", "texture("), ("textureCube(", "texture("), ("texture3D(", "texture("), ("texture2DLod(", "textureLod("), ("textureCubeLod(", "textureLod("), ("texture2DRect(", "texture(")] {
                if l.contains(from) {
                    l = l.replace(from, to);
                }
            }
        }
        out.push((l, *origin));
    }
    if !loose.is_empty() {
        notes.push(format!("{} loose uniform{} gathered into a block", loose.len(), if loose.len() == 1 { "" } else { "s" }));
        head.push(format!("layout(set=0, binding=0, std140) uniform FsLoose {{ {} }};", loose.join(" ")));
    }
    if stage == ShaderStage::Fragment {
        if code_only.contains("gl_FragColor") {
            notes.push("gl_FragColor given an output".into());
            head.push(format!("layout(location={loc_out}) out vec4 fs_frag_color;"));
            head.push("#define gl_FragColor fs_frag_color".into());
        }
        if shadertoy {
            notes.push("ShaderToy's mainImage called from a main, with ShaderToy's inputs".into());
            let used = |w: &str| code_only.contains(w);
            let mut st: Vec<&str> = vec!["vec3 iResolution;", "float iTime;", "vec4 iMouse;", "float iTimeDelta;", "int iFrame;", "vec4 iDate;"];
            st.retain(|d| used(d.trim_end_matches(';').rsplit(' ').next().unwrap_or("")));
            if !st.is_empty() {
                head.push(format!("layout(set=0, binding=1, std140) uniform FsShaderToy {{ {} }};", st.join(" ")));
            }
            for i in 0..4 {
                let n = format!("iChannel{i}");
                if used(&n) && !all.contains(&format!("sampler2D {n}")) {
                    sampler(&mut head, "sampler2D", &n);
                }
            }
            if used("iChannelResolution") {
                head.push("const vec3 iChannelResolution[4] = vec3[4](vec3(512.0, 512.0, 1.0), vec3(512.0, 512.0, 1.0), vec3(512.0, 512.0, 1.0), vec3(512.0, 512.0, 1.0));".into());
            }
            out.push(("layout(location=0) out vec4 fs_shadertoy_out;".into(), None));
            out.push(("void main() { vec4 c = vec4(0.0); mainImage(c, gl_FragCoord.xy); fs_shadertoy_out = vec4(c.rgb, 1.0); }".into(), None));
        }
    }
    let mut text = String::new();
    let mut origins = Vec::new();
    for h in head {
        text.push_str(&h);
        text.push('\n');
        origins.push(None);
    }
    for (l, o) in out {
        text.push_str(&l);
        text.push('\n');
        origins.push(o);
    }
    Adapted { text, origins, files, notes, defaults, ranges, textures: Vec::new() }
}

/// The lines of `text` (file `f`), with its includes put in place, found next to the shader.
fn expand(text: &str, f: usize, files: &mut Vec<String>, lines: &mut Vec<(String, Origin)>, near: &dyn Fn(&str) -> Option<String>, depth: usize) {
    let inc = re(r#"^\s*#\s*(?:include\s*[<"]([^>"]+)[>"]|pragma\s+(?:include|BLENDER_REQUIRE)\s*\(\s*"?([^")]+)"?\s*\))"#);
    for (i, line) in text.lines().enumerate() {
        if let Some(c) = inc.captures(line) {
            let n = c.get(1).or(c.get(2)).map(|m| m.as_str().to_string()).unwrap_or_default();
            if depth < INCLUDE_DEPTH && !files.contains(&n) && let Some(t) = near(&n) {
                files.push(n);
                let g = files.len() - 1;
                expand(&t, g, files, lines, near, depth + 1);
            }
            lines.push((String::new(), Some((f, i + 1))));
            continue;
        }
        lines.push((line.to_string(), Some((f, i + 1))));
    }
}

// ---- Choosing how to show it ----

/// Whether and how a shader can be drawn, from Filescape's reading and naga's check.
pub fn plan(info: &Info, checked: &Checked, module: Option<&naga::Module>) -> Plan {
    if matches!(info.lang, Lang::MaterialX | Lang::Usd) {
        // A material: on the reference objects, once its shader checks out.
        return match checked {
            Checked::Valid(_) => Plan::Draw(vec![View::Object]),
            Checked::Invalid(p) => Plan::No(format!("Filescape's shader for it didn't check out: {}", p.first().map(|p| p.line()).unwrap_or_default())),
            Checked::NotChecked => Plan::No("It couldn't be checked, so it isn't drawn".into()),
        };
    }
    if !matches!(info.lang, Lang::Glsl | Lang::Wgsl) {
        return Plan::No(format!("{} shaders can't be drawn here yet: only GLSL and WGSL", info.lang.name()));
    }
    match &info.standalone {
        Standalone::Library => return Plan::No("It's a library of functions for other shaders: there's nothing to draw on its own".into()),
        Standalone::NoPicture => return Plan::No("Compute work makes no picture of its own".into()),
        Standalone::NeedsGeometry => {
            let other = info.stages.iter().any(|s| !matches!(s, Stage::Vertex | Stage::Fragment));
            if other {
                return Plan::No("Geometry, tessellation and mesh stages aren't drawn: only vertex and fragment stages".into());
            }
        }
        Standalone::EngineOnly => return Plan::No("It only runs inside its engine or app".into()),
        Standalone::NeedsApp => {
            let what = if info.includes.iter().any(|i| i.found == Some(false)) {
                format!("files it includes aren't here: {}", info.includes.iter().filter(|i| i.found == Some(false)).map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "))
            } else {
                format!("it uses names its app supplies: {}", info.missing.iter().take(8).cloned().collect::<Vec<_>>().join(", "))
            };
            return Plan::No(format!("Can't be drawn on its own: {what}"));
        }
        _ => {}
    }
    match checked {
        Checked::Invalid(p) => return Plan::No(format!("naga couldn't read it: {}", p.first().map(|p| p.line()).unwrap_or_default())),
        Checked::NotChecked => return Plan::No("It couldn't be checked, so it isn't drawn".into()),
        Checked::Valid(_) => {}
    }
    let Some(m) = module else { return Plan::No("It couldn't be checked, so it isn't drawn".into()) };
    if let Some(v) = mesh_vertex_entry(m) {
        let ins = vertex_inputs(m, v);
        if let Some(i) = ins.iter().find(|i| i.size == 0) {
            return Plan::No(format!("Its vertex input {} isn't made of floats, which the reference objects supply", i.name));
        }
        // Drawn moving the reference object, in clay or with its own fragment stage.
        return Plan::Draw(vec![View::Object]);
    }
    if info.standalone == Standalone::NeedsGeometry && !m.entry_points.iter().any(|e| e.stage == ShaderStage::Fragment) {
        return Plan::No("Its vertex stage takes no mesh to move, so there's nothing to draw".into());
    }
    let Some(ep) = m.entry_points.iter().find(|e| e.stage == ShaderStage::Fragment) else {
        return Plan::No("It has no fragment (pixel) stage to draw".into());
    };
    let inputs = fragment_inputs(m, ep);
    if inputs.iter().any(|i| i.role == Role::Unknown) {
        let names: Vec<&str> = inputs.iter().filter(|i| i.role == Role::Unknown).map(|i| i.name.as_str()).collect();
        return Plan::No(format!("It takes inputs from a vertex shader Filescape doesn't know how to supply: {}", names.join(", ")));
    }
    let surface = inputs.iter().any(|i| matches!(i.role, Role::Normal | Role::Position));
    if surface {
        return Plan::Draw(vec![View::Object, View::Flat]);
    }
    if matches!(info.standalone, Standalone::NeedsTextures(_)) {
        return Plan::Draw(vec![View::Filter, View::Object]);
    }
    Plan::Draw(vec![View::Flat, View::Object])
}

/// What a fragment shader's input from the vertex stage holds, judged by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Uv,
    Normal,
    Position,
    Colour,
    Unknown,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Input {
    pub location: u32,
    pub name: String,
    /// Components (1 to 4); 0 for a type that isn't floats.
    pub size: u32,
    pub role: Role,
}

pub fn role_of(name: &str) -> Role {
    let n = name.to_ascii_lowercase();
    if n.contains("uv") || n.contains("texcoord") || n.contains("tex_coord") || n.ends_with("_st") || n == "st" || n.contains("coord") {
        Role::Uv
    } else if n.contains("normal") || n == "n" || n.ends_with("_n") {
        Role::Normal
    } else if n.contains("pos") || n.contains("world") || n.contains("view") {
        Role::Position
    } else if n.contains("color") || n.contains("colour") || n.contains("col") {
        Role::Colour
    } else {
        Role::Unknown
    }
}

/// The inputs a fragment entry point takes from the vertex stage.
pub fn fragment_inputs(m: &naga::Module, ep: &naga::EntryPoint) -> Vec<Input> {
    let mut v = Vec::new();
    let mut add = |name: &str, ty: naga::Handle<naga::Type>, binding: &Option<naga::Binding>| {
        if let Some(naga::Binding::Location { location, .. }) = binding {
            let size = match m.types[ty].inner {
                naga::TypeInner::Scalar(s) if s.kind == naga::ScalarKind::Float => 1,
                naga::TypeInner::Vector { size, scalar } if scalar.kind == naga::ScalarKind::Float => size as u32,
                _ => 0,
            };
            let role = if size == 0 { Role::Unknown } else { role_of(name) };
            v.push(Input { location: *location, name: name.to_string(), size, role });
        }
    };
    for a in &ep.function.arguments {
        match &m.types[a.ty].inner {
            naga::TypeInner::Struct { members, .. } => {
                for mem in members {
                    add(mem.name.as_deref().unwrap_or(""), mem.ty, &mem.binding);
                }
            }
            _ => add(a.name.as_deref().unwrap_or(""), a.ty, &a.binding),
        }
    }
    v
}

/// The vertex entry point that takes a mesh (inputs at locations), if there is one. One that
/// takes none only covers the frame for a fragment stage.
pub fn mesh_vertex_entry(m: &naga::Module) -> Option<&naga::EntryPoint> {
    m.entry_points.iter().find(|e| e.stage == ShaderStage::Vertex && !vertex_inputs(m, e).is_empty())
}

/// A vertex entry point's inputs from the mesh. Ones whose name says nothing are fed the
/// object's material flag; "vertex" names are taken for the position.
pub fn vertex_inputs(m: &naga::Module, ep: &naga::EntryPoint) -> Vec<Input> {
    let mut v = fragment_inputs(m, ep);
    for i in &mut v {
        if i.role == Role::Unknown && i.size > 0 && i.name.to_ascii_lowercase().contains("vert") {
            i.role = Role::Position;
        }
    }
    v
}

/// What a vertex entry point passes on to the fragment stage, by location.
pub fn vertex_outputs(m: &naga::Module, ep: &naga::EntryPoint) -> Vec<Input> {
    let mut v = Vec::new();
    let Some(r) = &ep.function.result else { return v };
    let mut add = |name: &str, ty: naga::Handle<naga::Type>, binding: &Option<naga::Binding>| {
        if let Some(naga::Binding::Location { location, interpolation, .. }) = binding {
            let size = match m.types[ty].inner {
                naga::TypeInner::Scalar(s) if s.kind == naga::ScalarKind::Float => 1,
                naga::TypeInner::Vector { size, scalar } if scalar.kind == naga::ScalarKind::Float => size as u32,
                _ => 0,
            };
            // Only smoothly varying values can be read back the usual way.
            let smooth = matches!(interpolation, None | Some(naga::Interpolation::Perspective));
            let role = if size == 0 || !smooth { Role::Unknown } else { role_of(name) };
            v.push(Input { location: *location, name: name.to_string(), size, role });
        }
    };
    match &m.types[r.ty].inner {
        naga::TypeInner::Struct { members, .. } => members.iter().for_each(|mem| add(mem.name.as_deref().unwrap_or(""), mem.ty, &mem.binding)),
        _ => add("", r.ty, &r.binding),
    }
    v
}

// ---- The cache of drawn pictures ----

/// What a drawn picture depends on: the shader and the files joined to it (their sizes and
/// change times), the view, and the renderer's version. A change to any of them means the
/// cached picture is not used, and nothing is drawn until the user asks again.
pub fn cache_key(path: &Path, info: &Info, view: &str) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    RENDERER_VERSION.hash(&mut h);
    view.hash(&mut h);
    for p in deps(path, info) {
        let md = std::fs::metadata(&p).ok()?;
        p.hash(&mut h);
        md.len().hash(&mut h);
        md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).hash(&mut h);
    }
    Some(format!("{:016x}", h.finish()))
}

/// Bumped when drawing changes, so old pictures are drawn again (when asked).
pub const RENDERER_VERSION: u32 = 2;

/// The shader and the files it depends on.
pub fn deps(path: &Path, info: &Info) -> Vec<PathBuf> {
    let mut v = vec![path.to_path_buf()];
    let Some(dir) = path.parent() else { return v };
    for i in &info.includes {
        if i.found == Some(true) {
            v.push(dir.join(&i.name));
        }
    }
    if let Some(p) = &info.preamble {
        v.push(dir.join(p));
    }
    v
}

fn cache_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
    }?;
    Some(base.join("Filescape").join("shaders"))
}

/// A cached picture: PNG, by key.
pub fn cached(key: &str) -> Option<image::RgbaImage> {
    let p = cache_dir()?.join(format!("{key}.png"));
    image::open(p).ok().map(|i| i.to_rgba8())
}

pub fn store(key: &str, img: &image::RgbaImage) {
    let Some(d) = cache_dir() else { return };
    if std::fs::create_dir_all(&d).is_ok() {
        let tmp = d.join(format!("{key}.tmp"));
        if img.save_with_format(&tmp, image::ImageFormat::Png).is_ok() {
            let _ = std::fs::rename(&tmp, d.join(format!("{key}.png")));
        }
    }
}

/// The key of the picture map tiles show for this shader (its first view, at thumbnail size).
pub fn thumb_key(path: &Path, info: &Info) -> Option<String> {
    cache_key(path, info, "thumb")
}

// ---- Getting a file ready, and drawing it when asked ----

/// A shader file read, checked and planned: everything needed to draw it later.
pub struct Ready {
    pub path: PathBuf,
    pub info: Info,
    /// "glsl", "glsl-vertex" or "wgsl", the text for the helper, and the source's own values for inputs.
    pub source: Option<(&'static str, String, Vec<(String, Vec<f32>)>)>,
    pub adapted_notes: Vec<String>,
    /// Ranges the file gives for its inputs.
    pub ranges: Vec<(String, [f32; 2])>,
    /// Pictures for its textures: the texture's name, and the file.
    pub textures: Vec<(String, PathBuf)>,
    pub checked: Checked,
    pub plan: Plan,
}

/// Read, adapt, check and plan the shader at `path`. Never runs it. `text`: its source, if
/// read already.
pub fn prepare(path: &Path, text: Option<&str>) -> Option<Ready> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    if crate::shader::compiled_name(&name) {
        let info = crate::shader::read_file(path, None)?;
        let checked = if info.lang == Lang::SpirV {
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(path).ok()?.take(4 << 20).read_to_end(&mut buf).ok()?;
            check_spirv(&buf)
        } else {
            Checked::NotChecked
        };
        let plan = Plan::No("Compiled shaders aren't drawn".into());
        return Some(Ready { path: path.to_path_buf(), info, source: None, adapted_notes: Vec::new(), ranges: Vec::new(), textures: Vec::new(), checked, plan });
    }
    let owned;
    let text = match text {
        Some(t) => t,
        None => {
            use std::io::Read;
            let mut buf = Vec::new();
            std::fs::File::open(path).ok()?.take(SOURCE_MAX as u64).read_to_end(&mut buf).ok()?;
            owned = String::from_utf8_lossy(&buf).into_owned();
            &owned
        }
    };
    let info = crate::shader::read_file(path, Some(text))?;
    let Some((src, adapted)) = source_for(path, text, &info) else {
        let plan = plan(&info, &Checked::NotChecked, None);
        return Some(Ready { path: path.to_path_buf(), info, source: None, adapted_notes: Vec::new(), ranges: Vec::new(), textures: Vec::new(), checked: Checked::NotChecked, plan });
    };
    let (checked, module) = if src.len() > SOURCE_MAX { (Checked::Invalid(vec![Problem { file: None, line: None, message: "Too much source to check (over 256 KB with its includes)".into() }]), None) } else { check(&info, &src, adapted.as_ref()) };
    let plan = plan(&info, &checked, module.as_ref());
    let lang = if matches!(info.lang, Lang::Wgsl | Lang::MaterialX | Lang::Usd) {
        "wgsl"
    } else if naga_stage(&info) == Some(ShaderStage::Vertex) {
        "glsl-vertex"
    } else {
        "glsl"
    };
    let (notes, defaults, ranges, textures) = adapted.map(|a| (a.notes, a.defaults, a.ranges, a.textures)).unwrap_or_default();
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let textures = textures.into_iter().map(|(n, f)| (n, dir.join(f))).collect();
    Some(Ready { path: path.to_path_buf(), info, source: Some((lang, src, defaults)), adapted_notes: notes, ranges, textures, checked, plan })
}

impl Ready {
    /// The views it can be drawn in (empty if none).
    pub fn views(&self) -> &[View] {
        match &self.plan {
            Plan::Draw(v) => v,
            Plan::No(_) => &[],
        }
    }

    /// Whether it reads the time, so it moves (going by the names it uses).
    pub fn animated(&self) -> bool {
        let Some((_, src, _)) = &self.source else { return false };
        static TIME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\b(iTime|iGlobalTime|u_time|uTime|u_Time|time|TIME|iFrame|u_frame)\b").unwrap());
        TIME.is_match(src)
    }

    /// The Diagnostics part of the overview, as Markdown.
    pub fn markdown(&self) -> String {
        let mut out = String::from("### Diagnostics\n\n");
        match &self.checked {
            Checked::Valid(eps) => {
                let what = if self.info.lang.compiled() { "a valid module" } else { "no problems" };
                out.push_str(&format!("- Checked with naga, the shader compiler Filescape draws with: {what}"));
                if self.info.lang.compiled() && !eps.is_empty() {
                    out.push_str(&format!(" ({} entry point{}: {})", eps.len(), if eps.len() == 1 { "" } else { "s" }, eps.iter().map(|e| format!("`{}` ({:?})", e.0, e.1)).collect::<Vec<_>>().join(", ")));
                }
                out.push_str("\n");
            }
            Checked::Invalid(p) => {
                out.push_str("- Checked with naga, which found:\n");
                for x in p {
                    out.push_str(&format!("  - {}\n", x.line().replace('|', "\\|").replace('*', "\\*").replace('_', "\\_")));
                }
            }
            Checked::NotChecked => out.push_str(&format!("- Not checked: Filescape's checker reads GLSL, WGSL and SPIR-V, not {}\n", self.info.lang.name())),
        }
        match &self.plan {
            Plan::Draw(v) => {
                out.push_str(&format!("- Can be drawn: {}. Nothing runs until you press **Render Shader**\n", v.iter().map(|v| v.label()).collect::<Vec<_>>().join(", ")));
                for n in &self.adapted_notes {
                    out.push_str(&format!("- Adapted to draw here: {n}\n"));
                }
            }
            Plan::No(why) => out.push_str(&format!("- Not drawn: {why}\n")),
        }
        out.push('\n');
        out
    }
}

/// How drawing a file is going.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Running,
    Done,
    Failed(String),
}

struct Jobs {
    state: std::collections::HashMap<PathBuf, Job>,
    /// Files whose map picture changed, numbered, for the thumbnails to pick up.
    rendered: Vec<(u64, PathBuf)>,
    generation: u64,
}

static JOBS: std::sync::Mutex<Option<Jobs>> = std::sync::Mutex::new(None);

fn jobs<R>(f: impl FnOnce(&mut Jobs) -> R) -> R {
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Jobs { state: Default::default(), rendered: Vec::new(), generation: 0 }))
}

/// How drawing this file is going, if it was asked for in this run.
pub fn job(path: &Path) -> Option<Job> {
    jobs(|j| j.state.get(path).cloned())
}

/// Bumped each time a file's map picture is drawn.
pub fn generation() -> u64 {
    jobs(|j| j.generation)
}

/// Files drawn since `generation`.
pub fn rendered_since(generation: u64) -> Vec<PathBuf> {
    jobs(|j| j.rendered.iter().filter(|r| r.0 > generation).map(|r| r.1.clone()).collect())
}

/// The size pictures for the preview are drawn at, and map tiles'.
pub const PANE_SIZE: [u32; 2] = [800, 600];
pub const THUMB_SIZE: [u32; 2] = [384, 288];

/// Draw `path` because the user asked: its map picture, and the preview's picture in `views`
/// (all its views if empty). In the background; see [`job`].
pub fn start(path: &Path, views: Vec<View>) {
    let path = path.to_path_buf();
    let fresh = jobs(|j| {
        if j.state.get(&path) == Some(&Job::Running) {
            return false;
        }
        j.state.insert(path.clone(), Job::Running);
        true
    });
    if !fresh {
        return;
    }
    std::thread::spawn(move || {
        let r = std::panic::catch_unwind(|| draw_now(&path, &views)).unwrap_or_else(|_| Err("Drawing failed".into()));
        jobs(|j| {
            match r {
                Ok(()) => {
                    j.state.insert(path.clone(), Job::Done);
                    j.generation += 1;
                    let g = j.generation;
                    j.rendered.push((g, path.clone()));
                    if j.rendered.len() > 256 {
                        j.rendered.remove(0);
                    }
                }
                Err(e) => {
                    j.state.insert(path.clone(), Job::Failed(e));
                }
            }
        });
    });
}

/// The pictures for a shader's textures, read and made small enough to send (missing or
/// unreadable ones are left out, and get the reference picture).
pub fn load_textures(ready: &Ready) -> Vec<crate::shaderhelper::Texture> {
    ready.textures.iter().filter_map(|(name, file)| load_picture(name, file)).collect()
}

/// The picture `file` for the texture `name`, made smaller if it's large. Pictures over
/// 64 MB, and files that aren't pictures, aren't read.
pub fn load_picture(name: &str, file: &Path) -> Option<crate::shaderhelper::Texture> {
    let side = crate::shaderhelper::TEXTURE_SIDE;
    if std::fs::metadata(file).ok()?.len() > 64 << 20 {
        return None;
    }
    let img = image::ImageReader::open(file).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = if img.width().max(img.height()) > side { img.resize(side, side, image::imageops::FilterType::Triangle) } else { img };
    let rgba = img.to_rgba8();
    Some(crate::shaderhelper::Texture { name: name.to_string(), width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
}

fn draw_now(path: &Path, views: &[View]) -> Result<(), String> {
    let ready = prepare(path, None).ok_or("It isn't a shader Filescape can read")?;
    let Plan::Draw(all) = &ready.plan else {
        return Err(match &ready.plan {
            Plan::No(w) => w.clone(),
            _ => String::new(),
        });
    };
    let (lang, src, defaults) = ready.source.as_ref().ok_or("Nothing to draw")?;
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let want: Vec<View> = if views.is_empty() { all.clone() } else { views.to_vec() };
    let textures = load_textures(&ready);
    // The map's picture first: the shader's first view.
    let mut first = true;
    for v in std::iter::once(all[0]).chain(want) {
        let (size, key) = if first { (THUMB_SIZE, thumb_key(path, &ready.info)) } else { (PANE_SIZE, cache_key(path, &ready.info, &format!("pane-{v:?}"))) };
        let key = key.ok_or("The file changed")?;
        let mut d = crate::shaderhelper::Draw::new(v, size[0], size[1]);
        d.time = 2.0;
        let drawn = crate::shaderhelper::draw(lang, src, defaults, &[], &textures, d)?;
        let mut a = drawn.answer;
        only_used(&mut a, &text);
        store(&key, &drawn.image);
        if let Some(d) = cache_dir() {
            let _ = std::fs::write(d.join(format!("{key}.json")), serde_json::to_vec(&a).unwrap_or_default());
        }
        first = false;
    }
    Ok(())
}

/// Name only the made-up inputs, and offer only the parameters, the file itself uses (not ones
/// from a shared preamble).
pub fn only_used(a: &mut crate::shaderhelper::Answer, text: &str) {
    a.reference.retain(|r| {
        let base = r.split(" (").next().unwrap_or(r);
        text.contains(base)
    });
    a.params.retain(|p| text.contains(&p.name));
}

/// The preview's picture of `view`, if it was drawn for this version of the file and the
/// files it uses, with what was said about it.
pub fn cached_view(path: &Path, info: &Info, view: View) -> Option<(image::RgbaImage, crate::shaderhelper::Answer)> {
    let key = cache_key(path, info, &format!("pane-{view:?}"))?;
    let img = cached(&key)?;
    let a = cache_dir().and_then(|d| std::fs::read(d.join(format!("{key}.json"))).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    Some((img, a))
}

/// The map's picture of a shader, if one was drawn for this version.
pub fn cached_thumb(path: &Path) -> Option<image::RgbaImage> {
    let info = crate::shader::read_file(path, None)?;
    cached(&thumb_key(path, &info)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glsl(name: &str, text: &str) -> (Info, Adapted, Checked, Option<naga::Module>) {
        let info = crate::shader::read_text(name, text, &|_| None).unwrap();
        let a = adapt(name, text, naga_stage(&info).unwrap_or(ShaderStage::Fragment), None, &|_| None);
        let (c, m) = check(&info, &a.text, Some(&a));
        (info, a, c, m)
    }

    #[test]
    fn webgl_and_shadertoy_adapt_and_check() {
        let web = "precision mediump float;\nuniform vec2 u_resolution;\nuniform float u_time;\nuniform float speed = 2.0;\nuniform float u_set; //0.0, [0.0, 3.0]\nuniform sampler2D u_tex;\nvarying vec2 v_uv;\nvoid main() {\n  vec2 st = gl_FragCoord.xy / u_resolution;\n  gl_FragColor = texture2D(u_tex, v_uv) * vec4(st, sin(u_time * speed) + u_set, 1.0);\n}\n";
        let (info, a, c, m) = glsl("wave.frag", web);
        assert!(matches!(c, Checked::Valid(_)), "{c:?}\n{}", a.text);
        assert_eq!(a.defaults, vec![("speed".to_string(), vec![2.0]), ("u_set".to_string(), vec![0.0])]);
        assert_eq!(a.ranges, vec![("u_set".to_string(), [0.0, 3.0])]);
        let p = plan(&info, &c, m.as_ref());
        assert_eq!(p, Plan::Draw(vec![View::Filter, View::Object]), "reads a texture: a filter");
        let toy = "void mainImage(out vec4 o, in vec2 f) { vec2 uv = f / iResolution.xy; o = vec4(uv, 0.5 + 0.5 * sin(iTime), 1.0) * texture(iChannel0, uv); }\n";
        let (info, a, c, m) = glsl("toy.glsl", toy);
        assert!(matches!(c, Checked::Valid(_)), "{c:?}\n{}", a.text);
        assert!(a.notes.iter().any(|n| n.contains("ShaderToy")));
        assert!(matches!(plan(&info, &c, m.as_ref()), Plan::Draw(_)));
    }

    #[test]
    fn problems_point_at_the_users_line() {
        let bad = "uniform vec2 u_resolution;\nvoid main() {\n  vec2 st = gl_FragCoord.xy / u_resolution;\n  gl_FragColor = vec4(st, nope, 1.0);\n}\n";
        let (_, a, c, _) = glsl("bad.frag", bad);
        let Checked::Invalid(p) = c else { panic!("{c:?}\n{}", a.text) };
        assert_eq!(p[0].file.as_deref(), Some("bad.frag"));
        assert_eq!(p[0].line, Some(4), "{p:?}");
    }

    #[test]
    fn preamble_and_includes_are_joined() {
        let pre = "#version 330 core\nuniform vec2 u_resolution;\nuniform float u_time;\nout vec4 fragColor;\n";
        let inc = "float wave(float x) { return sin(x); }\n";
        let src = "#include \"lib.glsl\"\nvoid main() { fragColor = vec4(gl_FragCoord.xy / u_resolution, wave(u_time), 1.0); }\n";
        let near = |n: &str| (n == "lib.glsl").then(|| inc.to_string());
        let a = adapt("p.frag", src, ShaderStage::Fragment, Some(("../preamble.glsl".into(), pre.into())), &near);
        assert_eq!(a.files, ["p.frag", "preamble.glsl", "lib.glsl"]);
        let info = crate::shader::read_text("p.frag", src, &|_| None).unwrap();
        let (c, _) = check(&info, &a.text, Some(&a));
        assert!(matches!(c, Checked::Valid(_)), "{c:?}\n{}", a.text);
    }

    #[test]
    fn surface_inputs_choose_the_object() {
        let src = "#version 450\nlayout(location=0) in vec3 v_normal;\nlayout(location=1) in vec2 v_uv;\nlayout(location=0) out vec4 o;\nvoid main() { o = vec4(normalize(v_normal) * 0.5 + 0.5, 1.0) * vec4(v_uv, 1.0, 1.0); }\n";
        let (info, a, c, m) = glsl("lit.frag", src);
        assert!(matches!(c, Checked::Valid(_)), "{c:?}\n{}", a.text);
        assert_eq!(plan(&info, &c, m.as_ref()), Plan::Draw(vec![View::Object, View::Flat]));
        let wgsl = "@fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f { return vec4f(p.xy / 512.0, 0.5, 1.0); }\n";
        let info = crate::shader::read_text("a.wgsl", wgsl, &|_| None).unwrap();
        let (c, m) = check(&info, wgsl, None);
        assert!(matches!(c, Checked::Valid(_)), "{c:?}");
        assert_eq!(plan(&info, &c, m.as_ref()), Plan::Draw(vec![View::Flat, View::Object]));
    }

    #[test]
    fn vertex_shaders_move_the_object() {
        let vert = "attribute vec3 position;\nattribute vec3 normal;\nattribute vec2 uv;\nuniform mat4 projectionMatrix;\nuniform mat4 modelViewMatrix;\nuniform float amount; // 0.1, [0.0, 0.5]\nvarying vec2 vUv;\nvoid main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position + normal * amount, 1.0); }\n";
        let (info, a, c, m) = glsl("wobble.vert", vert);
        assert!(matches!(c, Checked::Valid(_)), "{c:?}");
        assert_eq!(plan(&info, &c, m.as_ref()), Plan::Draw(vec![View::Object]));
        assert_eq!(a.ranges, vec![("amount".to_string(), [0.0, 0.5])]);
        let m = m.unwrap();
        let ep = mesh_vertex_entry(&m).unwrap();
        let roles: Vec<Role> = vertex_inputs(&m, ep).iter().map(|i| i.role).collect();
        assert_eq!(roles, vec![Role::Position, Role::Normal, Role::Uv]);
        assert!(vertex_outputs(&m, ep).iter().any(|o| o.role == Role::Uv && o.size == 2));
        // A vertex stage that only covers the frame leaves its fragment stage to be drawn as usual.
        let full = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f { return vec4f(f32(i), 0.0, 0.0, 1.0); }\n@fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f { return vec4f(1.0); }\n";
        let info = crate::shader::read_text("full.wgsl", full, &|_| None).unwrap();
        let (c, m) = check(&info, full, None);
        assert!(mesh_vertex_entry(m.as_ref().unwrap()).is_none());
        assert_eq!(plan(&info, &c, m.as_ref()), Plan::Draw(vec![View::Flat, View::Object]));
    }

    #[test]
    fn what_isnt_drawn_says_why() {
        let lib = "float f(float x) { return x * 2.0; }\n";
        let (info, _, c, m) = glsl("lib.glsl", lib);
        assert!(matches!(plan(&info, &c, m.as_ref()), Plan::No(w) if w.contains("library")));
        let info = crate::shader::read_text("a.metal", "#include <metal_stdlib>\nfragment float4 f() { return 1; }\n", &|_| None).unwrap();
        assert!(matches!(plan(&info, &Checked::NotChecked, None), Plan::No(w) if w.contains("only GLSL and WGSL")));
    }

    /// `SHADER_CORPUS=dir cargo test --bin filescape check_real -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn check_real() {
        let Some(root) = std::env::var_os("SHADER_CORPUS") else { return };
        let mut stack = vec![PathBuf::from(root)];
        let (mut n, mut ok, mut draw) = (0, 0, 0);
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                let Some(info) = crate::shader::read_file(&p, Some(&text)) else { continue };
                let Some((src, a)) = source_for(&p, &text, &info) else { continue };
                n += 1;
                let (c, m) = check(&info, &src, a.as_ref());
                if matches!(c, Checked::Valid(_)) {
                    ok += 1;
                }
                let pl = plan(&info, &c, m.as_ref());
                if matches!(pl, Plan::Draw(_)) {
                    draw += 1;
                }
                let what = match &c {
                    Checked::Valid(_) => "ok".to_string(),
                    Checked::Invalid(p) => p[0].line(),
                    Checked::NotChecked => "-".into(),
                };
                println!("{:<40} {:<8} {:?} | {}", p.file_name().unwrap().to_string_lossy(), if matches!(pl, Plan::Draw(_)) { "DRAW" } else { "" }, pl, what);
            }
        }
        println!("{ok} of {n} checked clean, {draw} can be drawn");
    }
}
