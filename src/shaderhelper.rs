//! Drawing shaders, in a separate helper process (`filescape --shader-worker`) so a shader
//! that crashes the graphics driver or never finishes takes down the helper, not Filescape.
//!
//! The helper reads requests on stdin and answers on stdout, each a little-endian u32 length
//! and JSON, an answer with a picture followed by its RGBA bytes. It checks every shader with
//! naga before handing it to wgpu, draws at most 1024 × 1024, measures a tiny draw first and
//! refuses (or shrinks) a shader that would be too slow, and Filescape stops it when an answer
//! takes too long. A process boundary can't stop a shader from hanging the graphics chip
//! itself: the system's GPU watchdog (TDR on Windows, the GPU restart on macOS and Linux) is
//! the last line, which is why nothing is drawn until the user asks.
//!
//! The helper knows nothing of the language a shader was written in: it gets GLSL 450 (from
//! [`crate::shaderrun::adapt`]) or WGSL, turns it into a naga module, and works from the
//! module's own description of its inputs, so another language only needs a front end.

use crate::shaderrun::{Role, View};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// The largest picture drawn, each way.
pub const MAX_SIDE: u32 = 1024;
/// How long one drawing may take before the helper is stopped.
const DRAW_TIMEOUT: Duration = Duration::from_secs(6);
/// How long the helper may take to start and open the graphics chip.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// Estimated drawing time above which the picture is made smaller.
const BUDGET_MS: f64 = 1500.0;

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Request {
    /// A shader to draw next. `lang` is "glsl" (a GLSL 450 fragment stage), "glsl-vertex" or "wgsl".
    Load {
        lang: String,
        source: String,
        defaults: Vec<(String, Vec<f32>)>,
        /// Pictures for its textures, by binding name: width and height. Their RGBA pixels
        /// follow the message, in order.
        #[serde(default)]
        textures: Vec<(String, u32, u32)>,
    },
    /// Values the user set for the loaded shader's inputs, by name (replacing any set before).
    Set(Vec<(String, Vec<f32>)>),
    Draw(Draw),
}

/// One of the shader's own inputs that the user could change: a number or a short vector the
/// preview filled in, from the file's default or made up (not time, picture size and the like).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Tunable {
    pub name: String,
    pub value: Vec<f32>,
    /// Given a made-up value (the file gives none).
    pub made_up: bool,
}

/// One picture of the loaded shader.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Draw {
    pub view: View,
    pub width: u32,
    pub height: u32,
    /// Seconds, for shaders that move.
    pub time: f32,
    /// The camera, for the 3D view: turn and tilt (radians) and zoom (1 is the standard view).
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    /// The camera moved sideways and up, in units of the object's size.
    #[serde(default)]
    pub pan: [f32; 2],
    #[serde(default)]
    pub shape: crate::shadergeom::Shape,
    #[serde(default)]
    pub lighting: Lighting,
    /// Lines over the object's surface, showing its mesh.
    #[serde(default)]
    pub wireframe: bool,
    /// Without the shader, to compare: the picture it filters, or the reference object as it
    /// is, unmoved and in clay.
    #[serde(default)]
    pub before: bool,
}

impl Draw {
    pub const YAW: f32 = 0.5;
    pub const PITCH: f32 = 0.25;
    pub const TIME: f32 = 2.0;

    pub fn new(view: View, width: u32, height: u32) -> Draw {
        Draw { view, width, height, time: Draw::TIME, yaw: Draw::YAW, pitch: Draw::PITCH, zoom: 1.0, pan: [0.0; 2], shape: Default::default(), lighting: Default::default(), wireframe: false, before: false }
    }
}

/// How the 3D view is lit.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lighting {
    /// Warm key, cool fill and a rim, on grey: the usual look-development studio.
    #[default]
    Studio,
    /// High warm sun and a blue sky.
    Outdoor,
    /// Soft and even, to judge colour.
    Neutral,
    /// One hard key and a bright rim on black, to judge shape and highlights.
    HighContrast,
}

impl Lighting {
    pub const ALL: [Lighting; 4] = [Lighting::Studio, Lighting::Outdoor, Lighting::Neutral, Lighting::HighContrast];

    pub fn label(self) -> &'static str {
        match self {
            Lighting::Studio => "Studio",
            Lighting::Outdoor => "Outdoor",
            Lighting::Neutral => "Neutral",
            Lighting::HighContrast => "High contrast",
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Answer {
    pub error: Option<String>,
    pub width: u32,
    pub height: u32,
    pub ms: f32,
    /// Inputs given made-up reference values, by name.
    pub reference: Vec<String>,
    /// Other things to know ("Drawn smaller: it's slow on this graphics chip").
    pub notes: Vec<String>,
    /// The graphics chip, on the first answer.
    pub adapter: Option<String>,
    /// Inputs the user could change, with the values used.
    #[serde(default)]
    pub params: Vec<Tunable>,
}

fn write_msg(w: &mut impl Write, json: &[u8], extra: &[u8]) -> std::io::Result<()> {
    w.write_all(&(json.len() as u32).to_le_bytes())?;
    w.write_all(json)?;
    w.write_all(extra)?;
    w.flush()
}

fn read_msg(r: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > 64 << 20 {
        return Err(std::io::Error::other("message too long"));
    }
    let mut buf = vec![0; n];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

// ---- The app's side ----

/// A picture for one of a shader's textures, by the texture's name: RGBA, at most
/// [`TEXTURE_SIDE`] each way.
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The largest texture picture sent to the helper, each way.
pub const TEXTURE_SIDE: u32 = 1024;
/// The most texture pictures sent with one shader.
const TEXTURES_MAX: usize = 8;

/// A drawn picture.
pub struct Drawn {
    pub image: image::RgbaImage,
    pub answer: Answer,
}

struct Helper {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    rx: mpsc::Receiver<std::io::Result<(Answer, Vec<u8>)>>,
    adapter: String,
    /// What's loaded: a hash of the source and defaults.
    loaded: Option<u64>,
    /// The values set for it, as sent.
    set: Vec<(String, Vec<f32>)>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn() -> Result<Helper, String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("--shader-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Couldn't start the shader helper: {e}"))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let mut stdout = child.stdout.take().ok_or("no stdout")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let msg = read_msg(&mut stdout).and_then(|json| {
                let a: Answer = serde_json::from_slice(&json).map_err(std::io::Error::other)?;
                let n = if a.error.is_none() { a.width as usize * a.height as usize * 4 } else { 0 };
                let mut px = vec![0; n];
                stdout.read_exact(&mut px)?;
                Ok((a, px))
            });
            let end = msg.is_err();
            if tx.send(msg).is_err() || end {
                break;
            }
        }
    });
    let mut h = Helper { child, stdin, rx, adapter: String::new(), loaded: None, set: Vec::new() };
    match h.rx.recv_timeout(START_TIMEOUT) {
        Ok(Ok((a, _))) => match a.error {
            Some(e) => Err(e),
            None => {
                h.adapter = a.adapter.unwrap_or_default();
                Ok(h)
            }
        },
        Ok(Err(_)) => Err("The shader helper stopped while starting (no graphics chip it can use?)".into()),
        Err(_) => Err("The shader helper took too long to start, so it was stopped".into()),
    }
}

impl Helper {
    fn call(&mut self, req: &Request, timeout: Duration) -> Result<(Answer, Vec<u8>), String> {
        self.call_with(req, &[], timeout)
    }

    /// A request, with bytes after it (texture pictures for a Load).
    fn call_with(&mut self, req: &Request, extra: &[u8], timeout: Duration) -> Result<(Answer, Vec<u8>), String> {
        let json = serde_json::to_vec(req).map_err(|e| e.to_string())?;
        write_msg(&mut self.stdin, &json, extra).map_err(|_| "The shader helper stopped".to_string())?;
        match self.rx.recv_timeout(timeout) {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(_)) => Err("The shader helper stopped while drawing (the shader may have crashed the graphics driver)".into()),
            Err(_) => Err(format!("Drawing took longer than {} seconds, so it was stopped", timeout.as_secs())),
        }
    }
}

/// The one helper: started when first needed, kept for the next drawing, stopped after a
/// failure. One drawing at a time.
static HELPER: std::sync::Mutex<Option<Helper>> = std::sync::Mutex::new(None);

/// Draw `source` (GLSL 450 or WGSL). Blocks: call from a worker thread.
/// Draw `source` as `d`, with the user's values for its inputs in `set` (by name).
/// `textures`: pictures for its textures, by name (others get the reference picture).
pub fn draw(lang: &str, source: &str, defaults: &[(String, Vec<f32>)], set: &[(String, Vec<f32>)], textures: &[Texture], d: Draw) -> Result<Drawn, String> {
    let textures: Vec<&Texture> = textures.iter().filter(|t| t.width.max(t.height) <= TEXTURE_SIDE && t.width > 0 && t.height > 0 && t.rgba.len() == (t.width * t.height * 4) as usize).take(TEXTURES_MAX).collect();
    if source.len() > crate::shaderrun::SOURCE_MAX {
        return Err("Too much source to draw (over 256 KB with its includes)".into());
    }
    let mut guard = HELPER.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(spawn()?);
    }
    let h = guard.as_mut().unwrap();
    let key = {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        (lang, source).hash(&mut s);
        format!("{defaults:?}").hash(&mut s);
        for t in &textures {
            (&t.name, t.width, t.height, &t.rgba[..t.rgba.len().min(4096)], &t.rgba[t.rgba.len().saturating_sub(4096)..]).hash(&mut s);
        }
        s.finish()
    };
    let result = (|| {
        if h.loaded != Some(key) {
            h.loaded = None;
            let sizes = textures.iter().map(|t| (t.name.clone(), t.width, t.height)).collect();
            let pixels: Vec<u8> = textures.iter().flat_map(|t| t.rgba.iter().copied()).collect();
            let (a, _) = h.call_with(&Request::Load { lang: lang.into(), source: source.into(), defaults: defaults.to_vec(), textures: sizes }, &pixels, DRAW_TIMEOUT)?;
            if let Some(e) = a.error {
                return Err(e);
            }
            h.loaded = Some(key);
            h.set.clear();
        }
        if h.set != set {
            let (a, _) = h.call(&Request::Set(set.to_vec()), DRAW_TIMEOUT)?;
            if let Some(e) = a.error {
                return Err(e);
            }
            h.set = set.to_vec();
        }
        let (mut a, px) = h.call(&Request::Draw(d), DRAW_TIMEOUT)?;
        if let Some(e) = a.error {
            return Err(e);
        }
        let image = image::RgbaImage::from_raw(a.width, a.height, px).ok_or("A picture of the wrong size came back")?;
        a.adapter = Some(h.adapter.clone());
        Ok(Drawn { image, answer: a })
    })();
    if let Err(e) = &result
        && (e.contains("stopped") || e.contains("longer than"))
    {
        *guard = None; // killed on drop; a fresh one next time
    }
    result
}

