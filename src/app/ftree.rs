//! The folder tree in the preview panel: what is inside the selected folder, a few levels deep,
//! each folder a shortcut. Click a name to go there in the pane; click the chevron to open or
//! close it without moving; right-click for the usual folder menu.
//!
//! Folders are read a level at a time by [`crate::foldertree::Reader`], only as they come into
//! view or are opened, so selecting a folder never starts a walk of everything below it.

use super::*;
use crate::foldertree::Read;
use crate::fsys::history::Location;
use crate::fsys::PathShow;
use crate::kit::Icon;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::path::Path;
use eframe::egui::Vec2;

/// Rows are this tall.
const ROW_H: f32 = 20.0;
/// Each level is indented this much.
const INDENT: f32 = 14.0;
/// Levels opened by themselves when they fit.
const AUTO_DEPTH: usize = 3;
/// Folders whose open branches are remembered.
const VIEWS_MAX: usize = 64;

#[derive(Default)]
pub(super) struct FolderTree {
    reader: crate::foldertree::Reader,
    waker_set: bool,
    /// Per folder shown at the top of the tree: which branches are open.
    views: HashMap<PathBuf, View>,
    /// The order the views were last used, oldest first.
    used: Vec<PathBuf>,
    root: Option<PathBuf>,
}

struct View {
    open: HashSet<PathBuf>,
    /// Still opening levels by itself (until the user opens or closes a branch).
    auto: bool,
}

/// One line of the tree: the `idx`th folder of `parent`.
struct Row {
    parent: Arc<Read>,
    idx: usize,
    depth: usize,
}

enum Act {
    Go(PathBuf),
    Toggle(PathBuf),
}

impl FolderTree {
    fn view(&mut self, root: &Path) -> &mut View {
        if let Some(i) = self.used.iter().position(|p| p == root) {
            let p = self.used.remove(i);
            self.used.push(p);
        } else {
            self.used.push(root.to_path_buf());
            if self.used.len() > VIEWS_MAX {
                let old = self.used.remove(0);
                self.views.remove(&old);
            }
        }
        self.views.entry(root.to_path_buf()).or_insert_with(|| View { open: HashSet::new(), auto: true })
    }

    /// Open levels by themselves, breadth first, while all of a level fits in `fit` rows.
    fn auto_open(&mut self, root: &Path, fit: usize, depth: usize) {
        let mut open = HashSet::new();
        let Some(top) = self.reader.get(root) else {
            self.view(root).open = open;
            return;
        };
        let mut rows = top.dirs.len();
        let mut level: Vec<PathBuf> = top.dirs.iter().filter(|e| !e.is_link).map(|e| root.join(&*e.name)).collect();
        'levels: for _ in 1..depth {
            let mut next = Vec::new();
            let mut reads = Vec::new();
            for p in &level {
                match self.reader.get(p) {
                    Some(r) => reads.push((p.clone(), r)),
                    None => break 'levels, // still reading: wait for the whole level
                }
            }
            let more: usize = reads.iter().map(|(_, r)| r.dirs.len()).sum();
            if more == 0 {
                break;
            }
            if rows + more > fit {
                // Not all of it: open the first ones that fit, then stop.
                for (p, r) in reads {
                    if !r.dirs.is_empty() && rows + r.dirs.len() <= fit {
                        rows += r.dirs.len();
                        open.insert(p);
                    } else if !r.dirs.is_empty() {
                        break;
                    }
                }
                break;
            }
            rows += more;
            for (p, r) in reads {
                if !r.dirs.is_empty() {
                    next.extend(r.dirs.iter().filter(|e| !e.is_link).map(|e| p.join(&*e.name)));
                    open.insert(p);
                }
            }
            level = next;
        }
        self.view(root).open = open;
    }

    /// The rows showing: depth first through the open folders.
    fn rows(&self, root: &Path, open: &HashSet<PathBuf>) -> Vec<Row> {
        let mut out = Vec::new();
        let Some(top) = self.reader.peek(root) else { return out };
        let mut stack: Vec<(Arc<Read>, usize, usize)> = vec![(top.clone(), 0, 0)];
        while let Some((r, i, d)) = stack.pop() {
            if i >= r.dirs.len() {
                continue;
            }
            stack.push((r.clone(), i + 1, d));
            let e = &r.dirs[i];
            let path = r.path.join(&*e.name);
            out.push(Row { parent: r.clone(), idx: i, depth: d });
            if !e.is_link
                && open.contains(&path)
                && let Some(kid) = self.reader.peek(&path)
            {
                stack.push((kid.clone(), 0, d + 1));
            }
        }
        out
    }
}

