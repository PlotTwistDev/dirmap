//! Paging through documents on the treemap's tiles.
//!
//! A PDF tile big enough to read shows arrows and a page counter when you point at it or
//! select it, and each tile keeps its own page: page 4 of one paper beside page 12 of another.
//! The page is remembered by file for the whole session, so zooming, panning, resizing the
//! window, opening panels and switching between the Files dock and Storage Analysis never lose
//! it, and turning a page never moves the map (only what's drawn inside the tile changes).
//!
//! Documents are opened only for tiles being looked at (pointed at for a moment, selected, or
//! already turned past the first page) or shown big enough to need a sharper page, on two
//! worker threads. Pages are drawn on demand at the size the tile needs, the ones either side
//! of the page on show next, and kept in a memory-limited cache; work for tiles that have left
//! the screen is dropped. The page on show stays until the next one is ready, so a tile never
//! goes blank. Only files on this computer are read: see `tilepreview::readable_here`.

use crate::pages::{self, Shown, Source, Unit};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle, Vec2, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Sizes pages are drawn at (pixels, longest side): the smallest that covers the tile.
const SIZES: [u32; 4] = [512, 1024, 1600, 2400];
/// GPU memory the drawn pages may use.
const BUDGET: usize = 256 << 20;
/// Documents kept open (each holds its file in memory), the least recently used closed first.
const OPEN_MOST: usize = 4;
/// Memory the open documents may hold between them.
const OPEN_BYTES: usize = 512 << 20;
/// A document not drawn for this long is closed.
const OPEN_IDLE: Duration = Duration::from_secs(20);
/// How long the pointer rests on a tile before its document is opened (so sweeping across the
/// map doesn't open every PDF on the way).
const REST: Duration = Duration::from_millis(180);
/// Controls stay up this long after a page is turned, even if the pointer has moved off.
const LINGER: Duration = Duration::from_millis(1200);
/// The last page drawn on a tile is kept this long after it's off screen.
const SHOWN_KEEP: Duration = Duration::from_secs(3);

/// What a control on a tile does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Act {
    Prev,
    Next,
    First,
    Last,
    /// Type a page number.
    Jump,
    /// The tile's menu: show in the preview pane, keep in step with it, open, Quick Look.
    Menu,
    /// Draw a shader tile's shader (only ever when clicked).
    RenderShader,
}

/// What was picked on a tile's menu, for the app to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Pick {
    ShowInPane,
    QuickLook,
    Open,
}

/// A control drawn on a tile this frame, for the map's clicks.
#[derive(Clone)]
pub(super) struct Ctl {
    pub rect: Rect,
    pub path: PathBuf,
    /// The tile, as a path in the tree.
    pub abs: Vec<u32>,
    pub act: Act,
}

enum DocSlot {
    Opening(u64),
    Open { stamp: u64, src: Arc<dyn Source>, used: Instant },
    Failed(u64),
}

/// A page ready to show: drawn, or a sheet's or slide's text.
#[derive(Clone)]
pub(super) enum View {
    Tex(TextureHandle),
    Text(Arc<str>),
}

struct PicSlot {
    stamp: u64,
    tex: Option<View>,
    /// The size `tex` was drawn at, and the size being drawn now.
    px: u32,
    want: Option<u32>,
    bytes: usize,
    used: u64,
}

enum Job {
    Open { path: PathBuf, stamp: u64 },
    Draw { path: PathBuf, stamp: u64, page: usize, px: u32, src: Arc<dyn Source> },
}

impl Job {
    fn key(&self) -> (PathBuf, Option<usize>) {
        match self {
            Job::Open { path, .. } => (path.clone(), None),
            Job::Draw { path, page, .. } => (path.clone(), Some(*page)),
        }
    }
}

enum Done {
    Opened(PathBuf, u64, Result<Arc<dyn Source>, String>),
    Drawn(PathBuf, u64, usize, u32, Result<Shown, String>),
}

/// A page number being typed over a tile's counter.
pub(super) struct Jump {
    pub path: PathBuf,
    pub text: String,
    pub at: Rect,
    pub fresh: bool,
}

