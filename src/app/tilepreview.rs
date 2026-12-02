//! What's in a file, shown on the map and beside it.
//!
//! - Tile previews: as you zoom in, a file tile that grows big enough on screen shows its
//!   contents instead of a flat colour: a picture, a video frame, a PDF's first page, or the
//!   first lines of a text file or Word/OpenDocument document. Everything is read on the
//!   thumbnail workers (see `thumbs.rs`), only for tiles on screen, newest first, and kept in a
//!   memory-limited cache, so zooming never waits for a file. Small tiles get a small picture
//!   and big ones a sharper one, with the small one shown until it's ready. Only files on this
//!   computer are read: cloud files that aren't downloaded, mounted cloud drives, servers and
//!   archives never are, so zooming can't start a download.
//! - The Storage Analysis preview pane: the clicked tile's preview and facts about it.

use super::preview::Content;
use super::thumbs::{self, Config, Pic, Thumbs};
use crate::kit::icons::Icon;
use super::*;
use crate::fsys::listing::Entry;
use eframe::egui::Vec2;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

/// Tiles start to show a preview at this size (points) and show it fully at `FULL`.
const MIN: Vec2 = vec2(70.0, 52.0);
const FULL: Vec2 = vec2(110.0, 82.0);
/// Picture sizes: the small one for most tiles, the sharp one once a tile is bigger than
/// `SHARP_FROM` pixels across.
const SMALL: u32 = 320;
const SHARP: u32 = 1024;
const SHARP_FROM: f32 = 400.0;
/// Most tiles given a preview in one frame (the biggest first).
const MOST: usize = 160;
/// Tiles at least this big now, or where a zoom is heading, are read ahead of need (the small
/// picture, and the sharp one for those heading past `SHARP_FROM`), at most `AHEAD_MOST` of them,
/// so zooming in finds most pictures ready rather than starting to read them as tiles arrive.
const AHEAD_MIN: Vec2 = vec2(36.0, 27.0);
const AHEAD_MOST: usize = 64;
/// Previews fade in over this long once loaded.
const FADE_IN: f32 = 0.18;
/// A preview off the map for less than this (a frame or two while the map swaps its tile sets,
/// or a tile pushed out of the `MOST` biggest) comes straight back rather than fading in again.
const KEEP: f32 = 0.6;

pub(super) struct TilePreviews {
    small: Thumbs,
    sharp: Thumbs,
    /// When each preview on screen first appeared, for the fade-in, and when it was last drawn.
    born: HashMap<PathBuf, (Instant, Instant)>,
    /// A two-tone check, repeated behind pictures so transparent parts show as transparent
    /// rather than taking the tile's colour.
    checker: Option<egui::TextureHandle>,
    /// The video tile under the pointer, playing silently on the tile.
    hover_video: Option<HoverVideo>,
    /// A video tile the pointer has just come to rest on, and since when.
    hover_wait: Option<(PathBuf, Instant)>,
    /// Pages turned on document tiles (see `tilepages.rs`).
    pub(super) pages: super::tilepages::TilePages,
    /// Play buttons and seek bars on sound and video tiles, being drawn this frame and as drawn
    /// last frame (for the map's clicks).
    pub(super) media: Vec<super::tilemedia::MCtl>,
    pub(super) media_last: Vec<super::tilemedia::MCtl>,
    /// How strongly each tile's preview was drawn this frame (paths from the folder on show), so
    /// its kind icon fades out as the preview fades in.
    drawn: HashMap<Vec<u32>, f32>,
}

impl TilePreviews {
    /// A picture of a file one of the tile caches already holds (sharp first).
    pub(super) fn any_tex(&self, path: &std::path::Path) -> Option<egui::TextureHandle> {
        self.sharp.any_tex(path).or_else(|| self.small.any_tex(path))
    }

    /// Stop the silent video under the pointer (the preview player takes over).
    pub(super) fn drop_hover_video(&mut self) {
        self.hover_video = None;
        self.hover_wait = None;
    }
}

struct HoverVideo {
    path: PathBuf,
    video: crate::video::Video,
    tex: Option<egui::TextureHandle>,
    serial: u64,
}

/// How long the pointer rests on a video tile before it plays (so sweeping across the map
/// doesn't start one after another).
const HOVER_PLAY_AFTER: f32 = 0.35;

impl Default for TilePreviews {
    fn default() -> Self {
        TilePreviews {
            small: Thumbs::with(Config { max: SMALL, local_only: true, text: true, budget: 96 << 20 }),
            sharp: Thumbs::with(Config { max: SHARP, local_only: true, text: false, budget: 160 << 20 }),
            born: HashMap::new(),
            checker: None,
            hover_video: None,
            hover_wait: None,
            pages: Default::default(),
            media: Vec::new(),
            media_last: Vec::new(),
            drawn: HashMap::new(),
        }
    }
}

/// Whether a tile for this file can show what's in it.
pub(super) fn previewable(name: &str) -> bool {
    // A name the registry doesn't know may still be text: the worker looks at its contents.
    thumbs::wants_thumb(name) || thumbs::text_kind(name).is_some() || (crate::formats::by_name(name).is_none() && !crate::formats::never_text(name))
}

/// Whether reading this file is safe while zooming: its data is on this computer.
pub(super) fn readable_here(n: &Node) -> bool {
    n.flags & (scan::store::NOT_LOCAL | scan::store::MOUNT) == 0
}

enum Got {
    Tex(egui::TextureId, Vec2),
    Text(Arc<str>),
    Wave(Arc<[f32]>),
}

/// Kind icons: tiles at least this big (points) can get one, and the icon is drawn at most
/// `KIND_MOST` points across, from `KIND_FROM` (fading in up to `KIND_FULL`).
const KIND_TILE: Vec2 = vec2(14.0, 14.0);
const KIND_FROM: f32 = 8.0;
const KIND_FULL: f32 = 12.0;
const KIND_MOST: f32 = 34.0;
/// Most kind icons drawn in one frame.
const KIND_TILES: usize = 3000;

