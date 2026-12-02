//! Thumbnails for the Icons view. Images are decoded on a few worker threads, newest request
//! first, and only for what's on screen: scrolling past a folder of 10,000 renders drops the
//! requests for rows no longer visible. The textures are kept up to a memory budget, the least
//! recently drawn going first. The UI thread never reads a file.
//!
//! The treemap's tile previews use the same machinery with their own caches (bigger pictures,
//! local files only, text snippets and sound waveforms as well as pictures): see `tilepreview.rs`.

use super::preview::{self, Kind};
use eframe::egui::{self, TextureHandle};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};

/// Thumbnails are decoded no larger than this across; the Icons view's largest size.
pub(super) const THUMB_MAX: u32 = 256;
/// GPU memory the thumbnails may use (RGBA, 4 bytes a pixel).
/// Pictures on a server are fetched for thumbnails up to this size.
const REMOTE_MAX: u64 = 24 << 20;
const BUDGET: usize = 160 << 20;
/// Decoded thumbnails turned into textures per frame, so a burst doesn't stall a frame.
const UPLOADS_PER_FRAME: usize = 12;

/// Which version of a file a thumbnail is of: changes when the file is rewritten.
pub(super) fn stamp(size: u64, modified: i64) -> u64 {
    size.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ modified as u64
}

/// Whether a file of this name gets a thumbnail: images, drawings, fonts, Office documents (the
/// picture saved with them), and videos, PDFs and sound (album covers) where the system can make
/// a picture of them.
pub(super) fn wants_thumb(name: &str) -> bool {
    if crate::pages::is_comic(name) {
        return true;
    }
    match preview::kind_of(name) {
        Kind::Image | Kind::LinearImage | Kind::Drawing | Kind::Font | Kind::Raw | Kind::Psd | Kind::Doc | Kind::Saved | Kind::Science | Kind::Lut | Kind::Colour | Kind::Numbers | Kind::Texture | Kind::Music | Kind::Media(_) => true,
        Kind::Midi | Kind::Model | Kind::Map | Kind::Splat => crate::thumbcache::rich(),
        Kind::Cad => crate::thumbcache::rich() && name.to_ascii_lowercase().ends_with(".dxf"),
        _ => false,
    }
}

struct Job {
    path: PathBuf,
    stamp: u64,
    size: u64,
}

/// A finished thumbnail: a picture, or for text and documents the first lines of the text.
pub(super) enum Pic {
    Tex(TextureHandle),
    Text(Arc<str>),
    /// A sound's loudness along it (see `crate::wave`).
    Wave(Arc<[f32]>),
}

enum Decoded {
    Image(egui::ColorImage),
    Text(String),
    Wave(Vec<f32>),
}

/// Stretches in a sound's waveform.
const WAVE_BARS: usize = 240;

/// How a cache decodes: the Icons view's default, or the treemap's.
#[derive(Clone, Copy)]
pub(super) struct Config {
    /// Largest side of a picture, in pixels.
    pub max: u32,
    /// Never fetch from servers or take out of archives (zooming must never start a download).
    pub local_only: bool,
    /// Text files and documents give their first lines (`Pic::Text`).
    pub text: bool,
    /// GPU memory the pictures may use.
    pub budget: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config { max: THUMB_MAX, local_only: false, text: false, budget: BUDGET }
    }
}

/// Text kept for a text snippet: enough to fill a big tile.
const SNIPPET_LINES: usize = 80;
const SNIPPET_COLS: usize = 160;

enum Slot {
    Pending(u64),
    Ready { pic: Pic, stamp: u64, bytes: usize, used: Cell<u64>, badge: Option<Arc<str>>, renders: bool },
    /// Couldn't be read: the type icon is drawn instead, and it isn't tried again until the
    /// file changes.
    Failed(u64),
}

/// A finished job: the picture, for splat scenes and shaders a short label (format and splat
/// count, language and stage), and whether it's a shader that can be drawn.
type Done = (PathBuf, u64, Option<Decoded>, Option<String>, bool);

