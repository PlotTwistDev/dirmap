//! The folder tree in the preview panel: what is inside the selected folder, a few levels deep,
//! each folder a shortcut, with its size. Click a name to go there in the pane; click the
//! chevron to open or close it without moving; right-click for the usual folder menu.
//!
//! Folders are read a level at a time by [`crate::foldertree::Reader`], only as they come into
//! view or are opened, so selecting a folder never starts a walk of everything below it. Sizes
//! come from the current analysis when it covers the folder, otherwise from one background run
//! of the scan engine over it ([`crate::foldertree::Sizer`]), which on slow drives only starts
//! when asked.

use super::*;
use crate::foldertree::{KidSizes, Read, Size};
use crate::fsys::history::Location;
use crate::fsys::PathShow;
use crate::kit::Icon;
use eframe::egui::Vec2;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// Rows are this tall.
const ROW_H: f32 = 20.0;
/// Each level is indented this much.
const INDENT: f32 = 14.0;
/// Folders whose open branches are remembered.
const VIEWS_MAX: usize = 64;
/// The size column and the bar beside it.
const SIZE_W: f32 = 64.0;
const BAR_W: f32 = 34.0;

/// How sibling folders are ordered.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub(super) enum TreeSort {
    #[default]
    Name,
    NameDesc,
    Largest,
    Smallest,
}

/// How sizes are written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub(super) enum TreeUnits {
    /// Always in megabytes, so the column lines up.
    #[default]
    Mb,
    /// KB, MB, GB or TB, whichever fits.
    Auto,
}

/// The folder tree's options (in the tree's ⋯ menu).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct TreePrefs {
    pub sort: TreeSort,
    pub units: TreeUnits,
    /// A bar beside each size: its share of the folder above.
    pub bars: bool,
    /// Work sizes out by themselves on this computer's drives (never on network shares).
    pub auto_sizes: bool,
    /// Levels opened by themselves, when they fit (1 to 5).
    pub depth: u8,
    /// Files listed too, under each folder's folders.
    pub files: bool,
}

impl Default for TreePrefs {
    fn default() -> Self {
        TreePrefs { sort: TreeSort::Name, units: TreeUnits::Mb, bars: true, auto_sizes: true, depth: 3, files: false }
    }
}

#[derive(Default)]
pub(super) struct FolderTree {
    reader: crate::foldertree::Reader,
    sizer: crate::foldertree::Sizer,
    waker_set: bool,
    /// Per folder shown at the top of the tree: which branches are open.
    views: HashMap<PathBuf, View>,
    /// The order the views were last used, oldest first.
    used: Vec<PathBuf>,
    root: Option<PathBuf>,
    /// Shows only loaded folders (and files) whose names match; cleared for another folder.
    filter: String,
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
    size: Option<Size>,
    /// Its share of the folder above, 0 to 1.
    share: f32,
    /// One of `parent`'s files rather than its folders.
    file: bool,
}

enum Act {
    Go(PathBuf),
    Toggle(PathBuf),
    /// Select a file in the list (its folder shown).
    Reveal(PathBuf),
}

/// Which workspace the tree is in: where a click takes you.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TreeIn {
    /// The focused pane goes there.
    Files,
    /// The map selects and zooms to it.
    Map,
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
    fn auto_open(&mut self, root: &Path, fit: usize, depth: usize, files: bool) {
        let mut open = HashSet::new();
        let Some(top) = self.reader.get(root) else {
            self.view(root).open = open;
            return;
        };
        let lines = |r: &Read| r.dirs.len() + if files { r.files.len() } else { 0 };
        let mut rows = lines(&top);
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
            let more: usize = reads.iter().map(|(_, r)| lines(r)).sum();
            if more == 0 {
                break;
            }
            if rows + more > fit {
                // Not all of it: open the first ones that fit, then stop.
                for (p, r) in reads {
                    if lines(&r) > 0 && rows + lines(&r) <= fit {
                        rows += lines(&r);
                        open.insert(p);
                    } else if lines(&r) > 0 {
                        break;
                    }
                }
                break;
            }
            rows += more;
            for (p, r) in reads {
                if lines(&r) > 0 {
                    next.extend(r.dirs.iter().filter(|e| !e.is_link).map(|e| p.join(&*e.name)));
                    open.insert(p);
                }
            }
            level = next;
        }
        self.view(root).open = open;
    }
}

/// A scan covering a folder: the scanned tree, where it starts, whether it stopped early, items
/// that couldn't be read, and when it was made (None for the analysis).
pub(super) type ScannedBelow = (Arc<crate::scan::Node>, PathBuf, bool, u64, Option<std::time::Instant>);