/// The icon for what kind of file this is, from its name alone (nothing is read): text, code,
/// a picture, a video, a sound… None when the name doesn't say.
pub(super) fn kind_icon(name: &str) -> Option<Icon> {
    use crate::categories::Category as G;
    use crate::formats::Category as C;
    let group = crate::categories::of(name);
    if let Some(f) = crate::formats::by_name(name) {
        return Some(match f.category {
            C::Picture | C::LinearPicture | C::Raw | C::Photoshop | C::SystemPicture | C::Drawing | C::Texture | C::Science => Icon::Image,
            C::Video => Icon::Film,
            C::Audio | C::Midi | C::Music => Icon::Wave,
            C::Text if group == G::Code => Icon::Code,
            C::Text => Icon::Text,
            C::Pdf | C::Document | C::Saved => Icon::Document,
            C::Spreadsheet | C::Numbers => Icon::Table,
            C::Database => Icon::Database,
            C::Font => Icon::Font,
            C::Model | C::Splat | C::Scene | C::Cad => Icon::Cube,
            C::Colour | C::ColourLut => Icon::Palette,
            C::Map => Icon::Compass,
            C::AiModel => Icon::Sparkle,
            C::Program => Icon::Cpu,
            C::DiskImage => Icon::Drive,
        });
    }
    match group {
        G::Audio => Some(Icon::Wave),
        G::Video => Some(Icon::Film),
        G::Images => Some(Icon::Image),
        G::Models => Some(Icon::Sparkle),
        G::Archives => Some(Icon::Archive),
        G::Documents => Some(Icon::Document),
        G::Code => Some(Icon::Code),
        G::Programs => Some(Icon::Cpu),
        G::DiskImages => Some(Icon::Drive),
        G::Applications | G::Other => crate::formats::never_text(name).then_some(Icon::Binary),
    }
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl App {
    /// Draw previews on the file tiles big enough for one. Returns the tiles (paths from the
    /// folder on show) that got one, so their names are drawn on the preview's caption instead.
    /// A video tile under the pointer (`hover`, a path from the folder on show) plays silently.
    pub(super) fn draw_tile_previews(&mut self, painter: &egui::Painter, tree: &Node, root: &[u32], bounds: Rect, hover: Option<&[u32]>) -> HashSet<Vec<u32>> {
        let mut shown = HashSet::new();
        let ctx = painter.ctx().clone();
        self.tile_prev.small.poll(&ctx);
        self.tile_prev.sharp.poll(&ctx);
        self.tile_prev.pages.poll(&ctx);
        self.tile_prev.media_last = std::mem::take(&mut self.tile_prev.media);
        self.tile_prev.drawn.clear();
        if !self.settings.tile_previews || self.map.in_transition() {
            self.tile_prev.hover_video = None;
            self.tile_prev.hover_wait = None;
            self.tile_prev.pages.flush();
            return shown;
        }
        let mut rested_seen = false;
        // Document tiles drawn this frame (the page-number box closes if its tile goes).
        let mut docs_drawn = HashSet::new();
        let mut hover_seen = false;
        let Some(zroot) = tree.at(root) else { return shown };
        let tiles: Vec<(Rect, Vec<u32>, f32)> = self
            .map
            .labels(bounds)
            .into_iter()
            .filter(|(r, _, _)| r.width() >= MIN.x && r.height() >= MIN.y)
            .map(|(r, l, a)| (r, l.path.clone(), a))
            .collect();
        // The biggest on screen first, but tiles already showing a preview before the rest, so
        // tiles of much the same size don't take turns at the cut as the map moves.
        let shown_before = |rel: &[u32]| {
            let mut abs = root.to_vec();
            abs.extend_from_slice(rel);
            self.tile_prev.born.contains_key(&self.full_path(&abs))
        };
        let mut tiles: Vec<(Rect, Vec<u32>, f32, bool)> = tiles.into_iter().map(|(r, l, a)| { let s = shown_before(&l); (r, l, a, s) }).collect();
        tiles.sort_by(|a, b| b.3.cmp(&a.3).then(b.0.intersect(bounds).area().total_cmp(&a.0.intersect(bounds).area())));
        tiles.truncate(MOST);
        let ppp = ctx.pixels_per_point();
        let now = Instant::now();
        let mut fading = false;
        // Files asked for below, so read-ahead doesn't ask again.
        let mut asked: HashSet<Vec<u32>> = HashSet::new();
        for (r, rel, a, _) in tiles {
            let Some(n) = zroot.at(&rel) else { continue };
            if n.is_dir || !previewable(&n.name) || !readable_here(n) {
                continue;
            }
            asked.insert(rel.clone());
            let mut abs = root.to_vec();
            abs.extend_from_slice(&rel);
            let path = self.full_path(&abs);
            let stamp = thumbs::stamp(n.logical, n.modified);
            let big = r.width().max(r.height()) * ppp > SHARP_FROM;
            // A document you can page through: its own page, drawn at the size the tile needs,
            // once it's being looked at (pointed at for a moment, selected, or turned already)
            // or is shown bigger than the sharp picture.
            let pageable = crate::pages::unit_of(&n.name).is_some();
            let is_hover = hover == Some(&rel[..]);
            let is_sel = self.selected.as_deref() == Some(&abs[..]);
            let mut doc = None;
            let mut page_pic = None;
            if pageable {
                let tp = &mut self.tile_prev.pages;
                let page = tp.page(&path);
                let long = r.width().max(r.height()) * ppp;
                let rested = is_hover && tp.rested(&path, now);
                rested_seen |= is_hover;
                // A sheet's or slide's text is cheap: once a document is known to have several,
                // its tile shows just the one on show, never the text of them all run together.
                let several_text = tp.count(&path).is_some_and(|(c, u)| c > 1 && u.is_text());
                let looked = is_sel || page > 0 || tp.lingers(&path) || rested || several_text;
                let needs_sharp = long > SHARP as f32 * 1.15 && !crate::pages::unit_of(&n.name).is_some_and(|u| u.is_text());
                if looked || needs_sharp {
                    doc = tp.want_doc(&path, stamp);
                }
                if looked || page > 0 || needs_sharp {
                    page_pic = tp.picture(&path, stamp, page, long, looked).map(|v| match v {
                        super::tilepages::View::Tex(t) => Got::Tex(t.id(), t.size_vec2()),
                        super::tilepages::View::Text(t) => Got::Text(t),
                    });
                }
                docs_drawn.insert(path.clone());
            }
            let tp = &mut self.tile_prev;
            let got = {
                let pick = |p: &Pic| match p {
                    Pic::Tex(t) => Got::Tex(t.id(), t.size_vec2()),
                    Pic::Text(s) => Got::Text(s.clone()),
                    Pic::Wave(w) => Got::Wave(w.clone()),
                };
                let sound = crate::media::media_of(&n.name) == Some(crate::media::Media::Audio);
                let sharpens = !sound && thumbs::text_kind(&n.name).is_none();
                // Whichever picture is ready stands in while the one for this size loads, so a
                // tile crossing `SHARP_FROM` either way never goes blank.
                if big && sharpens {
                    tp.sharp.pic(&path, stamp, n.logical).map(pick).or_else(|| tp.small.pic(&path, stamp, n.logical).map(pick))
                } else {
                    tp.small.pic(&path, stamp, n.logical).map(pick).or_else(|| tp.sharp.ready(&path, stamp).map(pick).filter(|_| sharpens))
                }
            };
            let Some(got) = page_pic.or(got) else { continue };
            let badge = tp.sharp.badge(&path).or_else(|| tp.small.badge(&path));
            let born = {
                let e = tp.born.entry(path.clone()).or_insert((now, now));
                e.1 = now;
                e.0
            };
            let fade_in = (now.duration_since(born).as_secs_f32() / FADE_IN).min(1.0);
            fading |= fade_in < 1.0;
            let alpha = a * fade_in * smooth(MIN.x, FULL.x, r.width()) * smooth(MIN.y, FULL.y, r.height());
            self.tile_prev.drawn.insert(rel.clone(), alpha);
            if alpha < 0.02 {
                continue;
            }
            // A frame of the tile's own colour stays round the preview, so the map still reads
            // by type.
            let inner = r.shrink((r.width().min(r.height()) * 0.03).clamp(2.0, 6.0));
            let clip = inner.intersect(painter.clip_rect());
            if clip.width() <= 0.0 || clip.height() <= 0.0 {
                continue;
            }
            let p = painter.with_clip_rect(clip);
            // Pages are shown whole on a dark backdrop: PDFs, and other documents of several pages
            // (a single-page TIFF stays a picture filling its tile).
            let pdf = crate::media::media_of(&n.name) == Some(crate::media::Media::Pdf) || (pageable && self.tile_prev.pages.count(&path).is_some_and(|c| c.0 > 1));
            // The video under the pointer plays on its tile, silently, round and round.
            let mut got = got;
            let is_picture = matches!(got, Got::Tex(..));
            let media = crate::media::media_of(&n.name);
            let is_video = media == Some(crate::media::Media::Video);
            // A video started from its tile (or the preview) plays here, with its sound.
            let preview_video = if is_video { self.tile_video_frame(&ctx, &path) } else { None };
            if let Some((id, size)) = preview_video {
                got = Got::Tex(id, size);
            } else if hover == Some(&rel[..]) && alpha > 0.9 && is_video && crate::video::supported() {
                hover_seen = true;
                if let Some(frame) = self.hover_video_frame(&ctx, &path, now) {
                    got = frame;
                }
            }
            match got {
                Got::Tex(id, size) if pdf => {
                    // A page: all of it, on a dark backdrop.
                    p.rect_filled(inner, 2.0, Color32::from_black_alpha((150.0 * alpha) as u8));
                    let s = ((inner.width() - 8.0) / size.x).min((inner.height() - 8.0) / size.y).max(0.0);
                    let page = Rect::from_center_size(inner.center(), size * s);
                    p.image(id, page, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
                }
                Got::Tex(id, size) => {
                    // Checks behind it, seen only through transparent pixels.
                    let checker = self.tile_prev.checker.get_or_insert_with(|| {
                        let (a, b) = (Color32::from_gray(46), Color32::from_gray(62));
                        let img = egui::ColorImage::new([2, 2], vec![a, b, b, a]);
                        let opts = egui::TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Nearest, wrap_mode: egui::TextureWrapMode::Repeat, mipmap_mode: None };
                        ctx.load_texture("tile-checker", img, opts)
                    });
                    // Two checks per 16 points, fixed to the tile so they don't crawl as it moves.
                    let cells = inner.size() / 16.0;
                    p.image(checker.id(), inner, Rect::from_min_max(pos2(0.0, 0.0), pos2(cells.x, cells.y)), Color32::WHITE.gamma_multiply(alpha));
                    // A picture fills the tile, cropped to its shape from the middle.
                    let s = (inner.width() / size.x).max(inner.height() / size.y);
                    let (fx, fy) = (inner.width() / (size.x * s), inner.height() / (size.y * s));
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(fx, fy));
                    p.image(id, inner, uv, Color32::WHITE.gamma_multiply(alpha));
                }
                Got::Wave(w) => {
                    // A sound: its waveform in the tile's colour, on a dark version of it.
                    let c = self.node_color(n, &abs);
                    p.rect_filled(inner, 2.0, style::blend(Color32::from_rgb(14, 15, 18), c, 0.22).gamma_multiply(alpha));
                    let strip = if inner.height() >= 60.0 { 22.0 } else { 0.0 };
                    let area = Rect::from_min_max(inner.min + vec2(6.0, 6.0), pos2(inner.max.x - 6.0, inner.max.y - 6.0 - strip));
                    // Each bar the loudest of a fixed run of the waveform's stretches, so the shape
                    // holds still as the tile grows rather than shimmering.
                    let k = wave_run(w.len(), ((area.width() / 3.0) as usize).max(8));
                    let bars = w.len() / k;
                    let bw = area.width() / bars.max(1) as f32;
                    let mid = area.center().y;
                    let ink = style::blend(c, Color32::WHITE, 0.15).gamma_multiply(alpha);
                    for i in 0..bars {
                        let v = w[i * k..(i + 1) * k].iter().copied().fold(0.0, f32::max);
                        let h = (v * area.height() * 0.5).max(0.75);
                        let x = area.left() + i as f32 * bw;
                        p.rect_filled(Rect::from_min_max(pos2(x + bw * 0.15, mid - h), pos2(x + bw * 0.85, mid + h)), 1.0, ink);
                    }
                }
                Got::Text(text) if text.starts_with(thumbs::TABLE) => {
                    let c = self.node_color(n, &abs);
                    draw_table(&p, inner, &text, c, alpha);
                }
                Got::Text(text) if is_markdown(&n.name) => {
                    p.rect_filled(inner, 2.0, Color32::from_rgb(20, 22, 26).gamma_multiply(alpha));
                    let body = (inner.width() / 40.0).clamp(7.5, 15.0);
                    let mut job = markdown_job(&text, body, alpha);
                    job.wrap.max_width = (inner.width() - 14.0).max(10.0);
                    let galley = p.layout_job(job);
                    p.galley(inner.min + vec2(7.0, 6.0), galley, Color32::WHITE);
                }
                Got::Text(text) => {
                    // A page of text, as much as fits; the type grows as the tile does.
                    p.rect_filled(inner, 2.0, Color32::from_rgb(20, 22, 26).gamma_multiply(alpha));
                    let size = (inner.width() / 46.0).clamp(7.0, 15.0);
                    let font = FontId::monospace(size);
                    let row = size * 1.3;
                    let rows = ((inner.height() - 22.0) / row).max(1.0) as usize;
                    let cols = ((inner.width() - 10.0) / (size * 0.6)).max(4.0) as usize;
                    let shown_text = wrap(&text, cols, rows);
                    p.text(inner.min + vec2(6.0, 5.0), Align2::LEFT_TOP, shown_text, font, Color32::from_rgb(214, 218, 224).gamma_multiply(alpha));
                }
            }
            // A splat scene's format and splat count, in a pill at the top left.
            if let Some(b) = badge.filter(|_| inner.width() >= 110.0 && inner.height() >= 70.0) {
                let font = FontId::proportional((r.width() / 26.0).clamp(10.0, 13.0));
                let galley = p.layout_no_wrap(b.to_string(), font, Color32::from_white_alpha(240).gamma_multiply(alpha));
                let pill = Rect::from_min_size(inner.min + vec2(6.0, 6.0), galley.size() + vec2(12.0, 6.0));
                p.rect_filled(pill, pill.height() / 2.0, Color32::from_black_alpha((170.0 * alpha) as u8));
                p.galley(pill.min + vec2(6.0, 3.0), galley, Color32::WHITE);
            }
            // The name on a dark strip along the bottom.
            let mut strip_top = inner.bottom();
            if inner.height() >= 60.0 {
                let font = FontId::proportional((r.width() / 22.0).clamp(11.0, 14.0));
                let strip = Rect::from_min_max(pos2(inner.left(), inner.bottom() - font.size - 8.0), inner.max);
                strip_top = strip.top();
                p.rect_filled(strip, 0.0, Color32::from_black_alpha((165.0 * alpha) as u8));
                let text = format!("{}  ·  {}", n.name, scan::human(n.size));
                p.text(pos2(strip.left() + 6.0, strip.center().y), Align2::LEFT_CENTER, text, font, Color32::from_white_alpha(240).gamma_multiply(alpha));
            }
            // Sounds and videos: play / pause, and where it's at.
            if media == Some(crate::media::Media::Audio) || is_video {
                self.draw_tile_media(&p, inner, strip_top, &abs, &path, is_video, alpha);
            }
            // A document of more than one page: its counter, and arrows while it's looked at.
            let known = doc.or_else(|| self.tile_prev.pages.count(&path).filter(|_| pageable));
            if let Some((count, unit)) = known.filter(|k| k.0 > 1 && alpha > 0.5) {
                let show = is_hover || is_sel || self.tile_prev.pages.lingers(&path) || self.tile_prev.pages.menu.as_ref().is_some_and(|m| m.0 == path);
                self.tile_prev.pages.draw_controls(&p, inner, strip_top, &path, &abs, count, unit, show, alpha);
            }
            // A shader that can be drawn: Render Shader on the tile while it's looked at.
            if alpha > 0.5 && inner.width() >= 80.0 && inner.height() >= 60.0 && self.tile_prev.small.renders(&path) {
                let running = crate::shaderrun::job(&path) == Some(crate::shaderrun::Job::Running);
                if is_hover || is_sel || running {
                    let drawn = is_picture;
                    self.tile_prev.pages.shader_control(&p, inner, &path, &abs, running, drawn, alpha);
                }
            }
            if alpha > 0.35 {
                shown.insert(rel);
            }
        }
        let tp = &mut self.tile_prev;
        if !hover_seen {
            tp.hover_video = None;
            tp.hover_wait = None;
        }
        tp.born.retain(|_, (_, last)| now.duration_since(*last).as_secs_f32() < KEEP);
        self.read_ahead(zroot, root, bounds, &asked, ppp);
        let tp = &mut self.tile_prev;
        tp.small.flush();
        tp.sharp.flush();
        if !rested_seen {
            tp.pages.no_rest();
        }
        tp.pages.jump_box(&ctx, &docs_drawn);
        let picked = tp.pages.menu_box(&ctx, &docs_drawn);
        let selected = self.selected.as_ref().map(|abs| self.full_path(abs));
        self.tile_prev.pages.keep_in_step(&ctx, selected.as_deref());
        if let Some((pick, path, abs)) = picked {
            self.tile_page_pick(&ctx, pick, &path, abs);
        }
        self.tile_prev.pages.flush();
        if fading {
            ctx.request_repaint();
        }
        shown
    }

    /// A small icon for the kind of file (text, picture, sound, binary…) on file tiles too small or
    /// too far away to show what's in them, so a zoomed-out map still says what its tiles are.
    /// Call after `draw_tile_previews` (an icon fades out as its tile's preview fades in).
    /// `named` gives, for tiles with a name drawn on them, how far down from the tile's top the
    /// writing goes: the icon sits in the room under it.
    pub(super) fn draw_kind_icons(&self, painter: &egui::Painter, zroot: &Node, root: &[u32], bounds: Rect, named: &HashMap<Vec<u32>, f32>) {
        if !self.settings.tile_kind_icons || self.map.in_transition() {
            return;
        }
        for (r, rel) in self.map.tiles_on_screen(bounds, KIND_TILE).into_iter().take(KIND_TILES) {
            let Some(n) = zroot.at(&rel) else { continue };
            if n.is_dir {
                continue;
            }
            let shown = self.tile_prev.drawn.get(&rel).copied().unwrap_or(0.0);
            if shown > 0.98 {
                continue;
            }
            let Some(icon) = kind_icon(&n.name) else { continue };
            let top = named.get(&rel).map_or(r.top(), |h| r.top() + h);
            let room = Rect::from_min_max(pos2(r.left() + 3.0, top + 2.0), pos2(r.right() - 3.0, r.bottom() - 3.0));
            let side = (room.width().min(room.height()) * 0.5).min(KIND_MOST);
            if side < KIND_FROM {
                continue;
            }
            let alpha = smooth(KIND_FROM, KIND_FULL, side) * (1.0 - shown);
            let mut abs = root.to_vec();
            abs.extend_from_slice(&rel);
            // Ink like the names': dark on light tiles, light on dark ones, half strength so the
            // tile's colour still leads.
            let c = self.node_color(n, &abs);
            let lum = (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0;
            let ink = if lum > 0.42 { Color32::from_rgb(10, 10, 12).gamma_multiply(0.55) } else { Color32::from_white_alpha(200) };
            let at = Rect::from_center_size(room.center(), vec2(side, side));
            let p = painter.with_clip_rect(r.intersect(painter.clip_rect()));
            crate::kit::icons::paint(&p, at, icon, ink.gamma_multiply(alpha));
        }
    }

    /// Ask for the previews of tiles not yet big enough for one but getting there: tiles nearly
    /// big enough now, and the ones a zoom in progress is heading for (see `MapView::ahead`).
    /// They're read after everything on show, so they never hold up a preview being looked at.
    fn read_ahead(&mut self, zroot: &Node, root: &[u32], bounds: Rect, asked: &HashSet<Vec<u32>>, ppp: f32) {
        let area = |r: &Rect| r.intersect(bounds).area().max(0.0);
        let mut ahead: Vec<(Rect, Vec<u32>)> = self
            .map
            .ahead(bounds, AHEAD_MIN)
            .into_iter()
            .filter(|(_, _, rel)| !asked.contains(rel))
            .map(|(now, there, rel)| (if area(&there) > area(&now) { there } else { now }, rel))
            .collect();
        ahead.sort_by(|a, b| area(&b.0).total_cmp(&area(&a.0)));
        let mut n = 0;
        for (r, rel) in ahead {
            if n >= AHEAD_MOST {
                break;
            }
            let Some(node) = zroot.at(&rel) else { continue };
            if node.is_dir || !previewable(&node.name) || !readable_here(node) {
                continue;
            }
            n += 1;
            let mut abs = root.to_vec();
            abs.extend_from_slice(&rel);
            let path = self.full_path(&abs);
            let stamp = thumbs::stamp(node.logical, node.modified);
            let tp = &mut self.tile_prev;
            tp.small.prefetch(&path, stamp, node.logical);
            let sound = crate::media::media_of(&node.name) == Some(crate::media::Media::Audio);
            if !sound && thumbs::text_kind(&node.name).is_none() && r.width().max(r.height()) * ppp > SHARP_FROM {
                tp.sharp.prefetch(&path, stamp, node.logical);
            }
        }
    }

    /// Do what was picked on a document tile's menu.
    fn tile_page_pick(&mut self, ctx: &egui::Context, pick: super::tilepages::Pick, path: &Path, abs: Vec<u32>) {
        use super::tilepages::Pick;
        let page = self.tile_prev.pages.page(path);
        match pick {
            Pick::Open => self.open_default(path.to_path_buf(), false, None),
            Pick::ShowInPane | Pick::QuickLook => {
                // Selected, so the pane (or Quick Look) shows it, at the tile's page.
                self.tile_prev.pages.pending_select = Some(abs);
                if !self.map_in_dock {
                    self.files.prefs.map_preview = true;
                }
                super::preview::pane_goto(ctx, path, page);
                if pick == Pick::QuickLook {
                    self.files.look.open = true;
                    self.files.look.from_map = true;
                }
            }
        }
    }

    /// The newest picture of the video playing under the pointer, starting it once the pointer
    /// has rested there a moment.
    fn hover_video_frame(&mut self, ctx: &egui::Context, path: &Path, now: Instant) -> Option<Got> {
        let tp = &mut self.tile_prev;
        if tp.hover_video.as_ref().is_some_and(|h| h.path != path) {
            tp.hover_video = None;
        }
        if tp.hover_video.is_none() {
            match &tp.hover_wait {
                Some((p, since)) if p == path => {
                    if now.duration_since(*since).as_secs_f32() < HOVER_PLAY_AFTER {
                        ctx.request_repaint_after(std::time::Duration::from_millis(60));
                        return None;
                    }
                }
                _ => {
                    tp.hover_wait = Some((path.to_path_buf(), now));
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                    return None;
                }
            }
            let c = ctx.clone();
            let video = crate::video::Video::start(path, false, move || c.request_repaint());
            tp.hover_video = Some(HoverVideo { path: path.to_path_buf(), video, tex: None, serial: 0 });
        }
        let h = tp.hover_video.as_mut()?;
        if h.video.state().ended {
            h.video.play();
        }
        if let Some(f) = h.video.take_frame(&mut h.serial) {
            let img = egui::ColorImage::from_rgba_unmultiplied(f.size, &f.rgba);
            match &mut h.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => h.tex = Some(ctx.load_texture("tile-video", img, egui::TextureOptions::LINEAR)),
            }
        }
        h.tex.as_ref().map(|t| Got::Tex(t.id(), t.size_vec2()))
    }

    // ---------- the Storage Analysis preview pane ----------

    /// The tile picked on the map, as a file to preview.
    pub(super) fn map_target(&self) -> Option<(PathBuf, Entry)> {
        let tree = self.shown_tree()?;
        let sel = self.selected.as_ref()?;
        let n = tree.at(sel)?;
        let e = Entry {
            name: n.name.clone(),
            is_dir: n.is_dir,
            is_link: false,
            hidden: false,
            size: n.logical,
            alloc: n.alloc,
            flags: n.flags,
            modified: n.modified,
            // An application gets its icon, details and Launch button, as in Files.
            bundle: if crate::apps::node_is_app(n) {
                crate::apps::Bundle::App.code()
            } else if n.is_dir {
                0
            } else {
                crate::apps::file_code(&n.name)
            },
        };
        Some((self.full_path(sel), e))
    }

    /// Space on the map: Quick Look for the picked file.
    pub(super) fn map_quick_look_key(&mut self, ctx: &egui::Context) {
        if self.files.look.open || ctx.egui_wants_keyboard_input() {
            return;
        }
        if self.map_target().is_some_and(|(_, e)| !e.is_dir) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.files.look.open = true;
            self.files.look.from_map = true;
        }
    }

    /// The pane at the right of the map: the clicked tile's preview and what's known about it.
    /// The preview takes all the room the facts under it leave in the pane (`tall` points high),
    /// so the facts sit at the bottom and pictures and videos get the space.
    pub(super) fn map_preview_pane(&mut self, ui: &mut egui::Ui, tall: f32) {
        let pal = style::pal(ui);
        let details = self.files.prefs.map_preview_tab == super::rails::PreviewTab::Details;
        let Some(tree) = self.shown_tree() else { return };
        let Some(sel) = self.selected.clone() else {
            // Nothing picked: say how to pick something.
            ui.add_space((tall * 0.28).max(30.0));
            ui.vertical_centered(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                crate::kit::icons::paint(ui.painter(), r, crate::kit::Icon::Treemap, pal.weak.gamma_multiply(0.6));
                ui.add_space(8.0);
                ui.label(egui::RichText::new("Nothing selected").strong());
                ui.add_space(2.0);
                ui.label(egui::RichText::new("Click a tile to see its preview and details here. Space opens a large preview.").color(pal.weak));
            });
            return;
        };
        let Some(n) = tree.at(&sel) else { return };
        let Some((path, e)) = self.map_target() else { return };
        if !e.is_dir {
            ui.horizontal(|ui| self.browse_bar(ui, super::browse::Src::Map, "⏶ / ⏷"));
        }
        let w = ui.available_width();
        let is_app = crate::apps::own_icon(e.bundle) && !crate::fsys::remote::is_remote(&path);
        let app_info = if is_app { self.files.app_info.get(ui.ctx(), &path, e.modified) } else { None };
        if details {
            // The Details tab: no big preview, everything known about it.
        } else if is_app {
            let (r, _) = ui.allocate_exact_size(vec2(w, 112.0), Sense::hover());
            self.icons.paint_app(ui, Rect::from_center_size(r.center(), vec2(96.0, 96.0)), &path, e.modified);
        } else if n.is_dir && !crate::fsys::remote::is_remote(&path) && !crate::packages::is_package(&path, &n.name) {
            // A folder: what's inside it, sized from the analysis; a click goes there on the map.
            let facts = ui.data(|d| d.get_temp::<f32>(egui::Id::new("map-preview-facts"))).unwrap_or(220.0);
            let above = ui.cursor().top() - ui.max_rect().top();
            let h = (tall - above - facts - 10.0).max(tall * 0.45).max(140.0);
            self.folder_tree(ui, &path, vec2(w, h), super::ftree::TreeIn::Map);
        } else if n.is_dir {
            let (r, _) = ui.allocate_exact_size(vec2(w, 96.0), Sense::hover());
            self.icons.paint(ui, Rect::from_center_size(r.center(), vec2(64.0, 64.0)), true, "", Color32::GRAY);
        } else if crate::fsys::remote::is_remote(&path) && !(thumbs::wants_thumb(&n.name) || thumbs::text_kind(&n.name).is_some()) {
            // Nothing worth fetching from a server.
        } else {
            // The facts' height as last drawn (they're drawn after the preview).
            let facts = ui.data(|d| d.get_temp::<f32>(egui::Id::new("map-preview-facts"))).unwrap_or(220.0);
            let above = ui.cursor().top() - ui.max_rect().top();
            let h = (tall - above - facts - 10.0).max(tall * 0.45).max(120.0);
            self.browse.src = Some(super::browse::Src::Map);
            self.preview_body(ui, &path, &e, vec2(w, h));
        }
        let facts_top = ui.cursor().top();
        ui.add_space(8.0);
        ui.add(egui::Label::new(egui::RichText::new(browser::node_name(n)).strong()).wrap());
        ui.add_space(4.0);
        let total = tree.size.max(1);
        if !details {
            // The Preview tab: what it is and how big, in one line; the rest is under Details.
            let what = browser::kind_of(n);
            let what = match app_info.as_ref().and_then(|d| d.info.as_ref()).and_then(|i| i.version.clone()) {
                Some(v) => format!("{what} · version {v}"),
                None => what,
            };
            let line = if n.is_dir { format!("{what} · {} · {} files", scan::human(n.size), group(n.files)) } else { format!("{what} · {}", scan::human(n.size)) };
            ui.add(egui::Label::new(egui::RichText::new(line).color(pal.weak)).wrap());
            ui.add_space(4.0);
            self.preview_actions(ui, &path, n.is_dir, &sel);
            let facts = ui.cursor().top() - facts_top;
            ui.data_mut(|d| d.insert_temp(egui::Id::new("map-preview-facts"), facts));
            return;
        }
        let folder = tree.at(&self.zoom).filter(|_| sel.starts_with(&self.zoom) && sel.len() > self.zoom.len());
        let mut go = None;
        egui::Grid::new("map-preview-facts").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            ui.weak("Kind");
            ui.label(browser::kind_of(n));
            ui.end_row();
            if is_app {
                // Its size and files are among the app's facts.
                super::preview::app_facts(ui, app_info.as_deref());
            } else {
                ui.weak("Size");
                ui.add(egui::Label::new(sizes_text(n, self.metric)).wrap());
                ui.end_row();
            }
            if !n.is_dir {
                ui.weak("Bytes");
                ui.label(group(n.logical));
                ui.end_row();
            }
            if n.is_dir && !is_app {
                ui.weak("Files");
                ui.label(group(n.files));
                ui.end_row();
            }
            ui.weak("Share");
            let mut share = format!("{:.1}% of the analysis", n.size as f64 * 100.0 / total as f64);
            if let Some(f) = folder.filter(|f| f.size > 0 && !std::ptr::eq(*f, &*tree)) {
                share.push_str(&format!(", {:.1}% of {}", n.size as f64 * 100.0 / f.size as f64, f.name));
            }
            ui.add(egui::Label::new(share).wrap());
            ui.end_row();
            if n.modified > 0 {
                ui.weak(if n.is_dir { "Newest" } else { "Modified" });
                ui.label(fmt_time(n.modified));
                ui.end_row();
            }
            if n.flags & scan::store::CLOUD != 0 || n.flags & scan::store::NOT_LOCAL != 0 {
                ui.weak("Stored");
                ui.label(if n.flags & scan::store::ONLINE_ONLY != 0 {
                    "Only in the cloud"
                } else if n.flags & scan::store::PARTIAL != 0 {
                    "Partly downloaded"
                } else if n.flags & scan::store::MOUNT != 0 {
                    "On a mounted cloud drive"
                } else if n.flags & scan::store::PINNED != 0 {
                    "Kept on this computer"
                } else {
                    "Downloaded"
                });
                ui.end_row();
            }
            if let Some(Content::Image { size, info, poster: false, .. }) = self.files.look.cached(&path) {
                ui.weak("Dimensions");
                ui.label(format!("{} × {}", size[0], size[1]));
                ui.end_row();
                ui.weak("Pixels");
                ui.label(info);
                ui.end_row();
            }
            if preview::kind_of(&e.name) == preview::Kind::Font && let Some(Content::Image { info, .. }) = self.files.look.cached(&path) {
                ui.weak("Font");
                ui.add(egui::Label::new(info.as_str()).wrap());
                ui.end_row();
            }
            if let Some(facts) = self.files.look.cached(&path).map(|c| c.facts()) {
                for (k, v) in facts {
                    ui.weak(*k);
                    ui.add(egui::Label::new(v.as_str()).wrap());
                    ui.end_row();
                }
            }
            if let Some(Content::Sound { info, .. }) = self.files.look.cached(&path) {
                for (k, v) in &info.facts {
                    ui.weak(*k);
                    ui.add(egui::Label::new(v.as_str()).wrap());
                    ui.end_row();
                }
            }
            if let Some(Content::Text { colours: Some(c), .. }) = self.files.look.cached(&path) {
                ui.weak("Language");
                ui.label(&c.language);
                ui.end_row();
            }
            ui.weak("Where");
            ui.add(egui::Label::new(path.parent().map(|p| p.shown()).unwrap_or_default()).wrap());
            ui.end_row();
        });
        // A folder: what takes the most room in it.
        if n.is_dir && !n.children.is_empty() {
            ui.add_space(8.0);
            ui.weak("Largest inside");
            ui.add_space(2.0);
            let mut kids: Vec<(usize, &Node)> = n.children.iter().enumerate().collect();
            kids.sort_by(|a, b| b.1.size.cmp(&a.1.size));
            egui::Grid::new("map-preview-largest").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                for (i, k) in kids.into_iter().take(8) {
                    let name = if k.is_dir { format!("{}/", k.name) } else { k.name.to_string() };
                    if ui.add(egui::Button::selectable(false, name).truncate()).on_hover_text("Select it").clicked() {
                        let mut p = sel.clone();
                        p.push(i as u32);
                        go = Some(p);
                    }
                    ui.label(egui::RichText::new(scan::human(k.size)).color(pal.weak));
                    ui.end_row();
                }
            });
        }
        if self.settings.system_notes && !crate::fsys::remote::is_remote(&path) {
            super::explain::preview_section(ui, &path, &n.name);
        }
        ui.add_space(8.0);
        let is_dir = n.is_dir;
        self.preview_actions(ui, &path, is_dir, &sel);
        if let Some(p) = go {
            self.select(p);
        }
    }

    /// What can be done with the picked item: open it, look at it large, find it in Files or
    /// in the system's file manager, copy its path.
    fn preview_actions(&mut self, ui: &mut egui::Ui, path: &Path, is_dir: bool, sel: &[u32]) {
        use crate::kit::{self, Icon, Kind};
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let app = self.map_target().is_some_and(|(_, e)| crate::apps::is_app(e.bundle)) && !crate::fsys::remote::is_remote(path);
            if app {
                // An application: launch it (never just by selecting or previewing it).
                let r = ui.add_enabled_ui(crate::apps::CAN_LAUNCH, |ui| kit::button(ui, Kind::Primary, Some(Icon::External), "Launch Application")).inner;
                if r.clicked() {
                    self.launch_apps(vec![path.to_path_buf()]);
                }
                r.on_hover_text("Open it, as Finder would").on_disabled_hover_text("This is a macOS application: it can only be launched on a Mac.");
            } else {
                self.open_button(ui, path, is_dir);
            }
            if !is_dir && kit::button(ui, Kind::Secondary, Some(Icon::Eye), "Quick Look").on_hover_text("A large preview (Space)").clicked() {
                self.files.look.open = true;
                self.files.look.from_map = true;
            }
            if !is_dir {
                self.extract_button(ui, path);
            }
            if kit::button(ui, Kind::Secondary, Some(Icon::Folder), "Reveal in Files").on_hover_text("Show it in the Files workspace, selected in its folder").clicked() {
                self.reveal_in_files(sel);
            }
            let r = kit::icon_button(ui, Icon::More, "More");
            egui::Popup::menu(&r).show(|ui| {
                if ui.button(if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in folder" }).clicked() {
                    let p = path.to_path_buf();
                    self.files.spawn(move || crate::actions::reveal(&p));
                    ui.close();
                }
                if ui.button("Copy path").clicked() {
                    ui.ctx().copy_text(path.display().to_string());
                    ui.close();
                }
            });
        });
    }

    /// Switch to the Files workspace with this item selected in its folder (a folder opens).
    pub(super) fn reveal_in_files(&mut self, sel: &[u32]) {
        let disk = self.full_path(sel);
        let is_dir = self.shown_tree().and_then(|t| t.at(sel).map(|n| n.is_dir)).unwrap_or(false);
        self.set_workspace(super::files::Workspace::Files);
        if is_dir {
            self.files.reveal(disk, Vec::new());
        } else if let Some(dir) = disk.parent() {
            let name: Box<str> = disk.file_name().map(|n| n.to_string_lossy().into()).unwrap_or_default();
            self.files.reveal(dir.to_path_buf(), vec![name]);
        }
    }
}