#[derive(Default)]
pub(super) struct Thumbs {
    config: Config,
    cache: HashMap<PathBuf, Slot>,
    queue: Option<Arc<(Mutex<Vec<Job>>, Condvar)>>,
    rx: Option<mpsc::Receiver<Done>>,
    /// Requests made this frame (drawn cells needing a thumbnail).
    wanted: Vec<(PathBuf, u64, u64)>,
    /// Read-ahead requests made this frame (tiles about to be big enough), made after `wanted`.
    ahead: Vec<(PathBuf, u64, u64)>,
    /// Paths in the queue after the last `flush` (the rest of the pending ones are being made).
    queued: HashSet<PathBuf>,
    /// For the workers to wake the UI as soon as a picture is ready.
    ctx: Option<egui::Context>,
    frame: u64,
    bytes: usize,
    /// Shader pictures drawn up to this count are in the cache (see `crate::shaderrun`).
    shader_gen: u64,
    /// What a redrawn shader's tile showed, kept on show until its new picture is ready.
    stale: HashMap<PathBuf, (Pic, u64)>,
}

impl Thumbs {
    pub(super) fn with(config: Config) -> Self {
        Thumbs { config, ..Default::default() }
    }

    /// The thumbnail for a file, if it's ready and a picture. Asks for it otherwise (see `flush`).
    pub(super) fn get(&mut self, path: &Path, stamp: u64, size: u64) -> Option<&TextureHandle> {
        match self.pic(path, stamp, size) {
            Some(Pic::Tex(t)) => Some(t),
            _ => None,
        }
    }

    /// The thumbnail for a file (picture or text), if it's ready. Asks for it otherwise.
    pub(super) fn pic(&mut self, path: &Path, stamp: u64, size: u64) -> Option<&Pic> {
        let fresh = match self.cache.get(path) {
            Some(Slot::Ready { stamp: s, .. }) | Some(Slot::Pending(s)) | Some(Slot::Failed(s)) => *s == stamp,
            None => false,
        };
        if !fresh {
            self.wanted.push((path.to_path_buf(), stamp, size));
            return None;
        }
        match self.cache.get(path) {
            Some(Slot::Ready { pic, used, .. }) => {
                used.set(self.frame);
                Some(pic)
            }
            Some(Slot::Pending(_)) => {
                // Still wanted: keep it in the queue.
                self.wanted.push((path.to_path_buf(), stamp, size));
                self.stale.get(path).filter(|s| s.1 == stamp).map(|s| &s.0)
            }
            _ => None,
        }
    }

    /// Ask for a thumbnail ahead of need (a tile about to be big enough for a preview, or one the
    /// zoom is heading for): made after everything asked for with `pic`, and dropped like them
    /// once it's no longer asked for.
    pub(super) fn prefetch(&mut self, path: &Path, stamp: u64, size: u64) {
        match self.cache.get(path) {
            Some(Slot::Ready { stamp: s, .. }) | Some(Slot::Failed(s)) if *s == stamp => {}
            _ => self.ahead.push((path.to_path_buf(), stamp, size)),
        }
    }

    /// The thumbnail for this version of a file if it's ready, without asking for it.
    pub(super) fn ready(&self, path: &Path, stamp: u64) -> Option<&Pic> {
        match self.cache.get(path) {
            Some(Slot::Ready { pic, stamp: s, used, .. }) if *s == stamp => {
                used.set(self.frame);
                Some(pic)
            }
            _ => None,
        }
    }

    /// A ready picture of any version of a file, without asking for one (the drag card shows
    /// only what's already made).
    pub(super) fn any_tex(&self, path: &Path) -> Option<TextureHandle> {
        match self.cache.get(path) {
            Some(Slot::Ready { pic: Pic::Tex(t), .. }) => Some(t.clone()),
            _ => match self.stale.get(path) {
                Some((Pic::Tex(t), _)) => Some(t.clone()),
                _ => None,
            },
        }
    }

    /// Whether a ready thumbnail is of a shader that can be drawn when asked.
    pub(super) fn renders(&self, path: &Path) -> bool {
        matches!(self.cache.get(path), Some(Slot::Ready { renders: true, .. })) || self.stale.contains_key(path)
    }

    /// The short label of a ready thumbnail of a splat scene ("SPZ · 1.2M splats").
    pub(super) fn badge(&self, path: &Path) -> Option<Arc<str>> {
        match self.cache.get(path) {
            Some(Slot::Ready { badge, .. }) => badge.clone(),
            _ => None,
        }
    }