/// Where sizes come from this frame: the analysis, when it covers the folder, else the sizer.
struct SizeSource<'a> {
    analysis: Option<(&'a Path, &'a crate::scan::Node)>,
    sizer: &'a crate::foldertree::Sizer,
    metric: crate::scan::Metric,
    memo: HashMap<PathBuf, Option<Arc<KidSizes>>>,
}

impl SizeSource<'_> {
    fn kids(&mut self, dir: &Path) -> Option<Arc<KidSizes>> {
        if let Some(k) = self.memo.get(dir) {
            return k.clone();
        }
        let from_analysis = self.analysis.and_then(|(base, tree)| crate::foldertree::node_at(tree, base, dir)).map(|n| crate::foldertree::node_kids(n, self.metric, false));
        let k = from_analysis.or_else(|| self.sizer.kids(dir, self.metric)).map(Arc::new);
        self.memo.insert(dir.to_path_buf(), k.clone());
        k
    }
}

/// The folders and files under `root` already read whose names match `filter`, and every folder
/// on the way to them (at most `LIMIT` items looked at).
fn matching(reader: &crate::foldertree::Reader, root: &Path, filter: &str, files: bool) -> HashSet<PathBuf> {
    const LIMIT: usize = 50_000;
    let mut keep = HashSet::new();
    let mut seen = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Some(r) = reader.peek(&dir) else { continue };
        let names = r.dirs.iter().map(|e| (e, true)).chain(r.files.iter().filter(|_| files).map(|e| (e, false)));
        for (e, is_dir) in names {
            seen += 1;
            if seen > LIMIT {
                return keep;
            }
            let p = dir.join(&*e.name);
            if crate::fsys::listing::name_matches(filter, &e.name) {
                // It and the folders above it, up to the top.
                let mut q = p.clone();
                while q.starts_with(root) && q != root && keep.insert(q.clone()) {
                    if !q.pop() {
                        break;
                    }
                }
            }
            if is_dir && !e.is_link {
                stack.push(p);
            }
        }
    }
    keep
}

/// The rows showing: depth first through the open folders, siblings in the order asked for,
/// folders before files. With `keep`, only those (and their folders, opened).
fn rows(reader: &crate::foldertree::Reader, root: &Path, open: &HashSet<PathBuf>, sizes: &mut SizeSource, prefs: TreePrefs, keep: Option<&HashSet<PathBuf>>) -> Vec<Row> {
    let mut out = Vec::new();
    let Some(top) = reader.peek(root) else { return out };
    let sort = prefs.sort;
    let order = |r: &Read, k: Option<&KidSizes>| -> Vec<(bool, usize)> {
        let mut o: Vec<usize> = (0..r.dirs.len()).collect();
        let size = |i: usize| k.and_then(|k| k.kids.get(&r.dirs[i].name)).map(|s| s.bytes);
        let mut f: Vec<usize> = if prefs.files { (0..r.files.len()).collect() } else { Vec::new() };
        let fsize = |i: usize| r.files[i].shown_size();
        match sort {
            TreeSort::Name => {}
            TreeSort::NameDesc => {
                o.reverse();
                f.reverse();
            }
            // Unknown sizes go last either way.
            TreeSort::Largest => {
                o.sort_by_key(|&i| std::cmp::Reverse(size(i).map_or(0, |b| b + 1)));
                f.sort_by_key(|&i| std::cmp::Reverse(fsize(i)));
            }
            TreeSort::Smallest => {
                o.sort_by_key(|&i| size(i).unwrap_or(u64::MAX));
                f.sort_by_key(|&i| fsize(i));
            }
        }
        let mut all: Vec<(bool, usize)> = o.into_iter().map(|i| (false, i)).collect();
        all.extend(f.into_iter().map(|i| (true, i)));
        if let Some(keep) = keep {
            all.retain(|&(file, i)| keep.contains(&r.path.join(if file { &*r.files[i].name } else { &*r.dirs[i].name })));
        }
        all
    };
    struct Level {
        read: Arc<Read>,
        order: Vec<(bool, usize)>,
        pos: usize,
        depth: usize,
        sizes: Option<Arc<KidSizes>>,
    }
    let k = sizes.kids(root);
    let mut stack = vec![Level { order: order(top, k.as_deref()), read: top.clone(), pos: 0, depth: 0, sizes: k }];
    while let Some(lv) = stack.last_mut() {
        if lv.pos >= lv.order.len() {
            stack.pop();
            continue;
        }
        let (file, i) = lv.order[lv.pos];
        lv.pos += 1;
        let (read, depth, ks) = (lv.read.clone(), lv.depth, lv.sizes.clone());
        let total = ks.as_ref().map_or(0, |k| k.total.bytes);
        if file {
            let bytes = read.files[i].shown_size();
            let share = if total > 0 { (bytes as f64 / total as f64) as f32 } else { 0.0 };
            out.push(Row { parent: read, idx: i, depth, size: Some(Size { bytes, counting: false, partial: false }), share, file: true });
            continue;
        }
        let e = &read.dirs[i];
        let size = ks.as_ref().and_then(|k| k.kids.get(&e.name)).copied();
        let share = match size {
            Some(s) if total > 0 => (s.bytes as f64 / total as f64) as f32,
            _ => 0.0,
        };
        out.push(Row { parent: read.clone(), idx: i, depth, size, share, file: false });
        let path = read.path.join(&*e.name);
        let opened = match keep {
            Some(keep) => keep.contains(&path),
            None => open.contains(&path),
        };
        if !e.is_link
            && opened
            && let Some(kid) = reader.peek(&path)
        {
            let k = sizes.kids(&path);
            stack.push(Level { order: order(kid, k.as_deref()), read: kid.clone(), pos: 0, depth: depth + 1, sizes: k });
        }
    }
    out
}

