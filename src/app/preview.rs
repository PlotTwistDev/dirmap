//! Previews: Quick Look (Space) and the preview pane (Alt+P) show the item under the cursor.
//!
//! Each format has a provider: images (PNG, JPEG, GIF, WebP, TIFF, BMP, TGA, EXR, HDR…),
//! text and source code, and a fallback of facts. Files are read on a worker thread with hard
//! limits, so a huge or malformed file can't freeze or exhaust dirmap: images over 256 MB
//! aren't decoded, decoders are capped at 512 MB and 16k×16k, text reads stop at 256 KB, and
//! what's shown is scaled to at most 2048 px.

use crate::fsys::PathShow;
use super::*;
use eframe::egui::Vec2;
use crate::fsys::listing::Entry;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};

const IMAGE_MAX_FILE: u64 = 256 << 20;
const TEXT_MAX: usize = 256 << 10;
const SHOW_MAX: u32 = 2048;
const CACHE: usize = 8;

/// What a file decoded to.
pub(super) enum Content {
    Image {
        pixels: Option<egui::ColorImage>,
        tex: Option<egui::TextureHandle>,
        /// Full size, and a line about the pixels ("RGBA, 16 bits per channel").
        size: [u32; 2],
        info: String,
        /// A picture the system made of a video or document (its size isn't the file's).
        poster: bool,
        /// A drawing's source (SVG), shown instead when asked; its size is the drawing's own
        /// and it can be shown larger than that.
        source: Option<(String, bool)>,
        /// More about it for the details (a photo's camera and exposure).
        facts: Vec<(&'static str, String)>,
        /// Its channels and layers, to look at one by one (pictures only).
        look: Option<Box<ImageLook>>,
    },
    /// Sound: played with the controls in the preview, from this file (a fetched copy for one
    /// on a server).
    Sound {
        play: PathBuf,
        /// Tags, format and cover, from the file.
        info: crate::soundinfo::SoundInfo,
        /// The waveform, read on its own thread so the rest shows at once: unset while it's
        /// read, then `None` if the sound couldn't be decoded.
        peaks: Arc<std::sync::OnceLock<Option<Arc<[f32]>>>>,
        cover: Option<egui::TextureHandle>,
    },
    Text {
        text: String,
        truncated: bool,
        /// Syntax colours, for code.
        colours: Option<Arc<crate::highlight::Colours>>,
        /// What Filescape read from it, for a shader.
        shader: Option<Arc<ShaderShown>>,
    },
    /// A spreadsheet's cells.
    Sheet(Arc<crate::sheets::Book>),
    /// A Word, PowerPoint, OpenDocument or EPUB file, formatted.
    Doc { blocks: Arc<Vec<crate::help::doc::Block>>, facts: Vec<(&'static str, String)> },
    /// A PDF: every page, drawn as it comes into view.
    Pdf(Arc<PdfShown>),
    /// An archive: what's in it, as a tree with sizes.
    Archive(Arc<crate::archtree::Tree>),
    /// A Swift module: what it was built for, and its API.
    Swift(Arc<crate::swiftmod::Module>),
    /// A 3D model, drawn from the angle it's turned to.
    Model { mesh: Arc<crate::model3d::Mesh>, tex: Option<egui::TextureHandle>, drawn: Option<(crate::model3d::Angle, [usize; 2], usize)> },
    /// A Gaussian splat scene or point cloud, drawn as points from the angle it's turned to.
    Splat { scene: Arc<crate::splat::Scene>, tex: Option<egui::TextureHandle>, drawn: SplatDrawn },
    /// A property list, JSON or XML file as a tree to fold open, with its text when it has some.
    Tree { tree: Arc<crate::structview::Tree>, text: Option<(String, bool, Option<Arc<crate::highlight::Colours>>)> },
    /// A colour palette: its swatches with names and values.
    Palette(Arc<crate::palette::Palette>),
    /// Numbers: a chart, with the file's arrays or rows as a table.
    Data(Arc<crate::numbers::Data>),
    /// An Xcode asset catalog: its images, icons and colours as a grid.
    Gallery(Arc<crate::texture::Catalog>),
    /// A font: its specimen, drawn at the pane's own size in screen pixels so it's sharp, again
    /// once the pane has stopped changing size (`want`: the size and when it was first asked).
    Font { font: Arc<crate::fontview::Font>, facts: Vec<(&'static str, String)>, tex: Option<egui::TextureHandle>, drawn: [u32; 2], want: Option<([u32; 2], f64)> },
    Binary,
    /// A file no reader claims: its first bytes, and the readable text found in them.
    Hex(Arc<HexDump>),
    Error(String),
}

impl Content {
    /// More about the file for the details (a photo's camera, a PDF's title and pages).
    pub(super) fn facts(&self) -> &[(&'static str, String)] {
        match self {
            Content::Image { facts, .. } => facts,
            Content::Pdf(p) => &p.doc.facts,
            Content::Doc { facts, .. } => facts,
            Content::Sheet(b) => &b.facts,
            Content::Archive(t) => &t.facts,
            Content::Swift(m) => &m.facts,
            Content::Model { mesh, .. } => &mesh.facts,
            Content::Splat { scene, .. } => &scene.facts,
            Content::Palette(p) => &p.facts,
            Content::Tree { tree, .. } => &tree.facts,
            Content::Data(d) => &d.facts,
            Content::Gallery(c) => &c.facts,
            Content::Font { facts, .. } => facts,
            _ => &[],
        }
    }
}

/// The start of a file no reader claims, for the bytes view.
pub(super) struct HexDump {
    pub bytes: Vec<u8>,
    /// The file's whole size.
    pub total: u64,
    /// Why it's shown this way, when its name said otherwise ("Named like a Text, code and
    /// settings file, but it isn't text").
    pub note: Option<String>,
    /// Runs of readable text in the bytes (names, versions, paths), longest first.
    pub strings: Vec<String>,
}

/// Bytes read for the bytes view.
const HEX_MAX: usize = 64 << 10;

/// The bytes view of a file: its first 64 KB.
fn hex(path: &Path, size: u64) -> Content {
    let mut bytes = Vec::with_capacity(HEX_MAX.min(size as usize));
    match std::fs::File::open(path).and_then(|f| f.take(HEX_MAX as u64).read_to_end(&mut bytes)) {
        Ok(_) => {}
        Err(e) => return Content::Error(crate::fsys::listing::describe(&e)),
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let note = crate::formats::by_name(&name).map(|f| format!("Named like a {} file, but its contents don't match, so its bytes are shown.", f.name.to_lowercase()));
    let strings = readable_runs(&bytes, 6, 80);
    Content::Hex(Arc::new(HexDump { bytes, total: size, note, strings }))
}

/// Runs of at least `min` printable ASCII characters, up to `most` of them, in file order.
pub(super) fn readable_runs(b: &[u8], min: usize, most: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &c) in b.iter().chain(std::iter::once(&0)).enumerate() {
        let ok = (0x20..0x7f).contains(&c) || c == b'\t';
        match (ok, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                // Mostly letters, digits and the punctuation of names and paths, so runs of
                // compressed or random bytes that happen to be printable are left out.
                let run = &b[s..i];
                let wordy = run.iter().filter(|c| c.is_ascii_alphanumeric() || b" ._-/#()".contains(c)).count();
                if run.len() >= min && wordy * 5 >= run.len() * 4 {
                    out.push(String::from_utf8_lossy(run).trim().to_string());
                    if out.len() >= most {
                        break;
                    }
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The kind a file's name says, unless its first bytes clearly say otherwise (see
/// `formats::Format::accepts`): then the kind of what its signature says, or Other.
pub(super) fn checked(path: &Path, kind: Kind) -> Kind {
    if kind == Kind::Other {
        return kind;
    }
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return kind };
    // Chosen some other way (by a signature, or as a splat scene): trusted.
    if crate::formats::by_name(&name).is_none_or(|f| kind_for(f) != kind) || !path.is_file() {
        return kind;
    }
    let mut head = [0u8; 512];
    let Ok(n) = std::fs::File::open(path).and_then(|mut file| file.read(&mut head)) else { return kind };
    crate::formats::detect(&name, &head[..n]).map_or(Kind::Other, kind_for)
}

/// A shader's source, read: what it is, and its overview laid out for the inspector.
pub(super) struct ShaderShown {
    pub info: crate::shader::Info,
    blocks: Vec<crate::help::doc::Block>,
    /// Checked and planned for drawing (never run until asked).
    pub ready: Option<Arc<crate::shaderrun::Ready>>,
    /// A material's file as a tree (its MaterialX nodes or USD prims), for its own tab.
    tree: Option<Arc<crate::structview::Tree>>,
    /// The drawn picture last looked for: its view, the drawing count it was looked for at,
    /// and the picture if there was one.
    drawn: std::sync::Mutex<Option<ShaderPicture>>,
    /// The latest picture drawn live (turned, another object or light, another time), by its
    /// number, and the drawing last asked for.
    #[allow(clippy::type_complexity)]
    live: std::sync::Mutex<(Option<(u64, egui::TextureHandle, crate::shaderhelper::Answer, crate::shaderhelper::Draw, crate::shaderlive::Inputs)>, Option<(crate::shaderhelper::Draw, crate::shaderlive::Inputs)>)>,
}

struct ShaderPicture {
    view: crate::shaderrun::View,
    generation: u64,
    picture: Option<(egui::TextureHandle, crate::shaderhelper::Answer)>,
}

/// A PDF being shown, with its pages as they're drawn.
pub(super) struct PdfShown {
    doc: crate::pdfview::Doc,
    pages: std::sync::Mutex<HashMap<usize, PageSlot>>,
}

enum PageSlot {
    Drawing,
    /// Drawn this many pixels across; `again` while it's drawn again at a new size (it's shown
    /// as it was until then).
    Ready { width: u32, pixels: Option<egui::ColorImage>, tex: Option<egui::TextureHandle>, again: bool },
    Failed,
}

/// What Quick Look and the preview pane are showing.
#[derive(Default)]
pub(super) struct Look {
    /// Quick Look is open.
    pub open: bool,
    /// Quick Look shows the tile picked in Storage Analysis, not the File Manager's cursor.
    pub from_map: bool,
    /// Quick Look fills the window.
    pub full: bool,
    /// Recently decoded files: (path, modified, content).
    cache: VecDeque<(PathBuf, i64, Content)>,
    /// Being read: (path, modified, result).
    pending: Option<(PathBuf, i64, mpsc::Receiver<Content>)>,
    /// Image view: None fits the window; Some(scale) is 1.0 for actual pixels.
    pub zoom: Option<f32>,
    pub pan: Vec2,
    /// The file the zoom and pan are for.
    view_of: Option<PathBuf>,
    /// A sound playing (or paused) in the preview.
    pub player: Option<crate::media::Player>,
    /// Cloud files the user agreed to download to preview (others aren't read: see `preview_body`).
    pub download_ok: std::collections::HashSet<PathBuf>,
    /// A video playing in the preview.
    pub video: Option<VideoView>,
    /// The app's frame count, and the frame a preview last drew: a sound or video nothing
    /// shows any more is stopped (see `stop_unseen_media`).
    pub tick: u64,
    pub seen: u64,
    /// Frames from across the video being previewed.
    strip: Option<StripView>,
    /// Quick Look's own window: where it opened this time (kept while it's open, so the system
    /// is free to move it), and where it was last (outer top left, inner size), to open there
    /// next time.
    win_home: Option<(egui::Pos2, Vec2)>,
    win_last: Option<(egui::Pos2, Vec2)>,
    /// Play this sound or video as soon as the preview has it (Space, K, Auto-Audition, a
    /// tile's play button).
    pub want_play: Option<PathBuf>,
    /// Auto-Audition: the file waiting out the delay, and since when (egui time).
    pub audition: Option<(PathBuf, f64)>,
    /// The file Auto-Audition last started, so it isn't started again while it stays selected
    /// (after Stop or Pause, say). Cleared when the preview moves on.
    pub auditioned: Option<PathBuf>,
    /// Play the sound over and over.
    pub loop_file: bool,
}

impl Look {
    /// Stop the sound or video playing in the preview.
    pub fn stop_media(&mut self) {
        self.player = None;
        self.video = None;
    }

    /// Close Quick Look. What it was playing stops, rather than carrying on in the preview pane.
    pub fn close(&mut self) {
        self.open = false;
        self.full = false;
        // The Files preview pane shows the list's file again, not the tile Quick Look showed.
        self.from_map = false;
        self.stop_media();
    }
}

/// A video's filmstrip: being read, then its frames.
struct StripView {
    path: PathBuf,
    rx: Option<mpsc::Receiver<Result<(crate::video::Info, Vec<crate::video::Frame>), String>>>,
    frames: Vec<(f64, egui::TextureHandle)>,
    /// The video's length, from the filmstrip's reading of it.
    length: Option<f64>,
    /// Its sound's shape and the seconds that covers, read after the frames (`None` while
    /// reading, `Some(None)` when it has no sound).
    wave_rx: Option<mpsc::Receiver<Option<(Vec<f32>, f64)>>>,
    wave: Option<Option<(Vec<f32>, f64)>>,
}

/// The filmstrip's height, and the sound's under it.
const STRIP_H: f32 = 56.0;
const STRIP_WAVE_H: f32 = 30.0;
/// Stretches in a video's sound on its timeline.
const STRIP_WAVE_BARS: usize = 600;

/// A video playing in a preview, and its picture.
pub(super) struct VideoView {
    pub video: crate::video::Video,
    tex: Option<egui::TextureHandle>,
    serial: u64,
    /// While the time slider is dragged: whether it was playing before, and where it's at.
    scrub: Option<(bool, f64)>,
}

impl VideoView {
    /// A view of a video just started elsewhere (a treemap tile).
    pub(super) fn new(video: crate::video::Video) -> Self {
        VideoView { video, tex: None, serial: 0, scrub: None }
    }

    /// The newest frame, as a texture (shared with the preview, whichever draws first).
    pub(super) fn frame(&mut self, ctx: &egui::Context) -> Option<(egui::TextureId, Vec2)> {
        if let Some(f) = self.video.take_frame(&mut self.serial) {
            let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
            match &mut self.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("preview-video", img, egui::TextureOptions::LINEAR)),
            }
        }
        self.tex.as_ref().map(|t| (t.id(), t.size_vec2()))
    }
}

impl Look {
    /// What a file decoded to, if it's in the cache.
    pub(super) fn cached(&self, path: &Path) -> Option<&Content> {
        self.cache.iter().find(|c| c.0 == path).map(|c| &c.2)
    }
}

/// The kind of preview a file gets, from its extension.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    Image,
    /// Linear-light images, shown through an sRGB display transform.
    LinearImage,
    Text,
    /// SVG: drawn, with the source a click away.
    Drawing,
    /// A font: a specimen.
    Font,
    /// Camera RAW: the camera's own preview inside it.
    Raw,
    /// Photoshop: the flattened picture.
    Psd,
    /// A spreadsheet or CSV file: its cells.
    Sheet,
    /// A SQLite database: its tables.
    Database,
    /// A 3D model: drawn, to turn about.
    Model,
    /// A Gaussian splat scene: drawn as points, to turn about.
    Splat,
    /// Word, PowerPoint or OpenDocument: formatted.
    Doc,
    /// MIDI: a piano roll.
    Midi,
    /// A colour profile (gamut and curves drawn) or palette (swatches).
    Colour,
    /// GeoJSON, GPX or KML: the shapes drawn.
    Map,
    /// DXF drawn; DWG, STEP and IGES described.
    Cad,
    /// An app's own format: the picture it saved inside.
    Saved,
    /// DICOM or FITS: decoded here.
    Science,
    /// A colour cube (.scube): a test picture before and after.
    Lut,
    /// Arrays and tables of numbers: a chart.
    Numbers,
    /// GPU textures and Apple icons: the largest picture.
    Texture,
    /// Instruments, tunings and haptics: a key map or chart.
    Music,
    /// Programs, libraries, AI model files and USD packages: their parts as a tree.
    Program,
    DiskImage,
    /// Video, sound or PDF: a picture or sound from the system.
    Media(crate::media::Media),
    Other,
}

pub(super) fn kind_of(name: &str) -> Kind {
    crate::formats::by_name(name).map_or(Kind::Other, kind_for)
}

/// The kind of preview a format gets.
pub(super) fn kind_for(f: &crate::formats::Format) -> Kind {
    use crate::formats::Category as C;
    use crate::media::Media;
    match f.category {
        C::Picture => Kind::Image,
        C::LinearPicture => Kind::LinearImage,
        C::Text => Kind::Text,
        C::Drawing => Kind::Drawing,
        C::Font => Kind::Font,
        C::Raw => Kind::Raw,
        C::Photoshop => Kind::Psd,
        C::Spreadsheet => Kind::Sheet,
        C::Video => Kind::Media(Media::Video),
        C::Audio => Kind::Media(Media::Audio),
        C::Pdf => Kind::Media(Media::Pdf),
        C::SystemPicture => Kind::Media(Media::Picture),
        C::Document => Kind::Doc,
        C::Midi => Kind::Midi,
        C::Colour => Kind::Colour,
        C::Map => Kind::Map,
        C::Cad => Kind::Cad,
        C::Saved => Kind::Saved,
        C::Science => Kind::Science,
        C::ColourLut => Kind::Lut,
        C::Numbers => Kind::Numbers,
        C::Texture => Kind::Texture,
        C::Music => Kind::Music,
        C::Program | C::AiModel | C::Scene => Kind::Program,
        C::DiskImage => Kind::DiskImage,
        C::Database => Kind::Database,
        C::Model => Kind::Model,
        C::Splat => Kind::Splat,
    }
}

/// Files that may hold a splat scene though their kind says otherwise: PLY (mesh or
/// splats), GLB (model or splats), web pages (SuperSplat exports) and a loose SOG scene's
/// meta.json.
fn may_be_splat(path: &Path) -> bool {
    let ext = path.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "ply" | "glb" | "html" | "htm") || path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("meta.json") || n.eq_ignore_ascii_case("lod-meta.json"))
}

fn load_splat(path: &Path) -> Content {
    match crate::splat::read(path, crate::splat::Limits::PREVIEW) {
        Ok(scene) => Content::Splat { scene: Arc::new(scene), tex: None, drawn: SplatDrawn::default() },
        Err(e) => Content::Error(e),
    }
}

/// Read a file for its preview. Runs on a worker thread.
fn load(path: &Path, kind: Kind, size: u64) -> Content {
    // A LightCraft library: a folder, shown as one.
    if !crate::fsys::remote::is_remote(path) && path.is_dir() && crate::lightcraft::is_library(path) {
        return match crate::lightcraft::read(path) {
            Ok((blocks, facts)) => Content::Doc { blocks: Arc::new(blocks), facts },
            Err(e) => Content::Error(e),
        };
    }
    // A Swift module (a folder, or one compiled file) or interface.
    if !crate::fsys::remote::is_remote(path) && !crate::fsys::archive::inside(path) && crate::swiftmod::claims(path) {
        return match crate::swiftmod::read(path) {
            Ok(m) => Content::Swift(Arc::new(m)),
            Err(e) => Content::Error(e),
        };
    }
    // An Xcode asset catalog: a folder, shown as a grid of what's in it.
    if !crate::fsys::remote::is_remote(path) && path.is_dir() && path.file_name().is_some_and(|n| crate::texture::is_catalog(&n.to_string_lossy())) {
        return match crate::texture::catalog(path) {
            Ok(c) => Content::Gallery(Arc::new(c)),
            Err(e) => Content::Error(e),
        };
    }
    // A Core ML package: a folder, shown as the model in it.
    if !crate::fsys::remote::is_remote(path) && path.is_dir() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mlpackage")) {
        return match crate::modelfile::read(path) {
            Ok(t) => Content::Tree { tree: Arc::new(t), text: None },
            Err(e) => Content::Error(e),
        };
    }
    // A Gaussian splat training project or capture: a folder, shown as one.
    if !crate::fsys::remote::is_remote(path) && path.is_dir() {
        if let Some(p) = crate::splat::project::read(path) {
            let (blocks, facts) = crate::splat::project::describe(path, &p);
            return Content::Doc { blocks: Arc::new(blocks), facts };
        }
    }
    // On a server: fetched to a temporary copy first (not huge ones).
    if crate::fsys::remote::is_remote(path) {
        let archive = path.file_name().is_some_and(|n| crate::fsys::archive::is_archive(&n.to_string_lossy()));
        let limit = match kind {
            Kind::Other if !archive => 1 << 20,
            Kind::Media(crate::media::Media::Video) => 64 << 20,
            _ => IMAGE_MAX_FILE,
        };
        if size > limit {
            return Content::Error(format!("Too big to preview from the server ({})", crate::scan::human(size)));
        }
        return match crate::fsys::remote::fetch(path, limit) {
            Ok(tmp) => load(&tmp, kind, size),
            Err(e) => Content::Error(format!("Couldn't fetch it from the server: {}", crate::fsys::remote::describe(&e))),
        };
    }
    // Inside an archive: taken out to a temporary file first (not huge ones).
    if crate::fsys::archive::inside(path) {
        if size > IMAGE_MAX_FILE {
            return Content::Error("Too big to preview from inside the archive".into());
        }
        return match files::archive_temp(path) {
            Ok(tmp) => {
                let c = load(&tmp, kind, size);
                if let Some(d) = tmp.parent() {
                    let _ = std::fs::remove_dir_all(d);
                }
                c
            }
            Err(e) => Content::Error(format!("Couldn't read it from the archive: {e}")),
        };
    }
    // An archive: what's in it.
    if path.file_name().is_some_and(|n| crate::fsys::archive::is_archive(&n.to_string_lossy())) {
        return match crate::fsys::archive::index(path) {
            Ok(ix) => Content::Archive(Arc::new(crate::archtree::Tree::build(&ix, path, size))),
            Err(e) => Content::Error(e),
        };
    }
    // The name's kind, unless the file's first bytes say it's something else.
    let kind = checked(path, kind);
    if kind != Kind::Splat && may_be_splat(path) && crate::splat::claims(path) {
        return load_splat(path);
    }
    match kind {
        Kind::Image | Kind::LinearImage => load_image(path, kind == Kind::LinearImage, size),
        Kind::Texture => match crate::texture::read(path) {
            Ok(p) => {
                let (w, h) = p.image.dimensions();
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &p.image)),
                    tex: None,
                    size: [w, h],
                    info: p.info,
                    poster: false,
                    source: None,
                    facts: p.facts,
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Program => program_tree(path, size),
        Kind::Music => match crate::music::read(path) {
            Ok(d) => Content::Data(Arc::new(d)),
            Err(e) => Content::Error(e),
        },
        Kind::Numbers => match crate::numbers::read(path) {
            Ok(d) => Content::Data(Arc::new(d)),
            Err(e) => Content::Error(e),
        },
        Kind::Text => match load_text(path) {
            Content::Text { text, truncated, .. } => numeric(as_tree(path, size, coloured(path, text, truncated))),
            Content::Binary => hex(path, size),
            c => c,
        },
        Kind::Doc => load_doc(path),
        Kind::Sheet => match crate::sheets::read(path, crate::sheets::ROWS, crate::sheets::COLS) {
            Ok(b) => Content::Sheet(Arc::new(b)),
            Err(e) => Content::Error(e),
        },
        // PLY files can hold meshes, point clouds or splat scenes: the header says which.
        Kind::Splat => load_splat(path),
        Kind::Model => match crate::model3d::read(path) {
            Ok(mesh) => Content::Model { mesh: Arc::new(mesh), tex: None, drawn: None },
            // A Windows object file (.obj) and the like: shown as any other file.
            Err(e) if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("obj")) && e.contains("object file") => Content::Binary,
            Err(e) => Content::Error(e),
        },
        Kind::Database => match crate::tables::read_sqlite(path, crate::sheets::ROWS, crate::sheets::COLS, true) {
            Ok(b) => Content::Sheet(Arc::new(b)),
            Err(e) => Content::Error(e),
        },
        Kind::Psd => match crate::psdview::preview(path) {
            Ok((p, layers)) => {
                let img = image::DynamicImage::ImageRgba8(p.image);
                let img = if img.width() > SHOW_MAX || img.height() > SHOW_MAX { img.thumbnail(SHOW_MAX, SHOW_MAX) } else { img };
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)),
                    tex: None,
                    size: p.size,
                    info: if p.thumbnail_only { "Photoshop's small thumbnail (the document is too large to show in full)".into() } else { "The flattened picture".into() },
                    poster: false,
                    source: None,
                    facts: layers,
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Raw => match crate::camraw::preview(path, 0) {
            Ok(r) => {
                let img = if r.image.width() > SHOW_MAX || r.image.height() > SHOW_MAX { r.image.thumbnail(SHOW_MAX, SHOW_MAX) } else { r.image };
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)),
                    tex: None,
                    size: [w, h],
                    info: "The camera's preview".into(),
                    poster: true,
                    source: None,
                    facts: r.facts,
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Colour if crate::palette::is_palette(&path.to_string_lossy()) || !crate::iccview::looks_like(path) => match crate::palette::read(path) {
            Ok(p) => Content::Palette(Arc::new(p)),
            Err(e) => Content::Error(e),
        },
        Kind::Colour => match crate::iccview::read(path) {
            Ok(p) => {
                let (w, h, rgba) = p.draw(720);
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)),
                    tex: None,
                    size: [w, h],
                    info: if p.primaries.is_some() { "The profile's primaries (solid) against sRGB's (dashed) over the colours the eye sees, and its tone curves".into() } else { "The profile's tone curves".into() },
                    poster: true,
                    source: None,
                    facts: p.facts(),
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Midi => match crate::midiview::read(path) {
            Ok(song) => {
                let (w, h) = (1200, 400);
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &song.roll(w, h))),
                    tex: None,
                    size: [w, h],
                    info: "Every note against time (across) and pitch (up), coloured by channel".into(),
                    poster: true,
                    source: None,
                    facts: song.facts,
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Cad if crate::cadview::is_dxf(path) || crate::cadview::is_dwg(path) => match if crate::cadview::is_dwg(path) { crate::cadview::read_dwg(path) } else { crate::cadview::read_dxf(path) } {
            Ok(d) => {
                let (w, h) = d.fit(1400);
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &d.draw(w, h))),
                    tex: None,
                    size: [w, h],
                    info: "Drawn from the file's lines and curves; text isn't drawn".into(),
                    poster: true,
                    source: None,
                    facts: d.facts,
                }
            }
            // A DWG that couldn't be converted still says what it is.
            Err(e) => match crate::cadview::is_dwg(path).then(|| crate::cadview::read_info(path)).and_then(Result::ok) {
                Some(i) => Content::Doc { blocks: Arc::new(i.blocks), facts: i.facts },
                None => Content::Error(e),
            },
        },
        Kind::Cad => match crate::cadview::read_info(path) {
            Ok(i) => Content::Doc { blocks: Arc::new(i.blocks), facts: i.facts },
            Err(e) => Content::Error(e),
        },
        Kind::DiskImage => match crate::diskimage::read(path) {
            Ok(crate::diskimage::Disk::Listing { index, facts }) => {
                let mut tree = crate::archtree::Tree::build(&index, path, size);
                // A disc isn't compressed: keep the count and the largest file, with the disc's own details first.
                let kept: Vec<_> = tree.facts.drain(..).filter(|f| matches!(f.0, "Contents" | "Largest")).collect();
                tree.facts = facts;
                tree.facts.extend(kept);
                Content::Archive(Arc::new(tree))
            }
            Ok(crate::diskimage::Disk::Details { blocks, facts }) => Content::Doc { blocks: Arc::new(blocks), facts },
            Err(e) => Content::Error(e),
        },
        Kind::Science => match crate::sciimage::read(path) {
            Ok(s) => Content::Image {
                look: None,
                pixels: Some(egui::ColorImage::from_rgba_unmultiplied([s.width as usize, s.height as usize], &s.rgba)),
                tex: None,
                size: [s.width, s.height],
                info: String::new(),
                poster: false,
                source: None,
                facts: s.facts,
            },
            Err(e) => Content::Error(e),
        },
        Kind::Lut => match crate::lutfile::read(path) {
            Ok(lut) => {
                let (w, h, px) = lut.preview();
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px)),
                    tex: None,
                    size: [w, h],
                    info: "A test picture before (top) and after (middle)".into(),
                    poster: true,
                    source: None,
                    facts: lut.facts(&name),
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Saved => match crate::savedpic::read(path) {
            Ok(s) => match s.picture {
                Some(img) => {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let app = s.facts.first().map(|f| f.1.clone()).unwrap_or_default();
                    Content::Image {
                        look: None,
                        pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)),
                        tex: None,
                        size: [w, h],
                        info: format!("The picture {app} saved inside the file"),
                        poster: true,
                        source: None,
                        facts: s.facts,
                    }
                }
                None => {
                    use crate::help::doc::{Block, Span};
                    let plain = |t: String| vec![Span { text: t, ..Default::default() }];
                    let app = s.facts.first().map(|f| f.1.clone()).unwrap_or_default();
                    let mut blocks = vec![Block::Heading { level: 1, spans: plain(format!("{app} file")), id: String::new() }];
                    for (k, v) in s.facts.iter().skip(1) {
                        blocks.push(Block::Para(vec![Span { text: format!("{k}: "), bold: true, ..Default::default() }, Span { text: v.clone(), ..Default::default() }]));
                    }
                    blocks.push(Block::Rule);
                    let note = s.note.clone().unwrap_or_else(|| format!("There's no picture saved inside it, and Filescape can't draw {app} files itself."));
                    blocks.push(Block::Para(plain(note)));
                    if let Some(r) = &s.refs {
                        blocks.extend(r.blocks());
                    }
                    Content::Doc { blocks: Arc::new(blocks), facts: s.facts }
                }
            },
            Err(e) => Content::Error(e),
        },
        Kind::Map => match crate::geoview::read(path) {
            Ok(g) => {
                let (w, h) = g.fit(1200);
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &g.draw(w, h))),
                    tex: None,
                    size: [w, h],
                    info: "Drawn from the file: no map is fetched to go behind it".into(),
                    poster: true,
                    source: None,
                    facts: g.facts,
                }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Font => match crate::fontview::read(path) {
            Ok(f) => {
                let mut facts = vec![("Font", f.about.line())];
                if let Some((kind, packed)) = f.about.packed {
                    facts.push(("Web font", format!("{kind}, packed to {} ({}% of the font's {})", crate::scan::human(packed as u64), (packed * 100).checked_div(f.about.unpacked).unwrap_or(0), crate::scan::human(f.about.unpacked as u64))));
                }
                Content::Font { font: Arc::new(f), facts, tex: None, drawn: [0, 0], want: None }
            }
            Err(e) => Content::Error(e),
        },
        Kind::Drawing => match crate::svg::render(path, SHOW_MAX.min(1600)) {
            Ok(d) => {
                let source = match load_text(path) {
                    Content::Text { text, truncated, .. } => Some((text, truncated)),
                    _ => None, // .svgz: compressed, no source to show
                };
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], &d.rgba)),
                    tex: None,
                    size: [d.natural[0].round().max(1.0) as u32, d.natural[1].round().max(1.0) as u32],
                    info: "Vector drawing (sharp at any size)".into(),
                    poster: false,
                    source: source.or(Some((String::new(), false))),
                    facts: Vec::new(),
                }
            }
            // Not a drawing resvg can read: show the markup.
            Err(_) => load_text(path),
        },
        Kind::Media(crate::media::Media::Audio) => Content::Sound {
            play: path.to_path_buf(),
            info: crate::soundinfo::read(path),
            peaks: {
                let slot: Arc<std::sync::OnceLock<Option<Arc<[f32]>>>> = Default::default();
                let (p, fill) = (path.to_path_buf(), slot.clone());
                let spawned = std::thread::Builder::new().name("filescape-waveform".into()).spawn(move || {
                    let _ = fill.set(crate::wave::peaks(&p, WAVE_BARS).ok().map(Into::into));
                });
                if spawned.is_err() {
                    let _ = slot.set(crate::wave::peaks(path, WAVE_BARS).ok().map(Into::into));
                }
                slot
            },
            cover: None,
        },
        // Every page, drawn here; the system's picture of the first page when it can't be.
        Kind::Media(crate::media::Media::Pdf) => match crate::pdfview::open(path) {
            Ok(doc) => Content::Pdf(Arc::new(PdfShown { doc, pages: Default::default() })),
            Err(e) => match crate::media::thumbnail(path, 1024) {
                Ok((w, h, rgba)) => Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba)),
                    tex: None,
                    size: [w as u32, h as u32],
                    info: "The first page, drawn by the system".into(),
                    poster: true,
                    source: None,
                    facts: Vec::new(),
                },
                Err(_) => Content::Error(e),
            },
        },
        Kind::Media(m) => match if m == crate::media::Media::Video { crate::video::poster(path, 1024) } else { crate::media::thumbnail(path, 1024) } {
            Ok((w, h, rgba)) => Content::Image {
                look: None,
                pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba)),
                tex: None,
                size: [w as u32, h as u32],
                info: match m {
                    crate::media::Media::Pdf => "The first page".into(),
                    crate::media::Media::Picture => "Drawn by the system".into(),
                    _ => "A frame from the video".into(),
                },
                poster: true,
                source: None,
                facts: Vec::new(),
            },
            Err(_) => Content::Error(match m {
                crate::media::Media::Pdf => "No picture of this PDF: it couldn't be drawn (it may be damaged or password-protected, or the system can't draw PDFs)".into(),
                crate::media::Media::Picture => {
                    if cfg!(windows) {
                        "The system can't draw this picture. Windows needs the free HEIF and AV1 Video Extensions from the Microsoft Store for HEIC and AVIF.".into()
                    } else if cfg!(target_os = "macos") {
                        "The system couldn't draw this picture (it may be damaged).".into()
                    } else {
                        "No program here can draw this picture: install libheif's heif-thumbnailer (for HEIC) or ffmpeg (for AVIF).".into()
                    }
                }
                _ => "No picture of this video: the system has no thumbnailer for it".into(),
            }),
        },
        Kind::Other if crate::structview::is_strings_table(&path.to_string_lossy()) => match crate::structview::read_strings(path) {
            Ok(b) => Content::Sheet(Arc::new(b)),
            Err(_) => load(path, Kind::Text, size),
        },
        Kind::Other if is_binary_plist(path) => as_tree(path, size, Content::Binary),
        Kind::Other if crate::structview::wants_tree(&path.to_string_lossy(), b"") => match load_text(path) {
            Content::Text { text, truncated, .. } => as_tree(path, size, coloured(path, text, truncated)),
            _ => hex(path, size),
        },
        Kind::Other => {
            // Unknown or missing extension: its first bytes may say what it is.
            if let Some(k) = sniffed(path).filter(|k| *k != Kind::Other) {
                return load(path, k, size);
            }
            // Otherwise show it as text if it looks like text.
            match load_text(path) {
                Content::Text { text, truncated, .. } if size <= TEXT_MAX as u64 * 4 => numeric(coloured(path, text, truncated)),
                Content::Error(e) => Content::Error(e),
                // Neither: its bytes, and the readable text in them.
                _ => hex(path, size),
            }
        }
    }
}