#[derive(Default)]
pub(super) struct TilePages {
    /// Each document's page (from 0), by file, for the whole session.
    at: HashMap<PathBuf, usize>,
    /// What's known of each document opened so far: its version, parts and what they're called.
    counts: HashMap<PathBuf, (u64, usize, Unit)>,
    docs: HashMap<PathBuf, DocSlot>,
    pics: HashMap<(PathBuf, usize), PicSlot>,
    /// The page last drawn on each tile, kept on show until the next one is ready.
    shown: HashMap<PathBuf, (usize, View, Instant)>,
    /// Work asked for this frame, and whether it's new (not already queued or under way).
    wanted: Vec<(Job, bool)>,
    queue: Option<Arc<(Mutex<Vec<Job>>, Condvar)>>,
    rx: Option<mpsc::Receiver<Done>>,
    bytes: usize,
    frame: u64,
    /// The controls drawn last frame.
    pub controls: Vec<Ctl>,
    /// The tile the pointer is resting on, and since when.
    rest: Option<(PathBuf, Instant)>,
    /// The tile whose page was last turned, and when (its controls linger).
    pub touched: Option<(PathBuf, Instant)>,
    pub jump: Option<Jump>,
    /// Shift+wheel turned into pages: the part of a page scrolled so far, and over which tile.
    wheel: (f64, Option<PathBuf>),
    /// The frame whose keys and wheel have been acted on.
    input_frame: Option<u64>,
    /// The tile whose menu is open: its file, its place in the tree, and the menu button.
    pub menu: Option<(PathBuf, Vec<u32>, Rect)>,
    /// A tile the menu asked to select (taken by the map).
    pub pending_select: Option<Vec<u32>>,
    /// Keep the selected tile's page and the preview pane's in step (off: they're independent).
    pub sync: bool,
    /// The selected document's page on its tile and in the pane when last compared, and whether
    /// the pane was just told to move (its next page is taken as it is, not copied back).
    synced: Option<(PathBuf, usize, Option<usize>, bool)>,
}

fn bucket(px: f32) -> u32 {
    SIZES.iter().copied().find(|&s| s as f32 >= px).unwrap_or(SIZES[SIZES.len() - 1])
}

impl TilePages {
    /// The page on show for a document (from 0), kept within its pages once they're known.
    pub(super) fn page(&self, path: &Path) -> usize {
        let p = self.at.get(path).copied().unwrap_or(0);
        match self.counts.get(path) {
            Some((_, n, _)) => p.min(n.saturating_sub(1)),
            None => p,
        }
    }

    /// Pages in the document and what they're called, once it has been opened.
    pub(super) fn count(&self, path: &Path) -> Option<(usize, Unit)> {
        self.counts.get(path).map(|(_, n, u)| (*n, *u))
    }

    /// Ask for the document to be opened (if it isn't already), and say what's known of it.
    pub(super) fn want_doc(&mut self, path: &Path, stamp: u64) -> Option<(usize, Unit)> {
        match self.docs.get_mut(path) {
            Some(DocSlot::Open { stamp: s, used, .. }) if *s == stamp => {
                *used = Instant::now();
            }
            Some(DocSlot::Opening(s)) if *s == stamp => self.wanted.push((Job::Open { path: path.to_path_buf(), stamp }, false)),
            Some(DocSlot::Failed(s)) if *s == stamp => return None,
            _ => {
                self.docs.insert(path.to_path_buf(), DocSlot::Opening(stamp));
                self.wanted.push((Job::Open { path: path.to_path_buf(), stamp }, true));
            }
        }
        self.counts.get(path).filter(|(s, ..)| *s == stamp).map(|(_, n, u)| (*n, *u))
    }

    /// Whether the pointer has rested on this tile long enough to open its document.
    pub(super) fn rested(&mut self, path: &Path, now: Instant) -> bool {
        match &self.rest {
            Some((p, since)) if p == path => now.duration_since(*since) >= REST,
            _ => {
                self.rest = Some((path.to_path_buf(), now));
                false
            }
        }
    }

    pub(super) fn no_rest(&mut self) {
        self.rest = None;
    }

    /// The best picture there is of page `page` for a tile `px` pixels on its longest side:
    /// that page at the size it needs if it's ready, at another size if not, or else the page
    /// last shown on the tile. Asks for the page at the size it needs, and (`near`) the pages
    /// either side of it.
    pub(super) fn picture(&mut self, path: &Path, stamp: u64, page: usize, px: f32, near: bool) -> Option<View> {
        let src = match self.docs.get(path) {
            Some(DocSlot::Open { stamp: s, src, .. }) if *s == stamp => Some(src.clone()),
            _ => None,
        };
        // Text is made once, whatever the tile's size.
        let want = if src.as_ref().is_some_and(|s| s.unit().is_text()) { 1 } else { bucket(px) };
        let mut got = None;
        if let Some(src) = &src {
            got = self.ask(path, stamp, page, want, src);
            if near {
                let n = src.count();
                let small = want.min(1024);
                for p in [page + 1, page.wrapping_sub(1)] {
                    if p < n {
                        self.ask(path, stamp, p, small, src);
                    }
                }
            }
        } else if let Some(s) = self.pics.get(&(path.to_path_buf(), page)).filter(|s| s.stamp == stamp) {
            s.tex.as_ref().map(|t| got = Some(t.clone()));
        }
        let now = Instant::now();
        if let Some(t) = &got {
            self.shown.insert(path.to_path_buf(), (page, t.clone(), now));
            return got;
        }
        // Not ready yet: the page that was on the tile stays until it is.
        let (_, t, seen) = self.shown.get_mut(path)?;
        *seen = now;
        Some(t.clone())
    }