impl App {
    /// The tree of what is inside `root`, filling `size`.
    pub(super) fn folder_tree(&mut self, ui: &mut egui::Ui, root: &Path, size: Vec2, place: TreeIn) {
        let pal = style::pal(ui);
        let prefs = self.files.prefs.tree;
        let t = &mut self.ftree;
        if !t.waker_set {
            let ctx = ui.ctx().clone();
            t.reader.set_waker(move || ctx.request_repaint());
            t.waker_set = true;
        }
        t.reader.poll();
        if t.sizer.poll() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        if t.root.as_deref() != Some(root) {
            // Another folder: what was queued for the last one no longer matters.
            t.reader.forget_queue();
            t.root = Some(root.to_path_buf());
            t.filter.clear();
        }
        let top = t.reader.get(root);
        let (in_analysis, slow, sizable) = self.tree_sizes(ui.ctx(), root);
        let analysis = self.tree.as_ref().filter(|_| self.job.is_none()).map(|t| (self.scanned_path.as_path(), &**t));
        let mut sizes = SizeSource { analysis, sizer: &self.ftree.sizer, metric: self.metric, memo: HashMap::new() };
        let root_sizes = sizes.kids(root);
        let counting = self.ftree.sizer.counting(root);
        let sized = self.ftree.sizer.sized_for(root).map(|s| (s.errors, s.at, s.partial));
        // The line above the tree: what is directly inside, and the total.
        let head_h = 20.0;
        let (hr, _) = ui.allocate_exact_size(vec2(size.x, head_h), Sense::hover());
        let small = FontId::proportional(11.5);
        let head = match &top {
            None => "Reading…".to_string(),
            Some(r) if r.error.is_some() && r.dirs.is_empty() && r.file_count == 0 => String::new(),
            Some(r) => inside_text(r.dirs.len() as u64, r.file_count),
        };
        ui.painter().text(pos2(hr.left() + 2.0, hr.center().y), Align2::LEFT_CENTER, head, small.clone(), pal.weak);
        let mut act = None;
        let mut head_ui = ui.new_child(egui::UiBuilder::new().max_rect(hr).layout(egui::Layout::right_to_left(egui::Align::Center)));
        head_ui.spacing_mut().item_spacing.x = 6.0;
        let more = crate::kit::icon_button(&mut head_ui, Icon::More, "Sort, units and sizes");
        egui::Popup::menu(&more).show(|ui| {
            if self.folder_tree_menu(ui, root, sizable) {
                act = Some(Act::Toggle(PathBuf::new()));
            }
        });
        if let Some(t) = root_sizes.as_ref().map(|k| k.total).filter(|_| top.as_ref().is_some_and(|r| !r.denied)) {
            let rough = !in_analysis && sized.is_some_and(|s| s.0 > 0);
            let text = format!("{}{}", if t.partial { "≥ " } else if rough { "≈ " } else { "" }, fmt_size(t.bytes, prefs.units));
            let ink = if t.counting { pal.weak } else { pal.strong };
            let resp = head_ui.label(egui::RichText::new(text).color(ink).size(12.0));
            resp.on_hover_ui(|ui| {
                ui.label(format!("{} in all ({})", crate::scan::human(t.bytes), self.metric.label()));
                if in_analysis {
                    ui.weak("From the current analysis.");
                } else if let Some(n) = counting {
                    ui.weak(format!("Still adding up: {} files so far.", group(n)));
                } else if let Some((errors, at, _)) = sized {
                    ui.weak(format!("Worked out {} ago.", ago(at.elapsed().as_secs())));
                    if errors > 0 {
                        ui.weak(format!("{} items couldn't be read, so the real total may be a little more.", group(errors)));
                    }
                }
                if t.partial {
                    ui.weak(format!("Stopped after {} files, so this is the least it holds. Continue adds up the rest.", group(crate::foldertree::SIZE_LIMIT)));
                }
            });
            if t.partial && counting.is_none() && head_ui.link(egui::RichText::new("Continue").size(11.5)).on_hover_text("Add up everything in this folder").clicked() {
                self.ftree.sizer.asked.insert(root.to_path_buf());
            }
            if t.counting {
                head_ui.add(egui::Spinner::new().size(11.0));
            }
        } else if sizable && counting.is_none() && !in_analysis && top.as_ref().is_some_and(|r| !r.denied && !r.dirs.is_empty()) {
            let tip = if slow { "Add up the size of every folder here. On a network share or cloud drive this reads every folder below, so it isn't done by itself." } else { "Add up the size of every folder here." };
            if head_ui.link(egui::RichText::new("Calculate sizes").size(11.5)).on_hover_text(tip).clicked() {
                self.ftree.sizer.asked.insert(root.to_path_buf());
            }
        } else if counting.is_some() || (top.is_none() && self.ftree.reader.busy(root)) {
            head_ui.add(egui::Spinner::new().size(11.0));
        }
        drop(head_ui);
        let mut body = vec2(size.x, (size.y - head_h).max(ROW_H * 3.0));
        let Some(top) = top else {
            ui.allocate_exact_size(body, Sense::hover());
            return;
        };
        let has_rows = !top.dirs.is_empty() || (prefs.files && top.file_count > 0);
        if has_rows {
            body.y -= self.tree_toolbar(ui, root, size.x) + 2.0;
        }
        if !has_rows {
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
        let auto = self.ftree.view(root).auto;
        if auto {
            self.ftree.auto_open(root, fit, if slow { 1 } else { prefs.depth.clamp(1, 5) as usize }, prefs.files);
        }
        let open = self.ftree.view(root).open.clone();
        let analysis = self.tree.as_ref().filter(|_| self.job.is_none()).map(|t| (self.scanned_path.as_path(), &**t));
        let mut sizes = SizeSource { analysis, sizer: &self.ftree.sizer, metric: self.metric, memo: HashMap::new() };
        let filter = self.ftree.filter.trim().to_string();
        let keep = (!filter.is_empty()).then(|| matching(&self.ftree.reader, root, &filter, prefs.files));
        let rows = rows(&self.ftree.reader, root, &open, &mut sizes, prefs, keep.as_ref());
        if rows.is_empty() && keep.is_some() {
            ui.add_space(12.0);
            ui.vertical_centered(|ui| ui.weak(format!("Nothing here is called \"{filter}\", in the folders read so far.")));
            return;
        }
        let font = FontId::proportional(12.5);
        egui::Frame::new().fill(pal.well).corner_radius(style::RADIUS).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            let inner = body - vec2(8.0, 8.0);
            ui.set_min_size(inner);
            ui.set_max_size(inner);
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt(("folder-tree", root)).auto_shrink(false).show_rows(ui, ROW_H, rows.len(), |ui, range| {
                for row in &rows[range] {
                    if let Some(a) = self.tree_row(ui, row, keep.as_ref().unwrap_or(&open), &font, prefs) {
                        act = Some(a);
                    }
                }
            });
        });
        match act {
            // The menu changed something: nothing more to do.
            Some(Act::Toggle(p)) if p.as_os_str().is_empty() => {}
            Some(Act::Toggle(p)) => {
                let v = self.ftree.view(root);
                v.auto = false;
                if !v.open.remove(&p) {
                    v.open.insert(p);
                }
            }
            Some(Act::Go(p)) if place == TreeIn::Map => self.tree_to_map(&p, true),
            Some(Act::Reveal(p)) if place == TreeIn::Map => self.tree_to_map(&p, false),
            Some(Act::Go(p)) => self.files.go(Location::Dir(p)),
            Some(Act::Reveal(p)) => {
                if let (Some(dir), Some(name)) = (p.parent(), p.file_name()) {
                    self.files.reveal(dir.to_path_buf(), vec![name.to_string_lossy().into()]);
                }
            }
            None => {}
        }
    }

    /// In Storage Analysis: select `p` on the map, and zoom into it when it's a folder.
    fn tree_to_map(&mut self, p: &Path, zoom: bool) {
        let Some(tree) = self.shown_tree() else { return };
        let Ok(rel) = p.strip_prefix(&self.scanned_path) else { return };
        let mut at = Vec::new();
        let mut n: &crate::scan::Node = &tree;
        for c in rel.components() {
            let name = c.as_os_str().to_string_lossy();
            let Some(i) = n.children.iter().position(|k| *k.name == *name) else { return };
            at.push(i as u32);
            n = &n.children[i];
        }
        if zoom && n.is_dir {
            self.zoom = at.clone();
        }
        self.select(at);
    }

    /// The row of controls over the tree: open or close everything, read again, files too,
    /// and the filter. Returns its height.
    fn tree_toolbar(&mut self, ui: &mut egui::Ui, root: &Path, w: f32) -> f32 {
        let h = 26.0;
        let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
        bar.spacing_mut().item_spacing.x = 0.0;
        let pal = style::pal(&bar);
        // Two small chevrons: down (open all) or right (close all).
        let chevrons = |ui: &mut egui::Ui, down: bool, tip: &str| {
            let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(rect, 4.0, pal.hover);
            }
            let ink = if resp.hovered() { pal.strong } else { pal.weak };
            for d in [-3.0, 3.0] {
                let pts = if down {
                    let c = rect.center() + vec2(0.0, d);
                    [c + vec2(-4.0, -2.0), c + vec2(0.0, 2.0), c + vec2(4.0, -2.0)]
                } else {
                    let c = rect.center() + vec2(d, 0.0);
                    [c + vec2(-2.0, -4.0), c + vec2(2.0, 0.0), c + vec2(-2.0, 4.0)]
                };
                ui.painter().add(egui::Shape::line(pts.to_vec(), Stroke::new(1.4, ink)));
            }
            resp.on_hover_text(tip)
        };
        if chevrons(&mut bar, true, "Open every folder read so far").clicked() {
            let mut all = HashSet::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(d) = stack.pop() {
                if let Some(r) = self.ftree.reader.peek(&d) {
                    all.insert(d.clone());
                    stack.extend(r.dirs.iter().filter(|e| !e.is_link).map(|e| d.join(&*e.name)));
                }
                if all.len() > 20_000 {
                    break;
                }
            }
            all.remove(root);
            let v = self.ftree.view(root);
            v.auto = false;
            v.open = all;
        }
        if chevrons(&mut bar, false, "Close every folder").clicked() {
            let v = self.ftree.view(root);
            v.auto = false;
            v.open.clear();
        }
        if crate::kit::icon_button(&mut bar, Icon::Refresh, "Read these folders again (and their sizes)").clicked() {
            self.ftree.reader.forget_under(root);
            if self.ftree.sizer.sized_for(root).is_some() || self.ftree.sizer.counting(root).is_some() {
                self.ftree.sizer.forget(root);
            }
            self.ftree.view(root).auto = true;
        }
        let files = self.files.prefs.tree.files;
        let fr = crate::kit::icon_button(&mut bar, if files { Icon::File } else { Icon::Folder }, if files { "Showing folders and files: click for folders only" } else { "Showing folders only: click to list files too" });
        if files {
            bar.painter().rect_stroke(fr.rect.shrink(2.0), 4.0, Stroke::new(1.0, pal.accent.gamma_multiply(0.6)), egui::StrokeKind::Inside);
        }
        if fr.clicked() {
            self.files.prefs.tree.files = !files;
            self.ftree.view(root).auto = true;
        }
        bar.add_space(6.0);
        let edit = egui::TextEdit::singleline(&mut self.ftree.filter).hint_text("Filter by name").desired_width(bar.available_width() - 2.0);
        bar.add(edit).on_hover_text("Shows the folders read so far whose names match, and the folders they're in. * and ? work as wildcards.");
        h
    }

    /// The tree's ⋯ menu. True when something was chosen.
    fn folder_tree_menu(&mut self, ui: &mut egui::Ui, root: &Path, sizable: bool) -> bool {
        let p = &mut self.files.prefs.tree;
        let before = *p;
        ui.label(egui::RichText::new("Sort folders by").weak().size(11.0));
        ui.radio_value(&mut p.sort, TreeSort::Name, "Name, A to Z");
        ui.radio_value(&mut p.sort, TreeSort::NameDesc, "Name, Z to A");
        ui.radio_value(&mut p.sort, TreeSort::Largest, "Size, largest first");
        ui.radio_value(&mut p.sort, TreeSort::Smallest, "Size, smallest first");
        ui.separator();
        ui.label(egui::RichText::new("Open by themselves, when they fit").weak().size(11.0));
        ui.horizontal(|ui| {
            for d in 1..=5u8 {
                ui.selectable_value(&mut p.depth, d, format!("{d}")).on_hover_text(if d == 1 { "1 level" } else { "levels" });
            }
        });
        ui.separator();
        ui.label(egui::RichText::new("Sizes").weak().size(11.0));
        ui.radio_value(&mut p.units, TreeUnits::Mb, "In MB");
        ui.radio_value(&mut p.units, TreeUnits::Auto, "In KB, MB, GB or TB");
        ui.checkbox(&mut p.bars, "Bars showing each folder's share");
        ui.checkbox(&mut p.auto_sizes, "Work out sizes by themselves").on_hover_text("On this computer's drives. On network shares and cloud drives sizes are only worked out when you ask.");
        let mut done = *p != before;
        if p.depth != before.depth {
            for v in self.ftree.views.values_mut() {
                v.auto = true;
            }
        }
        if sizable && ui.button("Recalculate sizes").on_hover_text("Read every folder below this one again").clicked() {
            self.ftree.sizer.forget(root);
            self.ftree.sizer.asked.insert(root.to_path_buf());
            done = true;
        }
        if done {
            ui.close();
        }
        done
    }

    /// A file in the tree (when files are shown): click to select it in the list.
    fn tree_file_row(&mut self, ui: &mut egui::Ui, row: &Row, font: &FontId, prefs: TreePrefs) -> Option<Act> {
        let pal = style::pal(ui);
        let e = &row.parent.files[row.idx];
        let path = row.parent.path.join(&*e.name);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        let hovered = resp.hovered();
        if hovered {
            p.rect_filled(r, 3.0, pal.hover);
        }
        for d in 0..row.depth {
            let x = r.left() + 7.0 + d as f32 * INDENT;
            p.vline(x, r.y_range(), Stroke::new(1.0, pal.weak.gamma_multiply(0.22)));
        }
        let x0 = r.left() + row.depth as f32 * INDENT;
        let ir = Rect::from_center_size(pos2(x0 + 22.0, r.center().y), vec2(14.0, 14.0));
        let tint = self.colors.get(e.ext()).copied().unwrap_or(Color32::GRAY);
        self.icons.paint_on(&p, ir, false, e.ext(), tint);
        let mut right = r.right() - 4.0;
        let text = fmt_size(e.shown_size(), prefs.units);
        p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, text, FontId::proportional(11.5), pal.weak);
        right -= SIZE_W;
        if prefs.bars && r.width() > 220.0 && !hovered {
            let bar = Rect::from_min_size(pos2(right - BAR_W, r.center().y - 2.5), vec2(BAR_W, 5.0));
            p.rect_filled(bar, 2.5, pal.weak.gamma_multiply(0.14));
            if row.share > 0.0 {
                p.rect_filled(Rect::from_min_size(bar.min, vec2((BAR_W * row.share).max(1.5), bar.height())), 2.5, tint.gamma_multiply(0.8));
            }
            right -= BAR_W + 6.0;
        }
        if e.not_local() {
            let cr = Rect::from_center_size(pos2(right - 6.0, r.center().y), vec2(12.0, 12.0));
            let all = e.flags & crate::scan::store::ONLINE_ONLY != 0;
            crate::kit::icons::paint(&p, cr, if all { Icon::Cloud } else { Icon::CloudHalf }, pal.weak);
            right -= 16.0;
        }
        let name_rect = Rect::from_min_max(pos2(ir.right() + 5.0, r.top()), pos2(right - 4.0, r.bottom()));
        p.with_clip_rect(name_rect.intersect(p.clip_rect())).text(pos2(name_rect.left(), r.center().y), Align2::LEFT_CENTER, &*e.name, font.clone(), if hovered { pal.strong } else { pal.weak });
        let resp = resp.on_hover_ui(|ui| {
            ui.label(egui::RichText::new(&*e.name).strong());
            ui.label(format!("{} ({})", crate::scan::human(e.shown_size()), self.metric.label()));
            if e.modified > 0 {
                ui.weak(format!("Modified {}", fmt_time(e.modified)));
            }
            if e.not_local() {
                ui.weak("Not (all) on this computer: it's in the cloud.");
            }
            ui.weak("Click to select it in the list. Right-click for more.");
        });
        resp.context_menu(|ui| self.tile_menu(ui, &path, false));
        resp.clicked().then_some(Act::Reveal(path))
    }

    fn tree_row(&mut self, ui: &mut egui::Ui, row: &Row, open: &HashSet<PathBuf>, font: &FontId, prefs: TreePrefs) -> Option<Act> {
        if row.file {
            return self.tree_file_row(ui, row, font, prefs);
        }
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
        // On the right: the size (or a note), the bar, and the arrow when hovered.
        let mut right = r.right() - 4.0;
        let note = if denied {
            Some("no access")
        } else if empty {
            Some("empty")
        } else if e.is_link {
            Some("link")
        } else {
            None
        };
        let small = FontId::proportional(11.5);
        if let Some(n) = note {
            p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, n, FontId::proportional(11.0), pal.weak);
            right -= SIZE_W;
        } else if let Some(s) = row.size {
            if s.counting && s.bytes == 0 {
                let c = pos2(right - 8.0, r.center().y);
                let t = ui.input(|i| i.time) as f32;
                // A small turning arc: still adding up.
                p.add(egui::Shape::Path(egui::epaint::PathShape::line(
                    (0..8).map(|k| c + 4.0 * vec2((t * 6.0 + k as f32 * 0.6).cos(), (t * 6.0 + k as f32 * 0.6).sin())).collect(),
                    Stroke::new(1.2, pal.weak),
                )));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            } else {
                let text = format!("{}{}", if s.partial { "≥ " } else { "" }, fmt_size(s.bytes, prefs.units));
                p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, text, small.clone(), if s.counting { pal.weak } else { pal.text });
            }
            right -= SIZE_W;
        } else if self.ftree.sizer.counting(&path).is_some() {
            right -= SIZE_W;
        }
        let bar = Rect::from_min_size(pos2(right - BAR_W, r.center().y - 2.5), vec2(BAR_W, 5.0));
        if hovered {
            let ar = Rect::from_center_size(pos2(right - 7.0, r.center().y), vec2(12.0, 12.0));
            crate::kit::icons::paint(&p, ar, Icon::ArrowRight, pal.accent);
            right -= if prefs.bars && row.size.is_some() { BAR_W + 6.0 } else { 18.0 };
        } else if prefs.bars && row.size.is_some() && note.is_none() && r.width() > 220.0 {
            p.rect_filled(bar, 2.5, pal.weak.gamma_multiply(0.14));
            if row.share > 0.0 {
                p.rect_filled(Rect::from_min_size(bar.min, vec2((BAR_W * row.share).max(1.5), bar.height())), 2.5, pal.accent.gamma_multiply(0.8));
            }
            right -= BAR_W + 6.0;
        }
        if let Some(k) = kid.as_ref().filter(|k| k.not_local > 0 && !hovered) {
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
            let metric = self.metric;
            resp.on_hover_ui(|ui| row_tip(ui, &path, e, kid.as_deref(), row.parent.links.get(&e.name), row.size, row.share, metric))
        };
        resp.context_menu(|ui| self.tile_menu(ui, &path, true));
        if resp.clicked() {
            return Some(if on_chev { Act::Toggle(path) } else { Act::Go(path) });
        }
        None
    }
}

