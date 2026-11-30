//! The overview of the current folder, in the preview panel when nothing is selected: how big
//! it is (data and space on disk), how many files and folders are in it, what kinds of file
//! fill it, its largest items, its folders as a tree, and shortcuts to look further.
//!
//! Everything comes from one scan of the folder: the analysis when it covers the folder, else
//! the folder tree's own background run ([`crate::foldertree::Sizer`]), so the overview, the
//! tree's sizes and the Details tab never count the same files twice. The figures are worked
//! out from that scan once, on a background thread, and kept until the folder or the scan
//! changes. Nothing here changes a file: every row only selects, opens or shows.

use super::*;
use crate::categories::Category;
use crate::fsys::history::Location;
use crate::kit::{self, Icon, Kind as K};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Largest items remembered per list.
const TOP: usize = 50;
/// Largest items shown before Show more.
const SHOWN: usize = 5;
const ROW_H: f32 = 20.0;

/// Which largest items are listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub(super) enum Largest {
    #[default]
    Both,
    Files,
    Folders,
}

/// The overview's sections, as bits of [`OverviewPrefs::closed`].
#[derive(Clone, Copy)]
enum Sect {
    Types = 1,
    Largest = 2,
    Folders = 4,
    Shortcuts = 8,
}

/// What the overview remembers between runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct OverviewPrefs {
    /// Sections folded away ([`Sect`] bits).
    pub closed: u8,
    pub largest: Largest,
}

/// A file or folder in a largest list, by its path below the folder.
#[derive(Clone, Debug)]
pub(super) struct Item {
    pub rel: PathBuf,
    pub bytes: u64,
    pub is_dir: bool,
    pub cat: Category,
}

/// One kind of file: how much of the folder it takes.
#[derive(Clone, Copy, Debug)]
pub(super) struct KindTotal {
    pub cat: Category,
    pub bytes: u64,
    pub files: u64,
}

/// The figures of a folder, worked out from its scan.
#[derive(Debug, Default)]
pub(super) struct Stats {
    pub logical: u64,
    pub alloc: u64,
    pub files: u64,
    /// Folders at any depth below.
    pub dirs: u64,
    /// Kinds of file, biggest first (only those present).
    pub kinds: Vec<KindTotal>,
    /// The largest files anywhere below.
    pub files_top: Vec<Item>,
    /// …and of each kind.
    pub by_kind: Vec<(Category, Vec<Item>)>,
    /// The folders directly inside, largest first.
    pub dirs_top: Vec<Item>,
}

/// Keeps the largest items seen, cheaply: items below the smallest kept are never built.
#[derive(Default)]
struct Top {
    items: Vec<Item>,
    floor: u64,
}

impl Top {
    fn wants(&self, b: u64) -> bool {
        b > 0 && b >= self.floor
    }

    fn push(&mut self, it: Item) {
        self.items.push(it);
        if self.items.len() >= TOP * 4 {
            self.trim();
        }
    }

    fn trim(&mut self) {
        self.items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.rel.cmp(&b.rel)));
        self.items.truncate(TOP);
        if self.items.len() == TOP {
            self.floor = self.items[TOP - 1].bytes;
        }
    }

    fn done(mut self) -> Vec<Item> {
        self.trim();
        self.items
    }
}

/// A macOS application: everything in it counts as the application's.
fn is_app(name: &str) -> bool {
    name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".app")
}