    /// Once a frame, after drawing: queue what was asked for, in order (what's on screen before
    /// what's read ahead), and drop queued work for files no longer asked for.
    pub(super) fn flush(&mut self) {
        let wanted = std::mem::take(&mut self.wanted);
        let ahead = std::mem::take(&mut self.ahead);
        let Some(q) = self.queue.clone().or_else(|| (!wanted.is_empty() || !ahead.is_empty()).then(|| self.start())) else { return };
        let (lock, cv) = &*q;
        let mut jobs = lock.lock().unwrap();
        // The queue is built afresh each frame, so a tile that has just come on screen goes
        // before read-ahead work queued earlier. A pending file that's no longer queued is
        // being made on a worker: it isn't queued again.
        let was: HashSet<PathBuf> = std::mem::take(&mut self.queued);
        jobs.clear();
        let mut queued = HashSet::new();
        // Newest last: the workers take from the end, so the first cells drawn come first and
        // read-ahead work last.
        for (path, stamp, size) in ahead.into_iter().rev().chain(wanted.into_iter().rev()) {
            let pending = matches!(self.cache.get(&path), Some(Slot::Pending(s)) if *s == stamp);
            if pending && !was.contains(&path) && !queued.contains(&path) {
                continue;
            }
            if !pending {
                self.cache.insert(path.clone(), Slot::Pending(stamp));
            }
            if let Some(i) = queued.contains(&path).then(|| jobs.iter().position(|j: &Job| j.path == path)).flatten() {
                // Asked for twice (read ahead and drawn): keep the later, higher place.
                jobs.remove(i);
            }
            queued.insert(path.clone());
            jobs.push(Job { path, stamp, size });
        }
        for p in was {
            if !queued.contains(&p) && matches!(self.cache.get(&p), Some(Slot::Pending(_))) {
                self.cache.remove(&p);
                self.stale.remove(&p);
            }
        }
        self.queued = queued;
        if !jobs.is_empty() {
            cv.notify_all();
        }
    }

    /// Turn finished decodes into textures, and keep within the memory budget. Returns whether
    /// work is still going (so the caller keeps repainting).
    pub(super) fn poll(&mut self, ctx: &egui::Context) -> bool {
        self.frame += 1;
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        // A shader drawn since: its tile shows the picture rather than its text.
        let g = crate::shaderrun::generation();
        if g != self.shader_gen {
            for p in crate::shaderrun::rendered_since(self.shader_gen) {
                if let Some(Slot::Ready { bytes, pic, stamp, .. }) = self.cache.remove(&p) {
                    self.bytes -= bytes;
                    self.stale.insert(p, (pic, stamp));
                }
            }
            self.shader_gen = g;
        }
        let Some(rx) = &self.rx else { return false };
        for _ in 0..UPLOADS_PER_FRAME {
            let Ok((path, stamp, img, badge, renders)) = rx.try_recv() else { break };
            let badge: Option<Arc<str>> = badge.map(Into::into);
            self.stale.remove(&path);
            // Only if it's still wanted for this version of the file.
            if !matches!(self.cache.get(&path), Some(Slot::Pending(s)) if *s == stamp) {
                continue;
            }
            let slot = match img {
                Some(Decoded::Image(img)) => {
                    let bytes = img.pixels.len() * 4;
                    self.bytes += bytes;
                    let tex = ctx.load_texture(format!("thumb:{}", path.display()), img, egui::TextureOptions::LINEAR);
                    Slot::Ready { pic: Pic::Tex(tex), stamp, bytes, used: Cell::new(self.frame), badge, renders }
                }
                Some(Decoded::Text(t)) => {
                    let bytes = t.len();
                    self.bytes += bytes;
                    Slot::Ready { pic: Pic::Text(t.into()), stamp, bytes, used: Cell::new(self.frame), badge, renders }
                }
                Some(Decoded::Wave(w)) => {
                    let bytes = w.len() * 4;
                    self.bytes += bytes;
                    Slot::Ready { pic: Pic::Wave(w.into()), stamp, bytes, used: Cell::new(self.frame), badge, renders }
                }
                None => Slot::Failed(stamp),
            };
            if let Some(Slot::Ready { bytes, .. }) = self.cache.insert(path, slot) {
                self.bytes -= bytes;
            }
        }
        if self.bytes > self.config.budget {
            self.evict();
        }
        let busy = self.cache.values().any(|s| matches!(s, Slot::Pending(_)));
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        busy
    }