impl App {
    /// Make sure `root`'s sizes are known or on their way: from the analysis when it covers the
    /// folder, else worked out here (by themselves only on this computer's drives). Returns
    /// whether the analysis covers it, whether it's somewhere slow, and whether it can be sized.
    pub(super) fn tree_sizes(&mut self, ctx: &egui::Context, root: &Path) -> (bool, bool, bool) {
        let slow = crate::foldertree::slow_place(root, &self.drives);
        let in_analysis = self.tree.as_ref().filter(|_| self.job.is_none()).is_some_and(|t| crate::foldertree::node_at(t, &self.scanned_path, root).is_some());
        let sizable = !crate::fsys::remote::is_remote(root) && crate::fsys::archive::split(root).is_none();
        if !in_analysis && sizable {
            let opts = || crate::scan::Options { one_file_system: self.settings.one_file_system && !self.force_all_fs, threads: 2, metric: self.metric, cloud_mounts: self.settings.cloud_mounts, ..Default::default() };
            let ctx = ctx.clone();
            self.ftree.sizer.want(root, self.files.prefs.tree.auto_sizes && !slow, opts, move || ctx.request_repaint());
        }
        (in_analysis, slow, sizable)
    }

    /// Everything below `dir`, as scanned: the scanned tree it's in and where that tree starts,
    /// whether the count stopped early, how many items couldn't be read, and when it was worked
    /// out (None when it's the analysis's).
    pub(super) fn scanned_below(&self, dir: &Path) -> Option<ScannedBelow> {
        if let Some(t) = self.tree.as_ref().filter(|_| self.job.is_none())
            && crate::foldertree::node_at(t, &self.scanned_path, dir).is_some()
        {
            return Some((t.clone(), self.scanned_path.clone(), false, 0, None));
        }
        let s = self.ftree.sizer.sized_for(dir)?;
        crate::foldertree::node_at(&s.node, &s.root, dir)?;
        Some((s.node.clone(), s.root.clone(), s.partial, s.errors, Some(s.at)))
    }

