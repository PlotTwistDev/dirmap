//! Swift modules: a `.swiftmodule` folder (one compiled module per architecture, with its
//! textual interface and docs beside it), a single compiled `.swiftmodule` file, or a loose
//! `.swiftinterface`.
//!
//! The summary comes from what the files say about themselves: the compiled modules' headers
//! (an LLVM bitstream: the compiler that wrote them, the target they were built for, the SDK and
//! the interface they were built from) and the interface's header comments (`swift-module-flags`).
//! The API outline is read from the `.swiftinterface`, which is Swift source: declarations are
//! found by a small scanner that follows braces, strings, comments and `#if` blocks (taking the
//! first branch, as a recent compiler would), and skips function bodies. Nothing is compiled or
//! run, and nothing beyond the files is read, except an interface in the SDK a prebuilt module
//! names (see [`sdk_interface`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Interfaces larger than this aren't read (SwiftUI's is about 2 MB).
const INTERFACE_MAX: u64 = 48 << 20;
/// Compiled modules: only their first bytes are read, where the header is.
const HEADER_READ: usize = 1 << 20;
/// The raw interface shown as text: the first this many bytes.
pub const RAW_MAX: usize = 256 << 10;

/// A folder or file this module previews.
pub fn claims(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else { return false };
    name.ends_with(".swiftmodule") || (name.ends_with(".swiftinterface") && path.is_file())
}

/// One architecture's files in a module folder.
#[derive(Debug, Default, Clone)]
pub struct Slice {
    /// The target triple from the file names ("arm64-apple-tvos").
    pub triple: String,
    /// The compiled module's own target, which carries the OS version ("arm64-apple-tvos27.2").
    pub target: Option<String>,
    /// The file kinds there: "module", "interface", "private interface", "docs"…
    pub files: Vec<&'static str>,
    pub bytes: u64,
}

/// What a compiled module's header says.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Header {
    /// The full compiler version ("Apple Swift version 6.4.2 (swiftlang-6.4.2.1.9 clang-2100.4.1.1)").
    pub compiler: Option<String>,
    /// The target triple it was built for, with the OS version.
    pub target: Option<String>,
    /// The SDK it was built against ("AppleTVOS27.2").
    pub sdk: Option<String>,
    /// The interface it was built from, as recorded (SDK-relative for prebuilt modules).
    pub from_interface: Option<String>,
    /// Modules it depends on, from the dependency paths it records.
    pub depends: Vec<String>,
}

/// An interface file there, and which kind it is.
#[derive(Debug, Clone)]
pub struct InterfaceFile {
    pub path: PathBuf,
    /// "Public", "Private" or "Package".
    pub kind: &'static str,
    /// Found in the SDK, not in the module folder (a prebuilt module's source).
    pub from_sdk: bool,
}

/// A declaration's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeclKind {
    Class,
    Struct,
    Enum,
    Protocol,
    Actor,
    Extension,
    Func,
    Init,
    Deinit,
    Subscript,
    Var,
    Case,
    Typealias,
    AssociatedType,
    Macro,
    Operator,
    Precedence,
}

impl DeclKind {
    pub fn is_type(self) -> bool {
        matches!(self, DeclKind::Class | DeclKind::Struct | DeclKind::Enum | DeclKind::Protocol | DeclKind::Actor)
    }
    /// Its members are listed under it.
    pub fn is_container(self) -> bool {
        self.is_type() || self == DeclKind::Extension
    }
}

/// One declaration in the outline.
#[derive(Debug, Clone)]
pub struct Node {
    pub kind: DeclKind,
    pub name: String,
    /// How it's shown: the declaration without its keyword and attributes, module names taken
    /// out of types ("recognitionTask(with: SFSpeechRecognitionRequest) -> SFSpeechRecognitionTask").
    pub shown: String,
    /// The whole declaration, attributes and all, as written (whitespace tidied).
    pub full: String,
    /// When it arrived on the module's platform ("17.0").
    pub since: Option<String>,
    pub deprecated: bool,
    /// More conformances, from extensions of this type in the module.
    pub also: Vec<String>,
    /// `///` comments written above it.
    pub doc: Option<String>,
    pub children: Vec<usize>,
    pub parent: usize,
    pub depth: usize,
}

/// An interface's API outline.
#[derive(Debug, Default)]
pub struct Outline {
    /// Node 0 is the module itself; its children are the top-level declarations.
    pub nodes: Vec<Node>,
    pub imports: Vec<String>,
    /// Declarations left out because they're unavailable on the module's platform.
    pub unavailable: usize,
    /// The earliest version an API in it arrived on the platform.
    pub earliest: Option<String>,
}

/// The interface's header comments.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Flags {
    pub compiler: Option<String>,
    pub target: Option<String>,
    pub module_name: Option<String>,
    pub language_mode: Option<String>,
    pub library_evolution: bool,
    pub module_version: Option<String>,
}

/// Everything shown for a module.
pub struct Module {
    pub name: String,
    pub slices: Vec<Slice>,
    pub header: Option<Header>,
    pub flags: Option<Flags>,
    pub interfaces: Vec<InterfaceFile>,
    /// The outline of the first interface, and its text (the first [`RAW_MAX`] bytes) with colours.
    pub outline: Option<Outline>,
    pub raw: Option<(String, bool)>,
    pub colours: Option<std::sync::Arc<crate::highlight::Colours>>,
    /// Why there's no outline, when there's an interface but it couldn't be read.
    pub problem: Option<String>,
    pub facts: Vec<(&'static str, String)>,
    pub total: u64,
}

impl Module {
    /// The platform named by the best target known ("tvOS").
    pub fn platform(&self) -> Option<Target> {
        let t = self.flags.as_ref().and_then(|f| f.target.clone()).or_else(|| self.header.as_ref().and_then(|h| h.target.clone())).or_else(|| self.slices.iter().find_map(|s| s.target.clone())).or_else(|| self.slices.first().map(|s| s.triple.clone()))?;
        Target::parse(&t)
    }
}

/// A target triple, split up.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub arch: String,
    pub os: String,
    pub version: Option<String>,
    pub env: Option<String>,
}

impl Target {
    pub fn parse(t: &str) -> Option<Target> {
        let parts: Vec<&str> = t.split('-').collect();
        if parts.len() < 3 || parts.iter().any(|p| p.is_empty()) {
            return None;
        }
        let os_v = parts[2];
        let cut = os_v.find(|c: char| c.is_ascii_digit()).unwrap_or(os_v.len());
        let (os, v) = os_v.split_at(cut);
        Some(Target { arch: parts[0].into(), os: os.into(), version: (!v.is_empty()).then(|| v.into()), env: parts.get(3).map(|s| s.to_string()) })
    }

    /// What people call the platform ("tvOS", "Mac Catalyst", "iOS Simulator").
    pub fn platform(&self) -> String {
        let base = match self.os.as_str() {
            "macos" | "macosx" | "darwin" => "macOS",
            "ios" => "iOS",
            "tvos" => "tvOS",
            "watchos" => "watchOS",
            "xros" | "visionos" => "visionOS",
            "driverkit" => "DriverKit",
            "linux" => "Linux",
            "windows" => "Windows",
            "android" => "Android",
            "freebsd" => "FreeBSD",
            "openbsd" => "OpenBSD",
            "wasi" => "WASI",
            "none" => "Embedded",
            o => return o.to_string(),
        };
        match self.env.as_deref() {
            Some("macabi") => "Mac Catalyst".into(),
            Some("simulator") => format!("{base} Simulator"),
            _ => base.into(),
        }
    }

    /// The name `@available` uses for the platform.
    fn available_name(&self) -> &'static str {
        match (self.os.as_str(), self.env.as_deref()) {
            (_, Some("macabi")) => "macCatalyst",
            ("macos" | "macosx", _) => "macOS",
            ("ios", _) => "iOS",
            ("tvos", _) => "tvOS",
            ("watchos", _) => "watchOS",
            ("xros" | "visionos", _) => "visionOS",
            ("driverkit", _) => "DriverKit",
            _ => "",
        }
    }
}