/// `filescape --shader-worker`: be the helper, then exit.
pub fn serve_if_asked() {
    if std::env::args_os().nth(1).is_none_or(|a| a != "--shader-worker") {
        return;
    }
    let code = match std::panic::catch_unwind(worker) {
        Ok(()) => 0,
        Err(_) => 3,
    };
    std::process::exit(code);
}

// ---- The helper's side ----

use wgpu::util::DeviceExt;

fn worker() {
    let mut out = std::io::stdout().lock();
    let mut inp = std::io::stdin().lock();
    let reply = |out: &mut std::io::StdoutLock, a: &Answer, px: &[u8]| {
        let json = serde_json::to_vec(a).unwrap_or_default();
        let _ = write_msg(out, &json, px);
    };
    let gpu = match Gpu::open() {
        Ok(g) => g,
        Err(e) => {
            reply(&mut out, &Answer { error: Some(e), ..Default::default() }, &[]);
            return;
        }
    };
    reply(&mut out, &Answer { adapter: Some(gpu.name.clone()), ..Default::default() }, &[]);
    let mut program: Option<Program> = None;
    while let Ok(msg) = read_msg(&mut inp) {
        let req: Request = match serde_json::from_slice(&msg) {
            Ok(r) => r,
            Err(e) => {
                reply(&mut out, &Answer { error: Some(e.to_string()), ..Default::default() }, &[]);
                continue;
            }
        };
        match req {
            Request::Load { lang, source, defaults, textures } => {
                program = None;
                // The pictures follow the message; read them all, even ones that are refused.
                let mut pics = Vec::new();
                let mut bad = textures.len() > TEXTURES_MAX;
                for (name, w, h) in textures.into_iter().take(TEXTURES_MAX) {
                    if w == 0 || h == 0 || w.max(h) > TEXTURE_SIDE {
                        bad = true;
                        break;
                    }
                    let mut px = vec![0u8; (w * h * 4) as usize];
                    if inp.read_exact(&mut px).is_err() {
                        return;
                    }
                    pics.push(Texture { name, width: w, height: h, rgba: px });
                }
                if bad {
                    // The stream can't be trusted past a bad size: stop, and be started again.
                    return;
                }
                match Program::load(&gpu, &lang, &source, defaults) {
                    Ok(mut p) => {
                        p.textures = pics;
                        program = Some(p);
                        reply(&mut out, &Answer::default(), &[]);
                    }
                    Err(e) => reply(&mut out, &Answer { error: Some(e), ..Default::default() }, &[]),
                }
            }
            Request::Set(values) => match program.as_mut() {
                None => reply(&mut out, &Answer { error: Some("Nothing loaded".into()), ..Default::default() }, &[]),
                Some(p) => {
                    p.set = values.into_iter().take(256).collect();
                    reply(&mut out, &Answer::default(), &[]);
                }
            },
            Request::Draw(d) => match program.as_mut() {
                None => reply(&mut out, &Answer { error: Some("Nothing loaded".into()), ..Default::default() }, &[]),
                Some(p) => match p.draw(&gpu, d) {
                    Ok((a, px)) => reply(&mut out, &a, &px),
                    Err(e) => reply(&mut out, &Answer { error: Some(e), ..Default::default() }, &[]),
                },
            },
        }
    }
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    scene: Scene,
}

impl Gpu {
    fn open() -> Result<Gpu, String> {
        let inst = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("No graphics chip to draw shaders on ({e})"))?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("shader previews"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| format!("The graphics chip refused ({e})"))?;
        let scene = Scene::new(&device, &queue);
        Ok(Gpu { device, queue, name: format!("{} ({:?})", info.name.trim(), info.backend), scene })
    }
}

/// A loaded shader: its module and what its bindings and inputs need.
struct Program {
    module: naga::Module,
    entry: String,
    inputs: Vec<crate::shaderrun::Input>,
    outputs: Vec<u32>,
    defaults: Vec<(String, Vec<f32>)>,
    /// Values the user set, which win over the defaults.
    set: Vec<(String, Vec<f32>)>,
    /// Bind groups the shader uses, and a free one for the 3D view's camera.
    camera_group: u32,
    /// The fastest a 64 × 64 picture was drawn, once measured.
    probe_ms: Option<f64>,
    /// Pictures for its textures, by name.
    textures: Vec<Texture>,
    /// A vertex stage that moves the reference object. Without a fragment stage of its own
    /// (`entry` empty), the surface is drawn in Filescape's clay.
    vertex: Option<VertexStage>,
}

#[derive(Clone)]
struct VertexStage {
    entry: String,
    ins: Vec<crate::shaderrun::Input>,
    /// Where it passes on texture coordinates, and how many, for the clay's checker.
    uv_out: Option<(u32, u32)>,
}

impl Program {
    fn load(gpu: &Gpu, lang: &str, source: &str, defaults: Vec<(String, Vec<f32>)>) -> Result<Program, String> {
        let _ = gpu;
        if source.len() > crate::shaderrun::SOURCE_MAX {
            return Err("Too much source".into());
        }
        let glsl = |stage| naga::front::glsl::Frontend::default().parse(&naga::front::glsl::Options::from(stage), source).map_err(|e| e.errors.first().map(|e| e.kind.to_string()).unwrap_or_default());
        let module = match lang {
            "glsl" => glsl(naga::ShaderStage::Fragment)?,
            "glsl-vertex" => glsl(naga::ShaderStage::Vertex)?,
            "wgsl" => naga::front::wgsl::parse_str(source).map_err(|e| e.message().to_string())?,
            other => return Err(format!("Can't draw {other}")),
        };
        crate::shaderrun::validate(&module).map_err(|e| e.0)?;
        let mut used = [false; 4];
        for (_, g) in module.global_variables.iter() {
            if let Some(b) = &g.binding {
                if b.group >= 3 {
                    return Err("It uses more bind groups than the preview supplies".into());
                }
                used[b.group as usize] = true;
                match g.space {
                    naga::AddressSpace::Uniform | naga::AddressSpace::Handle => {}
                    naga::AddressSpace::Storage { access } if !access.contains(naga::StorageAccess::STORE) => {}
                    _ => return Err(format!("It needs a kind of input the preview doesn't supply ({:?})", g.space)),
                }
            } else if matches!(g.space, naga::AddressSpace::Immediate) {
                return Err("It uses push constants, which the preview doesn't supply".into());
            }
        }
        // A vertex stage that takes a mesh moves the reference object; one that takes none
        // just covers the frame for its fragment stage, which is drawn as usual.
        let vertex = crate::shaderrun::mesh_vertex_entry(&module).map(|ep| {
            let ins = crate::shaderrun::vertex_inputs(&module, ep);
            let uv_out = crate::shaderrun::vertex_outputs(&module, ep).into_iter().find(|o| o.role == Role::Uv && o.size >= 2).map(|o| (o.location, o.size));
            VertexStage { entry: ep.name.clone(), ins, uv_out }
        });
        if let Some(v) = &vertex
            && let Some(i) = v.ins.iter().find(|i| i.size == 0)
        {
            return Err(format!("Its vertex input {} isn't made of floats, which the reference objects supply", i.name));
        }
        let ep = module.entry_points.iter().find(|e| e.stage == naga::ShaderStage::Fragment);
        let ep = match (ep, &vertex) {
            (Some(ep), _) => ep,
            (None, Some(v)) => {
                let (entry, camera_group) = (String::new(), 3);
                return Ok(Program { module, entry, inputs: Vec::new(), outputs: vec![0], defaults, set: Vec::new(), camera_group, probe_ms: None, vertex: Some(v.clone()), textures: Vec::new() });
            }
            (None, None) => return Err("No fragment stage".into()),
        };
        let inputs = if vertex.is_some() { Vec::new() } else { crate::shaderrun::fragment_inputs(&module, ep) };
        if let Some(i) = inputs.iter().find(|i| i.role == Role::Unknown || i.size == 0) {
            return Err(format!("It takes an input Filescape can't supply: {}", i.name));
        }
        let mut outputs = Vec::new();
        if let Some(r) = &ep.function.result {
            let mut add = |b: &Option<naga::Binding>, ty: naga::Handle<naga::Type>| {
                if let Some(naga::Binding::Location { location, .. }) = b {
                    let ok = matches!(module.types[ty].inner, naga::TypeInner::Vector { size: naga::VectorSize::Quad, scalar } if scalar.kind == naga::ScalarKind::Float);
                    outputs.push(if ok { *location } else { u32::MAX });
                }
            };
            match &module.types[r.ty].inner {
                naga::TypeInner::Struct { members, .. } => members.iter().for_each(|m| add(&m.binding, m.ty)),
                _ => add(&r.binding, r.ty),
            }
        }
        if outputs.is_empty() {
            return Err("It writes no colour".into());
        }
        if outputs.contains(&u32::MAX) {
            return Err("Its colour output isn't four floats (vec4), which the preview needs".into());
        }
        let camera_group = 3;
        let entry = ep.name.clone();
        Ok(Program { module, entry, inputs, outputs, defaults, set: Vec::new(), camera_group, probe_ms: None, vertex, textures: Vec::new() })
    }