impl App {
    /// The tree of what is inside `root`, filling `size`.
    pub(super) fn folder_tree(&mut self, ui: &mut egui::Ui, root: &Path, size: Vec2) {
        let pal = style::pal(ui);
        let t = &mut self.ftree;
        if !t.waker_set {
            let ctx = ui.ctx().clone();
            t.reader.set_waker(move || ctx.request_repaint());
            t.waker_set = true;
        }
        t.reader.poll();
        if t.root.as_deref() != Some(root) {
            // Another folder: what was queued for the last one no longer matters.
            t.reader.forget_queue();
            t.root = Some(root.to_path_buf());
        }
        let top = t.reader.get(root);
        // The line above the tree: what is directly inside.
        let head_h = 18.0;
        let (hr, _) = ui.allocate_exact_size(vec2(size.x, head_h), Sense::hover());
        let small = FontId::proportional(11.5);
        let head = match &top {
            None => "Reading…".to_string(),
            Some(r) if r.error.is_some() && r.dirs.is_empty() && r.file_count == 0 => String::new(),
            Some(r) => inside_text(r.dirs.len() as u64, r.file_count),
        };
        ui.painter().text(pos2(hr.left() + 2.0, hr.center().y), Align2::LEFT_CENTER, head, small.clone(), pal.weak);
        if t.reader.busy(root) && top.is_none() {
            ui.put(Rect::from_center_size(pos2(hr.right() - 8.0, hr.center().y), vec2(12.0, 12.0)), egui::Spinner::new().size(12.0));
        }
        let body = vec2(size.x, (size.y - head_h).max(ROW_H * 3.0));
        let Some(top) = top else {
            ui.allocate_exact_size(body, Sense::hover());
            return;
        };
        if top.dirs.is_empty() {
            // Nothing to show as a tree: say why.
            let (r, _) = ui.allocate_exact_size(vec2(size.x, body.y.min(96.0)), Sense::hover());
            let (icon, text) = if top.denied {
                (Icon::Lock, "You don't have permission to open this folder.".to_string())
            } else if let Some(e) = top.error.as_ref().filter(|_| top.file_count == 0) {
                (Icon::Warning, e.clone())
            } else if top.file_count == 0 {
                (Icon::Folder, "This folder is empty.".to_string())
            } else {
                (Icon::File, format!("No folders inside, only {}.", count(top.file_count, "file", "files")))
            };
            let ir = Rect::from_center_size(pos2(r.center().x, r.top() + 24.0), vec2(22.0, 22.0));
            crate::kit::icons::paint(ui.painter(), ir, icon, pal.weak.gamma_multiply(0.7));
            let g = ui.painter().layout(text, FontId::proportional(12.0), pal.weak, r.width() - 16.0);
            ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, ir.bottom() + 8.0), g, pal.weak);
            return;
        }
        let fit = (body.y / ROW_H).floor().max(3.0) as usize;
        let slow = crate::foldertree::slow_place(root, &self.drives);
        let auto = self.ftree.view(root).auto;
        if auto {
            self.ftree.auto_open(root, fit, if slow { 1 } else { AUTO_DEPTH });
        }
        let open = self.ftree.view(root).open.clone();
        let rows = self.ftree.rows(root, &open);
        let mut act = None;
        let font = FontId::proportional(12.5);
        egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            let inner = body - vec2(8.0, 8.0);
            ui.set_min_size(inner);
            ui.set_max_size(inner);
            egui::ScrollArea::vertical().id_salt(("folder-tree", root)).auto_shrink(false).show_rows(ui, ROW_H, rows.len(), |ui, range| {
                for row in &rows[range] {
                    if let Some(a) = self.tree_row(ui, row, &open, &font) {
                        act = Some(a);
                    }
                }
            });
        });
        match act {
            Some(Act::Toggle(p)) => {
                let v = self.ftree.view(root);
                v.auto = false;
                if !v.open.remove(&p) {
                    v.open.insert(p);
                }
            }
            Some(Act::Go(p)) => self.files.go(Location::Dir(p)),
            None => {}
        }
    }

    fn tree_row(&mut self, ui: &mut egui::Ui, row: &Row, open: &HashSet<PathBuf>, font: &FontId) -> Option<Act> {
        let pal = style::pal(ui);
        let e = &row.parent.dirs[row.idx];
        let path = row.parent.path.join(&*e.name);
        // What's inside it, read once it's on screen (links aren't followed).
        let kid = if e.is_link { None } else { self.ftree.reader.get(&path) };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let hovered = resp.hovered();
        if hovered {
            p.rect_filled(r, 3.0, pal.hover);
        }
        // Faint lines down from each parent.
        for d in 0..row.depth {
            let x = r.left() + 7.0 + d as f32 * INDENT;
            p.vline(x, r.y_range(), Stroke::new(1.0, pal.weak.gamma_multiply(0.22)));
        }
        let x0 = r.left() + row.depth as f32 * INDENT;
        let chev = Rect::from_center_size(pos2(x0 + 7.0, r.center().y), vec2(14.0, ROW_H));
        let is_open = open.contains(&path);
        let has_kids = !e.is_link && kid.as_ref().is_none_or(|k| !k.dirs.is_empty());
        if has_kids {
            let t = ui.ctx().animate_bool_with_time(egui::Id::new(("ftree-chev", &path)), is_open, 0.12);
            let c = chev.center();
            let rot = egui::emath::Rot2::from_angle(t * std::f32::consts::FRAC_PI_2);
            let pts = [vec2(-2.0, -4.0), vec2(3.0, 0.0), vec2(-2.0, 4.0)].map(|v| c + rot * v);
            let ink = if ui.rect_contains_pointer(chev) { pal.strong } else { pal.weak };
            p.add(egui::Shape::convex_polygon(pts.to_vec(), ink, Stroke::NONE));
        }
        let ir = Rect::from_center_size(pos2(x0 + 22.0, r.center().y), vec2(15.0, 15.0));
        let empty = kid.as_ref().is_some_and(|k| k.is_empty());
        let denied = kid.as_ref().is_some_and(|k| k.denied);
        self.icons.paint_on(&p, ir, true, "", Color32::GRAY);
        if empty {
            // An empty folder: its icon faded.
            p.rect_filled(ir.expand(1.0), 0.0, pal.well.gamma_multiply(0.45));
        }
        let mark = Rect::from_min_size(ir.right_bottom() - vec2(7.0, 7.0), vec2(9.0, 9.0));
        if e.is_link {
            crate::kit::icons::paint(&p, mark, Icon::External, pal.accent);
        } else if denied {
            crate::kit::icons::paint(&p, mark, Icon::Lock, pal.strong);
        }
        // On the right: the arrow when hovered, else a quiet note.
        let mut right = r.right() - 4.0;
        if hovered {
            let ar = Rect::from_center_size(pos2(right - 6.0, r.center().y), vec2(12.0, 12.0));
            crate::kit::icons::paint(&p, ar, Icon::ArrowRight, pal.accent);
            right -= 16.0;
        } else if empty || denied {
            let g = p.layout_no_wrap(if denied { "no access" } else { "empty" }.into(), FontId::proportional(11.0), pal.weak);
            let w = g.size().x;
            p.galley(pos2(right - w, r.center().y - g.size().y / 2.0), g, pal.weak);
            right -= w + 6.0;
        } else if let Some(k) = kid.as_ref().filter(|k| k.not_local > 0) {
            let cr = Rect::from_center_size(pos2(right - 6.0, r.center().y), vec2(12.0, 12.0));
            let all = k.not_local == k.file_count;
            crate::kit::icons::paint(&p, cr, if all { Icon::Cloud } else { Icon::CloudHalf }, pal.weak);
            right -= 16.0;
        }
        let name_rect = Rect::from_min_max(pos2(ir.right() + 5.0, r.top()), pos2(right - 4.0, r.bottom()));
        let ink = if empty { pal.weak } else if hovered { pal.strong } else { pal.text };
        p.with_clip_rect(name_rect.intersect(p.clip_rect())).text(pos2(name_rect.left(), r.center().y), Align2::LEFT_CENTER, &*e.name, font.clone(), ink);
        let on_chev = has_kids && resp.interact_pointer_pos().is_some_and(|q| q.x < chev.right() + 2.0);
        let resp = if hovered && ui.rect_contains_pointer(chev) && has_kids {
            resp.on_hover_text(if is_open { "Close" } else { "Open, without leaving this folder" })
        } else {
            resp.on_hover_ui(|ui| row_tip(ui, &path, e, kid.as_deref(), row.parent.links.get(&e.name)))
        };
        resp.context_menu(|ui| self.tile_menu(ui, &path, true));
        if resp.clicked() {
            return Some(if on_chev { Act::Toggle(path) } else { Act::Go(path) });
        }
        None
    }
}