/// Read a module folder, a compiled module file or an interface. Runs on the preview worker.
pub fn read(path: &Path) -> Result<Module, String> {
    let fallback = || path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut slices: Vec<Slice> = Vec::new();
    let mut interfaces = Vec::new();
    let mut header = None;
    let mut total = 0;
    let mut binaries = Vec::new();
    if path.is_dir() {
        let mut entries: Vec<(String, PathBuf, u64, bool)> = std::fs::read_dir(path)
            .map_err(|e| format!("Couldn't read the module folder: {e}"))?
            .flatten()
            .map(|e| {
                let p = e.path();
                let meta = e.metadata().ok();
                let dir = meta.as_ref().is_some_and(|m| m.is_dir());
                let size = if dir { folder_size(&p) } else { meta.map_or(0, |m| m.len()) };
                (e.file_name().to_string_lossy().into_owned(), p, size, dir)
            })
            .collect();
        entries.sort_by(|a, b| arch_rank(&a.0).cmp(&arch_rank(&b.0)).then(a.0.cmp(&b.0)));
        for (name, p, size, dir) in entries {
            total += size;
            if dir || name.starts_with('.') {
                continue;
            }
            let Some((triple, what)) = split_name(&name) else { continue };
            let i = match slices.iter().position(|s| s.triple == triple) {
                Some(i) => i,
                None => {
                    slices.push(Slice { triple: triple.to_string(), ..Default::default() });
                    slices.len() - 1
                }
            };
            slices[i].bytes += size;
            slices[i].files.push(what);
            match what {
                "module" => binaries.push((i, p)),
                "interface" | "private interface" | "package interface" => interfaces.push(InterfaceFile {
                    path: p,
                    kind: match what {
                        "private interface" => "Private",
                        "package interface" => "Package",
                        _ => "Public",
                    },
                    from_sdk: false,
                }),
                _ => {}
            }
        }
    } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("swiftinterface")) {
        total = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let kind = if name.ends_with(".private.swiftinterface") {
            "Private"
        } else if name.ends_with(".package.swiftinterface") {
            "Package"
        } else {
            "Public"
        };
        interfaces.push(InterfaceFile { path: path.to_path_buf(), kind, from_sdk: false });
    } else {
        total = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        binaries.push((usize::MAX, path.to_path_buf()));
    }
    // The compiled modules' headers: each slice's own target, and the first one's details.
    for (i, p) in &binaries {
        match read_header(p) {
            Ok(h) => {
                if let Some(s) = slices.get_mut(*i) {
                    s.target = h.target.clone();
                }
                if header.is_none() {
                    header = Some(h);
                }
            }
            Err(e) if binaries.len() == 1 && interfaces.is_empty() => return Err(e),
            Err(_) => {}
        }
    }
    if slices.is_empty()
        && let Some(h) = &header
        && let Some(t) = &h.target
    {
        slices.push(Slice { triple: t.clone(), target: Some(t.clone()), files: vec!["module"], bytes: total });
    }
    // A prebuilt module (Xcode's toolchain keeps these) names the SDK interface it was built
    // from: shown when the SDK is where it should be.
    if interfaces.is_empty()
        && let Some(h) = &header
        && let Some(p) = sdk_interface(path, h)
    {
        interfaces.push(InterfaceFile { path: p, kind: "Public", from_sdk: true });
    }
    // Public first.
    interfaces.sort_by_key(|f| match f.kind {
        "Public" => 0,
        "Package" => 1,
        _ => 2,
    });
    let mut m = Module { name: fallback(), slices, header, flags: None, interfaces, outline: None, raw: None, colours: None, problem: None, facts: Vec::new(), total };
    if let Some(f) = m.interfaces.first().cloned() {
        match read_interface(&f.path) {
            Ok((text, flags, outline)) => {
                if let Some(n) = &flags.module_name {
                    m.name = n.clone();
                }
                let truncated = text.len() > RAW_MAX;
                let mut cut = text.len().min(RAW_MAX);
                while !text.is_char_boundary(cut) {
                    cut -= 1;
                }
                let shown = text[..cut].to_string();
                m.colours = crate::highlight::colour("x.swift", &shown).map(std::sync::Arc::new);
                m.raw = Some((shown, truncated));
                m.flags = Some(flags);
                m.outline = Some(outline);
            }
            Err(e) => m.problem = Some(e),
        }
    }
    m.facts = facts(&m);
    Ok(m)
}

/// The facts for the details.
fn facts(m: &Module) -> Vec<(&'static str, String)> {
    let mut f = vec![("Module", m.name.clone())];
    if m.total > 0 {
        f.push(("Size", crate::scan::human(m.total)));
    }
    let target = m.platform();
    if let Some(t) = &target {
        f.push(("Platform", t.platform()));
        if let Some(v) = &t.version {
            f.push(("Deployment target", format!("{} {v}", t.platform())));
        }
    }
    let archs: Vec<String> = m.slices.iter().filter_map(|s| Target::parse(&s.triple).map(|t| t.arch)).collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let archs: Vec<String> = archs.into_iter().filter(|a| seen.insert(a.clone())).collect();
    if !archs.is_empty() {
        f.push(("Architectures", archs.join(", ")));
    }
    // Several platforms in one folder (Mac Catalyst beside macOS).
    let mut plats: Vec<String> = Vec::new();
    for s in &m.slices {
        if let Some(t) = Target::parse(&s.triple) {
            let p = t.platform();
            if !plats.contains(&p) {
                plats.push(p);
            }
        }
    }
    if plats.len() > 1 {
        f.push(("Platforms", plats.join(", ")));
    }
    let compiler = m.flags.as_ref().and_then(|f| f.compiler.clone()).or_else(|| m.header.as_ref().and_then(|h| h.compiler.clone()));
    if let Some(c) = compiler {
        f.push(("Swift", short_compiler(&c)));
    }
    if let Some(fl) = &m.flags {
        if let Some(l) = &fl.language_mode {
            f.push(("Language mode", format!("Swift {l}")));
        }
        f.push(("Library evolution", if fl.library_evolution { "On (a stable ABI)".into() } else { "Off".into() }));
        if let Some(v) = &fl.module_version {
            f.push(("Module version", v.clone()));
        }
    }
    if let Some(h) = &m.header
        && let Some(s) = &h.sdk
    {
        f.push(("SDK", s.clone()));
    }
    if let Some(o) = &m.outline {
        f.push(("API", o.counts()));
        if let (Some(e), Some(t)) = (&o.earliest, &target) {
            f.push(("Earliest API", format!("{} {e}", t.platform())));
        }
        if !o.imports.is_empty() {
            f.push(("Imports", o.imports.join(", ")));
        }
    } else if let Some(h) = &m.header
        && !h.depends.is_empty()
    {
        f.push(("Depends on", h.depends.join(", ")));
    }
    match m.interfaces.first() {
        Some(i) if i.from_sdk => f.push(("Interface", format!("From the SDK: {}", i.path.display()))),
        Some(_) => {}
        None => f.push(("Interface", "None: compiled module only".into())),
    }
    f
}

/// "Swift 6.4.2" from "Apple Swift version 6.4.2 effective-5.10 (swiftlang-…)".
pub fn short_compiler(full: &str) -> String {
    let Some(at) = full.find("Swift version ") else { return full.to_string() };
    let rest = &full[at + 14..];
    let v: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    if v.is_empty() { full.to_string() } else { format!("Swift {v}") }
}

/// Sorting file names so arm64 comes first, then arm64e, then the rest.
fn arch_rank(name: &str) -> u8 {
    if name.starts_with("arm64-") {
        0
    } else if name.starts_with("arm64e-") {
        1
    } else if name.starts_with("x86_64-") {
        2
    } else {
        3
    }
}

/// A module folder's file name: its triple and what kind of file it is.
fn split_name(name: &str) -> Option<(&str, &'static str)> {
    let lower = name.to_ascii_lowercase();
    let kinds: [(&str, &'static str); 8] = [
        (".private.swiftinterface", "private interface"),
        (".package.swiftinterface", "package interface"),
        (".swiftinterface", "interface"),
        (".swiftmodule", "module"),
        (".swiftdoc", "docs"),
        (".abi.json", "ABI baseline"),
        (".swiftsourceinfo", "source info"),
        (".swiftmodule.json", "module info"),
    ];
    for (ext, what) in kinds {
        if lower.ends_with(ext) {
            let triple = &name[..name.len() - ext.len()];
            return Target::parse(triple).is_some().then_some((triple, what));
        }
    }
    None
}

fn folder_size(p: &Path) -> u64 {
    let mut n = 0;
    let mut stack = vec![p.to_path_buf()];
    let mut budget = 2000;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            budget -= 1;
            if budget == 0 {
                return n;
            }
            match e.metadata() {
                Ok(m) if m.is_dir() => stack.push(e.path()),
                Ok(m) => n += m.len(),
                Err(_) => {}
            }
        }
    }
    n
}

