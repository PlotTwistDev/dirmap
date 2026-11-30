//! Shader files: what language and stage a shader is, what it takes in and gives out, what it
//! depends on, and what it probably does. Read from the text (or a compiled file's header)
//! only: nothing here compiles or runs a shader.
//!
//! Every finding says how sure it is: read straight from the source ([`Sure::Read`]), or
//! guessed from names and patterns ([`Sure::Guess`]), so the inspector never presents a guess
//! as fact. See `docs/design/filescape-shaders.md`.

use regex::Regex;
use std::sync::OnceLock;

/// The language or kind of shader file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Glsl,
    Wgsl,
    Hlsl,
    /// Cg, and Unity's ShaderLab files that wrap it.
    Cg,
    Unity,
    /// Unreal Engine shader files (.usf, .ush): HLSL with Unreal's includes.
    Unreal,
    Godot,
    Metal,
    /// A SceneKit shader modifier: a snippet SceneKit splices into its own shader.
    SceneKit,
    Osl,
    /// Compiled OSL (.oso): a readable text listing of the shader's parameters and code.
    OslCompiled,
    Mdl,
    /// Core Image kernel language (.cikernel).
    CoreImage,
    /// OBS Studio effect files: HLSL-like, with techniques and passes.
    ObsEffect,
    /// USD Hydra shader files: GLSL sections in a wrapper.
    Glslfx,
    SpirV,
    MetalLib,
    /// Metal's GPU-driver runtime libraries: LLVM bitcode with a table of function names.
    MetalRuntime,
    /// Direct3D compiled shaders (DXBC, and DXIL inside the same container).
    Dxbc,
    /// A MaterialX document with a material Filescape can draw (see [`crate::material`]).
    MaterialX,
    /// A USD text scene with a UsdPreviewSurface material.
    Usd,
}

impl Lang {
    pub fn name(self) -> &'static str {
        match self {
            Lang::Glsl => "GLSL",
            Lang::Wgsl => "WGSL",
            Lang::Hlsl => "HLSL",
            Lang::Cg => "Cg",
            Lang::Unity => "Unity ShaderLab",
            Lang::Unreal => "Unreal shader (HLSL)",
            Lang::Godot => "Godot shader",
            Lang::Metal => "Metal",
            Lang::SceneKit => "SceneKit shader modifier (Metal)",
            Lang::Osl => "Open Shading Language",
            Lang::OslCompiled => "Compiled OSL",
            Lang::Mdl => "NVIDIA MDL",
            Lang::CoreImage => "Core Image kernel",
            Lang::ObsEffect => "OBS effect (HLSL)",
            Lang::Glslfx => "USD Hydra glslfx",
            Lang::SpirV => "SPIR-V",
            Lang::MetalLib => "Metal library",
            Lang::MetalRuntime => "Metal driver runtime (LLVM bitcode)",
            Lang::Dxbc => "Direct3D compiled shader",
            Lang::MaterialX => "MaterialX",
            Lang::Usd => "USD",
        }
    }

    /// A short name for a tile's badge.
    pub fn short(self) -> &'static str {
        match self {
            Lang::Glsl | Lang::Glslfx => "GLSL",
            Lang::Wgsl => "WGSL",
            Lang::Hlsl | Lang::Unreal => "HLSL",
            Lang::ObsEffect => "OBS",
            Lang::Cg => "Cg",
            Lang::Unity => "Unity",
            Lang::Godot => "Godot",
            Lang::Metal | Lang::SceneKit => "Metal",
            Lang::Osl | Lang::OslCompiled => "OSL",
            Lang::Mdl => "MDL",
            Lang::CoreImage => "Core Image",
            Lang::SpirV => "SPIR-V",
            Lang::MetalLib | Lang::MetalRuntime => "metallib",
            Lang::Dxbc => "DXBC",
            Lang::MaterialX => "MaterialX",
            Lang::Usd => "USD",
        }
    }

    pub fn compiled(self) -> bool {
        matches!(self, Lang::SpirV | Lang::MetalLib | Lang::MetalRuntime | Lang::Dxbc | Lang::OslCompiled)
    }

    /// The syntax-colouring grammar to borrow when there's none of the language's own: an
    /// extension syntect knows.
    pub fn grammar(self) -> Option<&'static str> {
        match self {
            Lang::Glsl | Lang::Glslfx | Lang::Godot => Some("glsl"),
            Lang::Wgsl => Some("wgsl"),
            Lang::Hlsl | Lang::Cg | Lang::Unity | Lang::Unreal | Lang::Metal | Lang::SceneKit | Lang::ObsEffect | Lang::CoreImage | Lang::Osl | Lang::Mdl => Some("cpp"),
            _ => None,
        }
    }
}

/// A shader stage, or what kind of shading program it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
    Geometry,
    TessControl,
    TessEval,
    Compute,
    Mesh,
    Task,
    RayTracing,
    /// An image-processing kernel (Core Image).
    Kernel,
    Surface,
    Displacement,
    Volume,
    Light,
    /// A material definition (MDL, Unity, Godot spatial).
    Material,
    /// A camera or other renderer program (OSL cameras).
    Other(&'static str),
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Vertex => "Vertex",
            Stage::Fragment => "Fragment (pixel)",
            Stage::Geometry => "Geometry",
            Stage::TessControl => "Tessellation control",
            Stage::TessEval => "Tessellation evaluation",
            Stage::Compute => "Compute",
            Stage::Mesh => "Mesh",
            Stage::Task => "Task",
            Stage::RayTracing => "Ray tracing",
            Stage::Kernel => "Image kernel",
            Stage::Surface => "Surface",
            Stage::Displacement => "Displacement",
            Stage::Volume => "Volume",
            Stage::Light => "Light",
            Stage::Material => "Material",
            Stage::Other(s) => s,
        }
    }

    /// The badge's word.
    fn short(self) -> &'static str {
        match self {
            Stage::Fragment => "Fragment",
            Stage::TessControl | Stage::TessEval => "Tessellation",
            s => s.name(),
        }
    }
}

/// How a finding was arrived at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sure {
    /// Read straight from the file.
    Read,
    /// Guessed from names and patterns.
    Guess,
}

/// A parameter the shader takes from outside: a uniform, constant buffer member or input.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub ty: String,
    pub name: String,
    /// A default value, where the file gives one (OSL, Godot, ISF).
    pub default: Option<String>,
    /// What a well-known name means ("Time in seconds", "Picture size in pixels").
    pub meaning: Option<&'static str>,
}

/// A file the shader includes, and whether it was found next to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Include {
    pub name: String,
    /// None: not looked for (a system or engine path).
    pub found: Option<bool>,
}

/// Whether the shader could run on its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Standalone {
    /// It has an entry point, needs nothing Filescape can't supply, and makes a picture.
    Yes,
    /// It makes a picture, but some inputs would need reference values.
    WithReferenceInputs(usize),
    /// It reads textures, so it needs pictures to work on (a filter or post-process).
    NeedsTextures(usize),
    /// A vertex or other geometry stage: it needs a mesh.
    NeedsGeometry,
    /// Compute work: no picture of its own.
    NoPicture,
    /// Functions only, for other shaders to include.
    Library,
    /// Uses names its app supplies, or includes that aren't here.
    NeedsApp,
    /// A compiled file: never run by Filescape.
    Compiled,
    /// Spliced into an engine's own shader, or only runs inside its app.
    EngineOnly,
}