/// A program's, library's or model file's parts as a tree; an .asar archive's files as a listing.
fn program_tree(path: &Path, size: u64) -> Content {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if [".usdz", ".usdc", ".usd"].iter().any(|x| name.ends_with(x)) {
        return match crate::scene::read(path) {
            Ok(t) => Content::Tree { tree: Arc::new(t), text: None },
            Err(e) => Content::Error(e),
        };
    }
    let model = [".gguf", ".safetensors", ".onnx", ".mlmodel"].iter().any(|x| name.ends_with(x));
    if model {
        return match crate::modelfile::read(path) {
            Ok(t) => Content::Tree { tree: Arc::new(t), text: None },
            Err(e) => Content::Error(e),
        };
    }
    match crate::program::read(path) {
        Ok(crate::program::Shown::Tree(t)) => Content::Tree { tree: Arc::new(t), text: None },
        Ok(crate::program::Shown::Listing(ix, facts)) => {
            let mut tree = crate::archtree::Tree::build(&ix, path, size);
            // Not compressed: keep the count and the largest file, after what it is.
            let kept: Vec<_> = tree.facts.drain(..).filter(|f| matches!(f.0, "Contents" | "Unpacked" | "Largest" | "Warning")).collect();
            tree.facts = facts;
            tree.facts.extend(kept);
            Content::Archive(Arc::new(tree))
        }
        Err(e) => Content::Error(e),
    }
}

/// The kind a file's first bytes say it is, for a file whose name doesn't say.
fn sniffed(path: &Path) -> Option<Kind> {
    use std::io::Read;
    let mut head = [0u8; 32];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    crate::formats::sniff(&head[..n]).map(kind_for)
}

fn load_image(path: &Path, linear: bool, size: u64) -> Content {
    use crate::imagelook::{Planes, View};
    let picture = |planes: Planes, full: [u32; 2], info: String, facts: Vec<(&'static str, String)>| {
        let (w, h, rgba) = planes.render(&View::default());
        Content::Image {
            pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba)),
            tex: None,
            size: full,
            info,
            poster: false,
            source: None,
            facts,
            look: Some(Box::new(ImageLook { planes, view: View::default(), drawn: View::default() })),
        }
    };
    // OpenEXR: every layer (render passes), not only the main picture.
    let exr = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr"));
    if exr && size <= IMAGE_MAX_FILE
        && let Ok(planes) = crate::imagelook::Planes::read_exr(path, SHOW_MAX as usize)
    {
        let full = planes.layers[0].full;
        let n = planes.layers.len();
        let mut facts = Vec::new();
        if n > 1 {
            facts.push(("Layers", planes.layers.iter().map(|l| l.label()).collect::<Vec<_>>().join(", ")));
        }
        let info = format!("{} · linear, shown as sRGB", if n == 1 { "1 layer".to_string() } else { format!("{n} layers") });
        return picture(planes, full, info, facts);
    }
    match open_image(path, size) {
        Ok(img) => {
            let full = [img.width(), img.height()];
            let info = describe(img.color());
            let planes = Planes::from_image(&img, linear, SHOW_MAX as usize);
            let info = if planes.linear { format!("{info} · linear, shown as sRGB") } else { info };
            picture(planes, full, info, Vec::new())
        }
        Err(e) => Content::Error(e),
    }
}

/// A picture's channels and layers, and which of them is showing.
pub(super) struct ImageLook {
    planes: crate::imagelook::Planes,
    view: crate::imagelook::View,
    /// The view the texture was drawn for.
    drawn: crate::imagelook::View,
}

/// The row over a picture: which layer, which channel, and (for high dynamic range pictures)
/// the exposure.
fn image_controls(ui: &mut egui::Ui, path: &Path, lk: &mut ImageLook) {
    let p = &lk.planes;
    let v = &mut lk.view;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if p.layers.len() > 1 {
            let mut layer = v.layer;
            egui::ComboBox::from_id_salt(("look-layer", path)).selected_text(p.layers[v.layer].label()).width(150.0).show_ui(ui, |ui| {
                for (i, l) in p.layers.iter().enumerate() {
                    ui.selectable_value(&mut layer, i, l.label());
                }
            });
            if layer != v.layer {
                v.layer = layer;
                v.channel = None;
            }
        }
        let l = &p.layers[v.layer];
        let colour = l.channels.len() > 1;
        if colour {
            ui.selectable_value(&mut v.channel, None, "Colour").on_hover_text("All channels together");
        }
        for (i, (name, _)) in l.channels.iter().enumerate() {
            let tip = match name.to_ascii_uppercase().as_str() {
                "R" => "Red only".to_string(),
                "G" => "Green only".to_string(),
                "B" => "Blue only".to_string(),
                "A" => "Transparency (alpha): white is solid".to_string(),
                "Z" => "Depth: near is dark, far is light".to_string(),
                _ => format!("The {name} channel only"),
            };
            if colour {
                ui.selectable_value(&mut v.channel, Some(i), name.as_str()).on_hover_text(tip);
            }
        }
        if p.linear {
            ui.add_space(6.0);
            ui.add(egui::Slider::new(&mut v.exposure, -8.0..=8.0).step_by(0.25).text("stops").fixed_decimals(2))
                .on_hover_text("Exposure: each stop doubles or halves the light, to see into the highlights and shadows");
            if v.exposure != 0.0 && ui.small_button("Reset").clicked() {
                v.exposure = 0.0;
            }
        }
    });
    ui.add_space(2.0);
}

/// Open an image file, refusing big files and huge dimensions rather than risk the memory.
fn open_image(path: &Path, size: u64) -> Result<image::DynamicImage, String> {
    if size > IMAGE_MAX_FILE {
        return Err(format!("Too big to preview ({}).", crate::scan::human(size)));
    }
    // JPEG XL is read through a hook (done once; also at start-up).
    jxl_oxide::integration::register_image_decoding_hook();
    // JPEG 2000 is decoded here (hayro-jpeg2000), its size checked before anything is decoded.
    if path.extension().is_some_and(|e| matches!(e.to_string_lossy().to_ascii_lowercase().as_str(), "jp2" | "j2k" | "j2c" | "jpc" | "jpf" | "jpg2"))
        || std::fs::File::open(path).ok().and_then(|mut f| {
            let mut head = [0u8; 12];
            std::io::Read::read_exact(&mut f, &mut head).ok()?;
            crate::formats::sniff(&head).filter(|f| f.id == "jp2")
        }).is_some()
    {
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't open it: {e}"))?;
        return crate::sciimage::jpeg2000(&bytes, 16_384).map(image::DynamicImage::ImageRgba8);
    }
    let mut reader = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| format!("Couldn't open it: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 << 20);
    reader.limits(limits);
    let jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
    match reader.decode() {
        Ok(i) => Ok(i),
        Err(image::ImageError::Limits(_)) => Err("Too large to preview safely.".into()),
        // 12-bit and arithmetic-coded JPEGs, which the usual decoder can't read.
        Err(e) => {
            if jpeg && let Ok(b) = std::fs::read(path) && crate::jpegx::needs(&b) {
                return crate::jpegx::decode(&b);
            }
            Err(format!("Couldn't read the image: {e}"))
        }
    }
}

/// Decode an image file for display, no larger than `max` pixels across: the pixels, the full
/// size and a description of the pixel format. Linear-light and float images go through the sRGB
/// curve. Runs on worker threads (thumbnails).
pub(super) fn decode_image(path: &Path, linear: bool, size: u64, max: u32) -> Result<(egui::ColorImage, [u32; 2], String), String> {
    let (img, (w, h)) = match (!linear).then(|| jpeg_scaled(path, size, max)).flatten() {
        Some(scaled) => scaled,
        None => {
            let img = open_image(path, size)?;
            let wh = (img.width(), img.height());
            (img, wh)
        }
    };
    let info = describe(img.color());
    let small = if w > max || h > max { img.thumbnail(max, max) } else { img };
    let pixels = if linear || matches!(small.color(), image::ColorType::Rgb32F | image::ColorType::Rgba32F) {
        // Scene-linear floats: through the sRGB transfer curve for display.
        let f = small.to_rgba32f();
        let px: Vec<Color32> = f
            .pixels()
            .map(|p| {
                let c = |v: f32| (srgb(v) * 255.0).round().clamp(0.0, 255.0) as u8;
                Color32::from_rgba_unmultiplied(c(p[0]), c(p[1]), c(p[2]), (p[3].clamp(0.0, 1.0) * 255.0).round() as u8)
            })
            .collect();
        egui::ColorImage::new([f.width() as usize, f.height() as usize], px)
    } else {
        let rgba = small.to_rgba8();
        egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw())
    };
    let info = if linear { format!("{info} · linear, shown as sRGB") } else { info };
    Ok((pixels, [w, h], info))
}

/// A big JPEG wanted much smaller (a thumbnail, a tile preview) decoded straight at a fraction of
/// its size (1/2, 1/4 or 1/8, still at least `max` across), which skips most of the work of
/// decoding every pixel and then shrinking: a 24-megapixel photo comes out several times faster.
/// The picture and the photo's full size; `None` for anything else (decoded as usual).
fn jpeg_scaled(path: &Path, size: u64, max: u32) -> Option<(image::DynamicImage, (u32, u32))> {
    if size > IMAGE_MAX_FILE || max == 0 || max > u16::MAX as u32 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if !bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(&bytes));
    d.read_info().ok()?;
    let info = d.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    // Not worth it unless at least halving; CMYK and 16-bit go the usual way.
    if w < max * 2 && h < max * 2 || w > 16_384 || h > 16_384 || !matches!(info.pixel_format, jpeg_decoder::PixelFormat::L8 | jpeg_decoder::PixelFormat::RGB24) {
        return None;
    }
    d.set_max_decoding_buffer_size(512 << 20);
    let (sw, sh) = d.scale(max as u16, max as u16).ok()?;
    let px = d.decode().ok()?;
    let img = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(sw as u32, sh as u32, px)?),
        _ => image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(sw as u32, sh as u32, px)?),
    };
    Some((img, (w, h)))
}

/// Linear light to the sRGB display curve.
fn srgb(v: f32) -> f32 {
    crate::imagelook::srgb(v)
}

fn describe(c: image::ColorType) -> String {
    use image::ColorType as C;
    let (ch, bits) = match c {
        C::L8 => ("Grey", "8-bit"),
        C::La8 => ("Grey + alpha", "8-bit"),
        C::Rgb8 => ("RGB", "8-bit"),
        C::Rgba8 => ("RGBA", "8-bit"),
        C::L16 => ("Grey", "16-bit"),
        C::La16 => ("Grey + alpha", "16-bit"),
        C::Rgb16 => ("RGB", "16-bit"),
        C::Rgba16 => ("RGBA", "16-bit"),
        C::Rgb32F => ("RGB", "32-bit float"),
        C::Rgba32F => ("RGBA", "32-bit float"),
        _ => ("Colour", "other"),
    };
    format!("{ch}, {bits}")
}

fn load_text(path: &Path) -> Content {
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return Content::Error(crate::fsys::listing::describe(&e)),
    };
    let mut buf = Vec::with_capacity(16 << 10);
    if let Err(e) = (&mut f).take(TEXT_MAX as u64 + 1).read_to_end(&mut buf) {
        return Content::Error(crate::fsys::listing::describe(&e));
    }
    let truncated = buf.len() > TEXT_MAX;
    buf.truncate(TEXT_MAX);
    let Some(text) = decode_text(&buf) else {
        return Content::Binary;
    };
    Content::Text { text, truncated, colours: None, shader: None }
}

/// Text, with syntax colours if it's code (not Markdown, which has its own view).
fn coloured(path: &Path, text: String, truncated: bool) -> Content {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let info = crate::shader::read_file(path, Some(&text));
    let colours = if is_markdown(&name) {
        None
    } else {
        // Shading languages syntect has no grammar for (HLSL, Metal, OSL…) borrow C++'s.
        crate::highlight::colour(&name, &text).or_else(|| info.as_ref().and_then(|i| i.lang.grammar()).and_then(|g| crate::highlight::colour_lang(g, &text))).map(Arc::new)
    };
    let shader = info.map(|info| {
        // Checked and planned now, in the background; drawn only when asked.
        let ready = crate::shaderrun::prepare(path, Some(&text)).map(Arc::new);
        let mut md = info.markdown();
        if let Some(r) = &ready {
            md.push_str("\n");
            md.push_str(&r.markdown());
        }
        // A material's document keeps its tree of nodes or prims beside the picture.
        let tree = crate::scene::claims(&name).then(|| crate::scene::read(path).ok()).flatten().map(Arc::new);
        Arc::new(ShaderShown { blocks: crate::help::doc::parse(&md), info, ready, tree, drawn: std::sync::Mutex::new(None), live: Default::default() })
    });
    Content::Text { text, truncated, colours, shader }
}

/// The text in `b`: UTF-8, or UTF-16 (what PowerShell and many Windows tools write), with or
/// without a byte-order mark. None if it looks binary.
pub(super) fn decode_text(b: &[u8]) -> Option<String> {
    let utf16 = |le: bool, b: &[u8]| -> String {
        let units = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
        char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect()
    };
    let text = if let Some(rest) = b.strip_prefix(&[0xff, 0xfe]) {
        utf16(true, rest)
    } else if let Some(rest) = b.strip_prefix(&[0xfe, 0xff]) {
        utf16(false, rest)
    } else if !is_binary(b) {
        let t = String::from_utf8_lossy(b);
        t.strip_prefix('\u{feff}').unwrap_or(&t).to_string()
    } else {
        // No mark: UTF-16 if nearly every other byte is zero and the rest aren't.
        let head = &b[..b.len().min(8192) & !1];
        let (even, odd) = head.chunks_exact(2).fold((0, 0), |(e, o), c| (e + (c[0] == 0) as usize, o + (c[1] == 0) as usize));
        let n = head.len() / 2;
        if n >= 2 && odd * 10 >= n * 9 && even * 10 < n {
            utf16(true, b)
        } else if n >= 2 && even * 10 >= n * 9 && odd * 10 < n {
            utf16(false, b)
        } else {
            return None;
        }
    };
    // Control characters other than tabs and line ends mean it wasn't text after all.
    (!text.chars().take(4096).any(|c| c == '\0')).then_some(text)
}

/// NUL bytes near the start, or UTF-16 without a BOM, mean it isn't text we can show.
pub(super) fn is_binary(b: &[u8]) -> bool {
    b.iter().take(8192).any(|&c| c == 0)
}

