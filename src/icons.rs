//! File and folder icons. On Windows these are the shell's own icons (what Explorer shows);
//! elsewhere simple drawn glyphs are used.

use eframe::egui::{self, Color32, Rect, TextureHandle};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[derive(Default)]
pub struct Icons {
    /// Keyed by lowercase extension; "<dir>" for folders. `None` = the OS had no icon.
    cache: HashMap<String, Option<TextureHandle>>,
    /// Applications' own icons, by path (see [`Icons::paint_app`]).
    apps: HashMap<PathBuf, AppIcon>,
    /// Applications sent to the worker and not answered yet. A path is never queued twice, and
    /// at most [`APP_ICONS_PENDING`] are queued at once, so a view that keeps asking (every frame,
    /// for hundreds of apps) can't pile up work faster than the worker gets through it.
    pending: HashSet<PathBuf>,
    worker: Option<AppWorker>,
}

/// One application's icon: loading, loaded, or none to be had.
struct AppIcon {
    /// The bundle's modified time when it was asked for: a newer one (the app was updated)
    /// loads the icon again.
    stamp: i64,
    tex: Option<TextureHandle>,
}

/// Loads application icons one at a time on its own thread, so opening /Applications never
/// stalls the window.
struct AppWorker {
    ask: mpsc::Sender<(PathBuf, i64)>,
    done: mpsc::Receiver<(PathBuf, i64, Option<(u32, u32, Vec<u8>)>)>,
}

/// Pixels across an application icon is loaded at: sharp in lists and the Icons view, small
/// enough that a folder of hundreds of apps stays light.
const APP_ICON_PX: u32 = 128;
/// Forget every loaded icon past this many (they load again as needed).
const APP_ICONS_MAX: usize = 600;
/// Most icon loads waiting for the worker at once. Before this limit two views that kept
/// re-asking for the same apps queued requests every frame, with no bound: the queue reached
/// about 25 GB on a 16 GB Mac and swapping stalled the whole system (WindowServer's watchdog
/// restarted the Mac). Past the limit an app keeps its placeholder and is asked for again on a
/// later frame, once the worker has caught up.
const APP_ICONS_PENDING: usize = 64;

const DIR_KEY: &str = "<dir>";

impl Icons {
    /// Draw the icon for a folder (`is_dir`) or a file with extension `ext` into `rect`.
    /// `tint` colors the fallback glyph.
    pub fn paint(&mut self, ui: &egui::Ui, rect: Rect, is_dir: bool, ext: &str, tint: Color32) {
        let key = if is_dir { DIR_KEY.to_string() } else { ext.to_ascii_lowercase() };
        let ctx = ui.ctx().clone();
        let tex = self.cache.entry(key).or_insert_with_key(|k| load(&ctx, k));
        match tex {
            Some(t) => {
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(t.id(), rect, uv, Color32::WHITE);
            }
            None => paint_glyph(ui.painter(), rect, is_dir, ext, tint),
        }
    }
}

impl Icons {
    /// [`Self::paint`] with any painter (the drag card draws on a layer of its own).
    pub fn paint_on(&mut self, painter: &egui::Painter, rect: Rect, is_dir: bool, ext: &str, tint: Color32) {
        let key = if is_dir { DIR_KEY.to_string() } else { ext.to_ascii_lowercase() };
        let ctx = painter.ctx().clone();
        let tex = self.cache.entry(key).or_insert_with_key(|k| load(&ctx, k));
        match tex {
            Some(t) if rect.height() <= 48.0 => {
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(t.id(), rect, uv, Color32::WHITE);
            }
            _ => paint_glyph(painter, rect, is_dir, ext, tint),
        }
    }
}

impl Icons {
    /// Draw an application's own icon (`path`: the bundle; `stamp`: its modified time). Until it
    /// has loaded, or when it has none, or the setting is off, a drawn application glyph.
    pub fn paint_app(&mut self, ui: &egui::Ui, rect: Rect, path: &Path, stamp: i64) {
        self.paint_app_on(ui.ctx(), ui.painter(), rect, path, stamp);
    }