impl Standalone {
    pub fn describe(&self) -> String {
        match self {
            Standalone::Yes => "Self-contained: it makes a picture with no other files or inputs".into(),
            Standalone::WithReferenceInputs(n) => format!("Makes a picture, with {n} input{} that would need reference values", plural(*n)),
            Standalone::NeedsTextures(n) => format!("Works on {n} picture{} it's given (a filter or post-process)", plural(*n)),
            Standalone::NeedsGeometry => "Needs a 3D mesh and camera to run".into(),
            Standalone::NoPicture => "Compute work: makes no picture of its own".into(),
            Standalone::Library => "Functions for other shaders to include: doesn't run on its own".into(),
            Standalone::NeedsApp => "Depends on inputs or files its app supplies".into(),
            Standalone::Compiled => "Compiled: shown from its header, never run".into(),
            Standalone::EngineOnly => "Runs only inside its engine or app".into(),
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What a shader file is and needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub lang: Lang,
    /// "330 core", "ES 1.00", "1.4 (SPIR-V)", "6.0 pixel"…
    pub version: Option<String>,
    pub stages: Vec<Stage>,
    /// Entry points: main, mainImage, a WGSL/Metal/HLSL function's name.
    pub entries: Vec<String>,
    pub params: Vec<Param>,
    /// Textures and samplers it reads.
    pub textures: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub includes: Vec<Include>,
    pub functions: Vec<String>,
    pub structs: Vec<String>,
    /// Compute workgroup size ("8 × 8 × 1").
    pub workgroup: Option<String>,
    /// A known way of writing shaders it follows ("ShaderToy", "glslCanvas", "SpriteKit").
    pub convention: Option<&'static str>,
    /// What it probably does, guessed from the code ("Raymarching", "Noise").
    pub purposes: Vec<&'static str>,
    /// Names it uses that nothing in the file (or its includes) declares.
    pub missing: Vec<String>,
    /// Where missing names were found instead (a sibling preamble the app joins on).
    pub found_elsewhere: Option<String>,
    /// That file, relative to the shader's folder ("../preamble.glsl").
    pub preamble: Option<String>,
    pub uses_time: bool,
    pub lines: usize,
    pub standalone: Standalone,
    /// Extra facts, one line each ("Function types are read from the library's header").
    pub notes: Vec<String>,
    /// How sure the stage is.
    pub stage_sure: Sure,
}

impl Info {
    fn new(lang: Lang) -> Info {
        Info {
            lang,
            version: None,
            stages: Vec::new(),
            entries: Vec::new(),
            params: Vec::new(),
            textures: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            includes: Vec::new(),
            functions: Vec::new(),
            structs: Vec::new(),
            workgroup: None,
            convention: None,
            purposes: Vec::new(),
            missing: Vec::new(),
            found_elsewhere: None,
            preamble: None,
            uses_time: false,
            lines: 0,
            standalone: Standalone::Library,
            notes: Vec::new(),
            stage_sure: Sure::Read,
        }
    }

    /// One line for a heading: "GLSL 330 core · Fragment (pixel)".
    pub fn headline(&self) -> String {
        let mut s = self.lang.name().to_string();
        if let Some(v) = &self.version {
            s.push(' ');
            s.push_str(v);
        }
        if !self.stages.is_empty() {
            s.push_str(" · ");
            s.push_str(&self.stages.iter().map(|s| s.name()).collect::<Vec<_>>().join(", "));
            s.push_str(if self.stages.len() == 1 { " shader" } else { " shaders" });
            if self.stage_sure == Sure::Guess {
                s.push_str(" (probably)");
            }
        } else if self.standalone == Standalone::Library {
            s.push_str(" · Library");
        }
        s
    }

    /// A tile's badge: "GLSL · Fragment".
    pub fn badge(&self) -> String {
        match self.stages.first() {
            Some(st) if self.stages.len() == 1 => format!("{} · {}", self.lang.short(), st.short()),
            Some(_) => format!("{} · {} stages", self.lang.short(), self.stages.len()),
            None if self.standalone == Standalone::Library => format!("{} · Library", self.lang.short()),
            None => self.lang.short().to_string(),
        }
    }

    /// The inspector's overview, as Markdown: what it is, whether it runs on its own, its
    /// parameters, what it depends on, and details. Guesses are labelled as guesses.
    pub fn markdown(&self) -> String {
        let esc = |s: &str| s.replace('|', "\\|").replace('*', "\\*").replace('_', "\\_");
        let mut out = format!("## {}\n\n**{}**\n\n", esc(&self.headline()), esc(&self.standalone.describe()));
        if self.stage_sure == Sure::Guess && !self.stages.is_empty() {
            out.push_str("*The stage is a guess from the file's name and contents.*\n\n");
        }
        if let Some(c) = self.convention {
            out.push_str(&format!("Written for **{c}**.\n\n"));
        }
        if !self.purposes.is_empty() {
            out.push_str(&format!("Probably: {} *(guessed from the code, not verified)*\n\n", self.purposes.join(", ")));
        }
        if !self.params.is_empty() {
            // Columns only for what some parameter has.
            let meanings = self.params.iter().any(|p| p.meaning.is_some());
            let defaults = self.params.iter().any(|p| p.default.is_some());
            out.push_str(&format!("### Parameters ({})\n\n| Name | Type |", self.params.len()));
            out.push_str(if meanings { " What it is |" } else { "" });
            out.push_str(if defaults { " Default |" } else { "" });
            out.push_str("\n|---|---|");
            out.push_str(if meanings { "---|" } else { "" });
            out.push_str(if defaults { "---|" } else { "" });
            out.push('\n');
            for p in &self.params {
                out.push_str(&format!("| `{}` | `{}` |", p.name, p.ty));
                if meanings {
                    out.push_str(&format!(" {} |", p.meaning.map_or(String::new(), |m| format!("{m} *(by its name)*"))));
                }
                if defaults {
                    out.push_str(&format!(" {} |", p.default.as_deref().map_or(String::new(), |d| format!("`{}`", d.replace('|', "\\|")))));
                }
                out.push('\n');
            }
            out.push('\n');
        }
        let mut dep = String::new();
        for t in &self.textures {
            dep.push_str(&format!("- Texture `{t}`\n"));
        }
        for i in &self.includes {
            let state = match i.found {
                Some(true) => "found next to it",
                Some(false) => "**not found**",
                None => "system or engine file, not looked for",
            };
            dep.push_str(&format!("- Includes `{}`: {state}\n", i.name));
        }
        if !self.missing.is_empty() {
            let shown: Vec<String> = self.missing.iter().take(24).map(|m| format!("`{m}`")).collect();
            let more = self.missing.len().saturating_sub(24);
            dep.push_str(&format!("- Uses names it doesn't declare: {}{}\n", shown.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }));
        }
        if let Some(f) = &self.found_elsewhere {
            dep.push_str(&format!("- What it doesn't declare is in {f}, which its app joins on (not run together here)\n"));
        }
        if !dep.is_empty() {
            out.push_str("### Depends on\n\n");
            out.push_str(&dep);
            out.push('\n');
        }
        let mut det = String::new();
        let list = |v: &[String]| v.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ");
        if !self.entries.is_empty() {
            det.push_str(&format!("- Entry point{}: {}\n", plural(self.entries.len()), list(&self.entries)));
        }
        if !self.inputs.is_empty() {
            det.push_str(&format!("- Inputs: {}\n", list(&self.inputs)));
        }
        if !self.outputs.is_empty() {
            det.push_str(&format!("- Outputs: {}\n", list(&self.outputs)));
        }
        if let Some(w) = &self.workgroup {
            det.push_str(&format!("- Workgroup size: {w}\n"));
        }
        if !self.functions.is_empty() {
            let more = self.functions.len().saturating_sub(30);
            det.push_str(&format!("- Functions ({}): {}{}\n", self.functions.len(), list(&self.functions[..self.functions.len().min(30)]), if more > 0 { format!(" and {more} more") } else { String::new() }));
        }
        if !self.structs.is_empty() {
            det.push_str(&format!("- Structures: {}\n", list(&self.structs)));
        }
        if self.uses_time {
            det.push_str("- Animated: it reads a time value\n");
        }
        if self.lines > 0 {
            det.push_str(&format!("- {} lines\n", self.lines));
        }
        for n in &self.notes {
            det.push_str(&format!("- {}\n", esc(n)));
        }
        if !det.is_empty() {
            out.push_str("### Details\n\n");
            out.push_str(&det);
            out.push('\n');
        }
        out.push_str(if self.lang.compiled() {
            "*Read from the file's header and names only: Filescape never runs compiled shaders.*\n"
        } else {
            "*Read from the text only: nothing was compiled or run.*\n"
        });
        out
    }

    /// A summary for Ask AI: what Filescape read, marked as read or guessed.
    pub fn summary(&self) -> String {
        let mut out = format!("Filescape's reading of this shader (from its text, not compiled):\n- {}\n- {}\n", self.headline(), self.standalone.describe());
        let list = |v: &[String]| v.join(", ");
        if !self.entries.is_empty() {
            out.push_str(&format!("- Entry points: {}\n", list(&self.entries)));
        }
        if !self.params.is_empty() {
            out.push_str(&format!("- Parameters: {}\n", self.params.iter().map(|p| format!("{} {}", p.ty, p.name)).collect::<Vec<_>>().join(", ")));
        }
        if !self.textures.is_empty() {
            out.push_str(&format!("- Textures: {}\n", list(&self.textures)));
        }
        if !self.includes.is_empty() {
            out.push_str(&format!("- Includes: {}\n", self.includes.iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(", ")));
        }
        if !self.missing.is_empty() {
            out.push_str(&format!("- Used but not declared here: {}\n", list(&self.missing)));
        }
        if let Some(c) = self.convention {
            out.push_str(&format!("- Follows the {c} convention\n"));
        }
        if !self.purposes.is_empty() {
            out.push_str(&format!("- Guessed purpose (not verified): {}\n", self.purposes.join(", ")));
        }
        out
    }
}

/// Text extensions that are shaders by name (some still need their contents to agree: see
/// [`read_text`]).
pub const TEXT_EXTS: &[&str] = &[
    "glsl", "vert", "frag", "geom", "tesc", "tese", "comp", "vs", "fs", "gs", "vsh", "fsh", "gsh", "vshader", "fshader", "rgen", "rchit", "rmiss", "rahit", "rint", "rcall", "task",
    "wgsl", "hlsl", "hlsli", "fx", "fxh", "cg", "cginc", "shader", "compute", "usf", "ush", "gdshader", "gdshaderinc", "metal", "osl", "oso", "mdl", "cikernel", "glslfx", "effect", "isf",
];

/// Extensions where the name alone isn't enough: other kinds of file use them too.
fn needs_proof(ext: &str) -> bool {
    // .fs is also F#, .vs Visual Studio files, .shader SceneKit snippets or Unity, .effect
    // anything, .mdl Siri speech models, .compute Unity compute or other text.
    matches!(ext, "fs" | "vs" | "gs" | "task" | "shader" | "effect" | "mdl" | "compute" | "fx")
}

fn re(pat: &str) -> Regex {
    Regex::new(pat).expect("shader pattern")
}

macro_rules! pattern {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| re($pat))
        }
    };
}

pattern!(glsl_marks, r"(?m)^\s*#version\b|\bgl_(FragColor|FragCoord|Position|FragData|GlobalInvocationID|VertexID)\b|\b(vec[234]|mat[234]|sampler2D)\b|^\s*(uniform|varying|attribute|precision)\s");
pattern!(hlsl_marks, r"\b(float[234](x[234])?|half[234]|SV_\w+|cbuffer|Texture2D|SamplerState|tex2D|mul\s*\()");
pattern!(version_re, r"(?m)^[ \t]*#[ \t]*version[ \t]+(\d+)(?:[ \t]+(\w+))?");
pattern!(include_re, r#"(?m)^\s*#\s*(?:include|import)\s*[<"]([^>"]+)[>"]|^\s*#\s*pragma\s+(?:include|BLENDER_REQUIRE)\s*\(\s*"?([^")]+)"?\s*\)|^\s*#import\s+([\w:]+)"#);
pattern!(func_re, r"(?m)^[ \t]*(?:(?:static|inline|export|precise|const|kernel|vertex|fragment|\[\[[^\]]*\]\])\s+)*([A-Za-z_][\w<>:,]*)\s+([A-Za-z_]\w*)\s*\(([^;{)]*(?:\([^)]*\)[^;{)]*)*)\)\s*(?::\s*\w+\s*)?\{");
pattern!(struct_re, r"\bstruct\s+([A-Za-z_]\w*)");
pattern!(define_re, r"(?m)^\s*#\s*define\s+([A-Za-z_]\w*)");
pattern!(ident_re, r"\b([A-Za-z_]\w*)\b");

/// Comments removed, line breaks kept (so line numbers stay right), strings left alone.
pub fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i] == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && i + 1 < b.len() && b[i + 1] == b'/') {
                if b[i] == b'\n' {
                    out.push(b'\n');
                }
                i += 1;
            }
            i += 2;
            out.push(b' ');
        } else if b[i] == b'"' {
            // A string: copied whole, so "//" inside one isn't a comment.
            out.push(b[i]);
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                out.push(b[i]);
                i += 1;
            }
            if i < b.len() {
                out.push(b[i]);
                i += 1;
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Text past this isn't looked at (shaders are small; a huge file is generated code).
const READ_MAX: usize = 512 << 10;

/// Which language a text file is, from its name and contents, if it's a shader at all.
pub fn text_lang(name: &str, text: &str) -> Option<Lang> {
    let lower = name.to_ascii_lowercase();
    let ext = crate::scan::ext_of(&lower);
    let head = &text[..floor(text, 64 << 10)];
    let lang = match ext {
        "wgsl" => Lang::Wgsl,
        "hlsl" | "hlsli" | "fx" | "fxh" => Lang::Hlsl,
        "cg" | "cginc" => Lang::Cg,
        "usf" | "ush" => Lang::Unreal,
        "gdshader" | "gdshaderinc" => Lang::Godot,
        "metal" => {
            if !head.contains("metal_stdlib") && !head.contains("[[") && (head.contains("_surface.") || head.contains("_geometry.") || head.contains("_output.")) {
                Lang::SceneKit
            } else {
                Lang::Metal
            }
        }
        "osl" => Lang::Osl,
        "oso" => Lang::OslCompiled,
        "mdl" => Lang::Mdl,
        "cikernel" => Lang::CoreImage,
        "glslfx" => Lang::Glslfx,
        "effect" => Lang::ObsEffect,
        "compute" => Lang::Unity,
        "shader" => {
            if head.contains("Shader \"") || head.contains("SubShader") {
                Lang::Unity
            } else if head.contains("#pragma body") || head.contains("#pragma arguments") || head.contains("_surface.") || head.contains("_geometry.") || head.contains("#pragma transparent") {
                Lang::SceneKit
            } else if glsl_marks().is_match(head) {
                Lang::Glsl
            } else {
                Lang::Hlsl
            }
        }
        _ if TEXT_EXTS.contains(&ext) => Lang::Glsl,
        _ => return None,
    };
    // Proof from the contents, where the name is shared with other kinds of file.
    let ok = match lang {
        Lang::Glsl if needs_proof(ext) => glsl_marks().is_match(head),
        Lang::Glsl => true,
        Lang::Mdl => head.lines().any(|l| l.trim_start().starts_with("mdl ")),
        Lang::OslCompiled => head.starts_with("OpenShadingLanguage"),
        Lang::ObsEffect => head.contains("technique") || head.contains("TECHNIQUE") || hlsl_marks().is_match(head),
        Lang::Hlsl if needs_proof(ext) => hlsl_marks().is_match(head) || head.contains("technique"),
        Lang::Unity if ext == "compute" => head.contains("#pragma kernel"),
        Lang::Glslfx => head.trim_start().starts_with("-- glslfx"),
        _ => true,
    };
    ok.then_some(lang)
}

/// Whether a file's first bytes are a compiled shader, and which kind.
pub fn binary_lang(name: &str, head: &[u8]) -> Option<Lang> {
    let ext = crate::scan::ext_of(name).to_ascii_lowercase();
    if head.len() >= 20 && (head[..4] == [0x03, 0x02, 0x23, 0x07] || head[..4] == [0x07, 0x23, 0x02, 0x03]) {
        return Some(Lang::SpirV);
    }
    if head.starts_with(b"MTLB") {
        return Some(Lang::MetalLib);
    }
    if head.starts_with(b"DXBC") {
        return Some(Lang::Dxbc);
    }
    if ext == "metallib" {
        // A fat Mach-O holding a library for each architecture.
        if head.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) {
            return Some(Lang::MetalLib);
        }
        // The GPU driver's runtime: a count, then names and offsets, then LLVM bitcode.
        if head.len() >= 12 && (head[4..].starts_with(b"air.") || head[4..].starts_with(b"agx.") || head[4..].starts_with(b"_Z")) {
            return Some(Lang::MetalRuntime);
        }
    }
    None
}