/// Works out a folder's figures from its scanned node.
pub(super) fn stats(n: &crate::scan::Node, m: crate::scan::Metric) -> Stats {
    let mut s = Stats { logical: n.logical, alloc: n.alloc, files: n.files, ..Default::default() };
    let mut kinds = [(0u64, 0u64); Category::ALL.len()];
    let mut all = Top::default();
    let mut by_kind: Vec<Top> = (0..Category::ALL.len()).map(|_| Top::default()).collect();
    let mut stack: Vec<(&crate::scan::Node, Arc<PathBuf>, bool)> = vec![(n, Arc::new(PathBuf::new()), false)];
    while let Some((d, rel, in_app)) = stack.pop() {
        for c in &d.children {
            if c.is_dir {
                s.dirs += 1;
                stack.push((c, Arc::new(rel.join(&*c.name)), in_app || is_app(&c.name)));
                continue;
            }
            let b = c.size_by(m);
            let cat = crate::categories::of_in(&c.name, in_app);
            let k = &mut kinds[cat as usize];
            k.0 += b;
            k.1 += 1;
            let (to_all, to_kind) = (all.wants(b), by_kind[cat as usize].wants(b));
            if to_all || to_kind {
                let it = Item { rel: rel.join(&*c.name), bytes: b, is_dir: false, cat };
                if to_kind {
                    by_kind[cat as usize].push(it.clone());
                }
                if to_all {
                    all.push(it);
                }
            }
        }
    }
    s.kinds = Category::ALL.iter().map(|&cat| KindTotal { cat, bytes: kinds[cat as usize].0, files: kinds[cat as usize].1 }).filter(|k| k.files > 0).collect();
    s.kinds.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.files.cmp(&a.files)));
    s.files_top = all.done();
    s.by_kind = Category::ALL.iter().zip(by_kind).map(|(&c, t)| (c, t.done())).filter(|(_, v)| !v.is_empty()).collect();
    let mut dirs: Vec<Item> = n.children.iter().filter(|c| c.is_dir).map(|c| Item { rel: PathBuf::from(&*c.name), bytes: c.size_by(m), is_dir: true, cat: Category::Other }).collect();
    dirs.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.rel.cmp(&b.rel)));
    dirs.truncate(TOP);
    s.dirs_top = dirs;
    s
}

/// What the overview keeps between frames.
#[derive(Default)]
pub(super) struct Overview {
    /// The figures last worked out, and what they were worked out from: the folder, the scan
    /// (by address) and the size measure.
    done: Option<(Key, Arc<Stats>)>,
    working: Option<(Key, Arc<Mutex<Option<Stats>>>)>,
    /// Show only this kind in the largest list (and pick it out on the bar).
    pub kind: Option<Category>,
    /// Largest items shown.
    shown: usize,
    /// The folder the choices above were made in.
    dir: PathBuf,
}

type Key = (PathBuf, usize, crate::scan::Metric);

impl Overview {
    /// `dir`'s figures from the scan `root` (made of `base`), when worked out; starts working
    /// them out otherwise, and asks for a repaint when they're ready.
    fn stats(&mut self, ctx: &egui::Context, root: &Arc<crate::scan::Node>, base: &Path, dir: &Path, m: crate::scan::Metric) -> Option<Arc<Stats>> {
        let key: Key = (dir.to_path_buf(), Arc::as_ptr(root) as usize, m);
        if let Some((k, s)) = &self.done
            && *k == key
        {
            return Some(s.clone());
        }
        // Meanwhile, the last figures if they were this folder's (the scan was redone).
        let last = |o: &Self| o.done.as_ref().filter(|(k, _)| k.0 == dir && k.2 == m).map(|(_, s)| s.clone());
        if let Some((k, slot)) = &self.working
            && *k == key
        {
            let ready = slot.lock().unwrap().take();
            let Some(s) = ready else { return last(self) };
            let s = Arc::new(s);
            self.done = Some((key, s.clone()));
            self.working = None;
            return Some(s);
        }
        let slot = Arc::new(Mutex::new(None));
        let (out, root, base, at, ctx) = (slot.clone(), root.clone(), base.to_path_buf(), dir.to_path_buf(), ctx.clone());
        let started = std::thread::Builder::new().name("filescape-overview".into()).spawn(move || {
            if let Some(n) = crate::foldertree::node_at(&root, &base, &at) {
                *out.lock().unwrap() = Some(stats(n, m));
                ctx.request_repaint();
            }
        });
        if started.is_ok() {
            self.working = Some((key, slot));
        }
        last(self)
    }
}