    fn ask(&mut self, path: &Path, stamp: u64, page: usize, want: u32, src: &Arc<dyn Source>) -> Option<View> {
        let frame = self.frame;
        let slot = self.pics.entry((path.to_path_buf(), page)).or_insert(PicSlot { stamp, tex: None, px: 0, want: None, bytes: 0, used: frame });
        if slot.stamp != stamp {
            self.bytes -= slot.bytes;
            *slot = PicSlot { stamp, tex: None, px: 0, want: None, bytes: 0, used: frame };
        }
        slot.used = frame;
        if slot.px != want {
            let fresh = slot.want != Some(want);
            slot.want = Some(want);
            self.wanted.push((Job::Draw { path: path.to_path_buf(), stamp, page, px: want, src: src.clone() }, fresh));
        }
        slot.tex.clone()
    }

    /// Turn a document's page. Returns whether it changed.
    pub(super) fn act(&mut self, path: &Path, act: Act) -> bool {
        let Some((n, _)) = self.count(path) else { return false };
        let p = self.page(path);
        let to = match act {
            Act::Prev => p.saturating_sub(1),
            Act::Next => (p + 1).min(n.saturating_sub(1)),
            Act::First => 0,
            Act::Last => n.saturating_sub(1),
            Act::Jump | Act::Menu | Act::RenderShader => {
                return false;
            }
        };
        self.touched = Some((path.to_path_buf(), Instant::now()));
        self.go(path, to)
    }

    /// Show page `to` (from 0) of a document.
    pub(super) fn go(&mut self, path: &Path, to: usize) -> bool {
        let n = self.count(path).map(|c| c.0).unwrap_or(usize::MAX);
        let to = to.min(n.saturating_sub(1));
        let before = self.page(path);
        if to == 0 {
            self.at.remove(path);
        } else {
            self.at.insert(path.to_path_buf(), to);
        }
        before != to
    }

    /// Whether the controls on this tile should stay up although the pointer has left it.
    pub(super) fn lingers(&self, path: &Path) -> bool {
        self.touched.as_ref().is_some_and(|(p, t)| p == path && t.elapsed() < LINGER) || self.jump.as_ref().is_some_and(|j| j.path == path)
    }

    /// The control under the pointer, if any.
    pub(super) fn control_at(&self, p: Pos2) -> Option<Ctl> {
        self.controls.iter().rev().find(|c| c.rect.contains(p)).cloned()
    }

    /// Whether this frame's keys and wheel are still to be acted on (true once a frame).
    pub(super) fn claim_input(&mut self, frame: u64) -> bool {
        let fresh = self.input_frame != Some(frame);
        self.input_frame = Some(frame);
        fresh
    }

    /// Shift+wheel over a tile: whole pages scrolled (positive is forward).
    pub(super) fn wheel(&mut self, path: &Path, notches: f64) -> i64 {
        if self.wheel.1.as_deref() != Some(path) {
            self.wheel = (0.0, Some(path.to_path_buf()));
        }
        self.wheel.0 += notches;
        let whole = self.wheel.0.trunc();
        self.wheel.0 -= whole;
        whole as i64
    }