impl Look {
    /// The content for a file, starting to read it if needed. None while it's being read.
    fn get(&mut self, ctx: &egui::Context, path: &Path, e: &Entry) -> Option<&mut Content> {
        if let Some((p, m, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(c) => {
                    let (p, m) = (p.clone(), *m);
                    self.pending = None;
                    self.cache.push_front((p, m, c));
                    self.cache.truncate(CACHE);
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(40)),
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        let at = self.cache.iter().position(|(p, m, _)| p == path && *m == e.modified);
        match at {
            Some(i) => {
                let item = self.cache.remove(i).unwrap();
                self.cache.push_front(item);
                Some(&mut self.cache[0].2)
            }
            None => {
                if self.pending.as_ref().is_none_or(|(p, m, _)| p != path || *m != e.modified) {
                    let (tx, rx) = mpsc::channel();
                    let (p, kind, size) = (path.to_path_buf(), kind_of(&e.name), e.size);
                    std::thread::Builder::new()
                        .name("dirmap-preview".into())
                        .spawn(move || {
                            // A decoder bug shows as an error here, not a crash of the window.
                            let c = std::panic::catch_unwind(|| load(&p, kind, size)).unwrap_or_else(|_| Content::Error("This file couldn't be read.".into()));
                            let _ = tx.send(c);
                        })
                        .ok();
                    self.pending = Some((path.to_path_buf(), e.modified, rx));
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                None
            }
        }
    }
}

/// Quick Look's own window.
fn look_viewport() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("quick-look")
}

/// Whether Ask AI can be asked about `path` from a preview: a file on this computer (not on a
/// server or inside an archive).
pub(super) fn ask_ok(path: &Path) -> bool {
    !crate::fsys::remote::is_remote(path) && !crate::fsys::archive::inside(path)
}

impl App {
    /// At the start of a frame: stop a sound or video that no preview drew last frame (the pane
    /// was closed, or the view changed), so it doesn't play on unseen.
    pub(super) fn stop_unseen_media(&mut self) {
        let look = &mut self.files.look;
        if look.seen != look.tick && (look.player.is_some() || look.video.is_some()) {
            look.stop_media();
        }
        look.tick += 1;
    }

    /// The item a preview shows: the cursor's item in the focused pane.
    pub(super) fn look_target(&self) -> Option<(PathBuf, Entry)> {
        if self.files.look.from_map {
            return self.map_target().filter(|(_, e)| !e.is_dir);
        }
        let e = self.files.cursor_entry()?;
        // A file of a numbered set, reached with Previous and Next, while its row is selected.
        let t = self.files.cur();
        if let Some((head, file)) = &t.peek
            && *head == e.name
            && let Some(f) = t.entry_named(file)
        {
            return Some((self.files.here().dir()?.join(&**file), f.clone()));
        }
        Some((self.files.here().dir()?.join(&*e.name), e))
    }

    /// Quick Look: a floating preview of the item under the cursor (or the tile picked in Storage
    /// Analysis). Arrow keys move through the list behind it; Space or Escape close it, F fills
    /// the window with it.
    pub(super) fn quick_look(&mut self, ctx: &egui::Context) {
        if !self.files.look.open {
            self.files.look.win_home = None;
            return;
        }
        let Some((path, e)) = self.look_target() else {
            self.files.look.close();
            return;
        };
        let typing = ctx.egui_wants_keyboard_input();
        let close = !typing && self.look_keys(ctx, &path);
        if close {
            self.files.look.close();
            return;
        }
        if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F)) {
            self.files.look.full = !self.files.look.full;
            if !ctx.embed_viewports() {
                ctx.send_viewport_cmd_to(look_viewport(), egui::ViewportCommand::Fullscreen(self.files.look.full));
            }
        }
        let src = if self.files.look.from_map { super::browse::Src::Map } else { super::browse::Src::Files };
        if !ctx.embed_viewports() {
            self.quick_look_window(ctx, path, e);
            return;
        }
        // Arrows and Home/End step through the folder's files without closing it.
        if !typing && self.browse_keys(ctx, src).is_some() {
            return;
        }
        let screen = ctx.content_rect();
        let size = vec2((screen.width() * 0.72).max(420.0), (screen.height() * 0.78).max(320.0));
        let full = self.files.look.full;
        let mut open = true;
        let mut ask_here = false;
        let mut win = egui::Window::new(egui::RichText::new(format!("{}", e.name)).strong())
            // A window of its own when full, so it comes back to its old size and place.
            .id(egui::Id::new(("quick-look", full)))
            .open(&mut open)
            .collapsible(false);
        win = if full {
            win.fixed_rect(screen.shrink(8.0)).resizable(false)
        } else {
            win.resizable(true).default_size(size).pivot(Align2::CENTER_CENTER).default_pos(screen.center())
        };
        win.show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.weak(facts_line(&e));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Open").clicked() {
                            let p = path.clone();
                            self.files.spawn(move || crate::actions::open(&p));
                        }
                        if self.ask_in_files() && !self.files.look.from_map && ask_ok(&path) && crate::kit::button(ui, crate::kit::Kind::Ghost, Some(crate::kit::Icon::Ai), "Ask AI").on_hover_text("Ask AI about this file, in the preview pane beside the list").clicked() {
                            ask_here = true;
                        }
                        let (icon, tip) = if full { ("Window", "Back to a window (F)") } else { ("Full screen", "Fill the window (F)") };
                        if ui.button(icon).on_hover_text(tip).clicked() {
                            self.files.look.full = !full;
                        }
                        // Previous and next file, as the arrow keys do.
                        ui.scope(|ui| ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| self.browse_bar(ui, src, "⏴ / ⏵")));
                    });
                });
                ui.separator();
                let mut avail = ui.available_size();
                avail.y -= HINTS_H;
                let hints = Rect::from_min_max(pos2(ui.max_rect().left(), ui.max_rect().bottom() - HINTS_H), ui.max_rect().right_bottom());
                self.browse.src = Some(src);
                self.preview_body(ui, &path, &e, avail);
                look_hints(ui, hints, &e, self.settings.space_mode);
            });
        if ask_here {
            // Ask AI sits in the preview pane: Quick Look closes so the answer can be read beside
            // the list.
            open = false;
            self.open_files_ask(Some(path.clone()));
        }
        if !open {
            self.files.look.close();
        }
    }

    /// Quick Look in a window of its own, which can be moved anywhere, outside the app too, and
    /// made full screen (F). Keys pressed in it work as they do over the app.
    fn quick_look_window(&mut self, ctx: &egui::Context, path: PathBuf, e: Entry) {
        let id = look_viewport();
        let home = *self.files.look.win_home.get_or_insert_with(|| {
            self.files.look.win_last.unwrap_or_else(|| {
                // First time: centred over the app, about three quarters of its size.
                let app = ctx.input(|i| i.viewport().outer_rect).unwrap_or_else(|| ctx.content_rect());
                let size = vec2((app.width() * 0.72).max(420.0), (app.height() * 0.78).max(320.0));
                (app.center() - size / 2.0, size)
            })
        });
        let builder = egui::ViewportBuilder::default()
            .with_title(format!("{} – Quick Look", e.name))
            .with_position(home.0)
            .with_inner_size(home.1)
            .with_min_inner_size([320.0, 240.0]);
        let full = self.files.look.full;
        let src = if self.files.look.from_map { super::browse::Src::Map } else { super::browse::Src::Files };
        let (mut close, mut toggle, mut ask_here) = (false, false, false);
        ctx.show_viewport_immediate(id, builder, |ctx, _class| {
            let (closing, outer, inner) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().outer_rect, i.viewport().inner_rect));
            close |= closing;
            if let (Some(o), Some(r), false) = (outer, inner, full) {
                self.files.look.win_last = Some((o.min, r.size()));
            }
            if !ctx.egui_wants_keyboard_input() {
                use egui::{Key, Modifiers as M};
                close |= self.look_keys(ctx, &path);
                ctx.input_mut(|i| {
                    toggle |= i.consume_key(M::NONE, Key::F);
                });
                // Keys pressed in this window step through the folder as they do over the app.
                self.browse_keys(ctx, src);
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&*e.name).strong());
                    ui.weak(facts_line(&e));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Open").clicked() {
                            let p = path.clone();
                            self.files.spawn(move || crate::actions::open(&p));
                        }
                        if self.ask_in_files() && !self.files.look.from_map && ask_ok(&path) && crate::kit::button(ui, crate::kit::Kind::Ghost, Some(crate::kit::Icon::Ai), "Ask AI").on_hover_text("Ask AI about this file, in the preview pane beside the list").clicked() {
                            ask_here = true;
                        }
                        let (label, tip) = if full { ("Window", "Back to a window (F)") } else { ("Full screen", "Fill the screen (F)") };
                        if ui.button(label).on_hover_text(tip).clicked() {
                            toggle = true;
                        }
                        ui.scope(|ui| ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| self.browse_bar(ui, src, "⏴ / ⏵")));
                    });
                });
                ui.separator();
                let mut avail = ui.available_size();
                avail.y -= HINTS_H;
                let hints = Rect::from_min_max(pos2(ui.max_rect().left(), ui.max_rect().bottom() - HINTS_H), ui.max_rect().right_bottom());
                self.browse.src = Some(src);
                self.preview_body(ui, &path, &e, avail);
                look_hints(ui, hints, &e, self.settings.space_mode);
            });
        });
        if toggle {
            self.files.look.full = !full;
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Fullscreen(!full));
        }
        if ask_here {
            close = true;
            self.open_files_ask(Some(path.clone()));
        }
        if close {
            self.files.look.close();
            self.files.look.win_home = None;
        }
    }

    /// With several items selected: their size, the space they take and would give back, a few
    /// actions, and how many of each kind. Clicking a kind previews one of those items (the next
    /// one on each click).
    fn selection_tally(&mut self, ui: &mut egui::Ui) {
        if self.files.cur().selected.len() < 2 {
            return;
        }
        let Some(here) = self.files.here().dir().map(Path::to_path_buf) else { return };
        // Folders are sized as the overview sizes this folder: from the analysis or the tree's run.
        let any_dir = self.files.cur().listing.as_ref().is_some_and(|l| l.entries.iter().any(|e| e.is_dir && self.files.cur().selected.contains(&e.name)));
        if any_dir {
            self.tree_sizes(ui.ctx(), &here);
        }
        let t = self.files.cur();
        let Some(l) = t.listing.as_ref() else { return };
        // Bytes of data, space on disk, of that what's on this computer, and folders not sized yet.
        let (mut logical, mut alloc, mut unknown, mut cloud) = (0u64, 0u64, 0usize, false);
        // kind -> (items, bytes, names in list order)
        let mut kinds: std::collections::BTreeMap<String, (usize, u64, Vec<Box<str>>)> = Default::default();
        let (mut files, mut folders) = (0usize, 0usize);
        for &i in &t.order {
            let e = &l.entries[i as usize];
            if !t.selected.contains(&e.name) {
                continue;
            }
            // A sequence row stands for all its frames.
            let (kind, size) = match t.seqs.get(&i) {
                Some(s) => (format!("{} {}", s.seq.extension().to_uppercase(), if s.seq.is_pictures() { "sequence" } else { "numbered set" }), s.seq.bytes),
                // A folder's size is known only from an analysis that covers it.
                None if e.is_dir => {
                    let p = here.join(&*e.name);
                    let node = self.scanned_below(&p);
                    match node.as_ref().and_then(|(root, base, ..)| crate::foldertree::node_at(root, base, &p)) {
                        Some(n) => {
                            logical += n.logical;
                            alloc += n.alloc;
                            cloud |= n.flags & crate::scan::store::ONLINE_ONLY != 0;
                            (browser::entry_kind(e), n.size_by(self.metric))
                        }
                        None => {
                            unknown += 1;
                            (browser::entry_kind(e), t.sizes.as_ref().and_then(|s| s.1.get(&e.name)).map_or(0, |s| s.0))
                        }
                    }
                }
                None => {
                    logical += e.size;
                    alloc += e.alloc;
                    cloud |= e.not_local();
                    (browser::kind_for(&e.name, false), e.size)
                }
            };
            let k = kinds.entry(kind).or_default();
            k.0 += 1;
            k.1 += size;
            k.2.push(e.name.clone());
            if e.is_dir { folders += 1 } else { files += 1 }
        }
        let mut rows: Vec<_> = kinds.into_iter().collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)));
        let cursor = t.cursor.clone();
        let pal = style::pal(ui);
        ui.add_space(4.0);
        let plural = |n: usize, one: &str, many: &str| format!("{} {}", group(n as u64), if n == 1 { one } else { many });
        let what = match (files, folders) {
            (_, 0) => plural(files, "file", "files"),
            (0, _) => plural(folders, "folder", "folders"),
            _ => format!("{}, {}", plural(files, "file", "files"), plural(folders, "folder", "folders")),
        };
        let n_selected = t.selected.len() as u64;
        ui.label(egui::RichText::new(format!("{} selected · {what}", group(n_selected))).strong());
        let at_least = if unknown > 0 { "≥ " } else { "" };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            super::summary::stat(ui, "Size", &format!("{at_least}{}", crate::scan::human(logical)), "The selected files' own sizes, with everything inside the selected folders", None);
            super::summary::stat(ui, "On disk", &format!("{at_least}{}", crate::scan::human(alloc)), "Space they take on this computer's drive", None);
            let tip = format!(
                "About what deleting them would give back: only data on this computer counts{}. A file with other hard links frees nothing until every link is gone, so it can be less.",
                if cloud { " (files that are only in the cloud take no space here)" } else { "" }
            );
            super::summary::stat(ui, "Frees up to", &format!("{at_least}{}", crate::scan::human(alloc)), &tip, None);
        });
        if unknown > 0 {
            ui.label(egui::RichText::new(format!("{} not added up yet.", if unknown == 1 { "1 folder".to_string() } else { format!("{unknown} folders") })).size(11.5).color(pal.weak));
        }
        ui.add_space(2.0);
        let mut show = None;
        egui::Grid::new("preview-tally").num_columns(3).spacing([10.0, 2.0]).striped(false).show(ui, |ui| {
            for (kind, (n, bytes, names)) in rows.iter().take(12) {
                let here = cursor.as_ref().is_some_and(|c| names.contains(c));
                let r = ui.add(egui::Button::selectable(here, kind.as_str())).on_hover_text("Preview one of these (click again for the next)");
                if r.clicked() {
                    // The next of this kind after the one on show, wrapping round.
                    let at = cursor.as_ref().and_then(|c| names.iter().position(|x| x == c));
                    show = Some(names[at.map_or(0, |i| (i + 1) % names.len())].clone());
                }
                ui.label(egui::RichText::new(group(*n as u64)).color(pal.weak));
                ui.label(egui::RichText::new(crate::scan::human(*bytes)).color(pal.weak));
                ui.end_row();
            }
        });
        if rows.len() > 12 {
            ui.weak(format!("and {} more kinds", rows.len() - 12));
        }
        if let Some(name) = show {
            // Move the cursor only: the selection stays as it is.
            let t = self.files.tab();
            t.cursor = Some(name);
            t.scroll_to_cursor = true;
        }
        self.selection_actions(ui, &here);
        ui.add_space(6.0);
        ui.separator();
    }

    /// What can be done with the whole selection: the usual commands, as on its menu.
    fn selection_actions(&mut self, ui: &mut egui::Ui, here: &Path) {
        use crate::kit::{self, Icon, Kind as K};
        let paths = self.files.chosen_paths();
        if paths.is_empty() {
            return;
        }
        let local = !crate::fsys::remote::is_remote(here) && !crate::fsys::archive::inside(here);
        let mut act = None;
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            if kit::button(ui, K::Secondary, Some(Icon::Copy), "Copy").on_hover_text("Copy them, to paste somewhere else (Ctrl+C)").clicked() {
                act = Some(files::FAction::Copy);
            }
            if self.ask_in_files() && local && kit::button(ui, K::Secondary, Some(Icon::Ai), "Ask AI").on_hover_text("Ask a model running on this computer about them").clicked() {
                act = Some(files::FAction::AskAi);
            }
            if local && kit::button(ui, K::Secondary, Some(Icon::Trash), &format!("Move to {}", crate::actions::BIN)).on_hover_text(format!("Move them to the {}, where they can be put back", crate::actions::BIN)).clicked() {
                act = Some(files::FAction::Trash);
            }
            let r = kit::icon_button(ui, Icon::More, "More");
            egui::Popup::menu(&r).show(|ui| {
                if ui.button("Copy paths").clicked() {
                    act = Some(files::FAction::CopyPath);
                    ui.close();
                }
                if self.files.panes.len() > 1 {
                    if ui.button("Copy to other pane").clicked() {
                        act = Some(files::FAction::CopyToOther);
                        ui.close();
                    }
                    if ui.button("Move to other pane").clicked() {
                        act = Some(files::FAction::MoveToOther);
                        ui.close();
                    }
                }
                if local && ui.button("Analyse").on_hover_text("See them in Storage Analysis").clicked() {
                    act = Some(files::FAction::Analyse);
                    ui.close();
                }
            });
        });
        if let Some(a) = act {
            self.files_action(a, paths);
        }
    }

    /// The Files preview pane's tabs: Preview, Details and (unless turned off in Settings) Ask AI,
    /// with the button that closes the pane.
    pub(super) fn preview_tabs(&mut self, ui: &mut egui::Ui) {
        use super::rails::PreviewTab;
        use crate::kit::{self, Icon};
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ask = self.ask_in_files();
            // 0 Preview, 1 Details, 2 Ask AI.
            let mut tab = match (self.files.prefs.ask_tab && ask, self.files.prefs.map_preview_tab) {
                (true, _) => 2,
                (_, PreviewTab::Details) => 1,
                _ => 0,
            };
            let before = tab;
            if ask {
                kit::segmented(ui, &mut tab, &[(0, "Preview"), (1, "Details"), (2, "Ask AI")], false)
                    .on_hover_text("Ask AI: ask a model running on this computer about the selected file or folder");
            } else {
                kit::segmented(ui, &mut tab, &[(0, "Preview"), (1, "Details")], false);
            }
            if tab != before {
                self.files.prefs.ask_tab = tab == 2;
                if tab < 2 {
                    self.files.prefs.map_preview_tab = if tab == 1 { PreviewTab::Details } else { PreviewTab::Preview };
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_button(ui, Icon::FoldRight, "Close the preview pane (Alt+P)").clicked() {
                    self.files.prefs.preview = false;
                }
            });
        });
        ui.add_space(4.0);
    }

    /// The preview pane at the right of the list, laid out as Storage Analysis's: Preview and
    /// Details tabs, the preview taking all the room the facts under it leave in the pane
    /// (`tall` points high), so they sit at the bottom and pictures and videos get the space.
    pub(super) fn preview_pane(&mut self, ui: &mut egui::Ui, tall: f32) {
        use super::rails::PreviewTab;
        use crate::kit::{self, Icon, Kind as K};
        let pal = style::pal(ui);
        self.preview_tabs(ui);
        let details = self.files.prefs.map_preview_tab == PreviewTab::Details;
        self.selection_tally(ui);
        let Some((path, e)) = self.look_target() else {
            // Nothing selected in a folder: an overview of the folder itself.
            if let Some(dir) = self.files.here().dir().map(Path::to_path_buf).filter(|_| self.files.cur().selected.is_empty()) {
                self.folder_overview(ui, &dir, tall - 34.0);
                return;
            }
            ui.add_space((tall * 0.28).max(30.0));
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                crate::kit::icons::paint(ui.painter(), r, Icon::File, pal.weak.gamma_multiply(0.6));
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Nothing selected").strong());
                ui.add_space(2.0);
                ui.label(egui::RichText::new("Select a file to see its preview and details here. Space opens a large preview.").color(pal.weak));
            });
            return;
        };
        if !e.is_dir {
            ui.horizontal(|ui| self.browse_bar(ui, super::browse::Src::Files, ""));
        }
        let w = ui.available_width();
        // Folders get an icon; a package (a Logic project, a LightCraft library…) gets a preview
        // like a file.
        if details {
            // The Details tab: no big preview, everything known about it.
        } else if crate::apps::own_icon(e.bundle) {
            let (r, _) = ui.allocate_exact_size(vec2(w, 112.0), Sense::hover());
            self.icons.paint_app(ui, Rect::from_center_size(r.center(), vec2(96.0, 96.0)), &path, e.modified);
        } else if e.is_dir && !crate::packages::is_package(&path, &e.name) {
            // A folder: what's inside it, as a tree to travel through.
            let facts = ui.data(|d| d.get_temp::<f32>(egui::Id::new("files-preview-facts"))).unwrap_or(150.0);
            let above = ui.cursor().top() - ui.max_rect().top();
            let h = (tall - above - facts - 10.0).max(tall * 0.45).max(140.0);
            self.folder_tree(ui, &path, vec2(w, h), super::ftree::TreeIn::Files);
        } else {
            // The facts' height as last drawn (they're drawn after the preview).
            let facts = ui.data(|d| d.get_temp::<f32>(egui::Id::new("files-preview-facts"))).unwrap_or(150.0);
            let above = ui.cursor().top() - ui.max_rect().top();
            let h = (tall - above - facts - 10.0).max(tall * 0.45).max(120.0);
            self.browse.src = Some(super::browse::Src::Files);
            self.preview_body(ui, &path, &e, vec2(w, h));
        }
        let facts_top = ui.cursor().top();
        ui.add_space(8.0);
        ui.add(egui::Label::new(egui::RichText::new(crate::apps::shown_name(&e.name, e.bundle)).strong()).wrap());
        ui.add_space(4.0);
        let local = !crate::fsys::remote::is_remote(&path) && !crate::fsys::archive::inside(&path);
        let is_app = crate::apps::own_icon(e.bundle) && local;
        let app_info = if is_app { self.files.app_info.get(ui.ctx(), &path, e.modified) } else { None };
        let kind = crate::apps::of(e.bundle).filter(|_| local);
        // Where a shortcut points, on this computer.
        let original = app_info.as_ref().and_then(|d| d.shortcut.as_ref()?.target.clone()).map(|t| PathBuf::from(crate::apps::lnk::expand(&t))).filter(|t| cfg!(windows) && t.exists());
        let actions = |app: &mut Self, ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                if kind == Some(crate::apps::Bundle::WinApp) {
                    // A Windows program: Windows runs it, so SmartScreen and UAC still have their say.
                    let r = ui.add_enabled_ui(cfg!(windows), |ui| kit::button(ui, K::Primary, Some(Icon::External), "Launch Application")).inner;
                    if r.clicked() {
                        let p = path.clone();
                        app.files.spawn(move || crate::actions::open(&p));
                    }
                    r.on_hover_text("Run it, as Explorer would").on_disabled_hover_text("This is a Windows program: it can only be run on Windows.");
                } else if kind == Some(crate::apps::Bundle::Shortcut) {
                    let r = ui.add_enabled_ui(cfg!(windows), |ui| kit::button(ui, K::Primary, Some(Icon::External), "Open")).inner;
                    if r.clicked() {
                        let p = path.clone();
                        app.files.spawn(move || crate::actions::open(&p));
                    }
                    r.on_hover_text("Open what it points to").on_disabled_hover_text("This is a Windows shortcut: it can only be followed on Windows.");
                    if let Some(t) = original.clone()
                        && kit::button(ui, K::Secondary, Some(Icon::Folder), "Show Original").on_hover_text("Show what it points to, selected in its folder").clicked()
                        && let (Some(dir), Some(name)) = (t.parent(), t.file_name())
                    {
                        app.files.reveal(dir.to_path_buf(), vec![name.to_string_lossy().into()]);
                    }
                } else if matches!(kind, Some(crate::apps::Bundle::Launcher | crate::apps::Bundle::AppImage)) {
                    // A Linux launcher or AppImage: launched only when it's trusted, never made so.
                    let ready = cfg!(target_os = "linux") && app_info.as_ref().is_some_and(|d| d.problem.is_none());
                    let r = ui.add_enabled_ui(ready, |ui| kit::button(ui, K::Primary, Some(Icon::External), "Launch Application")).inner;
                    if r.clicked() {
                        app.launch_apps(vec![path.clone()]);
                    }
                    let why = if cfg!(target_os = "linux") { "It can't be launched: see Problem below." } else { "This is a Linux application: it can only be launched on Linux." };
                    r.on_hover_text("Start it, as the desktop's menu would").on_disabled_hover_text(why);
                } else if kind == Some(crate::apps::Bundle::App) {
                    // An application: launch it (never just by selecting or previewing it).
                    let r = ui.add_enabled_ui(crate::apps::CAN_LAUNCH, |ui| kit::button(ui, K::Primary, Some(Icon::External), "Launch Application")).inner;
                    if r.clicked() {
                        app.launch_apps(vec![path.clone()]);
                    }
                    r.on_hover_text("Open it, as Finder would").on_disabled_hover_text("This is a macOS application: it can only be launched on a Mac.");
                    if kit::button(ui, K::Secondary, Some(Icon::Folder), "Show Contents").on_hover_text("Go inside the application (Show Package Contents)").clicked() {
                        app.files.go(crate::fsys::history::Location::Dir(path.clone()));
                    }
                } else {
                    app.open_button(ui, &path, e.is_dir);
                }
                if !e.is_dir && kit::button(ui, K::Secondary, Some(Icon::Eye), "Quick Look").on_hover_text("A large preview (Space)").clicked() {
                    app.files.look.open = true;
                    app.files.look.from_map = false;
                }
                if !e.is_dir {
                    app.extract_button(ui, &path);
                    app.export_cube_button(ui, &path);
                }
                if app.ask_in_files() && local && kit::button(ui, K::Secondary, Some(Icon::Ai), "Ask AI").on_hover_text("Ask a model running on this computer about it").clicked() {
                    app.open_files_ask(Some(path.clone()));
                }
                let r = kit::icon_button(ui, Icon::More, "More");
                egui::Popup::menu(&r).show(|ui| {
                    if ui.button(if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" }).clicked() {
                        let p = path.clone();
                        app.files.spawn(move || crate::actions::reveal(&p));
                        ui.close();
                    }
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(path.display().to_string());
                        ui.close();
                    }
                });
            });
        };
        if !details {
            // The Preview tab: what it is and how big, in one line; the rest is under Details.
            let what = browser::entry_kind(&e);
            let what = match app_info.as_ref().and_then(|d| d.info.as_ref()).and_then(|i| i.version.clone()) {
                Some(v) => format!("{what} · version {v}"),
                None => what,
            };
            let line = if let Some(d) = &app_info {
                format!("{what} · {}", crate::scan::human(if crate::scan::metric() == crate::scan::Metric::Logical { d.size.0 } else { d.size.1 }))
            } else if !e.is_dir {
                format!("{what} · {}", crate::scan::human(e.size))
            } else if let Some(&(b, f)) = self.files.cur().sizes.as_ref().and_then(|s| s.1.get(&e.name)) {
                format!("{what} · {} · {} files", crate::scan::human(b), group(f))
            } else if let Some((s, f)) = self.tree_total(&path) {
                let more = if s.counting { "…" } else { "" };
                format!("{what} · {}{}{more} · {}{more} files", if s.partial { "at least " } else { "" }, crate::scan::human(s.bytes), group(f))
            } else {
                what
            };
            ui.add(egui::Label::new(egui::RichText::new(line).color(pal.weak)).wrap());
            ui.add_space(4.0);
            actions(self, ui);
            let facts = ui.cursor().top() - facts_top;
            ui.data_mut(|d| d.insert_temp(egui::Id::new("files-preview-facts"), facts));
            return;
        }
        egui::Grid::new("preview-facts").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            ui.weak("Kind");
            ui.label(browser::entry_kind(&e));
            ui.end_row();
            if is_app {
                app_facts(ui, app_info.as_deref());
            } else if !e.is_dir {
                ui.weak("Size");
                ui.label(format!("{} ({} bytes)", crate::scan::human(e.size), group(e.size)));
                ui.end_row();
            } else if let Some(&(b, f)) = self.files.cur().sizes.as_ref().and_then(|s| s.1.get(&e.name)) {
                ui.weak("Size");
                ui.label(format!("{} in {} files (analysed)", crate::scan::human(b), group(f)));
                ui.end_row();
            } else if let Some((s, f)) = self.tree_total(&path) {
                ui.weak("Size");
                ui.label(format!("{}{} in {} files{}", if s.partial { "at least " } else { "" }, crate::scan::human(s.bytes), group(f), if s.counting { " (still adding up)" } else { "" }));
                ui.end_row();
            }
            if e.modified > 0 {
                ui.weak("Modified");
                ui.label(fmt_time(e.modified));
                ui.end_row();
            }
            if let Some(Content::Image { size, info, poster: false, .. }) = self.files.look.cache.iter().find(|c| c.0 == path).map(|c| &c.2) {
                ui.weak("Dimensions");
                ui.label(format!("{} × {}", size[0], size[1]));
                ui.end_row();
                ui.weak("Pixels");
                ui.label(info);
                ui.end_row();
            }
            if let Some(facts) = self.files.look.cache.iter().find(|c| c.0 == path).map(|c| c.2.facts()) {
                for (k, v) in facts {
                    ui.weak(*k);
                    ui.add(egui::Label::new(v.as_str()).wrap());
                    ui.end_row();
                }
            }
            if let Some(Content::Sound { info, .. }) = self.files.look.cache.iter().find(|c| c.0 == path).map(|c| &c.2) {
                for (k, v) in &info.facts {
                    ui.weak(*k);
                    ui.add(egui::Label::new(v.as_str()).wrap());
                    ui.end_row();
                }
            }
            if let Some(Content::Text { colours, shader, .. }) = self.files.look.cache.iter().find(|c| c.0 == path).map(|c| &c.2) {
                if let Some(sh) = shader {
                    ui.weak("Shader");
                    ui.add(egui::Label::new(sh.info.headline()).wrap());
                    ui.end_row();
                } else if let Some(c) = colours {
                    ui.weak("Language");
                    ui.label(&c.language);
                    ui.end_row();
                }
            }
            ui.weak("Where");
            ui.add(egui::Label::new(path.parent().map(|p| p.shown()).unwrap_or_default()).wrap());
            ui.end_row();
        });
        if !e.is_dir && !e.not_local() && !crate::fsys::remote::is_remote(&path) && !crate::fsys::archive::inside(&path) {
            let scene = self.files.look.cache.iter().find(|c| c.0 == path).and_then(|c| if let Content::Splat { scene, .. } = &c.2 { Some(scene.clone()) } else { None });
            if let Some(scene) = scene {
                super::splatopt::card(ui, &path, &scene, e.size);
            }
        }
        if self.settings.system_notes && !crate::fsys::remote::is_remote(&path) {
            super::explain::preview_section(ui, &path, &e.name);
        }
        ui.add_space(8.0);
        actions(self, ui);
    }

    /// The preview itself: an image, text, or a large icon.
    /// The preview of a file, filling `size`. Videos get a filmstrip under the picture.
    pub(super) fn preview_body(&mut self, ui: &mut egui::Ui, path: &Path, e: &Entry, size: Vec2) {
        let strip = !e.is_dir
            && crate::media::media_of(&e.name) == Some(crate::media::Media::Video)
            && !e.not_local()
            && !crate::fsys::remote::is_remote(path)
            && !crate::fsys::archive::inside(path)
            && size.y > 240.0
            && self.settings.video_strip
            && crate::video::supported();
        if !strip {
            if self.files.look.strip.as_ref().is_some_and(|s| s.path != path) {
                self.files.look.strip = None;
            }
            return self.preview_main(ui, path, e, size);
        }
        // The sound under the frames, once it's known there is some.
        let wave = self.files.look.strip.as_ref().is_some_and(|s| s.path == path && matches!(s.wave, Some(Some(_))));
        let strip_h = STRIP_H + if wave { STRIP_WAVE_H } else { 0.0 };
        self.preview_main(ui, path, e, vec2(size.x, size.y - strip_h - ui.spacing().item_spacing.y));
        self.filmstrip(ui, path, vec2(size.x, strip_h));
    }

    /// The video as a timeline: frames from across it, and its sound under them when it has
    /// some. Click to play from that moment; drag to scrub, the picture following back and forth.
    fn filmstrip(&mut self, ui: &mut egui::Ui, path: &Path, size: Vec2) {
        const N: usize = 8;
        let pal = style::pal(ui);
        if self.files.look.strip.as_ref().is_none_or(|s| s.path != path) {
            let (tx, rx) = mpsc::channel();
            let (wtx, wrx) = mpsc::channel();
            let (p, ctx) = (path.to_path_buf(), ui.ctx().clone());
            let h = (STRIP_H * ui.ctx().pixels_per_point()).round() as u32;
            let _ = std::thread::Builder::new().name("filescape-filmstrip".into()).spawn(move || {
                let _ = tx.send(crate::video::filmstrip(&p, N, h));
                ctx.request_repaint();
                // The sound after the pictures, so they come first.
                let wave = crate::wave::timeline(&p, STRIP_WAVE_BARS).ok().filter(|(w, _)| w.iter().any(|v| *v > 0.01));
                let _ = wtx.send(wave);
                ctx.request_repaint();
            });
            self.files.look.strip = Some(StripView { path: path.to_path_buf(), rx: Some(rx), frames: Vec::new(), length: None, wave_rx: Some(wrx), wave: None });
        }
        let st = self.files.look.strip.as_mut().expect("just set");
        if let Some(rx) = &st.rx
            && let Ok(res) = rx.try_recv()
        {
            st.rx = None;
            if let Ok((info, frames)) = res {
                st.length = info.duration.filter(|d| *d > 0.0);
                for (i, f) in frames.into_iter().enumerate() {
                    let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
                    st.frames.push((f.pts, ui.ctx().load_texture(format!("strip:{}:{i}", path.display()), img, egui::TextureOptions::LINEAR)));
                }
            }
        }
        if let Some(rx) = &st.wave_rx
            && let Ok(w) = rx.try_recv()
        {
            st.wave_rx = None;
            st.wave = Some(w);
        }
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, style::RADIUS, Color32::BLACK);
        let film = Rect::from_min_size(r.min, vec2(r.width(), STRIP_H.min(r.height())));
        if st.rx.is_some() {
            ui.put(Rect::from_center_size(film.center(), vec2(18.0, 18.0)), egui::Spinner::new());
            return;
        }
        if st.frames.is_empty() {
            return;
        }
        // As many as fit at a useful size: every other one in a narrow pane.
        let total = st.frames.len();
        let fit = ((film.width() / (STRIP_H * 1.5)).floor() as usize).clamp(3, total.max(3)).min(total);
        let shown: Vec<usize> = (0..fit).map(|k| (k * total + total / 2) / fit).map(|i| i.min(total - 1)).collect();
        let cell = film.width() / fit as f32;
        for (i, (_, tex)) in shown.iter().map(|&j| &st.frames[j]).enumerate() {
            let c = Rect::from_min_size(pos2(film.left() + i as f32 * cell, film.top()), vec2(cell, film.height())).shrink(1.0);
            let ts = tex.size_vec2();
            let s = (c.width() / ts.x).max(c.height() / ts.y);
            // Each frame fills its cell, cropped from the middle, so the strip reads as one band.
            let (fx, fy) = (c.width() / (ts.x * s), c.height() / (ts.y * s));
            p.image(tex.id(), c, Rect::from_center_size(pos2(0.5, 0.5), vec2(fx, fy)), Color32::WHITE);
        }
        // The sound, along the same time as the frames.
        if let Some(Some((w, secs))) = &st.wave
            && let Some(len) = st.length
            && r.height() > STRIP_H + 4.0
        {
            let band = Rect::from_min_max(pos2(r.left(), film.bottom() + 2.0), pos2(r.right(), r.bottom() - 2.0));
            let span = band.width() * (secs / len).min(1.0) as f32;
            let bars = ((span / 2.0) as usize).clamp(1, w.len());
            let bw = span / bars as f32;
            let mid = band.center().y;
            let ink = style::blend(pal.accent, Color32::WHITE, 0.25);
            for i in 0..bars {
                let (lo, hi) = (i * w.len() / bars, ((i + 1) * w.len() / bars).max(i * w.len() / bars + 1));
                let v = w[lo..hi.min(w.len())].iter().copied().fold(0.0, f32::max);
                let h = (v * band.height() * 0.5).max(0.5);
                let x = band.left() + i as f32 * bw;
                p.rect_filled(Rect::from_min_max(pos2(x, mid - h), pos2(x + (bw - 0.5).max(0.5), mid + h)), 0.0, ink);
            }
        }
        let Some(len) = st.length else { return };
        let resp = ui.interact(r, ui.id().with(("timeline", path)), Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let at_x = |x: f32| ((x - r.left()) / r.width()).clamp(0.0, 1.0) as f64 * len;
        // Where the video is, and where the pointer would take it.
        let playing_here = self.files.look.video.as_ref().filter(|v| v.video.path == path);
        let head = playing_here.map(|v| v.scrub.map_or(v.video.state().position, |s| s.1));
        if let Some(t) = head {
            let x = r.left() + (t / len).clamp(0.0, 1.0) as f32 * r.width();
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(2.0, Color32::WHITE));
            p.circle_filled(pos2(x, r.top() + 1.0), 4.0, Color32::WHITE);
        }
        if let Some(q) = resp.hover_pos() {
            let x = q.x.clamp(r.left(), r.right());
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], Stroke::new(1.0, pal.accent));
            let label = crate::media::clock(at_x(x));
            let g = p.layout_no_wrap(label, FontId::monospace(11.0), Color32::WHITE);
            let left = (x - g.size().x / 2.0 - 4.0).clamp(r.left(), (r.right() - g.size().x - 8.0).max(r.left()));
            let chip = Rect::from_min_size(pos2(left, r.bottom() - g.size().y - 6.0), g.size() + vec2(8.0, 4.0));
            p.rect_filled(chip, 3.0, Color32::from_black_alpha(190));
            p.galley(chip.min + vec2(4.0, 2.0), g, Color32::WHITE);
        }
        let pointer = resp.interact_pointer_pos().map(|q| at_x(q.x));
        if (resp.dragged() || resp.drag_started()) && let Some(t) = pointer {
            // Scrub: paused while dragging, the picture following the pointer.
            if self.files.look.video.as_ref().is_none_or(|v| v.video.path != path) {
                let ctx = ui.ctx().clone();
                let video = crate::video::Video::start(path, true, move || ctx.request_repaint());
                video.pause();
                self.files.look.video = Some(VideoView { video, tex: None, serial: 0, scrub: Some((false, f64::NAN)) });
            }
            if let Some(v) = self.files.look.video.as_mut() {
                let was = v.scrub.map_or_else(|| v.video.state().playing, |s| s.0);
                if v.scrub.is_none() && was {
                    v.video.pause();
                }
                if v.scrub.is_none_or(|s| s.1 != t) {
                    v.video.seek(t);
                }
                v.scrub = Some((was, t));
            }
        } else if resp.drag_stopped() {
            // Let go: carry on playing if it was before.
            if let Some(v) = self.files.look.video.as_mut().filter(|v| v.video.path == path)
                && v.scrub.take().is_some_and(|s| s.0)
            {
                v.video.play();
            }
        } else if resp.clicked() && let Some(t) = pointer {
            // A click plays from there.
            match self.files.look.video.as_mut().filter(|v| v.video.path == path) {
                Some(v) => {
                    v.scrub = None;
                    v.video.seek(t);
                    v.video.play();
                }
                None => {
                    let ctx = ui.ctx().clone();
                    let video = crate::video::Video::start(path, true, move || ctx.request_repaint());
                    video.seek(t);
                    self.files.look.video = Some(VideoView { video, tex: None, serial: 0, scrub: None });
                }
            }
        }
        if head.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    fn preview_main(&mut self, ui: &mut egui::Ui, path: &Path, e: &Entry, mut size: Vec2) {
        let pal = style::pal(ui);
        // A sound or video stops when the preview moves on to another item (a folder or an app
        // too), and carries on only while a preview shows it.
        if self.files.look.player.as_ref().is_some_and(|p| p.path != path) {
            self.files.look.player = None;
        }
        if self.files.look.video.as_ref().is_some_and(|v| v.video.path != path) {
            self.files.look.video = None;
        }
        self.files.look.seen = self.files.look.tick;
        if crate::apps::own_icon(e.bundle) {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            let side = (r.width().min(r.height()) * 0.6).clamp(64.0, 256.0);
            self.icons.paint_app(ui, Rect::from_center_size(r.center(), vec2(side, side)), path, e.modified);
            return;
        }
        if e.is_dir && !crate::packages::is_package(path, &e.name) {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            self.icons.paint(ui, Rect::from_center_size(r.center(), vec2(96.0, 96.0)), true, "", Color32::GRAY);
            return;
        }
        let ctx = ui.ctx().clone();
        let tint = self.colors.get(e.ext()).copied().unwrap_or(Color32::GRAY);
        if self.files.look.view_of.as_deref() != Some(path) {
            // Stepped here with Previous or Next: keep the zoom, pan and 3D angle, to compare
            // like with like. Picked any other way: start afresh.
            let carried = self.browse.carry_from.take().is_some_and(|from| self.files.look.view_of.as_deref() == Some(from.as_path()));
            if carried {
                if let Some(from) = &self.files.look.view_of {
                    let angle: Option<crate::model3d::Angle> = ui.data(|d| d.get_temp(egui::Id::new(("model-angle", from.as_path()))));
                    if let Some(a) = angle {
                        ui.data_mut(|d| d.insert_temp(egui::Id::new(("model-angle", path)), a));
                    }
                }
            } else {
                self.files.look.zoom = None;
                self.files.look.pan = Vec2::ZERO;
            }
            self.files.look.view_of = Some(path.to_path_buf());
        }
        let (zoom, pan) = (self.files.look.zoom, self.files.look.pan);
        // Reading a file that's only in the cloud downloads it: only when asked to.
        if e.not_local() && self.settings.cloud_confirm && !self.files.look.download_ok.contains(path) {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(12.0)).layout(egui::Layout::top_down(egui::Align::Center)));
            child.add_space((r.height() / 2.0 - 60.0).max(0.0));
            child.label(egui::RichText::new("☁").size(40.0).color(pal.weak));
            let what = if e.flags & crate::scan::store::ONLINE_ONLY != 0 { "This file is only in the cloud." } else { "This file is only partly downloaded." };
            child.label(egui::RichText::new(what).color(pal.text));
            child.label(egui::RichText::new(format!("Previewing it downloads it ({}).", crate::scan::human(e.size.saturating_sub(e.alloc)))).color(pal.weak).size(12.0));
            child.add_space(6.0);
            if child.button("Download and preview").on_hover_text("Fetch this file from the cloud to preview it. It then takes space on this computer until the cloud app frees it again.").clicked() {
                self.files.look.download_ok.insert(path.to_path_buf());
            }
            if child.link("About cloud files").clicked() {
                self.help.show_topic(topics::CLOUD_FILES);
            }
            return;
        }
        if self.files.look.video.is_some() {
            // The filmstrip under the video seeks too, so it needs no bar of its own then.
            let strip = self.files.look.strip.as_ref().is_some_and(|s| s.path == path && !s.frames.is_empty());
            let v = self.files.look.video.as_mut().expect("just checked");
            let open_outside = video_view(ui, v, size, !strip);
            if open_outside {
                if let Some(v) = &self.files.look.video {
                    v.video.pause();
                }
                let v = path.to_path_buf();
                self.files.spawn(move || crate::media::play_video(&v));
            }
            return;
        }
        self.audition_tick(&ctx, path, e);
        // A video asked to play (Space, K, Auto-Audition) starts once its picture is shown.
        let mut start_video = self.files.look.want_play.as_deref() == Some(path) && matches!(kind_of(&e.name), Kind::Media(crate::media::Media::Video));
        if start_video {
            self.files.look.want_play = None;
        }
        let Some(c) = self.files.look.get(&ctx, path, e) else {
            let (r, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.put(Rect::from_center_size(r.center(), vec2(24.0, 24.0)), egui::Spinner::new());
            return;
        };
        let mut new_view = None;
        // A drawing: the picture, or its source.
        if let Content::Image { source: Some((text, truncated)), .. } = c {
            let src_id = egui::Id::new("preview-drawing-source");
            let mut show_src = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(src_id));
            let has_text = !text.is_empty();
            let (text, truncated) = (text.clone(), *truncated);
            if has_text {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut show_src, false, "Drawing");
                    ui.selectable_value(&mut show_src, true, "Source");
                });
                ui.data_mut(|d| d.insert_persisted(src_id, show_src));
                size.y -= ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
            }
            if has_text && show_src {
                text_view(ui, path, &text, truncated, size, None);
                return;
            }
        }
        // A structured file: the tree, or its text.
        if let Content::Tree { text, .. } = c {
            let has_text = text.is_some();
            if has_text {
                let pick = egui::Id::new("preview-tree-text");
                let mut show_text = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(pick));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut show_text, false, "Tree");
                    ui.selectable_value(&mut show_text, true, "Text");
                });
                ui.data_mut(|d| d.insert_persisted(pick, show_text));
                size.y -= ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                if show_text && let Some((t, truncated, colours)) = text {
                    let (t, truncated, colours) = (t.clone(), *truncated, colours.clone());
                    text_view(ui, path, &t, truncated, size, colours.as_deref());
                    return;
                }
            }
        }
        // A picture: its layers, channels and exposure.
        if let Content::Image { look: Some(lk), pixels, .. } = c {
            let p = &lk.planes;
            let has_alpha = p.layers[0].channels.iter().any(|c| c.0 == "A");
            if p.linear || p.layers.len() > 1 || has_alpha || size.x > 520.0 {
                let top = ui.cursor().top();
                image_controls(ui, path, lk);
                size.y -= ui.cursor().top() - top;
            }
            if lk.view != lk.drawn {
                let (w, h, rgba) = lk.planes.render(&lk.view);
                *pixels = Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba));
                lk.drawn = lk.view;
            }
        }
        match c {
            Content::Image { pixels, tex, size: full, source, look, .. } => {
                if let Some(px) = pixels.take() {
                    *tex = Some(ctx.load_texture(format!("look:{}", path.display()), px, egui::TextureOptions::LINEAR));
                }
                let Some(tex) = tex else { return };
                let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
                let ts = tex.size_vec2();
                // Scale against the full image, so 1:1 means actual pixels even when shown smaller.
                // A drawing can be shown larger than its own size: it was drawn big enough.
                let fit = (r.width() / full[0] as f32).min(r.height() / full[1] as f32).min(if source.is_some() { 8.0 } else { 1.0 });
                // A video's frame (with its play button over the middle) is always shown whole:
                // it's a stand-in for the video, not a picture to zoom into.
                let video = crate::media::media_of(&e.name) == Some(crate::media::Media::Video) && !crate::fsys::remote::is_remote(path) && !crate::fsys::archive::inside(path);
                let (zoom, pan) = if video { (None, Vec2::ZERO) } else { (zoom, pan) };
                let scale = zoom.unwrap_or(fit);
                let shown = vec2(full[0] as f32, full[1] as f32) * scale;
                let img_rect = Rect::from_center_size(r.center() + pan, shown);
                let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                checkerboard(&p, img_rect.intersect(r), pal);
                p.image(tex.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                let _ = ts;
                // Wheel zooms about the pointer, drag pans, double-click toggles fit / 1:1.
                let mut z = scale;
                let mut pn = pan;
                if resp.hovered() && !video {
                    let wheel = ui.input(|i| i.smooth_scroll_delta.y);
                    if wheel != 0.0 {
                        let f = (wheel / 200.0).exp();
                        let nz = (z * f).clamp(0.02, 32.0);
                        if let Some(m) = ui.ctx().pointer_hover_pos() {
                            let rel = m - (r.center() + pn);
                            pn += rel - rel * (nz / z);
                        }
                        z = nz;
                        new_view = Some((Some(z), pn));
                    }
                }
                if resp.dragged() && !video {
                    pn += resp.drag_delta();
                    new_view = Some((Some(z), pn));
                }
                if resp.double_clicked() && !video {
                    new_view = Some(if zoom.is_some() { (None, Vec2::ZERO) } else { (Some(1.0), Vec2::ZERO) });
                }
                let mut label = format!("{} × {}  ·  {:.0}%", full[0], full[1], scale * 100.0);
                // The values under the pointer.
                if let Some(lk) = look
                    && let Some(m) = resp.hover_pos()
                    && img_rect.contains(m)
                {
                    let f = (m - img_rect.min) / img_rect.size();
                    let vals = lk.planes.sample(&lk.view, f.x, f.y);
                    let num = |v: f32| if lk.planes.linear { format!("{v:.2}") } else { format!("{}", (v * 255.0).round()) };
                    label.clear();
                    label.push_str(&vals.iter().map(|(n, v)| format!("{n} {}", num(*v))).collect::<Vec<_>>().join("  "));
                }
                let g = ui.painter().layout_no_wrap(label, FontId::proportional(11.0), Color32::WHITE);
                let lr = Rect::from_min_size(r.left_bottom() + vec2(6.0, -g.size().y - 10.0), g.size() + vec2(10.0, 4.0));
                ui.painter().rect_filled(lr, 3.0, Color32::from_black_alpha(150));
                ui.painter().galley(lr.min + vec2(5.0, 2.0), g, Color32::WHITE);
                // A video's frame: a play button over it.
                if !video {
                    resp.on_hover_text("Scroll to zoom, drag to move, double-click for actual pixels or fit");
                } else {
                    let br = Rect::from_center_size(r.center(), vec2(56.0, 56.0));
                    let b = ui.interact(br, ui.id().with(("play-video", path)), Sense::click());
                    let p = ui.painter();
                    p.circle_filled(br.center(), 28.0, Color32::from_black_alpha(if b.hovered() { 200 } else { 150 }));
                    let c = br.center() + vec2(3.0, 0.0);
                    p.add(egui::Shape::convex_polygon(vec![c + vec2(-9.0, -13.0), c + vec2(13.0, 0.0), c + vec2(-9.0, 13.0)], Color32::WHITE, Stroke::NONE));
                    let tip = if crate::video::supported() {
                        "Play it here"
                    } else if cfg!(target_os = "macos") {
                        "Play in Quick Look (Space or Esc closes it)"
                    } else {
                        "Play in your video app (playing here needs ffmpeg)"
                    };
                    if b.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                        start_video = true;
                    }
                }
            }
            Content::Text { text, truncated, colours, shader } => {
                let truncated = *truncated;
                let text = text.clone();
                let colours = colours.clone();
                if is_markdown(&e.name) {
                    markdown_view(ui, path, &text, truncated, size);
                    return;
                }
                if let Some(sh) = shader.clone() {
                    shader_view(ui, path, &text, truncated, size, colours.as_deref(), &sh);
                    return;
                }
                text_view(ui, path, &text, truncated, size, colours.as_deref());
            }
            Content::Font { font, tex, drawn, want, .. } => {
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let ppp = ctx.pixels_per_point();
                let target = [(r.width() * ppp).round().max(1.0) as u32, (r.height() * ppp).round().max(1.0) as u32];
                let now = ui.input(|i| i.time);
                // Drawn straight away the first time; while the pane is being resized the last
                // picture stays (at its own size, so still sharp) until the size settles.
                let redraw = match (&tex, *want) {
                    (None, _) => true,
                    _ if *drawn == target => false,
                    (_, Some((w, since))) if w == target => now - since >= 0.12,
                    _ => {
                        *want = Some((target, now));
                        false
                    }
                };
                if redraw {
                    let img = font.draw(target[0], target[1], ppp);
                    *tex = Some(ctx.load_texture(format!("font:{}", path.display()), img, egui::TextureOptions::LINEAR));
                    *drawn = target;
                    *want = None;
                } else if *drawn != target {
                    ctx.request_repaint_after(std::time::Duration::from_millis(130));
                }
                if let Some(t) = tex {
                    let shown = Rect::from_min_size(r.min, vec2(drawn[0] as f32, drawn[1] as f32) / ppp);
                    ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).image(t.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), ui.visuals().strong_text_color());
                }
            }
            Content::Sound { play, info, peaks, cover } => {
                if cover.is_none() && let Some((w, h, rgba)) = info.cover.take() {
                    *cover = Some(ctx.load_texture(format!("cover:{}", path.display()), egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba), egui::TextureOptions::LINEAR));
                }
                let snd = super::soundview::Sound {
                    play: play.clone(),
                    peaks: peaks.get().cloned().flatten(),
                    reading: peaks.get().is_none(),
                    cover: cover.clone(),
                    secs: info.secs,
                    summary: info.summary.clone(),
                    loops: info.loops.clone(),
                    cues: info.cues.clone(),
                };
                self.sound_view(ui, path, e, size, snd);
            }
            Content::Sheet(book) => {
                let book = book.clone();
                sheet_or_chart(ui, path, &book, size);
            }
            Content::Data(d) => {
                let d = d.clone();
                data_view(ui, path, &d, size);
            }
            Content::Gallery(c) => {
                let c = c.clone();
                gallery_view(ui, path, &c, size);
            }
            Content::Pdf(shown) => {
                let shown = shown.clone();
                pdf_view(ui, path, &shown, size);
            }
            Content::Archive(tree) => {
                let tree = tree.clone();
                archive_view(ui, path, &tree, size);
            }
            Content::Swift(m) => {
                let m = m.clone();
                super::swiftpane::swift_view(ui, path, &m, size);
            }
            Content::Model { mesh, tex, drawn } => model_view(ui, path, mesh, tex, drawn, size),
            Content::Splat { scene, tex, drawn } => {
                // Scenes that change over time get a time bar underneath.
                if super::splattime::wants_bar(ui, path, scene) {
                    let h = super::splattime::BAR_H;
                    splat_view(ui, path, scene, tex, drawn, vec2(size.x, (size.y - h).max(60.0)));
                    let (r, _) = ui.allocate_exact_size(vec2(size.x, h), Sense::hover());
                    super::splattime::bar(ui, r, path, scene, drawn);
                } else {
                    splat_view(ui, path, scene, tex, drawn, size);
                }
            }
            Content::Doc { blocks, .. } => {
                let mut blocks = blocks.clone();
                // A splat training project's breakdown and timeline are Pro.
                let project = matches!(blocks.first(), Some(crate::help::doc::Block::Heading { id, .. }) if id == crate::splat::project::PREVIEW_ID);
                if project && !self.licence.allows(crate::licence::Feature::SplatProjects) {
                    blocks = Arc::new(crate::splat::project::free_blocks(&blocks));
                }
                let pal = style::pal(ui);
                egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.set_min_size(size - vec2(16.0, 16.0));
                    ui.set_max_size(size - vec2(16.0, 16.0));
                    egui::ScrollArea::vertical().id_salt(("look-doc", path)).auto_shrink(false).show(ui, |ui| {
                        ui.set_max_width(ui.available_width());
                        doc_blocks(ui, &blocks);
                    });
                });
            }
            Content::Hex(h) => {
                let h = h.clone();
                hex_view(ui, path, &h, size);
            }
            Content::Tree { tree, .. } => {
                let tree = tree.clone();
                tree_view(ui, path, &tree, size);
            }
            Content::Palette(p) => {
                let p = p.clone();
                palette_view(ui, path, &p, size);
            }
            Content::Binary | Content::Error(_) => {
                let note = match c {
                    Content::Error(e) => e.clone(),
                    Content::Binary => "No preview for this kind of file".into(),
                    _ => String::new(),
                };
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                self.icons.paint(ui, Rect::from_center_size(r.center() - vec2(0.0, 14.0), vec2(80.0, 80.0)), false, e.ext(), tint);
                // Wrapped to the pane: some notes say what to install.
                let mut job = egui::text::LayoutJob::simple(note, FontId::proportional(12.0), pal.weak, (r.width() - 24.0).max(60.0));
                job.halign = egui::Align::Center;
                let g = ui.painter().layout_job(job);
                ui.painter().galley(pos2(r.center().x, r.center().y + 36.0), g, pal.weak);
            }
        }
        if let Some((z, p)) = new_view {
            self.files.look.zoom = z;
            self.files.look.pan = p;
        }
        if start_video {
            if crate::video::supported() {
                let ctx = ui.ctx().clone();
                let video = crate::video::Video::start(path, true, move || ctx.request_repaint());
                self.files.look.video = Some(VideoView { video, tex: None, serial: 0, scrub: None });
            } else {
                let v = path.to_path_buf();
                self.files.spawn(move || crate::media::play_video(&v));
            }
        }
    }
}