fn floor(s: &str, at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    let mut i = at;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Well-known parameter names, and what they mean.
fn meaning(name: &str) -> Option<&'static str> {
    Some(match name {
        "iTime" | "u_time" | "uTime" | "time" | "Time" | "u_shader_time" | "_Time" | "TIME" => "Time in seconds",
        "iResolution" | "u_resolution" | "uResolution" | "resolution" | "RENDERSIZE" | "_ScreenParams" => "Picture size in pixels",
        "iMouse" | "u_mouse" | "uMouse" | "mouse" => "Pointer position",
        "iFrame" | "u_frame" | "FRAMEINDEX" => "Frame number",
        "iTimeDelta" | "u_time_delta" | "TIMEDELTA" => "Seconds since the last frame",
        "iDate" | "DATE" => "Date and time",
        "iChannel0" | "iChannel1" | "iChannel2" | "iChannel3" => "Input picture or buffer (ShaderToy channel)",
        "u_texture" | "uTexture" | "_MainTex" | "u_image" | "image" | "inputImage" | "Texture" | "tex" | "texture0" | "src" => "The picture being drawn or filtered",
        "u_sprite_size" => "Sprite size in points",
        "modelViewMatrix" | "u_modelview" | "ModelView" => "Model-view matrix",
        "projectionMatrix" | "u_projection" | "Projection" => "Projection matrix",
        "MVPMatrix" | "u_mvp" | "uModelViewProjection" | "ViewProj" | "u_matrix" => "Model-view-projection matrix",
        "u_bass" => "Bass level (audio)",
        "u_mid" => "Mid level (audio)",
        "u_treble" => "Treble level (audio)",
        "u_beat" => "Beat pulse (audio)",
        "u_loudness" => "Loudness (audio)",
        "u_audio" => "Audio spectrum (texture)",
        "lightPosition" | "u_light" | "lightDir" | "u_lightDir" | "lightSource1" => "Light direction or position",
        "opacity" | "Opacity" | "u_alpha" | "u_opacity" => "Opacity",
        _ => return None,
    })
}

/// Convention names supplied by every host of that convention: not "missing".
fn supplied_by(convention: Option<&str>, name: &str) -> bool {
    match convention {
        Some("ShaderToy") => matches!(name, "iTime" | "iResolution" | "iMouse" | "iFrame" | "iTimeDelta" | "iDate" | "iChannelTime" | "iChannelResolution" | "iSampleRate" | "iFrameRate")
            || name.starts_with("iChannel"),
        Some("SpriteKit") => name.starts_with("u_") || name.starts_with("v_") || name == "SKDefaultShading",
        Some("ISF") => matches!(name, "TIME" | "RENDERSIZE" | "isf_FragNormCoord" | "FRAMEINDEX" | "TIMEDELTA" | "DATE" | "PASSINDEX") || name.starts_with("IMG_"),
        _ => false,
    }
}

/// Built-in words of the C-like shading languages: never "missing".
fn builtin(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "if", "else", "for", "while", "do", "return", "break", "continue", "discard", "switch", "case", "default", "struct", "const", "in", "out", "inout", "uniform", "varying",
        "attribute", "layout", "precision", "highp", "mediump", "lowp", "flat", "smooth", "noperspective", "true", "false", "void", "bool", "int", "uint", "float", "double", "half",
        "main", "define", "ifdef", "ifndef", "endif", "elif", "undef", "pragma", "version", "extension", "include", "line", "error", "defined", "core", "es", "compatibility",
        "location", "binding", "set", "std140", "std430", "local_size_x", "local_size_y", "local_size_z", "buffer", "shared", "readonly", "writeonly", "coherent", "restrict",
        "volatile", "centroid", "sample", "patch", "invariant", "precise", "static", "inline", "return", "texture", "require", "enable", "warn", "disable", "push_constant",
        "row_major", "column_major", "packed", "shared", "binding", "offset", "align", "rgba8", "rgba32f", "r32f", "rgba16f", "origin_upper_left", "pixel_center_integer",
    ];
    WORDS.contains(&word)
        || word.starts_with("gl_")
        || word.starts_with("GL_")
        || word.starts_with("vec")
        || word.starts_with("ivec")
        || word.starts_with("uvec")
        || word.starts_with("bvec")
        || word.starts_with("dvec")
        || word.starts_with("mat")
        || word.starts_with("dmat")
        || word.starts_with("sampler")
        || word.starts_with("isampler")
        || word.starts_with("usampler")
        || word.starts_with("image")
        || word.starts_with("texture")
        || word.starts_with("__")
        || GLSL_FUNCS.contains(&word)
}

/// GLSL's built-in functions.
const GLSL_FUNCS: &[&str] = &[
    "radians", "degrees", "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh", "pow", "exp", "log", "exp2", "log2", "sqrt", "inversesqrt",
    "abs", "sign", "floor", "trunc", "round", "roundEven", "ceil", "fract", "mod", "modf", "min", "max", "clamp", "mix", "step", "smoothstep", "isnan", "isinf", "fma", "length",
    "distance", "dot", "cross", "normalize", "faceforward", "reflect", "refract", "matrixCompMult", "outerProduct", "transpose", "determinant", "inverse", "lessThan",
    "lessThanEqual", "greaterThan", "greaterThanEqual", "equal", "notEqual", "any", "all", "not", "dFdx", "dFdy", "fwidth", "dFdxFine", "dFdyFine", "floatBitsToInt",
    "floatBitsToUint", "intBitsToFloat", "uintBitsToFloat", "packUnorm2x16", "unpackUnorm2x16", "packHalf2x16", "unpackHalf2x16", "bitfieldExtract", "bitCount", "findLSB",
    "findMSB", "barrier", "memoryBarrier", "groupMemoryBarrier", "atomicAdd", "atomicMin", "atomicMax", "atomicExchange", "atomicCompSwap", "imageLoad", "imageStore",
    "imageSize", "EmitVertex", "EndPrimitive", "shadow2D", "tanh", "mainImage", "emit",
];

fn push_unique(v: &mut Vec<String>, s: impl Into<String>) {
    let s = s.into();
    if !s.is_empty() && !v.contains(&s) {
        v.push(s);
    }
}

/// Compiled shader extensions (their first bytes still have to agree: see [`binary_lang`]).
pub const COMPILED_EXTS: &[&str] = &["spv", "metallib", "cso", "dxil", "dxbc", "fxc"];

/// The most of a shader's source read, and of any one file it includes.
pub const SOURCE_MAX: usize = 256 << 10;
/// The most of a compiled shader read (its header and name tables).
const COMPILED_MAX: u64 = 4 << 20;

/// Whether the name says it may be a shader, source or compiled.
pub fn maybe_shader(name: &str) -> bool {
    let ext = crate::scan::ext_of(name).to_ascii_lowercase();
    TEXT_EXTS.contains(&ext.as_str()) || COMPILED_EXTS.contains(&ext.as_str()) || crate::material::claims(name)
}

/// Whether the name alone says it's a shader (not .fs, which is also F#, and the like).
pub fn shader_by_name(name: &str) -> bool {
    let ext = crate::scan::ext_of(name).to_ascii_lowercase();
    maybe_shader(name) && !needs_proof(&ext)
}

/// Whether the name is a compiled shader's.
pub fn compiled_name(name: &str) -> bool {
    COMPILED_EXTS.contains(&crate::scan::ext_of(name).to_ascii_lowercase().as_str())
}

/// Reads files near a shader in `dir`: a relative path, no deeper than the folder two above
/// it, no absolute paths, and at most [`SOURCE_MAX`] of each. Only ever reads.
pub fn near_reader(dir: &std::path::Path) -> impl Fn(&str) -> Option<String> + '_ {
    move |rel: &str| {
        let rel = rel.trim().trim_matches(['"', '<', '>']);
        if rel.is_empty() || rel.starts_with('/') || rel.starts_with('\\') || rel.contains(':') {
            return None;
        }
        let mut path = dir.to_path_buf();
        let mut up = 0;
        for part in rel.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    up += 1;
                    if up > 2 || !path.pop() {
                        return None;
                    }
                }
                p => path.push(p),
            }
        }
        let md = std::fs::metadata(&path).ok()?;
        if !md.is_file() || md.len() as usize > SOURCE_MAX {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        String::from_utf8(bytes).ok()
    }
}

/// Read the shader file at `path`, source or compiled. `text`: its source, when the caller
/// has read it already. None when it isn't a shader.
pub fn read_file(path: &std::path::Path, text: Option<&str>) -> Option<Info> {
    use std::io::Read;
    let name = path.file_name()?.to_string_lossy().into_owned();
    if compiled_name(&name) {
        let mut buf = Vec::new();
        std::fs::File::open(path).ok()?.take(COMPILED_MAX).read_to_end(&mut buf).ok()?;
        return read_binary(&name, &buf);
    }
    if crate::material::claims(&name) {
        return material_info(path, text);
    }
    let ext = crate::scan::ext_of(&name).to_ascii_lowercase();
    if !TEXT_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let owned;
    let text = match text {
        Some(t) => t,
        None => {
            let mut buf = Vec::new();
            std::fs::File::open(path).ok()?.take(SOURCE_MAX as u64).read_to_end(&mut buf).ok()?;
            owned = String::from_utf8_lossy(&buf).into_owned();
            &owned
        }
    };
    let dir = path.parent()?;
    let near = near_reader(dir);
    read_text(&name, text, &near)
}

/// A MaterialX document or USD scene with a material Filescape can draw, read as a shader:
/// a material, its pictures as the files it includes. None for libraries and scenes without one.
pub fn material_info(path: &std::path::Path, text: Option<&str>) -> Option<Info> {
    let m = crate::material::read(path, text)?;
    let lower = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    let mut info = Info::new(if lower.ends_with(".mtlx") { Lang::MaterialX } else { Lang::Usd });
    info.stages = vec![Stage::Material];
    info.entries = vec![m.name.clone()];
    info.standalone = Standalone::Yes;
    let dir = path.parent()?;
    for (_, src) in &m.inputs {
        if let crate::material::Source::Picture { file, .. } = src
            && !info.includes.iter().any(|i| &i.name == file)
        {
            info.includes.push(Include { name: file.clone(), found: Some(dir.join(file).is_file()) });
        }
    }
    info.notes.push(format!("Surface: {}", m.model));
    if m.count > 1 {
        info.notes.push(format!("The first of {} materials is drawn: {}", m.count, m.name));
    }
    info.notes.extend(m.notes.iter().cloned());
    Some(info)
}

/// Reads files near the shader (its includes, a sibling preamble), given a path relative to
/// the shader's folder. Returns None when the file isn't there or mayn't be read.
pub type Near<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Read a shader from its text. `near` looks up included files relative to it.
pub fn read_text(name: &str, text: &str, near: Near) -> Option<Info> {
    let lang = text_lang(name, text)?;
    let text = &text[..floor(text, READ_MAX)];
    let mut info = Info::new(lang);
    info.lines = text.lines().count();
    let ext = crate::scan::ext_of(&name.to_ascii_lowercase()).to_string();
    match lang {
        Lang::OslCompiled => read_oso(&mut info, text),
        Lang::Glslfx => read_glslfx(&mut info, text),
        Lang::SceneKit => read_scenekit(&mut info, text),
        _ => {
            let code = strip_comments(text);
            read_c_like(&mut info, &ext, text, &code, near);
        }
    }
    Some(info)
}