    /// Once a frame before drawing: take finished work.
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.controls.clear();
        let Some(rx) = &self.rx else { return };
        let mut uploads = 0;
        while uploads < 6 {
            let Ok(done) = rx.try_recv() else { break };
            match done {
                Done::Opened(path, stamp, r) => {
                    if !matches!(self.docs.get(&path), Some(DocSlot::Opening(s)) if *s == stamp) {
                        continue;
                    }
                    match r {
                        Ok(src) => {
                            let (n, u) = (src.count(), src.unit());
                            self.counts.insert(path.clone(), (stamp, n, u));
                            self.docs.insert(path, DocSlot::Open { stamp, src, used: Instant::now() });
                        }
                        Err(_) => {
                            self.docs.insert(path, DocSlot::Failed(stamp));
                        }
                    }
                }
                Done::Drawn(path, stamp, page, px, r) => {
                    let Some(slot) = self.pics.get_mut(&(path.clone(), page)) else { continue };
                    if slot.stamp != stamp || slot.want != Some(px) {
                        continue;
                    }
                    slot.want = None;
                    match r {
                        Ok(Shown::Picture(pic)) => {
                            uploads += 1;
                            let bytes = pic.size[0] * pic.size[1] * 4;
                            let img = egui::ColorImage::from_rgba_premultiplied(pic.size, &pic.rgba);
                            let name = format!("tile-page:{}:{page}", path.display());
                            match &mut slot.tex {
                                Some(View::Tex(t)) => t.set(img, egui::TextureOptions::LINEAR),
                                _ => slot.tex = Some(View::Tex(ctx.load_texture(name, img, egui::TextureOptions::LINEAR))),
                            }
                            self.bytes = self.bytes - slot.bytes + bytes;
                            slot.bytes = bytes;
                            slot.px = px;
                        }
                        Ok(Shown::Text(t)) => {
                            let bytes = t.len();
                            slot.tex = Some(View::Text(t.into()));
                            self.bytes = self.bytes - slot.bytes + bytes;
                            slot.bytes = bytes;
                            slot.px = px;
                        }
                        // Not drawn again at this size (the picture there is, if any, stays).
                        Err(_) => slot.px = px,
                    }
                }
            }
        }
        let busy = self.docs.values().any(|d| matches!(d, DocSlot::Opening(_))) || self.pics.values().any(|s| s.want.is_some());
        if busy {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// Once a frame after drawing: queue what was asked for, drop work for tiles no longer on
    /// screen, and keep within the memory limits.
    pub(super) fn flush(&mut self) {
        let wanted = std::mem::take(&mut self.wanted);
        let now = Instant::now();
        // Close documents not looked at for a while, and all but the most recently used few.
        let mut open: Vec<(Instant, PathBuf, usize)> = self.docs.iter().filter_map(|(p, d)| if let DocSlot::Open { used, src, .. } = d { Some((*used, p.clone(), src.bytes())) } else { None }).collect();
        open.sort_by(|a, b| b.0.cmp(&a.0));
        let mut held = 0;
        for (i, (used, p, bytes)) in open.into_iter().enumerate() {
            held += bytes;
            // The most recently used one stays whatever its size.
            if i > 0 && (i >= OPEN_MOST || held > OPEN_BYTES || now.duration_since(used) > OPEN_IDLE) {
                self.docs.remove(&p);
            }
        }
        self.shown.retain(|_, (_, _, seen)| now.duration_since(*seen) < SHOWN_KEEP);
        if self.bytes > BUDGET {
            let mut ready: Vec<(u64, (PathBuf, usize), usize)> = self.pics.iter().filter(|(_, s)| s.used + 1 < self.frame).map(|(k, s)| (s.used, k.clone(), s.bytes)).collect();
            ready.sort_by_key(|r| r.0);
            for (_, k, b) in ready {
                if self.bytes <= BUDGET * 3 / 4 {
                    break;
                }
                self.pics.remove(&k);
                self.bytes -= b;
            }
        }
        let Some(q) = self.queue.clone().or_else(|| (!wanted.is_empty()).then(|| self.start())) else { return };
        let (lock, cv) = &*q;
        let mut jobs = lock.lock().unwrap();
        let keep: HashSet<(PathBuf, Option<usize>)> = wanted.iter().map(|w| w.0.key()).collect();
        let mut dropped = Vec::new();
        jobs.retain(|j| {
            let k = keep.contains(&j.key());
            if !k {
                dropped.push(j.key());
            }
            k
        });
        for (path, page) in dropped {
            match page {
                None => {
                    if matches!(self.docs.get(&path), Some(DocSlot::Opening(_))) {
                        self.docs.remove(&path);
                    }
                }
                Some(page) => {
                    if let Some(s) = self.pics.get_mut(&(path, page)) {
                        s.want = None;
                    }
                }
            }
        }
        // Newest last: the workers take from the end, so the first asked for comes first.
        for (job, fresh) in wanted.into_iter().rev() {
            if fresh {
                jobs.retain(|j| j.key() != job.key());
                jobs.push(job);
            }
        }
        if !jobs.is_empty() {
            cv.notify_all();
        }
    }

    fn start(&mut self) -> Arc<(Mutex<Vec<Job>>, Condvar)> {
        let q: Arc<(Mutex<Vec<Job>>, Condvar)> = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (tx, rx) = mpsc::channel::<Done>();
        for _ in 0..2 {
            let (q, tx) = (q.clone(), tx.clone());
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
                    let done = match job {
                        Job::Open { path, stamp } => {
                            let r = std::panic::catch_unwind(|| pages::open(&path)).unwrap_or_else(|_| Err("Couldn't be read".into()));
                            Done::Opened(path, stamp, r)
                        }
                        Job::Draw { path, stamp, page, px, src } => {
                            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| src.draw(page, px))).unwrap_or_else(|_| Err("Couldn't be drawn".into()));
                            Done::Drawn(path, stamp, page, px, r)
                        }
                    };
                    if tx.send(done).is_err() {
                        return;
                    }
                }
            });
        }
        self.queue = Some(q.clone());
        self.rx = Some(rx);
        q
    }
}

impl Unit {
    fn word(self) -> &'static str {
        match self {
            Unit::Page => "page",
            Unit::Slide => "slide",
            Unit::Sheet => "sheet",
        }
    }
}