    /// Drop the least recently drawn thumbnails until within budget (never ones drawn this or
    /// last frame).
    fn evict(&mut self) {
        let mut ready: Vec<(u64, PathBuf, usize)> = self
            .cache
            .iter()
            .filter_map(|(p, s)| match s {
                Slot::Ready { used, bytes, .. } if used.get() + 1 < self.frame => Some((used.get(), p.clone(), *bytes)),
                _ => None,
            })
            .collect();
        ready.sort_by_key(|r| r.0);
        for (_, p, b) in ready {
            if self.bytes <= self.config.budget * 3 / 4 {
                break;
            }
            self.cache.remove(&p);
            self.bytes -= b;
        }
    }

    fn start(&mut self) -> Arc<(Mutex<Vec<Job>>, Condvar)> {
        let q: Arc<(Mutex<Vec<Job>>, Condvar)> = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (tx, rx) = mpsc::channel::<Done>();
        // Half the cores, at least two: reading is often slowed by the disk or a virus scanner
        // rather than the processor, so two files are read at once even on a small machine.
        let n = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) / 2).clamp(2, 6);
        for _ in 0..n {
            let (q, tx, config, ctx) = (q.clone(), tx.clone(), self.config, self.ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, cv) = &*q;
                        let mut jobs = lock.lock().unwrap();
                        loop {
                            if let Some(j) = jobs.pop() {
                                break j;
                            }
                            jobs = cv.wait(jobs).unwrap();
                        }
                    };
                    let made = std::panic::catch_unwind(|| decode(&job, config)).ok().flatten();
                    let (img, keep) = match made {
                        Some((d, keep)) => (Some(d), keep),
                        None => (None, false),
                    };
                    let badge = if img.is_some() { std::panic::catch_unwind(|| splat_badge(&job.path)).ok().flatten() } else { None };
                    // A shader on the map: whether it can be drawn (checked, never run).
                    let renders = config.text && img.is_some() && is_local(&job.path) && job.path.file_name().is_some_and(|n| crate::shader::maybe_shader(&n.to_string_lossy())) && std::panic::catch_unwind(|| crate::shaderrun::prepare(&job.path, None).is_some_and(|r| !r.views().is_empty())).unwrap_or(false);
                    // Kept on disk after it's shown, not before: writing the cache file (which a
                    // virus scanner may check as it's closed) never delays the picture.
                    let kept = match (&img, keep) {
                        (Some(Decoded::Image(i)), true) => Some((i.size, i.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect::<Vec<u8>>())),
                        _ => None,
                    };
                    let path = job.path.clone();
                    if tx.send((job.path, job.stamp, img, badge, renders)).is_err() {
                        return;
                    }
                    if let Some(c) = &ctx {
                        c.request_repaint();
                    }
                    if let Some((size, rgba)) = kept {
                        crate::thumbcache::put(&path, job.stamp, config.max, size[0], size[1], &rgba);
                    }
                }
            });
        }
        self.queue = Some(q.clone());
        self.rx = Some(rx);
        q
    }
}

/// Make one thumbnail, and whether it should be kept in the disk cache. Runs on a worker thread.
fn decode(job: &Job, config: Config) -> Option<(Decoded, bool)> {
    let made = |d: Option<Decoded>| d.map(|d| (d, false));
    let name = job.path.to_string_lossy();
    let kind = preview::kind_of(&name);
    // The map: a sound's waveform rather than a cover or an icon.
    if config.text && kind == Kind::Media(crate::media::Media::Audio) {
        if config.local_only && !is_local(&job.path) {
            return None;
        }
        return made(crate::wave::peaks(&job.path, WAVE_BARS).ok().map(Decoded::Wave));
    }
    // Names that often mislead (code that's really binary, a TypeScript module called .mts, XML
    // called .hdr): what's inside decides. Other names are trusted, so cached pictures are still
    // made without opening the file.
    let file_name = job.path.file_name()?.to_string_lossy().into_owned();
    let ext = crate::scan::ext_of(&file_name).to_ascii_lowercase();
    if (kind == Kind::Text || matches!(ext.as_str(), "mts" | "hdr")) && is_local(&job.path) {
        match preview::checked(&job.path, kind) {
            k if k == kind => {}
            Kind::Other => return if config.text { made(unnamed_snippet(&job.path).map(Decoded::Text)) } else { None },
            k => return made(picture(job, config, k, &name)),
        }
    }
    if config.text && let Some(doc) = text_kind(&job.path.file_name()?.to_string_lossy()) {
        if config.local_only && !is_local(&job.path) {
            return None;
        }
        // A shader drawn when asked: the picture it drew (never drawn here).
        if is_local(&job.path) && crate::shader::maybe_shader(&job.path.file_name()?.to_string_lossy()) && let Some(img) = crate::shaderrun::cached_thumb(&job.path) {
            return made(Some(Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))));
        }
        return made(snippet(&job.path, doc).map(Decoded::Text));
    }
    // A name the registry doesn't know (a property list, a .strings table, a .tbd stub…): its
    // first lines, if its contents are plainly text.
    if config.text && crate::formats::by_name(&job.path.file_name()?.to_string_lossy()).is_none() {
        if config.local_only && !is_local(&job.path) {
            return None;
        }
        return made(unnamed_snippet(&job.path).map(Decoded::Text));
    }
    // Made before (in this run or an earlier one): from the disk cache, without reading the file.
    if let Some((w, h, rgba)) = crate::thumbcache::get(&job.path, job.stamp, config.max) {
        return made(Some(Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))));
    }
    // New: kept in the disk cache once it's been sent to the screen (see `Thumbs::start`).
    picture(job, config, kind, &name).map(|d| (d, true))
}