    fn draw(&mut self, gpu: &Gpu, d: Draw) -> Result<(Answer, Vec<u8>), String> {
        let mut notes = Vec::new();
        TUNABLES.with(|t| t.borrow_mut().clear());
        let (mut w, mut h) = (d.width.clamp(16, MAX_SIDE), d.height.clamp(16, MAX_SIDE));
        // A tiny drawing first: a shader too slow for this chip is drawn smaller, or not at all.
        let d = if self.vertex.is_some() { Draw { view: View::Object, ..d } } else { d };
        if d.before {
            // Cheap, so never made smaller.
            let px = match d.view {
                View::Object => self.object(gpu, w, h, 16, d, &mut Vec::new())?,
                View::Flat | View::Filter => before_picture(self.textures.first(), w, h),
            };
            return Ok((Answer { error: None, width: w, height: h, ms: 0.0, reference: Vec::new(), notes: Vec::new(), adapter: None, params: Vec::new() }, px));
        }
        if self.probe_ms.is_none() {
            let mut reference = Vec::new();
            // Twice: the first drawing also pays for setting up.
            let mut best = f64::MAX;
            for _ in 0..2 {
                if self.vertex.is_some() {
                    self.object(gpu, 64, 64, 64, Draw { width: 64, height: 64, wireframe: false, ..d }, &mut reference)?;
                } else {
                    self.flat(gpu, 64, 64, d.time, &mut reference, None)?;
                }
                best = best.min(LAST_GPU_MS.with(|c| c.get()));
                if best > BUDGET_MS {
                    break;
                }
            }
            self.probe_ms = Some(best);
        }
        let probe = self.probe_ms.unwrap_or(0.0).max(0.01);
        if probe > BUDGET_MS {
            return Err(format!("It's too slow to draw safely on this graphics chip ({probe:.0} ms for a 64 × 64 picture)"));
        }
        // On the object a shader either runs on its surface (as many pixels as the frame, with
        // multisampling) or draws a square picture that's wrapped on (shrunk if it's slow; the
        // studio around it is Filescape's own and cheap).
        let direct = self.direct();
        if self.vertex.is_some() {
            notes.push(if self.entry.is_empty() { "Its vertex stage moves the reference object, shown in clay: it has no fragment stage of its own".to_string() } else { "Its vertex stage moves the reference object".to_string() });
        }
        let mut wrap = 512u32;
        let est = if d.view == View::Object && !direct {
            let e = probe * (512.0 * 512.0) / (64.0 * 64.0);
            if e > BUDGET_MS {
                wrap = ((512.0 * (BUDGET_MS / e).sqrt()) as u32).max(32);
                notes.push(format!("Its picture drawn at {wrap} × {wrap} to wrap on: it's slow on this graphics chip"));
            }
            0.0
        } else if self.vertex.is_some() && self.entry.is_empty() {
            // Moving the object costs the same at any size; the clay on it is cheap.
            probe * 3.0
        } else {
            let passes = if d.view == View::Object { 2.0 } else { 1.0 };
            probe * passes * (w as f64 * h as f64) / (64.0 * 64.0)
        };
        if est > BUDGET_MS {
            let s = (BUDGET_MS / est).sqrt();
            w = ((w as f64 * s) as u32).max(32);
            h = ((h as f64 * s) as u32).max(32);
            notes.push(format!("Drawn at {w} × {h}: it's slow on this graphics chip"));
        }
        let t = Instant::now();
        let mut reference = Vec::new();
        let mut px = match d.view {
            View::Flat | View::Filter => self.flat(gpu, w, h, d.time, &mut reference, None)?,
            View::Object => self.object(gpu, w, h, wrap, d, &mut reference)?,
        };
        if over_checker(&mut px, w, d.view != View::Object) {
            notes.push("See-through parts shown over a checkerboard".into());
        }
        reference.sort();
        reference.dedup();
        let mut params: Vec<Tunable> = TUNABLES.with(|t| t.borrow().clone());
        let mut seen = std::collections::HashSet::new();
        params.retain(|p| seen.insert(p.name.clone()));
        Ok((Answer { error: None, width: w, height: h, ms: t.elapsed().as_secs_f32() * 1000.0, reference, notes, adapter: None, params }, px))
    }

    /// Whether it runs on the object itself (a vertex stage, or a fragment stage that reads
    /// normals or positions) rather than having its picture wrapped on.
    fn direct(&self) -> bool {
        self.vertex.is_some() || self.inputs.iter().any(|i| matches!(i.role, Role::Normal | Role::Position))
    }

    /// For a vertex stage: how the reference mesh's position, normal, texture coordinates and
    /// material flag reach its inputs.
    fn vertex_attributes(&self) -> Vec<wgpu::VertexAttribute> {
        let Some(v) = &self.vertex else { return Vec::new() };
        v.ins
            .iter()
            .map(|i| {
                let (format, offset) = match i.role {
                    Role::Position => (wgpu::VertexFormat::Float32x3, 0),
                    Role::Normal => (wgpu::VertexFormat::Float32x3, 12),
                    Role::Uv => (wgpu::VertexFormat::Float32x2, 24),
                    _ => (wgpu::VertexFormat::Float32, 32),
                };
                wgpu::VertexAttribute { format, offset, shader_location: i.location }
            })
            .collect()
    }

    /// The clay surface for a vertex stage with no fragment stage, and the wireframe, reading
    /// the scene at the camera's group.
    fn clay_wgsl(&self) -> String {
        let mut s = SCENE_WGSL.replace("@group(0)", &format!("@group({})", self.camera_group));
        let uv = self.vertex.as_ref().and_then(|v| v.uv_out);
        s.push_str("struct ClayIn { @builtin(position) p: vec4f,");
        if let Some((loc, n)) = uv {
            s.push_str(&format!(" @location({loc}) uv: {},", if n == 1 { "f32".to_string() } else { format!("vec{n}f") }));
        }
        s.push_str(" };\n@fragment fn fs_clay(i: ClayIn) -> @location(0) vec4f {\n");
        match uv {
            Some(_) => s.push_str("  return clay(i.p, i.uv.xy, true);\n}\n"),
            None => s.push_str("  return clay(i.p, vec2f(0.0), false);\n}\n"),
        }
        s
    }

    /// The vertex shader that feeds this fragment shader: over the whole frame, or on a mesh.
    fn vertex_wgsl(&self, mesh: bool) -> String {
        let mut s = String::from("struct VOut { @builtin(position) pos: vec4f,\n");
        for (k, i) in self.inputs.iter().enumerate() {
            let ty = if i.size == 1 { "f32".to_string() } else { format!("vec{}f", i.size) };
            s.push_str(&format!("  @location({}) a{k}: {ty},\n", i.location));
        }
        s.push_str("};\n");
        let sw = |n: u32| match n {
            1 => ".x",
            2 => ".xy",
            3 => ".xyz",
            _ => "",
        };
        if mesh {
            s.push_str(&format!("struct Cam {{ view_proj: mat4x4f, eye: vec4f }};\n@group({}) @binding(0) var<uniform> cam: Cam;\n", self.camera_group));
            s.push_str("@vertex fn vs(@location(0) p: vec3f, @location(1) n: vec3f, @location(2) uv: vec2f, @location(3) m: f32) -> VOut {\n  var o: VOut;\n  o.pos = cam.view_proj * vec4f(p, 1.0);\n");
            for (k, i) in self.inputs.iter().enumerate() {
                let v = match i.role {
                    Role::Uv => "vec4f(uv, 0.0, 1.0)",
                    Role::Normal => "vec4f(n, 0.0)",
                    Role::Position => "vec4f(p, 1.0)",
                    _ => "vec4f(1.0)",
                };
                s.push_str(&format!("  o.a{k} = {v}{};\n", sw(i.size)));
            }
        } else {
            s.push_str("@vertex fn vs(@builtin(vertex_index) i: u32) -> VOut {\n  var o: VOut;\n  let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;\n  o.pos = vec4f(p, 0.0, 1.0);\n  let uv = vec2f(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);\n");
            for (k, i) in self.inputs.iter().enumerate() {
                let v = match i.role {
                    Role::Uv => "vec4f(uv, 0.0, 1.0)",
                    Role::Normal => "vec4f(0.0, 0.0, 1.0, 0.0)",
                    Role::Position => "vec4f(p, 0.0, 1.0)",
                    _ => "vec4f(1.0)",
                };
                s.push_str(&format!("  o.a{k} = {v}{};\n", sw(i.size)));
            }
        }
        s.push_str("  return o;\n}\n");
        s
    }