impl TilePages {
    /// A shader tile's Render Shader button, in its top right corner while it's pointed at or
    /// selected; "Drawing…" while it draws. `drawn`: the tile already shows its picture.
    pub(super) fn shader_control(&mut self, painter: &egui::Painter, inner: Rect, path: &Path, abs: &[u32], running: bool, drawn: bool, alpha: f32) {
        let ctx = painter.ctx().clone();
        let roomy = inner.width() >= 150.0;
        let label = match (running, drawn, roomy) {
            (true, _, _) => "Drawing…",
            (_, true, true) => "Render again",
            (_, false, true) => "Render Shader",
            _ => "Render",
        };
        let font = egui::FontId::proportional(12.5);
        let g = painter.layout_no_wrap(label.to_string(), font, Color32::from_white_alpha((240.0 * alpha) as u8));
        let r = Rect::from_min_size(pos2(inner.right() - g.size().x - 26.0, inner.top() + 6.0), g.size() + vec2(20.0, 10.0));
        let hot = !running && ctx.pointer_hover_pos().is_some_and(|p| r.contains(p));
        painter.rect_filled(r, r.height() / 2.0, Color32::from_black_alpha(((if hot { 230.0 } else { 195.0 }) * alpha) as u8));
        if hot {
            painter.rect_stroke(r, r.height() / 2.0, egui::Stroke::new(1.0, Color32::from_white_alpha(90)), egui::StrokeKind::Inside);
        }
        painter.galley(r.min + vec2(10.0, 5.0), g, Color32::WHITE);
        if running {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else {
            self.controls.push(Ctl { rect: r, path: path.to_path_buf(), abs: abs.to_vec(), act: Act::RenderShader });
            if hot && ctx.input(|i| i.pointer.time_since_last_movement()) > 0.5 {
                egui::Tooltip::always_open(ctx.clone(), painter.layer_id(), egui::Id::new(("tile-shader-tip", path)), egui::PopupAnchor::Pointer).gap(12.0).show(|ui| {
                    ui.label("Run this shader in Filescape's shader helper and show what it draws on the tile and in the preview");
                });
            }
        }
    }

    /// Draw a document tile's page counter and, while it's pointed at, selected or just turned
    /// (`show`), its arrows; and note them for the map's clicks. `inner` is the tile inside its
    /// frame, `bottom` the top of the name strip (the controls stay clear of the name and size).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_controls(&mut self, painter: &egui::Painter, inner: Rect, bottom: f32, path: &Path, abs: &[u32], n: usize, unit: Unit, show: bool, alpha: f32) {
        let ctx = painter.ctx().clone();
        let page = self.page(path);
        let room = room(inner);
        let pointer = ctx.pointer_hover_pos();
        let t = ctx.animate_bool_with_time(egui::Id::new(("tile-pages", path)), show && room != Room::Mark, 0.15) * alpha;
        // Lingering controls go once their time is up, even if nothing else moves.
        if let Some((p, at)) = &self.touched
            && p == path
            && let Some(left) = LINGER.checked_sub(at.elapsed())
        {
            ctx.request_repaint_after(left + Duration::from_millis(30));
        }
        let ink = |a: f32| Color32::from_white_alpha((240.0 * a) as u8);
        let back = |a: f32, hot: bool| Color32::from_black_alpha(((if hot { 225.0 } else { 195.0 }) * a) as u8);
        if room == Room::Mark {
            // Just the counter, small, in the top right corner, once there's room for it.
            if inner.width() >= 64.0 && inner.height() >= 40.0 {
                let g = painter.layout_no_wrap(counter(page, n), egui::FontId::proportional(10.0), ink(alpha));
                let pill = Rect::from_min_size(pos2(inner.right() - g.size().x - 14.0, inner.top() + 4.0), g.size() + vec2(10.0, 4.0));
                painter.rect_filled(pill, pill.height() / 2.0, back(alpha, false));
                painter.galley(pill.min + vec2(5.0, 2.0), g, Color32::WHITE);
            }
            return;
        }
        let full = room == Room::Full;
        let hot = |r: Rect| pointer.is_some_and(|p| r.contains(p));
        let mut tip = None;
        // The counter, along the bottom, always there once the document's pages are known; with
        // first and last either side of it on big tiles while the controls are up.
        let font = egui::FontId::proportional(if full { 13.0 } else { 11.5 });
        let g = painter.layout_no_wrap(counter(page, n), font, ink(alpha));
        let side = if full && t > 0.01 { 24.0 } else { 0.0 };
        let h = g.size().y + if full { 10.0 } else { 6.0 };
        let w = g.size().x + if full { 20.0 } else { 12.0 } + side * 2.0;
        let pill = Rect::from_center_size(pos2(inner.center().x, bottom - 6.0 - h / 2.0), vec2(w, h));
        let jump_rect = pill.shrink2(vec2(side, 0.0));
        let jump_hot = t > 0.5 && hot(jump_rect);
        painter.rect_filled(pill, h / 2.0, back(alpha.max(t), false));
        if jump_hot {
            painter.rect_filled(jump_rect.shrink(2.0), 4.0, Color32::from_white_alpha((40.0 * t) as u8));
        }
        let text_at = pos2(jump_rect.center().x - g.size().x / 2.0, pill.center().y - g.size().y / 2.0);
        if self.jump.as_ref().is_some_and(|j| j.path == path) {
            if let Some(j) = &mut self.jump {
                j.at = jump_rect;
            }
        } else {
            painter.galley(text_at, g, Color32::WHITE);
        }
        if t > 0.5 {
            self.controls.push(Ctl { rect: jump_rect, path: path.to_path_buf(), abs: abs.to_vec(), act: Act::Jump });
            if jump_hot {
                tip = Some(format!("Go to a {}…", unit.word()));
            }
        }
        if side > 0.0 {
            for (act, dir, r) in [(Act::First, -1.0, Rect::from_min_size(pill.min, vec2(side + 4.0, h))), (Act::Last, 1.0, Rect::from_min_size(pos2(pill.right() - side - 4.0, pill.top()), vec2(side + 4.0, h)))] {
                let live = if act == Act::First { page > 0 } else { page + 1 < n };
                let on = live && t > 0.5 && hot(r);
                if on {
                    painter.rect_filled(r.shrink(2.0), 6.0, Color32::from_white_alpha((40.0 * t) as u8));
                    tip = Some(format!("{} {}", if act == Act::First { "First" } else { "Last" }, unit.word()));
                }
                chevron(painter, r, dir, true, ink(t * if live { 1.0 } else { 0.3 }));
                if t > 0.5 {
                    self.controls.push(Ctl { rect: r, path: path.to_path_buf(), abs: abs.to_vec(), act });
                }
            }
        }
        if t > 0.01 {
            // The arrows, at the middle of the sides.
            let size = arrow_size(room);
            let cy = (inner.top() + bottom) / 2.0;
            for (act, dir) in [(Act::Prev, -1.0), (Act::Next, 1.0)] {
                let x = if dir < 0.0 { inner.left() + 6.0 } else { inner.right() - 6.0 - size.x };
                let r = Rect::from_min_size(pos2(x, cy - size.y / 2.0), size);
                let live = if act == Act::Prev { page > 0 } else { page + 1 < n };
                let on = live && t > 0.5 && hot(r);
                painter.rect_filled(r, 6.0, back(t, on));
                if on {
                    painter.rect_stroke(r, 6.0, Stroke::new(1.0, Color32::from_white_alpha((120.0 * t) as u8)), egui::StrokeKind::Inside);
                    let key = if act == Act::Prev { "Left arrow" } else { "Right arrow" };
                    tip = Some(format!("{} {}  ({key} when selected, or Shift+wheel)", if act == Act::Prev { "Previous" } else { "Next" }, unit.word()));
                }
                chevron(painter, r, dir, false, ink(t * if live { 1.0 } else { 0.3 }));
                if t > 0.5 {
                    self.controls.push(Ctl { rect: r, path: path.to_path_buf(), abs: abs.to_vec(), act });
                }
            }
        }
        // The menu button, in the top right corner of big tiles.
        if full && t > 0.01 {
            let r = Rect::from_min_size(pos2(inner.right() - 34.0, inner.top() + 6.0), vec2(28.0, 22.0));
            let on = t > 0.5 && hot(r);
            painter.rect_filled(r, 6.0, back(t, on));
            for k in -1..=1 {
                painter.circle_filled(r.center() + vec2(k as f32 * 6.0, 0.0), 1.8, ink(t));
            }
            if on {
                tip = Some(format!("Show this {} in the preview pane, and more", unit.word()));
            }
            if t > 0.5 {
                self.controls.push(Ctl { rect: r, path: path.to_path_buf(), abs: abs.to_vec(), act: Act::Menu });
            }
        }
        if let Some(text) = tip.filter(|_| self.jump.is_none() && self.menu.is_none()) {
            let id = egui::Id::new(("tile-pages-tip", path));
            let rest = ctx.input(|i| i.pointer.time_since_last_movement());
            if rest > 0.5 {
                egui::Tooltip::always_open(ctx.clone(), painter.layer_id(), id, egui::PopupAnchor::Pointer).gap(12.0).show(|ui| {
                    ui.label(text);
                });
            } else {
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }

    /// The box for typing a page number, over the counter of the tile it's for. Closes when
    /// the page is chosen, on Escape, or when it loses the keyboard.
    pub(super) fn jump_box(&mut self, ctx: &egui::Context, drawn: &HashSet<PathBuf>) {
        let Some(j) = &mut self.jump else { return };
        if !drawn.contains(&j.path) {
            self.jump = None;
            return;
        }
        let n = self.counts.get(&j.path).map(|c| c.1).unwrap_or(1);
        let id = egui::Id::new("tile-page-jump");
        let mut go = None;
        let mut close = false;
        egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(j.at.left_top()).show(ctx, |ui| {
            egui::Frame::new().fill(Color32::from_black_alpha(225)).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let digits = n.to_string().len().max(2) as f32;
                    let edit = egui::TextEdit::singleline(&mut j.text).desired_width(digits * 9.0 + 6.0).horizontal_align(egui::Align::RIGHT).font(egui::FontId::proportional(13.0));
                    let r = ui.add(edit);
                    if j.fresh {
                        r.request_focus();
                        let mut state = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(j.text.chars().count()))));
                        state.store(ui.ctx(), r.id);
                        j.fresh = false;
                    }
                    ui.label(egui::RichText::new(format!("/ {n}")).color(Color32::from_white_alpha(220)).size(13.0));
                    if r.lost_focus() {
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            go = parse_page(&j.text, n);
                        }
                        close = true;
                    } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
        });
        let path = j.path.clone();
        if let Some(p) = go {
            self.touched = Some((path.clone(), Instant::now()));
            self.go(&path, p);
        }
        if close || go.is_some() {
            self.jump = None;
        }
    }

    /// The menu of the tile it was opened on. Returns what was picked, with the tile.
    pub(super) fn menu_box(&mut self, ctx: &egui::Context, drawn: &HashSet<PathBuf>) -> Option<(Pick, PathBuf, Vec<u32>)> {
        let (path, abs, at) = self.menu.clone()?;
        if !drawn.contains(&path) {
            self.menu = None;
            return None;
        }
        let unit = self.count(&path).map(|c| c.1).unwrap_or(Unit::Page);
        let page = self.page(&path);
        let word = unit.word();
        let mut pick = None;
        let mut close = false;
        let area = egui::Area::new(egui::Id::new("tile-page-menu")).order(egui::Order::Foreground).fixed_pos(at.left_bottom() + vec2(0.0, 4.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(240.0);
                if ui.button(format!("Show This {} in the Preview Pane", title(word))).clicked() {
                    pick = Some(Pick::ShowInPane);
                }
                let mut sync = self.sync;
                if ui.checkbox(&mut sync, "Keep in Step with the Preview Pane").on_hover_text(format!("Turning the {word} here turns it in the preview pane, and the other way round, for the selected file")).changed() {
                    self.sync = sync;
                    self.synced = None;
                    close = true;
                }
                ui.separator();
                if ui.add_enabled(page > 0, egui::Button::new(format!("Back to the First {}", title(word)))).clicked() {
                    self.touched = Some((path.clone(), Instant::now()));
                    self.go(&path, 0);
                    close = true;
                }
                if ui.button("Open").on_hover_text("Open it in its usual app").clicked() {
                    pick = Some(Pick::Open);
                }
                if ui.button("Quick Look").on_hover_text(format!("A large preview, at this {word}")).clicked() {
                    pick = Some(Pick::QuickLook);
                }
            });
        });
        let clicked_away = ctx.input(|i| i.pointer.any_pressed()) && !ctx.pointer_hover_pos().is_some_and(|p| area.response.rect.contains(p) || at.contains(p));
        if pick.is_some() || close || clicked_away || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.menu = None;
        }
        pick.map(|p| (p, path, abs))
    }

    /// Keep the selected document's tile and the preview pane on the same page, when asked to:
    /// whichever moved since last time, the other follows.
    pub(super) fn keep_in_step(&mut self, ctx: &egui::Context, selected: Option<&Path>) {
        let Some(path) = selected.filter(|_| self.sync).filter(|p| self.count(p).is_some()) else {
            self.synced = None;
            return;
        };
        let tile = self.page(path);
        let pane = super::preview::pane_page(ctx, path);
        match self.synced.take() {
            Some((p, t, last_pane, settling)) if p == path => {
                if t != tile {
                    super::preview::pane_goto(ctx, path, tile);
                    self.synced = Some((p, tile, pane, true));
                    return;
                }
                if !settling && pane.is_some() && pane != last_pane {
                    self.go(path, pane.unwrap_or(0));
                }
                self.synced = Some((p, self.page(path), pane, false));
            }
            // Newly in step: the pane goes to the tile's page.
            _ => {
                super::preview::pane_goto(ctx, path, tile);
                self.synced = Some((path.to_path_buf(), tile, pane, true));
            }
        }
    }

    /// Open the page-number box over a tile's counter.
    pub(super) fn start_jump(&mut self, path: &Path, at: Rect) {
        self.jump = Some(Jump { path: path.to_path_buf(), text: (self.page(path) + 1).to_string(), at, fresh: true });
    }
}