/// The label for a thumbnail: a splat scene's from its header (never the whole file), a
/// shader's language and stage. Runs on a worker thread.
fn splat_badge(path: &Path) -> Option<String> {
    // Never from a server or a cloud file that isn't on this computer (reading the header would
    // download it), even when the picture came from the disk cache.
    if !is_local(path) {
        return None;
    }
    let name = path.file_name()?.to_string_lossy();
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let splat = preview::kind_of(&name) == Kind::Splat || ((ext == "ply" || ext == "glb") && crate::splat::claims(path));
    if splat {
        return crate::splat::badge(path);
    }
    // A shader: its language and stage ("GLSL · Fragment"), read from its text.
    if crate::shader::maybe_shader(&name) {
        return crate::shader::read_file(path, None).map(|i| i.badge());
    }
    None
}

/// How long a thumbnail waits for the graphics chip before drawing points instead.
const SPLAT_GPU_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// A splat scene drawn as real splats on the graphics chip from a sample of them, or as
/// points where the chip can't be used (and for point clouds, which have no splat shapes).
fn splat_thumb(path: &std::path::Path, max: u32) -> Option<Decoded> {
    use crate::splat::{Limits, SceneKind, View, gpu};
    let scene = std::sync::Arc::new(crate::splat::read(path, Limits::THUMB).ok()?);
    let n = max.min(512) as usize;
    if scene.kind == SceneKind::Splat {
        if let Some(pic) = gpu::picture_now(scene.clone(), None, View::default(), [n as u32, n as u32], SPLAT_GPU_WAIT) {
            return Some(Decoded::Image(egui::ColorImage::from_rgba_premultiplied(pic.size, &pic.rgba)));
        }
    }
    Some(Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([n, n], &scene.draw(n, n, &View::default(), 1))))
}

