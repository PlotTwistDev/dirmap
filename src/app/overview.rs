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
use std::collections::HashMap;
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
    Cleanup = 16,
    Ages = 32,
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
    /// Files by when they last changed ([`AGES`]).
    pub ages: Vec<Group>,
    /// What might be worth a look, by [`Rule`] (only those found).
    pub clean: Vec<(Rule, Group)>,
}

/// Some of the files below: how many, how much, and the largest of them.
#[derive(Debug, Default)]
pub(super) struct Group {
    pub bytes: u64,
    pub files: u64,
    pub top: Vec<Item>,
}

/// When files last changed: up to so many days ago, and how that's said.
pub(super) const AGES: [(i64, &str); 5] = [(31, "In the last month"), (183, "1 to 6 months ago"), (365, "6 to 12 months ago"), (3 * 365, "1 to 3 years ago"), (i64::MAX, "Over 3 years ago")];

/// Files over this size that haven't changed for a year are worth a look.
const LARGE: u64 = 100 << 20;

/// Something worth a look when tidying up. Only ever lists files: nothing is moved or deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Rule {
    /// Downloads that never finished, and temporary files.
    Unfinished,
    /// Installers and setup files, usually not needed once installed.
    Installers,
    /// "name (1).ext", "name copy.ext"… beside a file of the same name and size.
    Copies,
    /// An archive beside a folder of the same name: probably unpacked already.
    Unpacked,
    /// Large files that haven't changed in over a year.
    OldLarge,
    /// Folders with nothing in them.
    Empty,
}

impl Rule {
    const ALL: [Rule; 6] = [Rule::Unfinished, Rule::Installers, Rule::Copies, Rule::Unpacked, Rule::OldLarge, Rule::Empty];

    fn title(self) -> &'static str {
        match self {
            Rule::Unfinished => "Unfinished downloads",
            Rule::Installers => "Installers",
            Rule::Copies => "Likely copies",
            Rule::Unpacked => "Unpacked archives",
            Rule::OldLarge => "Large and unchanged for a year",
            Rule::Empty => "Empty folders",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Rule::Unfinished => "Files a browser or download tool left unfinished (.crdownload, .part, .download…) and temporary files (.tmp). Usually safe to remove once nothing is downloading.",
            Rule::Installers => "Disk images, packages and setup programs (.dmg, .pkg, .msi, setup .exe, .deb, .AppImage…). Often not needed once the app is installed.",
            Rule::Copies => "Files named like \"report (1).pdf\" or \"photo copy.jpg\" next to a file of the same name and the same size. Probably the same file downloaded or copied twice; Filescape doesn't read the contents to be sure.",
            Rule::Unpacked => "Archives (.zip, .tar.gz, .7z…) next to a folder with the same name, so their contents are probably there already.",
            Rule::OldLarge => "Files over 100 MB that haven't changed in more than a year.",
            Rule::Empty => "Folders with nothing in them at all.",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Rule::Unfinished => Icon::Clock,
            Rule::Installers => Icon::Unpack,
            Rule::Copies => Icon::Copy,
            Rule::Unpacked => Icon::Unpack,
            Rule::OldLarge => Icon::Ruler,
            Rule::Empty => Icon::Folder,
        }
    }
}

/// A download that never finished, or a temporary file.
fn unfinished(ext: &str) -> bool {
    matches!(ext, "crdownload" | "part" | "partial" | "download" | "opdownload" | "tmp" | "temp" | "aria2" | "!ut" | "!qb")
}

/// An installer or setup file (lowercase name and extension).
fn installer(lower: &str, ext: &str) -> bool {
    matches!(ext, "dmg" | "pkg" | "mpkg" | "xip" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "appimage" | "deb" | "rpm" | "flatpakref" | "apk")
        || (ext == "exe" && (lower.contains("setup") || lower.contains("install")))
}

/// The name of the original of a copy: "report (1).pdf", "report copy.pdf", "report copy 2.pdf"
/// and "report - Copy.pdf" give "report.pdf".
fn copy_of(name: &str) -> Option<String> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let base = if let Some(open) = stem.strip_suffix(')').and_then(|s| s.rfind(" (").map(|i| (i, s))) {
        let (i, s) = open;
        let n = &s[i + 2..];
        (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| &s[..i])?
    } else {
        let s = stem.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        s.strip_suffix(" - Copy").or_else(|| s.strip_suffix(" copy")).or_else(|| s.strip_suffix(" Copy"))?
    };
    let base = base.strip_suffix(" - Copy").unwrap_or(base);
    (!base.is_empty()).then(|| format!("{base}{ext}"))
}