fn read_c_like(info: &mut Info, ext: &str, raw: &str, code: &str, near: Near) {
    let lang = info.lang;
    // Version.
    if let Some(c) = version_re().captures(code) {
        let v = &c[1];
        info.version = Some(match c.get(2).map(|m| m.as_str()) {
            Some("es") => format!("ES {}.{:02}", v.parse::<u32>().unwrap_or(0) / 100, v.parse::<u32>().unwrap_or(0) % 100),
            Some(p) => format!("{v} {p}"),
            None => v.to_string(),
        });
    } else if lang == Lang::Glsl && code.contains("precision ") {
        info.version = Some("ES (no #version)".into());
    }
    // ISF: a JSON header in the first comment lists the inputs with their types and ranges.
    if lang == Lang::Glsl && raw.trim_start().starts_with("/*") && raw.contains("\"ISFVSN\"") {
        info.convention = Some("ISF");
        read_isf(info, raw);
    }
    // Includes, resolved next to the file.
    for c in include_re().captures_iter(code) {
        let Some(n) = c.get(1).or(c.get(2)).or(c.get(3)).map(|m| m.as_str().trim().to_string()) else { continue };
        let system = n.starts_with('/') || n.starts_with("metal_") || n.contains("::") || !n.contains('.');
        let found = if system { None } else { Some(near(&n).is_some()) };
        if !info.includes.iter().any(|i| i.name == n) {
            info.includes.push(Include { name: n, found });
        }
    }
    if lang == Lang::Unity || raw.contains("UnityCG.cginc") {
        info.convention = Some("Unity");
    }
    if lang == Lang::Unreal || info.includes.iter().any(|i| i.name.starts_with("/Engine/")) {
        info.convention = Some("Unreal Engine");
    }
    // Structs and functions.
    for c in struct_re().captures_iter(code) {
        push_unique(&mut info.structs, &c[1]);
    }
    for c in func_re().captures_iter(code) {
        let (ret, fname) = (&c[1], &c[2]);
        if matches!(fname, "if" | "for" | "while" | "switch" | "return") || matches!(ret, "return" | "else" | "new") {
            continue;
        }
        push_unique(&mut info.functions, fname);
    }
    match lang {
        Lang::Wgsl => read_wgsl(info, code),
        Lang::Metal => read_metal(info, code),
        Lang::Osl => read_osl(info, code),
        Lang::Mdl => read_mdl(info, code),
        Lang::CoreImage => read_cikernel(info, code),
        Lang::Godot => read_godot(info, code),
        Lang::Hlsl | Lang::Cg | Lang::Unity | Lang::Unreal | Lang::ObsEffect => read_hlsl(info, code),
        _ => read_glsl(info, ext, code, near),
    }
    info.uses_time = info.params.iter().any(|p| p.meaning == Some("Time in seconds"))
        || ["iTime", "u_time", "_Time", "TIME", "u_shader_time"].iter().any(|t| code.contains(t));
    guess_purpose(info, code);
    decide(info);
}

fn read_glsl(info: &mut Info, ext: &str, code: &str, near: Near) {
    // Stage: the extension says it best; the contents otherwise.
    let by_ext = match ext {
        "vert" | "vs" | "vsh" | "vshader" => Some(Stage::Vertex),
        "frag" | "fs" | "fsh" | "fshader" => Some(Stage::Fragment),
        "geom" | "gs" | "gsh" => Some(Stage::Geometry),
        "tesc" => Some(Stage::TessControl),
        "tese" => Some(Stage::TessEval),
        "comp" => Some(Stage::Compute),
        "task" => Some(Stage::Task),
        "mesh" => Some(Stage::Mesh),
        "rgen" | "rchit" | "rmiss" | "rahit" | "rint" | "rcall" => Some(Stage::RayTracing),
        _ => None,
    };
    let has_main = Regex::new(r"\bvoid\s+main\s*\(").unwrap().is_match(code);
    let shadertoy = code.contains("mainImage") && !has_main;
    if has_main {
        info.entries.push("main".into());
    }
    if shadertoy {
        info.entries.push("mainImage".into());
        info.convention = Some("ShaderToy");
    }
    let stage = by_ext.or_else(|| {
        if !(has_main || shadertoy) {
            None
        } else if code.contains("local_size_x") {
            Some(Stage::Compute)
        } else if code.contains("EmitVertex") {
            Some(Stage::Geometry)
        } else if code.contains("gl_Position") {
            Some(Stage::Vertex)
        } else {
            Some(Stage::Fragment)
        }
    });
    if let Some(s) = stage {
        info.stages.push(s);
        info.stage_sure = if by_ext.is_some() || shadertoy { Sure::Read } else { Sure::Guess };
    }
    if let Some(c) = Regex::new(r"local_size_x\s*=\s*(\w+)(?:\s*,\s*local_size_y\s*=\s*(\w+))?(?:\s*,\s*local_size_z\s*=\s*(\w+))?").unwrap().captures(code) {
        info.workgroup = Some(format!("{} × {} × {}", &c[1], c.get(2).map_or("1", |m| m.as_str()), c.get(3).map_or("1", |m| m.as_str())));
    }
    // Uniforms, loose or in blocks.
    let uni = Regex::new(r"(?m)^\s*(?:layout\s*\([^)]*\)\s*)?uniform\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+([^;{]+);").unwrap();
    for c in uni.captures_iter(code) {
        let ty = c[1].to_string();
        for n in c[2].split(',') {
            let n = n.trim();
            let base = n.split('[').next().unwrap_or(n).trim().to_string();
            if base.is_empty() {
                continue;
            }
            if ty.contains("sampler") || ty.starts_with("image") || ty.starts_with("texture") {
                push_unique(&mut info.textures, base);
            } else {
                info.params.push(Param { ty: ty.clone(), meaning: meaning(&base), name: n.to_string(), default: None });
            }
        }
    }
    let block = Regex::new(r"(?ms)^\s*(?:layout\s*\([^)]*\)\s*)?(uniform|buffer)\s+(\w+)\s*\{([^}]*)\}").unwrap();
    let member = Regex::new(r"(\w+)\s+([\w\[\]]+)\s*;").unwrap();
    for c in block.captures_iter(code) {
        for m in member.captures_iter(&c[3]) {
            let base = m[2].split('[').next().unwrap_or("").to_string();
            if c[1] == *"uniform" {
                info.params.push(Param { ty: m[1].to_string(), meaning: meaning(&base), name: m[2].to_string(), default: None });
            }
        }
        if c[1] == *"buffer" {
            push_unique(&mut info.inputs, format!("buffer {}", &c[2]));
        }
    }
    // Inputs and outputs at the top level.
    let io = Regex::new(r"(?m)^\s*(?:layout\s*\([^)]*\)\s*)?(?:flat\s+|smooth\s+|noperspective\s+|centroid\s+)?(in|out|varying|attribute)\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+(\w+)").unwrap();
    let vertex = info.stages.first() == Some(&Stage::Vertex);
    for c in io.captures_iter(code) {
        let s = format!("{} {}", &c[2], &c[3]);
        match &c[1] {
            "in" | "attribute" => push_unique(&mut info.inputs, s),
            "out" => push_unique(&mut info.outputs, s),
            _ if vertex => push_unique(&mut info.outputs, s),
            _ => push_unique(&mut info.inputs, s),
        }
    }
    if code.contains("gl_FragColor") {
        push_unique(&mut info.outputs, "gl_FragColor");
    }
    // Conventions.
    if info.convention.is_none() {
        let names: Vec<&str> = info.params.iter().map(|p| p.name.as_str()).collect();
        if names.contains(&"u_resolution") || names.contains(&"u_time") || code.contains("u_resolution") && code.contains("u_time") {
            info.convention = Some("glslCanvas / Book of Shaders");
        } else if matches!(ext, "fsh" | "vsh") && (code.contains("u_texture") || code.contains("v_tex_coord") || code.contains("SKDefaultShading")) {
            info.convention = Some("SpriteKit");
        }
    }
    find_missing(info, code, near);
}

/// Names the code uses that nothing declares: inputs its app supplies, or a preamble the app
/// joins on. Looked for in a sibling preamble too (`preamble.glsl`, `common.glsl`…).
fn find_missing(info: &mut Info, code: &str, near: Near) {
    if info.includes.iter().any(|i| i.found != Some(false)) && !info.includes.is_empty() {
        // Declarations may come from the includes: too uncertain to list.
        return;
    }
    let mut declared: std::collections::HashSet<String> = std::collections::HashSet::new();
    for c in define_re().captures_iter(code) {
        declared.insert(c[1].to_string());
    }
    // Every word that follows a type or a keyword is a declaration: function names, variables,
    // parameters, struct members. A loose rule, but missing names are the ones never declared.
    let decl = Regex::new(r"\b(?:[A-Za-z_]\w*)[ \t]*(?:<[^>\n;(){}]*>)?\s+([A-Za-z_]\w*)\s*(?:[=;,\[\)\(:]|$)").unwrap();
    for c in decl.captures_iter(code) {
        declared.insert(c[1].to_string());
    }
    // The later names of `float ca = cos(a), sa = sin(a);`.
    let more = Regex::new(r",\s*([A-Za-z_]\w*)\s*=[^=]").unwrap();
    for c in more.captures_iter(code) {
        declared.insert(c[1].to_string());
    }
    for s in &info.structs {
        declared.insert(s.clone());
    }
    let mut used: Vec<String> = Vec::new();
    for line in code.lines() {
        if line.trim_start().starts_with('#') {
            // Preprocessor lines: #ifdef NAME doesn't use NAME.
            continue;
        }
        for c in ident_re().captures_iter(line) {
            let w = &c[1];
            if w.len() < 2 || declared.contains(w) || builtin(w) || supplied_by(info.convention, w) || w.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                continue;
            }
            // Struct members after a dot aren't names of their own.
            let at = c.get(1).unwrap().start();
            if at > 0 && line.as_bytes()[at - 1] == b'.' {
                continue;
            }
            push_unique(&mut used, w);
        }
    }
    if used.is_empty() {
        return;
    }
    // A preamble beside the file, or in the folder above, that the app joins on.
    for cand in ["preamble.glsl", "../preamble.glsl", "common.glsl", "../common.glsl", "header.glsl", "../header.glsl", "Common.glsl"] {
        if let Some(pre) = near(cand) {
            let pre_code = strip_comments(&pre);
            if used.iter().any(|u| Regex::new(&format!(r"\b{}\b", regex::escape(u))).map(|r| r.is_match(&pre_code)).unwrap_or(false)) {
                info.found_elsewhere = Some(cand.trim_start_matches("../").to_string() + if cand.starts_with("../") { " (in the folder above)" } else { "" });
                info.preamble = Some(cand.to_string());
                // Read its uniforms as this shader's.
                let mut pre_info = Info::new(Lang::Glsl);
                read_glsl(&mut pre_info, "glsl", &pre_code, &|_| None);
                for p in pre_info.params {
                    if used.contains(&p.name.split('[').next().unwrap_or("").to_string()) && !info.params.iter().any(|q| q.name == p.name) {
                        info.params.push(p);
                    }
                }
                for t in pre_info.textures {
                    if used.contains(&t) {
                        push_unique(&mut info.textures, t);
                    }
                }
                if info.convention.is_none() && pre_code.contains("u_resolution") && pre_code.contains("u_time") {
                    info.convention = Some("glslCanvas / Book of Shaders");
                }
                let names: Vec<String> = info.params.iter().map(|p| p.name.split('[').next().unwrap_or("").to_string()).chain(info.textures.iter().cloned()).collect();
                let pre_declared = |u: &str| {
                    names.iter().any(|n| n == u) || Regex::new(&format!(r"\b\w+\s+{}\b", regex::escape(u))).map(|r| r.is_match(&pre_code)).unwrap_or(false)
                };
                used.retain(|u| !pre_declared(u));
                break;
            }
        }
    }
    used.truncate(24);
    info.missing = used;
}

fn read_isf(info: &mut Info, raw: &str) {
    let Some(end) = raw.find("*/") else { return };
    let json = &raw[raw.find("/*").map_or(0, |s| s + 2)..end];
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return };
    for i in v.get("INPUTS").and_then(|x| x.as_array()).into_iter().flatten() {
        let name = i.get("NAME").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let ty = i.get("TYPE").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if ty == "image" {
            push_unique(&mut info.textures, name);
            continue;
        }
        let default = i.get("DEFAULT").map(|d| d.to_string());
        let range = match (i.get("MIN"), i.get("MAX")) {
            (Some(a), Some(b)) => Some(format!("{a} to {b}")),
            _ => None,
        };
        let mut p = Param { ty, meaning: None, name, default };
        if let Some(r) = range {
            p.default = Some(format!("{} (range {r})", p.default.unwrap_or_default()).trim().to_string());
        }
        info.params.push(p);
    }
}