/// A playing video: the picture (click to play or pause) and the controls under it. Returns
/// whether it was asked to open in the system's player. `seek_bar`: a bar to seek with (left out
/// when the filmstrip under it does that).
fn video_view(ui: &mut egui::Ui, v: &mut VideoView, size: Vec2, seek_bar: bool) -> bool {
    let pal = style::pal(ui);
    if let Some(f) = v.video.take_frame(&mut v.serial) {
        let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
        match &mut v.tex {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => v.tex = Some(ui.ctx().load_texture("preview-video", img, egui::TextureOptions::LINEAR)),
        }
    }
    let st = v.video.state();
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let pic = Rect::from_min_max(r.min, pos2(r.max.x, (r.max.y - 34.0).max(r.min.y + 20.0)));
    let p = ui.painter().with_clip_rect(pic.intersect(ui.clip_rect()));
    p.rect_filled(pic, style::RADIUS, Color32::BLACK);
    match &v.tex {
        Some(t) => {
            let ts = t.size_vec2();
            let s = (pic.width() / ts.x).min(pic.height() / ts.y);
            p.image(t.id(), Rect::from_center_size(pic.center(), ts * s), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        None if st.error.is_none() => {
            ui.put(Rect::from_center_size(pic.center(), vec2(24.0, 24.0)), egui::Spinner::new());
        }
        None => {}
    }
    if let Some(e) = &st.error {
        p.text(pic.center(), Align2::CENTER_CENTER, e, FontId::proportional(12.0), Color32::from_gray(200));
    }
    let toggle = |v: &VideoView, st: &crate::video::State| if st.playing { v.video.pause() } else { v.video.play() };
    if resp.clicked() && resp.interact_pointer_pos().is_some_and(|q| pic.contains(q)) {
        toggle(v, &st);
    }
    let bar = Rect::from_min_max(pos2(r.min.x, pic.max.y + 4.0), r.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let ui = &mut child;
    if ui.button(if st.playing { "⏸" } else { "▶" }).on_hover_text(if st.playing { "Pause" } else { "Play" }).clicked() {
        toggle(v, &st);
    }
    let mut outside = false;
    let time = match st.info.and_then(|i| i.duration) {
        Some(l) => format!("{} / {}", crate::media::clock(st.position), crate::media::clock(l)),
        None => crate::media::clock(st.position),
    };
    let tw = 140.0;
    if let Some(l) = st.info.and_then(|i| i.duration).filter(|l| *l > 0.0).filter(|_| seek_bar) {
        let mut at = v.scrub.map_or(st.position, |s| s.1).min(l);
        ui.spacing_mut().slider_width = (ui.available_width() - tw - 34.0).max(40.0);
        let s = ui.add(egui::Slider::new(&mut at, 0.0..=l).show_value(false));
        // Dragging scrubs: the picture follows the handle back and forth, paused, and playing
        // carries on from there when it's let go if it was playing before.
        if s.dragged() {
            let was = v.scrub.map_or(st.playing, |s| s.0);
            if v.scrub.is_none() && st.playing {
                v.video.pause();
            }
            if v.scrub.is_none_or(|s| s.1 != at) {
                v.video.seek(at);
            }
            v.scrub = Some((was, at));
        }
        if s.drag_stopped() || (s.clicked() && !s.dragged()) {
            v.video.seek(at);
            if v.scrub.take().is_some_and(|s| s.0) {
                v.video.play();
            }
        }
    }
    let tip = if cfg!(target_os = "macos") { "Open in Quick Look" } else { "Open in your video app" };
    let time = egui::RichText::new(time).monospace().size(12.0).color(pal.weak);
    if seek_bar {
        ui.label(time);
        if ui.small_button("Open").on_hover_text(tip).clicked() {
            outside = true;
        }
    } else {
        // No bar: the time and length sit at the right, where the bar ended.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Open").on_hover_text(tip).clicked() {
                outside = true;
            }
            ui.label(time);
        });
    }
    if st.playing {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    outside
}

fn is_markdown(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "md" | "markdown" | "mdown" | "mkd")
}

/// A Markdown file, formatted (as the Help Centre draws its pages) or as raw text, with a switch
/// between the two that's remembered.
/// Text in a scrolling well, wrapped, in syntax colours for code.
pub(super) fn text_view(ui: &mut egui::Ui, path: &Path, text: &str, truncated: bool, size: Vec2, colours: Option<&crate::highlight::Colours>) {
    let pal = style::pal(ui);
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        egui::ScrollArea::vertical().id_salt(("look-text", path)).auto_shrink(false).show(ui, |ui| {
            let ink = ui.visuals().text_color();
            let job = match colours {
                Some(c) => coloured_job(text, if ui.visuals().dark_mode { &c.dark } else { &c.light }, ink),
                None => egui::text::LayoutJob::simple(text.to_string(), FontId::monospace(12.0), ink, f32::INFINITY),
            };
            numbered(ui, text, job);
            if truncated {
                ui.weak("… (only the first 256 KB is shown)");
            }
        });
    });
}

/// The bytes view: offsets, bytes in hex and as characters, with a switch to the readable text
/// found in them. Only the rows on screen are laid out.
fn is_binary_plist(path: &Path) -> bool {
    let mut head = [0u8; 8];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"bplist00"
}