    /// Bind groups with reference resources for every binding the shader declares.
    /// `scene`: the studio's uniforms, given to a uniform named `sc` of type `Scene` (a material
    /// drawn in the studio, see [`crate::material`]).
    #[allow(clippy::too_many_arguments)]
    fn bindings(&self, gpu: &Gpu, w: u32, h: u32, time: f32, cam: Option<&Camera>, scene: Option<&[f32]>, reference: &mut Vec<String>, vis: wgpu::ShaderStages) -> (Vec<wgpu::BindGroupLayout>, Vec<wgpu::BindGroup>) {
        // The user's values first: the first found by name wins.
        let values: Vec<(String, Vec<f32>)> = self.set.iter().chain(&self.defaults).cloned().collect();
        let dev = &gpu.device;
        let mut layouter = naga::proc::Layouter::default();
        let _ = layouter.update(self.module.to_ctx());
        let mut groups: Vec<Vec<(wgpu::BindGroupLayoutEntry, Res)>> = vec![Vec::new(); 3];
        for (_, g) in self.module.global_variables.iter() {
            let Some(b) = &g.binding else { continue };
            let ty = &self.module.types[g.ty];
            let (kind, res) = match g.space {
                naga::AddressSpace::Uniform | naga::AddressSpace::Storage { .. } => {
                    let size = (layouter[g.ty].size as usize).max(16).div_ceil(16) * 16;
                    let mut bytes = vec![0u8; size + if matches!(g.space, naga::AddressSpace::Storage { .. }) { 4096 } else { 0 }];
                    let studio = g.name.as_deref() == Some("sc") && ty.name.as_deref() == Some("Scene");
                    match scene.filter(|_| studio) {
                        Some(f) => {
                            let b = bytemuck_f32(f);
                            let n = b.len().min(bytes.len());
                            bytes[..n].copy_from_slice(&b[..n]);
                        }
                        // Away from the studio (the cost probe), it's left dark.
                        None if studio => {}
                        None => fill(&self.module, g.ty, g.name.as_deref().unwrap_or(""), 0, &mut bytes, &Ctx { w, h, time, defaults: &values, cam }, reference),
                    }
                    let uniform = matches!(g.space, naga::AddressSpace::Uniform);
                    let usage = if uniform { wgpu::BufferUsages::UNIFORM } else { wgpu::BufferUsages::STORAGE };
                    let buf = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &bytes, usage });
                    let ty = wgpu::BindingType::Buffer { ty: if uniform { wgpu::BufferBindingType::Uniform } else { wgpu::BufferBindingType::Storage { read_only: true } }, has_dynamic_offset: false, min_binding_size: None };
                    (ty, Res::Buf(buf))
                }
                _ => match ty.inner {
                    naga::TypeInner::Sampler { comparison } => {
                        let s = if comparison { gpu.scene.compare_sampler.clone() } else { gpu.scene.sampler.clone() };
                        (wgpu::BindingType::Sampler(if comparison { wgpu::SamplerBindingType::Comparison } else { wgpu::SamplerBindingType::Filtering }), Res::Samp(s))
                    }
                    naga::TypeInner::Image { dim, arrayed, class } => {
                        let (view, vd) = match (dim, arrayed) {
                            (naga::ImageDimension::Cube, _) => (gpu.scene.cube.clone(), wgpu::TextureViewDimension::Cube),
                            (naga::ImageDimension::D3, _) => (gpu.scene.volume.clone(), wgpu::TextureViewDimension::D3),
                            (_, true) => (gpu.scene.picture_array.clone(), wgpu::TextureViewDimension::D2Array),
                            _ => (gpu.scene.picture.clone(), wgpu::TextureViewDimension::D2),
                        };
                        let given = (vd == wgpu::TextureViewDimension::D2).then(|| self.textures.iter().find(|t| g.name.as_deref().is_some_and(|n| n == t.name || n.strip_suffix("_fst") == Some(t.name.as_str())))).flatten();
                        if let Some(t) = given {
                            // A picture the file names, sent with the shader.
                            // With smaller copies, so it doesn't shimmer where it's small.
                            let (levels, data) = mips(t.width, t.height, &t.rgba);
                            let tex = dev.create_texture_with_data(
                                &gpu.queue,
                                &wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 }, mip_level_count: levels, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] },
                                Default::default(),
                                &data,
                            );
                            let ty = wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: vd, multisampled: false };
                            groups[b.group as usize].push((wgpu::BindGroupLayoutEntry { binding: b.binding, visibility: vis, ty, count: None }, Res::View(tex.create_view(&Default::default()))));
                            continue;
                        }
                        reference.push(format!("{} (the reference {})", g.name.as_deref().unwrap_or("texture").trim_end_matches("_fst"), if vd == wgpu::TextureViewDimension::Cube { "sky" } else { "picture" }));
                        let sample_type = match class {
                            naga::ImageClass::Sampled { kind: naga::ScalarKind::Float, multi: false } => wgpu::TextureSampleType::Float { filterable: true },
                            _ => wgpu::TextureSampleType::Float { filterable: true },
                        };
                        (wgpu::BindingType::Texture { sample_type, view_dimension: vd, multisampled: false }, Res::View(view))
                    }
                    _ => continue,
                },
            };
            groups[b.group as usize].push((wgpu::BindGroupLayoutEntry { binding: b.binding, visibility: vis, ty: kind, count: None }, res));
        }
        let mut layouts = Vec::new();
        let mut bgs = Vec::new();
        for g in &groups {
            let entries: Vec<_> = g.iter().map(|(e, _)| *e).collect();
            let l = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries });
            let res: Vec<wgpu::BindGroupEntry> = g
                .iter()
                .map(|(e, r)| wgpu::BindGroupEntry {
                    binding: e.binding,
                    resource: match r {
                        Res::Buf(b) => b.as_entire_binding(),
                        Res::View(v) => wgpu::BindingResource::TextureView(v),
                        Res::Samp(s) => wgpu::BindingResource::Sampler(s),
                    },
                })
                .collect();
            bgs.push(dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &l, entries: &res }));
            layouts.push(l);
        }
        (layouts, bgs)
    }

    fn fragment_module(&self, gpu: &Gpu) -> wgpu::ShaderModule {
        gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shader"), source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(self.module.clone())) })
    }

    fn targets(&self, format: wgpu::TextureFormat) -> Vec<Option<wgpu::ColorTargetState>> {
        let n = self.outputs.iter().copied().max().unwrap_or(0) as usize + 1;
        (0..n).map(|i| self.outputs.contains(&(i as u32)).then(|| format.into())).collect()
    }

    /// The shader over the whole frame, `w` × `h`: rows top first, GL's way up.
    fn flat(&self, gpu: &Gpu, w: u32, h: u32, time: f32, reference: &mut Vec<String>, into: Option<&wgpu::Texture>) -> Result<Vec<u8>, String> {
        let dev = &gpu.device;
        let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
        let vs = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(self.vertex_wgsl(false).into()) });
        let fs = self.fragment_module(gpu);
        let (layouts, bgs) = self.bindings(gpu, w, h, time, None, None, reference, wgpu::ShaderStages::FRAGMENT);
        let refs: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(Some).collect();
        let pl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &refs, immediate_size: 0 });
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let targets = self.targets(format);
        let pipe = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &vs, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &fs, entry_point: Some(&self.entry), targets: &targets, compilation_options: Default::default() }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let own;
        let tex = match into {
            Some(t) => t,
            None => {
                own = target(dev, w, h, 1, wgpu::TextureUsages::COPY_SRC);
                &own
            }
        };
        let extra: Vec<wgpu::Texture> = (1..targets.len()).map(|_| target(dev, w, h, 1, wgpu::TextureUsages::empty())).collect();
        let views: Vec<wgpu::TextureView> = std::iter::once(tex).chain(extra.iter()).map(|t| t.create_view(&Default::default())).collect();
        let mut enc = dev.create_command_encoder(&Default::default());
        {
            let atts: Vec<Option<wgpu::RenderPassColorAttachment>> = targets
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    t.as_ref().map(|_| wgpu::RenderPassColorAttachment {
                        view: &views[i],
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })
                })
                .collect();
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &atts, depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
            rp.set_pipeline(&pipe);
            for (i, g) in bgs.iter().enumerate() {
                rp.set_bind_group(i as u32, g, &[]);
            }
            rp.draw(0..3, 0..1);
        }
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(format!("The graphics chip refused it: {e}"));
        }
        if into.is_some() {
            gpu.queue.submit([enc.finish()]);
            return Ok(Vec::new());
        }
        read_back(gpu, enc, tex, w, h, true)
    }

    /// The 3D view: the reference object under studio light, on a ground, with the shader on
    /// its surface (shaders that read normals or positions run on the object itself; others
    /// have their picture wrapped onto it).
    fn object(&self, gpu: &Gpu, w: u32, h: u32, wrap: u32, d: Draw, reference: &mut Vec<String>) -> Result<Vec<u8>, String> {
        let dev = &gpu.device;
        let sc = &gpu.scene;
        // Before the shader: the object as it is, in clay.
        let direct = self.direct() && !d.before;
        // The shader's own picture, to wrap onto the object.
        let pic = target(dev, wrap, wrap, 1, wgpu::TextureUsages::TEXTURE_BINDING);
        if !direct && !d.before {
            self.flat(gpu, wrap, wrap, d.time, reference, Some(&pic))?;
        }
        let scope = dev.push_error_scope(wgpu::ErrorFilter::Validation);
        let cam = camera(d, w as f32 / h as f32);
        let uniforms = sc.uniforms(&cam, !direct && !d.before, d.before, d.lighting, [w, h]);
        let ubuf = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck_f32(&uniforms), usage: wgpu::BufferUsages::UNIFORM });
        let pic_view = pic.create_view(&Default::default());
        let bg = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &sc.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&pic_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sc.sampler) },
            ],
        });
        // The shader's own pipeline on the object, when it runs there: with Filescape's vertex
        // stage feeding its fragment stage, or its own vertex stage moving the object.
        let mut own = None;
        let mut own_wire = None;
        if direct {
            let attrs = self.vertex_attributes();
            let vertex_layout = [Some(match &self.vertex {
                Some(_) => wgpu::VertexBufferLayout { array_stride: 36, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs },
                None => Mesh::layout(),
            })];
            let user = self.fragment_module(gpu);
            let (vs, vs_entry) = match &self.vertex {
                Some(v) => (user.clone(), v.entry.clone()),
                None => (dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(self.vertex_wgsl(true).into()) }), "vs".to_string()),
            };
            let clay = self.vertex.as_ref().map(|_| dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("clay"), source: wgpu::ShaderSource::Wgsl(self.clay_wgsl().into()) }));
            let (mut layouts, mut bgs) = self.bindings(gpu, w, h, d.time, self.vertex.as_ref().map(|_| &cam), Some(&uniforms), reference, wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::VERTEX);
            if self.vertex.is_some() {
                // The scene itself, for the clay and the wireframe.
                bgs.push(bg.clone());
                layouts.push(sc.layout.clone());
            } else {
                let cam_bytes: Vec<f32> = cam.view_proj.iter().copied().chain(cam.eye.iter().copied()).chain([1.0]).collect();
                let cbuf = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck_f32(&cam_bytes), usage: wgpu::BufferUsages::UNIFORM });
                let cl = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: None,
                    entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }],
                });
                bgs.push(dev.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &cl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: cbuf.as_entire_binding() }] }));
                layouts.push(cl);
            }
            let refs: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(Some).collect();
            let pl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &refs, immediate_size: 0 });
            let (fs, fs_entry, targets) = match &clay {
                Some(c) if self.entry.is_empty() => (c, "fs_clay".to_string(), vec![Some(wgpu::TextureFormat::Rgba8Unorm.into())]),
                _ => (&user, self.entry.clone(), self.targets(wgpu::TextureFormat::Rgba8Unorm)),
            };
            if targets.len() > 1 {
                return Err("It writes more than one colour, which the 3D view doesn't take".into());
            }
            let pipe = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &vs, entry_point: Some(&vs_entry), buffers: &vertex_layout, compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: fs, entry_point: Some(&fs_entry), targets: &targets, compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: Some(depth_state()),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                multiview_mask: None,
                cache: None,
            });
            if d.wireframe && let Some(c) = &clay {
                own_wire = Some(wire_pipeline(dev, &pl, &vs, &vs_entry, c, &vertex_layout));
            }
            own = Some((pipe, bgs));
        }
        let color = target(dev, w, h, SAMPLES, wgpu::TextureUsages::empty());
        let resolved = target(dev, w, h, 1, wgpu::TextureUsages::COPY_SRC);
        let depth = dev.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let cv = color.create_view(&Default::default());
        let rv = resolved.create_view(&Default::default());
        let dv = depth.create_view(&Default::default());
        let mut enc = dev.create_command_encoder(&Default::default());
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &cv, resolve_target: Some(&rv), depth_slice: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard } })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &dv, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }), stencil_ops: None }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_bind_group(0, &bg, &[]);
            rp.set_pipeline(&sc.background);
            rp.draw(0..3, 0..1);
            rp.set_pipeline(&sc.ground);
            rp.set_vertex_buffer(0, sc.ground_mesh.vertices.slice(..));
            rp.set_index_buffer(sc.ground_mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            rp.draw_indexed(0..sc.ground_mesh.count, 0, 0..1);
            let ball = &sc.mesh(dev, d.shape);
            rp.set_vertex_buffer(0, ball.vertices.slice(..));
            rp.set_index_buffer(ball.indices.slice(..), wgpu::IndexFormat::Uint32);
            rp.set_pipeline(&sc.object);
            rp.set_bind_group(0, &bg, &[]);
            rp.draw_indexed(ball.material.end..ball.count, 0, 0..1);
            match &own {
                Some((pipe, bgs)) => {
                    rp.set_pipeline(pipe);
                    for (i, g) in bgs.iter().enumerate() {
                        let slot = if i + 1 == bgs.len() { self.camera_group } else { i as u32 };
                        rp.set_bind_group(slot, g, &[]);
                    }
                    rp.draw_indexed(ball.material.clone(), 0, 0..1);
                }
                None => rp.draw_indexed(ball.material.clone(), 0, 0..1),
            }
            if d.wireframe && ball.line_count > 0 {
                rp.set_index_buffer(ball.lines.slice(..), wgpu::IndexFormat::Uint32);
                match &own_wire {
                    // Through its own vertex stage, so the lines move with the surface.
                    Some(wire) => rp.set_pipeline(wire),
                    None => {
                        rp.set_pipeline(&sc.wire);
                        rp.set_bind_group(0, &bg, &[]);
                    }
                }
                rp.draw_indexed(0..ball.line_count, 0, 0..1);
            }
        }
        if let Some(e) = pollster::block_on(scope.pop()) {
            return Err(format!("The graphics chip refused it: {e}"));
        }
        read_back(gpu, enc, &resolved, w, h, true)
    }
}