fn read_wgsl(info: &mut Info, code: &str) {
    let entry = Regex::new(r"@(vertex|fragment|compute)\s*(?:@workgroup_size\s*\(([^)]*)\)\s*)?fn\s+(\w+)").unwrap();
    for c in entry.captures_iter(code) {
        let st = match &c[1] {
            "vertex" => Stage::Vertex,
            "fragment" => Stage::Fragment,
            _ => Stage::Compute,
        };
        if !info.stages.contains(&st) {
            info.stages.push(st);
        }
        push_unique(&mut info.entries, &c[3]);
    }
    // `@compute @workgroup_size(8, 8)` may come before or after.
    if let Some(c) = Regex::new(r"@workgroup_size\s*\(([^)]*)\)").unwrap().captures(code) {
        let parts: Vec<&str> = c[1].split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        info.workgroup = Some(format!("{} × {} × {}", parts.first().unwrap_or(&"1"), parts.get(1).unwrap_or(&"1"), parts.get(2).unwrap_or(&"1")));
    }
    let var = Regex::new(r"@group\s*\(\s*(\d+)\s*\)\s*@binding\s*\(\s*(\d+)\s*\)\s*var(?:<([^>]+)>)?\s+(\w+)\s*:\s*([^;]+);").unwrap();
    for c in var.captures_iter(code) {
        let ty = c[5].trim().to_string();
        let name = c[4].to_string();
        if ty.starts_with("texture") || ty.starts_with("sampler") {
            if ty.starts_with("texture") {
                push_unique(&mut info.textures, name);
            }
        } else if c.get(3).is_some_and(|m| m.as_str().starts_with("storage")) {
            push_unique(&mut info.inputs, format!("storage {name}: {ty}"));
        } else {
            info.params.push(Param { meaning: meaning(&name), ty, name, default: None });
        }
    }
    if info.stages.is_empty() {
        info.stage_sure = Sure::Read;
    }
}

fn read_metal(info: &mut Info, code: &str) {
    let entry = Regex::new(r"(?m)\b(kernel|vertex|fragment|\[\[\s*(?:kernel|vertex|fragment|visible|mesh|object)\s*\]\])\s+[\w:<>]+\s+(\w+)\s*\(").unwrap();
    for c in entry.captures_iter(code) {
        let k = c[1].trim_matches(|ch| ch == '[' || ch == ']' || ch == ' ');
        let st = match k {
            "vertex" => Stage::Vertex,
            "fragment" => Stage::Fragment,
            "mesh" => Stage::Mesh,
            "object" => Stage::Task,
            "visible" => continue,
            _ => Stage::Compute,
        };
        if !info.stages.contains(&st) {
            info.stages.push(st);
        }
        push_unique(&mut info.entries, &c[2]);
    }
    let tex = Regex::new(r"\b(?:texture[123]d|texturecube|depth2d)\w*\s*<[^>]*>\s+(\w+)\s*\[\[\s*texture").unwrap();
    for c in tex.captures_iter(code) {
        push_unique(&mut info.textures, &c[1]);
    }
    let buf = Regex::new(r"(?:constant|device)\s+([\w:<>]+)\s*[&*]\s*(\w+)\s*\[\[\s*buffer\s*\(\s*(\d+)").unwrap();
    for c in buf.captures_iter(code) {
        info.params.push(Param { ty: c[1].to_string(), meaning: meaning(&c[2]), name: format!("{} (buffer {})", &c[2], &c[3]), default: None });
    }
}

fn read_hlsl(info: &mut Info, code: &str) {
    // Unity: #pragma vertex vert / #pragma fragment frag / #pragma kernel Main.
    let pragma = Regex::new(r"(?m)^\s*#pragma\s+(vertex|fragment|kernel|surface|geometry|hull|domain)\s+(\w+)").unwrap();
    for c in pragma.captures_iter(code) {
        let st = match &c[1] {
            "vertex" => Stage::Vertex,
            "fragment" => Stage::Fragment,
            "kernel" => Stage::Compute,
            "surface" => Stage::Surface,
            "geometry" => Stage::Geometry,
            "hull" => Stage::TessControl,
            _ => Stage::TessEval,
        };
        if !info.stages.contains(&st) {
            info.stages.push(st);
        }
        push_unique(&mut info.entries, &c[2]);
    }
    // Effects: VertexShader = compile vs_4_0 VS(); / vertex_shader = VSDefault(vert_in);
    let compile = Regex::new(r"(?i)(vertex|pixel|geometry|compute)_?shader\s*=\s*(?:compile\s+\w+\s+)?(\w+)\s*\(").unwrap();
    for c in compile.captures_iter(code) {
        let st = match c[1].to_ascii_lowercase().as_str() {
            "vertex" => Stage::Vertex,
            "pixel" => Stage::Fragment,
            "geometry" => Stage::Geometry,
            _ => Stage::Compute,
        };
        if !info.stages.contains(&st) {
            info.stages.push(st);
        }
        push_unique(&mut info.entries, &c[2]);
    }
    // Semantics on a function: `float4 PS(...) : SV_Target` is a pixel shader.
    let sem = Regex::new(r"(?m)\b\w+\s+(\w+)\s*\([^)]*\)\s*:\s*(SV_Target|SV_TARGET|COLOR\d?|SV_Position|SV_POSITION|POSITION)\b").unwrap();
    for c in sem.captures_iter(code) {
        let st = if c[2].to_ascii_uppercase().contains("POSITION") { Stage::Vertex } else { Stage::Fragment };
        if !info.stages.contains(&st) {
            info.stages.push(st);
        }
        push_unique(&mut info.entries, &c[1]);
    }
    if let Some(c) = Regex::new(r"\[numthreads\s*\(\s*([^)]*)\)\s*\]\s*\w+\s+(\w+)").unwrap().captures(code) {
        if !info.stages.contains(&Stage::Compute) {
            info.stages.push(Stage::Compute);
        }
        push_unique(&mut info.entries, &c[2]);
        info.workgroup = Some(c[1].split(',').map(str::trim).collect::<Vec<_>>().join(" × "));
    }
    if code.contains("technique") {
        let tech = Regex::new(r"\btechnique\w*\s+(\w+)").unwrap();
        let names: Vec<String> = tech.captures_iter(code).map(|c| c[1].to_string()).collect();
        if !names.is_empty() {
            info.notes.push(format!("Techniques: {}", names.join(", ")));
        }
    }
    let tex = Regex::new(r"\b(?:Texture[123]D\w*|TextureCube|texture2d|texture_2d|sampler2D|samplerCUBE|texture2D)\s*(?:<[^>]*>)?\s+(\w+)").unwrap();
    for c in tex.captures_iter(code) {
        push_unique(&mut info.textures, &c[1]);
    }
    // Globals marked uniform (OBS, Cg), and cbuffer members.
    let uni = Regex::new(r"(?m)^\s*uniform\s+(\w+)\s+(\w+)").unwrap();
    for c in uni.captures_iter(code) {
        if !c[1].to_ascii_lowercase().contains("texture") && !c[1].contains("sampler") {
            info.params.push(Param { ty: c[1].to_string(), meaning: meaning(&c[2]), name: c[2].to_string(), default: None });
        }
    }
    let cb = Regex::new(r"(?ms)\bcbuffer\s+(\w+)[^{]*\{([^}]*)\}").unwrap();
    let member = Regex::new(r"(\w+)\s+(\w+)\s*(?::[^;]*)?;").unwrap();
    for c in cb.captures_iter(code) {
        for m in member.captures_iter(&c[2]) {
            info.params.push(Param { ty: m[1].to_string(), meaning: meaning(&m[2]), name: m[2].to_string(), default: None });
        }
    }
    // Unity properties block: _Color ("Tint", Color) = (1,1,1,1)
    let prop = Regex::new(r#"(?m)^\s*(_\w+)\s*\(\s*"([^"]*)"\s*,\s*([^)]+\)?)\s*\)\s*=\s*(.+)$"#).unwrap();
    for c in prop.captures_iter(code) {
        info.params.push(Param { ty: c[3].trim().to_string(), meaning: None, name: format!("{} ({})", &c[1], &c[2]), default: Some(c[4].trim().to_string()) });
    }
    if info.lang == Lang::Unity && info.stages.is_empty() && code.contains("Shader \"") {
        info.stages.push(Stage::Material);
    }
}

fn read_osl(info: &mut Info, code: &str) {
    let head = Regex::new(r"\b(shader|surface|displacement|volume|light)\s+(\w+)\s*(?:\[\[[^\]]*\]\])?\s*\(").unwrap();
    if let Some(c) = head.captures(code) {
        let st = match &c[1] {
            "surface" => Stage::Surface,
            "displacement" => Stage::Displacement,
            "volume" => Stage::Volume,
            "light" => Stage::Light,
            // A generic shader: a texture, a camera (Blender), anything.
            _ => Stage::Other("General-purpose"),
        };
        info.stages.push(st);
        info.entries.push(c[2].to_string());
        // Parameters: between the head's ( and its matching ).
        let start = c.get(0).unwrap().end();
        let mut depth = 1;
        let mut end = start;
        for (i, ch) in code[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let param = Regex::new(r"(output\s+)?(\w+)\s+(\w+)\s*=\s*([^,\[]+(?:\([^)]*\))?)").unwrap();
        // Metadata after a parameter ([[ string help = "…", float min = 0 ]]) isn't parameters.
        let list = Regex::new(r"(?s)\[\[.*?\]\]").unwrap().replace_all(&code[start..end], "");
        for p in param.captures_iter(&list) {
            let out = p.get(1).is_some();
            let name = p[3].to_string();
            if out {
                push_unique(&mut info.outputs, format!("{} {}", &p[2], name));
            } else {
                info.params.push(Param { ty: p[2].to_string(), meaning: meaning(&name), name, default: Some(p[4].trim().to_string()) });
            }
        }
    }
}

fn read_oso(info: &mut Info, text: &str) {
    info.version = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).map(|v| format!("bytecode {v}"));
    for line in text.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some(kind @ ("shader" | "surface" | "displacement" | "volume" | "light")) => {
                info.stages.push(match kind {
                    "surface" => Stage::Surface,
                    "displacement" => Stage::Displacement,
                    "volume" => Stage::Volume,
                    "light" => Stage::Light,
                    _ => Stage::Other("General-purpose"),
                });
                if let Some(n) = w.next() {
                    info.entries.push(n.to_string());
                }
            }
            Some("param") => {
                let ty = w.next().unwrap_or("").to_string();
                let name = w.next().unwrap_or("").to_string();
                let default: Vec<&str> = w.take_while(|s| !s.starts_with('%')).collect();
                info.params.push(Param { meaning: meaning(&name), ty, name, default: (!default.is_empty()).then(|| default.join(" ")) });
            }
            Some("oparam") => {
                let ty = w.next().unwrap_or("");
                let name = w.next().unwrap_or("");
                push_unique(&mut info.outputs, format!("{ty} {name}"));
            }
            Some("code") => break,
            _ => {}
        }
    }
    info.lines = text.lines().count();
    info.standalone = Standalone::Compiled;
    info.notes.push("Compiled by oslc: parameters and defaults are listed in plain text".into());
}

fn read_mdl(info: &mut Info, code: &str) {
    if let Some(c) = Regex::new(r"(?m)^\s*mdl\s+([\d.]+)").unwrap().captures(code) {
        info.version = Some(c[1].to_string());
    }
    let imp = Regex::new(r"(?m)^\s*import\s+([^;]+);").unwrap();
    for c in imp.captures_iter(code) {
        info.includes.push(Include { name: c[1].trim().to_string(), found: None });
    }
    let mat = Regex::new(r"\bexport\s+material\s+(\w+)").unwrap();
    for c in mat.captures_iter(code) {
        push_unique(&mut info.entries, &c[1]);
    }
    if !info.entries.is_empty() {
        info.stages.push(Stage::Material);
    }
}