fn title(word: &str) -> String {
    let mut c = word.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// How much of the page controls a tile this size gets.
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
pub(super) enum Room {
    /// Too small for controls: at most a mark saying there are more pages.
    Mark,
    /// Arrows and a compact counter.
    Arrows,
    /// Arrows, first and last, and a counter you can click to type a page.
    Full,
}

pub(super) fn room(inner: Rect) -> Room {
    if inner.width() >= 300.0 && inner.height() >= 220.0 {
        Room::Full
    } else if inner.width() >= 120.0 && inner.height() >= 96.0 {
        Room::Arrows
    } else {
        Room::Mark
    }
}

/// "3 / 16" for the counter.
pub(super) fn counter(page: usize, n: usize) -> String {
    format!("{} / {}", page + 1, n)
}

/// Draw a chevron (`dir` −1 left, +1 right) centred in `r`; `bar` adds a stop line for
/// first and last.
pub(super) fn chevron(p: &egui::Painter, r: Rect, dir: f32, bar: bool, color: Color32) {
    let c = r.center();
    let s = (r.height().min(r.width()) * 0.22).clamp(3.0, 8.0);
    let stroke = Stroke::new((s * 0.38).clamp(1.4, 2.4), color);
    let tip = pos2(c.x + dir * s * 0.5, c.y);
    p.line_segment([pos2(c.x - dir * s * 0.5, c.y - s), tip], stroke);
    p.line_segment([tip, pos2(c.x - dir * s * 0.5, c.y + s)], stroke);
    if bar {
        let x = c.x + dir * (s * 0.5 + stroke.width * 1.6);
        p.line_segment([pos2(x, c.y - s), pos2(x, c.y + s)], stroke);
    }
}

/// The size of an arrow button for a tile with this much room.
pub(super) fn arrow_size(room: Room) -> Vec2 {
    if room == Room::Full { vec2(30.0, 44.0) } else { vec2(22.0, 32.0) }
}

/// Parse a typed page number (from 1) into a page index, kept within the document.
pub(super) fn parse_page(text: &str, n: usize) -> Option<usize> {
    let v: usize = text.trim().parse().ok()?;
    Some(v.clamp(1, n.max(1)) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_cover_the_tile() {
        assert_eq!(bucket(100.0), 512);
        assert_eq!(bucket(512.0), 512);
        assert_eq!(bucket(700.0), 1024);
        assert_eq!(bucket(9000.0), 2400);
    }

    #[test]
    fn typed_pages_stay_in_the_document() {
        assert_eq!(parse_page("3", 10), Some(2));
        assert_eq!(parse_page(" 0 ", 10), Some(0));
        assert_eq!(parse_page("99", 10), Some(9));
        assert_eq!(parse_page("x", 10), None);
        assert_eq!(counter(2, 16), "3 / 16");
    }

    #[test]
    fn controls_grow_with_the_tile() {
        let r = |w: f32, h: f32| Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        assert_eq!(room(r(90.0, 80.0)), Room::Mark);
        assert_eq!(room(r(160.0, 120.0)), Room::Arrows);
        assert_eq!(room(r(400.0, 300.0)), Room::Full);
    }

    /// Each document keeps its own page, within its pages; turning one leaves the others.
    #[test]
    fn each_tile_keeps_its_own_page() {
        let dir = std::env::temp_dir().join(format!("filescape-tilepages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.pdf"), dir.join("b.pdf"));
        std::fs::write(&a, crate::pages::tests::sample_pdf(6)).unwrap();
        std::fs::write(&b, crate::pages::tests::sample_pdf(3)).unwrap();
        let ctx = egui::Context::default();
        let mut t = TilePages::default();
        for _ in 0..400 {
            t.poll(&ctx);
            let ka = t.want_doc(&a, 1);
            let kb = t.want_doc(&b, 1);
            t.flush();
            if ka.is_some() && kb.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(t.count(&a), Some((6, Unit::Page)));
        assert!(t.act(&a, Act::Next));
        assert!(t.act(&a, Act::Next));
        assert!(t.act(&b, Act::Last));
        assert!(!t.act(&b, Act::Next), "no page after the last");
        assert_eq!((t.page(&a), t.page(&b)), (2, 2));
        assert!(t.act(&a, Act::First));
        assert!(!t.act(&a, Act::Prev), "no page before the first");
        assert_eq!((t.page(&a), t.page(&b)), (0, 2));
        // Page 3 of a is drawn, at the size asked for, and shown.
        t.go(&a, 3);
        let mut got = None;
        for _ in 0..400 {
            t.poll(&ctx);
            t.want_doc(&a, 1);
            got = t.picture(&a, 1, 3, 400.0, true);
            t.flush();
            if got.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let Some(View::Tex(tex)) = got else { panic!("page drawn") };
        let size = tex.size_vec2();
        // Page 3 is landscape: 512 across.
        assert_eq!(size.x.max(size.y), 512.0);
        assert!(size.x > size.y);
        // Kept in step with the preview pane: the tile's turns go to the pane, the pane's come back.
        let goto = |ctx: &egui::Context| ctx.data_mut(|d| d.remove_temp::<usize>(egui::Id::new(("pane-goto", a.as_path()))));
        let pane_at = |ctx: &egui::Context, p: usize| ctx.data_mut(|d| d.insert_temp(egui::Id::new(("pane-page", a.as_path())), p));
        t.keep_in_step(&ctx, Some(&a));
        assert_eq!(goto(&ctx), None, "off unless asked for");
        t.sync = true;
        t.keep_in_step(&ctx, Some(&a));
        assert_eq!(goto(&ctx), Some(3));
        pane_at(&ctx, 3);
        t.keep_in_step(&ctx, Some(&a));
        t.act(&a, Act::Next);
        t.keep_in_step(&ctx, Some(&a));
        assert_eq!(goto(&ctx), Some(4));
        pane_at(&ctx, 4);
        t.keep_in_step(&ctx, Some(&a));
        pane_at(&ctx, 1);
        t.keep_in_step(&ctx, Some(&a));
        assert_eq!(t.page(&a), 1, "the pane's page comes back to the tile");
        assert_eq!(goto(&ctx), None);
        // A changed file is opened again.
        assert_eq!(t.want_doc(&a, 2), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