    /// Files counted so far for `dir`, while its sizes are being worked out.
    pub(super) fn tree_counting(&self, dir: &Path) -> Option<u64> {
        self.ftree.sizer.counting(dir)
    }

    /// Ask for `dir`'s sizes to be worked out in full (no file limit, and on slow drives too).
    pub(super) fn tree_size_asked(&mut self, dir: &Path) {
        self.ftree.sizer.asked.insert(dir.to_path_buf());
    }

    /// Forget what's known of `dir`, so it's read and added up again.
    pub(super) fn tree_refresh(&mut self, dir: &Path) {
        self.ftree.sizer.forget(dir);
        self.ftree.reader.forget_under(dir);
    }

    /// `dir` as read (its folders and files directly inside), asking for it when not known.
    pub(super) fn tree_read(&mut self, ctx: &egui::Context, dir: &Path) -> Option<Arc<Read>> {
        let t = &mut self.ftree;
        if !t.waker_set {
            let ctx = ctx.clone();
            t.reader.set_waker(move || ctx.request_repaint());
            t.waker_set = true;
        }
        t.reader.poll();
        if t.sizer.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        t.reader.get(dir)
    }

    /// A folder's size and file count worked out for the tree, when the analysis doesn't cover it.
    pub(super) fn tree_total(&self, dir: &Path) -> Option<(Size, u64)> {
        self.ftree.sizer.total(dir, self.metric)
    }
}