/// The SDK interface a prebuilt module was built from, when it's in an Xcode next to the
/// module: `…/Developer/Toolchains/…/usr/lib/swift/<platform>/prebuilt-modules/…` was built
/// from `…/Developer/Platforms/<Platform>.platform/Developer/SDKs/<Platform>.sdk/<recorded path>`.
pub fn sdk_interface(module: &Path, h: &Header) -> Option<PathBuf> {
    let rel = h.from_interface.as_deref()?;
    let rel = Path::new(rel);
    if rel.is_absolute() {
        return rel.is_file().then(|| rel.to_path_buf());
    }
    if rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let target = Target::parse(h.target.as_deref()?)?;
    let sdk_name = h.sdk.as_deref().map(|s| s.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.').to_string());
    let platform = sdk_name.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        match (target.os.as_str(), target.env.as_deref()) {
            (_, Some("macabi")) => "MacOSX",
            ("macos" | "macosx", _) => "MacOSX",
            ("ios", Some("simulator")) => "iPhoneSimulator",
            ("ios", _) => "iPhoneOS",
            ("tvos", Some("simulator")) => "AppleTVSimulator",
            ("tvos", _) => "AppleTVOS",
            ("watchos", Some("simulator")) => "WatchSimulator",
            ("watchos", _) => "WatchOS",
            ("xros" | "visionos", Some("simulator")) => "XRSimulator",
            ("xros" | "visionos", _) => "XROS",
            _ => "",
        }
        .to_string()
    });
    if platform.is_empty() {
        return None;
    }
    // The Developer folder above the toolchain.
    let mut dev = None;
    let mut p = module;
    while let Some(parent) = p.parent() {
        if p.file_name().is_some_and(|n| n == "Toolchains") {
            dev = Some(parent.to_path_buf());
            break;
        }
        p = parent;
    }
    let mut tries = Vec::new();
    if let Some(dev) = dev {
        tries.push(dev.join(format!("Platforms/{platform}.platform/Developer/SDKs/{platform}.sdk")));
        // Command Line Tools keep the macOS SDK beside the toolchain.
        tries.push(dev.join(format!("SDKs/{platform}.sdk")));
    }
    tries.into_iter().map(|sdk| sdk.join(rel)).find(|p| p.is_file())
}

// ---- Compiled modules: the LLVM bitstream header ----

/// The first bytes of a compiled module ("✨" then 0x0E).
const MODULE_MAGIC: [u8; 4] = [0xE2, 0x9C, 0xA8, 0x0E];

pub fn read_header(path: &Path) -> Result<Header, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("Couldn't open the module: {e}"))?;
    let mut buf = Vec::new();
    f.by_ref().take(HEADER_READ as u64).read_to_end(&mut buf).map_err(|e| format!("Couldn't read the module: {e}"))?;
    header_of(&buf)
}

/// A compiled module's header, from its first bytes.
pub fn header_of(data: &[u8]) -> Result<Header, String> {
    if data.len() < 8 || data[..4] != MODULE_MAGIC {
        return Err("Not a compiled Swift module (no ✨ signature)".into());
    }
    let strings = bitstream_strings(&data[4..]);
    let mut h = Header::default();
    let mut deps = Vec::new();
    for s in &strings {
        if h.compiler.is_none() && s.contains("Swift version") {
            // "6.4.2(5.10)/Apple Swift version 6.4.2 (…)": the full version after the short ones.
            let at = s.find("Swift version").unwrap();
            let start = s[..at].rfind('/').map_or_else(|| s[..at].rfind("Apple").unwrap_or(at), |i| i + 1);
            h.compiler = Some(s[start..].trim().to_string());
        } else if h.target.is_none() && looks_like_triple(s) {
            h.target = Some(s.clone());
        } else if h.sdk.is_none() && looks_like_sdk(s) {
            h.sdk = Some(s.clone());
        } else if s.ends_with(".swiftinterface") && !s.contains('\n') {
            // The full path, when it's recorded as well as the bare file name.
            if h.from_interface.as_ref().is_none_or(|f| !f.contains('/') && s.contains('/')) {
                h.from_interface = Some(s.clone());
            }
        } else if let Some(m) = dependency_name(s)
            && !deps.contains(&m)
        {
            deps.push(m);
        }
    }
    if h.compiler.is_none() && h.target.is_none() {
        return Err("Couldn't read the module's header".into());
    }
    // The module itself isn't a dependency.
    if let Some(i) = &h.from_interface
        && let Some(own) = dependency_name(i.rsplit_once('/').map_or(i.as_str(), |x| x.0))
    {
        deps.retain(|d| *d != own);
    }
    deps.sort_by_key(|d| d.to_ascii_lowercase());
    h.depends = deps;
    Ok(h)
}

fn looks_like_triple(s: &str) -> bool {
    !s.contains('/') && !s.contains(' ') && s.len() < 64 && Target::parse(s).is_some_and(|t| t.arch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && t.os.chars().all(|c| c.is_ascii_lowercase()) && !t.os.is_empty() && s.split('-').nth(1).is_some_and(|v| matches!(v, "apple" | "unknown" | "pc" | "none" | "linux" | "windows" | "w64")))
}