const SAMPLES: u32 = 4;

/// What a filter starts from: the picture it reads (the user's or the file's, or Filescape's
/// reference picture), filling the frame as the shader's texture coordinates do. Rows top first.
fn before_picture(given: Option<&Texture>, w: u32, h: u32) -> Vec<u8> {
    let img = match given {
        Some(t) => image::RgbaImage::from_raw(t.width, t.height, t.rgba.clone()),
        None => image::RgbaImage::from_raw(512, 512, crate::shadergeom::reference_picture(512)),
    };
    let Some(img) = img else { return vec![0; (w * h * 4) as usize] };
    let img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    image::imageops::flip_vertical(&img).into_raw()
}

thread_local! {
    /// How long the last drawing took on the graphics chip (not counting setting it up).
    static LAST_GPU_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    /// The inputs a user could change, as filled for the drawing under way.
    static TUNABLES: std::cell::RefCell<Vec<Tunable>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Lines over the surface, drawn with `vs` and the scene's `fs_wire` (from `fs`): blended,
/// in front of the surface they're on.
fn wire_pipeline(dev: &wgpu::Device, layout: &wgpu::PipelineLayout, vs: &wgpu::ShaderModule, vs_entry: &str, fs: &wgpu::ShaderModule, buffers: &[Option<wgpu::VertexBufferLayout>]) -> wgpu::RenderPipeline {
    dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("wire"),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: vs, entry_point: Some(vs_entry), buffers, compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: fs,
            entry_point: Some("fs_wire"),
            targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba8Unorm, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::LineList, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState { depth_write_enabled: Some(false), depth_compare: Some(wgpu::CompareFunction::LessEqual), ..depth_state() }),
        multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
        multiview_mask: None,
        cache: None,
    })
}

fn depth_state() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::Less), stencil: Default::default(), bias: Default::default() }
}

enum Res {
    Buf(wgpu::Buffer),
    View(wgpu::TextureView),
    Samp(wgpu::Sampler),
}

impl Clone for Res {
    fn clone(&self) -> Self {
        match self {
            Res::Buf(b) => Res::Buf(b.clone()),
            Res::View(v) => Res::View(v.clone()),
            Res::Samp(s) => Res::Samp(s.clone()),
        }
    }
}

fn target(dev: &wgpu::Device, w: u32, h: u32, samples: u32, extra: wgpu::TextureUsages) -> wgpu::Texture {
    dev.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | extra,
        view_formats: &[],
    })
}

/// A picture and its smaller copies, each half the size of the one before (averaging 2 × 2
/// pixels), down to 1 × 1: the number of levels, and all their pixels one after another.
fn mips(w: u32, h: u32, rgba: &[u8]) -> (u32, Vec<u8>) {
    let mut out = rgba.to_vec();
    let (mut cw, mut ch) = (w as usize, h as usize);
    let mut start = 0;
    let mut levels = 1;
    while cw > 1 || ch > 1 {
        let (nw, nh) = ((cw / 2).max(1), (ch / 2).max(1));
        let mut next = vec![0u8; nw * nh * 4];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let mut sum = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = ((x * 2 + dx).min(cw - 1), (y * 2 + dy).min(ch - 1));
                        sum += out[start + (sy * cw + sx) * 4 + c] as u32;
                    }
                    next[(y * nw + x) * 4 + c] = (sum / 4) as u8;
                }
            }
        }
        start = out.len();
        out.extend_from_slice(&next);
        cw = nw;
        ch = nh;
        levels += 1;
    }
    (levels, out)
}

fn bytemuck_f32(v: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding or invalid bit patterns; the slice is read as its bytes.
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

/// Copy a picture back, flipping it so GL's bottom-up rows come out top first (alpha kept; see
/// [`over_checker`]).
fn read_back(gpu: &Gpu, mut enc: wgpu::CommandEncoder, tex: &wgpu::Texture, w: u32, h: u32, flip: bool) -> Result<Vec<u8>, String> {
    let started = Instant::now();
    let padded = (w * 4).div_ceil(256) * 256;
    let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (padded * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: Default::default(), aspect: Default::default() },
        wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: None } },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    gpu.queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
    LAST_GPU_MS.with(|c| c.set(started.elapsed().as_secs_f64() * 1000.0));
    let data = buf.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
    let mut img = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = if flip { h - 1 - y } else { y };
        img.extend_from_slice(&data[(row * padded) as usize..(row * padded + w * 4) as usize]);
    }
    Ok(img)
}

/// Make a picture opaque. Where it's see-through, it's shown over a checkerboard (true when it
/// was) — unless it's see-through all over, which is most likely an alpha left at zero.
fn over_checker(img: &mut [u8], w: u32, checker: bool) -> bool {
    let partly = checker && img.chunks_exact(4).any(|p| p[3] < 250) && img.chunks_exact(4).any(|p| p[3] >= 8);
    for (i, p) in img.chunks_exact_mut(4).enumerate() {
        if partly && p[3] < 255 {
            let (x, y) = (i as u32 % w, i as u32 / w.max(1));
            let bg = if ((x / 12) + (y / 12)) % 2 == 0 { 204.0 } else { 150.0 };
            let a = p[3] as f32 / 255.0;
            for c in &mut p[..3] {
                *c = (*c as f32 * a + bg * (1.0 - a)).round() as u8;
            }
        }
        p[3] = 255;
    }
    partly
}

// ---- Reference values ----

struct Ctx<'a> {
    w: u32,
    h: u32,
    time: f32,
    defaults: &'a [(String, Vec<f32>)],
    /// The 3D view's camera, for a vertex shader's matrices.
    cam: Option<&'a Camera>,
}