/// A size for the column: in MB (lining up), or scaled.
pub(super) fn fmt_size(bytes: u64, units: TreeUnits) -> String {
    match units {
        TreeUnits::Auto => crate::scan::human(bytes),
        TreeUnits::Mb => {
            // A megabyte as the app counts them (1000 or 1024 based, as set).
            let mb = crate::scan::parse_size("1 MB").unwrap_or(1 << 20).max(1) as f64;
            let v = bytes as f64 / mb;
            if bytes == 0 {
                "0 MB".into()
            } else if v < 0.1 {
                "< 0.1 MB".into()
            } else if v < 100.0 {
                format!("{v:.1} MB")
            } else {
                format!("{} MB", group(v.round() as u64))
            }
        }
    }
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => "moments".into(),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h", secs / 3600),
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
#[allow(clippy::too_many_arguments)]
fn row_tip(ui: &mut egui::Ui, path: &Path, e: &crate::fsys::listing::Entry, kid: Option<&Read>, link: Option<&PathBuf>, size: Option<Size>, share: f32, metric: crate::scan::Metric) {
    ui.label(egui::RichText::new(&*e.name).strong());
    if let Some(t) = link {
        ui.label(format!("A link to {}", t.shown()));
        ui.weak("Its contents aren't listed or counted here, so a link can't lead round in a circle or be counted twice. Click to go there.");
        return;
    }
    if let Some(s) = size {
        let mut line = format!("{}{} ({})", if s.partial { "at least " } else { "" }, crate::scan::human(s.bytes), metric.label());
        if share > 0.0 {
            line.push_str(&format!(", {:.0}% of the folder above", share * 100.0));
        }
        ui.label(line);
        if s.counting {
            ui.weak("Still adding up…");
        }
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
                ui.label(format!("Directly inside: {}", inside_text(k.dirs.len() as u64, k.file_count)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_line_up_in_megabytes() {
        crate::scan::set_decimal_units(false);
        assert_eq!(fmt_size(0, TreeUnits::Mb), "0 MB");
        assert_eq!(fmt_size(1000, TreeUnits::Mb), "< 0.1 MB");
        assert_eq!(fmt_size(5 << 20, TreeUnits::Mb), "5.0 MB");
        assert_eq!(fmt_size(1234 << 20, TreeUnits::Mb), format!("{} MB", group(1234)));
        assert_eq!(fmt_size(5 << 30, TreeUnits::Auto), "5.0 GB");
    }
}