/// How many of a waveform's `n` stretches go in each bar so there are no more than `most` bars:
/// always a whole share of `n`, so the bars' edges stay put as the tile changes size.
fn wave_run(n: usize, most: usize) -> usize {
    (1..=n.max(1)).find(|k| n % k == 0 && n / k <= most.max(1)).unwrap_or(n.max(1))
}

/// The first `rows` lines of `text` wrapped to `cols` characters, breaking at the last space
/// that fits (mid-word when there's none).
/// A database tile: its largest table drawn as a table. A bar with the table's name and how many
/// rows it has, a row of column names on the tile's colour, then the rows, striped, with lines
/// between the columns. Text from `thumbs::table_snippet`.
fn draw_table(p: &egui::Painter, inner: Rect, text: &str, tint: Color32, alpha: f32) {
    let mut lines = text.lines();
    let title: Vec<&str> = lines.next().unwrap_or("").trim_start_matches(thumbs::TABLE).split(thumbs::CELL).collect();
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split(thumbs::CELL).collect()).collect();
    let ink = Color32::from_rgb(214, 218, 224).gamma_multiply(alpha);
    let faint = Color32::from_rgb(150, 156, 166).gamma_multiply(alpha);
    p.rect_filled(inner, 2.0, Color32::from_rgb(17, 20, 27).gamma_multiply(alpha));
    let size = (inner.width() / 46.0).clamp(7.0, 13.0);
    let font = FontId::monospace(size);
    let row_h = (size * 1.55).round();
    let char_w = size * 0.6;
    // The bar along the top: a database mark, the table's name, its rows.
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), row_h + 4.0));
    p.rect_filled(bar, 2.0, style::blend(Color32::from_rgb(17, 20, 27), tint, 0.18).gamma_multiply(alpha));
    let mark = Rect::from_min_size(pos2(bar.left() + 5.0, bar.center().y - size * 0.55), vec2(size * 1.1, size * 1.1));
    crate::kit::icons::paint(p, mark, Icon::Database, style::blend(tint, Color32::WHITE, 0.3).gamma_multiply(alpha));
    let name = title.first().copied().unwrap_or("");
    let count: usize = title.get(1).and_then(|n| n.parse().ok()).unwrap_or(0);
    let tables: usize = title.get(2).and_then(|n| n.parse().ok()).unwrap_or(1);
    let mut about = format!("{} rows", group_digits(count));
    if tables > 1 {
        about.push_str(&format!(" · {tables} tables"));
    }
    let text_left = mark.right() + 5.0;
    let room = ((bar.right() - text_left - 6.0) / char_w).max(0.0) as usize;
    let line = clip_chars(&format!("{name}  {about}"), room);
    let name_len = name.chars().count().min(line.chars().count());
    let (a, b) = line.split_at(line.char_indices().nth(name_len).map_or(line.len(), |(i, _)| i));
    p.text(pos2(text_left, bar.center().y), Align2::LEFT_CENTER, a, font.clone(), ink);
    p.text(pos2(text_left + name_len as f32 * char_w, bar.center().y), Align2::LEFT_CENTER, b, font.clone(), faint);
    // Columns as wide as their longest cell shown (3 to 18 characters), as many as fit.
    let area = Rect::from_min_max(pos2(inner.left(), bar.bottom()), inner.max);
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut widths: Vec<f32> = Vec::new();
    let mut x = area.left();
    for c in 0..ncols {
        if x >= area.right() {
            break;
        }
        let chars = rows.iter().take(40).filter_map(|r| r.get(c)).map(|s| s.chars().count()).max().unwrap_or(0).clamp(3, 18);
        let w = chars as f32 * char_w + 10.0;
        widths.push(w);
        x += w;
    }
    let shown_rows = ((area.height() / row_h).floor() as usize).min(rows.len());
    for (i, row) in rows.iter().take(shown_rows).enumerate() {
        let top = area.top() + i as f32 * row_h;
        let band = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), row_h));
        if i == 0 {
            // Column names on the tile's own colour.
            p.rect_filled(band, 0.0, style::blend(Color32::from_rgb(17, 20, 27), tint, 0.42).gamma_multiply(alpha));
        } else if i % 2 == 0 {
            p.rect_filled(band, 0.0, Color32::from_white_alpha(9).gamma_multiply(alpha));
        }
        let mut x = area.left();
        for (c, w) in widths.iter().enumerate() {
            if let Some(cell) = row.get(c) {
                let fits = ((w - 10.0) / char_w).max(1.0) as usize;
                let colour = if i == 0 { Color32::WHITE.gamma_multiply(alpha) } else { ink };
                p.text(pos2(x + 5.0, band.center().y), Align2::LEFT_CENTER, clip_chars(cell, fits), font.clone(), colour);
            }
            x += w;
        }
    }
    // Lines between the columns, and under the names.
    let rule = egui::Stroke::new(1.0, Color32::from_white_alpha(28).gamma_multiply(alpha));
    let bottom = area.top() + shown_rows as f32 * row_h;
    let mut x = area.left();
    for w in &widths {
        x += w;
        if x < area.right() {
            p.line_segment([pos2(x, area.top()), pos2(x, bottom)], rule);
        }
    }
    if shown_rows > 1 {
        p.line_segment([pos2(area.left(), area.top() + row_h), pos2(area.right(), area.top() + row_h)], egui::Stroke::new(1.0, Color32::from_white_alpha(60).gamma_multiply(alpha)));
    }
}