/// The matrix a vertex shader's input called `name` most likely is, from the 3D view's camera:
/// projection, view (or model-view: the object sits at the origin), both, or identity (model,
/// normal and anything else).
fn matrix_for(name: &str, cam: &Camera) -> [f32; 16] {
    let l = name.to_ascii_lowercase();
    let both = l.contains("mvp") || l.contains("viewproj") || l.contains("view_proj") || l.contains("worldviewproj") || (l.contains("view") && l.contains("proj")) || (l.contains("model") && l.contains("proj"));
    if l.contains("normal") || l.contains("inv") {
        IDENTITY
    } else if both {
        cam.view_proj
    } else if l.contains("proj") {
        cam.proj
    } else if l.contains("view") || l.contains("camera") {
        cam.view
    } else {
        IDENTITY
    }
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// A value for an input called `name` with `n` components, and whether it was made up (not
/// the shader's own default or a value with a standard meaning).
pub fn value_for(name: &str, n: usize, w: u32, h: u32, time: f32, defaults: &[(String, Vec<f32>)]) -> (Vec<f32>, bool) {
    if let Some((_, v)) = defaults.iter().find(|(k, _)| k == name) {
        let mut v = v.clone();
        let last = *v.last().unwrap_or(&0.0);
        v.resize(n.max(1), if v.len() == 1 { last } else { 0.0 });
        return (v, false);
    }
    if let Some(v) = standard_value(name, n, w, h, time) {
        return (v, false);
    }
    let l = name.to_ascii_lowercase();
    let l = l.trim_start_matches("u_").trim_start_matches('_');
    let fill = |v: Vec<f32>| {
        let mut v = v;
        v.resize(n.max(1), 0.0);
        v
    };
    if l.contains("color") || l.contains("colour") || l.contains("tint") {
        return (fill(vec![0.9, 0.55, 0.25, 1.0]), true);
    }
    if l.contains("opacity") || l.contains("alpha") || l.contains("intensity") || l.contains("strength") || l.contains("scale") || l.contains("speed") {
        return (fill(vec![1.0; 4]), true);
    }
    (fill(vec![0.5; 4]), true)
}

/// The value of an input with a standard meaning (time, picture size, mouse, frame, date), set
/// by the preview rather than the user.
fn standard_value(name: &str, n: usize, w: u32, h: u32, time: f32) -> Option<Vec<f32>> {
    let l = name.to_ascii_lowercase();
    let l = l.trim_start_matches("u_").trim_start_matches('_');
    let fill = |v: Vec<f32>| {
        let mut v = v;
        v.resize(n.max(1), 0.0);
        v
    };
    let (w, h) = (w as f32, h as f32);
    if l.contains("resolution") || l == "rendersize" || l == "screenparams" || l == "iresolution" || l == "viewport" || l == "screensize" {
        return Some(fill(vec![w, h, 1.0, 0.0]));
    }
    if l == "time" || l == "itime" || l == "globaltime" || l.ends_with("shader_time") || l == "seconds" || l == "elapsed" {
        return Some(fill(vec![time]));
    }
    if l.contains("mouse") {
        return Some(fill(vec![w * 0.5, h * 0.5, 0.0, 0.0]));
    }
    if l == "frame" || l == "iframe" || l == "frameindex" {
        return Some(fill(vec![(time * 60.0).round()]));
    }
    if l.contains("time_delta") || l == "itimedelta" || l == "timedelta" || l == "dt" {
        return Some(fill(vec![1.0 / 60.0]));
    }
    if l == "idate" || l == "date" {
        return Some(fill(vec![2026.0, 0.0, 1.0, time]));
    }
    None
}

/// Note an input the user could change: a float or float vector without a standard meaning.
fn tunable(name: &str, v: &[f32], s: naga::Scalar, made: bool, c: &Ctx) {
    if s.kind != naga::ScalarKind::Float || name.is_empty() || v.len() > 4 || standard_value(name, v.len(), c.w, c.h, c.time).is_some() {
        return;
    }
    TUNABLES.with(|t| t.borrow_mut().push(Tunable { name: name.to_string(), value: v.to_vec(), made_up: made }));
}

/// Fill a uniform or storage value of type `ty` at `offset`, member by member, by name.
fn fill(m: &naga::Module, ty: naga::Handle<naga::Type>, name: &str, offset: usize, bytes: &mut [u8], c: &Ctx, reference: &mut Vec<String>) {
    let put = |bytes: &mut [u8], at: usize, v: [u8; 4]| {
        if let Some(s) = bytes.get_mut(at..at + 4) {
            s.copy_from_slice(&v);
        }
    };
    let scalar_bytes = |s: naga::Scalar, v: f32| -> [u8; 4] {
        match s.kind {
            naga::ScalarKind::Float => v.to_le_bytes(),
            naga::ScalarKind::Sint => (v as i32).to_le_bytes(),
            naga::ScalarKind::Uint | naga::ScalarKind::Bool => (v.max(0.0) as u32).to_le_bytes(),
            _ => [0; 4],
        }
    };
    match &m.types[ty].inner {
        naga::TypeInner::Struct { members, .. } => {
            for mem in members {
                fill(m, mem.ty, mem.name.as_deref().unwrap_or(""), offset + mem.offset as usize, bytes, c, reference);
            }
        }
        naga::TypeInner::Scalar(s) => {
            let (v, made) = value_for(name, 1, c.w, c.h, c.time, c.defaults);
            if made {
                reference.push(name.to_string());
            }
            tunable(name, &v[..1], *s, made, c);
            put(bytes, offset, scalar_bytes(*s, v[0]));
        }
        naga::TypeInner::Vector { size, scalar } => {
            let n = *size as usize;
            let (v, made) = value_for(name, n, c.w, c.h, c.time, c.defaults);
            if made {
                reference.push(name.to_string());
            }
            tunable(name, &v[..n.min(v.len())], *scalar, made, c);
            for (i, x) in v.iter().take(n).enumerate() {
                put(bytes, offset + i * scalar.width as usize, scalar_bytes(*scalar, *x));
            }
        }
        naga::TypeInner::Matrix { columns, rows, scalar } => {
            // Identity (the reference object is drawn where it is), or for a vertex shader the
            // camera's matrices, by name.
            let stride = if *rows as u32 == 2 { 8 } else { 16 };
            let m4 = match c.cam {
                Some(cam) if *columns as u32 == 4 && *rows as u32 == 4 => matrix_for(name, cam),
                _ => IDENTITY,
            };
            for col in 0..*columns as usize {
                for row in 0..*rows as usize {
                    let v = if *columns as u32 == 4 && *rows as u32 == 4 { m4[col * 4 + row] } else if col == row { 1.0f32 } else { 0.0 };
                    put(bytes, offset + col * stride + row * scalar.width as usize, v.to_le_bytes());
                }
            }
        }
        naga::TypeInner::Array { base, size, stride } => {
            let n = match size {
                naga::ArraySize::Constant(n) => n.get() as usize,
                _ => 16,
            };
            for i in 0..n.min(1024) {
                fill(m, *base, name, offset + i * *stride as usize, bytes, c, reference);
            }
        }
        _ => {}
    }
}

// ---- The scene: reference object, ground, background, studio light ----

struct Camera {
    view_proj: [f32; 16],
    eye: [f32; 3],
    view: [f32; 16],
    proj: [f32; 16],
}

fn camera(d: Draw, aspect: f32) -> Camera {
    let (yaw, pitch) = (d.yaw, d.pitch.clamp(-0.2, 1.4));
    // Panning moves the point looked at across the view.
    let right = [yaw.cos(), 0.0, -yaw.sin()];
    let up = [-pitch.sin() * yaw.sin(), pitch.cos(), -pitch.sin() * yaw.cos()];
    let (px, py) = (d.pan[0].clamp(-3.0, 3.0), d.pan[1].clamp(-3.0, 3.0));
    let target = [right[0] * px + up[0] * py, 0.9 + right[1] * px + up[1] * py, right[2] * px + up[2] * py];
    let dist = 5.4 / d.zoom.clamp(0.25, 8.0);
    let eye = [target[0] + dist * pitch.cos() * yaw.sin(), target[1] + dist * pitch.sin(), target[2] + dist * pitch.cos() * yaw.cos()];
    let view = look_at(eye, target);
    let mut proj = perspective(0.5, aspect, 0.1, 50.0);
    // Rows are flipped on reading back (for GL's bottom-up pictures), so draw upside down.
    for c in 0..4 {
        proj[c * 4 + 1] = -proj[c * 4 + 1];
    }
    Camera { view_proj: mul(&proj, &view), eye, view, proj }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-9);
    [a[0] / l, a[1] / l, a[2] / l]
}

/// Column-major matrices, as WGSL reads them.
fn look_at(eye: [f32; 3], at: [f32; 3]) -> [f32; 16] {
    let f = norm(sub(at, eye));
    let s = norm(cross(f, [0.0, 1.0, 0.0]));
    let u = cross(s, f);
    [s[0], u[0], -f[0], 0.0, s[1], u[1], -f[1], 0.0, s[2], u[2], -f[2], 0.0, -dot(s, eye), -dot(u, eye), dot(f, eye), 1.0]
}

fn perspective(fovy: f32, aspect: f32, near: f32, far: f32) -> [f32; 16] {
    let f = 1.0 / (fovy / 2.0).tan();
    let mut m = [0.0; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = far / (near - far);
    m[11] = -1.0;
    m[14] = near * far / (near - far);
    m
}

/// The inverse of a column-major 4 × 4 matrix (zero if it has none).
fn inverse(m: &[f32; 16]) -> [f32; 16] {
    let mut inv = [0.0f32; 16];
    inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15] + m[9] * m[7] * m[14] + m[13] * m[6] * m[11] - m[13] * m[7] * m[10];
    inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15] - m[8] * m[7] * m[14] - m[12] * m[6] * m[11] + m[12] * m[7] * m[10];
    inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15] + m[8] * m[7] * m[13] + m[12] * m[5] * m[11] - m[12] * m[7] * m[9];
    inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14] - m[8] * m[6] * m[13] - m[12] * m[5] * m[10] + m[12] * m[6] * m[9];
    inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15] - m[9] * m[3] * m[14] - m[13] * m[2] * m[11] + m[13] * m[3] * m[10];
    inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15] + m[8] * m[3] * m[14] + m[12] * m[2] * m[11] - m[12] * m[3] * m[10];
    inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15] - m[8] * m[3] * m[13] - m[12] * m[1] * m[11] + m[12] * m[3] * m[9];
    inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14] + m[8] * m[2] * m[13] + m[12] * m[1] * m[10] - m[12] * m[2] * m[9];
    inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15] + m[5] * m[3] * m[14] + m[13] * m[2] * m[7] - m[13] * m[3] * m[6];
    inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15] - m[4] * m[3] * m[14] - m[12] * m[2] * m[7] + m[12] * m[3] * m[6];
    inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15] + m[4] * m[3] * m[13] + m[12] * m[1] * m[7] - m[12] * m[3] * m[5];
    inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14] - m[4] * m[2] * m[13] - m[12] * m[1] * m[6] + m[12] * m[2] * m[5];
    inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11] - m[5] * m[3] * m[10] - m[9] * m[2] * m[7] + m[9] * m[3] * m[6];
    inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11] + m[4] * m[3] * m[10] + m[8] * m[2] * m[7] - m[8] * m[3] * m[6];
    inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11] - m[4] * m[3] * m[9] - m[8] * m[1] * m[7] + m[8] * m[3] * m[5];
    inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10] + m[4] * m[2] * m[9] + m[8] * m[1] * m[6] - m[8] * m[2] * m[5];
    let det = m[0] * inv[0] + m[1] * inv[4] + m[2] * inv[8] + m[3] * inv[12];
    if det.abs() < 1e-20 {
        return [0.0; 16];
    }
    inv.map(|x| x / det)
}