/// Make a thumbnail picture from the file.
fn picture(job: &Job, config: Config, kind: Kind, name: &str) -> Option<Decoded> {
    let local = if crate::fsys::remote::is_remote(&job.path) {
        // On a server: only pictures, fetched when they're small enough (never for the map).
        if !config.local_only && matches!(kind, Kind::Image | Kind::LinearImage | Kind::Drawing) && job.size <= REMOTE_MAX { crate::fsys::remote::fetch(&job.path, REMOTE_MAX).ok()? } else { return None }
    } else if config.local_only && !is_local(&job.path) {
        return None;
    } else {
        job.path.clone()
    };
    let max = config.max;
    // A comic book: its first page.
    if crate::pages::is_comic(name) {
        return match crate::pages::open(&local).ok()?.draw(0, max).ok()? {
            crate::pages::Shown::Picture(p) => Some(Decoded::Image(egui::ColorImage::from_rgba_unmultiplied(p.size, &p.rgba))),
            crate::pages::Shown::Text(_) => None,
        };
    }
    match kind {
        Kind::Media(crate::media::Media::Video) => crate::video::poster(&local, max).ok().map(|(w, h, rgba)| Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))),
        Kind::Media(_) => crate::media::thumbnail(&local, max).ok().map(|(w, h, rgba)| Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))),
        Kind::Image | Kind::LinearImage => preview::decode_image(&local, kind == Kind::LinearImage, job.size, max).ok().map(|r| Decoded::Image(r.0)),
        Kind::Psd => crate::psdview::picture(&local, max).ok().map(|p| {
            let img = image::DynamicImage::ImageRgba8(p.image);
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        Kind::Raw => crate::camraw::preview(&local, max).ok().map(|r| {
            let img = if r.image.width() > max || r.image.height() > max { r.image.thumbnail(max, max) } else { r.image };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        Kind::Splat => splat_thumb(&local, max),
        Kind::Model if local.extension().is_some_and(|x| x.eq_ignore_ascii_case("ply") || x.eq_ignore_ascii_case("glb")) && crate::splat::claims(&local) => splat_thumb(&local, max),
        Kind::Model => crate::model3d::read(&local).ok().map(|m| {
            let n = max.min(512) as usize;
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([n, n], &m.draw(n, n, crate::model3d::Angle::default(), 1)))
        }),
        Kind::Cad => crate::cadview::read_dxf(&local).ok().map(|d| {
            let (w, h) = d.fit(max.min(512));
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &d.draw(w, h)))
        }),
        Kind::Science => crate::sciimage::read(&local).ok().and_then(|s| image::RgbaImage::from_raw(s.width, s.height, s.rgba)).map(|img| {
            let img = image::DynamicImage::ImageRgba8(img);
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        // The "after" half of the preview: what the effect does to the test picture.
        Kind::Lut => crate::lutfile::read(&local).ok().map(|lut| {
            let (w, h, px) = lut.after(max.min(384) as usize);
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &px))
        }),
        Kind::Texture => crate::texture::read(&local).ok().map(|p| {
            let img = image::DynamicImage::ImageRgba8(p.image);
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        Kind::Music => crate::music::read(&local).ok().and_then(|d| d.plot).map(|p| {
            let (w, h) = (max.min(384) as usize, (max.min(384) * 2 / 3).max(1) as usize);
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &p.picture(w, h)))
        }),
        // The chart, without its axes.
        Kind::Numbers => crate::numbers::read(&local).ok().and_then(|d| d.plot).map(|p| {
            let (w, h) = (max.min(384) as usize, (max.min(384) * 2 / 3).max(1) as usize);
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w, h], &p.picture(w, h)))
        }),
        Kind::Saved => crate::savedpic::read(&local).ok().and_then(|s| s.picture).map(|img| {
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        Kind::Map => crate::geoview::read(&local).ok().map(|g| {
            let (w, h) = g.fit(max.min(512));
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &g.draw(w, h)))
        }),
        Kind::Colour if crate::palette::is_palette(&name) || !crate::iccview::looks_like(&local) => crate::palette::read(&local).ok().map(|p| {
            let side = max.min(256);
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([side as usize, side as usize], &p.picture(side, side)))
        }),
        Kind::Colour => crate::iccview::read(&local).ok().map(|p| {
            let (w, h, rgba) = p.thumbnail(max.min(256));
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba))
        }),
        Kind::Midi => crate::midiview::read(&local).ok().map(|song| {
            let (w, h) = (max, (max * 2 / 3).max(1));
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &song.roll(w, h)))
        }),
        Kind::Font => crate::fontview::specimen(&local, max.min(512)).ok().map(|s| Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([s.width as usize, s.height as usize], &s.rgba))),
        Kind::Drawing => crate::svg::render(&local, max).ok().map(|d| Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([d.width as usize, d.height as usize], &d.rgba))),
        // The picture Office and LibreOffice save of the first page or slide.
        Kind::Doc => if name.to_ascii_lowercase().ends_with(".epub") { crate::epub::cover(&local) } else { crate::officedoc::saved_thumbnail(&local) }.map(|img| {
            let img = if img.width() > max || img.height() > max { img.thumbnail(max, max) } else { img };
            let rgba = img.to_rgba8();
            Decoded::Image(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba))
        }),
        _ => None,
    }
}

/// A plain file on this computer (not on a server or inside an archive).
fn is_local(p: &Path) -> bool {
    !crate::fsys::remote::is_remote(p) && !crate::fsys::archive::inside(p)
}

/// Files whose text can be shown as a snippet.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum TextKind {
    Plain,
    /// Word (.docx), or OpenDocument text (.odt): the text from inside the zip.
    Docx,
    Odt,
    /// A spreadsheet: its first rows.
    Sheet,
    /// PowerPoint or OpenDocument slides: their titles and points.
    Slides,
    /// An EPUB book: its first lines.
    Book,
    /// A SQLite database: its first table's first rows.
    Database,
    /// An email, mailbox, contact card or calendar: who, what and when.
    Mail,
    /// A music project: its tempo and tracks.
    Project,
}