/// The folder an archive would unpack to: "photos.zip" and "photos.tar.gz" give "photos".
fn archive_stem(lower: &str, name: &str) -> Option<String> {
    const EXTS: [&str; 10] = [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".zip", ".7z", ".rar", ".tar", ".xip"];
    let e = EXTS.iter().find(|e| lower.ends_with(*e))?;
    let stem = &name[..name.len() - e.len()];
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Which of [`AGES`] a file changed at `modified` falls in.
fn age_of(now: i64, modified: i64) -> Option<usize> {
    if modified <= 0 {
        return None;
    }
    let days = (now - modified).max(0) / 86_400;
    AGES.iter().position(|(d, _)| days < *d)
}

/// A [`Group`] being counted.
#[derive(Default)]
struct GroupAcc {
    bytes: u64,
    files: u64,
    top: Top,
}

impl GroupAcc {
    fn add(&mut self, b: u64, item: impl FnOnce() -> Item) {
        self.bytes += b;
        self.files += 1;
        // Empty folders (no size) are kept until the list is full.
        if (b == 0 && self.top.items.len() < TOP) || (b > 0 && self.top.wants(b)) {
            self.top.push(item());
        }
    }

    fn done(self) -> Group {
        Group { bytes: self.bytes, files: self.files, top: self.top.done() }
    }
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
pub(super) fn stats(n: &crate::scan::Node, m: crate::scan::Metric, now: i64) -> Stats {
    let mut s = Stats { logical: n.logical, alloc: n.alloc, files: n.files, ..Default::default() };
    let mut kinds = [(0u64, 0u64); Category::ALL.len()];
    let mut all = Top::default();
    let mut by_kind: Vec<Top> = (0..Category::ALL.len()).map(|_| Top::default()).collect();
    let mut ages: Vec<GroupAcc> = AGES.iter().map(|_| GroupAcc::default()).collect();
    let mut clean: Vec<GroupAcc> = Rule::ALL.iter().map(|_| GroupAcc::default()).collect();
    let mut stack: Vec<(&crate::scan::Node, Arc<PathBuf>, bool)> = vec![(n, Arc::new(PathBuf::new()), false)];
    while let Some((d, rel, in_app)) = stack.pop() {
        // The folder's items by name, made when a copy or an archive needs a look beside it.
        let mut names: Option<HashMap<&str, &crate::scan::Node>> = None;
        for c in &d.children {
            let item = |bytes: u64, cat: Category| Item { rel: rel.join(&*c.name), bytes, is_dir: c.is_dir, cat };
            if c.is_dir {
                s.dirs += 1;
                if c.children.is_empty() && !in_app {
                    clean[Rule::Empty as usize].add(0, || item(0, Category::Other));
                }
                stack.push((c, Arc::new(rel.join(&*c.name)), in_app || is_app(&c.name)));
                continue;
            }
            let b = c.size_by(m);
            let cat = crate::categories::of_in(&c.name, in_app);
            if let Some(a) = age_of(now, c.modified) {
                ages[a].add(b, || item(b, cat));
                if a >= 3 && c.logical >= LARGE {
                    clean[Rule::OldLarge as usize].add(b, || item(b, cat));
                }
            }
            if !in_app {
                let lower = c.name.to_lowercase();
                let ext = crate::scan::ext_of(&lower);
                if unfinished(ext) {
                    clean[Rule::Unfinished as usize].add(b, || item(b, cat));
                }
                if installer(&lower, ext) {
                    clean[Rule::Installers as usize].add(b, || item(b, cat));
                }
                let mut beside = |name: &str| names.get_or_insert_with(|| d.children.iter().map(|k| (&*k.name, k)).collect::<HashMap<_, _>>()).get(name).copied();
                if copy_of(&c.name).and_then(|o| beside(&o)).is_some_and(|o| !o.is_dir && o.logical == c.logical) {
                    clean[Rule::Copies as usize].add(b, || item(b, cat));
                }
                if archive_stem(&lower, &c.name).and_then(|st| beside(&st)).is_some_and(|o| o.is_dir) {
                    clean[Rule::Unpacked as usize].add(b, || item(b, cat));
                }
            }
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
    s.ages = ages.into_iter().map(GroupAcc::done).collect();
    s.clean = Rule::ALL.iter().zip(clean).map(|(&r, g)| (r, g.done())).filter(|(_, g)| g.files > 0).collect();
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
    /// A cleanup suggestion or age opened to list its files, and how many are shown.
    review: Option<Review>,
    review_shown: usize,
    /// The folder the choices above were made in.
    dir: PathBuf,
}

type Key = (PathBuf, usize, crate::scan::Metric);

/// A group of files opened in the overview to look through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Review {
    Clean(Rule),
    Age(usize),
}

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
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                *out.lock().unwrap() = Some(stats(n, m, now));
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

/// Newer files are brighter.
fn age_colour(i: usize) -> Color32 {
    [Color32::from_rgb(70, 170, 255), Color32::from_rgb(90, 150, 220), Color32::from_rgb(110, 130, 185), Color32::from_rgb(125, 120, 150), Color32::from_rgb(130, 115, 120)][i.min(4)]
}

/// A row that opens a group of files: icon, title, and how many on the right.
fn review_row(ui: &mut egui::Ui, icon: Icon, title: &str, what: &str, on: bool) -> egui::Response {
    let pal = style::pal(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H + 2.0), Sense::click());
    if on {
        ui.painter().rect_filled(r, 3.0, kit::tokens(ui).accent_soft);
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 3.0, pal.hover);
    }
    crate::kit::icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 10.0, r.center().y), vec2(13.0, 13.0)), icon, pal.weak);
    let small = FontId::proportional(11.5);
    let g = ui.painter().layout_no_wrap(what.to_string(), small, pal.weak);
    let wx = r.right() - 4.0 - g.size().x;
    ui.painter().galley(pos2(wx, r.center().y - g.size().y / 2.0), g, pal.weak);
    let tr = Rect::from_min_max(pos2(r.left() + 22.0, r.top()), pos2(wx - 6.0, r.bottom()));
    ui.painter().with_clip_rect(tr).text(pos2(tr.left(), r.center().y), Align2::LEFT_CENTER, title, FontId::proportional(12.0), pal.strong);
    resp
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
            self.overview.review = None;
        }
        let top = self.tree_read(&ctx, dir);
        let (in_analysis, slow, sizable) = self.tree_sizes(&ctx, dir);
        let below = self.scanned_below(dir);
        let stats = below.as_ref().and_then(|(root, base, ..)| self.overview.stats(&ctx, root, base, dir, self.metric));
        let w = ui.available_width();
        egui::ScrollArea::vertical().id_salt(("folder-overview", dir)).auto_shrink([false, true]).max_height(tall).show(ui, |ui| {
            ui.set_width(w - 10.0);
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
                if !s.clean.is_empty() {
                    ui.add_space(4.0);
                    if heading(ui, "Worth a look", open(Sect::Cleanup)) {
                        fold |= Sect::Cleanup as u8;
                    }
                    if open(Sect::Cleanup) {
                        self.overview_cleanup(ui, dir, s);
                    }
                }
                if s.ages.iter().any(|g| g.files > 0) {
                    ui.add_space(4.0);
                    if heading(ui, "Last changed", open(Sect::Ages)) {
                        fold |= Sect::Ages as u8;
                    }
                    if open(Sect::Ages) {
                        self.overview_ages(ui, dir, s);
                    }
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
        if let Some(n) = self.overview_items(ui, dir, &list, self.overview.shown) {
            self.overview.shown = n;
        }
    }

    /// A list of items, `shown` of them, with Show more and Show fewer under it. Click to go to
    /// a folder or select a file; right-click for the usual menu. Returns a new count to show.
    fn overview_items(&mut self, ui: &mut egui::Ui, dir: &Path, list: &[&Item], shown: usize) -> Option<usize> {
        let pal = style::pal(ui);
        let shown = shown.max(SHOWN).min(list.len());
        let mut act = None;
        let mut more = None;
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
            let size_g = p.layout_no_wrap(if it.is_dir && it.bytes == 0 { "empty".into() } else { crate::scan::human(it.bytes) }, small.clone(), pal.weak);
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
                more = Some(shown + 10);
            }
            if shown > SHOWN && ui.link(egui::RichText::new("Show fewer").size(11.5)).clicked() {
                more = Some(SHOWN);
            }
        });
        if let Some(it) = act {
            self.overview_open(dir, &it);
        }
        more
    }

    /// Suggestions for tidying up: each one lists its files when clicked. Nothing is moved or
    /// deleted from here; that's left to the usual commands, one file at a time or selected.
    fn overview_cleanup(&mut self, ui: &mut egui::Ui, dir: &Path, s: &Stats) {
        let pal = style::pal(ui);
        ui.label(egui::RichText::new("Files that are often no longer needed. Click one to list them; nothing is deleted from here.").size(11.5).color(pal.weak));
        ui.add_space(2.0);
        for (rule, g) in &s.clean {
            let on = self.overview.review == Some(Review::Clean(*rule));
            let what = if *rule == Rule::Empty { count(g.files, "folder", "folders") } else { format!("{} · {}", count(g.files, "file", "files"), crate::scan::human(g.bytes)) };
            let resp = review_row(ui, rule.icon(), rule.title(), &what, on);
            if resp.on_hover_text(rule.about()).clicked() {
                self.overview_review(Review::Clean(*rule), on);
            }
            if on {
                self.overview_review_list(ui, dir, &g.top, g.files);
            }
        }
    }

    /// Files by when they last changed: a bar and a row per age, each listing its files when
    /// clicked.
    fn overview_ages(&mut self, ui: &mut egui::Ui, dir: &Path, s: &Stats) {
        let pal = style::pal(ui);
        let total: u64 = s.ages.iter().map(|g| g.bytes).sum::<u64>().max(1);
        let colour = |i: usize| age_colour(i);
        let w = ui.available_width();
        let (bar, _) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
        ui.painter().rect_filled(bar, 3.0, pal.weak.gamma_multiply(0.12));
        let mut x = bar.left();
        for (i, g) in s.ages.iter().enumerate() {
            let seg = Rect::from_min_max(pos2(x, bar.top()), pos2((x + w * g.bytes as f32 / total as f32).min(bar.right()), bar.bottom()));
            x = seg.right();
            if seg.width() >= 0.5 {
                ui.painter().rect_filled(seg.shrink2(vec2(0.5, 0.0)), 2.0, colour(i));
            }
        }
        ui.add_space(4.0);
        for (i, g) in s.ages.iter().enumerate().filter(|(_, g)| g.files > 0) {
            let on = self.overview.review == Some(Review::Age(i));
            let what = format!("{} · {} · {}", count(g.files, "file", "files"), crate::scan::human(g.bytes), percent(g.bytes as f64 * 100.0 / total as f64));
            let (r, resp) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::click());
            if on {
                ui.painter().rect_filled(r, 3.0, kit::tokens(ui).accent_soft);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, 3.0, pal.hover);
            }
            ui.painter().rect_filled(Rect::from_center_size(pos2(r.left() + 9.0, r.center().y), vec2(9.0, 9.0)), 2.0, colour(i));
            let small = FontId::proportional(11.5);
            ui.painter().text(pos2(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER, &what, small, pal.weak);
            ui.painter().with_clip_rect(r).text(pos2(r.left() + 20.0, r.center().y), Align2::LEFT_CENTER, AGES[i].1, FontId::proportional(12.0), pal.strong);
            if resp.on_hover_text("When the files were last changed. Click to list the largest of them.").clicked() {
                self.overview_review(Review::Age(i), on);
            }
            if on {
                self.overview_review_list(ui, dir, &g.top, g.files);
            }
        }
    }

    /// Open a group to look through, or close it when it was open.
    fn overview_review(&mut self, r: Review, was_on: bool) {
        self.overview.review = (!was_on).then_some(r);
        self.overview.review_shown = SHOWN;
    }

    /// The files of an opened group, indented under its row.
    fn overview_review_list(&mut self, ui: &mut egui::Ui, dir: &Path, top: &[Item], all: u64) {
        let list: Vec<&Item> = top.iter().collect();
        ui.indent("overview-review", |ui| {
            if let Some(n) = self.overview_items(ui, dir, &list, self.overview.review_shown) {
                self.overview.review_shown = n;
            }
            if all > top.len() as u64 {
                ui.label(egui::RichText::new(format!("The {} largest of {} are listed.", top.len(), group(all))).size(11.0).color(style::pal(ui).weak));
            }
        });
        ui.add_space(2.0);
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
        crate::scan::Node { name: name.into(), size, logical: size, alloc: size, files: 1, modified: 0, is_dir: false, flags: 0, linked: false, children: Vec::new() }
    }

    fn dir(name: &str, children: Vec<crate::scan::Node>) -> crate::scan::Node {
        let (size, files) = children.iter().fold((0, 0), |(s, f), c| (s + c.size, f + c.files));
        crate::scan::Node { name: name.into(), size, logical: size, alloc: size, files, modified: 0, is_dir: true, flags: 0, linked: false, children }
    }

    #[test]
    fn overview_counts_kinds_and_largest_items() {
        let mut big = vec![file("a.jpg", 500), file("b.pdf", 300)];
        big.extend((0..300).map(|i| file(&format!("n{i}.txt"), i)));
        let root = dir("Downloads", vec![dir("Photos", vec![file("c.jpg", 900), dir("Old", vec![file("d.png", 50)])]), dir("Stuff", big), file("e.zip", 700)]);
        let s = stats(&root, crate::scan::Metric::Logical, 0);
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

    #[test]
    fn names_copies_and_unpacked_archives() {
        assert_eq!(copy_of("report (1).pdf").as_deref(), Some("report.pdf"));
        assert_eq!(copy_of("report copy.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(copy_of("report copy 2.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(copy_of("report - Copy.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(copy_of("report - Copy (2).pdf").as_deref(), Some("report.pdf"));
        assert_eq!(copy_of("Makefile (3)").as_deref(), Some("Makefile"));
        assert_eq!(copy_of("track 12.flac"), None);
        assert_eq!(copy_of("report (draft).pdf"), None);
        assert_eq!(copy_of("(1).pdf"), None);
        assert_eq!(archive_stem("photos.tar.gz", "Photos.tar.gz").as_deref(), Some("Photos"));
        assert_eq!(archive_stem("a.zip", "a.zip").as_deref(), Some("a"));
        assert_eq!(archive_stem("a.pdf", "a.pdf"), None);
        assert!(installer("blender.dmg", "dmg") && installer("zoomsetup.exe", "exe") && !installer("game.exe", "exe"));
    }

    #[test]
    fn suggests_what_is_worth_a_look() {
        let now = 2_000_000_000;
        let day = 86_400;
        let mut old = file("old-backup.bin", 200 << 20);
        old.modified = now - 800 * day;
        let mut fresh = file("new.bin", 300 << 20);
        fresh.modified = now - 2 * day;
        let root = dir(
            "Downloads",
            vec![
                file("report.pdf", 10),
                file("report (1).pdf", 10),
                file("notes (1).txt", 5),
                file("notes.txt", 6),
                file("photos.zip", 40),
                dir("photos", vec![file("a.jpg", 20)]),
                file("movie.mp4.crdownload", 70),
                file("Blender.dmg", 90),
                dir("Nothing", vec![]),
                old,
                fresh,
            ],
        );
        let s = stats(&root, crate::scan::Metric::Logical, now);
        let rule = |r: Rule| s.clean.iter().find(|(k, _)| *k == r).map(|(_, g)| (g.files, g.top.iter().map(|i| i.rel.to_string_lossy().into_owned()).collect::<Vec<_>>()));
        assert_eq!(rule(Rule::Copies), Some((1, vec!["report (1).pdf".to_string()])));
        assert_eq!(rule(Rule::Unpacked), Some((1, vec!["photos.zip".to_string()])));
        assert_eq!(rule(Rule::Unfinished), Some((1, vec!["movie.mp4.crdownload".to_string()])));
        assert_eq!(rule(Rule::Installers), Some((1, vec!["Blender.dmg".to_string()])));
        assert_eq!(rule(Rule::Empty), Some((1, vec!["Nothing".to_string()])));
        assert_eq!(rule(Rule::OldLarge), Some((1, vec!["old-backup.bin".to_string()])));
        assert_eq!(s.ages[0].files, 1);
        assert_eq!(s.ages[4].files, 0);
        assert_eq!(s.ages[3].files, 1);
    }
}