fn mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut r = [0.0; 16];
    for c in 0..4 {
        for row in 0..4 {
            r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
        }
    }
    r
}

/// A mesh on the graphics chip: position, normal, texture coordinates and a material flag (1 for
/// the part the shader goes on). The shader's part comes first.
#[derive(Clone)]
struct Mesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    material: std::ops::Range<u32>,
    /// The wireframe of the shader's part, as pairs of points.
    lines: wgpu::Buffer,
    line_count: u32,
}

impl Mesh {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32];
        wgpu::VertexBufferLayout { array_stride: 36, step_mode: wgpu::VertexStepMode::Vertex, attributes: &ATTRS }
    }

    fn upload(dev: &wgpu::Device, g: &crate::shadergeom::Geometry) -> Mesh {
        let mut v: Vec<f32> = Vec::with_capacity(g.points.len() * 9);
        for i in 0..g.points.len() {
            v.extend_from_slice(&g.points[i]);
            v.extend_from_slice(&g.normals[i]);
            v.extend_from_slice(&g.uvs[i]);
            v.push(g.material[i]);
        }
        let vertices = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck_f32(&v), usage: wgpu::BufferUsages::VERTEX });
        // SAFETY: u32 has no padding; read as bytes.
        let ib = unsafe { std::slice::from_raw_parts(g.indices.as_ptr() as *const u8, g.indices.len() * 4) };
        let indices = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: ib, usage: wgpu::BufferUsages::INDEX });
        let line_idx: Vec<u32> = if g.lines.is_empty() { vec![0, 0] } else { g.lines.clone() };
        // SAFETY: as above.
        let lb = unsafe { std::slice::from_raw_parts(line_idx.as_ptr() as *const u8, line_idx.len() * 4) };
        let lines = dev.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: lb, usage: wgpu::BufferUsages::INDEX });
        Mesh { vertices, indices, count: g.indices.len() as u32, material: 0..g.material_indices as u32, lines, line_count: g.lines.len() as u32 }
    }
}

struct Scene {
    layout: wgpu::BindGroupLayout,
    background: wgpu::RenderPipeline,
    ground: wgpu::RenderPipeline,
    object: wgpu::RenderPipeline,
    /// The object's wireframe, for shaders that don't move it.
    wire: wgpu::RenderPipeline,
    /// The reference objects, made when first wanted.
    meshes: std::sync::Mutex<std::collections::HashMap<crate::shadergeom::Shape, Mesh>>,
    ground_mesh: Mesh,
    sampler: wgpu::Sampler,
    compare_sampler: wgpu::Sampler,
    picture: wgpu::TextureView,
    picture_array: wgpu::TextureView,
    cube: wgpu::TextureView,
    volume: wgpu::TextureView,
}

/// What the studio and the materials drawn in it share: lights, the tone curve.
pub const COMMON_WGSL: &str = include_str!("shadercommon.wgsl");
const SCENE_WGSL: &str = concat!(include_str!("shadercommon.wgsl"), include_str!("shaderscene.wgsl"));