pub(super) fn text_kind(name: &str) -> Option<TextKind> {
    let f = crate::formats::by_name(name)?;
    match f.id {
        "docx" => Some(TextKind::Docx),
        "sheet" => Some(TextKind::Sheet),
        "csv" => Some(TextKind::Plain),
        "sqlite" => Some(TextKind::Database),
        "odt" => Some(TextKind::Odt),
        "pptx" | "odp" => Some(TextKind::Slides),
        "epub" => Some(TextKind::Book),
        "mail" | "mbox" | "vcard" | "ical" => Some(TextKind::Mail),
        "daw" => Some(TextKind::Project),
        _ => (f.category == crate::formats::Category::Text).then_some(TextKind::Plain),
    }
}

/// The first lines of a text file or document, tabs expanded and long lines cut.
fn snippet(path: &Path, kind: TextKind) -> Option<String> {
    use std::io::Read;
    let raw = match kind {
        TextKind::Plain => {
            let mut buf = Vec::with_capacity(8192);
            std::fs::File::open(path).ok()?.take(12 << 10).read_to_end(&mut buf).ok()?;
            preview::decode_text(&buf)?
        }
        TextKind::Docx | TextKind::Odt => doc_text(path, kind)?,
        TextKind::Sheet => crate::sheets::snippet(&crate::sheets::read(path, 40, 12).ok()?),
        TextKind::Slides => {
            let k = crate::officedoc::kind_of(&path.file_name()?.to_string_lossy())?;
            crate::officedoc::plain_text(&crate::officedoc::read(path, k).ok()?)
        }
        TextKind::Database => return table_snippet(&crate::tables::read_sqlite(path, 40, 12, false).ok()?),
        TextKind::Book => crate::officedoc::plain_text(&crate::epub::open(path, 40).ok()?.blocks),
        TextKind::Mail => crate::mailview::snippet(path)?,
        TextKind::Project => crate::officedoc::plain_text(&crate::daw::read(path).ok()?.0),
    };
    let mut out = String::new();
    for line in raw.lines().take(SNIPPET_LINES) {
        let line: String = line.replace('\t', "    ").chars().filter(|c| !c.is_control()).take(SNIPPET_COLS).collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    let out = out.trim_end().to_string();
    (!out.trim().is_empty()).then_some(out)
}

/// Starts the text of a database tile: what follows is a table (see `table_snippet`).
pub(super) const TABLE: char = '\u{E000}';
/// Between the cells of a row in a table snippet.
pub(super) const CELL: char = '\u{E001}';

/// A database's largest table for its tile, drawn as a table rather than as text: a first line of
/// `TABLE`, the table's name, its rows and the tables in the file (split by `CELL`), then the
/// column names and rows, cells split by `CELL`.
fn table_snippet(book: &crate::sheets::Book) -> Option<String> {
    let s = book.sheets.first()?;
    let clean = |c: &str| -> String { c.chars().map(|c| if c.is_control() || c == TABLE || c == CELL { ' ' } else { c }).take(40).collect::<String>().trim().to_string() };
    let mut out = format!("{TABLE}{}{CELL}{}{CELL}{}", clean(&s.name), s.size.0, book.total);
    let heads = (!s.heads.is_empty()).then_some(&s.heads);
    for row in heads.into_iter().chain(s.rows.iter()).take(SNIPPET_LINES) {
        out.push('\n');
        out.push_str(&row.iter().map(|c| clean(c)).collect::<Vec<_>>().join(&CELL.to_string()));
    }
    Some(out)
}

/// The first lines of a file whose name says nothing, only if its start is plainly text (strict
/// UTF-8 or UTF-16 with a byte-order mark): compressed or binary data that happens to have no
/// NUL bytes mustn't show as garbage.
fn unnamed_snippet(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 4096];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let head = &head[..n];
    // A binary property list: its keys and values, indented.
    if head.starts_with(b"bplist00") {
        if std::fs::metadata(path).ok()?.len() > 2 << 20 {
            return None;
        }
        return crate::structview::read(path).ok().map(|t| t.outline(80)).filter(|s| !s.is_empty());
    }
    let bom = head.starts_with(&[0xff, 0xfe]) || head.starts_with(&[0xfe, 0xff]);
    if !bom && !crate::formats::is_plain_text(head) {
        return None;
    }
    snippet(path, TextKind::Plain)
}