fn is_markdown(name: &str) -> bool {
    crate::formats::by_name(name).is_some_and(|f| f.id == "markdown")
}

/// Markdown laid out for a tile, formatted rather than raw: headings larger and brighter, bold
/// bright, italics slanted, `code` and fenced blocks in monospace on a darker band, list items
/// with bullets, quotes with a bar, links as their words. `body` is the body text's size.
fn markdown_job(text: &str, body: f32, alpha: f32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let plain = Color32::from_rgb(200, 205, 212).gamma_multiply(alpha);
    let bright = Color32::from_rgb(240, 242, 246).gamma_multiply(alpha);
    let quiet = Color32::from_rgb(140, 147, 158).gamma_multiply(alpha);
    let code_ink = Color32::from_rgb(170, 214, 160).gamma_multiply(alpha);
    let code_bg = Color32::from_rgb(9, 10, 13).gamma_multiply(alpha);
    let link = Color32::from_rgb(130, 180, 240).gamma_multiply(alpha);
    let mut job = LayoutJob::default();
    let fmt = |size: f32, color: Color32| TextFormat { font_id: FontId::proportional(size), color, ..Default::default() };
    let mut in_code = false;
    let mut blank = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            let f = TextFormat { font_id: FontId::monospace(body * 0.9), color: code_ink, background: code_bg, ..Default::default() };
            job.append(&format!("{line}\n"), 0.0, f);
            blank = false;
            continue;
        }
        if t.is_empty() {
            // One small gap between blocks, however many blank lines.
            if !blank && !job.text.is_empty() {
                job.append("\n", 0.0, fmt(body * 0.45, plain));
            }
            blank = true;
            continue;
        }
        blank = false;
        // Headings: # to ######.
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let size = body * [1.55, 1.35, 1.2, 1.1, 1.0, 1.0][hashes - 1];
            inline(&mut job, t[hashes..].trim().trim_end_matches('#').trim(), size, bright, link, code_ink, code_bg);
            job.append("\n", 0.0, fmt(size, bright));
            continue;
        }
        // A rule.
        if t.len() >= 3 && (t.chars().all(|c| c == '-' || c == ' ') || t.chars().all(|c| c == '*' || c == ' ') || t.chars().all(|c| c == '_' || c == ' ')) && t.chars().filter(|c| !c.is_whitespace()).count() >= 3 {
            job.append("────────────\n", 0.0, TextFormat { font_id: FontId::monospace(body), color: quiet, ..Default::default() });
            continue;
        }
        let indent = (line.len() - t.len()) / 2;
        let pad = "    ".repeat(indent.min(4));
        // A quote.
        if let Some(rest) = t.strip_prefix('>') {
            job.append(&format!("{pad}│ "), 0.0, TextFormat { font_id: FontId::monospace(body), color: quiet, ..Default::default() });
            let mut q = TextFormat { italics: true, ..fmt(body, quiet) };
            q.color = quiet;
            let start = job.sections.len();
            inline(&mut job, rest.trim_start(), body, quiet, link, code_ink, code_bg);
            for s in &mut job.sections[start..] {
                s.format.italics = true;
            }
            job.append("\n", 0.0, q);
            continue;
        }
        // List items: bullets and numbers, and task boxes.
        let (lead, rest) = if let Some(r) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
            if let Some(r2) = r.strip_prefix("[ ] ") {
                ("☐ ".to_string(), r2)
            } else if let Some(r2) = r.strip_prefix("[x] ").or_else(|| r.strip_prefix("[X] ")) {
                ("☑ ".to_string(), r2)
            } else {
                ("• ".to_string(), r)
            }
        } else if let Some(dot) = t.find(". ").filter(|&i| i > 0 && i <= 3 && t[..i].chars().all(|c| c.is_ascii_digit())) {
            (format!("{} ", &t[..=dot]), &t[dot + 2..])
        } else {
            (String::new(), t)
        };
        if !lead.is_empty() || !pad.is_empty() {
            job.append(&format!("{pad}{lead}"), 0.0, fmt(body, quiet));
        }
        inline(&mut job, rest, body, plain, link, code_ink, code_bg);
        job.append("\n", 0.0, fmt(body, plain));
    }
    job
}