/// A structured file (property list, JSON, XML) as a tree, keeping its text for the Text view.
/// Files too large, truncated or that don't parse stay as they were loaded.
fn as_tree(path: &Path, size: u64, loaded: Content) -> Content {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let binary = matches!(loaded, Content::Binary);
    // A material Filescape can draw: shown as a shader, with its tree on a tab of its own.
    if matches!(&loaded, Content::Text { shader: Some(_), .. }) {
        return loaded;
    }
    // A USD scene or MaterialX document: its prims or materials as a tree, the text a click away.
    if crate::scene::claims(&name) && !binary && !matches!(loaded, Content::Text { truncated: true, .. }) {
        return match crate::scene::read(path) {
            Ok(tree) => match loaded {
                Content::Text { text, truncated, colours, .. } => Content::Tree { tree: Arc::new(tree), text: Some((text, truncated, colours)) },
                c => c,
            },
            Err(_) => loaded,
        };
    }
    if size > crate::structview::MAX_FILE || !(binary || crate::structview::wants_tree(&name, b"")) || matches!(loaded, Content::Text { truncated: true, .. }) {
        return loaded;
    }
    match crate::structview::read(path) {
        Ok(tree) => Content::Tree {
            tree: Arc::new(tree),
            text: match loaded {
                Content::Text { text, truncated, colours, .. } => Some((text, truncated, colours)),
                _ => None,
            },
        },
        Err(_) if binary => hex(path, size),
        Err(_) => loaded,
    }
}

/// A tree of keys and values, folded open a level at a time.
fn tree_view(ui: &mut egui::Ui, path: &Path, tree: &crate::structview::Tree, size: Vec2) {
    use crate::structview::{Node, Shape};
    const MAX_SHOWN: usize = 2000;
    let pal = style::pal(ui);
    fn colour(shape: Shape, pal: &style::Pal) -> Color32 {
        match shape {
            Shape::Text => Color32::from_rgb(214, 157, 133),
            Shape::Number => Color32::from_rgb(181, 206, 168),
            Shape::Bool | Shape::Null => Color32::from_rgb(86, 156, 214),
            Shape::Date => Color32::from_rgb(197, 134, 192),
            Shape::Data => Color32::from_rgb(220, 220, 170),
            Shape::Dict | Shape::List | Shape::Element => pal.weak,
        }
    }
    fn row(ui: &mut egui::Ui, n: &Node, pal: &style::Pal) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(egui::RichText::new(&n.key).strong());
            let first_line = n.value.lines().next().unwrap_or("");
            let more = n.value.contains('\n');
            ui.add(egui::Label::new(egui::RichText::new(if more { format!("{first_line} …") } else { first_line.to_string() }).color(colour(n.shape, pal))).truncate())
                .on_hover_text(if n.value.len() > 80 || more { n.value.as_str() } else { "" });
        });
    }
    fn node(ui: &mut egui::Ui, n: &Node, id: egui::Id, depth: usize, open: usize, compact: bool, chain: bool, pal: &style::Pal) {
        if n.children.is_empty() {
            row(ui, n, pal);
            return;
        }
        // A program's, model's or scene's short lists (its libraries, inputs) open, and so does
        // the first group at each level down (the scene's top prim, a material's shader and what
        // feeds it); long ones stay folded.
        let short = compact && depth == 1 && n.children.len() <= 12 && n.children.iter().all(|c| c.children.is_empty());
        let st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, depth < open || short || (compact && chain && depth <= 6));
        let first = n.children.iter().position(|c| !c.children.is_empty());
        st.show_header(ui, |ui| row(ui, n, pal)).body(|ui| {
            for (i, c) in n.children.iter().take(MAX_SHOWN).enumerate() {
                node(ui, c, id.with(i), depth + 1, open, compact, chain && first == Some(i), pal);
            }
            if n.children.len() > MAX_SHOWN {
                ui.weak(format!("{} more not shown", n.children.len() - MAX_SHOWN));
            }
        });
    }
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        egui::ScrollArea::both().id_salt(("look-tree", path)).auto_shrink(false).show(ui, |ui| {
            let id = egui::Id::new(("look-tree", path));
            // A small file opens fully; a large one a level at a time.
            let open = if tree.entries <= 300 && !tree.compact { usize::MAX } else { 1 };
            node(ui, &tree.root, id, 0, open, tree.compact, true, &pal);
            if tree.dropped > 0 {
                ui.weak(format!("{} more entries not read", tree.dropped));
            }
        });
    });
}

/// A palette's swatches, one to a row with its name and value; a click copies the value.
fn palette_view(ui: &mut egui::Ui, path: &Path, p: &crate::palette::Palette, size: Vec2) {
    let pal = style::pal(ui);
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        let row_h = 26.0;
        egui::ScrollArea::vertical().id_salt(("look-palette", path)).auto_shrink(false).show_rows(ui, row_h, p.swatches.len(), |ui, rows| {
            for i in rows {
                let s = &p.swatches[i];
                let new_group = s.group.is_some() && (i == 0 || p.swatches[i - 1].group != s.group);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                let chip = Rect::from_min_size(r.min + vec2(0.0, 3.0), vec2(36.0, row_h - 6.0));
                let [cr, cg, cb, ca] = s.rgba;
                if ca < 255 {
                    ui.painter().rect_filled(chip, 3.0, Color32::from_gray(170));
                }
                ui.painter().rect_filled(chip, 3.0, Color32::from_rgba_unmultiplied(cr, cg, cb, ca));
                ui.painter().rect_stroke(chip, 3.0, egui::Stroke::new(1.0, pal.weak.gamma_multiply(0.4)), egui::StrokeKind::Inside);
                let ink = ui.visuals().text_color();
                let x = chip.max.x + 10.0;
                let value = match &s.stored { Some(st) => format!("{}  ·  {st}", s.hex()), None => s.hex() };
                let vg = ui.painter().layout_no_wrap(value, FontId::monospace(11.0), pal.weak);
                let name_w = (r.max.x - x - vg.size().x - 12.0).max(40.0);
                let name = if new_group { format!("{}  ·  {}", s.name, s.group.as_deref().unwrap_or("")) } else { s.name.clone() };
                let mut job = egui::text::LayoutJob::simple_singleline(name, FontId::proportional(12.5), ink);
                job.wrap = egui::text::TextWrapping::truncate_at_width(name_w);
                let ng = ui.painter().layout_job(job);
                ui.painter().galley(egui::pos2(x, r.center().y - ng.size().y / 2.0), ng, ink);
                ui.painter().galley(egui::pos2(r.max.x - vg.size().x - 4.0, r.center().y - vg.size().y / 2.0), vg, pal.weak);
                if resp.hovered() {
                    ui.painter().rect_filled(r, 3.0, pal.weak.gamma_multiply(0.08));
                }
                if resp.on_hover_text("Click to copy").clicked() {
                    ui.ctx().copy_text(s.hex());
                }
            }
        });
    });
}

fn hex_view(ui: &mut egui::Ui, path: &Path, h: &HexDump, mut size: Vec2) {
    let pal = style::pal(ui);
    let pick_id = egui::Id::new("preview-hex-text");
    let mut text = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(pick_id));
    let line_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut text, false, "Bytes");
        ui.add_enabled_ui(!h.strings.is_empty(), |ui| ui.selectable_value(&mut text, true, "Text inside").on_hover_text("Runs of readable characters in the bytes shown"));
        let shown = if h.total as usize > h.bytes.len() { format!("First {} of {}", crate::scan::human(h.bytes.len() as u64), crate::scan::human(h.total)) } else { crate::scan::human(h.total) };
        ui.weak(shown);
    });
    ui.data_mut(|d| d.insert_persisted(pick_id, text));
    size.y -= line_h;
    if let Some(note) = &h.note {
        let g = ui.painter().layout(note.clone(), FontId::proportional(12.0), pal.weak, size.x.max(60.0));
        let r = ui.allocate_exact_size(vec2(size.x, g.size().y), Sense::hover()).0;
        ui.painter().galley(r.min, g, pal.weak);
        size.y -= r.height() + ui.spacing().item_spacing.y;
    }
    let text = text && !h.strings.is_empty();
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        let font = FontId::monospace(11.0);
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let ink = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        if text {
            egui::ScrollArea::vertical().id_salt(("look-hex-text", path)).auto_shrink(false).show_rows(ui, row_h, h.strings.len(), |ui, rows| {
                for s in &h.strings[rows] {
                    ui.add(egui::Label::new(egui::RichText::new(s).font(font.clone()).color(ink)).truncate());
                }
            });
            return;
        }
        // 16 bytes a row where it fits, else 8: offset (8) + 3 a byte + gap + 1 a byte.
        let ch = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let per = if (8.0 + 2.0 + 16.0 * 3.0 + 1.0 + 16.0) * ch <= ui.available_width() { 16 } else { 8 };
        let rows = h.bytes.len().div_ceil(per);
        egui::ScrollArea::both().id_salt(("look-hex", path)).auto_shrink(false).show_rows(ui, row_h, rows, |ui, range| {
            for row in range {
                let at = row * per;
                let chunk = &h.bytes[at..(at + per).min(h.bytes.len())];
                let mut job = egui::text::LayoutJob::default();
                let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
                job.append(&format!("{at:08x}  "), 0.0, fmt(weak));
                let mut hexs = String::with_capacity(per * 3);
                for i in 0..per {
                    match chunk.get(i) {
                        Some(b) => hexs.push_str(&format!("{b:02x} ")),
                        None => hexs.push_str("   "),
                    }
                }
                job.append(&hexs, 0.0, fmt(ink));
                let chars: String = chunk.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '·' }).collect();
                job.append(&format!(" {chars}"), 0.0, fmt(weak));
                ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
            }
        });
    });
}

/// A shader: its drawn picture (only once asked for), its overview (what it is, whether it
/// runs on its own, parameters, what it depends on, diagnostics) or its source, a click apart.
fn shader_view(ui: &mut egui::Ui, path: &Path, text: &str, truncated: bool, size: Vec2, colours: Option<&crate::highlight::Colours>, sh: &ShaderShown) {
    use crate::shaderrun::{Job, View};
    let pal = style::pal(ui);
    // 0 drawn, 1 overview, 2 source; source until a picture is asked for.
    let tab_id = egui::Id::new("preview-shader-tab");
    let mut tab = ui.data_mut(|d| *d.get_persisted_mut_or_insert_with::<u8>(tab_id, || 2));
    let views: Vec<View> = sh.ready.as_ref().map(|r| r.views().to_vec()).unwrap_or_default();
    let drawable = !views.is_empty();
    let job = crate::shaderrun::job(path);
    let running = job == Some(Job::Running);
    // The view picked last, kept from file to file.
    let view_id = egui::Id::new("preview-shader-view");
    let mut view = ui.data_mut(|d| d.get_persisted::<u8>(view_id)).map(|v| match v {
        1 => View::Filter,
        2 => View::Object,
        _ => View::Flat,
    });
    if !view.is_some_and(|v| views.contains(&v)) {
        view = views.first().copied();
    }
    let mut render = false;
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        let mut narrow = false;
        ui.horizontal(|ui| {
            if drawable {
                ui.selectable_value(&mut tab, 0, "Rendered");
            }
            ui.selectable_value(&mut tab, 1, "Overview");
            if sh.tree.is_some() {
                ui.selectable_value(&mut tab, 3, if sh.info.lang == crate::shader::Lang::Usd { "Scene" } else { "Nodes" });
            }
            ui.selectable_value(&mut tab, 2, "Source");
            // The language and stage where there's room beside the button.
            if ui.available_width() > 260.0 {
                ui.add_space(8.0);
                ui.weak(sh.info.badge());
            }
            narrow = ui.available_width() < 110.0;
            if drawable && !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| render_button(ui, running, &mut render));
            }
        });
        // A narrow pane: the button on a line of its own.
        if drawable && narrow {
            ui.horizontal(|ui| render_button(ui, running, &mut render));
        }
        if (tab == 0 && !drawable) || (tab == 3 && sh.tree.is_none()) {
            tab = 2;
        }
        ui.separator();
        if tab == 0 {
            let view = view.unwrap_or(View::Flat);
            if views.len() > 1 {
                ui.horizontal(|ui| {
                    let mut v = view;
                    for &x in &views {
                        ui.selectable_value(&mut v, x, x.label());
                    }
                    if v != view {
                        ui.data_mut(|d| d.insert_persisted(view_id, match v {
                            View::Flat => 0u8,
                            View::Filter => 1,
                            View::Object => 2,
                        }));
                    }
                });
            }
            shader_picture(ui, path, sh, view, job.as_ref(), &mut render);
            return;
        }
        if tab == 3
            && let Some(t) = &sh.tree
        {
            tree_view(ui, path, t, ui.available_size());
            return;
        }
        egui::ScrollArea::vertical().id_salt(("look-shader", path, tab)).auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            if tab == 2 {
                let ink = ui.visuals().text_color();
                let job = match colours {
                    Some(c) => coloured_job(text, if ui.visuals().dark_mode { &c.dark } else { &c.light }, ink),
                    None => egui::text::LayoutJob::simple(text.to_string(), FontId::monospace(12.0), ink, f32::INFINITY),
                };
                numbered(ui, text, job);
                if truncated {
                    ui.weak("… (only the first 256 KB is shown)");
                }
            } else {
                doc_blocks(ui, &sh.blocks);
            }
        });
    });
    if render && !running {
        crate::shaderrun::start(path, Vec::new());
        tab = 0;
    }
    if running || render {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    ui.data_mut(|d| d.insert_persisted(tab_id, tab));
}

/// The shader's own inputs (from the standard drawing's `params`), with a slider or colour for
/// each and a Reset. `set`: the values the user changed, by name.
fn shader_params(ui: &mut egui::Ui, path: &Path, params: &[crate::shaderhelper::Tunable], ranges: &[(String, [f32; 2])], set: &mut crate::shaderlive::Values, open_id: egui::Id, height: f32) {
    let mut open = ui.data_mut(|d| d.get_persisted::<bool>(open_id)).unwrap_or(true);
    ui.horizontal(|ui| {
        let arrow = if open { "⏷" } else { "⏵" };
        if ui.add(egui::Button::new(format!("{arrow} Parameters ({})", params.len())).frame(false)).on_hover_text("The shader's own inputs: change them to see what they do. Nothing here changes the file").clicked() {
            open = !open;
        }
        if ui.add_enabled(!set.is_empty(), egui::Button::new("Reset parameters").small()).clicked() {
            set.clear();
        }
    });
    ui.data_mut(|d| d.insert_persisted(open_id, open));
    if !open || height <= 24.0 {
        return;
    }
    egui::ScrollArea::vertical().id_salt(("shader-params", path)).max_height(height - 26.0).auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new(("shader-params-grid", path)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            for p in params {
                let mut v = set.iter().find(|(n, _)| n == &p.name).map(|x| x.1.clone()).unwrap_or_else(|| p.value.clone());
                let before = v.clone();
                let label = ui.label(&p.name);
                if p.made_up {
                    label.on_hover_text("The file gives no value for this: Filescape made one up");
                }
                let l = p.name.to_ascii_lowercase();
                let colour = (l.contains("colo") || l.contains("tint")) && (v.len() == 3 || v.len() == 4);
                ui.horizontal(|ui| {
                    if colour {
                        let mut c = [v[0], v[1], v[2]];
                        ui.color_edit_button_rgb(&mut c);
                        v[..3].copy_from_slice(&c);
                    } else {
                        let given = ranges.iter().find(|(n, _)| n == &p.name).map(|r| r.1);
                        for x in v.iter_mut() {
                            let r = given.unwrap_or_else(|| {
                                let base = p.value.iter().fold(0.0f32, |m, y| m.max(y.abs()));
                                if base <= 1.0 { [if p.value.iter().any(|y| *y < 0.0) { -1.0 } else { 0.0 }, 1.0] } else { [-base * 2.0, base * 2.0] }
                            });
                            let lo = r[0].min(*x);
                            let hi = r[1].max(*x);
                            ui.add(egui::Slider::new(x, lo..=hi).max_decimals(3).trailing_fill(true));
                        }
                    }
                });
                ui.end_row();
                if v != before {
                    match set.iter_mut().find(|(n, _)| n == &p.name) {
                        Some(e) => e.1 = v,
                        None => set.push((p.name.clone(), v)),
                    }
                }
            }
        });
    });
}

/// A texture the user can give their own picture for: its name, and the file's picture if
/// the file names one (otherwise it's drawn with the reference picture).
struct TextureSlot {
    name: String,
    file: Option<PathBuf>,
}

/// The textures of a drawn shader that take a picture: those drawn with the reference picture
/// (`reference`, as the helper lists them) and the pictures a material names.
fn texture_slots(reference: &[String], named: &[(String, PathBuf)]) -> Vec<TextureSlot> {
    let mut out: Vec<TextureSlot> = named.iter().map(|(n, f)| TextureSlot { name: n.clone(), file: f.is_file().then(|| f.clone()) }).collect();
    for r in reference {
        if let Some(n) = r.strip_suffix(" (the reference picture)")
            && !out.iter().any(|s| s.name == n)
        {
            out.push(TextureSlot { name: n.to_string(), file: None });
        }
    }
    out
}

#[cfg(test)]
mod texture_slot_tests {
    use super::*;

    #[test]
    fn textures_that_take_a_picture() {
        let dir = std::env::temp_dir().join("filescape-slots");
        std::fs::create_dir_all(&dir).unwrap();
        let there = dir.join("there.png");
        std::fs::write(&there, b"x").unwrap();
        let named = vec![("tex0".to_string(), there.clone()), ("tex1".to_string(), dir.join("missing.png"))];
        let reference = vec!["iChannel0 (the reference picture)".to_string(), "sky (the reference sky)".to_string(), "tex1 (the reference picture)".to_string()];
        let s = texture_slots(&reference, &named);
        let got: Vec<(&str, bool)> = s.iter().map(|s| (s.name.as_str(), s.file.is_some())).collect();
        assert_eq!(got, [("tex0", true), ("tex1", false), ("iChannel0", false)], "skies aren't pictures; a missing picture is drawn with the reference one");
    }
}

/// The picture files the user can choose for a shader's textures.
const PICTURE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tga", "tif", "tiff", "gif", "exr", "hdr"];

/// A row of the shader's textures, each with a menu to draw it with a picture of the user's
/// own. Nothing here changes the file.
fn shader_pictures(ui: &mut egui::Ui, path: &Path, slots: &[TextureSlot], chosen: &mut crate::shaderlive::Pictures) {
    let pick_id = egui::Id::new(("preview-shader-pick", path));
    // A picker that's open: which texture it's for, and where the answer lands.
    let picking: Option<(String, crate::asking::Mailbox)> = ui.data(|d| d.get_temp(pick_id)).flatten();
    if let Some((name, mailbox)) = &picking {
        let got = mailbox.lock().ok().and_then(|mut m| m.take());
        if let Some(file) = got {
            chosen.retain(|(n, _)| n != name);
            chosen.push((name.clone(), file));
            ui.data_mut(|d| d.insert_temp::<Option<(String, crate::asking::Mailbox)>>(pick_id, None));
        }
    }
    let name_of = |f: &Path| f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.label("Pictures").on_hover_text("The textures this shader reads. Draw it with pictures of your own to see how it treats them. Nothing here changes the file");
        for s in slots {
            let mine = chosen.iter().find(|(n, _)| n == &s.name).map(|c| c.1.clone());
            let shown = match (&mine, &s.file) {
                (Some(f), Some(was)) if s.name.starts_with("tex") => egui::RichText::new(format!("{} → {}", name_of(was), name_of(f))).strong(),
                (Some(f), _) => egui::RichText::new(format!("{}: {}", s.name, name_of(f))).strong(),
                (None, Some(f)) if s.name.starts_with("tex") => egui::RichText::new(name_of(f)),
                (None, Some(f)) => egui::RichText::new(format!("{}: {}", s.name, name_of(f))),
                (None, None) => egui::RichText::new(format!("{}: reference", s.name)),
            };
            let tip = match (&mine, &s.file) {
                (Some(f), _) => format!("Drawn with your picture {}", f.display()),
                (None, Some(f)) => format!("Drawn with the file's picture {}", f.display()),
                (None, None) => "Drawn with Filescape's reference picture".to_string(),
            };
            ui.menu_button(shown, |ui| {
                if ui.button("Choose a picture…").clicked() {
                    let mut d = crate::asking::Dialog::new().set_title(format!("A picture for {}", s.name)).add_filter("Pictures", PICTURE_EXTENSIONS);
                    if let Some(dir) = mine.as_deref().or(s.file.as_deref()).and_then(Path::parent).or(path.parent()) {
                        d = d.set_directory(dir);
                    }
                    let mailbox = crate::asking::ask_into(d, crate::asking::Pick::File, ui.ctx());
                    ui.data_mut(|m| m.insert_temp(pick_id, Some((s.name.clone(), mailbox))));
                    ui.close();
                }
                let back = if s.file.is_some() { "Use the file's picture" } else { "Use the reference picture" };
                if ui.add_enabled(mine.is_some(), egui::Button::new(back)).clicked() {
                    chosen.retain(|(n, _)| n != &s.name);
                    ui.close();
                }
            })
            .response
            .on_hover_text(tip);
        }
        if chosen.len() > 1 && ui.small_button("Reset pictures").clicked() {
            chosen.clear();
        }
    });
}

/// The pane's Render Shader button, or that it's drawing.
fn render_button(ui: &mut egui::Ui, running: bool, render: &mut bool) {
    if running {
        ui.add(egui::Spinner::new().size(14.0));
        ui.weak("Drawing…");
    } else if ui.button("Render Shader").on_hover_text("Run this shader on the graphics chip, in a separate helper, and show what it draws").clicked() {
        *render = true;
    }
}

/// The drawn picture of a shader in `view`, or a button to draw it, or what went wrong.
fn shader_picture(ui: &mut egui::Ui, path: &Path, sh: &ShaderShown, view: crate::shaderrun::View, job: Option<&crate::shaderrun::Job>, render: &mut bool) {
    use crate::shaderrun::Job;
    let generation = crate::shaderrun::generation();
    let mut slot = sh.drawn.lock().unwrap_or_else(|e| e.into_inner());
    if !slot.as_ref().is_some_and(|s| s.view == view && s.generation == generation) {
        let picture = crate::shaderrun::cached_view(path, &sh.info, view).map(|(img, a)| {
            let px = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            (ui.ctx().load_texture(format!("shader:{}:{view:?}", path.display()), px, egui::TextureOptions::LINEAR), a)
        });
        *slot = Some(ShaderPicture { view, generation, picture });
    }
    let picture = slot.as_ref().and_then(|s| s.picture.as_ref());
    let notes = sh.ready.as_ref().map(|r| r.adapted_notes.clone()).unwrap_or_default();
    match (picture, job) {
        (Some((base, base_answer)), _) => {
            use crate::shaderlive::Look;
            let ctx = ui.ctx().clone();
            // How shaders are looked at, kept from file to file; playing is this file's only.
            let look_id = egui::Id::new("preview-shader-look");
            let mut look: Look = ui.data_mut(|d| d.get_persisted(look_id)).unwrap_or_default();
            let play_id = egui::Id::new(("preview-shader-play", path));
            let animated = sh.ready.as_ref().is_some_and(|r| r.animated());
            let mut playing = animated && ui.data(|d| d.get_temp::<bool>(play_id)).unwrap_or(false);
            if ctx.input(|i| i.viewport().focused) == Some(false) {
                playing = false;
            }
            if playing {
                look.time = (look.time + ctx.input(|i| i.stable_dt).min(0.1)) % 30.0;
            }
            let dragging = ctx.input(|i| i.pointer.any_down()) && ui.data(|d| d.get_temp::<bool>(egui::Id::new("preview-shader-drag"))).unwrap_or(false);
            // The user's values for the shader's inputs, for this file only.
            let set_id = egui::Id::new(("preview-shader-set", path));
            let mut set: crate::shaderlive::Inputs = ui.data(|d| d.get_temp(set_id)).unwrap_or_default();
            let slots = texture_slots(&base_answer.reference, sh.ready.as_ref().map(|r| &r.textures[..]).unwrap_or(&[]));
            // Before and after: what a filter starts from, or the object before a vertex stage
            // moves it.
            let mover = sh.info.stages.contains(&crate::shader::Stage::Vertex);
            let comparable = if view == crate::shaderrun::View::Object { mover } else { !slots.is_empty() && !mover };
            let before_id = egui::Id::new(("preview-shader-before", path));
            let mut before = comparable && ui.data(|d| d.get_temp::<bool>(before_id)).unwrap_or(false);
            let live_wanted = playing || before || !look.standard(view) || !set.0.is_empty() || !set.1.is_empty();
            // Drawn live: smaller while it moves, full size once it stops.
            let mut live = sh.live.lock().unwrap_or_else(|e| e.into_inner());
            if live_wanted {
                let size = if playing || dragging { [400, 300] } else { crate::shaderrun::PANE_SIZE };
                let want = (crate::shaderhelper::Draw { before, ..look.draw(view, size) }, set.clone());
                if live.1.as_ref() != Some(&want) {
                    crate::shaderlive::ask(path, want.0, &want.1);
                    live.1 = Some(want);
                }
                if let Some(l) = crate::shaderlive::latest(path)
                    && live.0.as_ref().is_none_or(|x| x.0 != l.seq)
                {
                    let px = egui::ColorImage::from_rgba_unmultiplied([l.image.width() as usize, l.image.height() as usize], l.image.as_raw());
                    let tex = ctx.load_texture(format!("shader-live:{}", path.display()), px, egui::TextureOptions::LINEAR);
                    live.0 = Some((l.seq, tex, l.answer, l.draw, l.set));
                }
            } else {
                live.1 = None;
            }
            let shown = live.0.as_ref().filter(|x| live_wanted && x.3.view == view);
            let (tex, a, drawn_at, shows_before) = match shown {
                Some((_, t, a, d, _)) => (t.clone(), a.clone(), d.time, d.before),
                None => (base.clone(), base_answer.clone(), crate::shaderhelper::Draw::TIME, false),
            };
            let waiting = live_wanted && (crate::shaderlive::busy() || shown.is_none_or(|x| live.1.as_ref().is_some_and(|w| w.0 != x.3 || w.1 != x.4)));
            drop(live);
            // The picture, as large as fits with room for the controls and notes under it.
            let avail = ui.available_size();
            // Short of room: the notes go in the label's tooltip.
            let roomy = avail.y > 300.0;
            // The shader's own inputs, listed under the controls (from the standard drawing,
            // which names them all with the values it used).
            let params = &base_answer.params;
            let params_open_id = egui::Id::new("preview-shader-params-open");
            let params_open = !params.is_empty() && ui.data_mut(|d| *d.get_persisted_mut_or_insert_with(params_open_id, || true));
            let params_h = if params.is_empty() { 0.0 } else if params_open && roomy { (params.len() as f32 * 24.0 + 28.0).min(avail.y * 0.3) } else { 24.0 };
            let pictures_h = if slots.is_empty() { 0.0 } else { 26.0 };
            let room = vec2(avail.x, (avail.y - params_h - pictures_h - if roomy { 86.0 } else { 56.0 }).max(avail.y * 0.45));
            let ts = tex.size_vec2();
            let k = (room.x / ts.x).min(room.y / ts.y).max(0.05);
            let object = view == crate::shaderrun::View::Object;
            let resp = ui.vertical_centered(|ui| ui.add(egui::Image::new((tex.id(), ts * k)).corner_radius(4.0).sense(if object { Sense::click_and_drag() } else { Sense::hover() }))).inner;
            if waiting {
                // Painted, not laid out: a widget put there would pull the layout back up.
                egui::Spinner::new().size(14.0).paint_at(ui, Rect::from_center_size(resp.rect.right_top() + vec2(-16.0, 16.0), vec2(16.0, 16.0)));
            }
            if let Some(e) = crate::shaderlive::failed(path).filter(|_| live_wanted) {
                ui.painter().text(resp.rect.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, e, FontId::proportional(11.0), Color32::from_rgb(240, 120, 110));
            }
            if object {
                // Drag to turn, right-drag or Shift-drag to move, scroll to zoom, double-click
                // to put it back.
                let shift = ctx.input(|i| i.modifiers.shift);
                let d = resp.drag_delta();
                if resp.dragged_by(egui::PointerButton::Primary) && !shift {
                    look.yaw -= d.x * 0.01;
                    look.pitch = (look.pitch + d.y * 0.01).clamp(-0.2, 1.4);
                } else if resp.dragged() {
                    look.pan[0] = (look.pan[0] - d.x * 0.005 / look.zoom).clamp(-3.0, 3.0);
                    look.pan[1] = (look.pan[1] + d.y * 0.005 / look.zoom).clamp(-3.0, 3.0);
                }
                ui.data_mut(|m| m.insert_temp(egui::Id::new("preview-shader-drag"), resp.dragged()));
                if resp.hovered() {
                    let scroll = ctx.input(|i| i.smooth_scroll_delta.y + (i.zoom_delta() - 1.0) * 200.0);
                    if scroll != 0.0 {
                        look.zoom = (look.zoom * (scroll * 0.003).exp()).clamp(0.4, 4.0);
                    }
                    ctx.set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }
                if resp.double_clicked() {
                    look.reset_view();
                }
                resp.on_hover_text("Drag to turn it, right-drag or Shift-drag to move it, scroll to zoom, double-click to put it back");
            }
            if !params.is_empty() {
                shader_params(ui, path, params, sh.ready.as_ref().map(|r| &r.ranges[..]).unwrap_or(&[]), &mut set.0, params_open_id, params_h);
            }
            if !slots.is_empty() {
                shader_pictures(ui, path, &slots, &mut set.1);
            }
            // Object, light and time.
            ui.horizontal_wrapped(|ui| {
                if object {
                    egui::ComboBox::from_id_salt("shader-shape").selected_text(look.shape.label()).show_ui(ui, |ui| {
                        for s in crate::shadergeom::Shape::ALL {
                            ui.selectable_value(&mut look.shape, s, s.label());
                        }
                    });
                    egui::ComboBox::from_id_salt("shader-light").selected_text(look.lighting.label()).show_ui(ui, |ui| {
                        for l in crate::shaderhelper::Lighting::ALL {
                            ui.selectable_value(&mut look.lighting, l, l.label());
                        }
                    });
                    ui.toggle_value(&mut look.wireframe, "Wireframe").on_hover_text("Show the object's mesh over the shader");
                    if ui.add_enabled(!look.is_reset(), egui::Button::new("Reset").small()).on_hover_text("The standard view: the shader ball in the studio, from the front").clicked() {
                        look.reset_view();
                    }
                }
                if comparable {
                    let what = if object { "Show the reference object as it is, before the vertex stage moves it. Click again for after" } else { "Show the picture this filter starts from. Click again for after" };
                    ui.toggle_value(&mut before, "Before").on_hover_text(what);
                }
                if animated {
                    if ui.small_button(if playing { "⏸ Pause" } else { "▶ Play" }).on_hover_text("Run it with time moving. It stops when you look at another file or switch away from Filescape").clicked() {
                        playing = !playing;
                    }
                    ui.add(egui::Slider::new(&mut look.time, 0.0..=30.0).suffix(" s").fixed_decimals(1).trailing_fill(true)).on_hover_text("The time the shader is drawn at");
                }
            });
            let adapted = !a.reference.is_empty() || !notes.is_empty() || !a.notes.is_empty();
            let mut lines = Vec::new();
            if !a.reference.is_empty() {
                lines.push(format!("Reference values for {}", a.reference.join(", ")));
            }
            lines.extend(notes.iter().cloned());
            lines.extend(a.notes.iter().cloned());
            ui.horizontal(|ui| {
                let why = "Drawn with Filescape's reference inputs, not the app this shader was written for, so it may not look exactly as it does there";
                let tip = if roomy || lines.is_empty() { why.to_string() } else { format!("{why}.\n\n{}", lines.join(".\n")) };
                if adapted {
                    ui.label(egui::RichText::new("Adapted preview").strong()).on_hover_text(tip);
                } else {
                    ui.label(egui::RichText::new("Preview").strong());
                }
                let what = if object { format!("{} · {}", look.shape.label(), look.lighting.label()) } else { view.label().to_string() };
                let what = if shows_before { format!("Before · {what}") } else { what };
                if matches!(job, Some(Job::Running)) {
                    ui.add(egui::Spinner::new().size(12.0));
                } else if ui.small_button("Render again").on_hover_text("Draw the standard view again, for the map and this preview").clicked() {
                    *render = true;
                }
                ui.add(egui::Label::new(egui::RichText::new(format!("{what} at {drawn_at:.1} s")).weak()).truncate());
            });
            if roomy && !lines.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(lines.join(". ")).small().weak()).wrap());
            }
            ui.data_mut(|d| {
                d.insert_persisted(look_id, look);
                d.insert_temp(play_id, playing);
                d.insert_temp(before_id, before);
                d.insert_temp(set_id, set);
            });
            if playing || waiting || dragging {
                ctx.request_repaint_after(std::time::Duration::from_millis(if playing { 16 } else { 60 }));
            }
        }
        (None, Some(Job::Running)) => {
            ui.add_space((ui.available_height() / 2.0 - 24.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.add(egui::Spinner::new().size(24.0));
                ui.weak("Drawing in the shader helper…");
            });
        }
        (None, Some(Job::Failed(e))) => {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("It couldn't be drawn").strong());
                ui.add(egui::Label::new(egui::RichText::new(e).monospace().small()).wrap());
                ui.add_space(6.0);
                if ui.button("Try again").clicked() {
                    *render = true;
                }
                ui.weak("The Overview tab has what the checker found.");
            });
        }
        (None, _) => {
            ui.add_space((ui.available_height() / 2.0 - 48.0).max(0.0));
            ui.vertical_centered(|ui| {
                ui.weak("Not drawn yet. Shaders only run when you ask.");
                ui.add_space(6.0);
                if ui.add(egui::Button::new(egui::RichText::new("Render Shader").size(15.0)).min_size(vec2(140.0, 30.0))).clicked() {
                    *render = true;
                }
                ui.add_space(6.0);
                ui.weak(format!("Drawn {} with reference inputs, in a separate helper with a time limit.", view.label().to_lowercase().replace("2d", "in 2D").replace("3d", "on the shader ball")));
            });
        }
    }
}