fn looks_like_sdk(s: &str) -> bool {
    ["MacOSX", "iPhoneOS", "iPhoneSimulator", "AppleTVOS", "AppleTVSimulator", "WatchOS", "WatchSimulator", "XROS", "XRSimulator", "DriverKit"]
        .iter()
        .any(|p| s.strip_prefix(p).is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')))
}

/// "AVFoundation" from ".../AVFoundation.swiftmodule" or ".../AVFoundation.framework/Headers".
fn dependency_name(s: &str) -> Option<String> {
    if s.contains('\n') || s.len() > 1024 {
        return None;
    }
    let s = s.trim_end_matches('/');
    let piece = if let Some(p) = s.strip_suffix(".swiftmodule") {
        p.rsplit('/').next()?
    } else if let Some(i) = s.find(".framework/") {
        s[..i].rsplit('/').next()?
    } else if let Some(p) = s.strip_suffix(".framework") {
        p.rsplit('/').next()?
    } else {
        return None;
    };
    (!piece.is_empty() && piece.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| piece.to_string())
}

/// The strings in the module's control, input and options blocks: blobs and character arrays.
fn bitstream_strings(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    bitstream::walk(data, |block, _code, ops, blob| {
        // MODULE (8), CONTROL (9), INPUT (10), OPTIONS (16): the rest is declarations.
        if !matches!(block, 9 | 10 | 16) {
            return;
        }
        let bytes: Vec<u8> = match blob {
            Some(b) => b.to_vec(),
            None if ops.len() >= 3 && ops.iter().all(|v| (0x20..0x7f).contains(v)) => ops.iter().map(|&v| v as u8).collect(),
            None => return,
        };
        // A record's blob can hold several strings back to back, split by NULs.
        for piece in bytes.split(|&b| b == 0) {
            if piece.len() >= 3 && piece.iter().filter(|b| b.is_ascii_graphic() || **b == b' ').count() * 10 >= piece.len() * 9 {
                out.push(String::from_utf8_lossy(piece).into_owned());
            }
        }
    });
    out
}

/// A small reader for LLVM's bitstream container, enough to walk a file's blocks and records.
pub mod bitstream {
    use std::collections::HashMap;

    #[derive(Clone, Debug)]
    enum Op {
        Literal(u64),
        Fixed(u32),
        Vbr(u32),
        Array,
        Char6,
        Blob,
    }

    struct Bits<'a> {
        d: &'a [u8],
        pos: usize,
    }

    impl Bits<'_> {
        fn read(&mut self, mut n: u32) -> Option<u64> {
            if n > 64 {
                return None;
            }
            let mut v = 0u64;
            let mut shift = 0;
            while n > 0 {
                let byte = *self.d.get(self.pos / 8)? as u64;
                let off = (self.pos % 8) as u32;
                let take = (8 - off).min(n);
                v |= ((byte >> off) & ((1 << take) - 1)) << shift;
                shift += take;
                n -= take;
                self.pos += take as usize;
            }
            Some(v)
        }
        fn vbr(&mut self, n: u32) -> Option<u64> {
            if !(2..=32).contains(&n) {
                return None;
            }
            let hi = 1u64 << (n - 1);
            let (mut v, mut shift) = (0u64, 0u32);
            loop {
                let p = self.read(n)?;
                v |= (p & (hi - 1)).checked_shl(shift)?;
                if p & hi == 0 {
                    return Some(v);
                }
                shift += n - 1;
                if shift > 63 {
                    return None;
                }
            }
        }
        fn align32(&mut self) {
            self.pos = self.pos.div_ceil(32) * 32;
        }
        fn at_end(&self) -> bool {
            self.pos + 32 > self.d.len() * 8
        }
    }

    struct Frame {
        block: u32,
        width: u32,
        abbrevs: Vec<Vec<Op>>,
    }

    fn char6(v: u64) -> u64 {
        (match v {
            0..=25 => b'a' + v as u8,
            26..=51 => b'A' + (v - 26) as u8,
            52..=61 => b'0' + (v - 52) as u8,
            62 => b'.',
            _ => b'_',
        }) as u64
    }

    /// Blocks worth going into: the block-info block and the module's header blocks.
    fn wanted(block: u32) -> bool {
        matches!(block, 0 | 8 | 9 | 10 | 16)
    }

    /// Call `f(block, code, operands, blob)` for each record in the blocks the module header is
    /// in, skipping the others by their length. Stops quietly at the end of the data or at
    /// anything malformed.
    pub fn walk(data: &[u8], mut f: impl FnMut(u32, u64, &[u64], Option<&[u8]>)) {
        let mut b = Bits { d: data, pos: 0 };
        let mut stack = vec![Frame { block: u32::MAX, width: 2, abbrevs: Vec::new() }];
        let mut info: HashMap<u32, Vec<Vec<Op>>> = HashMap::new();
        let mut info_target = 0u32;
        let mut records = 0usize;
        while !b.at_end() && records < 200_000 {
            let Some(top) = stack.last() else { return };
            let Some(id) = b.read(top.width) else { return };
            match id {
                0 => {
                    b.align32();
                    if stack.len() == 1 {
                        return;
                    }
                    stack.pop();
                }
                1 => {
                    let (Some(block), Some(width)) = (b.vbr(8), b.vbr(4)) else { return };
                    b.align32();
                    let Some(words) = b.read(32) else { return };
                    let end = b.pos + words as usize * 32;
                    if end > data.len() * 8 + 32 || width == 0 || width > 32 {
                        return;
                    }
                    let block = block as u32;
                    if !wanted(block) {
                        b.pos = end;
                        continue;
                    }
                    stack.push(Frame { block, width: width as u32, abbrevs: info.get(&block).cloned().unwrap_or_default() });
                }
                2 => {
                    let Some(n) = b.vbr(5) else { return };
                    let mut ops = Vec::new();
                    let mut i = 0;
                    while i < n {
                        let Some(lit) = b.read(1) else { return };
                        if lit == 1 {
                            let Some(v) = b.vbr(8) else { return };
                            ops.push(Op::Literal(v));
                        } else {
                            let Some(enc) = b.read(3) else { return };
                            ops.push(match enc {
                                1 | 2 => {
                                    let Some(w) = b.vbr(5) else { return };
                                    if enc == 1 { Op::Fixed(w as u32) } else { Op::Vbr(w as u32) }
                                }
                                3 => Op::Array,
                                4 => Op::Char6,
                                5 => Op::Blob,
                                _ => return,
                            });
                        }
                        i += 1;
                    }
                    let frame = stack.last_mut().unwrap();
                    if frame.block == 0 {
                        info.entry(info_target).or_default().push(ops);
                    } else {
                        frame.abbrevs.push(ops);
                    }
                }
                3 => {
                    let (Some(code), Some(n)) = (b.vbr(6), b.vbr(6)) else { return };
                    if n > 1 << 20 {
                        return;
                    }
                    let mut ops = Vec::with_capacity(n.min(4096) as usize);
                    for _ in 0..n {
                        let Some(v) = b.vbr(6) else { return };
                        ops.push(v);
                    }
                    let block = stack.last().unwrap().block;
                    if block == 0 {
                        if code == 1
                            && let Some(&t) = ops.first()
                        {
                            info_target = t as u32;
                        }
                    } else {
                        records += 1;
                        f(block, code, &ops, None);
                    }
                }
                k => {
                    let frame = stack.last().unwrap();
                    let Some(abbrev) = frame.abbrevs.get(k as usize - 4).cloned() else { return };
                    let block = frame.block;
                    let mut vals: Vec<u64> = Vec::new();
                    let mut blob: Option<&[u8]> = None;
                    let read_scalar = |b: &mut Bits, op: &Op| -> Option<u64> {
                        match op {
                            Op::Literal(v) => Some(*v),
                            Op::Fixed(0) | Op::Vbr(0) => Some(0),
                            Op::Fixed(w) => b.read(*w),
                            Op::Vbr(w) => b.vbr(*w),
                            Op::Char6 => b.read(6).map(char6),
                            _ => None,
                        }
                    };
                    let mut i = 0;
                    while i < abbrev.len() {
                        match &abbrev[i] {
                            Op::Array => {
                                let Some(elt) = abbrev.get(i + 1) else { return };
                                let Some(n) = b.vbr(6) else { return };
                                if n > 1 << 24 {
                                    return;
                                }
                                for _ in 0..n {
                                    let Some(v) = read_scalar(&mut b, elt) else { return };
                                    vals.push(v);
                                }
                                i += 2;
                                continue;
                            }
                            Op::Blob => {
                                let Some(n) = b.vbr(6) else { return };
                                b.align32();
                                let start = b.pos / 8;
                                let Some(bytes) = data.get(start..start + n as usize) else { return };
                                blob = Some(bytes);
                                b.pos += n as usize * 8;
                                b.align32();
                            }
                            op => {
                                let Some(v) = read_scalar(&mut b, op) else { return };
                                vals.push(v);
                            }
                        }
                        i += 1;
                    }
                    if block == 0 {
                        continue;
                    }
                    records += 1;
                    if let Some((&code, rest)) = vals.split_first() {
                        f(block, code, rest, blob);
                    }
                }
            }
        }
    }
}

// ---- Interfaces: the API outline ----