    /// [`Self::paint_app`] with any painter (the maps draw with clipped ones).
    pub fn paint_app_on(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, path: &Path, stamp: i64) {
        let ctx = ctx.clone();
        self.take_loaded(&ctx);
        if crate::apps::prefs().icons {
            let (asked, tex) = match self.apps.get(path) {
                Some(a) => (Some(a.stamp), a.tex.clone()),
                None => (None, None),
            };
            if needs_load(asked, stamp) {
                self.ask_app(&ctx, path, stamp, tex.clone());
            }
            // The icon already loaded stays up while a newer one loads.
            if let Some(t) = tex {
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(t.id(), rect, uv, Color32::WHITE);
                return;
            }
        }
        paint_app_glyph(painter, rect);
    }

    fn ask_app(&mut self, ctx: &egui::Context, path: &Path, stamp: i64, tex: Option<TextureHandle>) {
        if !may_queue(&self.pending, path) {
            if self.pending.contains(path) {
                // Already on its way (the worker reads the bundle as it is when it gets there):
                // note the newer stamp so this isn't asked again.
                if let Some(a) = self.apps.get_mut(path) {
                    a.stamp = a.stamp.max(stamp);
                }
            }
            // Otherwise the queue is full: not marked as asked, so a later frame asks again.
            return;
        }
        if self.apps.len() >= APP_ICONS_MAX && !self.apps.contains_key(path) {
            self.apps.clear();
        }
        // Marked as asked for, so it's asked once for this stamp; filled in when it arrives.
        self.apps.insert(path.to_path_buf(), AppIcon { stamp, tex });
        let w = self.worker.get_or_insert_with(|| {
            let (ask, rx) = mpsc::channel::<(PathBuf, i64)>();
            let (tx, done) = mpsc::channel();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new().name("app-icons".into()).spawn(move || {
                while let Ok((p, stamp)) = rx.recv() {
                    let px = crate::apps::icon(&p, APP_ICON_PX);
                    if tx.send((p, stamp, px)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
            AppWorker { ask, done }
        });
        if w.ask.send((path.to_path_buf(), stamp)).is_ok() {
            self.pending.insert(path.to_path_buf());
        }
    }

    fn take_loaded(&mut self, ctx: &egui::Context) {
        let Some(w) = &self.worker else { return };
        while let Ok((p, _stamp, px)) = w.done.try_recv() {
            self.pending.remove(&p);
            let tex = px.map(|(w, h, rgba)| {
                let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let opts = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                ctx.load_texture(format!("app-icon:{}", p.display()), img, opts)
            });
            // Taken whatever stamp it was asked with: the worker read the bundle as it is now, and
            // a newer stamp noted while it was queued didn't queue it again.
            if let Some(a) = self.apps.get_mut(&p) {
                // Keep the icon shown so far if the reload found none.
                if tex.is_some() {
                    a.tex = tex;
                }
            }
        }
    }

    /// Draw the icon for an item of a folder listing (`big`: the Icons view and galleries):
    /// an application's own icon, otherwise its type's.
    pub fn paint_entry(&mut self, ui: &egui::Ui, rect: Rect, dir: &Path, e: &crate::fsys::listing::Entry, tint: Color32, big: bool) {
        if crate::apps::own_icon(e.bundle) {
            self.paint_app(ui, rect, &dir.join(&*e.name), e.modified);
            if crate::apps::of(e.bundle) == Some(crate::apps::Bundle::Shortcut) {
                paint_shortcut_arrow(ui.painter(), rect);
            }
        } else if big {
            self.paint_big(ui, rect, e.is_dir, e.ext(), tint);
        } else {
            self.paint(ui, rect, e.is_dir, e.ext(), tint);
        }
    }

    /// Draw a big icon (the Icons view). The system's icons are only 32 pixels, so above 48 the
    /// drawn icon is used instead, which stays sharp at any size.
    pub fn paint_big(&mut self, ui: &egui::Ui, rect: Rect, is_dir: bool, ext: &str, tint: Color32) {
        if rect.height() <= 48.0 {
            self.paint(ui, rect, is_dir, ext, tint);
        } else {
            paint_glyph(ui.painter(), rect, is_dir, ext, tint);
        }
    }
}

/// Whether an application's icon must be (re)loaded: never asked for, or asked for with an older
/// stamp (the app was updated). Views pass different stamps for the same app (a folder listing
/// has the bundle's own modified time, a scan the newest file inside it), so an older stamp
/// never asks again: comparing for equality made two views showing the same app take turns
/// asking, each throwing the other's icon away, and the app was left with the drawn glyph.
fn needs_load(asked: Option<i64>, stamp: i64) -> bool {
    asked.is_none_or(|a| stamp > a)
}

/// Whether a load for `path` may go to the worker: not already queued, and the queue not full
/// (see [`APP_ICONS_PENDING`]).
fn may_queue(pending: &HashSet<PathBuf>, path: &Path) -> bool {
    !pending.contains(path) && pending.len() < APP_ICONS_PENDING
}

/// Fallback icons: a manila folder, or a page with a folded corner in the extension's color.
/// Drawn in proportion, so they work from list size (16 px) up to the Files view's big icons,
/// where the page also carries the extension.
fn paint_glyph(p: &egui::Painter, r: Rect, is_dir: bool, ext: &str, tint: Color32) {
    let s = r.height() / 16.0;
    let r = r.shrink(s);
    let round = 1.5 * s;
    if is_dir {
        let c = Color32::from_rgb(232, 188, 80);
        let tab = Rect::from_min_size(r.min + egui::vec2(0.0, s), egui::vec2(r.width() * 0.45, 3.0 * s));
        let body = Rect::from_min_max(r.min + egui::vec2(0.0, 3.0 * s), r.max - egui::vec2(0.0, s));
        p.rect_filled(tab, round * 0.7, c.gamma_multiply(0.85));
        p.rect_filled(body, round, c);
        if s >= 2.0 {
            // A lighter front flap gives the big folder some depth.
            let flap = Rect::from_min_max(egui::pos2(body.min.x, body.min.y + body.height() * 0.22), body.max);
            p.rect_filled(flap, round, Color32::from_rgb(245, 205, 105));
        }
    } else {
        let w = r.height() * 0.78;
        let page = Rect::from_center_size(r.center(), egui::vec2(w, r.height()));
        p.rect_filled(page, round, Color32::from_gray(225));
        let band = Rect::from_min_max(egui::pos2(page.min.x, page.max.y - 5.0 * s), page.max);
        p.rect_filled(band, round, tint);
        let fold = page.right_top();
        let f = 4.0 * s;
        p.add(egui::Shape::convex_polygon(
            vec![fold + egui::vec2(-f, 0.0), fold + egui::vec2(0.0, f), fold + egui::vec2(-f, f)],
            Color32::from_gray(160),
            egui::Stroke::NONE,
        ));
        if s >= 2.0 && !ext.is_empty() {
            let label: String = ext.to_uppercase().chars().take(5).collect();
            let size = (band.height() * 0.62).min(band.width() / (label.chars().count() as f32 * 0.62));
            let text = if luma(tint) > 150.0 { Color32::from_gray(30) } else { Color32::WHITE };
            p.text(band.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(size), text);
        }
    }
}

/// An application with no icon of its own (or not loaded yet): a rounded tile with a simple
/// mark, like the system's generic application icon.
/// The little curved arrow Windows puts on a shortcut's icon, bottom left.
pub fn paint_shortcut_arrow(p: &egui::Painter, r: Rect) {
    let s = (r.width() * 0.38).max(7.0);
    let b = Rect::from_min_size(egui::pos2(r.left(), r.bottom() - s), egui::vec2(s, s));
    p.rect_filled(b, s * 0.15, Color32::WHITE);
    p.rect_stroke(b, s * 0.15, egui::Stroke::new(1.0, Color32::from_gray(90)), egui::StrokeKind::Inside);
    let k = s / 10.0;
    let ink = egui::Stroke::new((1.4 * k).max(1.0), Color32::from_rgb(30, 90, 200));
    let at = |x: f32, y: f32| egui::pos2(b.left() + x * k, b.top() + y * k);
    p.line_segment([at(2.5, 8.0), at(2.5, 5.0)], ink);
    p.line_segment([at(2.5, 5.0), at(7.0, 3.0)], ink);
    p.line_segment([at(7.0, 3.0), at(5.0, 2.0)], ink);
    p.line_segment([at(7.0, 3.0), at(5.8, 5.0)], ink);
}

pub fn paint_app_glyph(p: &egui::Painter, r: Rect) {
    let s = r.height() / 16.0;
    let tile = r.shrink(1.5 * s);
    let round = 3.5 * s;
    p.rect_filled(tile, round, Color32::from_rgb(92, 116, 160));
    let inner = tile.shrink(2.0 * s);
    p.rect_filled(Rect::from_min_max(inner.min, egui::pos2(inner.max.x, inner.center().y)), round * 0.5, Color32::from_rgb(120, 146, 192));
    // A pencil, ruler and brush crossed as an "A", like the generic app icon.
    let c = inner.center();
    let h = inner.height() * 0.42;
    let stroke = egui::Stroke::new((1.4 * s).max(1.0), Color32::WHITE);
    p.line_segment([egui::pos2(c.x - h * 0.6, c.y + h), egui::pos2(c.x, c.y - h)], stroke);
    p.line_segment([egui::pos2(c.x + h * 0.6, c.y + h), egui::pos2(c.x, c.y - h)], stroke);
    p.line_segment([egui::pos2(c.x - h * 0.75, c.y + h * 0.35), egui::pos2(c.x + h * 0.75, c.y + h * 0.35)], stroke);
}

fn luma(c: Color32) -> f32 {
    0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32
}

#[cfg(not(windows))]
fn load(_ctx: &egui::Context, _key: &str) -> Option<TextureHandle> {
    None
}

#[cfg(windows)]
fn load(ctx: &egui::Context, key: &str) -> Option<TextureHandle> {
    let rgba = win::shell_icon(key)?;
    let img = egui::ColorImage::from_rgba_unmultiplied([rgba.0, rgba.1], &rgba.2);
    Some(ctx.load_texture(format!("icon:{key}"), img, egui::TextureOptions::LINEAR))
}

/// A bitmap as top-down 32-bit BGRA (for media thumbnails).
#[cfg(windows)]
pub(crate) fn win_dib(bmp: windows_sys::Win32::Graphics::Gdi::HBITMAP, w: usize, h: usize) -> Option<Vec<u8>> {
    unsafe { win::dib(bmp, w, h) }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES};
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

    /// The shell's 32px icon for a folder or for files with this extension, as RGBA.
    /// SHGFI_USEFILEATTRIBUTES means no file needs to exist and nothing touches the disk.
    pub fn shell_icon(key: &str) -> Option<(usize, usize, Vec<u8>)> {
        let (name, attr) = if key == super::DIR_KEY {
            ("folder".to_string(), FILE_ATTRIBUTE_DIRECTORY)
        } else {
            (format!("file.{key}"), FILE_ATTRIBUTE_NORMAL)
        };
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let mut info: SHFILEINFOW = std::mem::zeroed();
            let ok = SHGetFileInfoW(
                wide.as_ptr(),
                attr,
                &mut info,
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
            );
            if ok == 0 || info.hIcon.is_null() {
                return None;
            }
            let out = icon_to_rgba(info.hIcon);
            DestroyIcon(info.hIcon);
            out
        }
    }

    unsafe fn icon_to_rgba(icon: windows_sys::Win32::UI::WindowsAndMessaging::HICON) -> Option<(usize, usize, Vec<u8>)> {
        unsafe {
            let mut ii: ICONINFO = std::mem::zeroed();
            if GetIconInfo(icon, &mut ii) == 0 {
                return None;
            }
            let result = (|| {
                if ii.hbmColor.is_null() {
                    return None; // monochrome icon; use the fallback glyph
                }
                let mut bm: BITMAP = std::mem::zeroed();
                if GetObjectW(ii.hbmColor, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut _) == 0 {
                    return None;
                }
                let (w, h) = (bm.bmWidth as usize, bm.bmHeight as usize);
                let color = dib(ii.hbmColor, w, h)?;
                let mut rgba = Vec::with_capacity(w * h * 4);
                let has_alpha = color.chunks(4).any(|p| p[3] != 0);
                let mask = if has_alpha { None } else { dib(ii.hbmMask, w, h) };
                for (i, p) in color.chunks(4).enumerate() {
                    // BGRA -> RGBA. Old icons without alpha use the AND mask instead.
                    let a = match &mask {
                        Some(m) => if m[i * 4] == 0 { 255 } else { 0 },
                        None => p[3],
                    };
                    rgba.extend_from_slice(&[p[2], p[1], p[0], a]);
                }
                Some((w, h, rgba))
            })();
            if !ii.hbmColor.is_null() {
                DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_null() {
                DeleteObject(ii.hbmMask);
            }
            result
        }
    }

    /// Read a bitmap as top-down 32-bit BGRA.
    pub(crate) unsafe fn dib(bmp: windows_sys::Win32::Graphics::Gdi::HBITMAP, w: usize, h: usize) -> Option<Vec<u8>> {
        unsafe {
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut buf = vec![0u8; w * h * 4];
            let dc = GetDC(std::ptr::null_mut());
            let lines = GetDIBits(dc, bmp, 0, h as u32, buf.as_mut_ptr() as *mut _, &mut bmi, DIB_RGB_COLORS);
            ReleaseDC(std::ptr::null_mut(), dc);
            (lines == h as i32).then_some(buf)
        }
    }
}

#[cfg(test)]
impl Icons {
    /// For the review driver: whether an application's icon was asked for, is still on its way,
    /// and the texture it loaded (if any).
    pub(crate) fn review_app_icon(&self, path: &Path) -> (bool, bool, Option<egui::TextureId>) {
        let a = self.apps.get(path);
        (a.is_some(), self.pending.contains(path), a.and_then(|a| a.tex.as_ref().map(|t| t.id())))
    }
}

#[cfg(test)]
mod tests {
    use super::{APP_ICONS_PENDING, may_queue, needs_load};
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    #[test]
    fn app_icons_load_once_per_newer_stamp() {
        assert!(needs_load(None, 5));
        assert!(!needs_load(Some(5), 5));
        // An older stamp from another view keeps the loaded icon instead of asking again.
        assert!(!needs_load(Some(9), 5));
        assert!(needs_load(Some(5), 9));
    }

    #[test]
    fn app_icon_queue_is_bounded() {
        let mut pending = HashSet::new();
        assert!(may_queue(&pending, Path::new("/Applications/A.app")));
        pending.insert(PathBuf::from("/Applications/A.app"));
        // Asked again while queued: not queued twice.
        assert!(!may_queue(&pending, Path::new("/Applications/A.app")));
        for i in 1..APP_ICONS_PENDING {
            pending.insert(PathBuf::from(format!("/Applications/{i}.app")));
        }
        // Full: nothing more until the worker answers some.
        assert!(!may_queue(&pending, Path::new("/Applications/B.app")));
        pending.remove(Path::new("/Applications/A.app"));
        assert!(may_queue(&pending, Path::new("/Applications/B.app")));
    }
}