/// Text laid out with its line numbers in a gutter at the left: the number on the first row of
/// each line, so a wrapped line keeps one number.
fn numbered(ui: &mut egui::Ui, text: &str, mut job: egui::text::LayoutJob) {
    let font = FontId::monospace(11.0);
    let lines = text.lines().count().max(1);
    let digits = lines.to_string().len();
    let gutter = ui.fonts_mut(|f| f.glyph_width(&font, '0')) * digits as f32 + 12.0;
    job.wrap.max_width = (ui.available_width() - gutter).max(40.0);
    let galley = ui.painter().layout_job(job);
    let (r, _) = ui.allocate_exact_size(vec2(gutter + galley.size().x, galley.size().y), Sense::hover());
    let p = ui.painter();
    let weak = ui.visuals().weak_text_color().gamma_multiply(0.8);
    let view = ui.clip_rect();
    let mut line = 1;
    let mut starts = true;
    for row in &galley.rows {
        let y = r.top() + row.pos.y;
        if starts && y + row.rect().height() >= view.top() && y <= view.bottom() {
            p.text(pos2(r.left() + gutter - 8.0, y + row.rect().height() / 2.0), Align2::RIGHT_CENTER, line.to_string(), font.clone(), weak);
        }
        if row.ends_with_newline {
            line += 1;
        }
        starts = row.ends_with_newline;
    }
    p.galley(r.min + vec2(gutter, 0.0), galley, ui.visuals().text_color());
}

/// Ask the preview of this file (in a preview pane or Quick Look) to show a page or sheet
/// (from 0): a PDF scrolls to it, a workbook switches to it. Used by the treemap's tiles.
pub(super) fn pane_goto(ctx: &egui::Context, path: &Path, page: usize) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(("pane-goto", path)), page));
    ctx.request_repaint();
}

fn take_goto(ctx: &egui::Context, path: &Path) -> Option<usize> {
    ctx.data_mut(|d| d.remove_temp::<usize>(egui::Id::new(("pane-goto", path))))
}

/// The page or sheet (from 0) the preview of this file last showed, if it has pages.
pub(super) fn pane_page(ctx: &egui::Context, path: &Path) -> Option<usize> {
    ctx.data(|d| d.get_temp::<usize>(egui::Id::new(("pane-page", path))))
}

fn set_pane_page(ctx: &egui::Context, path: &Path, page: usize) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(("pane-page", path)), page));
}

/// A workbook: a switch between its sheets, and the cells of the one picked, drawn only where
/// they're on screen.
/// An asset catalog as a grid: each set's picture or colour, with its name and kind.
fn gallery_view(ui: &mut egui::Ui, path: &Path, c: &crate::texture::Catalog, size: Vec2) {
    let pal = style::pal(ui);
    let tex_id = egui::Id::new(("gallery-tex", path));
    let mut texs: Arc<Vec<Option<egui::TextureHandle>>> = ui.data(|d| d.get_temp(tex_id)).unwrap_or_default();
    if texs.len() != c.assets.len() {
        texs = Arc::new(
            c.assets
                .iter()
                .enumerate()
                .map(|(i, a)| a.picture.as_ref().map(|p| ui.ctx().load_texture(format!("asset-{}-{i}", path.display()), egui::ColorImage::from_rgba_unmultiplied([p.width() as usize, p.height() as usize], p), egui::TextureOptions::LINEAR)))
                .collect(),
        );
        ui.data_mut(|d| d.insert_temp(tex_id, texs.clone()));
    }
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        let cell = vec2(104.0, 124.0);
        let cols = ((ui.available_width() + 8.0) / (cell.x + 8.0)).floor().max(1.0) as usize;
        let rows = c.assets.len().div_ceil(cols);
        egui::ScrollArea::vertical().id_salt(("look-gallery", path)).auto_shrink(false).show_rows(ui, cell.y + 8.0, rows + usize::from(c.more > 0), |ui, range| {
            for row in range {
                if row == rows {
                    ui.weak(format!("… and {} more", c.more));
                    continue;
                }
                ui.horizontal(|ui| {
                    for i in row * cols..((row + 1) * cols).min(c.assets.len()) {
                        let a = &c.assets[i];
                        let (r, resp) = ui.allocate_exact_size(cell, Sense::hover());
                        let well = Rect::from_min_size(r.min, vec2(cell.x, cell.x));
                        let p = ui.painter();
                        // A checkerboard behind pictures with transparency.
                        let sq = 8.0;
                        for y in 0..(well.height() / sq) as usize {
                            for x in 0..(well.width() / sq) as usize {
                                let shade = if (x + y) % 2 == 0 { 58 } else { 48 };
                                p.rect_filled(Rect::from_min_size(well.min + vec2(x as f32 * sq, y as f32 * sq), vec2(sq, sq)), 0.0, Color32::from_gray(shade));
                            }
                        }
                        if let Some(t) = &texs[i] {
                            let s = t.size_vec2();
                            let k = ((well.width() - 8.0) / s.x).min((well.height() - 8.0) / s.y).min(4.0);
                            p.image(t.id(), Rect::from_center_size(well.center(), s * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        } else if let Some([cr, cg, cb, ca]) = a.colour {
                            p.rect_filled(well.shrink(10.0), 6.0, Color32::from_rgba_unmultiplied(cr, cg, cb, ca));
                        } else {
                            let empty = match a.kind {
                                "Colour" => "No colour set",
                                "Image" | "App icon" => "No picture",
                                k => k,
                            };
                            p.text(well.center(), egui::Align2::CENTER_CENTER, empty, FontId::proportional(11.0), pal.weak);
                        }
                        p.rect_stroke(well, 4.0, egui::Stroke::new(1.0, pal.weak.gamma_multiply(0.3)), egui::StrokeKind::Inside);
                        let mut job = egui::text::LayoutJob::simple_singleline(a.name.clone(), FontId::proportional(11.5), ui.visuals().text_color());
                        job.wrap = egui::text::TextWrapping::truncate_at_width(cell.x);
                        let g = ui.painter().layout_job(job);
                        ui.painter().galley(pos2(r.min.x, well.max.y + 3.0), g, Color32::WHITE);
                        ui.painter().text(pos2(r.min.x, well.max.y + 17.0), egui::Align2::LEFT_TOP, a.kind, FontId::proportional(10.0), pal.weak);
                        let tip = match a.colour {
                            Some([r, g, b, al]) => format!("{} · #{r:02X}{g:02X}{b:02X}{}", a.name, if al < 255 { format!(" · {}% opaque", al as u32 * 100 / 255) } else { String::new() }),
                            None => a.name.clone(),
                        };
                        resp.on_hover_text(tip);
                    }
                });
                ui.add_space(8.0);
            }
        });
    });
}

/// Plain text that's a table of numbers: a chart, with the table and the text a click away.
fn numeric(c: Content) -> Content {
    match c {
        Content::Text { text, truncated, colours, shader: None } => {
            if crate::numbers::numeric_text(&text).is_none() {
                return Content::Text { text, truncated, colours, shader: None };
            }
            match crate::numbers::from_text(text.clone(), truncated) {
                Some(d) => Content::Data(Arc::new(d)),
                None => Content::Text { text, truncated, colours, shader: None },
            }
        }
        c => c,
    }
}

/// A row of view tabs; returns the height it took.
fn view_tabs(ui: &mut egui::Ui, id: egui::Id, tabs: &[(crate::numbers::Tab, &str)], first: crate::numbers::Tab) -> crate::numbers::Tab {
    let mut pick = ui.data(|d| d.get_temp::<crate::numbers::Tab>(id)).filter(|t| tabs.iter().any(|(k, _)| k == t)).unwrap_or(first);
    if tabs.len() > 1 {
        ui.horizontal(|ui| {
            for (k, label) in tabs {
                ui.selectable_value(&mut pick, *k, *label);
            }
        });
        ui.add_space(2.0);
    }
    ui.data_mut(|d| d.insert_temp(id, pick));
    pick
}

/// A spreadsheet or CSV file: its cells, or a chart of its number columns when it has some.
fn sheet_or_chart(ui: &mut egui::Ui, path: &Path, book: &Arc<crate::sheets::Book>, size: Vec2) {
    use crate::numbers::Tab;
    let pick = ui.data(|d| d.get_temp::<usize>(egui::Id::new(("preview-sheet", path)))).unwrap_or(0).min(book.sheets.len() - 1);
    let key = egui::Id::new(("sheet-chart", path, pick, Arc::as_ptr(book) as usize));
    let plot = match ui.data(|d| d.get_temp::<Arc<Option<crate::numbers::Plot>>>(key)) {
        Some(p) => p,
        None => {
            let p = Arc::new(crate::numbers::chart(&book.sheets[pick]));
            ui.data_mut(|d| d.insert_temp(key, p.clone()));
            p
        }
    };
    let Some(plot) = plot.as_ref() else {
        return sheet_view(ui, path, book, size);
    };
    let top = ui.cursor().min.y;
    let tab = view_tabs(ui, egui::Id::new(("sheet-view", path)), &[(Tab::Table, "Table"), (Tab::Chart, "Chart")], Tab::Table);
    let size = vec2(size.x, (size.y - (ui.cursor().min.y - top)).max(60.0));
    match tab {
        Tab::Chart => chart_frame(ui, path, plot, size),
        _ => sheet_view(ui, path, book, size),
    }
}

fn chart_frame(ui: &mut egui::Ui, path: &Path, plot: &crate::numbers::Plot, size: Vec2) {
    let pal = style::pal(ui);
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        super::plotview::chart(ui, path, plot, size - vec2(12.0, 12.0));
    });
}

/// Numbers: the chart, the arrays or rows as a table, and the text, a click apart.
fn data_view(ui: &mut egui::Ui, path: &Path, d: &Arc<crate::numbers::Data>, size: Vec2) {
    use crate::numbers::Tab;
    let mut tabs = Vec::new();
    if d.plot.is_some() || d.note.is_some() {
        tabs.push((Tab::Chart, "Chart"));
    }
    if d.book.is_some() {
        tabs.push((Tab::Table, if d.text.is_some() { "Table" } else { "Contents" }));
    }
    if d.text.is_some() {
        tabs.push((Tab::Text, "Text"));
    }
    let top = ui.cursor().min.y;
    let first = if tabs.iter().any(|(t, _)| *t == d.first) { d.first } else { tabs.first().map_or(Tab::Chart, |t| t.0) };
    let tab = view_tabs(ui, egui::Id::new(("data-view", path)), &tabs, first);
    let size = vec2(size.x, (size.y - (ui.cursor().min.y - top)).max(60.0));
    let pal = style::pal(ui);
    match tab {
        Tab::Chart => match &d.plot {
            Some(p) => chart_frame(ui, path, p, size),
            None => {
                egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.set_min_size(size - vec2(24.0, 24.0));
                    ui.set_max_size(size - vec2(24.0, 24.0));
                    ui.weak(d.note.as_deref().unwrap_or("Nothing to draw."));
                });
            }
        },
        Tab::Table => {
            if let Some(b) = &d.book {
                sheet_view(ui, path, b, size);
            }
        }
        Tab::Text => {
            if let Some((text, truncated)) = &d.text {
                egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.set_min_size(size - vec2(16.0, 16.0));
                    ui.set_max_size(size - vec2(16.0, 16.0));
                    egui::ScrollArea::both().id_salt(("look-numtext", path)).auto_shrink(false).show(ui, |ui| {
                        let job = egui::text::LayoutJob::simple(text.clone(), FontId::monospace(12.0), ui.visuals().text_color(), f32::INFINITY);
                        numbered(ui, text, job);
                        if *truncated {
                            ui.weak("… (only the start of the file is shown)");
                        }
                    });
                });
            }
        }
    }
}

fn sheet_view(ui: &mut egui::Ui, path: &Path, book: &crate::sheets::Book, size: Vec2) {
    let pal = style::pal(ui);
    let pick_id = egui::Id::new(("preview-sheet", path));
    if let Some(p) = take_goto(ui.ctx(), path) {
        ui.data_mut(|d| d.insert_temp(pick_id, p));
    }
    let mut pick = ui.data(|d| d.get_temp::<usize>(pick_id)).unwrap_or(0).min(book.sheets.len() - 1);
    set_pane_page(ui.ctx(), path, pick);
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_min_size(size - vec2(12.0, 12.0));
        ui.set_max_size(size - vec2(12.0, 12.0));
        if book.sheets.len() > 1 {
            egui::ScrollArea::horizontal().id_salt(("sheet-tabs", path)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, s) in book.sheets.iter().enumerate() {
                        // A database's tables carry their size, quieter than the name.
                        let mut job = egui::text::LayoutJob::default();
                        let body = egui::TextStyle::Button.resolve(ui.style());
                        let colour = if pick == i { ui.visuals().selection.stroke.color } else { ui.visuals().widgets.inactive.fg_stroke.color };
                        job.append(&s.name, 0.0, egui::TextFormat::simple(body.clone(), colour));
                        if let Some(b) = s.bytes {
                            job.append(&crate::scan::human(b), 6.0, egui::TextFormat::simple(FontId::proportional(body.size * 0.85), colour.gamma_multiply(0.6)));
                        }
                        ui.selectable_value(&mut pick, i, job);
                    }
                });
            });
            ui.data_mut(|d| d.insert_temp(pick_id, pick));
        }
        let sheet = &book.sheets[pick];
        let (h, w) = sheet.size;
        let more = if sheet.rows_known { "" } else { "+" };
        let mut note = format!("{}{more} {} × {} columns", group(h as u64), if h == 1 && sheet.rows_known { "row" } else { "rows" }, group(w as u64));
        if let Some(b) = sheet.bytes {
            note.push_str(&format!(" · {} in the file", crate::scan::human(b)));
        }
        if h > sheet.rows.len() || w > crate::sheets::COLS {
            note.push_str(&format!(" · the first {} rows and {} columns", sheet.rows.len(), w.min(crate::sheets::COLS)));
        }
        if book.total > book.sheets.len() {
            note.push_str(&format!(" · {} of {} {}", book.sheets.len(), book.total, book.noun));
        }
        ui.label(egui::RichText::new(note).size(11.5).color(pal.weak));
        let font = FontId::proportional(12.0);
        let cw = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let cols = sheet.rows.iter().map(|r| r.len()).max().unwrap_or(0).max(sheet.heads.len());
        let widths: Vec<f32> = (0..cols)
            .map(|c| {
                let longest = sheet.rows.iter().chain(std::iter::once(&sheet.heads)).map(|r| r.get(c).map_or(0, |s| s.chars().count())).max().unwrap_or(0);
                (longest.clamp(3, 32) as f32 * cw + 12.0).max(44.0)
            })
            .collect();
        let num_w = (group(sheet.rows.len() as u64).len() as f32 * cw + 14.0).max(30.0);
        let row_h = 20.0;
        let total_w = num_w + widths.iter().sum::<f32>();
        egui::ScrollArea::both().id_salt(("sheet", path, pick)).auto_shrink(false).show_rows(ui, row_h, sheet.rows.len() + 1, |ui, range| {
            let (rect, _) = ui.allocate_exact_size(vec2(total_w, row_h * range.len() as f32), Sense::hover());
            let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            let line = Stroke::new(1.0, pal.weak.gamma_multiply(0.18));
            for (k, i) in range.clone().enumerate() {
                let y = rect.top() + k as f32 * row_h;
                let head = i == 0;
                if head {
                    p.rect_filled(Rect::from_min_size(pos2(rect.left(), y), vec2(total_w, row_h)), 0.0, pal.weak.gamma_multiply(0.12));
                }
                let num = if head { String::new() } else { group(i as u64) };
                p.text(pos2(rect.left() + num_w - 6.0, y + row_h / 2.0), Align2::RIGHT_CENTER, num, font.clone(), pal.weak);
                let mut x = rect.left() + num_w;
                for (c, cw) in widths.iter().enumerate() {
                    let cell = Rect::from_min_size(pos2(x, y), vec2(*cw, row_h));
                    let (text, colour) = if head { (sheet.heads.get(c).cloned().unwrap_or_else(|| crate::sheets::column(c)), if sheet.heads.is_empty() { pal.weak } else { pal.text }) } else { (sheet.rows[i - 1].get(c).cloned().unwrap_or_default(), pal.text) };
                    if !text.is_empty() {
                        // Numbers to the right, like a spreadsheet.
                        let numeric = !head && text.parse::<f64>().is_ok();
                        let (at, align) = if head { (cell.center(), Align2::CENTER_CENTER) } else if numeric { (pos2(cell.right() - 6.0, cell.center().y), Align2::RIGHT_CENTER) } else { (pos2(cell.left() + 6.0, cell.center().y), Align2::LEFT_CENTER) };
                        p.with_clip_rect(cell.intersect(p.clip_rect())).text(at, align, text.replace('\n', " "), font.clone(), colour);
                    }
                    p.line_segment([cell.left_top(), cell.left_bottom()], line);
                    x += cw;
                }
                p.line_segment([pos2(rect.left(), y + row_h), pos2(rect.left() + total_w, y + row_h)], line);
            }
        });
    });
}

/// An archive's contents as a tree: folders open and close with a click, biggest first, with
/// each item's size, a bar for its share of the whole, and how much compression saved.
fn archive_view(ui: &mut egui::Ui, path: &Path, tree: &crate::archtree::Tree, size: Vec2) {
    use std::collections::HashSet;
    let pal = style::pal(ui);
    let open_id = egui::Id::new(("preview-archive-open", path));
    let mut open: HashSet<usize> = ui.data(|d| d.get_temp(open_id)).unwrap_or_else(|| {
        // A single folder at the top (the usual way archives are made) starts open.
        let root = &tree.nodes[0];
        let mut o = HashSet::new();
        if let [only] = root.children[..]
            && tree.nodes[only].is_dir
        {
            o.insert(only);
        }
        o
    });
    // The rows showing: depth-first through the open folders.
    let mut rows = Vec::new();
    let mut stack: Vec<usize> = tree.nodes[0].children.iter().rev().copied().collect();
    while let Some(i) = stack.pop() {
        rows.push(i);
        if open.contains(&i) {
            stack.extend(tree.nodes[i].children.iter().rev().copied());
        }
    }
    let total = tree.nodes[0].size.max(1);
    let packed_col = tree.nodes[0].packed.is_some() && tree.nodes[0].files > 0;
    let mut toggle = None;
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_min_size(size - vec2(12.0, 12.0));
        ui.set_max_size(size - vec2(12.0, 12.0));
        let font = FontId::proportional(12.0);
        let row_h = 20.0;
        let size_w = 66.0;
        let saved_w = if packed_col { 46.0 } else { 0.0 };
        let bar_w = 56.0;
        // Column heads.
        let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
        let small = FontId::proportional(11.0);
        let mut x = hr.right() - 4.0;
        if packed_col {
            ui.painter().text(pos2(x, hr.center().y), Align2::RIGHT_CENTER, "Saved", small.clone(), pal.weak);
            x -= saved_w;
        }
        ui.painter().text(pos2(x, hr.center().y), Align2::RIGHT_CENTER, "Size", small.clone(), pal.weak);
        ui.painter().text(pos2(hr.left() + 4.0, hr.center().y), Align2::LEFT_CENTER, "Name", small, pal.weak);
        egui::ScrollArea::vertical().id_salt(("archive", path)).auto_shrink(false).show_rows(ui, row_h, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let n = &tree.nodes[i];
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), if n.is_dir { Sense::click() } else { Sense::hover() });
                let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                if resp.hovered() {
                    p.rect_filled(r, 3.0, pal.hover);
                }
                let mut right = r.right() - 4.0;
                if packed_col {
                    if let Some(pk) = n.packed
                        && n.size > 0
                    {
                        p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, crate::archtree::saved_short(pk, n.size), font.clone(), pal.weak);
                    }
                    right -= saved_w;
                }
                p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, crate::scan::human(n.size), font.clone(), pal.text);
                right -= size_w;
                // Share of the whole archive.
                let bar = Rect::from_min_size(pos2(right - bar_w, r.center().y - 3.0), vec2(bar_w, 6.0));
                if r.width() > 260.0 {
                    p.rect_filled(bar, 3.0, pal.weak.gamma_multiply(0.15));
                    let f = (n.size as f32 / total as f32).clamp(0.0, 1.0);
                    if f > 0.0 {
                        p.rect_filled(Rect::from_min_size(bar.min, vec2((bar_w * f).max(2.0), 6.0)), 3.0, pal.accent);
                    }
                    right = bar.left() - 8.0;
                }
                let indent = r.left() + 4.0 + (n.depth.saturating_sub(1) as f32) * 14.0;
                if n.is_dir {
                    // A small triangle: pointing down when open.
                    let c = pos2(indent + 5.0, r.center().y);
                    let pts = if open.contains(&i) { vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)] } else { vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)] };
                    p.add(egui::Shape::convex_polygon(pts, pal.weak, Stroke::NONE));
                }
                let label = if n.is_dir { format!("{}/", n.name) } else { n.name.clone() };
                let name_rect = Rect::from_min_max(pos2(indent + 14.0, r.top()), pos2(right, r.bottom()));
                p.with_clip_rect(name_rect.intersect(p.clip_rect())).text(pos2(name_rect.left(), r.center().y), Align2::LEFT_CENTER, label, font.clone(), if n.is_dir { pal.strong } else { pal.text });
                if n.is_dir {
                    let files = n.files;
                    let resp = resp.on_hover_text(format!("{} {} inside", group(files), if files == 1 { "file" } else { "files" }));
                    if resp.clicked() {
                        toggle = Some(i);
                    }
                }
            }
        });
    });
    if let Some(i) = toggle
        && !open.remove(&i)
    {
        open.insert(i);
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
}