/// The paragraphs of a Word or OpenDocument file, from the XML inside it (limited, so a huge
/// document can't hold up a worker).
pub(super) fn doc_text(path: &Path, kind: TextKind) -> Option<String> {
    use std::io::Read;
    const XML_MAX: u64 = 16 << 20;
    let entry = if kind == TextKind::Docx { "word/document.xml" } else { "content.xml" };
    // w:p in Word; text:p and text:h (headings) in OpenDocument.
    let para = |n: &roxmltree::Node| n.is_element() && (n.tag_name().name() == "p" || kind == TextKind::Odt && n.tag_name().name() == "h");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).ok()?).ok()?;
    let f = zip.by_name(entry).ok()?;
    if f.size() > XML_MAX {
        return None;
    }
    let mut xml = String::new();
    f.take(XML_MAX).read_to_string(&mut xml).ok()?;
    let doc = roxmltree::Document::parse_with_options(&xml, roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() }).ok()?;
    let mut out = String::new();
    for p in doc.descendants().filter(para) {
        // Paragraphs inside paragraphs (text boxes) are read with the one around them.
        if p.ancestors().skip(1).any(|a| para(&a)) {
            continue;
        }
        let mut line = String::new();
        for t in p.descendants() {
            match (kind, t.tag_name().name()) {
                (TextKind::Docx, "t") if t.is_element() => line.push_str(t.text().unwrap_or("")),
                (TextKind::Docx, "tab") if t.is_element() => line.push('\t'),
                (TextKind::Odt, _) if t.is_text() => line.push_str(t.text().unwrap_or("")),
                (TextKind::Odt, "tab") if t.is_element() => line.push('\t'),
                _ => {}
            }
        }
        out.push_str(&line);
        out.push('\n');
        if out.len() > 256 << 10 {
            break;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_files_get_thumbnails() {
        assert!(wants_thumb("shot.0001.exr"));
        assert!(wants_thumb("Photo.JPG"));
        assert!(!wants_thumb("notes.txt"));
        assert!(wants_thumb("clip.mp4"));
        assert!(!wants_thumb("folder"));
        assert_ne!(stamp(10, 5), stamp(10, 6));
        assert_ne!(stamp(10, 5), stamp(11, 5));
    }

    #[test]
    fn thumbnails_load_in_the_background() {
        let dir = std::env::temp_dir().join(format!("dirmap-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(600, 300, image::Rgba([200, 30, 30, 255])).save(&png).unwrap();
        let bad = dir.join("b.png");
        std::fs::write(&bad, b"not a png").unwrap();
        let ctx = egui::Context::default();
        let mut t = Thumbs::default();
        let size = std::fs::metadata(&png).unwrap().len();
        let mut got = None;
        for _ in 0..400 {
            t.poll(&ctx);
            let a = t.get(&png, stamp(size, 1), size).map(|x| x.size());
            let _ = t.get(&bad, stamp(9, 1), 9);
            t.flush();
            if let Some(s) = a
                && matches!(t.cache.get(&bad), Some(Slot::Failed(_)))
            {
                got = Some(s);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Fitted inside THUMB_MAX, keeping the shape.
        assert_eq!(got, Some([256, 128]));
        // A changed file is asked for again.
        assert!(t.get(&png, stamp(size, 2), size).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn read_ahead_makes_pictures_before_they_are_drawn() {
        let dir = std::env::temp_dir().join(format!("dirmap-thumbs-ahead-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        image::RgbaImage::from_pixel(300, 300, image::Rgba([20, 200, 30, 255])).save(&png).unwrap();
        let size = std::fs::metadata(&png).unwrap().len();
        let ctx = egui::Context::default();
        let mut t = Thumbs::default();
        let mut ready = false;
        for _ in 0..400 {
            t.poll(&ctx);
            t.prefetch(&png, stamp(size, 1), size);
            t.flush();
            if t.ready(&png, stamp(size, 1)).is_some() {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ready, "read ahead never finished");
        // Drawn later: there at once, nothing asked for.
        assert!(t.get(&png, stamp(size, 1), size).is_some());
        assert!(t.wanted.is_empty());
        // Asked for ahead, then no longer: dropped from the queue rather than left pending.
        let other = dir.join("b.png");
        t.prefetch(&other, 7, 1);
        t.flush();
        t.flush();
        assert!(!t.queued.contains(&other));
        std::fs::remove_dir_all(&dir).ok();
    }
}