fn read_cikernel(info: &mut Info, code: &str) {
    let k = Regex::new(r"\bkernel\s+(?:vec4|float4)\s+(\w+)\s*\(([^)]*)\)").unwrap();
    for c in k.captures_iter(code) {
        push_unique(&mut info.entries, &c[1]);
        for arg in c[2].split(',') {
            let mut w = arg.split_whitespace().rev();
            let (Some(name), Some(ty)) = (w.next(), w.next()) else { continue };
            if ty.contains("sampler") {
                push_unique(&mut info.textures, name);
            } else {
                info.params.push(Param { ty: ty.to_string(), meaning: meaning(name), name: name.to_string(), default: None });
            }
        }
    }
    if !info.entries.is_empty() {
        info.stages.push(Stage::Kernel);
    }
    info.convention = Some("Core Image");
}

fn read_godot(info: &mut Info, code: &str) {
    if let Some(c) = Regex::new(r"\bshader_type\s+(\w+)").unwrap().captures(code) {
        info.notes.push(format!("Shader type: {}", &c[1]));
        info.stages.push(match &c[1] {
            "canvas_item" => Stage::Fragment,
            "particles" => Stage::Compute,
            _ => Stage::Material,
        });
    }
    let uni = Regex::new(r"\buniform\s+(\w+)\s+(\w+)\s*(?::\s*([^=;]+))?(?:=\s*([^;]+))?;").unwrap();
    for c in uni.captures_iter(code) {
        if c[1].starts_with("sampler") {
            push_unique(&mut info.textures, &c[2]);
        } else {
            let hint = c.get(3).map(|m| m.as_str().trim().to_string());
            let default = c.get(4).map(|m| m.as_str().trim().to_string());
            let default = match (default, hint) {
                (Some(d), Some(h)) => Some(format!("{d} ({h})")),
                (d, h) => d.or(h),
            };
            info.params.push(Param { ty: c[1].to_string(), meaning: meaning(&c[2]), name: c[2].to_string(), default });
        }
    }
    for e in ["vertex", "fragment", "light", "start", "process"] {
        if Regex::new(&format!(r"\bvoid\s+{e}\s*\(\s*\)")).unwrap().is_match(code) {
            info.entries.push(e.to_string());
        }
    }
    info.convention = Some("Godot");
}

fn read_glslfx(info: &mut Info, text: &str) {
    info.version = text.lines().next().and_then(|l| l.split_whitespace().nth(2)).map(str::to_string);
    let sec = Regex::new(r"(?m)^--\s*glsl\s+([\w.]+)").unwrap();
    let names: Vec<String> = sec.captures_iter(text).map(|c| c[1].to_string()).collect();
    if !names.is_empty() {
        info.notes.push(format!("GLSL sections: {}", names.join(", ")));
        info.functions = names;
    }
    let imp = Regex::new(r#"(?m)^#import\s+(\S+)"#).unwrap();
    for c in imp.captures_iter(text) {
        info.includes.push(Include { name: c[1].to_string(), found: None });
    }
    info.lines = text.lines().count();
    info.standalone = Standalone::EngineOnly;
    info.notes.push("Hydra stitches these sections into full shaders when it renders".into());
}

fn read_scenekit(info: &mut Info, text: &str) {
    info.lines = text.lines().count();
    let set = Regex::new(r"(_surface|_geometry|_output|_lightingContribution)\.(\w+)\s*[\*+\-]?=").unwrap();
    let mut props = Vec::new();
    for c in set.captures_iter(text) {
        push_unique(&mut props, format!("{}.{}", &c[1], &c[2]));
    }
    info.stages.push(if text.contains("_geometry.") { Stage::Vertex } else { Stage::Surface });
    info.stage_sure = Sure::Guess;
    if !props.is_empty() {
        info.notes.push(format!("Sets {}", props.join(", ")));
    }
    for c in Regex::new(r"(?m)^\s*(?:uniform\s+)?(float[234]?|bool|int)\s+(\w+)\s*=?[^;]*;").unwrap().captures_iter(text) {
        if text.contains("#pragma arguments") {
            info.params.push(Param { ty: c[1].to_string(), meaning: meaning(&c[2]), name: c[2].to_string(), default: None });
        }
    }
    info.convention = Some("SceneKit");
    info.standalone = Standalone::EngineOnly;
}

/// What the shader probably does, from the names and patterns in it. Always a guess.
fn guess_purpose(info: &mut Info, code: &str) {
    let lower = code.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let mut p = Vec::new();
    if has(&["raymarch", "ray_march", "sphere_trac", "spheretrac", "sdf", "map(p", "map( p"]) || (lower.contains("for") && lower.contains("march")) {
        p.push("Raymarching");
    }
    if has(&["mandelbrot", "julia", "fractal"]) {
        p.push("Fractal");
    }
    if has(&["noise", "fbm", "perlin", "simplex", "voronoi", "worley"]) {
        p.push("Noise or procedural pattern");
    }
    if has(&["blur", "gaussian", "bokeh"]) {
        p.push("Blur");
    }
    if has(&["tonemap", "aces", "reinhard", "exposure", "gamma", "saturation", "luma", "luminance", "hue", "lut", "srgb"]) {
        p.push("Colour adjustment");
    }
    if has(&["specular", "diffuse", "lambert", "phong", "brdf", "ggx", "fresnel", "normalize(n", "light"]) {
        p.push("Lighting");
    }
    if has(&["particle"]) {
        p.push("Particles");
    }
    if has(&["displace", "heightmap", "height_map"]) || info.stages.contains(&Stage::Displacement) {
        p.push("Displacement");
    }
    if has(&["shadow"]) {
        p.push("Shadows");
    }
    if has(&["bloom", "vignette", "chromatic", "scanline", "film grain", "grain", "glitch"]) {
        p.push("Post-processing effect");
    }
    if has(&["spectrum", "u_bass", "u_audio", "fft"]) {
        p.push("Audio-reactive");
    }
    if info.stages == [Stage::Fragment] && info.textures.is_empty() && p.is_empty() && (lower.contains("sin(") || lower.contains("cos(")) {
        p.push("Procedural pattern");
    }
    if info.stages == [Stage::Fragment] && info.textures.len() == 1 && info.params.is_empty() && p.is_empty() {
        p.push("Draws a texture");
    }
    p.truncate(4);
    info.purposes = p;
}

/// Whether it could run on its own (a reading of the code, not a compile).
fn decide(info: &mut Info) {
    if matches!(info.standalone, Standalone::Compiled | Standalone::EngineOnly) {
        return;
    }
    let missing_includes = info.includes.iter().any(|i| i.found == Some(false));
    let engine = matches!(info.lang, Lang::Unity | Lang::Unreal | Lang::Godot | Lang::Mdl | Lang::Osl) || matches!(info.convention, Some("SpriteKit") | Some("Unity") | Some("Unreal Engine"));
    let has_entry = !info.entries.is_empty();
    info.standalone = if !has_entry && info.stages.is_empty() {
        Standalone::Library
    } else if info.stages.iter().any(|s| matches!(s, Stage::Compute | Stage::Task | Stage::RayTracing)) && !info.stages.contains(&Stage::Fragment) {
        Standalone::NoPicture
    } else if engine || matches!(info.lang, Lang::Hlsl | Lang::ObsEffect | Lang::Cg) && info.stages.len() > 1 {
        Standalone::EngineOnly
    } else if missing_includes || (!info.missing.is_empty() && info.found_elsewhere.is_none()) {
        Standalone::NeedsApp
    } else if info.stages.iter().any(|s| matches!(s, Stage::Vertex | Stage::Geometry | Stage::TessControl | Stage::TessEval | Stage::Mesh | Stage::Surface | Stage::Displacement)) {
        Standalone::NeedsGeometry
    } else if !info.textures.is_empty() {
        Standalone::NeedsTextures(info.textures.len())
    } else {
        // Inputs with no well-known meaning (or audio and matrices) would need values made up.
        let unknown = info.params.iter().filter(|p| p.meaning.is_none_or(|m| m.contains("(audio)") || m.contains("matrix"))).count();
        if unknown == 0 { Standalone::Yes } else { Standalone::WithReferenceInputs(unknown) }
    };
}

// ---- Compiled shaders: read from their headers only. ----

/// Read a compiled shader's header. `bytes` is the start of the file (up to a few MB).
pub fn read_binary(name: &str, bytes: &[u8]) -> Option<Info> {
    let lang = binary_lang(name, bytes)?;
    let mut info = Info::new(lang);
    info.standalone = Standalone::Compiled;
    match lang {
        Lang::SpirV => read_spirv(&mut info, bytes),
        Lang::MetalLib => read_metallib(&mut info, bytes),
        Lang::MetalRuntime => read_metal_runtime(&mut info, bytes),
        Lang::Dxbc => read_dxbc(&mut info, bytes),
        _ => {}
    }
    Some(info)
}

fn u32_at(b: &[u8], at: usize, big: bool) -> Option<u32> {
    let s: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(if big { u32::from_be_bytes(s) } else { u32::from_le_bytes(s) })
}

fn read_spirv(info: &mut Info, b: &[u8]) {
    let big = b[0] == 0x07;
    let word = |i: usize| u32_at(b, i * 4, big);
    if let Some(v) = word(1) {
        info.version = Some(format!("{}.{}", (v >> 16) & 0xff, (v >> 8) & 0xff));
    }
    if let Some(g) = word(2) {
        let tool = match g >> 16 {
            8 => "Khronos glslang",
            6 => "LLVM SPIR-V translator",
            13 => "Google shaderc / glslang",
            14 => "Google spiregg (DXC)",
            17 => "Khronos SPIR-V tools assembler",
            28 => "naga",
            _ => "",
        };
        if !tool.is_empty() {
            info.notes.push(format!("Made by {tool}"));
        }
    }
    let total = b.len() / 4;
    let mut i = 5;
    let mut steps = 0;
    while i < total && steps < 200_000 {
        steps += 1;
        let Some(w) = word(i) else { break };
        let (count, op) = ((w >> 16) as usize, w & 0xffff);
        if count == 0 {
            break;
        }
        match op {
            // OpEntryPoint: execution model, function id, name (a string), interface ids.
            15 if count >= 4 => {
                let model = word(i + 1).unwrap_or(99);
                let st = match model {
                    0 => Stage::Vertex,
                    1 => Stage::TessControl,
                    2 => Stage::TessEval,
                    3 => Stage::Geometry,
                    4 => Stage::Fragment,
                    5 | 6 => Stage::Compute,
                    5267 | 5364 => Stage::Task,
                    5268 | 5365 => Stage::Mesh,
                    5313..=5318 => Stage::RayTracing,
                    _ => Stage::Other("Other"),
                };
                if !info.stages.contains(&st) {
                    info.stages.push(st);
                }
                let start = (i + 3) * 4;
                let end = ((i + count) * 4).min(b.len());
                if start < end {
                    let raw = &b[start..end];
                    let name: String = raw.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
                    push_unique(&mut info.entries, name);
                }
            }
            // OpExecutionMode LocalSize.
            16 if count >= 6 && word(i + 2) == Some(17) => {
                info.workgroup = Some(format!("{} × {} × {}", word(i + 3).unwrap_or(1), word(i + 4).unwrap_or(1), word(i + 5).unwrap_or(1)));
            }
            // OpSource: the language it was written in.
            3 if count >= 3 => {
                let src = match word(i + 1).unwrap_or(0) {
                    1 => "ESSL",
                    2 => "GLSL",
                    3 => "OpenCL C",
                    4 => "OpenCL C++",
                    5 => "HLSL",
                    6 => "C++ for OpenCL",
                    7 => "SYCL",
                    10 => "WGSL",
                    11 => "Slang",
                    _ => "",
                };
                if !src.is_empty() {
                    info.notes.push(format!("Compiled from {src} {}", word(i + 2).unwrap_or(0)));
                }
            }
            // OpDecorate DescriptorSet/Binding: count the bindings.
            _ => {}
        }
        i += count;
    }
    info.notes.push("Never run: entry points and stages are read from the module's header".into());
}

/// Metal library function types, as Apple's tools number them (from reading the format; Apple
/// doesn't document it).
fn metal_fn_type(t: u8) -> &'static str {
    match t {
        0 => "vertex",
        1 => "fragment",
        2 => "kernel",
        3 => "function",
        4 => "visible",
        5 => "extern",
        6 => "intersection",
        7 => "mesh",
        8 => "object",
        _ => "other",
    }
}