/// A 3D model: drag to turn it, double-click to put it back.
fn model_view(ui: &mut egui::Ui, path: &Path, mesh: &crate::model3d::Mesh, tex: &mut Option<egui::TextureHandle>, drawn: &mut Option<(crate::model3d::Angle, [usize; 2], usize)>, size: Vec2) {
    use crate::model3d::Angle;
    let pal = style::pal(ui);
    let angle_id = egui::Id::new(("model-angle", path));
    let mut angle: Angle = ui.data(|d| d.get_temp(angle_id)).unwrap_or_default();
    let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let turning = resp.dragged();
    if turning {
        let d = resp.drag_delta();
        angle.yaw += d.x * 0.01;
        angle.pitch = (angle.pitch + d.y * 0.01).clamp(-1.5, 1.5);
    }
    if resp.double_clicked() {
        angle = Angle::default();
    }
    ui.data_mut(|d| d.insert_temp(angle_id, angle));
    let ppp = ui.ctx().pixels_per_point();
    let px = picture_px(r.size(), ppp);
    // While it's turning, fewer triangles in big models so it keeps up.
    let step = if turning { (mesh.tris.len() / 150_000).max(1) } else { 1 };
    if *drawn != Some((angle, px, step)) || tex.is_none() {
        let rgba = mesh.draw(px[0], px[1], angle, step);
        let img = egui::ColorImage::from_rgba_unmultiplied(px, &rgba);
        match tex {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => *tex = Some(ui.ctx().load_texture(format!("model:{}", path.display()), img, egui::TextureOptions::LINEAR)),
        }
        *drawn = Some((angle, px, step));
        if step > 1 {
            ui.ctx().request_repaint(); // draw it whole once it stops
        }
    }
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, style::RADIUS, pal.well);
    if let Some(t) = tex {
        p.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    resp.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("Drag to turn it, double-click to put it back");
}

/// The size in pixels to draw a 3D picture for a view of `size` points: the view's own shape,
/// scaled down as a whole when it's bigger than `PICTURE_MAX` on either side. Clamping each
/// side alone made a wide Quick Look window's picture square, then stretched it to fit.
pub(super) fn picture_px(size: Vec2, ppp: f32) -> [usize; 2] {
    const PICTURE_MAX: f32 = 2048.0;
    let (w, h) = ((size.x * ppp).max(1.0), (size.y * ppp).max(1.0));
    let k = (PICTURE_MAX / w.max(h)).min(1.0);
    [((w * k) as usize).clamp(16, PICTURE_MAX as usize), ((h * k) as usize).clamp(16, PICTURE_MAX as usize)]
}

/// The part of a `tex`-sized picture that fills a `rect`-sized space at the picture's own
/// shape, trimming the sides or the top and bottom equally.
pub(super) fn cover_uv(tex: [usize; 2], rect: Vec2) -> Rect {
    let (ta, ra) = (tex[0].max(1) as f32 / tex[1].max(1) as f32, rect.x.max(1.0) / rect.y.max(1.0));
    let (u, v) = if ta > ra { (ra / ta, 1.0) } else { (1.0, ta / ra) };
    Rect::from_center_size(pos2(0.5, 0.5), vec2(u, v))
}

/// What the splat preview's texture shows, and the picture it's waiting for from the GPU.
#[derive(Default)]
pub struct SplatDrawn {
    /// The view and size in the texture, and whether it's the real splatting.
    shown: Option<(crate::splat::View, [usize; 2], bool)>,
    /// The GPU wish being waited for: its id, view and size.
    pending: Option<(u64, crate::splat::View, [usize; 2])>,
    /// Recent wishes, newest last. While the scene is being turned a new one is made every
    /// frame, so a finished picture is usually for one a frame or two old: it's shown all the
    /// same (it's the newest there is), or turning would show nothing until the drag stopped.
    asked: VecDeque<(u64, crate::splat::View, [usize; 2])>,
    /// Time the last GPU picture took, and the splats in it.
    gpu: Option<(f32, usize)>,
    /// The false colours of the look on show, made when it was picked.
    paint: Option<(crate::splat::inspect::Look, crate::splat::gpu::Paint)>,
}

impl SplatDrawn {
    /// Draws again from scratch, for a new moment or frame of a scene that changes; the old
    /// picture stays up until the new one comes.
    pub(super) fn restart(&mut self) {
        // No size matches, so it's drawn again; the picture on show stays labelled as it is.
        self.shown = self.shown.map(|(v, _, real)| (v, [0, 0], real));
        self.pending = None;
        self.asked.clear();
        self.paint = None;
    }

    /// Whether the picture on show is of the scene as it is now (not waiting for one).
    pub(super) fn caught_up(&self) -> bool {
        self.shown.is_some_and(|(_, s, _)| s != [0, 0]) && self.pending.is_none()
    }
}

/// A splat scene or point cloud: drag to turn, right-drag (or shift-drag) to move, scroll to
/// zoom, double-click to put it back. Splats are drawn for real on the graphics chip; until
/// the first picture comes, or where the chip can't, their centres are drawn as points.
fn splat_view(ui: &mut egui::Ui, path: &Path, scene: &Arc<crate::splat::Scene>, tex: &mut Option<egui::TextureHandle>, drawn: &mut SplatDrawn, size: Vec2) {
    use crate::splat::{SceneKind, View, gpu};
    let pal = style::pal(ui);
    let view_id = egui::Id::new(("splat-view", path));
    let mut view: View = ui.data(|d| d.get_temp(view_id)).unwrap_or_default();
    let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let ppp = ui.ctx().pixels_per_point();
    let px = picture_px(r.size(), ppp);
    let busy = steer_splat_view(ui, &resp, r, &mut view);
    let bounds_id = egui::Id::new(("splat-bounds", path));
    let mut show_bounds: bool = ui.data(|d| d.get_temp(bounds_id)).unwrap_or(false);
    ui.data_mut(|d| d.insert_temp(view_id, view));
    // A false-colour look's colours, made once when it's picked.
    if !view.look.recolours() {
        drawn.paint = None;
    } else if drawn.paint.as_ref().is_none_or(|(l, _)| *l != view.look) {
        drawn.paint = crate::splat::inspect::paint(scene, &scene.analysis, view.look).map(|p| (view.look, Arc::new(p)));
    }
    let paint = drawn.paint.as_ref().map(|(_, p)| p.clone());
    let set = |tex: &mut Option<egui::TextureHandle>, img: egui::ColorImage| match tex {
        Some(t) => t.set(img, egui::TextureOptions::LINEAR),
        None => *tex = Some(ui.ctx().load_texture(format!("splat:{}", path.display()), img, egui::TextureOptions::LINEAR)),
    };
    let gpu_ok = !matches!(gpu::status(), gpu::Status::Unavailable(_)) && scene.kind != SceneKind::PointCloud;
    // The same scene can be on screen twice (Quick Look over the preview pane), sharing one
    // picture. Only the bigger view draws; the other shows its picture stretched, so the two
    // don't take turns asking for their own size for ever.
    // Quick Look in a window of its own is a separate viewport with its own pass count, drawn
    // inside the main window's pass: both views go by the main window's count, or each takes
    // the other's claim for an old one and they both draw, fighting over the picture.
    let claim_id = egui::Id::new(("splat-claim", path));
    let pass = ui.ctx().cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let claim: Option<(u64, usize)> = ui.data(|d| d.get_temp(claim_id));
    let follower = claim.is_some_and(|(p, area)| p + 1 >= pass && area > px[0] * px[1]);
    if !follower {
        ui.data_mut(|d| d.insert_temp(claim_id, (pass, px[0] * px[1])));
    }
    // A finished GPU picture.
    if gpu_ok && !follower {
        if let Some(pic) = gpu::take() {
            if let Some(&(_, v, s)) = drawn.asked.iter().find(|(id, _, _)| *id == pic.id) {
                set(tex, egui::ColorImage::from_rgba_premultiplied(pic.size, &pic.rgba));
                drawn.shown = Some((v, s, true));
                drawn.gpu = Some((pic.ms, pic.drawn));
                drawn.asked.retain(|(id, _, _)| *id > pic.id);
                if drawn.pending.is_some_and(|(id, _, _)| id <= pic.id) {
                    drawn.pending = None;
                }
            }
        }
    }
    // While it's moving, pictures at half size: a quarter of the pixels to draw, copy back
    // and upload, so it keeps up; the full size follows when it stops.
    let gpu_px = if busy && gpu_ok { [(px[0] / 2).max(16), (px[1] / 2).max(16)] } else { px };
    let want = (view, gpu_px);
    if !follower && (drawn.shown.map(|(v, s, _)| (v, s)) != Some(want) || tex.is_none()) {
        if gpu_ok {
            if drawn.pending.map(|(_, v, s)| (v, s)) != Some(want) {
                let id = gpu::want(scene.clone(), paint.clone(), view, [gpu_px[0] as u32, gpu_px[1] as u32], Some(ui.ctx().clone()));
                drawn.pending = Some((id, view, gpu_px));
                drawn.asked.push_back((id, view, gpu_px));
                while drawn.asked.len() > 32 {
                    drawn.asked.pop_front();
                }
            }
            // Something to look at until the first picture comes.
            if tex.is_none() {
                set(tex, egui::ColorImage::from_rgba_unmultiplied(px, &scene.draw_painted(px[0], px[1], &view, (scene.len() / 300_000).max(1), paint.as_deref().map(|p| p.as_slice()))));
                drawn.shown = Some((view, px, false));
            }
        } else {
            // While it's moving, a sample of big scenes so it keeps up.
            let step = if busy { (scene.len() / 150_000).max(1) } else { 1 };
            set(tex, egui::ColorImage::from_rgba_unmultiplied(px, &scene.draw_painted(px[0], px[1], &view, step, paint.as_deref().map(|p| p.as_slice()))));
            drawn.shown = Some((view, px, false));
            drawn.pending = None;
            if step > 1 {
                drawn.shown = None; // draw it whole once it stops
                ui.ctx().request_repaint();
            }
        }
    }
    if drawn.pending.is_some() {
        // Look again now and then, in case the graphics chip has stopped answering.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    p.rect_filled(r, style::RADIUS, pal.well);
    if let Some(t) = tex {
        // Another view's picture (or one from before a resize) can be a different shape:
        // show its middle at the right shape rather than stretching it.
        p.image(t.id(), r, cover_uv(t.size(), r.size()), Color32::WHITE);
    }
    let real = drawn.shown.is_some_and(|s| s.2);
    let what = if scene.kind == SceneKind::PointCloud {
        "Points".to_string()
    } else if real {
        match (gpu::status(), drawn.gpu) {
            (gpu::Status::Ready(name), Some((ms, n))) if n < scene.len() => format!("{name} · {ms:.0} ms · {} of the splats, to fit graphics memory", crate::splat::facts::group(n)),
            (gpu::Status::Ready(name), Some((ms, _))) => format!("{name} · {ms:.0} ms"),
            _ => "Splats".to_string(),
        }
    } else if let gpu::Status::Unavailable(why) = gpu::status() {
        format!("Splat centres, drawn as points: {why}")
    } else {
        "Splat centres, drawn as points (the graphics chip is starting)".to_string()
    };
    // On a dark strip, so it reads over a busy scene.
    let galley = p.layout_no_wrap(what, FontId::proportional(11.0), Color32::from_gray(220));
    let at = r.left_bottom() + vec2(8.0, -6.0 - galley.size().y);
    p.rect_filled(Rect::from_min_size(at - vec2(4.0, 2.0), galley.size() + vec2(8.0, 4.0)), 3.0, Color32::from_black_alpha(150));
    p.galley(at, galley, Color32::from_gray(220));
    let on_button = ui.rect_contains_pointer(save_button_rect(r));
    let resp = resp.on_hover_cursor(egui::CursorIcon::Grab);
    let resp = if on_button { resp } else { resp.on_hover_text("Drag to turn it, right-drag or shift-drag to move it, scroll to zoom, double-click to put it back") };
    if show_bounds {
        draw_bounds(&p, scene, &view, r);
    }
    splat_legend(&p, scene, view.look, r);
    // The tools along the top (look, bounds, field of view), when there's room; a change
    // shows from the next frame.
    if r.height() >= 150.0 && r.width() >= 300.0 && scene.kind != SceneKind::PointCloud {
        let mut v = view;
        splat_tools(ui, r, &mut v, &mut show_bounds, resp.hovered() || resp.dragged());
        ui.data_mut(|d| d.insert_temp(bounds_id, show_bounds));
        if v != view {
            ui.data_mut(|d| d.insert_temp(view_id, v));
            ui.ctx().request_repaint();
        }
    }
    save_view_button(ui, path, scene, paint, view, r, px, resp.hovered());
}

/// Drag to turn, right-drag (or shift-drag) to move, scroll or pinch to zoom, W A S D Q E to
/// move about while the pointer is over it, double-click to put it back. Whether it's moving.
pub(super) fn steer_splat_view(ui: &mut egui::Ui, resp: &egui::Response, r: Rect, view: &mut crate::splat::View) -> bool {
    use crate::splat::View;
    let shift = ui.input(|i| i.modifiers.shift);
    let moving = resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) || (shift && resp.dragged_by(egui::PointerButton::Primary));
    let turning = !moving && resp.dragged_by(egui::PointerButton::Primary);
    let d = resp.drag_delta();
    if turning {
        view.yaw += d.x * 0.01;
        view.pitch = (view.pitch + d.y * 0.01).clamp(-1.5, 1.5);
    } else if moving {
        let k = view.pan_per_pixel(r.height());
        view.pan[0] -= d.x * k;
        view.pan[1] += d.y * k;
    }
    if resp.hovered() {
        // Take the scroll for zooming, so the pane around it doesn't scroll as well.
        let (scroll, pinch) = ui.input_mut(|i| {
            let s = i.smooth_scroll_delta.y;
            i.smooth_scroll_delta = Vec2::ZERO;
            (s, i.zoom_delta())
        });
        if scroll != 0.0 || pinch != 1.0 {
            view.zoom = (view.zoom * (-scroll * 0.002).exp() / pinch).clamp(0.02, 20.0);
        }
    }
    // W A S D to move about (and Q and E down and up) while the pointer is over it.
    let mut keys_moving = false;
    if resp.hovered() && !ui.ctx().egui_wants_keyboard_input() {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let held = |k: egui::Key| ui.input(|i| i.key_down(k) && i.modifiers.is_none());
        let (fwd, side, up) = (held(egui::Key::W) as i8 - held(egui::Key::S) as i8, held(egui::Key::D) as i8 - held(egui::Key::A) as i8, held(egui::Key::E) as i8 - held(egui::Key::Q) as i8);
        if fwd != 0 || side != 0 || up != 0 {
            keys_moving = true;
            view.zoom = (view.zoom * (-(fwd as f32) * dt * 0.8).exp()).clamp(0.02, 20.0);
            view.pan[0] += side as f32 * dt * 0.6 * view.zoom;
            view.pan[1] += up as f32 * dt * 0.6 * view.zoom;
            ui.ctx().request_repaint();
        }
    }
    if resp.double_clicked() {
        // Back to the start, keeping the look and field of view.
        *view = View { look: view.look, fov: view.fov, ..View::default() };
    }
    turning || moving || keys_moving
}

/// The look picker, bounds switch and field of view along the top of a splat view: faint
/// until the pointer comes over the view, and always shown while a look other than the
/// scene's own is on.
fn splat_tools(ui: &mut egui::Ui, r: Rect, view: &mut crate::splat::View, bounds: &mut bool, hovered: bool) {
    use crate::splat::inspect::Look;
    let bar = Rect::from_min_size(r.min + vec2(8.0, 8.0), vec2((r.width() - 60.0).min(430.0), 26.0));
    // The pointer anywhere over the view (or over the look list, which hangs below the bar
    // and is on a layer of its own).
    let pointer_in = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| r.contains(p));
    let near = hovered || pointer_in || ui.ctx().any_popup_open();
    if !near && view.look == Look::Splats && !*bounds {
        return;
    }
    ui.painter().rect_filled(bar.expand(2.0), 6.0, Color32::from_black_alpha(if near { 175 } else { 110 }));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(6.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    // Dark controls on the dark bar, whatever the app's theme: in the light theme the boxes
    // would be light, and light text on them unreadable.
    child.set_visuals(egui::Visuals::dark());
    egui::ComboBox::from_id_salt(("splat-look", r.min.x as i32, r.min.y as i32))
        .selected_text(view.look.name())
        .width(92.0)
        .show_ui(&mut child, |ui| {
            for l in Look::ALL {
                ui.selectable_value(&mut view.look, l, l.name()).on_hover_text(l.about());
            }
        })
        .response
        .on_hover_text(view.look.about());
    child.checkbox(bounds, "Bounds").on_hover_text("The box round the scene's main body (the middle 80% of its splats on each axis)");
    child.label("FOV");
    child
        .add(egui::Slider::new(&mut view.fov, crate::splat::FOV_RANGE).suffix("°").show_value(true).max_decimals(0))
        .on_hover_text("Field of view: the camera moves in or out as it changes, so only the perspective changes");
}

/// The main body's box, as lines over the picture.
fn draw_bounds(p: &egui::Painter, scene: &crate::splat::Scene, view: &crate::splat::View, r: Rect) {
    if scene.pos.is_empty() {
        return;
    }
    let (lo, hi) = crate::splat::facts::bounds(scene);
    let proj = scene.projector(view, r.width(), r.height());
    let corner = |i: usize| [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }];
    let stroke = egui::Stroke::new(1.5, Color32::from_rgb(120, 220, 255));
    for a in 0..8usize {
        for bit in [1, 2, 4] {
            let b = a | bit;
            if b == a {
                continue;
            }
            // Along the edge in steps, so an edge passing behind the camera is cut, not wrapped.
            let pts: Vec<egui::Pos2> = (0..=16)
                .filter_map(|k| {
                    let t = k as f32 / 16.0;
                    let (pa, pb) = (corner(a), corner(b));
                    proj([pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t, pa[2] + (pb[2] - pa[2]) * t]).map(|q| r.min + vec2(q[0], q[1]))
                })
                .collect();
            if pts.len() >= 2 {
                p.add(egui::Shape::line(pts, stroke));
            }
        }
    }
}

/// What a false-colour look's colours mean, or what the Problems look found, in the bottom
/// right corner.
fn splat_legend(p: &egui::Painter, scene: &crate::splat::Scene, look: crate::splat::inspect::Look, r: Rect) {
    use crate::splat::inspect::{self, Look};
    let font = FontId::proportional(11.0);
    let ink = Color32::from_gray(225);
    if let Some((lo, hi)) = look.scale_ends() {
        let w = 140.0;
        let bar = Rect::from_min_size(pos2(r.right() - w - 14.0, r.bottom() - 34.0), vec2(w, 8.0));
        p.rect_filled(bar.expand2(vec2(8.0, 20.0)).translate(vec2(0.0, 6.0)), 4.0, Color32::from_black_alpha(160));
        let steps = 28;
        for k in 0..steps {
            let c = inspect::ramp(k as f32 / (steps - 1) as f32);
            let x0 = bar.left() + bar.width() * k as f32 / steps as f32;
            p.rect_filled(Rect::from_min_max(pos2(x0, bar.top()), pos2(x0 + bar.width() / steps as f32 + 0.5, bar.bottom())), 0.0, Color32::from_rgb(c[0], c[1], c[2]));
        }
        p.text(pos2(bar.left(), bar.bottom() + 3.0), Align2::LEFT_TOP, lo, font.clone(), ink);
        p.text(pos2(bar.right(), bar.bottom() + 3.0), Align2::RIGHT_TOP, hi, font, ink);
    } else if look == Look::Problems {
        let a = &scene.analysis;
        let rows: Vec<(String, [u8; 3])> = inspect::PROBLEMS.iter().map(|(bit, rgb, name)| (format!("{name}: {}", crate::splat::facts::group(inspect::count(a, *bit))), *rgb)).collect();
        let h = rows.len() as f32 * 16.0 + 8.0;
        let bx = Rect::from_min_size(pos2(r.right() - 190.0, r.bottom() - h - 8.0), vec2(182.0, h));
        p.rect_filled(bx, 4.0, Color32::from_black_alpha(170));
        for (i, (text, c)) in rows.into_iter().enumerate() {
            let y = bx.top() + 12.0 + i as f32 * 16.0;
            p.circle_filled(pos2(bx.left() + 12.0, y), 4.5, Color32::from_rgb(c[0], c[1], c[2]));
            p.text(pos2(bx.left() + 22.0, y), Align2::LEFT_CENTER, text, font.clone(), ink);
        }
    }
}

/// Where a saved picture of a splat view is up to: the picker's answer, then the drawing.
#[derive(Clone)]
struct SavingView {
    picked: crate::asking::Mailbox,
    view: crate::splat::View,
    px: [usize; 2],
    /// What happened, once the picture has been drawn and written.
    said: Arc<std::sync::Mutex<Option<(String, std::time::Instant)>>>,
    started: bool,
}

fn save_button_rect(r: Rect) -> Rect {
    Rect::from_min_size(pos2(r.right() - 34.0, r.top() + 8.0), vec2(26.0, 26.0))
}

/// The biggest side of a saved picture of a splat view.
const SAVED_VIEW_MAX: f32 = 3840.0;

/// A "Save picture" button in the top right corner of a splat view: the view as it is, drawn
/// again at up to twice its size (up to 4K) and saved as a PNG where the person picks.
fn save_view_button(ui: &mut egui::Ui, path: &Path, scene: &Arc<crate::splat::Scene>, paint: Option<crate::splat::gpu::Paint>, view: crate::splat::View, r: Rect, px: [usize; 2], hovered: bool) {
    let id = egui::Id::new(("splat-save", path));
    let mut st: Option<SavingView> = ui.data(|d| d.get_temp(id));
    let said = st.as_ref().and_then(|s| s.said.lock().unwrap().clone());
    let fresh_said = said.as_ref().filter(|(_, t)| t.elapsed().as_secs() < 6);
    let busy = st.as_ref().is_some_and(|s| s.started && s.said.lock().unwrap().is_none());
    let button = save_button_rect(r);
    let over = ui.rect_contains_pointer(button);
    if hovered || over || busy || fresh_said.is_some() {
        let p = ui.painter();
        p.rect_filled(button, 6.0, Color32::from_black_alpha(if over { 200 } else { 140 }));
        p.text(button.center(), Align2::CENTER_CENTER, if busy { "…" } else { "📷" }, FontId::proportional(14.0), Color32::from_gray(230));
        let b = ui.interact(button, id.with("button"), Sense::click()).on_hover_text("Save this view as a picture (PNG, up to 4K)");
        if b.clicked() && !busy {
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Scene".into());
            let mut d = crate::asking::Dialog::new().set_file_name(format!("{stem} view.png")).add_filter("PNG picture", &["png"]);
            if let Some(dir) = path.parent() {
                d = d.set_directory(dir);
            }
            st = Some(SavingView { picked: crate::asking::ask_into(d, crate::asking::Pick::Save, ui.ctx()), view, px, said: Default::default(), started: false });
        }
    }
    if let Some(s) = st.as_mut().filter(|s| !s.started) {
        let picked = s.picked.lock().unwrap().take();
        if let Some(dest) = picked {
            s.started = true;
            let (scene, view, said, ctx, paint) = (scene.clone(), s.view, s.said.clone(), ui.ctx().clone(), paint.clone());
            let k = (SAVED_VIEW_MAX / s.px[0].max(s.px[1]) as f32).min(2.0);
            let size = [(s.px[0] as f32 * k) as usize, (s.px[1] as f32 * k) as usize];
            std::thread::spawn(move || {
                let msg = match save_view(&scene, paint, view, size, &dest) {
                    Ok(()) => format!("Saved {}", dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                    Err(e) => format!("Couldn't save the picture: {e}"),
                };
                *said.lock().unwrap() = Some((msg, std::time::Instant::now()));
                ctx.request_repaint();
            });
        }
    }
    if let Some((msg, _)) = fresh_said {
        let p = ui.painter();
        let galley = p.layout_no_wrap(msg.clone(), FontId::proportional(11.0), Color32::from_gray(230));
        let at = pos2(button.left() - 8.0 - galley.size().x, button.center().y - galley.size().y / 2.0);
        p.rect_filled(Rect::from_min_size(at - vec2(5.0, 3.0), galley.size() + vec2(10.0, 6.0)), 4.0, Color32::from_black_alpha(170));
        p.galley(at, galley, Color32::from_gray(230));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    if busy || st.as_ref().is_some_and(|s| !s.started) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    if let Some(s) = st {
        ui.data_mut(|d| d.insert_temp(id, s));
    }
}

/// Draw a splat view at `size` (on the graphics chip, or as points where it can't be used) and
/// write it as a PNG.
pub(super) fn save_view(scene: &Arc<crate::splat::Scene>, paint: Option<crate::splat::gpu::Paint>, view: crate::splat::View, size: [usize; 2], dest: &Path) -> Result<(), String> {
    use crate::splat::{SceneKind, gpu};
    let gpu_pic = if scene.kind == SceneKind::Splat { gpu::picture_now(scene.clone(), paint.clone(), view, [size[0] as u32, size[1] as u32], std::time::Duration::from_secs(60)) } else { None };
    let (w, h, rgba) = match gpu_pic {
        Some(p) => {
            // Premultiplied to straight alpha.
            let mut rgba = p.rgba;
            for c in rgba.chunks_exact_mut(4) {
                if c[3] > 0 && c[3] < 255 {
                    for k in 0..3 {
                        c[k] = ((c[k] as u32 * 255 + c[3] as u32 / 2) / c[3] as u32).min(255) as u8;
                    }
                }
            }
            (p.size[0], p.size[1], rgba)
        }
        None => (size[0], size[1], scene.draw_painted(size[0], size[1], &view, 1, paint.as_deref().map(|p| p.as_slice()))),
    };
    let img = image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or("the picture came back the wrong size")?;
    img.save_with_format(dest, image::ImageFormat::Png).map_err(|e| e.to_string())
}

/// Text laid out in its syntax colours; what the spans don't cover is in `plain`.
fn coloured_job(text: &str, spans: &[crate::highlight::Span], plain: Color32) -> egui::text::LayoutJob {
    let font = FontId::monospace(12.0);
    let mut job = egui::text::LayoutJob::default();
    let fmt = |color: Color32, italics: bool| egui::TextFormat { font_id: font.clone(), color, italics, ..Default::default() };
    let mut at = 0;
    for s in spans {
        if s.start >= text.len() || !text.is_char_boundary(s.start) || !text.is_char_boundary(s.end.min(text.len())) {
            break;
        }
        let end = s.end.min(text.len());
        job.append(&text[s.start..end], 0.0, fmt(Color32::from_rgb(s.rgb[0], s.rgb[1], s.rgb[2]), s.italic));
        at = end;
    }
    if at < text.len() {
        job.append(&text[at..], 0.0, fmt(plain, false));
    }
    job
}

/// Every page of a PDF in a column to scroll through. Pages are drawn on worker threads as they
/// come into view, at the width shown, and let go of again once well out of view.
fn pdf_view(ui: &mut egui::Ui, path: &Path, shown: &Arc<PdfShown>, size: Vec2) {
    const GAP: f32 = 10.0;
    let pal = style::pal(ui);
    let ppp = ui.ctx().pixels_per_point();
    let n = shown.doc.sizes.len();
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        let width = ui.available_width() - 4.0;
        let heights: Vec<f32> = shown.doc.sizes.iter().map(|[w, h]| width * h / w).collect();
        let total = heights.iter().sum::<f32>() + GAP * n.saturating_sub(1) as f32;
        let mut scroll = egui::ScrollArea::vertical().id_salt(("look-pdf", path)).auto_shrink(false);
        // A page asked for from the map: scrolled to, its top at the top.
        if let Some(p) = take_goto(ui.ctx(), path) {
            let y: f32 = heights.iter().take(p.min(n)).map(|h| h + GAP).sum();
            scroll = scroll.vertical_scroll_offset(y);
        }
        let out = scroll.show_viewport(ui, |ui, view| {
            let (r, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
            let want = ((width * ppp).round() as u32).clamp(64, 2400);
            let near = view.expand2(vec2(0.0, view.height()));
            let keep = view.expand2(vec2(0.0, view.height() * 3.0));
            let mut pages = shown.pages.lock().unwrap();
            let mut started = 0;
            let mut current = 0;
            let mut y = 0.0;
            for (i, h) in heights.iter().enumerate() {
                let local = Rect::from_min_size(pos2(0.0, y), vec2(width, *h));
                let pr = Rect::from_min_size(r.min + vec2(0.0, y), vec2(width, *h));
                y += h + GAP;
                // The page the middle of the view is on.
                if local.min.y <= view.center().y || i == 0 {
                    current = i;
                }
                if !local.intersects(keep) {
                    if matches!(pages.get(&i), Some(PageSlot::Ready { .. } | PageSlot::Failed)) {
                        pages.remove(&i);
                    }
                    continue;
                }
                // Drawn again when the pane has grown or shrunk a lot since.
                let stale = match pages.get(&i) {
                    None => true,
                    Some(PageSlot::Ready { width: w, again: false, .. }) => (*w as f32 - want as f32).abs() > want as f32 * 0.3,
                    _ => false,
                };
                if stale && local.intersects(near) && started < 4 {
                    started += 1;
                    match pages.get_mut(&i) {
                        Some(PageSlot::Ready { again, .. }) => *again = true,
                        _ => {
                            pages.insert(i, PageSlot::Drawing);
                        }
                    }
                    let s = shown.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let slot = match s.doc.page(i, want) {
                            Ok((w, h, rgba)) => PageSlot::Ready { width: want, pixels: Some(egui::ColorImage::from_rgba_premultiplied([w, h], &rgba)), tex: None, again: false },
                            Err(_) => PageSlot::Failed,
                        };
                        s.pages.lock().unwrap().insert(i, slot);
                        ctx.request_repaint();
                    });
                }
                if !local.intersects(view) {
                    continue;
                }
                let p = ui.painter();
                p.rect_filled(pr, 0.0, Color32::WHITE);
                match pages.get_mut(&i) {
                    Some(PageSlot::Ready { pixels, tex, .. }) => {
                        if let Some(px) = pixels.take() {
                            *tex = Some(ui.ctx().load_texture(format!("pdf:{}:{i}", path.display()), px, egui::TextureOptions::LINEAR));
                        }
                        if let Some(t) = tex {
                            p.image(t.id(), pr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                    }
                    Some(PageSlot::Failed) => {
                        p.text(pr.center(), egui::Align2::CENTER_CENTER, "This page couldn't be drawn", FontId::proportional(12.0), Color32::GRAY);
                    }
                    _ => {
                        ui.put(Rect::from_center_size(pr.center(), vec2(20.0, 20.0)), egui::Spinner::new().color(Color32::GRAY));
                    }
                }
            }
            current
        });
        set_pane_page(ui.ctx(), path, out.inner);
        // Which page is in the middle of the view, over the bottom left corner.
        let label = format!("Page {} of {}", out.inner + 1, group(n as u64));
        let g = ui.painter().layout_no_wrap(label, FontId::proportional(11.0), Color32::WHITE);
        let r = out.inner_rect;
        let lr = Rect::from_min_size(r.left_bottom() + vec2(6.0, -g.size().y - 10.0), g.size() + vec2(10.0, 4.0));
        ui.painter().rect_filled(lr, 3.0, Color32::from_black_alpha(150));
        ui.painter().galley(lr.min + vec2(5.0, 2.0), g, Color32::WHITE);
    });
}

const SHOW_ID: &str = "filescape-show-file";

/// A file a preview's link asked to be shown in Files, once.
pub(super) fn take_show(ctx: &egui::Context) -> Option<PathBuf> {
    ctx.data_mut(|d| d.remove_temp::<PathBuf>(egui::Id::new(SHOW_ID))).filter(|p| !p.as_os_str().is_empty())
}

/// Blocks drawn with the Help Centre's renderer. Web links open in the browser; links to other
/// files or headings do nothing, and pictures aren't fetched.
fn doc_blocks(ui: &mut egui::Ui, blocks: &[crate::help::doc::Block]) {
    use crate::help::{doc, render};
    static NO_DOCS: std::sync::OnceLock<doc::Docs> = std::sync::OnceLock::new();
    let mut images = HashMap::new();
    let mut out = render::Out {
        look: render::Look::default(),
        page: "",
        docs: NO_DOCS.get_or_init(|| doc::Docs::from_sources(&[])),
        images: &mut images,
        nav: None,
        request: None,
        anchors: Vec::new(),
    };
    render::blocks(ui, &mut out, blocks);
    // A file a project uses: shown in Files by the app (see `take_show`).
    if let Some(render::Nav::Url(u)) = &out.nav
        && let Some(p) = crate::projrefs::shown_path(u)
    {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(SHOW_ID), p));
        out.nav = None;
    }
    if let Some(render::Nav::Url(u)) = out.nav.take()
        && (u.contains("://") || u.starts_with("mailto:"))
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(u));
    }
}