impl Scene {
    fn new(dev: &wgpu::Device, q: &wgpu::Queue) -> Scene {
        let module = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("scene"), source: wgpu::ShaderSource::Wgsl(SCENE_WGSL.into()) });
        let vis = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: vis, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: vis, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: vis, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let mesh_buffers = [Some(Mesh::layout())];
        let pipe = |vs: &str, fs: &str, mesh: bool, depth_write: bool| {
            dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vs), buffers: if mesh { &mesh_buffers } else { &[] }, compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(fs), targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState { depth_write_enabled: Some(depth_write), depth_compare: Some(if depth_write { wgpu::CompareFunction::Less } else { wgpu::CompareFunction::Always }), ..depth_state() }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                multiview_mask: None,
                cache: None,
            })
        };
        let background = pipe("vs_full", "fs_background", false, false);
        let ground = pipe("vs_mesh", "fs_ground", true, true);
        let object = pipe("vs_mesh", "fs_object", true, true);
        let wire = wire_pipeline(dev, &pl, &module, "vs_mesh", &module, &mesh_buffers);
        let meshes = std::sync::Mutex::new(std::collections::HashMap::new());
        let ground_mesh = Mesh::upload(dev, &crate::shadergeom::ground());
        let sampler = dev.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        let compare_sampler = dev.create_sampler(&wgpu::SamplerDescriptor { compare: Some(wgpu::CompareFunction::LessEqual), ..Default::default() });
        let tex = |size: wgpu::Extent3d, dim: wgpu::TextureDimension, data: &[u8], view: wgpu::TextureViewDimension| {
            let t = dev.create_texture_with_data(
                q,
                &wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: dim, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] },
                Default::default(),
                data,
            );
            t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(view), ..Default::default() })
        };
        let pic = crate::shadergeom::reference_picture(512);
        let picture = tex(wgpu::Extent3d { width: 512, height: 512, depth_or_array_layers: 1 }, wgpu::TextureDimension::D2, &pic, wgpu::TextureViewDimension::D2);
        let picture_array = tex(wgpu::Extent3d { width: 512, height: 512, depth_or_array_layers: 1 }, wgpu::TextureDimension::D2, &pic, wgpu::TextureViewDimension::D2Array);
        let sky = crate::shadergeom::reference_sky(64);
        let cube = tex(wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 6 }, wgpu::TextureDimension::D2, &sky, wgpu::TextureViewDimension::Cube);
        let vol = crate::shadergeom::reference_volume(32);
        let volume = tex(wgpu::Extent3d { width: 32, height: 32, depth_or_array_layers: 32 }, wgpu::TextureDimension::D3, &vol, wgpu::TextureViewDimension::D3);
        Scene { layout, background, ground, object, wire, meshes, ground_mesh, sampler, compare_sampler, picture, picture_array, cube, volume }
    }

    /// A reference object, made the first time it's wanted.
    fn mesh(&self, dev: &wgpu::Device, shape: crate::shadergeom::Shape) -> Mesh {
        let mut m = self.meshes.lock().unwrap_or_else(|e| e.into_inner());
        m.entry(shape).or_insert_with(|| Mesh::upload(dev, &shape.geometry())).clone()
    }

    /// The scene's uniforms: camera, then the lights (see shaderscene.wgsl).
    /// `textured`: the shader's picture is wrapped on the object; `clay`: the object is in clay.
    fn uniforms(&self, cam: &Camera, textured: bool, clay: bool, lighting: Lighting, size: [u32; 2]) -> Vec<f32> {
        let mut u: Vec<f32> = cam.view_proj.to_vec();
        u.extend_from_slice(&[cam.eye[0], cam.eye[1], cam.eye[2], 1.0]);
        // Key, fill and rim: a direction the light travels, and colour with strength. Then the
        // sky and ground bounce for ambient light, and the background's top and bottom.
        struct Rig {
            lights: [([f32; 3], [f32; 4]); 3],
            sky: [f32; 3],
            bounce: [f32; 3],
            top: [f32; 3],
            bottom: [f32; 3],
        }
        let rig = match lighting {
            // A warm key from the upper left, a cool fill from the right, a rim from behind.
            Lighting::Studio => Rig {
                lights: [([-0.6, -0.8, -0.5], [1.0, 0.96, 0.9, 1.5]), ([0.8, -0.3, -0.4], [0.75, 0.82, 1.0, 0.5]), ([0.2, -0.4, 1.0], [1.0, 1.0, 1.0, 0.6])],
                sky: [0.62, 0.64, 0.68],
                bounce: [0.28, 0.27, 0.26],
                top: [0.47, 0.48, 0.51],
                bottom: [0.27, 0.27, 0.29],
            },
            Lighting::Outdoor => Rig {
                lights: [([-0.35, -0.9, -0.25], [1.0, 0.93, 0.8, 2.0]), ([0.5, -0.2, 0.3], [0.6, 0.75, 1.0, 0.25]), ([0.1, -0.2, 1.0], [1.0, 0.95, 0.85, 0.3])],
                sky: [0.55, 0.7, 0.95],
                bounce: [0.32, 0.3, 0.22],
                top: [0.42, 0.62, 0.9],
                bottom: [0.78, 0.82, 0.86],
            },
            Lighting::Neutral => Rig {
                lights: [([-0.3, -0.7, -0.6], [1.0, 1.0, 1.0, 0.9]), ([0.6, -0.5, -0.6], [1.0, 1.0, 1.0, 0.6]), ([0.0, -0.3, 1.0], [1.0, 1.0, 1.0, 0.2])],
                sky: [0.8, 0.8, 0.8],
                bounce: [0.5, 0.5, 0.5],
                top: [0.55, 0.55, 0.55],
                bottom: [0.42, 0.42, 0.42],
            },
            Lighting::HighContrast => Rig {
                lights: [([-0.8, -0.6, -0.3], [1.0, 1.0, 1.0, 2.2]), ([0.8, -0.3, -0.4], [1.0, 1.0, 1.0, 0.0]), ([0.3, -0.3, 1.0], [0.85, 0.92, 1.0, 1.6])],
                sky: [0.12, 0.12, 0.13],
                bounce: [0.05, 0.05, 0.05],
                top: [0.06, 0.06, 0.07],
                bottom: [0.02, 0.02, 0.025],
            },
        };
        for (d, c) in rig.lights {
            let d = norm(d);
            u.extend_from_slice(&[d[0], d[1], d[2], 0.0]);
            u.extend_from_slice(&c);
        }
        for c in [rig.sky, rig.bounce, rig.top, rig.bottom] {
            u.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
        }
        u.extend_from_slice(&[if textured { 1.0 } else { 0.0 }, if clay { 1.0 } else { 0.0 }, 0.0, 0.0]);
        // For surfaces a vertex shader moved: back from the frame to the world.
        u.extend_from_slice(&inverse(&cam.view_proj));
        u.extend_from_slice(&[size[0] as f32, size[1] as f32, 0.0, 0.0]);
        u
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_values_by_name() {
        assert_eq!(value_for("u_resolution", 2, 640, 360, 2.0, &[]), (vec![640.0, 360.0], false));
        assert_eq!(value_for("iTime", 1, 640, 360, 2.0, &[]).0, vec![2.0]);
        assert_eq!(value_for("speed", 1, 1, 1, 0.0, &[("speed".into(), vec![3.0])]), (vec![3.0], false));
        assert!(value_for("u_bass", 1, 1, 1, 0.0, &[]).1, "made up");
        assert_eq!(value_for("u_colour", 3, 1, 1, 0.0, &[]).0.len(), 3);
    }

    #[test]
    fn see_through_pictures_go_over_a_checkerboard() {
        let mut half = vec![255, 0, 0, 255, 255, 0, 0, 0];
        assert!(over_checker(&mut half, 2, true));
        assert_eq!(&half[..4], &[255, 0, 0, 255]);
        assert_eq!(&half[4..], &[204, 204, 204, 255], "the checker shows through");
        let mut none = vec![255, 0, 0, 0, 0, 255, 0, 0];
        assert!(!over_checker(&mut none, 2, true), "alpha left at zero everywhere is shown opaque");
        assert_eq!(&none[..4], &[255, 0, 0, 255]);
        let mut obj = vec![255, 0, 0, 128];
        assert!(!over_checker(&mut obj, 1, false));
        assert_eq!(obj[3], 255);
    }

    #[test]
    fn what_a_filter_starts_from() {
        // A 2 × 2 picture, red on its top row: stretched to fill the frame, bottom row first
        // as the shader's own drawing comes back.
        let t = Texture { name: "iChannel0".into(), width: 2, height: 2, rgba: [[255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]].concat() };
        let px = before_picture(Some(&t), 8, 6);
        assert_eq!(px.len(), 8 * 6 * 4);
        assert_eq!(&px[..3], &[0, 0, 255], "first row is the picture's bottom");
        assert_eq!(&px[px.len() - 4..px.len() - 1], &[255, 0, 0]);
        assert_eq!(before_picture(None, 4, 4).len(), 64, "the reference picture when none is given");
    }

    #[test]
    fn smaller_copies_of_pictures() {
        let px: Vec<u8> = (0..4 * 3 * 4).map(|i| if (i / 4) % 2 == 0 { 0 } else { 200 }).collect();
        let (levels, data) = mips(4, 3, &px);
        assert_eq!(levels, 3, "4×3, 2×1, 1×1");
        assert_eq!(data.len(), (4 * 3 + 2 + 1) * 4);
        assert_eq!(data[4 * 3 * 4], 100, "averaged");
    }

    #[test]
    fn camera_matrices_by_name() {
        let c = camera(Draw::new(View::Object, 100, 100), 1.0);
        assert_eq!(matrix_for("projectionMatrix", &c), c.proj);
        assert_eq!(matrix_for("modelViewMatrix", &c), c.view);
        assert_eq!(matrix_for("u_mvp", &c), c.view_proj);
        assert_eq!(matrix_for("modelViewProjectionMatrix", &c), c.view_proj);
        assert_eq!(matrix_for("modelMatrix", &c), IDENTITY);
        assert_eq!(matrix_for("normalMatrix", &c), IDENTITY);
        let i = mul(&c.view_proj, &inverse(&c.view_proj));
        for (k, v) in i.iter().enumerate() {
            assert!((v - IDENTITY[k]).abs() < 1e-3, "{i:?}");
        }
    }

    #[test]
    fn matrices() {
        let c = camera(Draw::new(View::Object, 100, 100), 1.0);
        // The target sits in the middle of the picture.
        let p = [0.0f32, 0.9, 0.0, 1.0];
        let m = &c.view_proj;
        let clip: Vec<f32> = (0..4).map(|r| (0..4).map(|k| m[k * 4 + r] * p[k]).sum()).collect();
        assert!((clip[0] / clip[3]).abs() < 1e-4 && (clip[1] / clip[3]).abs() < 1e-4, "{clip:?}");
        assert!(clip[2] / clip[3] > 0.0 && clip[2] / clip[3] < 1.0);
    }

    /// Draws with the real helper on this machine's graphics (needs a GPU or llvmpipe):
    /// `cargo test --bin filescape helper_draws -- --ignored`.
    #[test]
    #[ignore]
    fn helper_draws() {
        let gpu = Gpu::open().expect("gpu");
        let src = "@fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }";
        let mut p = Program::load(&gpu, "wgsl", src, Vec::new()).unwrap();
        let (a, px) = p.draw(&gpu, Draw::new(View::Flat, 32, 16)).unwrap();
        assert_eq!((a.width, a.height), (32, 16));
        assert_eq!(&px[..4], &[255, 0, 0, 255]);
        let (_, px) = p.draw(&gpu, Draw::new(View::Object, 160, 120)).unwrap();
        let out = std::env::temp_dir().join("filescape-helper-object.png");
        image::RgbaImage::from_raw(160, 120, px).unwrap().save(&out).unwrap();
        eprintln!("saved {}", out.display());
    }

    /// Draws $SHADER_FILE in every view it can be shown in, into $SHADER_OUT (a folder):
    /// `SHADER_FILE=a.frag SHADER_OUT=/tmp cargo test --bin filescape draw_file -- --ignored`.
    #[test]
    #[ignore]
    fn draw_shapes() {
        let (Some(f), Some(out)) = (std::env::var_os("SHADER_FILE"), std::env::var_os("SHADER_OUT")) else { return };
        let path = std::path::PathBuf::from(f);
        let ready = crate::shaderrun::prepare(&path, None).unwrap();
        eprintln!("{:?} {:?}", ready.plan, ready.adapted_notes);
        let (lang, src, defaults) = ready.source.clone().unwrap();
        let gpu = Gpu::open().unwrap();
        let textures = crate::shaderrun::load_textures(&ready);
        let mut p = Program::load(&gpu, lang, &src, defaults).unwrap();
        p.textures = textures;
        for (i, shape) in crate::shadergeom::Shape::ALL.into_iter().enumerate() {
            let mut d = Draw::new(View::Object, 400, 300);
            d.shape = shape;
            d.lighting = Lighting::ALL[i % 4];
            d.wireframe = i % 2 == 1;
            let (a, px) = p.draw(&gpu, d).unwrap();
            eprintln!("{shape:?}: {:?} {:?}", a.notes, a.params.iter().map(|p| &p.name).collect::<Vec<_>>());
            let o = std::path::Path::new(&out).join(format!("{shape:?}-{:?}{}.png", d.lighting, if d.wireframe { "-wire" } else { "" }));
            image::RgbaImage::from_raw(a.width, a.height, px).unwrap().save(&o).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn draw_file() {
        let (Some(f), Some(out)) = (std::env::var_os("SHADER_FILE"), std::env::var_os("SHADER_OUT")) else { return };
        let path = std::path::PathBuf::from(f);
        let text = std::fs::read_to_string(&path).unwrap();
        let info = crate::shader::read_file(&path, Some(&text)).unwrap();
        let (src, a) = crate::shaderrun::source_for(&path, &text, &info).unwrap();
        let (c, m) = crate::shaderrun::check(&info, &src, a.as_ref());
        let plan = crate::shaderrun::plan(&info, &c, m.as_ref());
        eprintln!("{plan:?}");
        let crate::shaderrun::Plan::Draw(views) = plan else { return };
        let gpu = Gpu::open().unwrap();
        let lang = crate::shaderrun::prepare(&path, None).and_then(|r| r.source).map_or("glsl", |s| s.0);
        let mut p = Program::load(&gpu, lang, &src, a.map(|a| a.defaults).unwrap_or_default()).unwrap();
        // SHADER_PICTURE=name=file: a picture of the user's own for a texture.
        if let Some((n, f)) = std::env::var("SHADER_PICTURE").ok().as_deref().and_then(|s| s.split_once('=')) {
            p.textures = crate::shaderrun::load_picture(n, std::path::Path::new(f)).into_iter().collect();
        }
        for v in views {
            // SHADER_BEFORE=1: what it starts from instead.
            let before = std::env::var_os("SHADER_BEFORE").is_some();
            let (a, px) = p.draw(&gpu, Draw { before, ..Draw::new(v, 480, 360) }).unwrap();
            eprintln!("{v:?}: reference {:?}", a.reference);
            let o = std::path::Path::new(&out).join(format!("{}-{:?}.png", path.file_stem().unwrap().to_string_lossy(), v));
            image::RgbaImage::from_raw(a.width, a.height, px).unwrap().save(&o).unwrap();
            eprintln!("{} {:.0} ms reference {:?}", o.display(), a.ms, a.reference);
        }
    }
}