/// One line's text with its inline marks: **bold** (bright), *italic* or _italic_, `code`,
/// ~~struck~~, [links](…) and ![pictures](…) as their words.
fn inline(job: &mut egui::text::LayoutJob, s: &str, size: f32, color: Color32, link: Color32, code_ink: Color32, code_bg: Color32) {
    use egui::text::TextFormat;
    let bright = Color32::WHITE.gamma_multiply(color.a() as f32 / 255.0);
    let (mut bold, mut italic, mut strike) = (false, false, false);
    let mut word = String::new();
    let flush = |job: &mut egui::text::LayoutJob, word: &mut String, bold: bool, italic: bool, strike: bool| {
        if word.is_empty() {
            return;
        }
        let mut f = TextFormat { font_id: FontId::proportional(size), color: if bold { bright } else { color }, italics: italic, ..Default::default() };
        if strike {
            f.strikethrough = egui::Stroke::new(1.0, color);
        }
        job.append(word, 0.0, f);
        word.clear();
    };
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '\\' && next.is_some_and(|n| n.is_ascii_punctuation()) {
            word.push(next.unwrap_or(c));
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '`') {
                flush(job, &mut word, bold, italic, strike);
                let code: String = chars[i + 1..i + 1 + end].iter().collect();
                job.append(&code, 0.0, TextFormat { font_id: FontId::monospace(size * 0.9), color: code_ink, background: code_bg, ..Default::default() });
                i += end + 2;
                continue;
            }
        }
        if (c == '*' || c == '_') && next == Some(c) {
            flush(job, &mut word, bold, italic, strike);
            bold = !bold;
            i += 2;
            continue;
        }
        if c == '~' && next == Some('~') {
            flush(job, &mut word, bold, italic, strike);
            strike = !strike;
            i += 2;
            continue;
        }
        // A single * or _ starts or ends italics when it touches a word (not snake_case).
        if c == '*' || (c == '_' && (i == 0 || !chars[i - 1].is_alphanumeric())) || (c == '_' && italic && !next.is_some_and(|n| n.is_alphanumeric())) {
            let opens = !italic && next.is_some_and(|n| !n.is_whitespace());
            if opens || italic {
                flush(job, &mut word, bold, italic, strike);
                italic = !italic;
                i += 1;
                continue;
            }
        }
        // [words](target) and ![alt](target): just the words, links coloured.
        if c == '[' || (c == '!' && next == Some('[')) {
            let open = if c == '!' { i + 1 } else { i };
            if let Some(close) = chars[open + 1..].iter().position(|&x| x == ']').map(|k| open + 1 + k) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..].iter().position(|&x| x == ')').map(|k| close + 2 + k) {
                        flush(job, &mut word, bold, italic, strike);
                        let words: String = chars[open + 1..close].iter().collect();
                        let f = TextFormat { font_id: FontId::proportional(size), color: if c == '!' { color } else { link }, italics: c == '!', ..Default::default() };
                        job.append(&if c == '!' { format!("[{words}]") } else { words }, 0.0, f);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        word.push(c);
        i += 1;
    }
    flush(job, &mut word, bold, italic, strike);
}