/// A Word, PowerPoint or OpenDocument file: formatted, or the picture saved with it when its
/// words can't be read.
fn load_doc(path: &Path) -> Content {
    // A compiled shader: what its header says. Never run.
    if path.file_name().is_some_and(|n| crate::shader::compiled_name(&n.to_string_lossy())) {
        return match crate::shader::read_file(path, None) {
            Some(info) => Content::Doc { blocks: Arc::new(crate::help::doc::parse(&info.markdown())), facts: Vec::new() },
            None => Content::Binary,
        };
    }
    if path.file_name().is_some_and(|n| crate::daw::is_project(&n.to_string_lossy())) {
        // Logic saves a picture of the project's window: shown with the project's details.
        if path.file_name().is_some_and(|n| crate::daw::is_logic(&n.to_string_lossy()))
            && let Some(img) = crate::daw::logic_window(path)
        {
            return match crate::daw::read(path) {
                Ok((_, facts)) => Content::Image {
                    look: None,
                    size: [img.width(), img.height()],
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())),
                    tex: None,
                    info: "Logic's picture of the project window, saved with the project".into(),
                    poster: true,
                    source: None,
                    facts,
                },
                Err(e) => Content::Error(e),
            };
        }
        return match crate::daw::read(path) {
            Ok((blocks, facts)) => Content::Doc { blocks: Arc::new(blocks), facts },
            Err(e) => Content::Error(e),
        };
    }
    if path.file_name().is_some_and(|n| crate::mailview::kind_of(&n.to_string_lossy()).is_some()) {
        return match crate::mailview::read(path) {
            Ok(m) => Content::Doc { blocks: Arc::new(m.blocks), facts: m.facts },
            Err(e) => Content::Error(e),
        };
    }
    if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("epub")) {
        return match crate::epub::read(path) {
            Ok(b) => Content::Doc { blocks: Arc::new(b.blocks), facts: b.facts },
            Err(e) => Content::Error(e),
        };
    }
    let Some(kind) = path.file_name().and_then(|n| crate::officedoc::kind_of(&n.to_string_lossy())) else {
        return Content::Binary;
    };
    match crate::officedoc::read(path, kind) {
        Ok(b) => Content::Doc { blocks: Arc::new(b), facts: Vec::new() },
        Err(e) => match crate::officedoc::saved_thumbnail(path) {
            Some(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                Content::Image {
                    look: None,
                    pixels: Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba)),
                    tex: None,
                    size: [w, h],
                    info: "The picture saved with it".into(),
                    poster: true,
                    source: None,
                    facts: Vec::new(),
                }
            }
            None => Content::Error(e),
        },
    }
}

fn markdown_view(ui: &mut egui::Ui, path: &Path, text: &str, truncated: bool, size: Vec2) {
    use crate::help::doc;
    let pal = style::pal(ui);
    let raw_id = egui::Id::new("preview-markdown-raw");
    let mut raw = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(raw_id));
    egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_min_size(size - vec2(16.0, 16.0));
        ui.set_max_size(size - vec2(16.0, 16.0));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut raw, false, "Formatted");
            ui.selectable_value(&mut raw, true, "Raw");
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt(("look-md", path, raw)).auto_shrink(false).show(ui, |ui| {
            if raw {
                ui.add(egui::Label::new(egui::RichText::new(text).monospace().size(12.0)).wrap());
            } else {
                // Parsed once per file shown, not every frame.
                let key = egui::Id::new(("preview-markdown", path, text.len()));
                let blocks = ui.data(|d| d.get_temp::<Arc<Vec<doc::Block>>>(key)).unwrap_or_else(|| {
                    let b = Arc::new(doc::parse(text));
                    ui.data_mut(|d| d.insert_temp(key, b.clone()));
                    b
                });
                ui.set_max_width(ui.available_width());
                doc_blocks(ui, &blocks);
            }
            if truncated {
                ui.weak("… (only the first 256 KB is shown)");
            }
        });
    });
    ui.data_mut(|d| d.insert_persisted(raw_id, raw));
}

/// Bars in the waveform shown in the preview.
const WAVE_BARS: usize = 320;

/// A sound or a video: Space and K play and pause it in Quick Look.
fn is_media(name: &str) -> bool {
    matches!(kind_of(name), Kind::Media(crate::media::Media::Audio | crate::media::Media::Video))
}

impl App {
    /// Quick Look's own keys, besides stepping: Escape closes; Space plays or pauses a sound or
    /// video (Media-aware) or closes; K plays or pauses; Shift+← / → seek five seconds. True
    /// when Quick Look should close.
    pub(super) fn look_keys(&mut self, ctx: &egui::Context, path: &Path) -> bool {
        use egui::{Key, Modifiers as M};
        let media = path.file_name().is_some_and(|n| is_media(&n.to_string_lossy()));
        let aware = self.settings.space_mode == crate::settings::SpaceMode::MediaAware;
        let (esc, space, k, back, fwd) = ctx.input_mut(|i| {
            (
                i.consume_key(M::NONE, Key::Escape),
                i.consume_key(M::NONE, Key::Space),
                media && i.consume_key(M::NONE, Key::K),
                media && i.consume_key(M::SHIFT, Key::ArrowLeft),
                media && i.consume_key(M::SHIFT, Key::ArrowRight),
            )
        });
        if back || fwd {
            self.seek_media(path, if fwd { 5.0 } else { -5.0 });
        }
        if k || (space && media && aware) {
            self.toggle_media(path);
            return esc;
        }
        esc || space
    }
}

/// Room kept under Quick Look's preview for the keyboard hints.
const HINTS_H: f32 = 30.0;

/// Quick Look's keyboard hints, along its bottom: the keys that do something for this file.
fn look_hints(ui: &mut egui::Ui, r: Rect, e: &Entry, space: crate::settings::SpaceMode) {
    let pal = style::pal(ui);
    let media = is_media(&e.name);
    let mut hints: Vec<(Vec<&str>, &str)> = Vec::new();
    if media {
        hints.push((vec![if space == crate::settings::SpaceMode::MediaAware { "Space" } else { "K" }], "Play / pause"));
    }
    hints.push((vec!["←", "→"], "Browse"));
    if media {
        hints.push((vec!["Shift", "←", "→"], "Seek"));
    } else {
        hints.push((vec!["Home", "End"], "First / last"));
    }
    hints.push((vec!["Esc"], "Close"));
    let font = egui::FontId::proportional(11.5);
    // Lay the row out first, to centre it: (x, key cap width or None for a label, text).
    let mut parts: Vec<(f32, Option<f32>, std::sync::Arc<egui::Galley>)> = Vec::new();
    let mut w = 0.0;
    for (n, (keys, what)) in hints.iter().enumerate() {
        if n > 0 {
            w += 14.0;
        }
        for k in keys {
            let g = ui.painter().layout_no_wrap(k.to_string(), font.clone(), pal.text);
            let cw = (g.size().x + 10.0).max(20.0);
            parts.push((w, Some(cw), g));
            w += cw + 3.0;
        }
        let g = ui.painter().layout_no_wrap(what.to_string(), font.clone(), pal.weak);
        let gw = g.size().x;
        parts.push((w + 2.0, None, g));
        w += gw + 2.0;
    }
    let x0 = r.center().x - w / 2.0;
    let y = r.center().y + 2.0;
    let p = ui.painter().with_clip_rect(r);
    for (x, cap, g) in parts {
        match cap {
            None => p.galley(pos2(x0 + x, y - g.size().y / 2.0), g, pal.weak),
            Some(cw) => {
                let k = Rect::from_min_size(pos2(x0 + x, y - 9.0), vec2(cw, 18.0));
                p.rect(k, 4.0, pal.well, egui::Stroke::new(1.0, pal.weak.gamma_multiply(0.35)), egui::StrokeKind::Inside);
                // Arrows are drawn: not every font has them.
                match g.text() {
                    "←" => crate::kit::icons::paint(&p, Rect::from_center_size(k.center(), vec2(11.0, 11.0)), crate::kit::Icon::ArrowLeft, pal.text),
                    "→" => crate::kit::icons::paint(&p, Rect::from_center_size(k.center(), vec2(11.0, 11.0)), crate::kit::Icon::ArrowRight, pal.text),
                    _ => p.galley(k.center() - g.size() / 2.0, g, pal.text),
                }
            }
        }
    }
}

/// "12.4 MB · PNG image · 3 Nov 2026"
pub(super) fn facts_line(e: &Entry) -> String {
    let mut s = browser::entry_kind(e);
    if !e.is_dir {
        s = format!("{} · {s}", crate::scan::human(e.size));
        if e.flags & crate::scan::store::ONLINE_ONLY != 0 {
            s.push_str(" · online only");
        } else if e.flags & crate::scan::store::PARTIAL != 0 {
            s.push_str(" · partly downloaded");
        }
    }
    if e.modified > 0 {
        s.push_str(&format!(" · {}", fmt_time(e.modified)));
    }
    s
}

/// Grey squares behind an image, so transparency shows.
fn checkerboard(p: &egui::Painter, r: Rect, pal: style::Pal) {
    if !r.is_positive() {
        return;
    }
    let a = style::blend(pal.paper, pal.weak, 0.12);
    let b = style::blend(pal.paper, pal.weak, 0.26);
    p.rect_filled(r, 0.0, a);
    let s = 10.0;
    let (nx, ny) = ((r.width() / s).ceil() as i32, (r.height() / s).ceil() as i32);
    if nx * ny > 40_000 {
        return;
    }
    for y in 0..ny {
        for x in 0..nx {
            if (x + y) % 2 == 0 {
                let c = Rect::from_min_size(r.min + vec2(x as f32 * s, y as f32 * s), vec2(s, s)).intersect(r);
                p.rect_filled(c, 0.0, b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_jpegs_decode_at_a_fraction_of_their_size() {
        let dir = std::env::temp_dir().join(format!("filescape-jpeg-scaled-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("photo.jpg");
        image::RgbImage::from_pixel(2400, 1600, image::Rgb([40, 120, 220])).save(&p).unwrap();
        let size = std::fs::metadata(&p).unwrap().len();
        let (img, full) = jpeg_scaled(&p, size, 256).expect("scaled decode");
        assert_eq!(full, (2400, 1600));
        // An eighth: still at least 256 high, a fraction of the work.
        assert_eq!((img.width(), img.height()), (300, 200));
        let (px, wh, _) = decode_image(&p, false, size, 256).unwrap();
        assert_eq!(wh, [2400, 1600]);
        assert_eq!(px.size, [256, 171]);
        let c = px.pixels[px.pixels.len() / 2];
        assert!((c.r() as i32 - 40).abs() < 8 && (c.g() as i32 - 120).abs() < 8 && (c.b() as i32 - 220).abs() < 8, "{c:?}");
        // Small ones aren't worth it: the usual decoder.
        let small = dir.join("small.jpg");
        image::RgbImage::from_pixel(300, 200, image::Rgb([1, 2, 3])).save(&small).unwrap();
        assert!(jpeg_scaled(&small, std::fs::metadata(&small).unwrap().len(), 256).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pictures_keep_the_views_shape() {
        // A wide Quick Look window on a Retina screen: 1573 x 851 points at 2x.
        let px = picture_px(vec2(1573.0, 851.0), 2.0);
        assert!(px[0] <= 2048 && px[1] <= 2048);
        let (want, got) = (1573.0 / 851.0, px[0] as f32 / px[1] as f32);
        assert!((want - got).abs() < 0.01, "{px:?}");
        // Small views keep their own size.
        assert_eq!(picture_px(vec2(400.0, 300.0), 1.0), [400, 300]);
        // A square picture shown in a wide space shows its middle band, not a stretch.
        let uv = cover_uv([1000, 1000], vec2(2000.0, 1000.0));
        assert!((uv.width() - 1.0).abs() < 1e-6 && (uv.height() - 0.5).abs() < 1e-6);
        assert_eq!(cover_uv([800, 400], vec2(800.0, 400.0)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn jpeg_xl_decodes() {
        // An 8 × 6 red picture, lossless, from libjxl.
        const RED: &[u8] = b"\xff\x0a\x28\x30\x10\x09\x08\x02\x01\x00\x54\x00\x4b\x18\x8b\x15\xc2\x49\x02\xe6\x05\x22\x00\x58\xff\xfc\xcc\x00\x00\x00\x00\x00\x00";
        let dir = std::env::temp_dir().join(format!("filescape-jxl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("red");
        std::fs::write(&p, RED).unwrap();
        assert_eq!(crate::formats::sniff(RED).map(|f| f.id), Some("jxl"));
        let (px, size, _) = decode_image(&p, false, RED.len() as u64, 64).unwrap();
        assert_eq!(size, [8, 6]);
        // Red, give or take JPEG XL's colour maths.
        let c = px.pixels[0];
        assert!(c.r() > 245 && c.g() < 10 && c.b() < 10, "{c:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(kind_of("a.PNG"), Kind::Image);
        assert_eq!(kind_of("beauty.0001.exr"), Kind::LinearImage);
        assert_eq!(kind_of("main.rs"), Kind::Text);
        assert_eq!(kind_of("README"), Kind::Text);
        assert_eq!(kind_of("movie.mov"), Kind::Media(crate::media::Media::Video));
        assert_eq!(kind_of("data.xyz"), Kind::Other);
        assert_eq!(kind_of("report.docx"), Kind::Doc);
        assert_eq!(kind_of("Talk.PPTX"), Kind::Doc);
        assert_eq!(kind_of("notes.odp"), Kind::Doc);
        assert_eq!(kind_of("song.FLAC"), Kind::Media(crate::media::Media::Audio));
        assert_eq!(kind_of("logo.svg"), Kind::Drawing);
        assert_eq!(kind_of("Inter.otf"), Kind::Font);
        assert_eq!(kind_of("tune.mid"), Kind::Midi);
        assert_eq!(kind_of("data.TSV"), Kind::Sheet);
        assert_eq!(kind_of("History.sqlite"), Kind::Database);
        assert_eq!(kind_of("IMG_0001.CR3"), Kind::Raw);
        assert_eq!(kind_of("poster.psd"), Kind::Psd);
        assert_eq!(kind_of("Budget.XLSX"), Kind::Sheet);
        // A file with no extension is known by its first bytes.
        let dir = std::env::temp_dir().join(format!("fs-sniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("download");
        std::fs::write(&p, b"%PDF-1.7\n").unwrap();
        assert_eq!(sniffed(&p), Some(Kind::Media(crate::media::Media::Pdf)));
        std::fs::write(&p, b"just some words").unwrap();
        assert_eq!(sniffed(&p), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn previews_read_safely() {
        let d = std::env::temp_dir().join(format!("dirmap-look-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // Text, cut at the limit.
        let t = d.join("big.txt");
        std::fs::write(&t, "x".repeat(TEXT_MAX + 10)).unwrap();
        match load(&t, Kind::Text, 0) {
            Content::Text { text, truncated, .. } => assert!(truncated && text.len() == TEXT_MAX),
            _ => panic!("text"),
        }
        // Binary is recognised.
        let b = d.join("blob.dat");
        std::fs::write(&b, [1u8, 0, 2, 3]).unwrap();
        match load(&b, Kind::Text, 4) {
            Content::Hex(h) => {
                assert_eq!(h.bytes, [1, 0, 2, 3]);
                assert!(h.note.is_none(), "a .dat file isn't named as anything");
            }
            _ => panic!("binary"),
        }
        // A binary file named as code (a Logic sampler instrument called .exs) shows its bytes
        // and says why; a text file named as a video (a TypeScript module called .mts) is text.
        let exs = d.join("Flute.exs");
        std::fs::write(&exs, b"\x01\x01\x00\x40\x50\0\0\0TBOS(null)\0ent #1831\0").unwrap();
        match load(&exs, Kind::Text, 26) {
            Content::Hex(h) => {
                assert!(h.note.as_deref().unwrap().starts_with("Named like a text"));
                assert_eq!(h.strings, ["TBOS(null)", "ent #1831"]);
            }
            _ => panic!("exs"),
        }
        let mts = d.join("index.d.mts");
        std::fs::write(&mts, "export declare function f(): void;\n").unwrap();
        assert!(matches!(load(&mts, kind_of("index.d.mts"), 35), Content::Text { .. }));
        // A TIFF named .tex is a picture.
        let tex = d.join("Mode.tex");
        image::RgbImage::from_pixel(2, 2, image::Rgb([0, 0, 255])).save_with_format(&tex, image::ImageFormat::Tiff).unwrap();
        assert!(matches!(load(&tex, kind_of("Mode.tex"), 100), Content::Image { .. }));
        // UTF-16 text, as PowerShell writes it, with and without a byte-order mark.
        let le: Vec<u8> = "Handle  Name\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode_text(&[&[0xff, 0xfe][..], &le].concat()).as_deref(), Some("Handle  Name\r\n"));
        assert_eq!(decode_text(&le).as_deref(), Some("Handle  Name\r\n"));
        let be: Vec<u8> = "abc".encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(decode_text(&[&[0xfe, 0xff][..], &be].concat()).as_deref(), Some("abc"));
        // A real PNG decodes with its size; a broken one is an error, not a panic.
        let png = d.join("p.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 128])).save(&png).unwrap();
        match load(&png, Kind::Image, 100) {
            Content::Image { size, info, pixels, .. } => {
                assert_eq!(size, [3, 2]);
                assert!(info.starts_with("RGBA"));
                assert_eq!(pixels.unwrap().size, [3, 2]);
            }
            _ => panic!("png"),
        }
        // A drawing: drawn larger than its own size, with its source; broken markup is text.
        let svg = d.join("icon.svg");
        std::fs::write(&svg, r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="12"><rect width="24" height="12" fill="#00f"/></svg>"##).unwrap();
        match load(&svg, Kind::Drawing, 100) {
            Content::Image { size, pixels, source: Some((text, _)), .. } => {
                assert_eq!(size, [24, 12]);
                assert!(pixels.unwrap().size[0] > 24);
                assert!(text.starts_with("<svg"));
            }
            _ => panic!("svg"),
        }
        std::fs::write(&svg, "<svg oops").unwrap();
        assert!(matches!(load(&svg, Kind::Drawing, 9), Content::Text { .. }));
        let bad = d.join("bad.png");
        std::fs::write(&bad, b"\x89PNG\r\n\x1a\nnonsense").unwrap();
        assert!(matches!(load(&bad, Kind::Image, 20), Content::Error(_)));
        assert!(matches!(load(&png, Kind::Image, IMAGE_MAX_FILE + 1), Content::Error(_)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn display_curve() {
        assert_eq!(srgb(0.0), 0.0);
        assert!((srgb(1.0) - 1.0).abs() < 1e-4);
        assert!((srgb(0.18) - 0.46).abs() < 0.01);
        assert_eq!(srgb(-1.0), 0.0);
    }
}

#[cfg(test)]
mod splat_save_tests {
    #[test]
    fn a_splat_view_saves_as_a_png() {
        let dir = std::env::temp_dir().join(format!("filescape-save-view-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut ply = b"ply\nformat binary_little_endian 1.0\nelement vertex 200\n".to_vec();
        let props = ["x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3"];
        for p in props {
            ply.extend_from_slice(format!("property float {p}\n").as_bytes());
        }
        ply.extend_from_slice(b"end_header\n");
        for i in 0..200u32 {
            let v = [(i % 20) as f32 * 0.1, (i / 20) as f32 * 0.1, 0.0, 1.0, 0.5, 0.0, 4.0, -3.0, -3.0, -3.0, 1.0, 0.0, 0.0, 0.0];
            for x in v {
                ply.extend_from_slice(&x.to_le_bytes());
            }
        }
        let src = dir.join("scene.ply");
        std::fs::write(&src, ply).unwrap();
        let scene = std::sync::Arc::new(crate::splat::read(&src, crate::splat::Limits::PREVIEW).unwrap());
        let dest = dir.join("scene view.png");
        super::save_view(&scene, None, crate::splat::View::default(), [160, 100], &dest).unwrap();
        let img = image::open(&dest).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (160, 100));
        // Something was drawn.
        assert!(img.pixels().filter(|p| p[3] > 100 && p[0] > 60).count() > 200);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An application's rows in the preview pane's Details: from its Info.plist, its program's
/// header and, on macOS, its signature. "Reading…" until the details have been worked out.
pub(super) fn app_facts(ui: &mut egui::Ui, d: Option<&crate::apps::Details>) {
    let mut row = |k: &str, v: String| {
        ui.weak(k);
        ui.add(egui::Label::new(v).wrap());
        ui.end_row();
    };
    let Some(d) = d else {
        row("Details", "Reading…".into());
        return;
    };
    if let Some(sc) = &d.shortcut {
        row("Points to", sc.target.clone().or_else(|| sc.relative.clone()).unwrap_or_else(|| "Not said".into()));
        if let Some(a) = sc.arguments.clone() {
            row("Arguments", a);
        }
        if let Some(w) = sc.working_dir.clone() {
            row("Start in", w);
        }
        if let Some(c) = sc.comment.clone() {
            row("Comment", c);
        }
    }
    let i = d.info.clone().unwrap_or_default();
    if let Some(n) = i.name.clone() {
        row("Name", n);
    }
    if let Some(t) = d.appimage {
        row("Package", if t == 0 { "A Linux program (not an AppImage)".into() } else { format!("AppImage (type {t}): runs without installing") });
    }
    if let Some(n) = i.description.clone() {
        row("Description", n);
    }
    if let Some(e) = &d.launcher {
        match e.kind.as_str() {
            "Link" => row("Opens", e.url.clone().unwrap_or_else(|| "Not said".into())),
            "Application" => {
                // The command as it runs with no files given (without %U and the like).
                let cmd = e.exec.as_deref().map(|x| x.split_whitespace().filter(|w| !(w.len() == 2 && w.starts_with('%'))).collect::<Vec<_>>().join(" ")).unwrap_or_else(|| "Not said".into());
                row("Runs", if e.terminal { format!("{cmd}, in a terminal") } else { cmd });
            }
            k => row("Type", k.to_string()),
        }
        if let Some(p) = e.path.clone() {
            row("Start in", p);
        }
        if !e.categories.is_empty() {
            row("Categories", e.categories.join(", "));
        }
        if e.hidden {
            row("Menus", "Hidden from the applications menu".into());
        }
    }
    if let Some(p) = d.publisher() {
        row("Publisher", p);
    }
    match (i.version.clone(), i.build.clone()) {
        (Some(v), Some(b)) if b != v => row("Version", format!("{v} (build {b})")),
        (Some(v), _) => row("Version", v),
        (None, Some(b)) => row("Version", format!("build {b}")),
        _ => {}
    }
    if let Some(id) = i.id.clone() {
        row("Identifier", id);
    }
    if let Some(a) = d.arch.clone() {
        row("Runs on", if d.console { format!("{a}, in a command window") } else { a });
    }
    if let Some(m) = i.min_os.clone() {
        row("Needs", format!("macOS {m} or later"));
    }
    let (bytes, alloc, files) = d.size;
    if files == 1 {
        row("Size", format!("{} on disk, {} of data", crate::scan::human(alloc), crate::scan::human(bytes)));
    } else {
        row("Size", format!("{} on disk, {} of data, in {} files", crate::scan::human(alloc), crate::scan::human(bytes), group(files)));
    }
    if let Some(s) = d.signed.clone() {
        row("Signed", s);
    }
    if let Some(g) = d.gatekeeper.clone() {
        row("Gatekeeper", g);
    }
    if d.quarantined {
        row(
            "Downloaded",
            if cfg!(windows) { "From the internet: Windows SmartScreen checks it when it's opened".into() } else { "From the internet, not opened yet: macOS will ask before it first opens".into() },
        );
    }
    if let Some(p) = d.problem.clone() {
        row("Problem", p);
    }
}