/// "3 folders · 12 files"
fn inside_text(dirs: u64, files: u64) -> String {
    match (dirs, files) {
        (0, 0) => "Empty".into(),
        (d, 0) => count(d, "folder", "folders"),
        (0, f) => count(f, "file", "files"),
        (d, f) => format!("{} · {}", count(d, "folder", "folders"), count(f, "file", "files")),
    }
}

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group(n), if n == 1 { one } else { many })
}

/// The tooltip of a row: where it is, what's in it, and anything unusual about it.
fn row_tip(ui: &mut egui::Ui, path: &Path, e: &crate::fsys::listing::Entry, kid: Option<&Read>, link: Option<&PathBuf>) {
    ui.label(egui::RichText::new(&*e.name).strong());
    if let Some(t) = link {
        ui.label(format!("A link to {}", t.shown()));
        ui.weak("Its contents aren't listed here, so a link can't lead round in a circle. Click to go there.");
        return;
    }
    match kid {
        None => {
            ui.weak("Reading…");
        }
        Some(k) => {
            if k.denied {
                ui.label("You don't have permission to open this folder.");
            } else if k.is_empty() {
                ui.label("Empty");
            } else {
                ui.label(inside_text(k.dirs.len() as u64, k.file_count));
            }
            if k.not_local > 0 {
                ui.label(if k.not_local == k.file_count {
                    "Its files are only in the cloud".to_string()
                } else {
                    format!("{} of its files only in the cloud", group(k.not_local))
                });
            }
            if let Some(err) = k.error.as_ref().filter(|_| !k.denied) {
                ui.weak(err);
            }
        }
    }
    if let Some(c) = crate::cloud::root_of(&crate::cloud::known(), path) {
        ui.weak(format!("In {}", c.provider.name()));
    }
    ui.weak("Click to go there. Right-click for more.");
}