/// `s` cut to `n` characters, ending in "…" when cut.
fn clip_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    if n == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(n - 1).collect();
    out.push('…');
    out
}

/// 1234567 as "1,234,567".
fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn wrap(text: &str, cols: usize, rows: usize) -> String {
    let cols = cols.max(1);
    let mut out: Vec<String> = Vec::new();
    'all: for line in text.lines() {
        let mut rest: Vec<char> = line.trim_end().chars().map(|c| if c == '\t' { ' ' } else { c }).collect();
        loop {
            if out.len() == rows {
                break 'all;
            }
            if rest.len() <= cols {
                out.push(rest.iter().collect());
                break;
            }
            let cut = rest[..=cols].iter().rposition(|c| *c == ' ').filter(|&k| k > 0).unwrap_or(cols);
            out.push(rest[..cut].iter().collect::<String>().trim_end().to_string());
            let next = if rest.get(cut) == Some(&' ') { cut + 1 } else { cut };
            rest.drain(..next);
        }
    }
    out.join("\n").trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_formatted_for_tiles() {
        let job = markdown_job("# Title\n\nSome **bold** and `code`, [a link](http://x), snake_case.\n- one\n1. two\n```\nlet x = 1;\n```", 10.0, 1.0);
        assert_eq!(job.text, "Title\n\nSome bold and code, a link, snake_case.\n• one\n1. two\nlet x = 1;\n");
        assert!(job.sections.iter().any(|s| s.format.font_id.size > 14.0), "the heading is bigger");
        assert!(job.sections.iter().any(|s| s.format.font_id.family == egui::FontFamily::Monospace), "code is monospace");
        assert!(is_markdown("README.md") && !is_markdown("notes.txt"));
    }

    #[test]
    fn table_text_helpers() {
        assert_eq!(clip_chars("created_at", 6), "creat…");
        assert_eq!(clip_chars("id", 6), "id");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(999), "999");
    }

    #[test]
    fn kind_icons_come_from_the_name() {
        use crate::kit::icons::Icon;
        assert_eq!(kind_icon("agent-1.jsonl"), Some(Icon::Text));
        assert_eq!(kind_icon("notes.txt"), Some(Icon::Text));
        assert_eq!(kind_icon("main.rs"), Some(Icon::Code));
        assert_eq!(kind_icon("IMG_1.jpg"), Some(Icon::Image));
        assert_eq!(kind_icon("clip.mp4"), Some(Icon::Film));
        assert_eq!(kind_icon("track.flac"), Some(Icon::Wave));
        assert_eq!(kind_icon("report.pdf"), Some(Icon::Document));
        assert_eq!(kind_icon("sheet.xlsx"), Some(Icon::Table));
        for name in ["pkg.zip", "a.7z", "a.rar", "a.tar.gz", "a.xz", "a.zst", "a.tgz"] {
            assert_eq!(kind_icon(name), Some(Icon::Archive), "{name}");
        }
        assert_eq!(kind_icon("blob.dat"), Some(Icon::Binary));
        assert_eq!(kind_icon("mystery.qqq"), None);
    }

    #[test]
    fn which_tiles_can_show_contents() {
        assert!(previewable("a.png"));
        assert!(previewable("report.pdf"));
        assert!(previewable("notes.md"));
        assert!(previewable("letter.docx"));
        assert!(previewable("essay.odt"));
        assert!(!previewable("app.exe"));
        // Names the registry doesn't know may be text inside (a property list, a .strings table).
        assert!(previewable("Info.plist"));
        assert!(previewable("Localizable.strings"));
        assert!(!previewable("libfoo.dylib"));
        assert!(!previewable("icon.svg") || thumbs::wants_thumb("icon.svg"));
    }

    #[test]
    fn cloud_files_are_never_read_for_tiles() {
        let mut n = Node { name: "a.png".into(), size: 10, logical: 10, alloc: 0, files: 1, modified: 0, is_dir: false, flags: 0, children: vec![] };
        assert!(readable_here(&n));
        n.flags = scan::store::CLOUD;
        assert!(readable_here(&n), "a downloaded cloud file is on this computer");
        for f in [scan::store::ONLINE_ONLY, scan::store::PARTIAL, scan::store::MOUNT] {
            n.flags = scan::store::CLOUD | f;
            assert!(!readable_here(&n));
        }
    }

    #[test]
    fn waveform_bars_are_whole_runs() {
        assert_eq!(wave_run(240, 1000), 1);
        assert_eq!(wave_run(240, 100), 3);
        assert_eq!(wave_run(240, 8), 30);
        assert_eq!(wave_run(7, 3), 7);
        assert_eq!(wave_run(0, 8), 1);
    }

    #[test]
    fn text_wraps_to_the_tile() {
        let w = wrap("one two three four five\nshort\nabcdefghijkl", 9, 10);
        assert_eq!(w, "one two\nthree\nfour five\nshort\nabcdefghi\njkl");
        assert_eq!(wrap("a b c d e f g h", 3, 2), "a b\nc d");
    }

    #[test]
    fn documents_give_their_text() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("filescape-docx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.docx");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        z.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:t xml:space="preserve"> world</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
        z.finish().unwrap();
        assert_eq!(thumbs::doc_text(&p, thumbs::TextKind::Docx).unwrap(), "Hello world\nSecond\n");
        let o = dir.join("b.odt");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&o).unwrap());
        z.start_file("content.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(br#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"><office:body><office:text><text:h>Title</text:h><text:p>Some <text:span>styled</text:span> text</text:p></office:text></office:body></office:document-content>"#).unwrap();
        z.finish().unwrap();
        assert_eq!(thumbs::doc_text(&o, thumbs::TextKind::Odt).unwrap(), "Title\nSome styled text\n");
        std::fs::remove_dir_all(&dir).ok();
    }
}