fn read_interface(path: &Path) -> Result<(String, Flags, Outline), String> {
    let size = std::fs::metadata(path).map_err(|e| format!("Couldn't read the interface: {e}"))?.len();
    if size > INTERFACE_MAX {
        return Err(format!("The interface is too large to outline ({})", crate::scan::human(size)));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the interface: {e}"))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let flags = flags_of(&text);
    let outline = outline(&text, &flags);
    Ok((text, flags, outline))
}

/// The interface's header comments.
pub fn flags_of(text: &str) -> Flags {
    let mut f = Flags::default();
    for line in text.lines().take(40) {
        let Some(c) = line.strip_prefix("//") else {
            if line.trim().is_empty() {
                continue;
            }
            break;
        };
        let c = c.trim();
        if let Some(v) = c.strip_prefix("swift-compiler-version:") {
            f.compiler = Some(v.trim().to_string());
        } else if let Some(v) = c.strip_prefix("swift-module-flags:") {
            let words: Vec<&str> = v.split_whitespace().collect();
            let after = |flag: &str| words.iter().position(|w| *w == flag).and_then(|i| words.get(i + 1)).map(|s| s.to_string());
            f.target = after("-target");
            f.module_name = after("-module-name");
            f.language_mode = after("-language-mode").or_else(|| after("-swift-version"));
            f.module_version = after("-user-module-version");
            f.library_evolution = words.contains(&"-enable-library-evolution");
        }
    }
    f
}

const MODIFIERS: &[&str] = &[
    "public", "open", "internal", "package", "private", "fileprivate", "final", "static", "mutating", "nonmutating", "override", "required", "convenience", "optional", "lazy",
    "weak", "unowned", "dynamic", "indirect", "prefix", "postfix", "infix", "nonisolated", "isolated", "consuming", "borrowing", "distributed", "__consuming", "__owned",
    "__shared", "async", "reasync", "_const", "_compilerInitialized", "sending",
];

/// One statement the scanner found.
struct Stmt {
    text: String,
    doc: Vec<String>,
}

/// The outline of an interface's text.
pub fn outline(text: &str, flags: &Flags) -> Outline {
    let target = flags.target.as_deref().and_then(Target::parse);
    let plat = target.as_ref().map(|t| t.available_name()).unwrap_or("");
    let mut o = Outline::default();
    o.nodes.push(Node { kind: DeclKind::Struct, name: flags.module_name.clone().unwrap_or_default(), shown: String::new(), full: String::new(), since: None, deprecated: false, also: Vec::new(), doc: None, children: Vec::new(), parent: 0, depth: 0 });
    let mut strip: HashSet<String> = ["Swift", "_Concurrency", "_StringProcessing", "Foundation", "ObjectiveC", "Darwin"].iter().map(|s| s.to_string()).collect();
    if let Some(m) = &flags.module_name {
        strip.insert(m.clone());
    }
    // Containers open now: the node each brace opened, or None for a body being skipped.
    let mut opened: Vec<Option<usize>> = Vec::new();
    let mut earliest: Option<Vec<u32>> = None;
    scan(text, |ev| match ev {
        Event::Stmt(s, opens) => {
            let parent = opened.iter().rev().find_map(|x| *x).unwrap_or(0);
            // Inside a skipped body nothing is a declaration.
            if opened.last().is_some_and(|x| x.is_none()) {
                if opens {
                    opened.push(None);
                }
                return;
            }
            let made = declare(&mut o, &s, parent, &mut strip, plat, &mut earliest);
            if opens {
                opened.push(made.filter(|&i| o.nodes[i].kind.is_container()));
            }
        }
        Event::Close => {
            opened.pop();
        }
    });
    o.earliest = earliest.map(|v| v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join("."));
    merge_extensions(&mut o);
    sort_top(&mut o);
    o
}

enum Event {
    Stmt(Stmt, bool),
    Close,
}

/// Walk Swift source, calling `f` with each statement at the level of declarations (with
/// whether it opens a brace) and each closing brace. Comments and strings are followed so
/// braces in them don't count; `#if` takes its first branch.
fn scan(text: &str, mut f: impl FnMut(Event)) {
    let b = text.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut buf = String::new();
    let mut doc: Vec<String> = Vec::new();
    let mut depth = 0i32; // ( and [ (and braces inside them)
    // #if: whether each level's current branch is taken.
    let mut ifs: Vec<bool> = Vec::new();
    let mut line_start = true;
    let active = |ifs: &Vec<bool>| ifs.iter().all(|&t| t);
    let flush = |buf: &mut String, doc: &mut Vec<String>, opens: bool, f: &mut dyn FnMut(Event)| {
        let t = buf.split_whitespace().collect::<Vec<_>>().join(" ");
        buf.clear();
        if t.is_empty() {
            if opens {
                f(Event::Stmt(Stmt { text: String::new(), doc: std::mem::take(doc) }, true));
            }
            return;
        }
        f(Event::Stmt(Stmt { text: t, doc: std::mem::take(doc) }, opens));
    };
    while i < n {
        let c = b[i];
        // Directives, at the start of a line (after any indent).
        let mut j = i;
        if line_start {
            while j < n && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
        }
        if line_start && j < n && b[j] == b'#' {
            let end = text[j..].find('\n').map_or(n, |e| j + e);
            let line = &text[j..end];
            let word: String = line[1..].chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            match word.as_str() {
                "if" => {
                    let parent = active(&ifs);
                    ifs.push(parent);
                    // Remember that a branch was taken by marking it; later branches are never taken.
                    i = end;
                    continue;
                }
                "elseif" | "else" => {
                    if let Some(t) = ifs.last_mut() {
                        *t = false;
                    }
                    i = end;
                    continue;
                }
                "endif" => {
                    ifs.pop();
                    i = end;
                    continue;
                }
                _ => {}
            }
        }
        if !active(&ifs) {
            // Skip the line.
            let end = text[i..].find('\n').map_or(n, |e| i + e);
            i = end + 1;
            line_start = true;
            continue;
        }
        if c == b'\n' {
            line_start = true;
            i += 1;
            if depth == 0 && !buf.trim().is_empty() && !continues(&buf, &text[i..]) {
                flush(&mut buf, &mut doc, false, &mut f);
            } else {
                buf.push(' ');
            }
            continue;
        }
        if c == b' ' || c == b'\t' || c == b'\r' {
            buf.push(' ');
            i += 1;
            continue;
        }
        line_start = false;
        match c {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = text[i..].find('\n').map_or(n, |e| i + e);
                let line = &text[i..end];
                if let Some(d) = line.strip_prefix("///")
                    && buf.trim().is_empty()
                {
                    doc.push(d.trim().to_string());
                }
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut nest = 1;
                i += 2;
                while i < n && nest > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        nest += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        nest -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'"' | b'#' if c == b'"' || raw_string_at(b, i) => {
                let start = i;
                i = skip_string(b, i);
                buf.push_str(&text[start..i.min(n)]);
            }
            b'(' | b'[' => {
                depth += 1;
                buf.push(c as char);
                i += 1;
            }
            b')' | b']' => {
                depth = (depth - 1).max(0);
                buf.push(c as char);
                i += 1;
            }
            b'{' if depth > 0 => {
                depth += 1;
                buf.push('{');
                i += 1;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                buf.push('}');
                i += 1;
            }
            b'{' => {
                flush(&mut buf, &mut doc, true, &mut f);
                i += 1;
            }
            b'}' => {
                if !buf.trim().is_empty() {
                    flush(&mut buf, &mut doc, false, &mut f);
                }
                doc.clear();
                f(Event::Close);
                i += 1;
            }
            b';' => {
                flush(&mut buf, &mut doc, false, &mut f);
                i += 1;
            }
            _ => {
                let ch = text[i..].chars().next().unwrap();
                buf.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    if !buf.trim().is_empty() {
        flush(&mut buf, &mut doc, false, &mut f);
    }
}

/// Whether a statement carries on past the end of its line: it's only attributes so far, or it
/// ends (or the next line starts) with something that needs more.
fn continues(buf: &str, next: &str) -> bool {
    let t = buf.trim_end();
    if strip_attributes(t.trim_start()).0.is_empty() {
        return true;
    }
    if [",", "->", ":", "&", "=", "where"].iter().any(|e| t.ends_with(e)) {
        return true;
    }
    let nl = next.trim_start_matches([' ', '\t', '\r']);
    ["where ", "->", "throws", "rethrows", "async", ": ", ", ", "& ", "= ", "."].iter().any(|s| nl.starts_with(s)) && !nl.starts_with("...")
}

fn raw_string_at(b: &[u8], i: usize) -> bool {
    let mut j = i;
    while j < b.len() && b[j] == b'#' {
        j += 1;
    }
    j > i && b.get(j) == Some(&b'"')
}

/// The index just past the string literal starting at `i` (plain, multi-line or raw).
fn skip_string(b: &[u8], mut i: usize) -> usize {
    let n = b.len();
    let mut hashes = 0;
    while i < n && b[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    let multi = b.get(i..i + 3) == Some(b"\"\"\"");
    i += if multi { 3 } else { 1 };
    let closes = |j: usize| -> Option<usize> {
        let q = if multi { 3 } else { 1 };
        if b.get(j..j + q).is_some_and(|s| s.iter().all(|&c| c == b'"')) && b.get(j + q..j + q + hashes).is_some_and(|s| s.iter().all(|&c| c == b'#')) {
            Some(j + q + hashes)
        } else {
            None
        }
    };
    while i < n {
        if b[i] == b'\\' && hashes == 0 {
            i += 2;
            continue;
        }
        if b[i] == b'\n' && !multi {
            return i;
        }
        if let Some(e) = closes(i) {
            return e;
        }
        i += 1;
    }
    n
}

/// Attributes at the start of a declaration, and what's left after them.
fn strip_attributes(s: &str) -> (&str, Vec<&str>) {
    let mut rest = s.trim_start();
    let mut attrs = Vec::new();
    while let Some(r) = rest.strip_prefix('@') {
        let name_len = r.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).unwrap_or(r.len());
        let mut end = 1 + name_len;
        let after = &rest[end..];
        if after.starts_with('(') {
            match close_paren(after) {
                Some(e) => end += e,
                None => end = rest.len(),
            }
        }
        attrs.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    (rest, attrs)
}

/// The length up to and including the `)` matching the `(` `s` starts with.
fn close_paren(s: &str) -> Option<usize> {
    let mut d = 0;
    let mut in_str = false;
    let mut prev = ' ';
    for (i, c) in s.char_indices() {
        if in_str {
            if c == '"' && prev != '\\' {
                in_str = false;
            }
        } else {
            match c {
                '"' => in_str = true,
                '(' => d += 1,
                ')' => {
                    d -= 1;
                    if d == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
        }
        prev = c;
    }
    None
}

/// What `@available` attributes say about the platform: when it arrived, whether it's
/// deprecated, whether it's unavailable.
fn availability(attrs: &[&str], plat: &str) -> (Option<String>, bool, bool) {
    let (mut since, mut deprecated, mut unavailable) = (None, false, false);
    for a in attrs {
        let Some(inner) = a.strip_prefix("@available(").and_then(|r| r.strip_suffix(')')) else { continue };
        let parts: Vec<String> = split_top(inner, ',').into_iter().map(|s| s.trim().to_string()).collect();
        let Some(first) = parts.first() else { continue };
        let first_word = first.split_whitespace().next().unwrap_or("");
        // "anyAppleOS" (Swift 6.2 and later) stands for every Apple platform.
        let ours = |w: &str| !plat.is_empty() && (w == plat || w == format!("{plat}ApplicationExtension") || w == "anyAppleOS");
        let applies = first_word == "*" || ours(first_word);
        if !applies {
            // The short form: "@available(iOS 13.0, tvOS 13.0, *)".
            if parts.iter().any(|p| p == "*") {
                for p in &parts {
                    let mut w = p.split_whitespace();
                    if w.next().is_some_and(|w| w == plat)
                        && let Some(v) = w.next()
                    {
                        since = Some(v.to_string());
                    }
                }
            }
            continue;
        }
        if parts.len() >= 2 && parts.iter().all(|p| p == "*" || p.split_whitespace().count() == 2) && parts.iter().any(|p| p == "*") && first_word != "*" {
            if let Some(v) = first.split_whitespace().nth(1) {
                since = Some(v.to_string());
            }
            continue;
        }
        for p in &parts[1..] {
            let p = p.trim();
            if p == "unavailable" {
                unavailable = true;
            } else if p == "deprecated" || p.starts_with("deprecated:") || p.starts_with("obsoleted:") {
                deprecated = true;
            } else if let Some(v) = p.strip_prefix("introduced:") {
                since = Some(v.trim().to_string());
            } else if first_word != "*" && p.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                since = Some(p.to_string());
            }
        }
        // "@available(tvOS 17.0, *)" read above; "@available(tvOS, introduced: 17.0)" here.
        if first_word != "*"
            && let Some(v) = first.split_whitespace().nth(1)
        {
            since = Some(v.to_string());
        }
    }
    (since, deprecated, unavailable)
}

/// Split at `sep` outside brackets and strings.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut d, mut in_str, mut start) = (0i32, false, 0);
    let mut prev = ' ';
    for (i, c) in s.char_indices() {
        if in_str {
            if c == '"' && prev != '\\' {
                in_str = false;
            }
        } else {
            match c {
                '"' => in_str = true,
                '(' | '[' | '<' | '{' => d += 1,
                ')' | ']' | '>' | '}' => d -= 1,
                c if c == sep && d == 0 => {
                    out.push(&s[start..i]);
                    start = i + c.len_utf8();
                }
                _ => {}
            }
        }
        prev = c;
    }
    out.push(&s[start..]);
    out
}

fn parse_version(v: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// Take module selectors off names: "Swift::Sendable" reads "Sendable", and
/// "Outer.Speech::Inner" reads "Outer.Inner".
fn drop_selectors(s: &str) -> String {
    if !s.contains("::") {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = b[i];
        if (c.is_ascii_alphabetic() || c == b'_') && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) {
            let end = s[i..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(s.len(), |e| i + e);
            if s[end..].starts_with("::") && b.get(end + 2).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                i = end + 2;
            } else {
                out.push_str(&s[i..end]);
                i = end;
            }
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Take `Module.` off the names of known modules: "Swift.String" reads "String".
fn unqualify(s: &str, strip: &HashSet<String>) -> String {
    let s = &drop_selectors(s);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let b = s.as_bytes();
    while i < s.len() {
        let c = b[i];
        let starts_word = (c.is_ascii_alphabetic() || c == b'_') && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.'));
        if starts_word {
            let end = s[i..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(s.len(), |e| i + e);
            let word = &s[i..end];
            if strip.contains(word) && b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                i = end + 1;
                continue;
            }
            out.push_str(word);
            i = end;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Turn one statement into a node under `parent`; returns the node made, if any.
fn declare(o: &mut Outline, s: &Stmt, parent: usize, strip: &mut HashSet<String>, plat: &str, earliest: &mut Option<Vec<u32>>) -> Option<usize> {
    let (mut rest, mut attrs) = strip_attributes(&s.text);
    // Modifiers, which may carry "(set)" and the like, and attributes among them.
    loop {
        let word: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if word.is_empty() {
            if rest.starts_with('@') {
                let (r, a) = strip_attributes(rest);
                attrs.extend(a);
                rest = r;
                continue;
            }
            break;
        }
        let after = &rest[word.len()..];
        let is_mod = MODIFIERS.contains(&word.as_str())
            // "class func", "class var": class as a modifier.
            || (word == "class" && {
                let next: String = after.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                matches!(next.as_str(), "func" | "var" | "let" | "subscript" | "final" | "override" | "public" | "open" | "nonisolated")
            });
        if !is_mod {
            break;
        }
        rest = after;
        if rest.starts_with('(')
            && let Some(e) = close_paren(rest)
        {
            rest = &rest[e..];
        }
        rest = rest.trim_start();
    }
    let kw: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    let body = rest[kw.len()..].trim_start();
    let kind = match kw.as_str() {
        "import" => {
            if let Some(m) = body.split_whitespace().last() {
                let m = m.split('.').next().unwrap_or(m).to_string();
                strip.insert(m.clone());
                if !o.imports.contains(&m) && Some(&m) != o.nodes.first().map(|n| &n.name) {
                    o.imports.push(m);
                }
            }
            return None;
        }
        "class" => DeclKind::Class,
        "struct" => DeclKind::Struct,
        "enum" => DeclKind::Enum,
        "protocol" => DeclKind::Protocol,
        "actor" => DeclKind::Actor,
        "extension" => DeclKind::Extension,
        "func" => DeclKind::Func,
        "init" => DeclKind::Init,
        "deinit" => DeclKind::Deinit,
        "subscript" => DeclKind::Subscript,
        "var" | "let" => DeclKind::Var,
        "case" => DeclKind::Case,
        "typealias" => DeclKind::Typealias,
        "associatedtype" => DeclKind::AssociatedType,
        "macro" => DeclKind::Macro,
        "operator" => DeclKind::Operator,
        "precedencegroup" => DeclKind::Precedence,
        _ => return None,
    };
    let (since, deprecated, unavailable) = availability(&attrs, plat);
    if unavailable {
        o.unavailable += 1;
        // Its members go nowhere: a placeholder keeps the braces paired.
        return None;
    }
    if let Some(v) = since.as_deref().and_then(parse_version)
        && earliest.as_ref().is_none_or(|e| v < *e)
    {
        *earliest = Some(v);
    }
    let shown_all = unqualify(body.trim_end_matches('{').trim(), strip);
    let doc = (!s.doc.is_empty()).then(|| s.doc.join("\n"));
    let full = unqualify(&s.text, strip);
    let depth = o.nodes[parent].depth + 1;
    let names: Vec<(String, String)> = match kind {
        DeclKind::Case => split_top(&shown_all, ',').into_iter().map(|c| {
            let c = c.trim().to_string();
            (c.split(['(', '=', ' ']).next().unwrap_or("").to_string(), c)
        }).collect(),
        DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript => {
            let n = format!("{kw}{}", if shown_all.starts_with(['?', '!']) { &shown_all[..1] } else { "" });
            vec![(n, format!("{kw}{shown_all}"))]
        }
        DeclKind::Func | DeclKind::Macro => {
            let n = shown_all.split(['(', '<']).next().unwrap_or("").trim().to_string();
            vec![(n, shown_all.clone())]
        }
        DeclKind::Var => {
            let n = shown_all.split([':', ' ', '=']).next().unwrap_or("").trim().to_string();
            vec![(n, shown_all.clone())]
        }
        _ => {
            let n = shown_all.split([' ', '<', ':', '{', '(']).next().unwrap_or("").trim().to_string();
            vec![(n, shown_all.clone())]
        }
    };
    let mut last = None;
    for (name, shown) in names {
        if name.is_empty() && !matches!(kind, DeclKind::Init | DeclKind::Deinit | DeclKind::Subscript) {
            continue;
        }
        o.nodes.push(Node { kind, name, shown, full: full.clone(), since: since.clone(), deprecated, also: Vec::new(), doc: doc.clone(), children: Vec::new(), parent, depth });
        let i = o.nodes.len() - 1;
        o.nodes[parent].children.push(i);
        last = Some(i);
    }
    last
}

/// Extensions of the module's own types join the type: their members go under it and their
/// conformances are added to it. Extensions of other modules' types stay where they are.
fn merge_extensions(o: &mut Outline) {
    let mut by_path: HashMap<String, usize> = HashMap::new();
    // Types by their dotted path ("Outer.Inner").
    let mut stack: Vec<(usize, String)> = o.nodes[0].children.iter().map(|&i| (i, String::new())).collect();
    while let Some((i, prefix)) = stack.pop() {
        if !o.nodes[i].kind.is_type() {
            continue;
        }
        let p = if prefix.is_empty() { o.nodes[i].name.clone() } else { format!("{prefix}.{}", o.nodes[i].name) };
        by_path.entry(p.clone()).or_insert(i);
        for &c in &o.nodes[i].children {
            stack.push((c, p.clone()));
        }
    }
    let tops: Vec<usize> = o.nodes[0].children.clone();
    let mut keep = Vec::new();
    for e in tops {
        let n = &o.nodes[e];
        let Some(&t) = (n.kind == DeclKind::Extension).then(|| by_path.get(&n.name)).flatten() else {
            keep.push(e);
            continue;
        };
        // "Foo : A, B where …": the conformances.
        let conf: Vec<String> = n.shown.split_once(':').map(|(_, c)| c.split(" where ").next().unwrap_or("").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        let kids = std::mem::take(&mut o.nodes[e].children);
        let depth = o.nodes[t].depth;
        for &k in &kids {
            o.nodes[k].parent = t;
        }
        o.nodes[t].children.extend(kids.iter().copied());
        for c in conf {
            if !o.nodes[t].also.contains(&c) {
                o.nodes[t].also.push(c);
            }
        }
        // Depths below the moved members follow their new place.
        let mut s: Vec<(usize, usize)> = kids.iter().map(|&k| (k, depth + 1)).collect();
        while let Some((k, d)) = s.pop() {
            o.nodes[k].depth = d;
            for &c in &o.nodes[k].children {
                s.push((c, d + 1));
            }
        }
    }
    o.nodes[0].children = keep;
}

/// The top level reads like a reference: types by name, then extensions of other modules'
/// types, then free functions, variables and the rest.
fn sort_top(o: &mut Outline) {
    let mut tops = std::mem::take(&mut o.nodes[0].children);
    tops.sort_by(|&a, &b| {
        let rank = |n: &Node| if n.kind.is_type() { 0 } else if n.kind == DeclKind::Extension { 1 } else if n.kind == DeclKind::Typealias { 2 } else { 3 };
        let (na, nb) = (&o.nodes[a], &o.nodes[b]);
        rank(na).cmp(&rank(nb)).then_with(|| na.name.to_ascii_lowercase().cmp(&nb.name.to_ascii_lowercase()))
    });
    o.nodes[0].children = tops;
}

impl Outline {
    /// "12 types, 80 functions, 40 properties".
    pub fn counts(&self) -> String {
        let (mut types, mut funcs, mut props, mut cases, mut exts) = (0, 0, 0, 0, 0);
        let mut stack: Vec<usize> = self.nodes[0].children.clone();
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            stack.extend(n.children.iter().copied());
            match n.kind {
                k if k.is_type() => types += 1,
                DeclKind::Func | DeclKind::Init | DeclKind::Subscript | DeclKind::Macro => funcs += 1,
                DeclKind::Var => props += 1,
                DeclKind::Case => cases += 1,
                DeclKind::Extension => exts += 1,
                _ => {}
            }
        }
        let mut parts = Vec::new();
        let mut add = |n: usize, one: &str, many: &str| {
            if n > 0 {
                parts.push(format!("{} {}", n, if n == 1 { one } else { many }));
            }
        };
        add(types, "type", "types");
        add(funcs, "function", "functions");
        add(props, "property", "properties");
        add(cases, "case", "cases");
        add(exts, "extension", "extensions");
        if parts.is_empty() { "No public declarations".into() } else { parts.join(", ") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Apple Swift version 6.4.2 effective-5.10 (swiftlang-6.4.2.1.4 clang-2100.4.1.1)
// swift-module-flags: -target arm64-apple-tvos17.0 -enable-objc-interop -enable-library-evolution -language-mode 5 -user-module-version 3605.24.1 -module-name Speech
public import AVFoundation
@_exported public import Speech
public import Swift
@available(tvOS 17.0, *)
public struct SpeechAnalyzer : Swift.Sendable {
  /// Makes an analyser.
  public init(modules: [any Speech.SpeechModule]) async throws
  public var modules: [any Speech.SpeechModule] {
    get async
  }
  @inlinable public func count() -> Swift.Int {
    let x = "}{"
    return modules.count + x.count
  }
  public enum State : Swift.Equatable {
    case idle, running(Swift.Int)
    case done
  }
  #if compiler(>=5.3) && $NonescapableTypes
  public func newer() -> Swift.Int
  #else
  public func older() -> Swift.Int
  #endif
  @available(tvOS, unavailable)
  public func hidden() { }
  @available(*, deprecated, message: "Use count()")
  public static func oldCount(
    of x: Swift.Int
  ) -> Swift.Int
}
@available(tvOS 18.0, *)
extension Speech.SpeechAnalyzer : Swift.CustomStringConvertible {
  public var description: Swift.String { get }
}
extension AVFoundation.AVAudioPCMBuffer {
  public func trimmed() -> AVFoundation::AVAudioPCMBuffer
}
public typealias Callback = (Swift.String) -> Swift.Void
public func freeFunction<T>(_ t: T) where T : Swift.Hashable
"#;

    fn names(o: &Outline, i: usize) -> Vec<String> {
        o.nodes[i].children.iter().map(|&c| o.nodes[c].name.clone()).collect()
    }

    #[test]
    fn header_flags() {
        let f = flags_of(SAMPLE);
        assert_eq!(f.module_name.as_deref(), Some("Speech"));
        assert_eq!(f.target.as_deref(), Some("arm64-apple-tvos17.0"));
        assert_eq!(f.language_mode.as_deref(), Some("5"));
        assert_eq!(f.module_version.as_deref(), Some("3605.24.1"));
        assert!(f.library_evolution);
        assert_eq!(short_compiler(f.compiler.as_deref().unwrap()), "Swift 6.4.2");
    }

    #[test]
    fn outline_of_an_interface() {
        let f = flags_of(SAMPLE);
        let o = outline(SAMPLE, &f);
        assert_eq!(o.imports, vec!["AVFoundation", "Swift"]);
        // Types first, then foreign extensions, typealiases, free functions.
        assert_eq!(names(&o, 0), vec!["SpeechAnalyzer", "AVAudioPCMBuffer", "Callback", "freeFunction"]);
        let sa = o.nodes[0].children[0];
        let n = &o.nodes[sa];
        assert_eq!(n.kind, DeclKind::Struct);
        assert_eq!(n.since.as_deref(), Some("17.0"));
        assert_eq!(n.shown, "SpeechAnalyzer : Sendable");
        assert_eq!(n.also, vec!["CustomStringConvertible"]);
        let buffer = o.nodes[0].children[1];
        assert_eq!(o.nodes[o.nodes[buffer].children[0]].shown, "trimmed() -> AVAudioPCMBuffer");
        // The body of count() is skipped, the #else branch dropped, the unavailable one hidden,
        // and the extension's member joins the type.
        assert_eq!(names(&o, sa), vec!["init", "modules", "count", "State", "newer", "oldCount", "description"]);
        let init = o.nodes[sa].children[0];
        assert_eq!(o.nodes[init].doc.as_deref(), Some("Makes an analyser."));
        assert_eq!(o.nodes[init].shown, "init(modules: [any SpeechModule]) async throws");
        let old = o.nodes[sa].children[5];
        assert!(o.nodes[old].deprecated);
        assert_eq!(o.nodes[old].shown, "oldCount( of x: Int ) -> Int");
        let state = o.nodes[sa].children[3];
        assert_eq!(names(&o, state), vec!["idle", "running", "done"]);
        assert_eq!(o.nodes[o.nodes[state].children[1]].shown, "running(Int)");
        assert_eq!(o.unavailable, 1);
        assert_eq!(o.earliest.as_deref(), Some("17.0"));
        let desc = o.nodes[sa].children[6];
        assert_eq!(o.nodes[desc].depth, 2);
        assert_eq!(o.counts(), "2 types, 6 functions, 2 properties, 3 cases, 1 extension");
    }

    #[test]
    fn triples() {
        let t = Target::parse("arm64e-apple-ios14.0-macabi").unwrap();
        assert_eq!((t.arch.as_str(), t.platform(), t.version.as_deref()), ("arm64e", "Mac Catalyst".to_string(), Some("14.0")));
        assert_eq!(Target::parse("x86_64-apple-tvos-simulator").unwrap().platform(), "tvOS Simulator");
        assert_eq!(split_name("arm64-apple-tvos.private.swiftinterface"), Some(("arm64-apple-tvos", "private interface")));
        assert_eq!(split_name("Project"), None);
        assert!(looks_like_triple("arm64-apple-tvos27.2"));
        assert!(!looks_like_triple("apple-public"));
        assert!(looks_like_sdk("AppleTVOS27.2"));
        assert_eq!(dependency_name("usr/lib/swift/AVFoundation.swiftmodule").as_deref(), Some("AVFoundation"));
        assert_eq!(dependency_name("System/Library/Frameworks/Speech.framework/Headers").as_deref(), Some("Speech"));
    }

    #[test]
    fn availability_forms() {
        assert_eq!(availability(&["@available(iOS 13.0, tvOS 13.1, *)"], "tvOS"), (Some("13.1".into()), false, false));
        assert_eq!(availability(&["@available(tvOS, introduced: 10.0, deprecated: 15.0, message: \"x\")"], "tvOS"), (Some("10.0".into()), true, false));
        assert_eq!(availability(&["@available(macOS, unavailable)"], "tvOS"), (None, false, false));
        assert_eq!(availability(&["@available(tvOS, unavailable)"], "tvOS"), (None, false, true));
        assert_eq!(availability(&["@available(*, unavailable)"], "tvOS"), (None, false, true));
        assert_eq!(availability(&["@available(anyAppleOS 26, *)"], "tvOS"), (Some("26".into()), false, false));
        assert_eq!(availability(&["@available(anyAppleOS, deprecated: 27, message: \"x\")"], "tvOS"), (None, true, false));
        assert_eq!(drop_selectors("Set<SpeechTranscriber.Speech::Option>, Swift::Int"), "Set<SpeechTranscriber.Option>, Int");
    }

    /// A tiny bitstream writer, enough to make a compiled module's header for the tests.
    struct W {
        bytes: Vec<u8>,
        bit: usize,
    }
    impl W {
        fn put(&mut self, v: u64, n: usize) {
            for k in 0..n {
                if self.bit % 8 == 0 {
                    self.bytes.push(0);
                }
                if (v >> k) & 1 == 1 {
                    *self.bytes.last_mut().unwrap() |= 1 << (self.bit % 8);
                }
                self.bit += 1;
            }
        }
        fn vbr(&mut self, mut v: u64, n: usize) {
            let hi = 1u64 << (n - 1);
            loop {
                if v < hi {
                    self.put(v, n);
                    return;
                }
                self.put((v & (hi - 1)) | hi, n);
                v >>= n - 1;
            }
        }
        fn align(&mut self) {
            while self.bit % 32 != 0 {
                self.put(0, 1);
            }
        }
    }

    /// A module header: a control block with an abbreviated blob record (the compiler), an
    /// unabbreviated char record (the target), and an input block naming the interface.
    fn sample_module() -> Vec<u8> {
        let mut w = W { bytes: MODULE_MAGIC.to_vec(), bit: 32 };
        let block = |w: &mut W, id: u64, body: &dyn Fn(&mut W)| {
            w.put(1, 2); // ENTER_SUBBLOCK at the top's width
            w.vbr(id, 8);
            w.vbr(3, 4); // abbrev width 3
            w.align();
            let len_at = w.bytes.len();
            w.put(0, 32);
            let start = w.bytes.len();
            body(w);
            w.put(0, 3); // END_BLOCK
            w.align();
            let words = ((w.bytes.len() - start) / 4) as u32;
            w.bytes[len_at..len_at + 4].copy_from_slice(&words.to_le_bytes());
        };
        // A block the reader should skip.
        block(&mut w, 11, &|w| {
            w.put(3, 3);
            w.vbr(1, 6);
            w.vbr(1, 6);
            w.vbr(5, 6);
        });
        block(&mut w, 9, &|w| {
            // DEFINE_ABBREV: [literal 1, blob]
            w.put(2, 3);
            w.vbr(2, 5);
            w.put(1, 1);
            w.vbr(1, 8);
            w.put(0, 1);
            w.put(5, 3);
            // The record, abbreviation 4.
            w.put(4, 3);
            let s = b"6.4.2(5.10)/Apple Swift version 6.4.2 (swiftlang-6.4.2.1.9 clang-2100.4.1.1)";
            w.vbr(s.len() as u64, 6);
            w.align();
            for &c in s {
                w.put(c as u64, 8);
            }
            w.align();
            // UNABBREV_RECORD: code 3, the target as characters.
            let t = b"arm64-apple-tvos27.2";
            w.put(3, 3);
            w.vbr(3, 6);
            w.vbr(t.len() as u64, 6);
            for &c in t {
                w.vbr(c as u64, 6);
            }
        });
        block(&mut w, 10, &|w| {
            for s in [&b"System/Library/Frameworks/Speech.framework/Modules/Speech.swiftmodule/arm64-apple-tvos.swiftinterface"[..], b"usr/lib/swift/AVFoundation.swiftmodule", b"System/Library/Frameworks/Speech.framework/Headers"] {
                w.put(3, 3);
                w.vbr(7, 6);
                w.vbr(s.len() as u64, 6);
                for &c in s {
                    w.vbr(c as u64, 6);
                }
            }
        });
        w.bytes
    }

    #[test]
    fn module_header() {
        let h = header_of(&sample_module()).unwrap();
        assert_eq!(h.compiler.as_deref(), Some("Apple Swift version 6.4.2 (swiftlang-6.4.2.1.9 clang-2100.4.1.1)"));
        assert_eq!(h.target.as_deref(), Some("arm64-apple-tvos27.2"));
        assert_eq!(h.from_interface.as_deref(), Some("System/Library/Frameworks/Speech.framework/Modules/Speech.swiftmodule/arm64-apple-tvos.swiftinterface"));
        assert_eq!(h.depends, vec!["AVFoundation"]);
        assert!(header_of(b"not a module at all").is_err());
    }

    #[test]
    fn prebuilt_module_finds_its_sdk_interface() {
        let root = std::env::temp_dir().join(format!("filescape-swiftmod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = root.join("Xcode.app/Contents/Developer");
        let module = dev.join("Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/appletvos/prebuilt-modules/27.2/Speech.swiftmodule");
        std::fs::create_dir_all(&module).unwrap();
        std::fs::write(module.join("arm64-apple-tvos.swiftmodule"), sample_module()).unwrap();
        std::fs::write(module.join("arm64e-apple-tvos.swiftmodule"), sample_module()).unwrap();
        let sdk_mod = dev.join("Platforms/AppleTVOS.platform/Developer/SDKs/AppleTVOS.sdk/System/Library/Frameworks/Speech.framework/Modules/Speech.swiftmodule");
        std::fs::create_dir_all(&sdk_mod).unwrap();
        std::fs::write(sdk_mod.join("arm64-apple-tvos.swiftinterface"), SAMPLE).unwrap();
        let m = read(&module).unwrap();
        assert_eq!(m.slices.len(), 2);
        assert_eq!(m.slices[0].triple, "arm64-apple-tvos");
        assert_eq!(m.slices[1].target.as_deref(), Some("arm64-apple-tvos27.2"));
        assert!(m.interfaces[0].from_sdk);
        assert!(m.outline.is_some());
        let fact = |k: &str| m.facts.iter().find(|f| f.0 == k).map(|f| f.1.clone());
        assert_eq!(fact("Platform").as_deref(), Some("tvOS"));
        assert_eq!(fact("Architectures").as_deref(), Some("arm64, arm64e"));
        assert_eq!(fact("Swift").as_deref(), Some("Swift 6.4.2"));
        // Without the SDK: the summary alone.
        std::fs::remove_dir_all(dev.join("Platforms")).unwrap();
        let m = read(&module).unwrap();
        assert!(m.outline.is_none() && m.interfaces.is_empty());
        assert_eq!(m.facts.iter().find(|f| f.0 == "Interface").map(|f| f.1.as_str()), Some("None: compiled module only"));
        assert_eq!(m.facts.iter().find(|f| f.0 == "Depends on").map(|f| f.1.as_str()), Some("AVFoundation"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Real modules, when `FILESCAPE_SWIFT_SAMPLES` points at a folder of them.
    #[test]
    fn real_samples() {
        let Ok(dir) = std::env::var("FILESCAPE_SWIFT_SAMPLES") else { return };
        let mut stack = vec![PathBuf::from(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if claims(&p) {
                    let t = std::time::Instant::now();
                    let m = read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
                    eprintln!("{} ({:?})", p.display(), t.elapsed());
                    for f in &m.facts {
                        eprintln!("  {}: {}", f.0, f.1);
                    }
                    if let Some(h) = &m.header {
                        eprintln!("  header: {h:?}");
                    }
                } else if p.is_dir() {
                    stack.push(p);
                }
            }
        }
    }
}