/// A distinct colour for each kind of file, in both themes.
fn kind_colour(c: Category) -> Color32 {
    match c {
        Category::Images => Color32::from_rgb(64, 156, 255),
        Category::Video => Color32::from_rgb(175, 110, 240),
        Category::Audio => Color32::from_rgb(240, 100, 170),
        Category::Documents => Color32::from_rgb(60, 185, 140),
        Category::Archives => Color32::from_rgb(240, 165, 50),
        Category::Code => Color32::from_rgb(120, 200, 70),
        Category::Models => Color32::from_rgb(235, 90, 80),
        Category::Programs => Color32::from_rgb(95, 120, 230),
        Category::Applications => Color32::from_rgb(40, 190, 210),
        Category::DiskImages => Color32::from_rgb(200, 150, 110),
        Category::Other => Color32::from_rgb(140, 145, 155),
    }
}

/// A kind's name without the emoji the filter menus put before it.
fn kind_name(c: Category) -> &'static str {
    let l = c.label();
    l.split_once(' ').map_or(l, |(_, n)| n)
}

fn count(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", group(n), if n == 1 { one } else { many })
}

/// A share in whole percent, with "< 1%" rather than 0% for a little.
fn percent(p: f64) -> String {
    if p > 0.0 && p < 1.0 { "< 1%".into() } else { format!("{p:.0}%") }
}

fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        _ => format!("{} h ago", secs / 3600),
    }
}

/// A section's heading, which folds it away or back when clicked. True when clicked.
fn heading(ui: &mut egui::Ui, title: &str, open: bool) -> bool {
    let pal = style::pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, pal.hover);
    }
    // A chevron: down when open, right when folded.
    let c = pos2(r.left() + 9.0, r.center().y);
    let pts = if open { vec![c + vec2(-3.5, -1.8), c + vec2(0.0, 1.8), c + vec2(3.5, -1.8)] } else { vec![c + vec2(-1.8, -3.5), c + vec2(1.8, 0.0), c + vec2(-1.8, 3.5)] };
    ui.painter().add(egui::Shape::line(pts, Stroke::new(1.4, pal.weak)));
    ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(12.5), pal.strong);
    resp.on_hover_text(if open { "Fold this section away" } else { "Show this section" }).clicked()
}

impl App {
    /// The overview of `dir` (the folder shown in the pane, nothing selected in it), `tall`
    /// points high at most.
    pub(super) fn folder_overview(&mut self, ui: &mut egui::Ui, dir: &Path, tall: f32) {
        let ctx = ui.ctx().clone();
        if self.overview.dir != dir {
            self.overview.dir = dir.to_path_buf();
            self.overview.kind = None;
            self.overview.shown = SHOWN;
        }
        let top = self.tree_read(&ctx, dir);
        let (in_analysis, slow, sizable) = self.tree_sizes(&ctx, dir);
        let below = self.scanned_below(dir);
        let stats = below.as_ref().and_then(|(root, base, ..)| self.overview.stats(&ctx, root, base, dir, self.metric));
        let w = ui.available_width();
        egui::ScrollArea::vertical().id_salt(("folder-overview", dir)).auto_shrink([false, true]).max_height(tall).show(ui, |ui| {
            ui.set_width(w - 2.0);
            self.overview_summary(ui, dir, top.as_deref(), stats.as_deref(), below.as_ref().map(|b| (b.2, b.3, b.4)), (in_analysis, slow, sizable));
            let closed = self.files.prefs.overview.closed;
            let open = |s: Sect| closed & s as u8 == 0;
            let mut fold = 0u8;
            if let Some(s) = stats.as_deref().filter(|s| !s.kinds.is_empty()) {
                ui.add_space(4.0);
                if heading(ui, "Types", open(Sect::Types)) {
                    fold |= Sect::Types as u8;
                }
                if open(Sect::Types) {
                    self.overview_types(ui, s);
                }
                ui.add_space(4.0);
                if heading(ui, "Largest items", open(Sect::Largest)) {
                    fold |= Sect::Largest as u8;
                }
                if open(Sect::Largest) {
                    self.overview_largest(ui, dir, s);
                }
            } else if stats.is_none() && sizable {
                ui.add_space(6.0);
                ui.weak("Types and largest items appear once the folder has been added up.");
            }
            ui.add_space(4.0);
            if heading(ui, "Folders", open(Sect::Folders)) {
                fold |= Sect::Folders as u8;
            }
            if open(Sect::Folders) {
                let h = (tall * 0.55).clamp(200.0, 440.0);
                let w = ui.available_width();
                self.folder_tree(ui, dir, vec2(w, h), super::ftree::TreeIn::Files);
            }
            ui.add_space(4.0);
            if heading(ui, "Shortcuts", open(Sect::Shortcuts)) {
                fold |= Sect::Shortcuts as u8;
            }
            if open(Sect::Shortcuts) {
                self.overview_shortcuts(ui, dir, in_analysis);
            }
            self.files.prefs.overview.closed ^= fold;
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Select an item to see its preview. Space opens a large preview.").color(style::pal(ui).weak).size(11.5));
        });
    }