fn read_metallib(info: &mut Info, b: &[u8]) {
    // In a fat file, the first library inside.
    let Some(at) = b.windows(4).position(|w| w == b"MTLB") else { return };
    let lib = &b[at..];
    if lib.len() > 10 {
        let platform = u16::from_le_bytes([lib[4], lib[5]]);
        let (maj, min) = (u16::from_le_bytes([lib[6], lib[7]]), u16::from_le_bytes([lib[8], lib[9]]));
        info.version = Some(format!("{maj}.{min}"));
        let os = match platform & 0x7f {
            0x01 => "macOS",
            0x02 => "iOS",
            0x03 => "tvOS",
            0x04 => "watchOS",
            0x05 => "bridgeOS",
            0x06 => "Mac Catalyst",
            0x07 => "iOS Simulator",
            0x08 => "tvOS Simulator",
            0x09 => "watchOS Simulator",
            0x0b => "visionOS",
            0x0c => "visionOS Simulator",
            _ => "",
        };
        if !os.is_empty() {
            info.notes.push(format!("For {os}"));
        }
    }
    if b.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) {
        let n = u32_at(b, 4, true).unwrap_or(0);
        info.notes.push(format!("Holds libraries for {n} GPU architecture{}", plural(n as usize)));
    }
    // The function list: NAME (u16 length) name\0, then TYPE (u16 1) and a byte.
    let mut i = 0;
    let mut kinds: std::collections::BTreeMap<&'static str, usize> = Default::default();
    while let Some(off) = lib[i..].windows(4).position(|w| w == b"NAME") {
        let p = i + off + 4;
        let Some(len) = lib.get(p..p + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize) else { break };
        let Some(raw) = lib.get(p + 2..p + 2 + len) else { break };
        let name: String = raw.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
        let rest = p + 2 + len;
        let ty = lib.get(rest..rest + 7).filter(|t| t.starts_with(b"TYPE")).map(|t| t[6]);
        if let Some(t) = ty {
            *kinds.entry(metal_fn_type(t)).or_default() += 1;
            let st = match t {
                0 => Some(Stage::Vertex),
                1 => Some(Stage::Fragment),
                2 => Some(Stage::Compute),
                6 => Some(Stage::RayTracing),
                7 => Some(Stage::Mesh),
                8 => Some(Stage::Task),
                _ => None,
            };
            if let Some(st) = st
                && !info.stages.contains(&st)
            {
                info.stages.push(st);
            }
        }
        if info.functions.len() < 2000 {
            push_unique(&mut info.functions, name);
        }
        i = rest;
        if info.functions.len() >= 2000 {
            break;
        }
    }
    info.entries = info.functions.iter().take(0).cloned().collect();
    if !kinds.is_empty() {
        info.notes.push(format!("Function kinds: {}", kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")));
    }
    info.stage_sure = Sure::Guess;
    info.notes.push("Function types are read from the library's header; Apple doesn't document it, so they may be wrong".into());
}

fn read_metal_runtime(info: &mut Info, b: &[u8]) {
    let n = u32_at(b, 0, false).unwrap_or(0) as usize;
    let mut i = 4;
    for _ in 0..n.min(4000) {
        let Some(end) = b[i..].iter().position(|&c| c == 0) else { break };
        push_unique(&mut info.functions, String::from_utf8_lossy(&b[i..i + end]).into_owned());
        i += end + 1 + 4;
        if i >= b.len() {
            break;
        }
    }
    info.notes.push("Part of the GPU driver: functions the Metal compiler links into apps' shaders".into());
}

fn read_dxbc(info: &mut Info, b: &[u8]) {
    let count = u32_at(b, 28, false).unwrap_or(0).min(64) as usize;
    let mut chunks = Vec::new();
    for k in 0..count {
        let Some(off) = u32_at(b, 32 + k * 4, false) else { break };
        let off = off as usize;
        let Some(tag) = b.get(off..off + 4) else { continue };
        let tag = String::from_utf8_lossy(tag).into_owned();
        // The program's version token: type in the top half, then major and minor.
        if matches!(tag.as_str(), "SHDR" | "SHEX" | "DXIL") {
            if let Some(v) = u32_at(b, off + 8, false) {
                let st = match v >> 16 {
                    0 => Stage::Fragment,
                    1 => Stage::Vertex,
                    2 => Stage::Geometry,
                    3 => Stage::TessControl,
                    4 => Stage::TessEval,
                    5 => Stage::Compute,
                    13 => Stage::Mesh,
                    14 => Stage::Task,
                    _ => Stage::Other("Other"),
                };
                if !info.stages.contains(&st) {
                    info.stages.push(st);
                }
                info.version = Some(format!("Shader Model {}.{}{}", (v >> 4) & 0xf, v & 0xf, if tag == "DXIL" { " (DXIL)" } else { "" }));
            }
        }
        chunks.push(tag);
    }
    if !chunks.is_empty() {
        info.notes.push(format!("Parts: {}", chunks.join(", ")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn shadertoy_fragment_is_self_contained() {
        let src = "// plasma\nvoid mainImage(out vec4 fragColor, in vec2 fragCoord) {\n  vec2 uv = fragCoord / iResolution.xy;\n  float v = sin(uv.x * 10.0 + iTime) + noise(uv);\n  fragColor = vec4(v, uv, 1.0);\n}\nfloat noise(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }\n";
        let i = read_text("plasma.glsl", src, &none).unwrap();
        assert_eq!(i.lang, Lang::Glsl);
        assert_eq!(i.convention, Some("ShaderToy"));
        assert_eq!(i.stages, [Stage::Fragment]);
        assert_eq!(i.entries, ["mainImage"]);
        assert!(i.uses_time);
        assert!(i.missing.is_empty(), "{:?}", i.missing);
        assert_eq!(i.standalone, Standalone::Yes);
        assert!(i.purposes.contains(&"Noise or procedural pattern"));
        assert_eq!(i.badge(), "GLSL · Fragment");
    }

    #[test]
    fn glsl_canvas_with_a_sibling_preamble() {
        // Like Rich's visualisers: no declarations in the file; the app joins on ../preamble.glsl.
        let pre = "#version 330 core\nuniform vec2 u_resolution;\nuniform float u_time;\nuniform float u_bass;\nuniform sampler2D u_noise;\nout vec4 fragColor;\n";
        let src = "void main() {\n  vec2 uv = gl_FragCoord.xy / u_resolution.xy;\n  fragColor = vec4(uv, sin(u_time) * u_bass, 1.0);\n}\n";
        let near = |p: &str| (p == "../preamble.glsl").then(|| pre.to_string());
        let i = read_text("retro_plasma.frag", src, &near).unwrap();
        assert_eq!(i.stages, [Stage::Fragment]);
        assert_eq!(i.stage_sure, Sure::Read);
        assert_eq!(i.found_elsewhere.as_deref(), Some("preamble.glsl (in the folder above)"));
        assert!(i.missing.is_empty(), "{:?}", i.missing);
        assert_eq!(i.convention, Some("glslCanvas / Book of Shaders"));
        let names: Vec<&str> = i.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["u_resolution", "u_time", "u_bass"]);
        assert_eq!(i.params[2].meaning, Some("Bass level (audio)"));
        // u_bass needs a reference value.
        assert_eq!(i.standalone, Standalone::WithReferenceInputs(1));
        // Without the preamble the names are missing.
        let alone = read_text("retro_plasma.frag", src, &none).unwrap();
        assert!(alone.missing.contains(&"u_resolution".to_string()) && alone.missing.contains(&"u_bass".to_string()), "{:?}", alone.missing);
        assert_eq!(alone.standalone, Standalone::NeedsApp);
    }

    #[test]
    fn legacy_glsl_vertex_and_texture_filters() {
        let vert = "uniform mat4 MVPMatrix;\nattribute vec4 Position;\nattribute vec2 TexCoord;\nvarying vec2 v_uv;\nvoid main() { v_uv = TexCoord; gl_Position = MVPMatrix * Position; }\n";
        let i = read_text("TSDGLShaderDefault.vert", vert, &none).unwrap();
        assert_eq!(i.stages, [Stage::Vertex]);
        assert_eq!(i.inputs, ["vec4 Position", "vec2 TexCoord"]);
        assert_eq!(i.outputs, ["vec2 v_uv"]);
        assert_eq!(i.params[0].meaning, Some("Model-view-projection matrix"));
        assert_eq!(i.standalone, Standalone::NeedsGeometry);
        let frag = "precision mediump float;\nuniform sampler2D Texture;\nvarying vec2 v_uv;\nvoid main() { gl_FragColor = texture2D(Texture, v_uv); }\n";
        let f = read_text("TSDGLShaderDefaultTexture.frag", frag, &none).unwrap();
        assert_eq!(f.version.as_deref(), Some("ES (no #version)"));
        assert_eq!(f.textures, ["Texture"]);
        assert_eq!(f.standalone, Standalone::NeedsTextures(1));
        assert_eq!(f.purposes, ["Draws a texture"]);
    }

    #[test]
    fn app_injected_defines_are_missing() {
        let src = "#version 120\nuniform sampler2D Texture;\nvarying vec2 uv;\nvoid main() { vec4 c = vec4(0.0); for (int i = 0; i < SAMPLE_COUNT; i++) c += texture2D(Texture, uv); gl_FragColor = c / float(SAMPLE_COUNT); }\n";
        let i = read_text("Blur.frag", src, &none).unwrap();
        assert_eq!(i.missing, ["SAMPLE_COUNT"]);
        assert_eq!(i.standalone, Standalone::NeedsApp);
    }

    #[test]
    fn libraries_and_includes() {
        let lib = "#include \"lib/mx_closure_type.glsl\"\n\nvoid mx_add_edf(ClosureData closureData, EDF in1, EDF in2, out EDF result)\n{\n    result = in1 + in2;\n}\n";
        let i = read_text("mx_add_edf.glsl", lib, &none).unwrap();
        assert_eq!(i.standalone, Standalone::Library);
        assert_eq!(i.includes, [Include { name: "lib/mx_closure_type.glsl".into(), found: Some(false) }]);
        assert_eq!(i.functions, ["mx_add_edf"]);
        assert!(i.stages.is_empty());
        assert_eq!(i.badge(), "GLSL · Library");
        let blender = "#pragma BLENDER_REQUIRE(gpu_shader_math_base_lib.glsl)\nfloat f(float x) { return x; }\n";
        let near = |p: &str| (p == "gpu_shader_math_base_lib.glsl").then(String::new);
        let b = read_text("gpu_lib.glsl", blender, &near).unwrap();
        assert_eq!(b.includes[0].found, Some(true));
    }

    #[test]
    fn compute_shaders_have_no_picture() {
        let src = "#version 450\nlayout(local_size_x = 64, local_size_y = 1) in;\nlayout(binding = 0) buffer A { float a[]; };\nvoid main() { a[gl_GlobalInvocationID.x] *= 2.0; }\n";
        let i = read_text("mul.comp", src, &none).unwrap();
        assert_eq!(i.version.as_deref(), Some("450"));
        assert_eq!(i.stages, [Stage::Compute]);
        assert_eq!(i.workgroup.as_deref(), Some("64 × 1 × 1"));
        assert_eq!(i.inputs, ["buffer A"]);
        assert_eq!(i.standalone, Standalone::NoPicture);
    }

    #[test]
    fn wgsl_entries_and_bindings() {
        let src = "struct U { time: f32 };\n@group(0) @binding(0) var<uniform> u: U;\n@group(0) @binding(1) var tex: texture_2d<f32>;\n@group(0) @binding(2) var samp: sampler;\n@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }\n@fragment fn fs() -> @location(0) vec4<f32> { return textureSample(tex, samp, vec2<f32>(0.5)); }\n@compute @workgroup_size(8, 8) fn cs() {}\n";
        let i = read_text("shader.wgsl", src, &none).unwrap();
        assert_eq!(i.stages, [Stage::Vertex, Stage::Fragment, Stage::Compute]);
        assert_eq!(i.entries, ["vs", "fs", "cs"]);
        assert_eq!(i.textures, ["tex"]);
        assert_eq!(i.params[0].name, "u");
        assert_eq!(i.workgroup.as_deref(), Some("8 × 8 × 1"));
        assert_eq!(i.structs, ["U"]);
    }

    #[test]
    fn metal_hlsl_osl_and_friends() {
        let metal = "#include <metal_stdlib>\nusing namespace metal;\nkernel void blur(texture2d<float, access::read> inTex [[texture(0)]], device float* out [[buffer(1)]], uint2 gid [[thread_position_in_grid]]) {}\nfragment float4 shade(VertexOut in [[stage_in]]) { return float4(1); }\n";
        let m = read_text("Shaders.metal", metal, &none).unwrap();
        assert_eq!(m.lang, Lang::Metal);
        assert_eq!(m.entries, ["blur", "shade"]);
        assert_eq!(m.stages, [Stage::Compute, Stage::Fragment]);
        assert_eq!(m.textures, ["inTex"]);
        assert_eq!(m.includes[0].found, None, "system includes aren't looked for");
        let snippet = "_surface.diffuse = pow(float4(0.733, 0.753, 0.761, 1.0), 2.3);\n_surface.emission = float4(0.0);\n";
        let s = read_text("color1_surface.metal", snippet, &none).unwrap();
        assert_eq!(s.lang, Lang::SceneKit);
        assert_eq!(s.standalone, Standalone::EngineOnly);
        assert!(s.notes[0].contains("_surface.diffuse"));
        let hlsl = "cbuffer Params : register(b0) { float4 Tint; float Strength; };\nTexture2D Image : register(t0);\nSamplerState S;\nfloat4 PS(float2 uv : TEXCOORD0) : SV_Target { return Image.Sample(S, uv) * Tint; }\n";
        let h = read_text("tint.hlsl", hlsl, &none).unwrap();
        assert_eq!(h.stages, [Stage::Fragment]);
        assert_eq!(h.entries, ["PS"]);
        assert_eq!(h.textures, ["Image"]);
        assert_eq!(h.params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Tint", "Strength"]);
        let obs = "uniform float4x4 ViewProj;\nuniform texture2d image;\nfloat4 PSDraw(VertData v_in) : TARGET { return image.Sample(def_sampler, v_in.uv); }\ntechnique Draw { pass { vertex_shader = VSDefault(v_in); pixel_shader = PSDraw(v_in); } }\n";
        let o = read_text("color.effect", obs, &none).unwrap();
        assert_eq!(o.lang, Lang::ObsEffect);
        assert_eq!(o.stages, [Stage::Vertex, Stage::Fragment]);
        assert_eq!(o.notes, ["Techniques: Draw"]);
        let osl = "#include \"stdcycles.h\"\nshader node_invert(float Fac = 1.0, color ColorIn = 0.8, output color ColorOut = 0.8) { ColorOut = mix(ColorIn, color(1.0) - ColorIn, Fac); }\n";
        let near = |p: &str| (p == "stdcycles.h").then(String::new);
        let l = read_text("node_invert.osl", osl, &near).unwrap();
        assert_eq!(l.entries, ["node_invert"]);
        assert_eq!(l.params.len(), 2);
        assert_eq!(l.params[0].default.as_deref(), Some("1.0"));
        assert_eq!(l.outputs, ["color ColorOut"]);
        let oso = "OpenShadingLanguage 1.00\n# Compiled by oslc 1.14\nshader node_invert\nparam\tfloat\tFac\t1\t\t%read{0,0} %write{2147483647,-1}\nparam\tcolor\tColorIn\t0.8 0.8 0.8\t\t%read{1,1}\noparam\tcolor\tColorOut\t0.8 0.8 0.8\ncode ___main___\n";
        let c = read_text("node_invert.oso", oso, &none).unwrap();
        assert_eq!(c.lang, Lang::OslCompiled);
        assert_eq!(c.params[1].default.as_deref(), Some("0.8 0.8 0.8"));
        assert_eq!(c.outputs, ["color ColorOut"]);
        let ci = "kernel vec4 curveDisplacement(sampler src, vec4 extent, float padding) { return sample(src, samplerCoord(src)); }\n";
        let k = read_text("TSD.cikernel", ci, &none).unwrap();
        assert_eq!(k.textures, ["src"]);
        assert_eq!(k.stages, [Stage::Kernel]);
    }

    #[test]
    fn names_that_arent_shaders() {
        // Blender's studio lights (.sl), a Siri speech model (.mdl), F# (.fs).
        assert!(read_text("studio.sl", "version 1\nlight_ambient.x 0.0\n", &none).is_none());
        assert!(read_text("final.mdl", "<TransitionModel>\n<Topology>\n", &none).is_none());
        assert!(read_text("Program.fs", "open System\n[<EntryPoint>]\nlet main argv = printfn \"hi\"; 0\n", &none).is_none());
        assert!(read_text("pbrlib.mdl", "mdl 1.6;\nimport ::df::*;\nexport material m() = material();\n", &none).is_some());
        assert!(read_text("notes.txt", "void main() {}", &none).is_none());
    }

    #[test]
    fn compiled_headers() {
        // A tiny SPIR-V module: header, OpSource GLSL 450, OpEntryPoint Fragment "main".
        let mut w: Vec<u32> = vec![0x0723_0203, 0x0001_0300, 8 << 16, 10, 0];
        w.extend([3 << 16 | 3, 2, 450]);
        w.extend([5 << 16 | 15, 4, 1, u32::from_le_bytes(*b"main"), 0]);
        let bytes: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
        let i = read_binary("frag.spv", &bytes).unwrap();
        assert_eq!(i.lang, Lang::SpirV);
        assert_eq!(i.version.as_deref(), Some("1.3"));
        assert_eq!(i.stages, [Stage::Fragment]);
        assert_eq!(i.entries, ["main"]);
        assert!(i.notes.iter().any(|n| n == "Compiled from GLSL 450"));
        assert_eq!(i.standalone, Standalone::Compiled);
        // A Metal library's function list.
        let mut lib = b"MTLB\x01\x80\x02\x00\x07\x00".to_vec();
        lib.extend(b"....NAME\x05\x00blur\x00TYPE\x01\x00\x02....NAME\x03\x00vs\x00TYPE\x01\x00\x00");
        let m = read_binary("default.metallib", &lib).unwrap();
        assert_eq!(m.functions, ["blur", "vs"]);
        assert_eq!(m.stages, [Stage::Compute, Stage::Vertex]);
        assert_eq!(m.version.as_deref(), Some("2.7"));
        assert!(m.notes.iter().any(|n| n == "For macOS"));
        // A driver runtime: a count, then names and offsets.
        let rt = b"\x02\x00\x00\x00air.sin.f16\x00\x10\x00\x00\x00air.cos.f16\x00\x20\x00\x00\x00BC\xc0\xde".to_vec();
        let r = read_binary("runtime.metallib", &rt).unwrap();
        assert_eq!(r.lang, Lang::MetalRuntime);
        assert_eq!(r.functions, ["air.sin.f16", "air.cos.f16"]);
        // DXBC with one SHEX chunk for a pixel shader, Shader Model 5.0.
        let mut dx = b"DXBC".to_vec();
        dx.extend([0u8; 16]);
        dx.extend(1u32.to_le_bytes());
        dx.extend(48u32.to_le_bytes());
        dx.extend(1u32.to_le_bytes());
        dx.extend(36u32.to_le_bytes());
        dx.extend(b"SHEX");
        dx.extend(8u32.to_le_bytes());
        dx.extend(0x0000_0050u32.to_le_bytes());
        let d = read_binary("ps.cso", &dx).unwrap();
        assert_eq!(d.stages, [Stage::Fragment]);
        assert_eq!(d.version.as_deref(), Some("Shader Model 5.0"));
        assert!(read_binary("x.bin", b"hello world, not a shader").is_none());
    }

    #[test]
    fn files_on_disk_and_the_overview() {
        let root = std::env::temp_dir().join(format!("fs-shader-{}", std::process::id()));
        let vis = root.join("assets/visualizers");
        std::fs::create_dir_all(&vis).unwrap();
        std::fs::write(root.join("assets/preamble.glsl"), "#version 330 core\nuniform vec2 u_resolution;\nuniform float u_time;\nout vec4 fragColor;\n").unwrap();
        std::fs::write(root.join("secret.txt"), "not a shader").unwrap();
        let frag = vis.join("plasma.frag");
        std::fs::write(&frag, "void main() { vec2 uv = gl_FragCoord.xy / u_resolution; fragColor = vec4(uv, sin(u_time), 1.0); }\n").unwrap();
        let i = read_file(&frag, None).unwrap();
        assert_eq!(i.found_elsewhere.as_deref(), Some("preamble.glsl (in the folder above)"));
        assert!(i.uses_time);
        let md = i.markdown();
        assert!(md.starts_with("## GLSL"), "{md}");
        assert!(md.contains("Read from the text only"));
        let blocks = crate::help::doc::parse(&md);
        assert!(matches!(blocks.first(), Some(crate::help::doc::Block::Heading { level: 2, .. })));
        // Includes are looked for near the shader only.
        let near = near_reader(&vis);
        assert!(near("../preamble.glsl").is_some());
        assert!(near("../../secret.txt").is_some(), "two folders up is allowed");
        assert!(near("../../../etc/passwd").is_none());
        assert!(near("/etc/passwd").is_none());
        assert!(near("C:\\Windows\\win.ini").is_none());
        // A compiled shader by its header; a file that only has the name isn't one.
        let spv = root.join("blur.spv");
        let mut words: Vec<u8> = Vec::new();
        for w in [0x0723_0203u32, 0x0001_0500, 0, 10, 0] {
            words.extend_from_slice(&w.to_le_bytes());
        }
        std::fs::write(&spv, &words).unwrap();
        let c = read_file(&spv, None).unwrap();
        assert_eq!(c.lang, Lang::SpirV);
        assert!(c.markdown().contains("never runs compiled shaders"));
        std::fs::write(root.join("fake.metallib"), b"hello").unwrap();
        assert!(read_file(&root.join("fake.metallib"), None).is_none());
        assert!(shader_by_name("a.frag") && !shader_by_name("Program.fs") && shader_by_name("x.metallib"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Reads every shader under $SHADER_CORPUS and prints what it found:
    /// `SHADER_CORPUS=~/some/folder cargo test --bin filescape real_shaders -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_shaders() {
        let Some(root) = std::env::var_os("SHADER_CORPUS") else { return };
        let mut stack = vec![std::path::PathBuf::from(root)];
        let (mut seen, mut read) = (0, 0);
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.file_name().is_some_and(|n| maybe_shader(&n.to_string_lossy())) {
                    seen += 1;
                    match read_file(&p, None) {
                        Some(i) => {
                            read += 1;
                            println!("{:<28} {:<60} {} {:?}", i.badge(), p.file_name().unwrap().to_string_lossy(), i.standalone.describe(), i.missing);
                        }
                        None => println!("{:<28} {}", "(not a shader)", p.display()),
                    }
                }
            }
        }
        println!("{read} of {seen} read as shaders");
    }

    #[test]
    fn garbage_never_panics() {
        for s in ["", "{", "void main(", "uniform", "#include \"", "/* unterminated", "kernel void", "shader x(", "@fragment fn", "\0\0\0"] {
            for n in ["a.frag", "a.wgsl", "a.metal", "a.osl", "a.hlsl", "a.glsl", "a.effect", "a.shader"] {
                let _ = read_text(n, s, &none);
            }
        }
        for b in [&b"MTLB"[..], b"DXBC\0\0\0", &[0x03, 0x02, 0x23, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff], b"MTLBNAME\xff\xff"] {
            let _ = read_binary("x.metallib", b);
            let _ = read_binary("x.spv", b);
        }
    }
}