    /// The folder's name and its figures: sizes, counts, its largest file and folder, and
    /// where the figures came from.
    #[allow(clippy::type_complexity)]
    fn overview_summary(&mut self, ui: &mut egui::Ui, dir: &Path, top: Option<&crate::foldertree::Read>, stats: Option<&Stats>, scan: Option<(bool, u64, Option<std::time::Instant>)>, (in_analysis, slow, sizable): (bool, bool, bool)) {
        let pal = style::pal(ui);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let name = dir.file_name().map_or_else(|| dir.shown(), |n| n.to_string_lossy().into_owned());
            ui.add(egui::Label::new(egui::RichText::new(name).strong().size(14.0)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_button(ui, Icon::Refresh, "Read this folder again and add it up again").clicked() {
                    self.tree_refresh(dir);
                }
            });
        });
        let live = self.tree_total(dir).filter(|_| stats.is_none());
        let counting = self.tree_counting(dir);
        let (partial, errors) = scan.map_or((live.is_some_and(|l| l.0.partial), 0), |s| (s.0, s.1));
        let mark = if partial { "≥ " } else if errors > 0 && !in_analysis { "≈ " } else { "" };
        let unknown = "–".to_string();
        let (logical, alloc, files, dirs) = match (stats, live, top) {
            (Some(s), ..) => (format!("{mark}{}", crate::scan::human(s.logical)), format!("{mark}{}", crate::scan::human(s.alloc)), group(s.files), group(s.dirs)),
            (None, Some((sz, n)), t) => (format!("{}{}", if sz.partial { "≥ " } else { "" }, crate::scan::human(sz.bytes)), unknown.clone(), group(n), t.map_or(unknown.clone(), |t| group(t.dirs.len() as u64))),
            (None, None, Some(t)) => (unknown.clone(), unknown.clone(), group(t.file_count), group(t.dirs.len() as u64)),
            _ => (unknown.clone(), unknown.clone(), unknown.clone(), unknown),
        };
        let ink = (stats.is_none() && counting.is_some()).then_some(pal.weak);
        let below = if stats.is_some() || live.is_some() { "in this folder and every folder below it" } else { "directly in this folder" };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            super::summary::stat(ui, "Size", &logical, "The files' own sizes added up (what Explorer calls Size)", ink);
            super::summary::stat(ui, "On disk", &alloc, "Space the files take on the drive. Files that are only in the cloud take none; hard links are counted once", ink);
            super::summary::stat(ui, "Files", &files, &format!("Files {below}"), ink);
            super::summary::stat(ui, "Folders", &dirs, &format!("Folders {below}"), ink);
        });
        let small = |t: String| egui::RichText::new(t).size(11.5).color(pal.weak);
        // The hidden items, the largest file and the largest folder.
        if let Some(t) = top {
            let hidden = t.dirs.iter().chain(&t.files).filter(|e| e.hidden).count() as u64;
            if hidden > 0 {
                ui.label(small(format!("{} directly inside", count(hidden, "hidden item", "hidden items")))).on_hover_text("Items hidden by their name (starting with a dot) or marked hidden. The list shows them when Hidden Items is on.");
            }
        }
        if let Some(s) = stats {
            let mut go = None;
            if let Some(f) = s.files_top.first() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(small("Largest file".into()));
                    let name = f.rel.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    if ui.add(egui::Label::new(egui::RichText::new(name).size(11.5).color(pal.accent)).truncate().sense(Sense::click())).on_hover_text(format!("{}\nClick to select it", f.rel.display())).clicked() {
                        go = Some(f.clone());
                    }
                    ui.label(small(crate::scan::human(f.bytes)));
                });
            }
            if let Some(d) = s.dirs_top.first() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(small("Largest folder".into()));
                    if ui.add(egui::Label::new(egui::RichText::new(d.rel.display().to_string()).size(11.5).color(pal.accent)).truncate().sense(Sense::click())).on_hover_text("Click to go there").clicked() {
                        go = Some(d.clone());
                    }
                    ui.label(small(crate::scan::human(d.bytes)));
                });
            }
            if let Some(it) = go {
                self.overview_open(dir, &it);
            }
        }
        // Where the figures came from, and what's still to come.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(n) = counting {
                ui.add(egui::Spinner::new().size(11.0));
                ui.label(small(format!("Adding up… {} files so far", group(n))));
            } else if in_analysis {
                ui.label(small("From the current analysis".into()));
            } else if let Some((_, _, Some(at))) = scan {
                ui.label(small(format!("Added up {}", ago(at.elapsed().as_secs()))));
            } else if sizable && stats.is_none() {
                let tip = if slow { "Add up everything in this folder. On a network share or cloud drive this reads every folder below, so it isn't done by itself." } else { "Add up everything in this folder." };
                if ui.link(egui::RichText::new("Calculate sizes").size(11.5)).on_hover_text(tip).clicked() {
                    self.tree_size_asked(dir);
                }
            }
            if partial && counting.is_none() {
                ui.label(small(format!("· stopped after {} files, so these are the least it holds.", group(crate::foldertree::SIZE_LIMIT))));
                if ui.link(egui::RichText::new("Continue").size(11.5)).on_hover_text("Add up everything in this folder").clicked() {
                    self.tree_size_asked(dir);
                }
            }
            if errors > 0 && !in_analysis {
                ui.label(small(format!("· {} couldn't be read, so the real totals may be a little more.", count(errors, "item", "items"))));
            }
        });
    }

    /// The kinds of file in the folder: a bar and its legend. Clicking a kind lists only its
    /// files under Largest items, and picks it out on the bar; clicking it again shows all.
    fn overview_types(&mut self, ui: &mut egui::Ui, s: &Stats) {
        let pal = style::pal(ui);
        let total: u64 = s.kinds.iter().map(|k| k.bytes).sum();
        let picked = self.overview.kind;
        let w = ui.available_width();
        let (bar, resp) = ui.allocate_exact_size(vec2(w, 12.0), Sense::click());
        let mut hover = None;
        let mut x = bar.left();
        let p = ui.painter().with_clip_rect(bar);
        p.rect_filled(bar, 4.0, pal.weak.gamma_multiply(0.12));
        for k in &s.kinds {
            let share = if total > 0 { k.bytes as f32 / total as f32 } else { 0.0 };
            let seg = Rect::from_min_max(pos2(x, bar.top()), pos2((x + w * share).min(bar.right()), bar.bottom()));
            x = seg.right();
            if seg.width() < 0.5 {
                continue;
            }
            let dim = picked.is_some_and(|c| c != k.cat);
            p.rect_filled(seg.shrink2(vec2(0.5, 0.0)), 2.0, if dim { kind_colour(k.cat).gamma_multiply(0.25) } else { kind_colour(k.cat) });
            if resp.hover_pos().is_some_and(|h| seg.x_range().contains(h.x)) {
                hover = Some(*k);
            }
        }
        if let Some(k) = hover {
            let share = if total > 0 { k.bytes as f64 * 100.0 / total as f64 } else { 0.0 };
            let resp = resp.on_hover_text(format!("{}: {} ({}), {}", kind_name(k.cat), crate::scan::human(k.bytes), percent(share), count(k.files, "file", "files")));
            if resp.clicked() {
                self.overview.kind = if picked == Some(k.cat) { None } else { Some(k.cat) };
                self.overview.shown = SHOWN;
            }
        }
        ui.add_space(4.0);
        let mut clicked = None;
        for k in &s.kinds {
            let (r, resp) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::click());
            let on = picked == Some(k.cat);
            let dim = picked.is_some() && !on;
            if on {
                ui.painter().rect_filled(r, 3.0, kit::tokens(ui).accent_soft);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, 3.0, pal.hover);
            }
            let ink = if dim { pal.weak } else { pal.strong };
            let sw = Rect::from_center_size(pos2(r.left() + 9.0, r.center().y), vec2(9.0, 9.0));
            ui.painter().rect_filled(sw, 2.0, if dim { kind_colour(k.cat).gamma_multiply(0.35) } else { kind_colour(k.cat) });
            let share = if total > 0 { k.bytes as f64 * 100.0 / total as f64 } else { 0.0 };
            let small = FontId::proportional(11.5);
            ui.painter().text(pos2(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER, percent(share), small.clone(), pal.weak);
            let size_g = ui.painter().layout_no_wrap(crate::scan::human(k.bytes), small.clone(), ink);
            let sx = r.right() - 44.0;
            ui.painter().galley(pos2(sx - size_g.size().x, r.center().y - size_g.size().y / 2.0), size_g, ink);
            let name_r = Rect::from_min_max(pos2(sw.right() + 7.0, r.top()), pos2(sx - 70.0, r.bottom()));
            let p = ui.painter().with_clip_rect(name_r);
            let g = p.layout_no_wrap(kind_name(k.cat).to_string(), FontId::proportional(12.0), ink);
            let gw = g.size().x;
            p.galley(pos2(name_r.left(), r.center().y - g.size().y / 2.0), g, ink);
            p.text(pos2(name_r.left() + gw + 6.0, r.center().y), Align2::LEFT_CENTER, count(k.files, "file", "files"), small, pal.weak);
            let tip = if on { "Show the largest items of every kind again".to_string() } else { format!("List only {} under Largest items ({})", kind_name(k.cat).to_lowercase(), k.cat.tooltip()) };
            if resp.on_hover_text(tip).clicked() {
                clicked = Some(k.cat);
            }
        }
        if let Some(c) = clicked {
            self.overview.kind = if picked == Some(c) { None } else { Some(c) };
            self.overview.shown = SHOWN;
        }
    }

    /// The largest files and folders, five at first. Click to select a file (going to its
    /// folder) or go into a folder; right-click for the usual menu.
    fn overview_largest(&mut self, ui: &mut egui::Ui, dir: &Path, s: &Stats) {
        let pal = style::pal(ui);
        let kind = self.overview.kind;
        let mut which = self.files.prefs.overview.largest;
        if kind.is_none() {
            ui.horizontal(|ui| {
                kit::segmented(ui, &mut which, &[(Largest::Both, "Both"), (Largest::Files, "Files"), (Largest::Folders, "Folders")], false);
            });
            self.files.prefs.overview.largest = which;
        } else if let Some(c) = kind {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let sw = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover()).0;
                ui.painter().rect_filled(sw, 2.0, kind_colour(c));
                ui.label(egui::RichText::new(format!("Only {}", kind_name(c).to_lowercase())).size(12.0));
                if kit::icon_button(ui, Icon::Close, "Show every kind again").clicked() {
                    self.overview.kind = None;
                    self.overview.shown = SHOWN;
                }
            });
        }
        let empty = Vec::new();
        let list: Vec<&Item> = match (kind, which) {
            (Some(c), _) => s.by_kind.iter().find(|(k, _)| *k == c).map_or(&empty, |(_, v)| v).iter().collect(),
            (None, Largest::Files) => s.files_top.iter().collect(),
            (None, Largest::Folders) => s.dirs_top.iter().collect(),
            (None, Largest::Both) => {
                let mut v: Vec<&Item> = s.files_top.iter().chain(&s.dirs_top).collect();
                v.sort_by_key(|i| std::cmp::Reverse(i.bytes));
                v.truncate(TOP);
                v
            }
        };
        if list.is_empty() {
            ui.weak(if which == Largest::Folders { "No folders inside." } else { "No files inside." });
            return;
        }
        let shown = self.overview.shown.max(SHOWN).min(list.len());
        let mut act = None;
        let w = ui.available_width();
        for it in &list[..shown] {
            let (r, resp) = ui.allocate_exact_size(vec2(w, ROW_H + 2.0), Sense::click());
            let p = ui.painter().with_clip_rect(r);
            if resp.hovered() {
                p.rect_filled(r, 3.0, pal.hover);
            }
            let name = it.rel.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let ext = crate::scan::ext_of(&name).to_string();
            let tint = if it.is_dir { Color32::GRAY } else { self.colors.get(ext.as_str()).copied().unwrap_or(Color32::GRAY) };
            let ir = Rect::from_center_size(pos2(r.left() + 10.0, r.center().y), vec2(14.0, 14.0));
            self.icons.paint_on(&p, ir, it.is_dir, &ext, tint);
            let small = FontId::proportional(11.5);
            let size_g = p.layout_no_wrap(crate::scan::human(it.bytes), small.clone(), pal.weak);
            let sx = r.right() - 4.0 - size_g.size().x;
            p.galley(pos2(sx, r.center().y - size_g.size().y / 2.0), size_g, pal.weak);
            let name_r = Rect::from_min_max(pos2(ir.right() + 5.0, r.top()), pos2(sx - 8.0, r.bottom()));
            let np = p.with_clip_rect(name_r);
            let g = np.layout_no_wrap(name.clone(), FontId::proportional(12.0), if resp.hovered() { pal.strong } else { pal.text });
            let gw = g.size().x;
            np.galley(pos2(name_r.left(), r.center().y - g.size().y / 2.0), g, pal.text);
            if let Some(parent) = it.rel.parent().filter(|p| !p.as_os_str().is_empty()) {
                np.text(pos2(name_r.left() + gw + 6.0, r.center().y), Align2::LEFT_CENTER, format!("in {}", parent.display()), small, pal.weak);
            }
            let path = dir.join(&it.rel);
            let resp = resp.on_hover_ui(|ui| {
                ui.label(egui::RichText::new(&name).strong());
                ui.weak(it.rel.display().to_string());
                ui.label(format!("{} ({})", crate::scan::human(it.bytes), self.metric.label()));
                if !it.is_dir {
                    ui.weak(format!("Kind: {}", kind_name(it.cat)));
                }
                ui.weak(if it.is_dir { "Click to go there. Right-click for more." } else { "Click to select it in the list. Right-click for more." });
            });
            resp.context_menu(|ui| self.tile_menu(ui, &path, it.is_dir));
            if resp.clicked() {
                act = Some((*it).clone());
            }
        }
        ui.horizontal(|ui| {
            if shown < list.len() && ui.link(egui::RichText::new("Show more").size(11.5)).clicked() {
                self.overview.shown = shown + 10;
            }
            if shown > SHOWN && ui.link(egui::RichText::new("Show fewer").size(11.5)).clicked() {
                self.overview.shown = SHOWN;
            }
        });
        if let Some(it) = act {
            self.overview_open(dir, &it);
        }
    }

    /// Go to a folder from the overview, or select a file (in its folder).
    fn overview_open(&mut self, dir: &Path, it: &Item) {
        let path = dir.join(&it.rel);
        if it.is_dir {
            self.files.go(Location::Dir(path));
        } else if let (Some(d), Some(n)) = (path.parent(), path.file_name()) {
            self.files.reveal(d.to_path_buf(), vec![n.to_string_lossy().into()]);
        }
    }

    /// Ways to look further: the map, duplicates, the other pane, Ask AI.
    fn overview_shortcuts(&mut self, ui: &mut egui::Ui, dir: &Path, in_analysis: bool) {
        let local = !crate::fsys::remote::is_remote(dir) && !crate::fsys::archive::inside(dir);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let analyse = |app: &mut Self| {
                if !in_analysis {
                    app.analyse(dir.to_path_buf());
                }
                app.set_workspace(files::Workspace::Analysis);
            };
            if kit::button(ui, K::Secondary, Some(Icon::Treemap), "Open in Storage Analysis").on_hover_text("See this folder as a map").clicked() {
                analyse(self);
            }
            if local && kit::button(ui, K::Secondary, Some(Icon::Copy), "Find Duplicates").on_hover_text("Look for copies of the same file in this folder, in Storage Analysis").clicked() {
                analyse(self);
                self.side_tab = SideTab::Duplicates;
            }
            let two = self.files.panes.len() > 1;
            let r = ui.add_enabled_ui(two, |ui| kit::button(ui, K::Secondary, Some(Icon::Columns), "Compare Folders")).inner;
            if r.on_hover_text("Compare this folder with the other pane's").on_disabled_hover_text("Open a second pane (Ctrl+\\) on the folder to compare with").clicked() {
                self.start_compare();
            }
            if self.ask_in_files() && local && kit::button(ui, K::Secondary, Some(Icon::Ai), "Ask AI").on_hover_text("Ask a model running on this computer about this folder").clicked() {
                self.open_files_ask(Some(dir.to_path_buf()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> crate::scan::Node {
        crate::scan::Node { name: name.into(), size, logical: size, alloc: size, files: 1, modified: 0, is_dir: false, flags: 0, children: Vec::new() }
    }

    fn dir(name: &str, children: Vec<crate::scan::Node>) -> crate::scan::Node {
        let (size, files) = children.iter().fold((0, 0), |(s, f), c| (s + c.size, f + c.files));
        crate::scan::Node { name: name.into(), size, logical: size, alloc: size, files, modified: 0, is_dir: true, flags: 0, children }
    }

    #[test]
    fn overview_counts_kinds_and_largest_items() {
        let mut big = vec![file("a.jpg", 500), file("b.pdf", 300)];
        big.extend((0..300).map(|i| file(&format!("n{i}.txt"), i)));
        let root = dir("Downloads", vec![dir("Photos", vec![file("c.jpg", 900), dir("Old", vec![file("d.png", 50)])]), dir("Stuff", big), file("e.zip", 700)]);
        let s = stats(&root, crate::scan::Metric::Logical);
        assert_eq!(s.dirs, 3);
        assert_eq!(s.files, root.files);
        assert_eq!(s.files_top.len(), TOP);
        assert_eq!(s.files_top[0].rel, PathBuf::from("Photos/c.jpg"));
        assert_eq!(s.files_top[1].rel, PathBuf::from("e.zip"));
        let images = s.kinds.iter().find(|k| k.cat == Category::Images).unwrap();
        assert_eq!((images.bytes, images.files), (1450, 3));
        let docs = &s.by_kind.iter().find(|(c, _)| *c == Category::Documents).unwrap().1;
        assert_eq!(docs[0].rel, PathBuf::from("Stuff/b.pdf"));
        assert_eq!(docs[1].rel, PathBuf::from("Stuff/n299.txt"));
        assert_eq!(s.dirs_top.iter().map(|d| d.rel.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["Stuff", "Photos"]);
        assert_eq!(s.kinds[0].cat, Category::Documents);
    }
}
