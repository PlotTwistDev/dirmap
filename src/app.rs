//! The desktop GUI: directory tree, extension list and treemap.

use crate::fsys::PathShow;
use crate::categories::{self, Category};
use crate::drives::{self, Drive};
use crate::dupes;
use crate::elevate::{self, AdminMode};
use crate::help::{self, topics};
use crate::camera::{self, Feel};
use crate::icons::Icons;
use crate::mapview::{self, Look, MapView, Paint};
use crate::scan::{self, ExtStat, LiveDir, Metric, Node, Options, Progress};
use crate::settings::{self, Settings, TileStyle};
use crate::snapshot::{self, Change, DiffNode, Snapshot};
use crate::sunburst;
use crate::tilegpu::Backend;
use crate::treemap::{self, Cushion};
#[cfg(test)]
use crate::treemap::Tile;
use custom::{CustomUi, FilterJob, SeqState, Shown};
mod menus;
#[cfg(test)]
mod review_harness;

use eframe::egui::{
    self, ecolor::Hsva, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Stroke,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

mod custom;
mod browser;
mod files;
mod dock;
mod dnd;
mod drag;
mod favs;
mod fileops;
mod addr;
mod batchren;
mod compare;
mod marksui;
mod openwith;
mod netui;
mod ejectui;
mod remoteui;
mod transfers;
mod siteimport;
mod preview;
mod plotview;
mod swiftpane;
mod splatopt;
mod splatcmp;
mod splattime;
mod seqplayer;
mod thumbs;
mod tilepreview;
mod tilepages;
mod tilemedia;
mod browse;
mod soundview;
mod dialogs;
mod views;
mod marquee;
mod summary;
mod cloud;
mod models;
mod ask;
mod askpane;
mod lab;
mod storage;
mod explain;
mod livescan;
mod rails;
mod viz;
mod appmap;
mod focusui;
mod ftree;
mod overview;
pub(crate) mod style;
use files::Workspace;

#[derive(PartialEq, Clone, Copy)]
enum SortBy {
    Name,
    Size,
    Files,
    Modified,
}

struct Job {
    root: PathBuf,
    progress: Arc<Progress>,
    live: Arc<LiveDir>,
    rx: mpsc::Receiver<(Node, Vec<ExtStat>)>,
    started: Instant,
    /// Used space on the drive when scanning a whole drive, to estimate percent complete.
    expected: Option<u64>,
    /// The size the scan sorts its result by (the metric chosen when it started).
    metric: Metric,
    /// Refreshing a folder inside the current analysis: swap the result into the tree instead
    /// of replacing it.
    merge: bool,
    /// The settings the scan's rules come from, recorded with its result (see [`job_rules`]).
    with: Settings,
    /// The watch begun before the walk, to keep the result up to date once it's on screen
    /// (F-059). Dropping the job stops it.
    watch: Option<livescan::LiveScan>,
}

/// Which files the maps show; everything else is blanked out. Doesn't need a rescan.
#[derive(Clone, PartialEq, Default, Hash)]
struct ViewFilter {
    /// Only files at least this many bytes (0 = off).
    larger: u64,
    /// Only files smaller than this many bytes (0 = off).
    smaller: u64,
    /// Bitmask of `Category::bit()`; 0 = every kind.
    kinds: u16,
    /// The Custom pattern, compiled; None when the box is empty.
    custom: Option<Arc<crate::pattern::Filter>>,
    /// Bitmask of `scan::Stored::bit()`: where the data is (online only, downloaded…); 0 = all.
    stored: u8,
    /// Only files changed at or after this time (seconds since the epoch; 0 = off).
    newer: i64,
    /// Only files last changed before this time (0 = off).
    older: i64,
}

impl ViewFilter {
    fn active(&self) -> bool {
        self.larger > 0 || self.smaller > 0 || self.kinds != 0 || self.custom.is_some() || self.stored != 0 || self.newer != 0 || self.older != 0
    }

    /// Whether a file passes. Folders are judged by the files inside them.
    #[cfg(test)]
    fn matches(&self, n: &Node) -> bool {
        self.matches_in(n, false)
    }

    /// [`Self::matches`] for a file that may be inside an application, which then counts as
    /// the application's (the Applications kind) and not by its own name.
    fn matches_in(&self, n: &Node, in_app: bool) -> bool {
        let (name, size) = (&*n.name, n.size);
        (self.larger == 0 || size >= self.larger)
            && (self.smaller == 0 || size < self.smaller)
            && (self.kinds == 0 || self.kinds & categories::of_in(name, in_app).bit() != 0)
            && (self.stored == 0 || self.stored & scan::Stored::of(n.flags).bit() != 0)
            && (self.newer == 0 || n.modified >= self.newer)
            && (self.older == 0 || n.modified < self.older)
            && self.custom.as_ref().is_none_or(|f| f.matches(name))
    }
}

/// What the colors on the maps mean.
#[derive(Clone, Copy, PartialEq, Hash, Debug, serde::Serialize, serde::Deserialize)]
enum ColorMode {
    Type,
    Age,
    Change,
}

#[derive(Clone, Copy, PartialEq)]
enum MapKind {
    Treemap,
    Sunburst,
}

/// Tabs of the right-hand panel.
#[derive(Clone, Copy, PartialEq)]
enum SideTab {
    Types,
    Sizes,
    Changes,
    Duplicates,
    Sequences,
}

/// Size ranges for the histogram: (lower bound, upper bound or 0 for none, label).
const SIZE_BUCKETS: [(u64, u64, &str); 9] = [
    (0, 1 << 10, "under 1 KB"),
    (1 << 10, 10 << 10, "1 – 10 KB"),
    (10 << 10, 100 << 10, "10 – 100 KB"),
    (100 << 10, 1 << 20, "100 KB – 1 MB"),
    (1 << 20, 10 << 20, "1 – 10 MB"),
    (10 << 20, 100 << 20, "10 – 100 MB"),
    (100 << 20, 1 << 30, "100 MB – 1 GB"),
    (1 << 30, 10 << 30, "1 – 10 GB"),
    (10 << 30, 0, "over 10 GB"),
];

/// Age bands for "color by age": (age in days, color, label).
const AGE_STOPS: [(f32, [u8; 3], &str); 6] = [
    (0.0, [235, 64, 52], "today"),
    (7.0, [245, 145, 40], "week"),
    (30.0, [228, 205, 60], "month"),
    (365.0, [95, 185, 90], "year"),
    (3.0 * 365.0, [50, 150, 175], "3 years"),
    (10.0 * 365.0, [70, 80, 175], "10+ years"),
];

/// A duplicate search running in the background.
struct DupJob {
    progress: Arc<dupes::Progress>,
    rx: mpsc::Receiver<Vec<dupes::Group>>,
}

/// Cached sunburst layout for one zoom level and filter.
struct SunCache {
    zoom: Vec<u32>,
    segs: Vec<sunburst::Seg>,
}

/// One visible line of the finished directory tree.
struct Row {
    path: Box<[u32]>,
    depth: u16,
}

/// One visible line of the tree while a scan is still running.
enum LiveRow {
    Dir { dir: Arc<LiveDir>, depth: u16, parent_size: u64 },
    File { name: Box<str>, size: u64, modified: i64, depth: u16, parent_size: u64 },
    More { count: usize, depth: u16 },
}

/// What a tree line shows, independent of whether it comes from a live or finished scan.
struct LineView<'a> {
    depth: u16,
    is_dir: bool,
    open: bool,
    name: &'a str,
    size: u64,
    parent_size: u64,
    files: u64,
    modified: i64,
    busy: bool,
    color: Color32,
    /// Doesn't match the filter (Highlight mode): drawn faintly.
    dim: bool,
    /// Leave room at the end of the name for a cloud status icon.
    badge: bool,
    /// And for the info badge of a system file or folder.
    sys: bool,
}

const ROW_H: f32 = 20.0;
const INDENT: f32 = 16.0;

pub struct App {
    settings: Settings,
    /// Filescape licensing: which licence applies, and the start-only feature checks.
    pub(crate) licence: crate::licence::Licensing,
    dialog: settings::Dialog,
    icons: Icons,
    /// The preview panel's folder tree (see `ftree.rs`).
    ftree: ftree::FolderTree,
    /// The current folder's overview in the preview pane.
    overview: overview::Overview,
    /// The drag card and drop highlight (see `drag.rs`).
    drag: drag::Drag,
    /// `--all-fs` on the command line overrides the "stay on drive" setting for this run.
    force_all_fs: bool,
    applied_theme: Option<settings::Theme>,
    /// The interface size last given to egui (see `Settings::ui_scale`).
    applied_scale: Option<f32>,

    path_input: String,
    scanned_path: PathBuf,
    /// Filters in effect for the tree on screen, to tell when a rescan is needed.
    scanned_with: Option<Settings>,
    job: Option<Job>,
    /// Watches the analysis on screen for changes made after the scan (see `livescan`).
    live: Option<livescan::LiveScan>,
    live_open: HashSet<usize>,
    /// Last order shown for each live folder's subfolders, reused while the mouse is over the
    /// list so rows don't jump around as sizes change.
    live_order: HashMap<usize, Vec<Arc<LiveDir>>>,
    tree: Option<Arc<Node>>,
    scan_secs: f32,
    exts: Vec<ExtStat>,
    colors: HashMap<String, Color32>,
    /// The tile style `colors` were picked for (each style has its own palette).
    colors_style: TileStyle,
    /// Modern style: the folder name tags drawn last frame (on screen) and the folders they open
    /// (paths from the scan root), so clicking a tag zooms into its folder.
    map_tags: Vec<(Rect, Vec<u32>)>,
    selected: Option<Vec<u32>>,
    /// Lock Focus: the item the map keeps in view when it changes shape (path in the shown tree).
    focus_lock: Option<Vec<u32>>,
    reveal: bool,
    zoom: Vec<u32>,
    sort: SortBy,
    sort_desc: bool,
    highlight_ext: viz::Highlight,
    /// The treemap: camera, tiles and navigation.
    map: MapView,
    /// The map is drawn in the File Manager's dock: right-click opens the item menu instead of
    /// zooming out, and the keys only reach it while the pointer is over it.
    map_in_dock: bool,
    /// Previews on zoomed-in treemap tiles.
    tile_prev: tilepreview::TilePreviews,
    /// File and folder pickers waiting for an answer (see dialogs.rs).
    asking: Vec<dialogs::Asking>,
    /// The tile under the pointer last frame, as a path in the shown tree.
    map_hover: Option<Vec<u32>>,
    /// The analysis dock in the File Manager.
    dock: dock::Dock,
    /// When the analysis on screen was made (seconds since the Unix epoch).
    scanned_at: i64,
    /// Paint inputs the map was last given (`paint_key`).
    map_paint: Option<u64>,
    expanded: HashSet<Box<[u32]>>,
    rows: Option<Vec<Row>>,
    drives: Vec<Drive>,
    /// Drives being ejected, and the questions ejecting asks.
    eject: ejectui::EjectState,
    drives_rx: Option<mpsc::Receiver<(Vec<Drive>, Vec<PathBuf>, Vec<drives::Phone>)>>,
    /// Free space being read again for the local drives, and when that was last done.
    space_rx: Option<mpsc::Receiver<Vec<(PathBuf, u64, u64, Option<u64>)>>>,
    space_at: Instant,
    /// Phones and cameras plugged in, listed with the drives.
    phones: Vec<drives::Phone>,
    /// WSL distributions (Windows), shown under Linux in the File Manager's sidebar.
    wsl: Vec<PathBuf>,
    /// The window's handle on Windows (for the system's own right-click menu), else 0.
    hwnd: isize,
    show_drives: bool,
    filter: ViewFilter,
    /// (filter, matching files, matching bytes) for the filter summary.
    filter_stats: Option<(ViewFilter, u64, u64)>,
    /// Highlight mode: which folders hold matches, for the filter it was worked out for.
    hits: Option<(ViewFilter, Arc<crate::subset::Hits>)>,
    /// The Custom filter's input, history and presets.
    custom: CustomUi,
    /// The Storage Analysis toolbar and Filters panel.
    viz: viz::VizUi,
    /// In "Show matches only": the filtered tree the maps and folder list show instead of `tree`.
    /// Paths in `zoom`, `selected` and `expanded` are paths in this tree while it's set.
    shown: Option<Shown>,
    filter_job: Option<FilterJob>,
    seq: SeqState,
    models: models::ModelsState,
    ask: ask::AskState,
    /// Path and size of the treemap tile under the mouse, for the status bar.
    hover_status: Option<String>,
    wheel: f32,

    color_mode: ColorMode,
    map_kind: MapKind,
    /// The file manager at the top: tabs, layouts, history, selection and clipboard.
    browser: browser::Browser,
    /// The File Manager workspace: browsing the disk directly, without a scan.
    files: files::Files,
    /// Previous and next file, shared by every preview.
    browse: browse::Browse,
    /// The file stepped to on the map, to bring into view (Follow Selection).
    follow: tilemedia::Follow,
    side_tab: SideTab,
    /// Bumped whenever something that changes tile colors (other than the cache's own keys) changes.
    paint_gen: u32,
    /// Size histogram for (zoom, kinds): files and bytes per bucket.
    hist: Option<(Vec<u32>, u16, [(u64, u64); 9])>,
    sun: Option<SunCache>,
    /// The snapshot being compared against, its comparison with the current scan, and status text.
    snapshot: Option<Snapshot>,
    snap_rx: Option<mpsc::Receiver<Result<Snapshot, String>>>,
    diff: Option<Arc<(DiffNode, Vec<Change>)>>,
    snap_msg: Option<String>,
    dup_min: u64,
    dup_job: Option<DupJob>,
    dup_groups: Vec<dupes::Group>,
    /// Flattened duplicate list: (group, file index or None for the group's header line).
    dup_rows: Vec<(usize, Option<usize>)>,
    dup_set: Arc<HashSet<Vec<u32>>>,
    dupes_only: bool,
    /// A duplicate search has finished for the current scan.
    dup_done: bool,
    /// Files the duplicate search left out because they're only in the cloud: (files, bytes).
    dup_skipped: (u64, u64),
    /// The storage breakdown of the current tree, worked out once per tree: (tree pointer, tally).
    cloud_sum: Option<(usize, scan::CloudTally)>,
    /// Folders in the scan, counted once per tree (keyed by its address).
    folder_sum: Option<(usize, u64)>,
    /// Applications in the scan, counted once per tree: (tree pointer, how many, their size).
    app_sum: Option<(usize, u64, u64)>,
    /// Show the "run as administrator?" question (first start without admin rights).
    admin_prompt: bool,
    /// Set when a restart as administrator didn't happen, to say so.
    admin_declined: bool,
    /// The backup reminder was closed this session (it comes back next launch unless its
    /// "Don't show this again" box was ticked, which turns `Settings::backup_reminder` off).
    backup_reminder_closed: bool,
    /// Right-click menus: running file operation, their windows and the last result.
    ops: menus::Ops,
    /// Text to put on the clipboard this frame.
    ctx_copy: Option<String>,
    /// The Help Centre and About windows.
    help: help::Help,
    /// Where each part of the window was drawn last frame, with its help page, for F1.
    help_regions: Vec<(egui::Rect, &'static str)>,
    /// Folders and files in the analysis that couldn't be read, by path: a refresh of part of
    /// it replaces only that part's (F-060).
    unreadable: BTreeSet<PathBuf>,
    /// macOS: the analysis has unreadable items and Filescape lacks Full Disk Access.
    needs_full_disk_access: bool,
    /// The renderer in use, for About.
    renderer: &'static str,
    /// The size every view shows: on disk or logical. `tree` (and `shown`) are always sorted
    /// and totalled by it; see `set_metric`.
    metric: Metric,
    /// The size the Changes comparison was made by: `metric`, or Logical for an old snapshot
    /// that has no sizes on disk.
    diff_metric: Metric,
    /// "This would download files from the cloud": asked before doing it.
    cloud_ask: Option<cloud::CloudAsk>,
    /// The "What Is This?" window for a system file or folder.
    explaining: Option<explain::Explaining>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, path: Option<PathBuf>, force_all_fs: bool, compare: Option<PathBuf>) -> Self {
        style::install(&cc.egui_ctx);
        crate::cloud::warm(false); // find cloud folders off the UI thread
        let mut settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, "settings")).unwrap_or_default();
        settings.admin = elevate::load_mode();
        // DIRMAP_THEME=light|dark picks the theme for this run (screenshots of both themes).
        match std::env::var("DIRMAP_THEME").as_deref() {
            Ok("light") => settings.theme = settings::Theme::Light,
            Ok("dark") => settings.theme = settings::Theme::Dark,
            _ => {}
        }
        let admin_prompt = elevate::can_elevate() && !elevate::is_elevated() && settings.admin == AdminMode::Ask;
        let mut files_prefs: files::FilesPrefs = cc.storage.and_then(|s| eframe::get_value(s, "files")).unwrap_or_default();
        // Asked to scan something (a path, a snapshot to compare, a test tree): start in Storage
        // Analysis. Otherwise open where the user left off, the File Manager the first time.
        if path.is_some() || compare.is_some() || std::env::var("DIRMAP_SYNTHETIC").is_ok() {
            files_prefs.workspace = Workspace::Analysis;
        }
        let metric = settings.size_metric;
        let settings_page: settings::Tab = cc.storage.and_then(|s| eframe::get_value(s, "settings_page")).unwrap_or_default();
        let last_update_check: Option<i64> = cc.storage.and_then(|s| eframe::get_value(s, "last_update_check")).unwrap_or_default();
        let mut app = Self {
            settings,
            licence: crate::licence::Licensing::load(),
            dialog: Default::default(),
            icons: Icons::default(),
            ftree: Default::default(),
            overview: Default::default(),
            drag: Default::default(),
            force_all_fs,
            applied_theme: None,
            applied_scale: None,
            path_input: path
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .map(|p| p.shown())
                .unwrap_or_default(),
            scanned_path: PathBuf::new(),
            scanned_with: None,
            job: None,
            live: None,
            live_open: HashSet::new(),
            live_order: HashMap::new(),
            tree: None,
            scan_secs: 0.0,
            exts: Vec::new(),
            colors: HashMap::new(),
            colors_style: TileStyle::default(),
            map_tags: Vec::new(),
            selected: None,
            focus_lock: None,
            reveal: false,
            zoom: Vec::new(),
            sort: SortBy::Size,
            sort_desc: true,
            highlight_ext: viz::Highlight::default(),
            map_in_dock: false,
            tile_prev: Default::default(),
            asking: Vec::new(),
            map_hover: None,
            dock: Default::default(),
            scanned_at: 0,
            map: MapView::new(Backend::new(cc)),
            map_paint: None,
            expanded: HashSet::new(),
            rows: None,
            drives: Vec::new(),
            eject: Default::default(),
            drives_rx: None,
            space_rx: None,
            space_at: Instant::now(),
            wsl: Vec::new(),
            phones: Vec::new(),
            hwnd: window_handle(cc),
            show_drives: false,
            filter: ViewFilter::default(),
            filter_stats: None,
            hits: None,
            viz: viz::VizUi::default(),
            custom: CustomUi {
                prefs: cc.storage.and_then(|s| eframe::get_value(s, "custom_filter")).unwrap_or_default(),
                ..Default::default()
            },
            shown: None,
            filter_job: None,
            seq: SeqState::default(),
            models: Default::default(),
            ask: Default::default(),
            hover_status: None,
            wheel: 0.0,
            color_mode: ColorMode::Type,
            map_kind: MapKind::Treemap,
            browser: Default::default(),
            files: files::Files::new(files_prefs),
            browse: Default::default(),
            follow: Default::default(),
            side_tab: SideTab::Types,
            paint_gen: 0,
            hist: None,
            sun: None,
            snapshot: None,
            snap_rx: None,
            diff: None,
            snap_msg: None,
            dup_min: 1 << 20,
            dup_job: None,
            dup_groups: Vec::new(),
            dup_rows: Vec::new(),
            dup_set: Arc::new(HashSet::new()),
            dupes_only: false,
            dup_done: false,
            dup_skipped: (0, 0),
            cloud_sum: None,
            folder_sum: None,
            app_sum: None,
            admin_prompt,
            admin_declined: false,
            backup_reminder_closed: false,
            ops: Default::default(),
            ctx_copy: None,
            help: Default::default(),
            help_regions: Vec::new(),
            unreadable: BTreeSet::new(),
            metric,
            diff_metric: metric,
            cloud_ask: None,
            explaining: None,
            needs_full_disk_access: false,
            renderer: if let Some(rs) = &cc.wgpu_render_state {
                match rs.adapter.get_info().backend {
                    eframe::wgpu::Backend::Dx12 => "WebGPU (wgpu, DirectX 12)",
                    eframe::wgpu::Backend::Vulkan => "WebGPU (wgpu, Vulkan)",
                    eframe::wgpu::Backend::Metal => "WebGPU (wgpu, Metal)",
                    eframe::wgpu::Backend::Gl => "WebGPU (wgpu, OpenGL)",
                    _ => "WebGPU (wgpu)",
                }
            } else if cc.gl.is_some() {
                "OpenGL (glow)"
            } else {
                "unknown"
            },
        };
        app.refresh_drives();
        if let Some(n) = std::env::var("DIRMAP_SYNTHETIC").ok().and_then(|s| s.parse::<usize>().ok()) {
            let tree = treemap::synthetic(n, 5);
            let exts = scan::ext_stats(&tree);
            let m = app.metric;
            let with = app.settings.clone();
            app.finish_scan(PathBuf::from("synthetic"), tree, exts, 0.0, m, with, Vec::new());
            return app;
        }
        // DIRMAP_FILTER=pattern starts with the Custom filter set, e.g. for screenshots.
        if let Ok(f) = std::env::var("DIRMAP_FILTER") {
            app.set_custom(&f);
        }
        app.dialog.tab = settings_page;
        app.licence.update.checked_at = last_update_check;
        // DIRMAP_SETTINGS=treemap opens Settings on that page (for screenshots of the manual).
        if let Ok(page) = std::env::var("DIRMAP_SETTINGS") {
            if let Some(t) = settings::Tab::ALL.into_iter().find(|t| t.name().replace(' ', "").eq_ignore_ascii_case(&page.replace(' ', ""))) {
                app.dialog.tab = t;
            }
            app.dialog.open(&app.settings);
        }
        if std::env::var("DIRMAP_FILTER_ONLY").is_ok() {
            app.custom.prefs.mode = custom::FilterMode::Only;
        }
        if let Some(f) = compare {
            app.load_snapshot_from(f);
        }
        if path.is_some() {
            app.start_scan();
        }
        app
    }

    /// Settings that drive what's on screen: the draft while the Settings window is open,
    /// so changes preview live.
    fn view(&self) -> &Settings {
        if self.dialog.open { &self.dialog.draft } else { &self.settings }
    }

    fn options_for(&self, s: &Settings) -> Options {
        options_from(s, self.force_all_fs, self.metric)
    }

    fn start_scan(&mut self) {
        let mut input = self.path_input.trim().to_string();
        // "D:" alone means "current directory on D:" to Windows; the user means the whole drive.
        if cfg!(windows) && input.len() == 2 && input.ends_with(':') {
            input.push('\\');
            self.path_input = input.clone();
        }
        self.start_scan_of(PathBuf::from(input), false);
    }

    /// Scan `path` in the background. With `merge`, the result replaces that folder inside the
    /// current analysis (Refresh Analysis); otherwise it becomes the analysis.
    fn start_scan_of(&mut self, path: PathBuf, merge: bool) {
        if let Some(job) = &self.job {
            job.progress.cancel.store(true, Ordering::Relaxed);
        }
        let progress = Arc::new(Progress::default());
        let live = scan::new_live(&path);
        let (tx, rx) = mpsc::channel();
        // A refresh inside the analysis keeps the analysis's own rules (Rich's Q-025 decision).
        let merge = merge && self.tree.is_some() && path.starts_with(&self.scanned_path);
        let with = job_rules(merge, self.scanned_with.as_ref(), &self.settings);
        let (p, l, opts, root) = (progress.clone(), live.clone(), self.options_for(&with), path.clone());
        // A new analysis: watch for changes before walking, so none made during the walk are missed.
        let (watch, ready) = match (!merge && self.watchable(&path)).then(|| livescan::LiveScan::begin(path.clone(), opts.clone())).flatten() {
            Some((w, r)) => (Some(w), Some(r)),
            None => (None, None),
        };
        std::thread::spawn(move || {
            if let Some(r) = ready {
                r.wait(&p.cancel);
            }
            let tree = if crate::fsys::remote::is_remote(&root) { scan::scan_remote(&root, &p) } else { scan::scan(&root, &opts, &p, &l) };
            // Summarise here too, so the window doesn't stall when a big scan lands.
            let exts = scan::ext_stats(&tree);
            let _ = tx.send((tree, exts));
        });
        self.live_open.clear();
        self.live_order.clear();
        self.live_open.insert(Arc::as_ptr(&live) as usize);
        self.job = Some(Job { root: path, progress, live, rx, started: Instant::now(), expected: None, merge, metric: self.metric, with, watch });
    }

    /// `with`: the settings it was scanned with, not the ones now (they may have changed since).
    /// `unreadable`: what the scan couldn't read.
    #[allow(clippy::too_many_arguments)]
    fn finish_scan(&mut self, root: PathBuf, tree: Node, exts: Vec<ExtStat>, secs: f32, metric: Metric, with: Settings, unreadable: Vec<PathBuf>) {
        self.adopt_analysis(root, Arc::new(tree), exts, secs, dock::unix_now(), Some(with), metric, unreadable.into_iter().collect());
    }

    /// Items that couldn't be read in the analysis on screen.
    fn scan_errors(&self) -> u64 {
        self.unreadable.len() as u64
    }

    /// The analysis's unreadable items changed: ask again whether Full Disk Access would help.
    pub(super) fn unreadable_changed(&mut self) {
        self.needs_full_disk_access = !self.unreadable.is_empty() && crate::elevate::missing_full_disk_access();
    }

    /// Make `tree` the analysis on screen. The one it replaces is kept for a while (see
    /// `dock::Past`), so going back to a folder it covers doesn't need a rescan.
    #[allow(clippy::too_many_arguments)]
    fn adopt_analysis(
        &mut self,
        root: PathBuf,
        mut tree: Arc<Node>,
        mut exts: Vec<ExtStat>,
        secs: f32,
        at: i64,
        with: Option<Settings>,
        metric: Metric,
        unreadable: BTreeSet<PathBuf>,
    ) {
        // Sorted by another size (the switch moved while it was scanning or put away): re-sort.
        if metric != self.metric {
            let t = Arc::make_mut(&mut tree);
            scan::set_metric(t, self.metric);
            exts = scan::ext_stats(t);
        }
        if let Some(old) = self.tree.take() {
            let past = dock::Past {
                root: std::mem::take(&mut self.scanned_path),
                tree: old,
                exts: std::mem::take(&mut self.exts),
                secs: self.scan_secs,
                at: self.scanned_at,
                with: self.scanned_with.take(),
                metric: self.metric,
                unreadable: std::mem::take(&mut self.unreadable),
            };
            self.dock.remember(past, &root);
        }
        // Only after the old analysis's list went with it into the past.
        self.unreadable = unreadable;
        self.unreadable_changed();
        self.scanned_path = root;
        self.scanned_with = with;
        self.scanned_at = at;
        self.exts = exts;
        self.pick_colors();
        self.tree = Some(tree);
        self.scan_secs = secs;
        self.selected = None;
        self.focus_lock = None;
        self.zoom.clear();
        self.highlight_ext.clear();
        self.map.clear();
        self.expanded.clear();
        self.expanded.insert(Box::new([]));
        self.rows = None;
        self.reset_custom_for_new_tree();
        self.filter_stats = None;
        self.hits = None;
        self.hist = None;
        self.sun = None;
        // Duplicates refer to the old tree; a loaded snapshot is compared with the new one.
        if let Some(j) = self.dup_job.take() {
            j.progress.cancel.store(true, Ordering::Relaxed);
        }
        self.dup_groups.clear();
        self.dup_rows.clear();
        self.dup_set = Arc::new(HashSet::new());
        self.dupes_only = false;
        self.dup_done = false;
        self.compare();
        self.paint_gen += 1;
    }

    /// Start an elevated copy and close this one. If Windows' prompt is declined, stay open and say so.
    fn restart_as_admin(&mut self, ctx: &egui::Context) {
        if elevate::relaunch_elevated() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            self.admin_declined = true;
        }
    }

    /// Asked once, the first time dirmap starts without administrator rights; the answer is
    /// remembered and can be changed under Settings > Advanced.
    /// At launch: keep offline backups, Filescape can delete and overwrite files. Waits for the
    /// administrator question so the two don't open on top of each other.
    fn backup_reminder(&mut self, ctx: &egui::Context) {
        if !self.settings.backup_reminder || self.backup_reminder_closed || self.admin_prompt || self.admin_declined {
            return;
        }
        let id = egui::Id::new("backup-reminder");
        let mut dont_show = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let mut ok = false;
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading("Filescape is in beta");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(crate::BETA_NOTICE);
                if ui.link("Tell us what you find").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(crate::licence::CONTACT_URL));
                }
            });
            ui.add_space(10.0);
            ui.label(egui::RichText::new("Keep backups of your files").strong());
            ui.add_space(4.0);
            ui.label(
                "Filescape can delete, move, rename and overwrite files, on this computer and on servers you \
                 connect to. Some of that can't be undone: a permanent delete, anything deleted on a server, \
                 and a file replaced by another.",
            );
            ui.add_space(4.0);
            ui.label(
                "Before you change files, make sure you have a recent backup of anything you can't afford to \
                 lose, ideally on a drive that is kept unplugged or offline. Check what's selected before you confirm.",
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.weak("Filescape is provided \"as is\", and we aren't liable for lost files, to the extent the law allows.");
                if ui.link("Terms of use").clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(crate::licence::TERMS_URL));
                }
            });
            ui.add_space(10.0);
            ui.checkbox(&mut dont_show, "Don't show this again")
                .on_hover_text("Turn it back on under Settings > General > Backup reminder at start");
            ui.add_space(6.0);
            ok = ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape));
        });
        ctx.data_mut(|d| d.insert_temp(id, dont_show));
        if ok {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
            self.backup_reminder_closed = true;
            if dont_show {
                self.settings.backup_reminder = false;
                self.dialog.draft.backup_reminder = false;
            }
        }
    }

    fn admin_question(&mut self, ctx: &egui::Context) {
        if self.admin_declined {
            let mut open = true;
            egui::Window::new("Not running as administrator")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label("Windows didn't start Filescape as administrator, so it's carrying on as it is.");
                    if ui.button("OK").clicked() {
                        self.admin_declined = false;
                    }
                });
            if !open {
                self.admin_declined = false;
            }
            return;
        }
        if !self.admin_prompt {
            return;
        }
        let mut choice = None;
        egui::Window::new("Run as administrator?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.label(
                    "Filescape isn't running as administrator. Windows keeps some folders (other users' files, parts of \
                     Windows itself) closed to ordinary programs, so they would be counted as unreadable and \
                     left out of the totals.",
                );
                ui.add_space(4.0);
                ui.weak("You can change this later under Settings > Advanced.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("🛡 Yes, always").on_hover_text("Restart as administrator now and every time").clicked() {
                        choice = Some((Some(AdminMode::Always), true));
                    }
                    if ui.button("Just this once").on_hover_text("Restart as administrator now; ask again next time").clicked() {
                        choice = Some((None, true));
                    }
                    if ui.button("No, don't ask again").clicked() {
                        choice = Some((Some(AdminMode::Never), false));
                    }
                });
            });
        if let Some((mode, restart)) = choice {
            self.admin_prompt = false;
            if let Some(m) = mode {
                self.settings.admin = m;
                self.dialog.draft.admin = m;
                elevate::save_mode(m);
            }
            if restart {
                self.restart_as_admin(ctx);
            }
        }
    }

    /// Compare the current scan with the loaded snapshot.
    /// Show sizes on disk or logical sizes everywhere. Both were collected by the scan, so this
    /// only re-sorts the tree (well under a second for millions of files) and keeps your place.
    pub(crate) fn set_metric(&mut self, m: Metric) {
        if m == self.metric {
            return;
        }
        self.metric = m;
        self.settings.size_metric = m;
        self.dialog.draft.size_metric = m;
        scan::set_shown_metric(m);
        self.rework_tree(true, |t| scan::set_metric(t, m));
        self.dock.invalidate();
    }

    /// The Size on disk / Logical size switch.
    pub(crate) fn metric_switch(&mut self, ui: &mut egui::Ui) {
        let no_alloc = self.tree.as_ref().is_some_and(|t| t.flags & scan::store::NO_ALLOC != 0 && t.alloc == t.logical);
        let mut m = self.metric;
        ui.selectable_value(&mut m, Metric::Disk, "On disk").on_hover_text(if no_alloc {
            "Space used on this computer's drive.\n\nNot known for this analysis (a server, or a snapshot from an older version), so logical sizes are shown in its place."
        } else {
            "Space used on this computer's drive, as `du` and Explorer's \"Size on disk\" count it. Cloud files that are only online take none, so this is what deleting or freeing up would recover."
        });
        ui.selectable_value(&mut m, Metric::Logical, "Logical").on_hover_text(
            "Each file's full size, wherever its data is: what Explorer calls \"Size\". Cloud files that are only online count in full.",
        );
        let has_cloud = self.tree.as_ref().is_some_and(|t| t.flags & scan::store::NOT_LOCAL != 0);
        if has_cloud || m == Metric::CloudOnly {
            ui.selectable_value(&mut m, Metric::CloudOnly, "Cloud only").on_hover_text(
                "Only data that is in the cloud and not on this computer: the part of each online-only or partly downloaded file that isn't here. Everything else counts as nothing, so the map shows where your cloud-only data is.",
            );
        }
        let on_demand = self.tree.as_ref().is_some_and(|t| t.flags & scan::store::ON_DEMAND != 0);
        if on_demand || m == Metric::Reclaimable {
            let pro = if self.licence.allows(crate::licence::Feature::CloudManagement) { "" } else { "\n\nPart of Filescape Professional." };
            ui.selectable_value(&mut m, Metric::Reclaimable, "Reclaimable").on_hover_text(format!(
                "Space you could get back by freeing up downloaded cloud files: their size on disk. Files set to always stay on this device, files on mounted drives and everything outside cloud folders count as nothing. Freeing up never deletes anything: the files stay in the cloud.{pro}"
            ));
        }
        if m == Metric::Reclaimable && m != self.metric && !self.premium(crate::licence::Feature::CloudManagement) {
            return;
        }
        if m != self.metric {
            self.set_metric(m);
        }
    }

    fn compare(&mut self) {
        // A snapshot from an earlier version has no sizes on disk: compare logical sizes instead.
        self.diff_metric = match &self.snapshot {
            Some(s) if !snapshot::has_alloc(&s.tree) => Metric::Logical,
            _ => self.metric.for_diff(),
        };
        self.diff = match (&self.tree, &self.snapshot) {
            (Some(t), Some(s)) => Some(Arc::new(snapshot::diff(t, &s.tree, self.diff_metric))),
            _ => None,
        };
        self.paint_gen += 1;
    }

    /// Color of a file or folder on the maps under the current color mode. `abs` is its path from the scan root.
    fn node_color(&self, n: &Node, abs: &[u32]) -> Color32 {
        match self.color_mode {
            ColorMode::Type if self.whole_app_at(abs) => self.app_color(),
            ColorMode::Type => self.color_of(n),
            ColorMode::Age => age_color(n.modified),
            ColorMode::Change => match self.diff.as_deref().and_then(|(d, _)| d.at(abs)) {
                Some(d) => change_color(d.old, n.size_by(self.diff_metric)),
                None => Color32::from_gray(95),
            },
        }
    }

    /// Status bar text for an entry on a map.
    fn hover_text(&self, abs: &[u32]) -> String {
        let tree = self.shown_tree().unwrap();
        let n = tree.at(abs).unwrap();
        let full = self.full_path(abs);
        let what = match (n.is_dir, n.files) {
            (true, 1) => "1 file".to_string(),
            (true, f) => format!("{} files", group(f)),
            (false, _) => fmt_time(n.modified),
        };
        let mut s = format!("{}  ·  {}  ·  {}", full.display(), sizes_text(n, self.metric), what);
        if let Some(note) = explain::status_note(&full).filter(|_| self.settings.system_notes) {
            s.push_str("  ·  ");
            s.push_str(&note);
        }
        if let Some(d) = self.diff.as_deref().and_then(|(d, _)| d.at(&self.full_of(abs))) {
            let now = n.size_by(self.diff_metric);
            if d.old == snapshot::NEW {
                s.push_str("  ·  new since the snapshot");
            } else if d.old != now {
                s.push_str(&format!("  ·  was {} ({})", scan::human(d.old), signed(now as i64 - d.old as i64)));
            }
        }
        s
    }

    /// A colour for each file type, biggest types first, from the tile style's palette.
    fn pick_colors(&mut self) {
        let style = self.view().tile_style;
        self.colors_style = style;
        self.colors = self.exts.iter().enumerate().map(|(i, e)| (e.ext.clone(), ext_color(&e.ext, i, style))).collect();
    }

    fn color_for_ext(&self, ext: &str) -> Color32 {
        tint_of(&self.colors, ext)
    }

    fn color_of(&self, n: &Node) -> Color32 {
        self.color_for_ext(n.ext())
    }

    fn full_path(&self, path: &[u32]) -> PathBuf {
        let mut p = self.scanned_path.clone();
        let tree = self.shown_tree().unwrap();
        let mut n: &Node = &tree;
        for &i in path {
            // A path kept from before the tree changed (a rescan, a filter, a delete) can point
            // past the end: stop there rather than crash.
            let Some(c) = n.children.get(i as usize) else { break };
            n = c;
            p.push(&*n.name);
        }
        p
    }

    fn select(&mut self, path: Vec<u32>) {
        // Expand every ancestor in the tree view so the selection is visible.
        for k in 0..path.len() {
            self.expanded.insert(path[..k].into());
        }
        self.rows = None;
        self.selected = Some(path);
        self.reveal = true;
    }

    /// Enumerate drives on a background thread: a slow or disconnected network share must not
    /// freeze the window.
    /// Read the local drives' free space again in the background (after a file operation,
    /// and every half minute for changes made elsewhere). Servers are left out: asking one
    /// can hang.
    fn refresh_space(&mut self) {
        self.space_at = Instant::now();
        if self.space_rx.is_some() || self.drives_rx.is_some() {
            return;
        }
        let roots: Vec<PathBuf> = self.drives.iter().filter(|d| !d.network).map(|d| d.root.clone()).collect();
        if roots.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(roots.into_iter().filter_map(|r| drives::space(&r).map(|(t, f, d)| (r, t, f, d))).collect());
        });
        self.space_rx = Some(rx);
    }

    fn refresh_drives(&mut self) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((drives::list(), drives::wsl(), drives::phones()));
        });
        self.drives_rx = Some(rx);
    }

    /// Table of drives like WinDirStat's "Select Drives" dialog. Returns the root to scan if one was picked.
    fn drive_table(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        if self.drives_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking for drives…");
            });
        }
        let mut picked = None;
        egui::Grid::new("drives").striped(true).num_columns(6).spacing([14.0, 6.0]).show(ui, |ui| {
            for h in ["Drive", "Total", "Free", "Used", "", ""] {
                ui.strong(h);
            }
            ui.end_row();
            for d in &self.drives {
                let name = if d.label.is_empty() {
                    d.root.shown()
                } else {
                    format!("{}  ({})", d.root.display(), d.label)
                };
                let name = if d.network { format!("{name}  [network]") } else { name };
                if ui.link(name).on_hover_text("Scan this drive").clicked() {
                    picked = Some(d.root.clone());
                }
                ui.label(scan::human(d.total));
                ui.label(scan::human(d.free));
                let frac = if d.total > 0 { d.used() as f32 / d.total as f32 } else { 0.0 };
                let (r, _) = ui.allocate_exact_size(vec2(140.0, 14.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, ui.visuals().extreme_bg_color);
                let mut fill = r;
                fill.set_width(r.width() * frac);
                ui.painter().rect_filled(fill, 2.0, Color32::from_rgb(90, 90, 200));
                ui.label(format!("{:.1}%", frac * 100.0));
                if ui.button("Scan").clicked() {
                    picked = Some(d.root.clone());
                }
                ui.end_row();
            }
        });
        if self.drives_rx.is_none() && self.drives.is_empty() {
            ui.label("No drives found. Type a folder path above instead.");
        }
        picked
    }

    fn scan_root(&mut self, root: PathBuf) {
        self.path_input = root.shown();
        self.show_drives = false;
        self.start_scan();
    }

    // ---------- toolbar ----------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        // Settings, Help and Rescan go on first, so the breadcrumb only gets the space that's
        // left and never runs under them.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⚙ Settings").on_hover_text("Appearance, scan filters, treemap look and more").clicked() {
                    self.dialog.open(&self.settings);
                }
                self.help_menu(ui);
                if self.tree.is_some() && self.job.is_none() && crate::kit::icon_button(ui, crate::kit::Icon::Refresh, "Scan this folder again").clicked() {
                    self.path_input = self.scanned_path.shown();
                    self.start_scan();
                }
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.workspace_switch(ui);
                    // Before the first scan the folder box is right here; after it, it's behind
                    // the breadcrumb so the toolbar can say where you are.
                    if self.tree.is_none() && self.job.is_none() {
                        self.scan_controls(ui, 380.0);
                    } else {
                        self.analysis_nav(ui);
                    }
                });
            });
        });
    }

    // ---------- help ----------

    /// The ❓ Help menu on the toolbar.
    fn help_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("❓ Help", |ui| {
            let pages = [
                ("Help Centre", "F1", topics::HOME),
                ("Getting Started", "", topics::QUICK_START),
                ("Keyboard Shortcuts", "", topics::KEYBOARD),
                ("Mouse Controls", "", topics::MOUSE),
                ("Supported Formats", "", topics::FORMATS),
                ("Search and Filter Examples", "", topics::EXAMPLES),
                ("Troubleshooting", "", topics::TROUBLESHOOTING),
                ("What's New", "", topics::WHATS_NEW),
            ];
            for (label, key, topic) in pages {
                if ui.add(egui::Button::new(style::mi(label)).shortcut_text(key)).clicked() {
                    self.help.show_topic(topic);
                    ui.close();
                }
            }
            ui.separator();
            if ui.add(egui::Button::new(style::mi("Licence"))).clicked() {
                self.dialog.open_licensing(&self.settings);
                ui.close();
            }
            if ui.add(egui::Button::new(style::mi("Contact Filescape…"))).on_hover_text("Opens the contact form on filescape.app: questions, bug reports, licence problems").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(crate::licence::CONTACT_URL));
                ui.close();
            }
            if ui.add(egui::Button::new(style::mi("About Filescape"))).clicked() {
                self.help.about_open = true;
                ui.close();
            }
        })
        .response
        .on_hover_text("The manual, shortcuts and troubleshooting (F1 for help on what's under the pointer)");
    }

    /// F1: help for the part of the window under the pointer (as drawn last frame).
    fn help_keys(&mut self, ctx: &egui::Context) {
        if !ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1)) {
            return;
        }
        if self.help.hovered {
            return;
        }
        let at = ctx.pointer_hover_pos().and_then(|p| {
            if self.dialog.rect.is_some_and(|r| r.contains(p)) {
                return Some(self.dialog.topic());
            }
            self.help_regions.iter().find(|(r, _)| r.contains(p)).map(|(_, t)| *t)
        });
        let fallback = if self.job.is_some() {
            topics::WHILE_SCANNING
        } else if self.tree.is_none() {
            topics::QUICK_START
        } else {
            topics::HOME
        };
        self.help.show_topic(at.unwrap_or(fallback));
    }

    /// The help page for the side panel's current tab.
    fn side_topic(&self) -> &'static str {
        match self.side_tab {
            SideTab::Types => topics::FILE_TYPES,
            SideTab::Sizes => topics::HISTOGRAM,
            SideTab::Changes => topics::SNAPSHOTS,
            SideTab::Duplicates => topics::DUPLICATES,
            SideTab::Sequences => topics::SEQUENCES,
        }
    }

    // ---------- tree table (shared by live and finished scans) ----------

    /// Column layout: name takes what's left after the enabled fixed-width columns.
    fn columns(&self, width: f32) -> Vec<(SortBy, &'static str, f32)> {
        let v = self.view();
        let mut cols = vec![(SortBy::Size, "Size", 80.0)];
        if v.col_percent {
            cols.push((SortBy::Size, "% of parent", 120.0));
        }
        if v.col_files {
            cols.push((SortBy::Files, "Files", 80.0));
        }
        if v.col_modified {
            cols.push((SortBy::Modified, "Last change", 130.0));
        }
        let fixed: f32 = cols.iter().map(|c| c.2).sum();
        cols.insert(0, (SortBy::Name, "Name", (width - fixed).max(160.0)));
        cols
    }

    /// Column headers; clicking one sorts by it (if `sortable`).
    fn header(&mut self, ui: &mut egui::Ui, sortable: bool) {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
        let mut x = rect.left();
        let cols = self.columns(width);
        for (i, (key, title, w)) in cols.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(*w, ROW_H));
            let resp = ui.interact(cell, ui.id().with(("hdr", i)), if sortable { Sense::click() } else { Sense::hover() });
            let tip = match *title {
                "Name" => "File or folder name",
                "Size" if self.metric == Metric::Disk => "Space everything inside takes on this computer's drive (cloud files that are only online take none)",
                "Size" if self.metric == Metric::CloudOnly => "Data inside that is in the cloud and not on this computer",
                "Size" if self.metric == Metric::Reclaimable => "Space freeing up the cloud files inside would give back",
                "Size" => "Total logical size of everything inside: the files' own sizes, wherever their data is",
                "% of parent" => "Share of the folder this item is in",
                "Files" => "How many files are inside, counting subfolders",
                _ => "The most recent change to anything inside",
            };
            let resp = resp.on_hover_text(if sortable { format!("{tip}. Click to sort.") } else { tip.to_string() });
            let arrow = if sortable && self.sort == *key && *title != "% of parent" {
                if self.sort_desc { " ⏷" } else { " ⏶" }
            } else {
                ""
            };
            let shown = match (*title, self.metric) {
                ("Size", Metric::Disk) => "On disk",
                ("Size", Metric::CloudOnly) => "Cloud only",
                ("Size", Metric::Reclaimable) => "Reclaimable",
                _ => title,
            };
            let text = format!("{shown}{arrow}");
            let color = if resp.hovered() && sortable { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
            let (pos, align) = if i == 0 {
                (pos2(cell.left() + 6.0, cell.center().y), Align2::LEFT_CENTER)
            } else {
                (pos2(cell.right() - 8.0, cell.center().y), Align2::RIGHT_CENTER)
            };
            ui.painter().text(pos, align, text, FontId::proportional(13.0), color);
            if resp.clicked() {
                if self.sort == *key {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort = *key;
                    self.sort_desc = *key != SortBy::Name;
                }
                self.rows = None;
            }
            x += w;
        }
    }

    /// Paint one tree line. Returns the rect of the expand arrow, so clicks there toggle.
    fn paint_line(&mut self, ui: &egui::Ui, rect: Rect, line: &LineView, selected: bool, hovered: bool, stripe: bool) -> Rect {
        let vis = ui.visuals().clone();
        let p = ui.painter().clone();
        if selected {
            p.rect_filled(rect, 2.0, vis.selection.bg_fill);
        } else if hovered {
            p.rect_filled(rect, 2.0, vis.widgets.hovered.weak_bg_fill);
        } else if stripe && self.view().stripes {
            p.rect_filled(rect, 0.0, vis.faint_bg_color);
        }
        let text_color = if selected {
            vis.selection.stroke.color
        } else if line.dim {
            vis.weak_text_color().gamma_multiply(0.6)
        } else {
            vis.text_color()
        };
        let weak = if selected || line.dim { text_color } else { vis.weak_text_color() };
        let font = FontId::proportional(13.0);
        let cols = self.columns(rect.width());
        let cy = rect.center().y;

        // Name column: indent, arrow, icon, name.
        let name_w = cols[0].2;
        let mut x = rect.left() + 4.0 + line.depth as f32 * INDENT;
        let arrow = Rect::from_center_size(pos2(x + 6.0, cy), vec2(14.0, ROW_H));
        if line.is_dir {
            let c = arrow.center();
            let pts = if line.open {
                vec![c + vec2(-4.0, -2.0), c + vec2(4.0, -2.0), c + vec2(0.0, 3.0)]
            } else {
                vec![c + vec2(-2.0, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.0, 4.0)]
            };
            p.add(egui::Shape::convex_polygon(pts, weak, Stroke::NONE));
        }
        x += 14.0;
        let icon = Rect::from_min_size(pos2(x, cy - 8.0), vec2(16.0, 16.0));
        let color = if line.dim { custom::dim(line.color) } else { line.color };
        self.icons.paint(ui, icon, line.is_dir, scan::ext_of(line.name), color);
        x += 21.0;
        let name_clip = Rect::from_min_max(pos2(x, rect.top()), pos2(rect.left() + name_w - 6.0 - 20.0 * (line.badge as u8 + line.sys as u8) as f32, rect.bottom()));
        let np = p.with_clip_rect(name_clip.intersect(p.clip_rect()));
        let galley = np.layout_no_wrap(line.name.to_string(), font.clone(), text_color);
        let text_w = galley.size().x;
        np.galley(pos2(x, cy - galley.size().y / 2.0), galley, text_color);
        if line.busy {
            let sr = Rect::from_center_size(pos2((x + text_w + 12.0).min(name_clip.right() - 8.0), cy), vec2(12.0, 12.0));
            egui::Spinner::new().size(12.0).paint_at(ui, sr);
        }

        // Fixed columns, right-aligned.
        let mut cx = rect.left() + name_w;
        for (_, title, w) in &cols[1..] {
            let cell = Rect::from_min_size(pos2(cx, rect.top()), vec2(*w, ROW_H));
            let right = pos2(cell.right() - 8.0, cy);
            match *title {
                "Size" => {
                    p.text(right, Align2::RIGHT_CENTER, scan::human(line.size), font.clone(), text_color);
                }
                "% of parent" => {
                    let frac = if line.parent_size > 0 { line.size as f32 / line.parent_size as f32 } else { 0.0 };
                    let bar = Rect::from_min_size(pos2(cell.left() + 6.0, cy - 5.0), vec2(56.0, 10.0));
                    p.rect_filled(bar, 2.0, vis.extreme_bg_color);
                    let mut fill = bar;
                    fill.set_width(bar.width() * frac.clamp(0.0, 1.0));
                    let c = if line.is_dir { Color32::from_rgb(90, 140, 220) } else { color };
                    p.rect_filled(fill, 2.0, c);
                    p.text(right, Align2::RIGHT_CENTER, format!("{:.1}%", frac * 100.0), font.clone(), weak);
                }
                "Files" => {
                    if line.is_dir {
                        p.text(right, Align2::RIGHT_CENTER, group(line.files), font.clone(), weak);
                    }
                }
                "Last change" => {
                    if line.modified > 0 {
                        p.text(right, Align2::RIGHT_CENTER, fmt_time(line.modified), font.clone(), weak);
                    }
                }
                _ => {}
            }
            cx += w;
        }
        arrow
    }

    // ---------- finished tree ----------

    fn tree_panel(&mut self, ui: &mut egui::Ui) {
        self.header(ui, true);
        let Some(tree) = self.shown_tree() else { return };
        // In Highlight mode, files that don't pass the filter are dimmed here like on the maps.
        let dim_filter = (self.filter.active() && self.shown.is_none()).then(|| self.filter.clone());
        let hits = self.current_hits();
        if self.rows.is_none() {
            self.rows = Some(self.flatten(&tree));
        }
        let rows = self.rows.take().unwrap();
        let cloud_icons = self.view().cloud_icons;
        let sys_notes = self.settings.system_notes;
        let mut explain_pick = None;
        let stored = |n: &Node| if n.is_dir { scan::Stored::of_folder(n.flags) } else { scan::Stored::of(n.flags) };

        // Only the rows inside the viewport are laid out, so huge folders stay fast.
        let mut area = egui::ScrollArea::vertical().auto_shrink(false);
        if self.reveal {
            if let Some(i) = self.selected.as_ref().and_then(|s| rows.iter().position(|r| *r.path == **s)) {
                area = area.vertical_scroll_offset((i as f32 * ROW_H - ui.available_height() / 2.0).max(0.0));
            }
            self.reveal = false;
        }
        let mut clicked = None;
        let mut toggled = None;
        let mut menu_pick = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for (k, row) in rows[range.clone()].iter().enumerate() {
                let n = tree.at(&row.path).unwrap();
                let parent_size = if row.path.is_empty() { n.size } else { tree.at(&row.path[..row.path.len() - 1]).unwrap().size };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let line = LineView {
                    depth: row.depth,
                    is_dir: n.is_dir,
                    open: self.expanded.contains(&row.path),
                    name: &n.name,
                    size: n.size,
                    parent_size,
                    files: n.files,
                    modified: n.modified,
                    busy: false,
                    color: self.color_of(n),
                    // Files that don't match, and folders with no matches inside.
                    dim: if n.is_dir {
                        hits.as_ref().is_some_and(|h| h.at(&row.path).is_none())
                    } else {
                        dim_filter.as_ref().is_some_and(|f| !f.matches_in(n, self.in_app(&row.path)))
                    },
                    badge: cloud_icons && stored(n) != scan::Stored::Local,
                    sys: false,
                };
                let full = self.full_path(&row.path);
                let sys = if sys_notes { crate::known::explain(&full) } else { None };
                let line = LineView { sys: sys.is_some(), ..line };
                let selected = self.selected.as_deref() == Some(&row.path[..]);
                let arrow = self.paint_line(ui, rect, &line, selected, resp.hovered(), (range.start + k) % 2 == 1);
                if line.badge {
                    let at = Rect::from_center_size(pos2(rect.left() + self.columns(rect.width())[0].2 - 14.0, rect.center().y), vec2(14.0, 14.0));
                    let tip = || cloud::stored_tip(stored(n), browser::storage_state(n), Some(&self.full_path(&row.path)));
                    cloud::paint_stored(ui, at, stored(n), ui.id().with(("tcloud", &row.path)), tip);
                }
                if let Some(kn) = sys {
                    let shift = if line.badge { 34.0 } else { 14.0 };
                    let at = Rect::from_center_size(pos2(rect.left() + self.columns(rect.width())[0].2 - shift, rect.center().y), vec2(14.0, 14.0));
                    if explain::paint_badge(ui, at, kn, ui.id().with(("tsys", &row.path))) {
                        explain_pick = Some(full.clone());
                    }
                }
                let on_arrow = resp.interact_pointer_pos().is_some_and(|p| arrow.expand2(vec2(4.0, 0.0)).contains(p));
                if n.is_dir && ((resp.clicked() && on_arrow) || resp.double_clicked()) {
                    toggled = Some(row.path.clone());
                } else if resp.clicked() || resp.secondary_clicked() {
                    clicked = Some(row.path.to_vec());
                }
                // (The tree is taken out of `self` while drawing, so describe the row here.)
                let info = menus::ItemInfo {
                    is_dir: n.is_dir,
                    open: line.open,
                    is_root: row.path.is_empty(),
                    is_drive: row.path.is_empty() && self.scanned_path.parent().is_none(),
                    busy: self.ops.job.is_some(),
                    in_browser: false,
                    count: 1,
                    can_paste: false,
                    cloud: cloud::manageable(n),
                    known: crate::known::about(&full).is_some(),
                    extract: !n.is_dir && crate::fsys::archive::can_extract(&n.name),
                };
                resp.context_menu(|ui| {
                    if let Some(a) = Self::tree_menu(ui, &info) {
                        menu_pick = Some((a, row.path.to_vec()));
                    }
                });
            }
        });
        self.rows = Some(rows);
        if let Some(p) = explain_pick {
            self.explain_path(p);
        }
        if let Some(p) = toggled {
            if !self.expanded.remove(&p) {
                self.expanded.insert(p);
            }
            self.rows = None;
        }
        if let Some(p) = clicked {
            self.selected = Some(p);
        }
        if let Some((a, p)) = menu_pick {
            self.tree_action(a, p);
        }
    }

    /// The visible rows: every child of every expanded folder, in the chosen sort order.
    fn flatten(&self, tree: &Node) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut path = Vec::new();
        self.flatten_into(tree, &mut path, &mut rows);
        rows
    }

    fn flatten_into(&self, n: &Node, path: &mut Vec<u32>, rows: &mut Vec<Row>) {
        rows.push(Row { path: path.as_slice().into(), depth: path.len() as u16 });
        if !n.is_dir || !self.expanded.contains(path.as_slice()) {
            return;
        }
        let mut order: Vec<usize> = (0..n.children.len()).collect();
        let c = &n.children;
        match self.sort {
            SortBy::Size => {}
            SortBy::Name => order.sort_by_cached_key(|&i| c[i].name.to_lowercase()),
            SortBy::Files => order.sort_by(|&a, &b| c[b].files.cmp(&c[a].files)),
            SortBy::Modified => order.sort_by(|&a, &b| c[b].modified.cmp(&c[a].modified)),
        }
        // Name sorts A→Z; every other key above sorts high-to-low.
        let natural_desc = self.sort != SortBy::Name;
        if self.sort_desc != natural_desc {
            order.reverse();
        }
        for i in order {
            path.push(i as u32);
            self.flatten_into(&c[i], path, rows);
            path.pop();
        }
    }

    // ---------- live tree (during a scan) ----------

    fn live_rows(&mut self, root: &Arc<LiveDir>, hold: bool) -> Vec<LiveRow> {
        let mut rows = Vec::new();
        let size = root.size_by(self.metric);
        self.live_into(root, 0, size, hold, &mut rows);
        rows
    }

    fn live_into(&mut self, d: &Arc<LiveDir>, depth: u16, parent_size: u64, hold: bool, rows: &mut Vec<LiveRow>) {
        rows.push(LiveRow::Dir { dir: d.clone(), depth, parent_size });
        if !self.live_open.contains(&(Arc::as_ptr(d) as usize)) {
            return;
        }
        // Show the largest files of each open folder; listing 100k files every frame isn't useful.
        const MAX_FILES: usize = 200;
        let m = self.metric;
        let size = d.size_by(m);
        let (mut dirs, mut files, total_files) = {
            let k = d.kids.lock().unwrap();
            let mut idx: Vec<usize> = (0..k.files.len()).collect();
            if idx.len() > MAX_FILES {
                let of = |f: &scan::LiveFile| m.live().pick(f.size, f.alloc, f.flags);
                idx.select_nth_unstable_by(MAX_FILES, |&a, &b| of(&k.files[b]).cmp(&of(&k.files[a])));
                idx.truncate(MAX_FILES);
            }
            let files: Vec<(Box<str>, u64, i64)> =
                idx.iter().map(|&i| (k.files[i].name.clone(), m.live().pick(k.files[i].size, k.files[i].alloc, k.files[i].flags), k.files[i].modified)).collect();
            (k.dirs.clone(), files, k.files.len())
        };
        let key = Arc::as_ptr(d) as usize;
        match self.live_order.get(&key).filter(|_| hold) {
            // Keep the previous order; anything new goes at the end.
            Some(prev) => {
                let known: HashSet<usize> = prev.iter().map(|c| Arc::as_ptr(c) as usize).collect();
                let mut ordered = prev.clone();
                ordered.extend(dirs.into_iter().filter(|c| !known.contains(&(Arc::as_ptr(c) as usize))));
                dirs = ordered;
            }
            None => dirs.sort_by_cached_key(|c| std::cmp::Reverse(c.size_by(m))),
        }
        self.live_order.insert(key, dirs.clone());
        files.sort_by(|a, b| b.1.cmp(&a.1));
        for c in &dirs {
            self.live_into(c, depth + 1, size, hold, rows);
        }
        for (name, fsize, modified) in files {
            rows.push(LiveRow::File { name, size: fsize, modified, depth: depth + 1, parent_size: size });
        }
        if total_files > MAX_FILES {
            rows.push(LiveRow::More { count: total_files - MAX_FILES, depth: depth + 1 });
        }
    }

    fn live_panel(&mut self, ui: &mut egui::Ui, live: Arc<LiveDir>) {
        self.header(ui, false);
        let hold = ui.rect_contains_pointer(ui.available_rect_before_wrap());
        let rows = self.live_rows(&live, hold);
        let mut toggled = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for (k, row) in rows[range.clone()].iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let stripe = (range.start + k) % 2 == 1;
                match row {
                    LiveRow::Dir { dir, depth, parent_size } => {
                        let key = Arc::as_ptr(dir) as usize;
                        let line = LineView {
                            depth: *depth,
                            is_dir: true,
                            open: self.live_open.contains(&key),
                            name: &dir.name,
                            size: dir.size_by(self.metric),
                            parent_size: *parent_size,
                            files: dir.files.load(Ordering::Relaxed),
                            modified: dir.modified.load(Ordering::Relaxed),
                            busy: !dir.done.load(Ordering::Acquire),
                            color: Color32::GRAY,
                            dim: false,
                            badge: false,
                            sys: false,
                        };
                        self.paint_line(ui, rect, &line, false, resp.hovered(), stripe);
                        if resp.clicked() {
                            toggled = Some(key);
                        }
                    }
                    LiveRow::File { name, size, modified, depth, parent_size } => {
                        let line = LineView {
                            depth: *depth,
                            is_dir: false,
                            open: false,
                            name,
                            size: *size,
                            parent_size: *parent_size,
                            files: 1,
                            modified: *modified,
                            busy: false,
                            color: ext_color(&scan::ext_of(name).to_lowercase(), usize::MAX, self.view().tile_style),
                            dim: false,
                            badge: false,
                            sys: false,
                        };
                        self.paint_line(ui, rect, &line, false, resp.hovered(), stripe);
                    }
                    LiveRow::More { count, depth } => {
                        let x = rect.left() + 4.0 + *depth as f32 * INDENT + 35.0;
                        ui.painter().text(
                            pos2(x, rect.center().y),
                            Align2::LEFT_CENTER,
                            format!("… and {} smaller files", group(*count as u64)),
                            FontId::proportional(13.0),
                            ui.visuals().weak_text_color(),
                        );
                    }
                }
            }
        });
        if let Some(k) = toggled {
            if !self.live_open.remove(&k) {
                self.live_open.insert(k);
            }
        }
    }

    // ---------- extension list ----------

    fn ext_panel(&mut self, ui: &mut egui::Ui) {
        self.app_parts_panel(ui);
        let total: u64 = self.shown_tree().map(|t| t.size).unwrap_or(0).max(1);
        if self.shown.is_some() {
            ui.weak("Matching files only");
        }
        if self.highlight_ext.any_picked() && ui.small_button("Clear highlight").clicked() {
            self.highlight_ext.clear();
        }
        let mut toggle = None;
        let mut menu_pick = None;
        let font = FontId::proportional(13.0);
        let (hdr, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
        let w = hdr.width();
        let strong = ui.visuals().strong_text_color();
        for (x, align, t) in [
            (hdr.left() + 30.0, Align2::LEFT_CENTER, "Type"),
            (hdr.left() + w - 110.0, Align2::RIGHT_CENTER, "Size"),
            (hdr.left() + w - 60.0, Align2::RIGHT_CENTER, "%"),
            (hdr.right() - 4.0, Align2::RIGHT_CENTER, "Files"),
        ] {
            ui.painter().text(pos2(x, hdr.center().y), align, t, font.clone(), strong);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        // In "Show matches only" the list covers just the matches, like the maps.
        let exts = match &mut self.shown {
            Some(s) => std::mem::take(&mut s.exts),
            None => std::mem::take(&mut self.exts),
        };
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, exts.len(), |ui, range| {
            for (k, e) in exts[range.clone()].iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let on = self.highlight_ext.is_picked(&e.ext);
                let vis = ui.visuals().clone();
                if on {
                    ui.painter().rect_filled(rect, 2.0, vis.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 2.0, vis.widgets.hovered.weak_bg_fill);
                } else if (range.start + k) % 2 == 1 && self.view().stripes {
                    ui.painter().rect_filled(rect, 0.0, vis.faint_bg_color);
                }
                let c = self.colors[&e.ext];
                let sw = Rect::from_min_size(pos2(rect.left() + 4.0, rect.center().y - 6.0), vec2(4.0, 12.0));
                ui.painter().rect_filled(sw, 1.0, c);
                let icon = Rect::from_min_size(pos2(rect.left() + 11.0, rect.center().y - 8.0), vec2(16.0, 16.0));
                self.icons.paint(ui, icon, false, &e.ext, c);
                let name = if e.ext.is_empty() { "(none)".to_string() } else { format!(".{}", e.ext) };
                let tc = if on { vis.selection.stroke.color } else { vis.text_color() };
                let clip = Rect::from_min_max(pos2(rect.left() + 30.0, rect.top()), pos2(rect.right() - 175.0, rect.bottom()));
                ui.painter()
                    .with_clip_rect(clip.intersect(ui.clip_rect()))
                    .text(pos2(clip.left(), rect.center().y), Align2::LEFT_CENTER, name, font.clone(), tc);
                let cy = rect.center().y;
                ui.painter().text(pos2(rect.right() - 110.0, cy), Align2::RIGHT_CENTER, scan::human(e.bytes), font.clone(), tc);
                let pct = format!("{:.1}", e.bytes as f64 * 100.0 / total as f64);
                ui.painter().text(pos2(rect.right() - 60.0, cy), Align2::RIGHT_CENTER, pct, font.clone(), vis.weak_text_color());
                ui.painter().text(pos2(rect.right() - 4.0, cy), Align2::RIGHT_CENTER, group(e.files), font.clone(), vis.weak_text_color());
                let resp = resp.on_hover_text("Click to highlight in the treemap, right-click for more");
                if resp.clicked() {
                    toggle = Some(e.ext.clone());
                }
                resp.context_menu(|ui| {
                    if let Some(a) = Self::ext_menu(ui, &e.ext, on) {
                        menu_pick = Some((a, e.ext.clone()));
                    }
                });
            }
        });
        match &mut self.shown {
            Some(s) => s.exts = exts,
            None => self.exts = exts,
        }
        if let Some((a, ext)) = menu_pick {
            self.ext_action(a, ext);
        }
        if let Some(t) = toggle
            && (self.highlight_ext.is_picked(&t) || self.premium(crate::licence::Feature::Filters))
        {
            // Ctrl/⌘-click adds to the types picked; a plain click picks just this one.
            if ui.input(|i| i.modifiers.command) {
                self.highlight_ext.toggle(&t);
            } else {
                self.highlight_ext.only(&t);
            }
        }
    }


    // ---------- right-hand panel ----------

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        self.insights_header(ui);
        ui.separator();
        match self.side_tab {
            SideTab::Types => self.ext_panel(ui),
            SideTab::Sizes => self.sizes_panel(ui),
            SideTab::Changes => self.changes_panel(ui),
            SideTab::Duplicates => self.dupes_panel(ui),
            SideTab::Sequences => self.sequences_panel(ui),
        }
    }

    /// Histogram of file sizes in the zoomed folder; clicking a bar filters the map to that range.
    fn sizes_panel(&mut self, ui: &mut egui::Ui) {
        let Some(tree) = self.shown_tree() else { return };
        let kinds = self.filter.kinds;
        let Some(zroot) = tree.at(&self.zoom) else { return };
        if self.hist.as_ref().is_none_or(|h| h.0 != self.zoom || h.1 != kinds) {
            fn walk(n: &Node, kinds: u16, b: &mut [(u64, u64); 9]) {
                if n.is_dir {
                    n.children.iter().for_each(|c| walk(c, kinds, b));
                } else if kinds == 0 || kinds & categories::of(&n.name).bit() != 0 {
                    let i = SIZE_BUCKETS.iter().position(|&(lo, hi, _)| n.size >= lo && (hi == 0 || n.size < hi)).unwrap_or(0);
                    b[i].0 += 1;
                    b[i].1 += n.size;
                }
            }
            let mut b = [(0, 0); 9];
            walk(zroot, kinds, &mut b);
            self.hist = Some((self.zoom.clone(), kinds, b));
        }
        let b = self.hist.as_ref().unwrap().2;
        ui.label(egui::RichText::new(format!("File sizes in {}", zroot.name)).strong());
        if kinds != 0 {
            ui.weak("Only the kinds picked under Show.");
        }
        ui.weak("Click a bar to show only that size range on the map.");
        let bytes_c = Color32::from_rgb(90, 140, 225);
        let files_c = Color32::from_gray(150);
        ui.horizontal(|ui| {
            for (c, t) in [(bytes_c, "space used"), (files_c, "number of files")] {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, 2.0, c);
                ui.weak(t);
                ui.add_space(8.0);
            }
        });
        ui.add_space(4.0);
        let max_bytes = b.iter().map(|x| x.1).max().unwrap_or(0).max(1) as f32;
        let max_files = b.iter().map(|x| x.0).max().unwrap_or(0).max(1) as f32;
        let font = FontId::proportional(13.0);
        let mut pick = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, &(lo, hi, label)) in SIZE_BUCKETS.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                let on = self.filter.larger == lo && self.filter.smaller == hi && (lo > 0 || hi > 0);
                let vis = ui.visuals();
                if on {
                    ui.painter().rect_filled(rect, 3.0, vis.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 3.0, vis.widgets.hovered.weak_bg_fill);
                }
                let tc = if on { vis.selection.stroke.color } else { vis.text_color() };
                let p = ui.painter();
                p.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, label, font.clone(), tc);
                let (files, bytes) = b[i];
                let info = format!("{} files · {}", group(files), scan::human(bytes));
                p.text(pos2(rect.right() - 6.0, rect.top() + 4.0), Align2::RIGHT_TOP, info, font.clone(), vis.weak_text_color());
                let w = rect.width() - 12.0;
                let bar = Rect::from_min_size(rect.left_top() + vec2(6.0, 22.0), vec2(w * bytes as f32 / max_bytes, 9.0));
                p.rect_filled(bar, 2.0, bytes_c);
                let bar = Rect::from_min_size(rect.left_top() + vec2(6.0, 33.0), vec2(w * files as f32 / max_files, 5.0));
                p.rect_filled(bar, 2.0, files_c);
                if resp.clicked() {
                    pick = Some(if on { (0, 0) } else { (lo, hi) });
                }
            }
        });
        if let Some((lo, hi)) = pick
            && ((lo, hi) == (0, 0) || self.premium(crate::licence::Feature::Filters))
        {
            self.filter.larger = lo;
            self.filter.smaller = hi;
        }
    }

    /// Whether map tiles of online-only files are drawn faded: at Size: Logical, with the
    /// setting on, in a scan with such files, and no Stored filter (which already picks them).
    pub(crate) fn cloud_fade_on(&self) -> bool {
        self.view().cloud_fade && self.metric == Metric::Logical && self.filter.stored == 0 && self.tree.as_ref().is_some_and(|t| t.flags & scan::store::NOT_LOCAL != 0)
    }

    /// Where a premium operation starts: false (and the licence prompt) when it needs a
    /// licence. Work already running is never checked again.
    pub(crate) fn premium(&mut self, f: crate::licence::Feature) -> bool {
        self.licence.begin(f).is_some()
    }

    fn save_snapshot(&mut self) {
        if !self.premium(crate::licence::Feature::Snapshots) {
            return;
        }
        let Some(tree) = &self.tree else { return };
        let label: String = tree.name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let name = format!("Filescape {} {}.dmsnap", label.trim_matches('_'), chrono::Local::now().format("%Y-%m-%d %H%M"));
        let dialog = dialogs::Dialog::new().add_filter("Filescape snapshot", &["dmsnap"]).set_file_name(name);
        self.ask_path(dialog, dialogs::Pick::Save, |app, f| {
            let Some(tree) = &app.tree else { return };
            app.snap_msg = Some(match snapshot::save(&f, &app.scanned_path, tree) {
                Ok(()) => format!("Saved {}", f.display()),
                Err(e) => format!("Couldn't save the snapshot: {e}"),
            });
        });
    }

    fn load_snapshot(&mut self) {
        let d = dialogs::Dialog::new().add_filter("Filescape snapshot", &["dmsnap"]);
        self.ask_path(d, dialogs::Pick::File, |app, f| app.load_snapshot_from(f));
    }

    fn load_snapshot_from(&mut self, f: PathBuf) {
        if !self.premium(crate::licence::Feature::Snapshots) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(snapshot::load(&f).map_err(|e| format!("Couldn't open {}: {e}", f.display())));
        });
        self.snap_rx = Some(rx);
        self.snap_msg = None;
    }

    /// Compare with a saved scan: totals and the biggest changes, newest first.
    fn changes_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("💾 Save snapshot…").on_hover_text("Save this scan so a later scan can be compared with it").clicked() {
                self.save_snapshot();
            }
            if ui.button("📂 Compare with snapshot…").clicked() {
                self.load_snapshot();
            }
            if self.snapshot.is_some() && ui.button("Stop comparing").clicked() {
                self.snapshot = None;
                self.diff = None;
                if self.color_mode == ColorMode::Change {
                    self.color_mode = ColorMode::Type;
                }
                self.paint_gen += 1;
            }
        });
        if self.snap_rx.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Opening snapshot…");
            });
        }
        if let Some(m) = &self.snap_msg {
            ui.label(m);
        }
        let (Some(snap), Some(tree)) = (&self.snapshot, &self.tree) else {
            ui.add_space(8.0);
            ui.label("Save a snapshot of this scan, then later scan again and compare with it to see what is new, what was deleted and what grew.");
            return;
        };
        ui.add_space(4.0);
        ui.label(format!("Compared with {} as it was on {}.", snap.root.display(), fmt_time(snap.taken)));
        if !same_path(&snap.root, &self.scanned_path) {
            ui.colored_label(ui.visuals().warn_fg_color, "That snapshot is of a different folder.");
        }
        let m = self.diff_metric;
        let (then, now) = (snap.tree.size_by(m), tree.size_by(m));
        let delta = now as i64 - then as i64;
        ui.strong(format!("Then {}  ·  now {}  ·  {}", scan::human(then), scan::human(now), signed(delta)));
        if m != self.metric {
            ui.weak("Compared by logical size: this snapshot was saved by an older version, which didn't record sizes on disk.");
        } else {
            ui.weak(format!("Compared by {}.", m.label().to_lowercase()));
        }
        let Some(diff) = self.diff.clone() else { return };
        let changes = &diff.1;
        let count = |f: &dyn Fn(&Change) -> bool| changes.iter().filter(|c| f(c)).count() as u64;
        let (new, gone) = (count(&|c| c.old == 0 && c.path.is_some()), count(&|c| c.path.is_none()));
        let (grew, shrank) = (count(&|c| c.old > 0 && c.new > c.old), count(&|c| c.path.is_some() && c.new < c.old));
        ui.label(format!("{} new · {} deleted · {} grew · {} shrank", group(new), group(gone), group(grew), group(shrank)));
        if self.color_mode != ColorMode::Change && ui.button("Color the map by change").clicked() {
            self.color_mode = ColorMode::Change;
            self.paint_gen += 1;
        }
        ui.add_space(4.0);
        let font = FontId::proportional(13.0);
        let mut clicked = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, changes.len(), |ui, range| {
            for (k, c) in changes[range.clone()].iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let vis = ui.visuals().clone();
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 2.0, vis.widgets.hovered.weak_bg_fill);
                } else if (range.start + k) % 2 == 1 && self.settings.stripes {
                    ui.painter().rect_filled(rect, 0.0, vis.faint_bg_color);
                }
                let (tag, color) = if c.path.is_none() {
                    ("deleted", Color32::from_rgb(70, 150, 225))
                } else if c.old == 0 {
                    ("new", Color32::from_rgb(235, 90, 70))
                } else if c.new > c.old {
                    ("", Color32::from_rgb(240, 150, 50))
                } else {
                    ("", Color32::from_rgb(70, 150, 225))
                };
                let icon = Rect::from_min_size(pos2(rect.left() + 4.0, rect.center().y - 8.0), vec2(16.0, 16.0));
                self.icons.paint(ui, icon, c.is_dir, scan::ext_of(&c.name), Color32::GRAY);
                let right = rect.right() - 4.0;
                let cy = rect.center().y;
                let amount = signed(c.delta());
                ui.painter().text(pos2(right, cy), Align2::RIGHT_CENTER, &amount, font.clone(), color);
                let clip = Rect::from_min_max(pos2(rect.left() + 24.0, rect.top()), pos2(right - 90.0, rect.bottom()));
                let p = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
                let mut x = clip.left();
                if !tag.is_empty() {
                    let g = p.layout_no_wrap(tag.to_string(), FontId::proportional(11.0), color);
                    let w = g.size().x;
                    p.galley(pos2(x, cy - g.size().y / 2.0), g, color);
                    x += w + 6.0;
                }
                p.text(pos2(x, cy), Align2::LEFT_CENTER, &c.name, font.clone(), vis.text_color());
                let tip = format!("{}\nwas {}, now {}", c.name, scan::human(c.old), scan::human(c.new));
                if resp.on_hover_text(tip).clicked() {
                    clicked = c.path.clone();
                }
            }
        });
        if let Some(p) = clicked {
            self.select_full(p);
        }
    }

    fn start_dupes(&mut self) {
        if !self.premium(crate::licence::Feature::Duplicates) {
            return;
        }
        let Some(tree) = &self.tree else { return };
        // Matched by logical size, whatever the map shows. Files only in the cloud are left out:
        // reading them to compare would download them.
        fn walk(n: &Node, min: u64, path: &mut Vec<u32>, disk: &mut PathBuf, out: &mut Vec<dupes::Candidate>, skipped: &mut (u64, u64)) {
            for (i, c) in n.children.iter().enumerate() {
                path.push(i as u32);
                disk.push(&*c.name);
                if c.is_dir {
                    walk(c, min, path, disk, out, skipped);
                } else if c.logical >= min && c.flags & scan::store::NOT_LOCAL != 0 {
                    skipped.0 += 1;
                    skipped.1 += c.logical;
                } else if c.logical >= min {
                    out.push(dupes::Candidate { tree_path: path.clone(), path: disk.clone(), size: c.logical });
                }
                disk.pop();
                path.pop();
            }
        }
        let mut cands = Vec::new();
        let mut skipped = (0, 0);
        walk(tree, self.dup_min.max(1), &mut Vec::new(), &mut self.scanned_path.clone(), &mut cands, &mut skipped);
        self.dup_skipped = skipped;
        let progress = Arc::new(dupes::Progress::default());
        let (tx, rx) = mpsc::channel();
        let p = progress.clone();
        std::thread::spawn(move || {
            let _ = tx.send(dupes::find(cands, &p));
        });
        self.dup_job = Some(DupJob { progress, rx });
        self.dup_groups.clear();
        self.dup_rows.clear();
        self.dup_done = false;
    }

    /// "12 files only in the cloud weren't compared".
    fn dup_skipped_note(&self, ui: &mut egui::Ui) {
        let (files, bytes) = self.dup_skipped;
        if files > 0 {
            let n = if files == 1 { "1 file".to_string() } else { format!("{} files", group(files)) };
            ui.weak(format!("☁ {n} only in the cloud ({}) weren't compared, so as not to download them.", scan::human(bytes)))
                .on_hover_text("Download them with your cloud app (for example \"Make available offline\") and search again to include them.");
        }
    }

    fn dupes_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Files of at least");
            size_edit(ui, &mut self.dup_min);
        });
        if let Some(j) = &self.dup_job {
            let (read, total) = (j.progress.read.load(Ordering::Relaxed), j.progress.to_read.load(Ordering::Relaxed));
            let frac = if total > 0 { read as f32 / total as f32 } else { 0.0 };
            let text = format!("Comparing files… {} of {}", scan::human(read), scan::human(total));
            ui.add(egui::ProgressBar::new(frac.min(1.0)).text(text));
            if ui.button("Cancel").clicked() {
                j.progress.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        if ui.button("🔍 Find duplicates").on_hover_text("Reads the files to compare their contents").clicked() {
            self.start_dupes();
            return;
        }
        if self.dup_groups.is_empty() {
            ui.add_space(8.0);
            ui.label(if self.dup_done {
                "No duplicates found."
            } else {
                "Finds files with exactly the same contents. Files are first matched by size, so only possible duplicates are read."
            });
            if self.dup_done {
                self.dup_skipped_note(ui);
            }
            if ui.link("How duplicates are found").clicked() {
                self.help.show_topic(topics::DUPLICATES_HOW);
            }
            return;
        }
        let wasted: u64 = self.dup_groups.iter().map(|g| g.wasted()).sum();
        ui.strong(format!("{} sets of duplicates · {} could be freed", group(self.dup_groups.len() as u64), scan::human(wasted)));
        self.dup_skipped_note(ui);
        if ui.checkbox(&mut self.dupes_only, "Show only duplicates on the map").changed() {
            self.paint_gen += 1;
        }
        let font = FontId::proportional(13.0);
        let mut clicked = None;
        let groups = std::mem::take(&mut self.dup_groups);
        let rows = std::mem::take(&mut self.dup_rows);
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for &(gi, fi) in &rows[range] {
                let g = &groups[gi];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let vis = ui.visuals().clone();
                let cy = rect.center().y;
                match fi {
                    None => {
                        ui.painter().rect_filled(rect, 0.0, vis.faint_bg_color);
                        let t = format!("{} copies · {} each · {} extra", g.files.len(), scan::human(g.size), scan::human(g.wasted()));
                        ui.painter().text(pos2(rect.left() + 4.0, cy), Align2::LEFT_CENTER, t, font.clone(), vis.strong_text_color());
                    }
                    Some(fi) => {
                        let f = &g.files[fi];
                        let selected = self.selected.as_deref() == Some(&f.tree_path[..]);
                        if selected {
                            ui.painter().rect_filled(rect, 2.0, vis.selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 2.0, vis.widgets.hovered.weak_bg_fill);
                        }
                        let name = f.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let icon = Rect::from_min_size(pos2(rect.left() + 14.0, cy - 8.0), vec2(16.0, 16.0));
                        self.icons.paint(ui, icon, false, scan::ext_of(&name), Color32::GRAY);
                        let shown = f.path.strip_prefix(&self.scanned_path).unwrap_or(&f.path).shown();
                        let tc = if selected { vis.selection.stroke.color } else { vis.text_color() };
                        let clip = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top()), pos2(rect.right() - 4.0, rect.bottom()));
                        ui.painter().with_clip_rect(clip.intersect(ui.clip_rect())).text(
                            pos2(clip.left(), cy),
                            Align2::LEFT_CENTER,
                            shown,
                            font.clone(),
                            tc,
                        );
                        if resp.on_hover_text(f.path.shown()).clicked() {
                            clicked = Some(f.tree_path.clone());
                        }
                    }
                }
            }
        });
        self.dup_groups = groups;
        self.dup_rows = rows;
        if let Some(p) = clicked {
            self.select_full(p);
        }
    }

    // ---------- sunburst ----------

    fn sunburst_panel(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let Some(tree) = self.shown_tree() else { return };
        let back = self.shown_back();
        let carrying = egui::DragAndDrop::has_payload_of_type::<browser::DragItems>(ui.ctx());
        if tree.at(&self.zoom).is_none() {
            self.zoom.clear();
        }
        let zroot = tree.at(&self.zoom).unwrap();
        if self.sun.as_ref().is_none_or(|c| c.zoom != self.zoom) {
            let segs = sunburst::layout(zroot, 6, 0.003);
            self.sun = Some(SunCache { zoom: self.zoom.clone(), segs });
        }
        // Taken out while drawing (a drop below needs `self`), put back at the end.
        let sun = self.sun.take().unwrap();
        let segs = &sun.segs;
        let rect = resp.rect;
        let center = rect.center();
        let radius = (rect.width().min(rect.height()) / 2.0 - 10.0).max(30.0);
        let rings = segs.iter().map(|s| s.ring).max().unwrap_or(1);
        let hole = radius * 0.17;
        let ring_w = (radius - hole) / rings as f32;
        let r_in = |ring: u16| hole + (ring - 1) as f32 * ring_w;
        let backdrop = if ui.visuals().dark_mode { Color32::from_gray(30) } else { Color32::from_gray(236) };
        painter.rect_filled(rect, 0.0, backdrop);

        // Files carried in from elsewhere don't make the map "hovered", so follow the pointer itself.
        let pointer = resp.hover_pos().or_else(|| ui.ctx().pointer_latest_pos().filter(|_| carrying && resp.contains_pointer()));
        let in_hole = pointer.is_some_and(|p| (p - center).length() < hole);
        let hover = pointer.and_then(|p| {
            let d = p - center;
            let r = d.length();
            if r < hole || r > radius {
                return None;
            }
            let ring = ((r - hole) / ring_w) as u16 + 1;
            let a = sunburst::angle_of(d.x, d.y);
            segs.iter().position(|s| s.ring == ring && a >= s.a0 && a < s.a1)
        });

        let fade = self.cloud_fade_on();
        let filtering = self.filter.active() || self.dupes_only;
        let need_full = self.dupes_only || self.color_mode == ColorMode::Change;
        let hits = self.current_hits();
        let mut mesh = egui::Mesh::default();
        let mut abs = self.zoom.clone();
        let zl = abs.len();
        let mut colors = Vec::with_capacity(segs.len());
        for (i, s) in segs.iter().enumerate() {
            let n = zroot.at(&s.path).unwrap();
            abs.truncate(zl);
            abs.extend_from_slice(&s.path);
            // Duplicates and changes are recorded against the whole scan.
            let full = match (&back, need_full) {
                (Some(b), true) => b.to_full(&abs),
                _ => abs.clone(),
            };
            let mut c = match (n.is_dir, self.color_mode) {
                // Folders take the hue of the top-level folder they're in, darker further out.
                (true, ColorMode::Type) => {
                    // (shifted a little by the second level, so a view dominated by one folder isn't one color)
                    let second = s.path.get(1).map_or(0.0, |&i| (i % 7) as f32 * 0.045);
                    let hue = (s.path[0] as f32 * 0.618_034 + 0.08 + second).fract();
                    Hsva::new(hue, 0.4, (0.82 - 0.07 * (s.ring - 1) as f32).max(0.4), 1.0).into()
                }
                // A folder's newest file says little about the folder; keep folders neutral so files stand out.
                (true, ColorMode::Age) => Color32::from_gray((110.0 - 8.0 * (s.ring - 1) as f32).max(60.0) as u8),
                (true, ColorMode::Change) => self.node_color(n, &full).gamma_multiply(0.75),
                (false, _) if fade => cloud_fade(self.node_color(n, &full), n.flags),
                (false, _) => self.node_color(n, &full),
            };
            if n.is_dir {
                // Highlight: folders holding matches keep their colour, the rest fade.
                if filtering && self.shown.is_none() {
                    let has = hits.as_ref().is_none_or(|h| h.at(&full).is_some());
                    c = c.gamma_multiply(if has { 0.85 } else { 0.15 });
                }
            } else if self.dupes_only && !self.dup_set.contains(&full) {
                c = Color32::from_gray(45);
            } else if self.filter.active() && !self.filter.matches_in(n, self.in_app(&abs)) {
                // Hidden, as on the treemap.
                c = Color32::from_gray(45);
            } else if self.highlight_ext.active() && !self.highlight_ext.shows(n.ext()) {
                c = c.gamma_multiply(0.2);
            }
            if Some(i) == hover {
                c = lighten(c, 0.3);
            }
            colors.push(c);
            add_arc(&mut mesh, center, r_in(s.ring), r_in(s.ring) + ring_w, s.a0, s.a1, c);
        }
        painter.add(mesh);

        // Names on segments with room for them.
        if self.view().show_labels && ring_w >= 14.0 {
            let font = FontId::proportional(11.0);
            for (s, &c) in segs.iter().zip(&colors) {
                let rm = r_in(s.ring) + ring_w / 2.0;
                let span = s.a1 - s.a0;
                if rm * span < 40.0 {
                    continue;
                }
                let n = zroot.at(&s.path).unwrap();
                let tc = if luma(c) > 140.0 { Color32::from_black_alpha(220) } else { Color32::from_white_alpha(235) };
                let g = painter.layout_no_wrap(n.name.to_string(), font.clone(), tc);
                let (w, h) = (g.size().x, g.size().y);
                let a = (s.a0 + s.a1) / 2.0;
                let (sin, cos) = (a.sin().abs(), a.cos().abs());
                // The text is horizontal: check it fits along the arc and across the ring.
                if w * cos + h * sin <= rm * span * 0.9 && w * sin + h * cos <= ring_w - 2.0 {
                    let pos = center + vec2(a.sin(), -a.cos()) * rm - vec2(w, h) / 2.0;
                    painter.galley(pos, g, tc);
                }
            }
        }

        // Middle: the folder being shown; click it to go up a level.
        let mid = if in_hole && !self.zoom.is_empty() { Color32::from_gray(80) } else { Color32::from_gray(55) };
        painter.circle_filled(center, hole - 1.0, mid);
        // Shorten the name until it fits inside the circle.
        let font = FontId::proportional(13.0);
        let mut name = zroot.name.to_string();
        let fits = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x <= hole * 1.7;
        if !fits(&name) {
            let mut chars: Vec<char> = name.chars().collect();
            while chars.len() > 1 && !fits(&format!("{}…", chars.iter().collect::<String>())) {
                chars.pop();
            }
            name = format!("{}…", chars.iter().collect::<String>());
        }
        painter.text(center - vec2(0.0, 8.0), Align2::CENTER_CENTER, name, font, Color32::WHITE);
        painter.text(center + vec2(0.0, 9.0), Align2::CENTER_CENTER, scan::human(zroot.size), FontId::proportional(12.0), Color32::LIGHT_GRAY);

        // Outline the selection (or its nearest shown ancestor), and the other items selected
        // with it in the file manager.
        let picked = self.picked_paths();
        for sel in self.selected.iter().chain(picked.iter().take(500)).filter(|s| s.starts_with(&self.zoom)) {
            let rel = &sel[zl..];
            if let Some(s) = segs.iter().filter(|s| rel.starts_with(&s.path)).max_by_key(|s| s.path.len()) {
                let pts = arc_outline(center, r_in(s.ring), r_in(s.ring) + ring_w, s.a0, s.a1);
                painter.add(egui::Shape::closed_line(pts, Stroke::new(2.0, self.view().selection_color)));
            }
        }

        // A drag that starts on a selected segment carries the selection.
        if resp.drag_started_by(egui::PointerButton::Primary) && !self.map_in_dock {
            let origin = ui.input(|i| i.pointer.press_origin());
            let at = origin.and_then(|p| {
                let d = p - center;
                let r = d.length();
                if r < hole || r > radius {
                    return None;
                }
                let ring = ((r - hole) / ring_w) as u16 + 1;
                let a = sunburst::angle_of(d.x, d.y);
                segs.iter().find(|s| s.ring == ring && a >= s.a0 && a < s.a1)
            });
            if let Some(seg) = at {
                let mut abs = self.zoom.clone();
                abs.extend_from_slice(&seg.path);
                let chosen = self.chosen();
                if chosen.iter().any(|c| *c == abs) {
                    let dirs = chosen.iter().map(|c| tree.at(c).is_some_and(|n| n.is_dir)).collect();
                    let size = chosen.iter().map(|c| tree.at(c).map(|n| n.size)).sum();
                    let items = chosen.iter().map(|c| self.full_path(c)).collect();
                    resp.dnd_set_drag_payload(browser::DragItems(items, dirs, size));
                }
            }
        }
        // Carrying files over a segment: its folder (or the one holding the file) takes them;
        // over the middle, the folder shown.
        if carrying && !self.map_in_dock && (hover.is_some() || in_hole) {
            let mut abs = self.zoom.clone();
            let mut outline = None;
            if let Some(i) = hover {
                let mut seg = &segs[i];
                if !zroot.at(&seg.path).is_some_and(|n| n.is_dir) {
                    // The folder segment holding the file, one ring in.
                    let parent = &seg.path[..seg.path.len() - 1];
                    match segs.iter().find(|s| s.path == parent) {
                        Some(p) => seg = p,
                        None => seg = &segs[i],
                    }
                }
                abs.extend_from_slice(&seg.path);
                if tree.at(&abs).is_some_and(|n| !n.is_dir) {
                    abs.pop();
                } else {
                    outline = Some(arc_outline(center, r_in(seg.ring), r_in(seg.ring) + ring_w, seg.a0, seg.a1));
                }
            }
            let dest = self.full_path(&abs);
            let drop = self.area_drop(ui, Rect::NOTHING, &dest);
            let dark = ui.visuals().dark_mode;
            if let Some(look) = self.offered().filter(|l| l.accepts()).filter(|_| self.view().drag_look != settings::DragLook::System) {
                let c = look.colour(dark);
                match outline {
                    Some(pts) => {
                        painter.add(egui::Shape::closed_line(pts, Stroke::new(2.5, c)));
                    }
                    None => {
                        painter.circle_stroke(center, hole - 1.0, Stroke::new(2.5, c));
                    }
                }
            }
            if let Some((items, dest, op)) = drop {
                self.transfer(items, dest, op == dnd::DropOp::Copy);
            }
        }

        let prev_status = self.hover_status.take();
        let child = hover.map(|i| segs[i].path[0]);
        let mut zoom_to = wheel_zoom(&mut self.wheel, ui, resp.hovered(), &tree, &self.zoom, child);
        let mut select = None;
        if let Some(i) = hover {
            let mut abs = self.zoom.clone();
            abs.extend_from_slice(&segs[i].path);
            self.hover_status = Some(self.hover_text(&abs));
            let is_dir = tree.at(&abs).is_some_and(|n| n.is_dir);
            if resp.double_clicked() {
                if !is_dir {
                    abs.pop();
                }
                zoom_to = Some(abs);
            } else if resp.clicked() {
                select = Some(abs);
            }
        } else if in_hole {
            self.hover_status = Some(format!("{}  ·  click to go up a level", self.full_path(&self.zoom).display()));
            if resp.clicked() && !self.zoom.is_empty() {
                zoom_to = Some(self.zoom[..zl - 1].to_vec());
            }
        }
        // Backspace (the map clicked last, or under the pointer) goes up a level too.
        let keys = !ui.ctx().egui_wants_keyboard_input() && !self.dialog.open && if self.map_in_dock { !self.files.focused } else { !self.browser_has_keys() };
        let up_key = keys && ui.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Backspace));
        if (resp.secondary_clicked() || up_key) && !self.zoom.is_empty() {
            zoom_to = Some(self.zoom[..zl - 1].to_vec());
        }
        if zoom_to.is_some() || select.is_some() || self.hover_status != prev_status {
            ui.ctx().request_repaint();
        }
        self.sun = Some(sun);
        if let Some(z) = zoom_to {
            self.zoom = z;
        }
        if let Some(p) = select {
            self.select(p);
        }
    }

    // ---------- treemap ----------

    /// How navigation feels, from the settings.
    fn feel(&self) -> Feel {
        let v = self.view();
        // DIRMAP_SLOWMO=N slows every animation N times, for checking them frame by frame.
        let slow = std::env::var("DIRMAP_SLOWMO").ok().and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.0).max(0.01);
        Feel { smooth: v.smooth_zoom, sensitivity: v.zoom_sensitivity as f64, speed: v.anim_speed as f64 / slow }
    }

    /// Lighting and effects for the treemap shader, from the settings.
    fn look(&self) -> Look {
        let v = self.view();
        let sh = Shading::new(v);
        Look {
            ambient: sh.ambient,
            diffuse: sh.diffuse,
            gain: sh.gain,
            sun: sh.light,
            grid: sh.grid,
            lighting: v.lighting,
            light_level: v.light_level.factor(),
            bevel: v.depth_effect,
            soft: v.tile_style == TileStyle::Modern,
        }
    }

    /// Give the map new colouring inputs when anything that changes tile colours has changed.
    fn update_map_paint(&mut self) {
        use std::hash::{Hash, Hasher};
        if self.colors_style != self.view().tile_style {
            self.pick_colors();
            self.paint_gen += 1;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let fade = self.cloud_fade_on();
        (self.paint_gen, &self.highlight_ext, &self.filter, self.dupes_only, self.color_mode, self.view().treemap_key(), fade, self.zoom_app()).hash(&mut h);
        crate::apps::prefs().recognise.hash(&mut h);
        self.shown.as_ref().map(|s| Arc::as_ptr(&s.tree) as usize).hash(&mut h);
        let hits = self.current_hits();
        hits.as_ref().map(|h| Arc::as_ptr(h) as usize).hash(&mut h);
        let key = h.finish();
        if self.map_paint == Some(key) {
            return;
        }
        self.map_paint = Some(key);
        let filtering = self.filter.active();
        let mode = self.color_mode;
        // In "Show matches only" tiles have paths in the filtered tree; duplicates and changes
        // are recorded against the whole scan.
        let back = self.shown_back().filter(|_| self.dupes_only || mode == ColorMode::Change);
        let colors: Arc<HashMap<String, Color32>> = Arc::new(self.colors.clone());
        let diff = self.diff.clone();
        let filter = self.filter.clone();
        let dupes_only = self.dupes_only;
        let dup_set = self.dup_set.clone();
        let highlight = self.highlight_ext.clone();
        // Files inside an application count as the app's: one colour for the whole app (unless
        // the view is inside it, to see what it's made of), and the Applications kind.
        let app_tree = self.shown_tree();
        let zoom_app = self.zoom_app();
        let app_color = self.app_color();
        let colorize: mapview::Colorizer = Arc::new(move |n: &Node, abs: &[u32]| {
            let app = app_tree.as_deref().and_then(|t| crate::apps::app_on_path(t, abs)).map(|k| &abs[..=k]);
            let whole_app = app.is_some_and(|a| zoom_app.as_deref().is_none_or(|z| z != a));
            let full;
            let abs = match &back {
                Some(b) => {
                    full = b.to_full(abs);
                    &full[..]
                }
                None => abs,
            };
            if dupes_only && !dup_set.contains(abs) {
                return None;
            }
            let c = match mode {
                ColorMode::Type if whole_app => app_color,
                ColorMode::Type => {
                    let ext = n.ext();
                    match colors.get(ext) {
                        Some(&c) => c,
                        None => colors.get(&ext.to_lowercase()).copied().unwrap_or(Color32::GRAY),
                    }
                }
                ColorMode::Age => age_color(n.modified),
                ColorMode::Change => match diff.as_deref().and_then(|(d, _)| d.at(abs)) {
                    Some(d) => change_color(d.old, n.size),
                    None => Color32::from_gray(95),
                },
            };
            // Highlight mode: what doesn't match is hidden (left as empty background), so the
            // matches stand out in their places.
            if filtering && !filter.matches_in(n, app.is_some()) {
                return None;
            }
            let c = if fade { cloud_fade(c, n.flags) } else { c };
            let fill = if highlight.active() && !highlight.shows(n.ext()) { c.gamma_multiply(0.15) } else { c };
            Some((fill, c))
        });
        // Matches too small to draw would vanish into their folder's blended patch; light the
        // patch up instead, in the colour of the most common matching type.
        let hidden: Option<mapview::HiddenFill> = hits.filter(|_| !dupes_only).map(|hits| {
            let mark = match (mode, hits.main_ext().and_then(|e| self.colors.get(e))) {
                (ColorMode::Type, Some(&c)) => lighten(c, 0.12),
                _ => Color32::from_rgb(255, 214, 90),
            };
            let f: mapview::HiddenFill = Arc::new(move |_: &Node, abs: &[u32], from: usize| {
                hits.at(abs).filter(|h| h.any_from(from)).map(|_| mark)
            });
            f
        });
        let background = if filtering || dupes_only {
            Color32::from_gray(24)
        } else if self.view().tile_style == TileStyle::Modern {
            Color32::BLACK
        } else {
            Color32::from_gray(45)
        };
        let v = self.view();
        let cushion = Cushion { height: v.height as f64, scale: v.scale as f64 };
        let look = self.look();
        self.map.set_paint(Paint { key, colorize, hidden, cushion, background, look });
    }

    /// Modern style: outline the folders that make up what's on screen (the subfolders of the
    /// deepest folder that holds the whole view) and tag each big enough with its name and size,
    /// as the website's map does. Returns the on-screen rectangle of the one under the pointer.
    fn folder_tags(&mut self, painter: &egui::Painter, tree: &Node, root: &[u32], bounds: Rect, hover: Option<&[u32]>) -> Option<Rect> {
        self.map_tags.clear();
        let zroot = tree.at(root)?;
        // The deepest folder holding the whole view: follow the path under the view's centre.
        let (rel, _) = self.map.hit(tree, bounds, bounds.center())?;
        let mut depth = 0;
        for k in (0..rel.len()).rev() {
            if !zroot.at(&rel[..k]).is_some_and(|n| n.is_dir) {
                continue;
            }
            let covers = k == 0 || self.map.locate(tree, &rel[..k]).map(|r| self.map.to_screen(bounds, &r)).is_some_and(|r| r.expand(1.0).contains_rect(bounds));
            if covers {
                depth = k;
                break;
            }
        }
        let folder = zroot.at(&rel[..depth])?;
        let hover = hover.filter(|h| h.len() > depth && h[..depth] == rel[..depth]).map(|h| h[depth]);
        let p = painter.with_clip_rect(bounds.intersect(painter.clip_rect()));
        let font = FontId::monospace(11.0);
        let mut path = rel[..depth].to_vec();
        let mut hovered = None;
        for (i, c) in folder.children.iter().enumerate().take(400) {
            if !c.is_dir {
                continue;
            }
            path.push(i as u32);
            let r = self.map.locate(tree, &path).map(|r| self.map.to_screen(bounds, &r));
            path.pop();
            let Some(r) = r.filter(|r| r.intersects(bounds) && r.width() >= 2.0 && r.height() >= 2.0) else { continue };
            if hover == Some(i as u32) {
                hovered = Some(r);
            } else {
                p.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_black_alpha(140)), egui::StrokeKind::Inside);
            }
            let vis = r.intersect(bounds);
            let app = crate::apps::node_is_app(c);
            // An application shown whole: its own icon in the middle, when there's room.
            if app && vis.width() >= 72.0 && vis.height() >= 72.0 && !self.map.in_transition() {
                let side = (vis.width().min(vis.height()) * 0.4).clamp(32.0, 128.0);
                let mut abs = root.to_vec();
                abs.extend_from_slice(&path);
                abs.push(i as u32);
                let full = self.full_path(&abs);
                let at = Rect::from_center_size(vis.center() - vec2(0.0, 10.0), vec2(side, side));
                let ctx = p.ctx().clone();
                self.icons.paint_app_on(&ctx, &p, at, &full, c.modified);
            }
            if vis.width() < 90.0 || vis.height() < 28.0 {
                continue;
            }
            let label = if app {
                format!("{}  {}", crate::apps::shown_name(&c.name, crate::apps::Bundle::App.code()), scan::human(c.size))
            } else {
                format!("{}/  {}", c.name, scan::human(c.size))
            };
            let g = p.layout_no_wrap(label, font.clone(), Color32::WHITE);
            let w = (g.size().x + 14.0).min(vis.width() - 12.0);
            let tag = Rect::from_min_size(pos2(vis.left() + 6.0, vis.bottom() - 28.0), vec2(w, 20.0));
            // Nearly opaque, so small bright tiles behind don't show through the text.
            p.rect_filled(tag, 5.0, Color32::from_rgba_unmultiplied(4, 5, 6, 235));
            let mut abs = root.to_vec();
            abs.extend_from_slice(&path);
            abs.push(i as u32);
            self.map_tags.push((tag, abs));
            p.with_clip_rect(tag.intersect(p.clip_rect())).galley(pos2(tag.left() + 7.0, tag.center().y - g.size().y / 2.0), g, Color32::WHITE);
        }
        hovered
    }

    fn treemap_panel(&mut self, ui: &mut egui::Ui) -> Option<egui::Response> {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let bounds = resp.rect;
        let Some(tree) = self.shown_tree() else { return None };
        if tree.at(&self.zoom).is_none() {
            self.zoom.clear();
        }
        let ctx = ui.ctx().clone();
        let feel = self.feel();
        self.update_map_paint();
        // Kept in view first when the map changes shape.
        let pin = self.checked_focus_lock(&tree);
        self.map.set_focus_hints(pin.as_deref(), self.selected.as_deref());
        self.map.sync(&ctx, &tree, &self.zoom, bounds, &feel);
        self.follow_tick(&ctx, &tree, bounds);

        // ---- input: everything goes through the one camera ----
        // egui may run a frame twice (a discarded sizing pass) with the same input; act on it once.
        let first_pass = ctx.current_pass_index() == 0;
        let pointer = resp.hover_pos();
        let typing = ctx.egui_wants_keyboard_input();
        // The help window has its own Back and Forward.
        let help_hovered = self.help.hovered;
        // The keys go to the map unless the file manager was clicked last; the side buttons go to
        // whichever is under the pointer.
        let keys = !typing && !self.dialog.open && if self.map_in_dock { resp.hovered() || !self.files.focused } else { !self.browser_has_keys() };
        // Backspace goes up a level, as it does in the list. In the dock only once the map was
        // clicked last: until then the list has it.
        let up_key = keys && (!self.map_in_dock || !self.files.focused) && ui.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Backspace));
        let fm = if self.map_in_dock { None } else { self.browser.rect };
        // The document tile under the pointer, if its pages are known: Shift+wheel turns them.
        let page_hover = self.map_hover.as_ref().map(|abs| self.full_path(abs)).filter(|p| self.tile_prev.pages.count(p).is_some_and(|c| c.0 > 1));
        let mut page_wheel = 0.0f64;
        let (wheel, pinch, back, forward, home, plus, minus, page_keys) = ui.input(|i| {
            let side = !help_hovered && !self.dialog.open && !i.pointer.hover_pos().is_some_and(|p| fm.is_some_and(|r| r.contains(p)));
            let mut wheel = 0.0f64;
            for e in &i.raw.events {
                if let egui::Event::MouseWheel { delta, unit, modifiers, .. } = e {
                    // Ctrl+wheel arrives as a pinch zoom below on most platforms; don't count it twice.
                    if modifiers.ctrl || modifiers.command {
                        continue;
                    }
                    // Shift+wheel over a document's tile turns its pages (sideways scrolling,
                    // which Shift makes of the wheel on some systems, counts too).
                    if (modifiers.shift || i.modifiers.shift) && page_hover.is_some() {
                        let d = if delta.y.abs() >= delta.x.abs() { delta.y } else { delta.x };
                        page_wheel -= match unit {
                            egui::MouseWheelUnit::Point => d as f64 / camera::NOTCH_POINTS,
                            egui::MouseWheelUnit::Line => d as f64,
                            egui::MouseWheelUnit::Page => d as f64,
                        };
                        continue;
                    }
                    wheel += match unit {
                        egui::MouseWheelUnit::Point => delta.y as f64 / camera::NOTCH_POINTS,
                        egui::MouseWheelUnit::Line => delta.y as f64,
                        egui::MouseWheelUnit::Page => delta.y as f64 * 4.0,
                    };
                }
            }
            let alt = i.modifiers.alt;
            (
                wheel,
                i.zoom_delta() as f64,
                (side && i.pointer.button_pressed(egui::PointerButton::Extra1)) || (keys && alt && i.key_pressed(egui::Key::ArrowLeft)),
                (side && i.pointer.button_pressed(egui::PointerButton::Extra2)) || (keys && alt && i.key_pressed(egui::Key::ArrowRight)),
                keys && i.key_pressed(egui::Key::Home),
                keys && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                keys && i.key_pressed(egui::Key::Minus),
                // ← and → turn the selected document tile's pages.
                if keys && !alt && !i.modifiers.command && !i.modifiers.ctrl { (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)) } else { (false, false) },
            )
        });
        // Once a frame (the map can be laid out more than once in a frame with the same input).
        if first_pass && self.tile_prev.pages.claim_input(ctx.cumulative_frame_nr()) {
            if let Some(path) = &page_hover
                && page_wheel != 0.0
            {
                let steps = self.tile_prev.pages.wheel(path, page_wheel);
                for _ in 0..steps.unsigned_abs().min(50) {
                    self.tile_prev.pages.act(path, if steps > 0 { tilepages::Act::Next } else { tilepages::Act::Prev });
                }
            }
            if page_keys.0 || page_keys.1 {
                if let Some(path) = self.selected.as_ref().map(|abs| self.full_path(abs)).filter(|p| self.tile_prev.pages.count(p).is_some()) {
                    self.tile_prev.pages.act(&path, if page_keys.0 { tilepages::Act::Prev } else { tilepages::Act::Next });
                }
            }
        }
        // ↑ and ↓ step through the selected tile's folder, in the file manager's order.
        if first_pass && keys && !self.map_in_dock && !self.files.look.open && self.browse.claim_map_keys(ctx.cumulative_frame_nr()) {
            let step = ui.input(|i| {
                let plain = !i.modifiers.alt && !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.shift;
                if !plain {
                    None
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    Some(browse::Step::Next)
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    Some(browse::Step::Prev)
                } else {
                    None
                }
            });
            if let Some(step) = step {
                self.browse_step(browse::Src::Map, step);
            }
        }
        if let Some(p) = pointer.filter(|_| first_pass) {
            let mut amount = wheel * camera::NOTCH * feel.sensitivity;
            if (pinch - 1.0).abs() > 1e-6 {
                amount += pinch.ln() * feel.sensitivity.sqrt();
            }
            if amount != 0.0 {
                self.map.zoom_wheel(&tree, amount, p, bounds, &feel);
            }
            // Zooming while moving the pointer: the point under the pointer *now* stays put.
            self.map.follow_pointer(p, bounds);
        }
        if first_pass && (plus || minus) {
            let at = pointer.unwrap_or(bounds.center());
            let dir = if plus { 1.0 } else { -1.0 };
            self.map.zoom_wheel(&tree, dir * camera::NOTCH * 2.0 * feel.sensitivity, at, bounds, &feel);
        }
        // A drag that starts on a selected tile carries the selection, like a drag in the file
        // manager; anywhere else it pans.
        if first_pass && resp.drag_started_by(egui::PointerButton::Primary) && !self.map_in_dock && !self.map.dragging {
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some((rel, _)) = origin.and_then(|p| self.map.hit(&tree, bounds, p)) {
                let mut abs = self.map.root().unwrap_or(&[]).to_vec();
                abs.extend_from_slice(&rel);
                let chosen = self.chosen();
                if !abs.is_empty() && chosen.iter().any(|c| *c == abs) {
                    let dirs = chosen.iter().map(|c| tree.at(c).is_some_and(|n| n.is_dir)).collect();
                    let size = chosen.iter().map(|c| tree.at(c).map(|n| n.size)).sum();
                    let items = chosen.iter().map(|c| self.full_path(c)).collect();
                    resp.dnd_set_drag_payload(browser::DragItems(items, dirs, size));
                }
            }
        }
        let carrying = egui::DragAndDrop::has_payload_of_type::<browser::DragItems>(&ctx);
        // Carrying files over the map: the folder under the pointer (or the one holding the file
        // under it) takes them.
        if carrying && !self.map_in_dock && resp.contains_pointer() && !self.map.in_transition() {
            let at = ctx.pointer_latest_pos().filter(|p| bounds.contains(*p));
            if let Some((rel, _)) = at.and_then(|p| self.map.hit(&tree, bounds, p)) {
                let mut abs = self.map.root().unwrap_or(&[]).to_vec();
                abs.extend_from_slice(&rel);
                if tree.at(&abs).is_some_and(|n| !n.is_dir) {
                    abs.pop();
                }
                let rect = self.map.screen_rect_of(&tree, bounds, &abs).map(|r| r.intersect(bounds)).unwrap_or(bounds);
                let dest = self.full_path(&abs);
                if let Some((items, dest, op)) = self.area_drop(ui, rect, &dest) {
                    if first_pass {
                        self.transfer(items, dest, op == dnd::DropOp::Copy);
                    }
                }
            }
        }
        // Drag to pan (left or middle button). A drag never selects.
        if (resp.dragged_by(egui::PointerButton::Primary) && !carrying) || resp.dragged_by(egui::PointerButton::Middle) {
            self.map.dragging = true;
            if first_pass {
                self.map.pan(resp.drag_delta(), bounds);
            }
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if self.map.dragging {
            self.map.dragging = false;
            let v = ui.input(|i| i.pointer.velocity());
            self.map.release(v, &feel);
        } else if resp.hovered() && !self.map.camera.is_full() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        let mut select = None;
        // A document tile's page arrows and counter (drawn last frame) take their clicks.
        let on_page_ctl = pointer.and_then(|p| self.tile_prev.pages.control_at(p));
        // A sound or video tile's play button and seek bar likewise.
        let on_media = if on_page_ctl.is_none() { pointer.and_then(|p| self.tile_media_at(p)) } else { None };
        if (on_page_ctl.is_some() || on_media.is_some()) && !self.map.dragging {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Modern style: a folder's name tag opens that folder.
        let on_tag = pointer.and_then(|p| self.map_tags.iter().find(|(r, _)| r.contains(p)).map(|(_, path)| path.clone()));
        if on_tag.is_some() && !self.map.dragging {
            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if let Some(c) = on_page_ctl.filter(|_| resp.clicked() || resp.double_clicked()) {
            if first_pass {
                match c.act {
                    tilepages::Act::Jump => self.tile_prev.pages.start_jump(&c.path, c.rect),
                    tilepages::Act::Menu => {
                        let open = self.tile_prev.pages.menu.as_ref().is_some_and(|m| m.0 == c.path);
                        self.tile_prev.pages.menu = if open { None } else { Some((c.path.clone(), c.abs.clone(), c.rect)) };
                    }
                    tilepages::Act::RenderShader => crate::shaderrun::start(&c.path, Vec::new()),
                    act => {
                        self.tile_prev.pages.act(&c.path, act);
                    }
                }
            }
        } else if let Some(c) = on_media.filter(|_| resp.clicked() || resp.double_clicked()) {
            if first_pass && let Some(at) = pointer {
                self.tile_media_click(&ctx, &c, at);
            }
        } else if let Some(path) = on_tag.filter(|_| first_pass && resp.clicked() && !self.map.in_transition()) {
            if path.len() > self.zoom.len() && path.starts_with(&self.zoom) {
                self.zoom = path;
            } else {
                self.map.frame_path(&tree, &path, &feel);
            }
        } else if first_pass && (resp.clicked() || resp.double_clicked()) && !self.map.in_transition() {
            if let Some(p) = resp.interact_pointer_pos() {
                if let Some((rel, rect)) = self.map.hit(&tree, bounds, p) {
                    let mut abs = self.map.root().unwrap_or(&[]).to_vec();
                    abs.extend_from_slice(&rel);
                    if resp.double_clicked() {
                        // Into the folder that holds the tile (or the folder itself), animated. A
                        // file directly in the folder on screen is framed instead.
                        let n = tree.at(&abs).unwrap();
                        let mut z = abs.clone();
                        if !n.is_dir {
                            z.pop();
                        }
                        if z.len() > self.zoom.len() {
                            self.zoom = z;
                        } else {
                            let _ = rect;
                            self.map.frame_path(&tree, &abs, &feel);
                        }
                    } else {
                        select = Some(abs);
                    }
                }
            }
        }
        if first_pass {
            if (resp.secondary_clicked() && !self.map_in_dock) || up_key {
                self.map.zoom_out(&tree, &feel);
            }
            if back {
                self.map.back(&tree, &feel);
            }
            if forward {
                self.map.forward(&tree, &feel);
            }
            if home {
                self.map.reset(&feel);
            }
        }
        if let Some(z) = self.map.take_root_request() {
            self.zoom = z;
            self.map.sync(&ctx, &tree, &self.zoom, bounds, &feel);
        }

        // ---- draw ----
        let look = self.look();
        let frame = self.map.render(&painter, &tree, bounds, pointer, &look, &feel);
        let root = self.map.root().unwrap_or(&[]).to_vec();
        let zroot = tree.at(&root).unwrap_or(&tree);

        let modern = self.view().tile_style == TileStyle::Modern;
        // Zoomed-in tiles big enough show what's in the file; their names go on the preview.
        let previewed = self.draw_tile_previews(&painter, &tree, &root, bounds, frame.hover.as_ref().map(|h| &h.0[..]));
        // Tiles with room for a name (asked for once a frame: it moves the names' fading on).
        let cloud_marks = self.view().cloud_icons && tree.flags & scan::store::NOT_LOCAL != 0;
        // Room kept clear of names in the top right corner for the cloud mark.
        let marked = |r: Rect, n: &Node| cloud_marks && !n.is_dir && n.flags & scan::store::NOT_LOCAL != 0 && r.width() >= 30.0 && r.height() >= 20.0;
        let name_clip = |r: Rect, n: &Node, inset: f32| {
            let c = r.shrink(inset);
            if marked(r, n) { Rect::from_min_max(c.min, pos2((r.right() - 24.0).max(c.left()), c.bottom())) } else { c }
        };
        let all_labels: Vec<(Rect, Vec<u32>, f32)> = if self.view().show_labels || cloud_marks {
            self.map.labels(bounds).into_iter().take(2500).map(|(r, l, a)| (r, l.path.clone(), a)).collect()
        } else {
            Vec::new()
        };
        // Modern: name and size written straight on the tile, as on the website.
        let density = self.files.prefs.map_density;
        let view_size = zroot.size.max(1);
        // How far down each named tile its writing goes (the kind icon sits under it).
        let mut named: HashMap<Vec<u32>, f32> = HashMap::new();
        if self.view().show_labels && modern {
            let (min_w, min_h) = density.name_min();
            let labels: Vec<(Rect, Vec<u32>, f32)> =
                all_labels.iter().filter(|(r, path, _)| r.width() >= min_w && r.height() >= min_h && !previewed.contains(path)).cloned().collect();
            let name_font = FontId::monospace(12.0);
            let size_font = FontId::monospace(11.0);
            for (r, path, a) in labels {
                let Some(n) = zroot.at(&path) else { continue };
                let mut abs = root.clone();
                abs.extend_from_slice(&path);
                // Dark text on light tiles, light text on dark ones (Age and Change colours).
                let c = self.node_color(n, &abs);
                let lum = (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0;
                let ink = if lum > 0.42 { Color32::from_rgb(10, 10, 12) } else { Color32::WHITE };
                let p = painter.with_clip_rect(name_clip(r, n, 2.0).intersect(painter.clip_rect()));
                let at = r.min + vec2(6.0, 6.0);
                p.text(at, Align2::LEFT_TOP, &*n.name, name_font.clone(), ink.gamma_multiply(0.86 * a));
                let sized = density.size_min().is_some_and(|h| r.height() >= h);
                named.insert(path.clone(), if sized { 36.0 } else { 21.0 });
                if sized {
                    let mut size = scan::human(n.size);
                    if density.shares() {
                        size.push_str(&format!(" · {}", viz::share(n.size, view_size)));
                    }
                    p.text(at + vec2(0.0, 15.0), Align2::LEFT_TOP, size, size_font.clone(), ink.gamma_multiply(0.64 * a));
                }
            }
        }
        // Modern: the folders that make up the view outlined, each with a dark name tag.
        if !modern || self.map.in_transition() {
            self.map_tags.clear();
        }
        let hover_group = if modern && !self.map.in_transition() { self.folder_tags(&painter, &tree, &root, bounds, frame.hover.as_ref().map(|h| &h.0[..])) } else { None };

        // File names on tiles with room for them, fading in with size.
        if self.view().show_labels && !modern {
            for &(r, ref path, a) in &all_labels {
                if previewed.contains(path) {
                    continue;
                }
                let Some(n) = zroot.at(path) else { continue };
                // Bigger tiles get bigger names, so zooming in helps.
                let font = FontId::proportional((r.width().min(r.height() * 2.0) / 10.0 / density.classic_scale()).clamp(11.0, 17.0));
                if density == viz::MapDensity::Minimal && (r.width() < 110.0 || r.height() < 30.0) {
                    continue;
                }
                let p = painter.with_clip_rect(name_clip(r, n, 1.0).intersect(painter.clip_rect()));
                let at = r.min + vec2(3.0, 2.0);
                // White text on a dark chip reads on any tile, however it's coloured or lit.
                let name = p.layout_no_wrap(n.name.to_string(), font.clone(), Color32::WHITE);
                let sa = if density.size_min().is_none() { 0.0 } else { a * mapview_smooth(font.size * 2.4, font.size * 2.9, r.height()) };
                let size = (sa > 0.02).then(|| p.layout_no_wrap(scan::human(n.size), font.clone(), Color32::WHITE));
                let w = name.size().x.max(size.as_ref().map_or(0.0, |g| g.size().x));
                let h = name.size().y + size.as_ref().map_or(0.0, |g| g.size().y * sa);
                let chip = Rect::from_min_size(at - vec2(2.0, 1.0), vec2(w + 4.0, h + 2.0));
                named.insert(path.clone(), chip.bottom() - r.top());
                p.rect_filled(chip, 3.0, Color32::from_black_alpha((120.0 * a) as u8));
                p.galley_with_override_text_color(at, name.clone(), Color32::from_white_alpha(245).gamma_multiply(a));
                if let Some(g) = size {
                    p.galley_with_override_text_color(at + vec2(0.0, name.size().y), g, Color32::from_white_alpha(215).gamma_multiply(sa));
                }
            }
        }

        // A small icon for the kind of file on tiles too far away to show what's in them.
        self.draw_kind_icons(&painter, zroot, &root, bounds, &named);

        // A cloud in the top right corner of files that aren't (all) on this computer, as in the
        // lists: online only, or partly downloaded (half-filled cloud).
        if cloud_marks {
            for &(r, ref path, a) in &all_labels {
                if previewed.contains(path) {
                    continue;
                }
                let Some(n) = zroot.at(path).filter(|n| marked(r, n)) else { continue };
                let icon = if n.flags & scan::store::ONLINE_ONLY != 0 { crate::kit::icons::Icon::Cloud } else { crate::kit::icons::Icon::CloudHalf };
                let at = Rect::from_min_size(pos2(r.right() - 22.0, r.top() + 4.0), vec2(18.0, 18.0));
                let p = painter.with_clip_rect(r.shrink(1.0).intersect(painter.clip_rect()));
                // On a dark disc so it reads on any tile colour, like the names' chips.
                p.circle_filled(at.center(), 9.5, Color32::from_black_alpha((130.0 * a) as u8));
                crate::kit::icons::paint(&p, at.shrink(2.5), icon, Color32::from_white_alpha(235).gamma_multiply(a));
            }
        }

        // Outline the selection (or the nearest ancestor big enough to see), at any zoom, and
        // the other items selected with it in the file manager.
        if !self.map.in_transition() {
            let picked = self.picked_paths();
            let main = self.selected.clone();
            let all = self.selected.iter().chain(picked.iter().take(500));
            let colour = self.view().selection_color;
            for sel in all.filter(|s| s.starts_with(&root)) {
                let rel = &sel[root.len()..];
                let rects = treemap::ancestors(zroot, self.map.camera.world(), rel);
                // The nearest ancestor big enough to see; never the whole folder on show, which
                // would just frame the map.
                if let Some(r) = rects.iter().skip(1).rev().map(|r| self.map.to_screen(bounds, r)).find(|r| r.width() >= 3.0 && r.height() >= 3.0) {
                    let p = painter.with_clip_rect(bounds);
                    if main.as_ref() == Some(sel) && r.width() >= 8.0 && r.height() >= 8.0 {
                        // The clicked item: a ring with a dark edge either side, so it stands out
                        // on light and dark tiles alike, and a faint wash inside.
                        p.rect_filled(r.shrink(2.0), 0.0, colour.gamma_multiply(0.10));
                        p.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_black_alpha(150)), egui::StrokeKind::Inside);
                        p.rect_stroke(r.shrink(1.0), 0.0, Stroke::new(2.5, colour), egui::StrokeKind::Inside);
                        p.rect_stroke(r.shrink(3.5), 0.0, Stroke::new(1.0, Color32::from_black_alpha(110)), egui::StrokeKind::Inside);
                    } else {
                        p.rect_stroke(r, 0.0, Stroke::new(2.0, colour), egui::StrokeKind::Inside);
                    }
                }
            }
        }

        let prev_status = self.hover_status.take();
        self.map_hover = frame.hover.as_ref().map(|(rel, _)| {
            let mut abs = root.clone();
            abs.extend_from_slice(rel);
            abs
        });
        if let Some((rel, _)) = &frame.hover {
            // The folder around the hovered tile: faintly, or in Modern the tagged folder it's in.
            if let Some(r) = hover_group {
                painter.with_clip_rect(bounds).rect_stroke(r, 0.0, Stroke::new(1.5, Color32::from_white_alpha(230)), egui::StrokeKind::Inside);
            } else if let Some((_, parent)) = rel.split_last() {
                if let Some(pr) = self.map.locate(&tree, parent).filter(|_| !parent.is_empty()) {
                    let stroke = Stroke::new(1.0, Color32::from_white_alpha(110));
                    painter.with_clip_rect(bounds).rect_stroke(self.map.to_screen(bounds, &pr), 0.0, stroke, egui::StrokeKind::Inside);
                }
            }
            let mut abs = root.clone();
            abs.extend_from_slice(rel);
            self.hover_status = Some(self.hover_text(&abs));
        }
        // Zoomed in: say how far, and how to get back, in the bottom left corner.
        let zoom = self.map.camera.zoom();
        if zoom > 1.05 && !self.map_in_dock {
            let text = format!("×{:.1}  ·  Home for the whole view", zoom);
            let font = FontId::proportional(11.5);
            let g = painter.layout_no_wrap(text, font, Color32::WHITE);
            let chip = Rect::from_min_size(bounds.left_bottom() + vec2(8.0, -8.0 - g.size().y - 6.0), g.size() + vec2(14.0, 6.0));
            painter.rect_filled(chip, 4.0, Color32::from_black_alpha(150));
            painter.galley_with_override_text_color(chip.min + vec2(7.0, 3.0), g, Color32::from_white_alpha(225));
        }
        self.draw_focus_lock(ui, &painter, &tree, bounds, zoom > 1.05 && !self.map_in_dock);
        if std::env::var_os("DIRMAP_PROFILE").is_some() {
            let text = format!(
                "{} · zoom ×{:.1} · frame {:.2} ms CPU · last build {:.1} ms",
                self.map.backend.name(),
                self.map.camera.zoom(),
                self.map.frame_cpu_ms,
                self.map.last_build_ms
            );
            painter.text(bounds.right_bottom() - vec2(6.0, 6.0), Align2::RIGHT_BOTTOM, text, FontId::monospace(11.0), Color32::WHITE);
        }
        if select.is_none() {
            select = self.tile_prev.pages.pending_select.take();
        }
        let selecting = select.is_some();
        if let Some(p) = select {
            self.select(p);
        }
        // The status bar was drawn before this panel, so repaint when what it should say has changed.
        if frame.animating || selecting || self.map.labels_fading() || self.hover_status != prev_status {
            ctx.request_repaint();
        }
        Some(resp)
    }

    // ---------- scan screen ----------

    fn scan_screen(&mut self, ui: &mut egui::Ui) {
        let job = self.job.as_ref().unwrap();
        let live = job.live.clone();
        let finishing = job.progress.finishing.load(Ordering::Relaxed);
        let show_tree = self.view().live_tree;
        scan_progress(ui, job, show_tree);
        if show_tree && !finishing {
            ui.add_space(6.0);
            self.live_panel(ui, live);
        }
    }
}

/// Per-pixel cushion shading (van Wijk & van de Wetering), with WinDirStat's knobs.
pub(crate) struct Shading {
    pub(crate) ambient: f32,
    pub(crate) diffuse: f32,
    pub(crate) gain: f32,
    pub(crate) light: [f32; 3],
    pub(crate) grid: Option<Color32>,
}

impl Shading {
    pub(crate) fn new(s: &Settings) -> Self {
        let (lx, ly, lz) = (s.light_x, s.light_y, 10.0f32);
        let len = (lx * lx + ly * ly + lz * lz).sqrt();
        let ambient = 1.0 - s.cushion.clamp(0.0, 1.0);
        Self {
            ambient,
            diffuse: 1.0 - ambient,
            // Normalise so the average tile keeps the same brightness however strong the
            // shading is (0.826 is the average light at the default cushion setting).
            gain: s.brightness / 0.6 * 0.826 / (ambient + (1.0 - ambient) * 0.8),
            light: [lx / len, ly / len, lz / len],
            grid: s.show_grid.then_some(s.grid_color),
        }
    }

    /// The original CPU renderer, kept for the before/after benchmark.
    #[cfg(test)]
    pub(crate) fn paint(&self, pixels: &mut [Color32], stride: usize, t: &Tile, c: Color32) {
        let height = pixels.len() / stride;
        let r = t.rect;
        let (x0, x1) = (r.min.x.round().max(0.0) as usize, (r.max.x.round() as usize).min(stride));
        let (y0, y1) = (r.min.y.round().max(0.0) as usize, (r.max.y.round() as usize).min(height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let [s0, s1, s2, s3] = t.surface;
        let (cr, cg, cb) = (c.r() as f32 * self.gain, c.g() as f32 * self.gain, c.b() as f32 * self.gain);
        let [lx, ly, lz] = self.light;
        for y in y0..y1 {
            let ny = -(2.0 * s1 * (y as f32 + 0.5) + s3);
            let row = &mut pixels[y * stride + x0..y * stride + x1];
            for (k, p) in row.iter_mut().enumerate() {
                let nx = -(2.0 * s0 * ((x0 + k) as f32 + 0.5) + s2);
                let cosa = ((nx * lx + ny * ly + lz) / (nx * nx + ny * ny + 1.0).sqrt()).clamp(0.0, 1.0);
                let f = self.ambient + self.diffuse * cosa;
                *p = Color32::from_rgb((cr * f).min(255.0) as u8, (cg * f).min(255.0) as u8, (cb * f).min(255.0) as u8);
            }
        }
        if let Some(g) = self.grid {
            pixels[y0 * stride + x0..y0 * stride + x1].fill(g);
            for y in y0..y1 {
                pixels[y * stride + x0] = g;
            }
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "settings", &self.settings);
        eframe::set_value(storage, "settings_page", &self.dialog.tab);
        eframe::set_value(storage, "last_update_check", &self.licence.update.checked_at);
        eframe::set_value(storage, "custom_filter", &self.custom.prefs);
        eframe::set_value(storage, "files", &self.files.to_save());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.stop_unseen_media();
        let view_theme = self.view().theme;
        if self.applied_theme != Some(view_theme) {
            self.view().apply_theme(&ctx);
            self.applied_theme = Some(view_theme);
        }
        // Interface size: the setting drives egui's zoom, and Ctrl +/− (which egui handles)
        // updates the setting, so either way it's kept between runs.
        let scale = self.view().ui_scale.clamp(0.5, 3.0);
        if self.applied_scale.is_none_or(|a| (a - scale).abs() > 1e-3) {
            ctx.set_zoom_factor(scale);
            self.applied_scale = Some(scale);
        } else if !self.dialog.open && (ctx.zoom_factor() - scale).abs() > 1e-3 {
            self.settings.ui_scale = (ctx.zoom_factor() * 100.0).round() / 100.0;
            self.applied_scale = Some(self.settings.ui_scale);
        }
        scan::set_decimal_units(self.view().units == settings::SizeUnits::Decimal);
        self.settings.apply_previews();
        scan::set_shown_metric(self.metric);

        self.drag_out(&ctx);
        self.drag_frame(&ctx);
        self.help_keys(&ctx);
        let about = help::AboutInfo { renderer: self.renderer, elevated: elevate::is_elevated() };
        if let Some(help::Action::ApplyFilter(p)) = self.help.ui(&ctx, &about) {
            self.set_custom(&p);
        }
        self.help_regions.clear();
        // A link in a preview to a file a project uses: show it in Files, or in Storage Analysis
        // when that's where the preview is.
        if let Some(p) = preview::take_show(&ctx)
            && let (Some(dir), Some(name)) = (p.parent(), p.file_name())
        {
            let from = self.files.prefs.workspace;
            self.set_workspace(Workspace::Files);
            self.files.reveal(dir.to_path_buf(), vec![name.to_string_lossy().into()]);
            if from == Workspace::Analysis {
                self.set_workspace(Workspace::Analysis);
            }
        }

        self.licence.tick(&ctx);
        self.licence.update_tick(&ctx, self.settings.check_updates);
        self.cloud_ask_ui(&ctx);
        self.explain_window(&ctx);
        self.eject_poll(&ctx);
        self.eject_window(&ctx);
        self.licence.prompt(&ctx);
        if std::mem::take(&mut self.licence.ui.open_settings) {
            self.dialog.open_licensing(&self.settings);
        }
        let env = settings::Env { current: &self.settings, scanned: self.scanned_with.as_ref(), renderer: self.renderer };
        if let settings::Outcome::Apply = self.dialog.show(&ctx, &mut self.licence, &env) {
            if self.dialog.draft.admin != self.settings.admin {
                elevate::save_mode(self.dialog.draft.admin);
                self.admin_prompt = false;
            }
            let metric = self.dialog.draft.size_metric;
            if self.dialog.draft.cloud_mounts != self.settings.cloud_mounts {
                crate::cloud::warm(true); // look for mounted drives again before the next scan
            }
            self.settings = self.dialog.draft.clone();
            self.rows = None;
            self.set_metric(metric);
        }
        if let Some(t) = self.dialog.help_request.take() {
            self.help.show_topic(t);
        }
        if std::mem::take(&mut self.dialog.restart_as_admin) {
            self.restart_as_admin(&ctx);
        }
        self.admin_question(&ctx);
        self.backup_reminder(&ctx);
        self.workspace_keys(&ctx);
        let analysis = self.files.prefs.workspace == Workspace::Analysis;
        // Shortcuts that act on the scan only work where the scan is on screen.
        if analysis {
            self.tree_shortcuts(&ctx);
        }
        self.transfers_poll(&ctx);
        self.ops_ui(&ctx);
        self.poll_dialogs(&ctx);

        if let Some(rx) = &self.drives_rx {
            match rx.try_recv() {
                Ok((d, wsl, phones)) => {
                    self.drives = d;
                    self.phones = phones;
                    self.wsl = wsl;
                    self.drives_rx = None;
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if let Some(rx) = &self.space_rx {
            match rx.try_recv() {
                Ok(fresh) => {
                    for (root, total, free, data) in fresh {
                        if let Some(d) = self.drives.iter_mut().find(|d| d.root == root) {
                            (d.total, d.free) = (total, free);
                            if data.is_some() {
                                d.info.data = data;
                            }
                        }
                    }
                    self.space_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => self.space_rx = None,
            }
        }
        if self.space_at.elapsed() > Duration::from_secs(30) {
            self.refresh_space();
        }
        // Scanning a whole drive: its used space gives an estimate of how far along we are.
        // Checked every frame because the drive list may arrive after the scan starts.
        if let Some(job) = self.job.as_mut().filter(|j| j.expected.is_none()) {
            job.expected = self.drives.iter().find(|d| same_path(&d.root, &job.root)).map(|d| d.content()).filter(|&u| u > 0);
        }

        // Collect a finished scan.
        if let Some(job) = &self.job {
            if let Ok((tree, exts)) = job.rx.try_recv() {
                let job = self.job.take().unwrap();
                if !job.progress.cancel.load(Ordering::Relaxed) {
                    let unreadable = job.progress.take_unreadable();
                    let mut tree = tree;
                    let same_rules = job_rules(true, self.scanned_with.as_ref(), &self.settings).scan_key() == job.with.scan_key();
                    if job.merge && same_rules && self.tree.is_some() && job.root.starts_with(&self.scanned_path) {
                        if job.metric != self.metric {
                            scan::set_metric(&mut tree, self.metric);
                        }
                        self.merge_scan(job.root, tree, unreadable);
                    } else {
                        self.finish_scan(job.root, tree, exts, job.started.elapsed().as_secs_f32(), job.metric, job.with, unreadable);
                        // The watch that ran through the walk carries on with the result.
                        if let Some(mut w) = job.watch {
                            w.arm(self.scanned_at, &ctx);
                            self.live = Some(w);
                        }
                    }
                } else {
                    std::thread::spawn(move || drop(tree));
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }

        // Changes made since the scan (a download landing, a file deleted elsewhere).
        self.live_poll(&ctx);

        // A snapshot finished loading, or a duplicate search finished.
        if let Some(rx) = &self.snap_rx {
            match rx.try_recv() {
                Ok(Ok(snap)) => {
                    self.snap_rx = None;
                    self.snapshot = Some(snap);
                    self.compare();
                    self.side_tab = SideTab::Changes;
                }
                Ok(Err(e)) => {
                    self.snap_rx = None;
                    self.snap_msg = Some(e);
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if let Some(job) = &self.dup_job {
            match job.rx.try_recv() {
                Ok(groups) => {
                    let cancelled = job.progress.cancel.load(Ordering::Relaxed);
                    self.dup_job = None;
                    if !cancelled {
                        self.dup_rows = groups
                            .iter()
                            .enumerate()
                            .flat_map(|(g, grp)| std::iter::once((g, None)).chain((0..grp.files.len()).map(move |f| (g, Some(f)))))
                            .collect();
                        self.dup_set = Arc::new(groups.iter().flat_map(|g| g.files.iter().map(|f| f.tree_path.clone())).collect());
                        self.dup_groups = groups;
                        self.dup_done = true;
                        self.paint_gen += 1;
                    }
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }

        if analysis {
            self.custom_shortcut(&ctx);
        }
        self.drive_filter(&ctx);
        self.poll_sequences(&ctx);
        self.poll_models(&ctx);
        self.poll_storage(&ctx);
        self.poll_ask(&ctx);

        self.licence.banner(ui);
        self.licence.update_notice(ui);
        let r = egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(2.0);
            if analysis {
                self.toolbar(ui);
            } else if self.files.prefs.workspace == Workspace::Models {
                self.models_toolbar(ui);
            } else {
                self.files_toolbar(ui);
            }
            ui.add_space(2.0);
        });
        self.help_regions.push((r.response.rect, if analysis { topics::TOOLBAR } else { topics::FILE_MANAGER }));
        if self.files.prefs.workspace == Workspace::Models {
            self.models_workspace(ui);
            return;
        }
        if !analysis {
            self.files_workspace(ui);
            return;
        }

        if self.show_drives && self.tree.is_some() {
            let mut open = true;
            let mut picked = None;
            egui::Window::new("Select drive").open(&mut open).collapsible(false).show(&ctx, |ui| {
                picked = self.drive_table(ui);
            });
            self.show_drives = open;
            if let Some(root) = picked {
                self.scan_root(root);
            }
        }

        let mut rescan = false;
        let r = egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(op) = &self.ops.job {
                    ui.spinner();
                    ui.label(format!("{}…", op.label));
                    if let Some(ctl) = op.ctl.clone() {
                        let paused = ctl.paused.load(Ordering::Relaxed);
                        if ui.small_button(if paused { "Resume" } else { "Pause" }).clicked() {
                            ctl.paused.store(!paused, Ordering::Relaxed);
                        }
                        if ui.small_button("Stop").clicked() {
                            ctl.stop.store(true, Ordering::Relaxed);
                            ctl.paused.store(false, Ordering::Relaxed);
                        }
                    }
                    if !self.ops.queued.is_empty() {
                        ui.weak(format!("+{} waiting", self.ops.queued.len()));
                    }
                    ui.separator();
                } else if let Some((text, error)) = self.ops.notice.clone() {
                    if error {
                        ui.colored_label(ui.visuals().error_fg_color, &text);
                        self.mac_permission_button(ui, &text);
                    } else {
                        ui.label(text);
                    }
                    if !error
                        && self.ops.undo_fresh
                        && let Some(what) = self.ops.undo_label()
                        && ui.small_button("Undo").on_hover_text(format!("Undo {what} ({})", if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" })).clicked()
                    {
                        self.undo_last();
                    }
                    if ui.small_button("✖").on_hover_text("Dismiss").clicked() {
                        self.ops.notice = None;
                        self.ops.undo_fresh = false;
                    }
                    ui.separator();
                }
                if let Some(h) = self.hover_status.as_ref().filter(|_| self.job.is_none()) {
                    ui.strong(h);
                } else if let Some(job) = &self.job {
                    ui.spinner();
                    ui.label(format!("Scanning {}…", job.root.display()));
                } else if self.tree.is_some() {
                    // The totals are in the strip under the map; here, only what's happening.
                    if self.selected.is_none() {
                        ui.weak("Click a tile to select it, double-click to open a folder, right-click to zoom out.");
                    }
                    if self.scan_errors() > 0 {
                        let text = if self.scan_errors() == 1 {
                            "1 item couldn't be read.".to_string()
                        } else {
                            format!("{} items couldn't be read.", group(self.scan_errors()))
                        };
                        ui.colored_label(ui.visuals().warn_fg_color, text).on_hover_text(
                            "Folders or files Filescape wasn't allowed to open (or that vanished during the scan). \
                             Their space isn't counted. Press F1 for why and what to do.",
                        );
                        if self.needs_full_disk_access
                            && ui
                                .small_button("Allow Full Disk Access…")
                                .on_hover_text(
                                    "macOS keeps some folders closed to apps without Full Disk Access. Opens System Settings: \
                                     turn on Filescape (or add it with +), then quit and reopen Filescape and scan again.",
                                )
                                .clicked()
                        {
                            crate::elevate::open_full_disk_access_settings();
                        }
                    }
                    let stale = self.scanned_with.as_ref().is_some_and(|s| s.scan_key() != self.settings.scan_key());
                    if stale {
                        ui.separator();
                        ui.colored_label(ui.visuals().warn_fg_color, "Scan settings changed.");
                        rescan = ui.small_button("Rescan").clicked();
                    }
                    // The watch didn't start (in time): changes since the scan began may be missing.
                    if !stale && self.live_incomplete() {
                        ui.separator();
                        ui.colored_label(ui.visuals().warn_fg_color, "Changes may be missing.")
                            .on_hover_text("Filescape couldn't watch this folder for changes while scanning it, so changes made since may not be shown.");
                        rescan = ui.small_button("Rescan").clicked();
                    }
                } else {
                    ui.label("Pick a folder and press Scan.");
                }
                if let Some(sel) = self.selected.as_ref().filter(|_| self.job.is_none() && self.hover_status.is_none()) {
                    ui.separator();
                    ui.label(self.full_path(sel).shown());
                }
            });
        });
        self.help_regions.push((r.response.rect, if self.scan_errors() > 0 { topics::UNREADABLE } else { topics::RESULTS }));
        if rescan {
            self.path_input = self.scanned_path.shown();
            self.start_scan();
        }

        if self.job.is_some() {
            let r = egui::CentralPanel::default().show(ui, |ui| self.scan_screen(ui));
            self.help_regions.push((r.response.rect, topics::WHILE_SCANNING));
            return;
        }

        if self.tree.is_none() {
            let r = egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Pick a drive to scan, or type a folder above");
                    ui.add_space(16.0);
                    if ui.link("New to Filescape? Read the Quick Start").clicked() {
                        self.help.show_topic(topics::QUICK_START);
                    }
                });
                ui.add_space(8.0);
                if let Some(root) = self.drive_table(ui) {
                    self.scan_root(root);
                }
            });
            self.help_regions.push((r.response.rect, topics::SCANNING));
            return;
        }

        // Quick Look for the picked tile (Space), drawn over the map.
        self.map_quick_look_key(&ctx);
        if self.files.look.from_map {
            self.quick_look(&ctx);
        }
        self.rails_update(&ctx);
        self.right_rail(ui);
        self.insights_panel(ui);
        let r = egui::Panel::top("tree").default_size(340.0).resizable(true).show(ui, |ui| self.file_manager(ui));
        self.help_regions.push((r.response.rect, if self.browser.layout() == browser::Layout::Tree { topics::TREE } else { topics::BROWSER }));
        // Its own panel, so it gets the theme's background (readable in light and dark themes).
        let r = egui::Panel::top("filters").show(ui, |ui| {
            ui.add_space(4.0);
            self.viz_toolbar(ui);
            if self.chips_showing() {
                ui.add_space(4.0);
                self.chips_row(ui);
            }
            ui.add_space(4.0);
        });
        self.filters_panel(&ctx);
        let custom_focused = ctx.memory(|m| m.has_focus(egui::Id::new("custom-filter-input")));
        self.help_regions.push((r.response.rect, if custom_focused { topics::SYNTAX } else { topics::FILTERING }));
        // Under the map: the folder, its size and the biggest types, following the filters.
        let r = egui::Panel::bottom("summary").show(ui, |ui| {
            ui.add_space(3.0);
            self.summary_bar(ui);
            self.cloud_bar(ui);
            ui.add_space(3.0);
        });
        self.help_regions.push((r.response.rect, topics::MAP_SUMMARY));
        // The clicked tile's preview and facts, beside the map.
        self.preview_panel(ui);
        let map_topic = match self.map_kind {
            MapKind::Treemap => topics::TREEMAP_NAV,
            MapKind::Sunburst => topics::SUNBURST,
        };
        let r = egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let rect = ui.max_rect();
            match self.map_kind {
                MapKind::Treemap => {
                    self.treemap_panel(ui);
                }
                MapKind::Sunburst => self.sunburst_panel(ui),
            }
            if self.shown.as_ref().is_some_and(|s| s.tree.files == 0) {
                let msg = "No files match the filter";
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(16.0), Color32::GRAY);
            }
        });
        self.help_regions.push((r.response.rect, map_topic));
        self.browser.map_rect = Some(r.response.rect);
    }
}

/// Live progress for a running scan: counts, an estimated percentage for whole drives, and
/// the folder being read right now, so a long scan never looks frozen. Compact when the live
/// tree is shown below it.
/// A mouse button went down inside `rect` on this `ui`'s own layer this frame. A press on a
/// window or popup drawn over `rect` (Settings, Help, a menu) doesn't count: it belongs to that.
pub(crate) fn pressed_in(ui: &egui::Ui, rect: egui::Rect) -> bool {
    let at = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
    at.is_some_and(|p| rect.contains(p) && ui.ctx().layer_id_at(p) == Some(ui.layer_id()))
}

/// A press anywhere on this `ui`'s own layer this frame, as [`pressed_in`]: where it was.
pub(crate) fn pressed_at(ui: &egui::Ui) -> Option<egui::Pos2> {
    let at = ui.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
    at.filter(|p| ui.ctx().layer_id_at(*p) == Some(ui.layer_id()))
}

fn scan_progress(ui: &mut egui::Ui, job: &Job, compact: bool) {
    let p = &job.progress;
    let files = p.files.load(Ordering::Relaxed);
    let dirs = p.dirs.load(Ordering::Relaxed);
    let bytes = p.bytes.load(Ordering::Relaxed);
    let alloc = p.alloc.load(Ordering::Relaxed);
    let errors = p.errors.load(Ordering::Relaxed);
    let secs = job.started.elapsed().as_secs_f32();
    let cancelling = p.cancel.load(Ordering::Relaxed);
    let finishing = p.finishing.load(Ordering::Relaxed);

    let bar = if finishing {
        egui::ProgressBar::new(1.0).text("Sorting and building the map…").animate(true)
    } else {
        match job.expected {
            // Used space on the drive is compared with space on disk found so far; the two
            // never match exactly (folders, the system's own files), so cap below 100%.
            Some(total) => {
                let frac = (alloc as f32 / total as f32).min(0.99);
                let text = format!("about {:.0}%  ({} of {})", frac * 100.0, scan::human(alloc), scan::human(total));
                egui::ProgressBar::new(frac).text(text)
            }
            None => egui::ProgressBar::new(0.0).animate(true).text(scan::human(job.metric.live().pick(bytes, alloc, 0))),
        }
    };
    let rate = if secs > 0.5 { files as f32 / secs } else { 0.0 };
    let unreadable = if errors > 0 { format!(" · {} unreadable", group(errors)) } else { String::new() };
    let stats = format!(
        "{} files · {} folders · {} on disk ({} logical) · {:.0} files/s · {}:{:02}{unreadable}",
        group(files),
        group(dirs),
        scan::human(alloc),
        scan::human(bytes),
        rate,
        secs as u64 / 60,
        secs as u64 % 60,
    );
    let current = p.current.lock().map(|c| c.shown()).unwrap_or_default();

    if compact {
        ui.horizontal(|ui| {
            ui.heading(format!("Scanning {}", job.root.display()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if cancelling {
                    ui.label("Cancelling…");
                } else if ui.button("Cancel").clicked() {
                    p.cancel.store(true, Ordering::Relaxed);
                }
            });
        });
        ui.add(bar.desired_height(18.0));
        ui.horizontal(|ui| {
            ui.strong(stats);
            ui.add(egui::Label::new(egui::RichText::new(current).weak().monospace()).truncate());
        });
        return;
    }

    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() / 2.0 - 100.0).max(16.0));
        ui.set_max_width(640.0);
        ui.heading(format!("Scanning {}", job.root.display()));
        ui.add_space(12.0);
        ui.add(bar.desired_height(22.0));
        ui.add_space(10.0);
        ui.strong(stats);
        ui.add_space(8.0);
        ui.add(egui::Label::new(egui::RichText::new(current).weak().monospace()).truncate());
        ui.add_space(12.0);
        if cancelling {
            ui.label("Cancelling…");
        } else if ui.button("Cancel").clicked() {
            p.cancel.store(true, Ordering::Relaxed);
        }
    });
}

/// Mouse wheel over a map: up zooms into `child` (the top-level entry under the pointer, if it's
/// a folder), down zooms back out. Returns the new zoom path.
fn wheel_zoom(wheel: &mut f32, ui: &egui::Ui, hovered: bool, tree: &Node, zoom: &[u32], child: Option<u32>) -> Option<Vec<u32>> {
    if !hovered {
        *wheel = 0.0;
        return None;
    }
    *wheel += ui.input(|i| {
        i.raw
            .events
            .iter()
            .map(|e| match e {
                egui::Event::MouseWheel { delta, unit, .. } => match unit {
                    egui::MouseWheelUnit::Point => delta.y,
                    egui::MouseWheelUnit::Line => delta.y * 50.0,
                    egui::MouseWheelUnit::Page => delta.y * 400.0,
                },
                _ => 0.0,
            })
            .sum::<f32>()
    });
    if *wheel >= 40.0 {
        *wheel = 0.0;
        let mut z = zoom.to_vec();
        z.push(child?);
        return tree.at(&z).is_some_and(|n| n.is_dir).then_some(z);
    }
    if *wheel <= -40.0 {
        *wheel = 0.0;
        if !zoom.is_empty() {
            return Some(zoom[..zoom.len() - 1].to_vec());
        }
    }
    None
}

/// Color for "color by age": hot for recent, cool for old, blended between the bands.
/// A tile colour faded for a file not (fully) on this computer: online-only files most,
/// partly downloaded ones half as much. Others unchanged.
fn cloud_fade(c: Color32, flags: u8) -> Color32 {
    let k = if flags & scan::store::ONLINE_ONLY != 0 {
        0.32
    } else if flags & scan::store::PARTIAL != 0 {
        0.62
    } else {
        return c;
    };
    c.gamma_multiply(k)
}

fn age_color(modified: i64) -> Color32 {
    let days = ((chrono::Utc::now().timestamp() - modified).max(0) as f32 / 86_400.0).max(0.0);
    let t = |d: f32| (d + 1.0).ln();
    let x = t(days);
    for w in AGE_STOPS.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if x <= t(b.0) {
            let f = ((x - t(a.0)) / (t(b.0) - t(a.0))).clamp(0.0, 1.0);
            let mix = |i: usize| (a.1[i] as f32 + (b.1[i] as f32 - a.1[i] as f32) * f) as u8;
            return Color32::from_rgb(mix(0), mix(1), mix(2));
        }
    }
    let c = AGE_STOPS[AGE_STOPS.len() - 1].1;
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Color for "color by change": red for new, orange for grown, blue for shrunk, grey for the same.
fn change_color(old: u64, new: u64) -> Color32 {
    if old == snapshot::NEW {
        Color32::from_rgb(235, 64, 52)
    } else if new > old {
        // Stronger orange the more it grew, relative to its old size.
        let f = ((new - old) as f32 / old.max(1) as f32).min(1.0) * 0.6 + 0.4;
        let grey = 110.0;
        let mix = |c: f32| (grey + (c - grey) * f) as u8;
        Color32::from_rgb(mix(245.0), mix(150.0), mix(40.0))
    } else if new < old {
        Color32::from_rgb(70, 150, 225)
    } else {
        Color32::from_gray(95)
    }
}

/// One ring segment as triangles, darker on the inside for a little depth, with a hairline gap
/// on every side so neighbours stay distinct.
fn add_arc(mesh: &mut egui::Mesh, c: egui::Pos2, r0: f32, r1: f32, a0: f32, a1: f32, color: Color32) {
    let (r0, r1) = (r0 + 0.5, r1 - 0.5);
    let gap = (0.5 / r0.max(1.0)).min((a1 - a0) * 0.2);
    let (a0, a1) = (a0 + gap, a1 - gap);
    if a1 <= a0 || r1 <= r0 {
        return;
    }
    let inner = color.gamma_multiply(0.78);
    let steps = (((a1 - a0) / 0.03).ceil() as usize).max(1);
    let base = mesh.vertices.len() as u32;
    for k in 0..=steps {
        let a = a0 + (a1 - a0) * k as f32 / steps as f32;
        let dir = vec2(a.sin(), -a.cos());
        mesh.colored_vertex(c + dir * r0, inner);
        mesh.colored_vertex(c + dir * r1, color);
    }
    for k in 0..steps as u32 {
        let i = base + 2 * k;
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
}

/// Closed outline of a ring segment.
fn arc_outline(c: egui::Pos2, r0: f32, r1: f32, a0: f32, a1: f32) -> Vec<egui::Pos2> {
    let steps = (((a1 - a0) / 0.03).ceil() as usize).max(1);
    let at = |k: usize, r: f32| {
        let a = a0 + (a1 - a0) * k as f32 / steps as f32;
        c + vec2(a.sin(), -a.cos()) * r
    };
    let mut pts: Vec<_> = (0..=steps).map(|k| at(k, r1)).collect();
    pts.extend((0..=steps).rev().map(|k| at(k, r0)));
    pts
}

fn lighten(c: Color32, f: f32) -> Color32 {
    let m = |v: u8| (v as f32 + (255.0 - v as f32) * f) as u8;
    Color32::from_rgb(m(c.r()), m(c.g()), m(c.b()))
}

/// 0 below `a`, 1 above `b`, smooth in between.
fn mapview_smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn luma(c: Color32) -> f32 {
    0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32
}

/// A size box: drag it, or click and type "500 MB", "2 GB", "100 KB". 0 shows as "off".
fn size_edit(ui: &mut egui::Ui, v: &mut u64) -> bool {
    let mut f = *v as f64;
    let speed = (f * 0.01).max(64.0 * 1024.0);
    let r = ui
        .add(
            egui::DragValue::new(&mut f)
                .range(0.0..=1e15)
                .speed(speed)
                .custom_formatter(|x, _| if x < 1.0 { "off".to_string() } else { scan::human(x as u64) })
                .custom_parser(|t| {
                    let t = t.trim();
                    if t.is_empty() || t.eq_ignore_ascii_case("off") { Some(0.0) } else { scan::parse_size(t).map(|b| b as f64) }
                }),
        )
        .on_hover_text("Drag, or click and type a size such as 500 MB, 2 GB or 100 KB. 0 turns it off.");
    if r.changed() {
        *v = f as u64;
    }
    r.changed()
}

/// "+1.2 GB" / "-300 MB"
/// Both sizes of an item, the chosen one first, and where its data is when that matters:
/// "1.2 MB on disk (33.2 GB logical) · online only".
pub(crate) fn sizes_text(n: &Node, m: Metric) -> String {
    use scan::store;
    if m == Metric::CloudOnly {
        let mut s = format!("{} only in the cloud", scan::human(n.size_by(m)));
        s.push_str(&format!(" ({} logical, {} on disk)", scan::human(n.logical), scan::human(n.alloc)));
        return s;
    }
    if m == Metric::Reclaimable {
        return format!("{} reclaimable ({} on disk, {} logical)", scan::human(n.size_by(m)), scan::human(n.alloc), scan::human(n.logical));
    }
    let (shown, other) = (n.size_by(m), n.size_by(if m == Metric::Disk { Metric::Logical } else { Metric::Disk }));
    let mut s = scan::human(shown);
    if n.flags & store::NO_ALLOC != 0 {
        if m == Metric::Disk {
            s.push_str(" (size on disk unknown)");
        }
    } else if scan::human(shown) != scan::human(other) {
        s = match m {
            Metric::Disk => format!("{s} on disk ({} logical)", scan::human(other)),
            _ => format!("{s} ({} on disk)", scan::human(other)),
        };
    } else if m == Metric::Disk {
        s.push_str(" on disk");
    }
    let state = match (n.is_dir, n.flags) {
        (false, f) if f & store::ONLINE_ONLY != 0 => Some("online only: opening it downloads it"),
        (false, f) if f & store::PARTIAL != 0 => Some("partly downloaded"),
        (true, f) if f & store::NOT_LOCAL != 0 => Some("some files only in the cloud"),
        _ => None,
    };
    if let Some(t) = state {
        s.push_str("  ·  ");
        s.push_str(t);
    }
    if n.flags & store::ESTIMATED != 0 {
        s.push_str("  ·  size on disk partly estimated");
    }
    s
}

fn signed(delta: i64) -> String {
    let sign = if delta < 0 { "−" } else { "+" };
    format!("{sign}{}", scan::human(delta.unsigned_abs()))
}

/// Compare paths ignoring a trailing separator and, on Windows, case (`d:\` vs `D:\`).
fn same_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| {
        let s = p.to_string_lossy();
        let s = s.trim_end_matches(['/', '\\']);
        if cfg!(windows) { s.to_lowercase() } else { s.to_string() }
    };
    norm(a) == norm(b)
}


/// 1234567 -> "1,234,567"
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_time(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// The Modern style's palette, for the 16 biggest file types in order: the same soft colours as
/// the map on filescape.app (which picks them the same way, so keep the two lists in step).
pub(crate) const PASTELS: [u32; 16] = [
    0xe27ae6, 0xb8d36a, 0x61c9b8, 0x6fe0e0, 0xf0b45f, 0x7aa7f5, 0xf08585, 0xc7a3f5, 0xe8c27a, 0xef7fb4, 0xd8d06a, 0x9db0c8,
    0x7fd9a0, 0xa68af0, 0xf28d72, 0x8fc7f0,
];

/// The colour of files with extension `ext` in `colors` (the File types list's, keyed by lower
/// case), so that `PHOTO.JPG` gets the `.jpg` swatch. Grey for a type the list doesn't have.
pub(crate) fn tint_of(colors: &HashMap<String, Color32>, ext: &str) -> Color32 {
    match colors.get(ext) {
        Some(&c) => c,
        None => colors.get(&ext.to_lowercase()).copied().unwrap_or(Color32::GRAY),
    }
}

/// The biggest extensions get bright, well-separated hues; the long tail gets muted ones.
pub(crate) fn ext_color(ext: &str, rank: usize, style: TileStyle) -> Color32 {
    if style == TileStyle::Modern {
        if let Some(&c) = PASTELS.get(rank) {
            return Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        }
        let h = ext.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
        return Hsva::new((h % 360) as f32 / 360.0, 0.28, 0.78, 1.0).into();
    }
    if rank < 16 {
        let hue = (rank as f32 * 0.618_034).fract();
        Hsva::new(hue, 0.75, 0.95, 1.0).into()
    } else {
        let h = ext.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
        Hsva::new((h % 360) as f32 / 360.0, 0.3, 0.65, 1.0).into()
    }
}

/// The scan rules `s` gives (sizes sorted and totalled by `metric`). `force_all_fs`: this scan
/// was asked to cross into other drives whatever the setting says.
fn options_from(s: &Settings, force_all_fs: bool, metric: Metric) -> Options {
    let lines = |t: &str| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect::<Vec<_>>();
    let now = chrono::Utc::now().timestamp();
    Options {
        one_file_system: s.one_file_system && !force_all_fs,
        skip_hidden: s.skip_hidden,
        exclude_folders: lines(&s.exclude_folders),
        exclude_files: lines(&s.exclude_files),
        include_files: lines(&s.include_files),
        min_file_size: s.min_file_size,
        min_modified: if s.max_age_days > 0 { now - s.max_age_days as i64 * 86_400 } else { 0 },
        threads: s.threads,
        metric,
        cloud_mounts: s.cloud_mounts,
    }
}

/// The settings a scan takes its rules from. A refresh of a folder inside the analysis (`merge`)
/// uses the rules the analysis was scanned with, as F5 and live updates do, so one analysis never
/// mixes results from different rules; a new scan uses the current settings.
fn job_rules(merge: bool, scanned_with: Option<&Settings>, current: &Settings) -> Settings {
    match scanned_with {
        Some(w) if merge => w.clone(),
        _ => current.clone(),
    }
}

#[cfg(test)]
mod filter_tests {
    use super::*;
    use crate::pattern::{Filter, Options};

    fn custom(p: &str) -> Option<Arc<Filter>> {
        Some(Arc::new(Filter::compile(p, Options::default()).unwrap()))
    }

    fn file(name: &str, size: u64) -> Node {
        Node::plain(name.into(), size, 0)
    }

    #[test]
    fn filters_by_where_the_data_is() {
        use scan::{Stored, store};
        let f = ViewFilter { stored: Stored::OnlineOnly.bit() | Stored::Partial.bit(), ..Default::default() };
        assert!(f.active());
        let with = |flags: u8| Node { flags, ..file("a.mov", 10) };
        assert!(f.matches(&with(store::ONLINE_ONLY | store::CLOUD)));
        assert!(f.matches(&with(store::PARTIAL | store::CLOUD)));
        assert!(!f.matches(&with(store::CLOUD)), "downloaded");
        assert!(!f.matches(&with(0)), "not in the cloud");
        let local = ViewFilter { stored: Stored::Local.bit(), ..Default::default() };
        assert!(local.matches(&with(0)) && !local.matches(&with(store::CLOUD)));
    }

    #[test]
    fn files_inside_apps_are_applications() {
        let apps = ViewFilter { kinds: Category::Applications.bit(), ..Default::default() };
        assert!(apps.matches_in(&file("icon.png", 1), true));
        assert!(!apps.matches_in(&file("icon.png", 1), false));
        let images = ViewFilter { kinds: Category::Images.bit(), ..Default::default() };
        assert!(!images.matches_in(&file("icon.png", 1), true), "counted once, as the app's");
        assert!(ViewFilter { larger: 10, ..Default::default() }.matches_in(&file("big.dylib", 20), true), "other filters still apply");
    }

    #[test]
    fn filters_by_when_files_last_changed() {
        let at = |t: i64| Node { modified: t, ..file("a.txt", 1) };
        let recent = ViewFilter { newer: 1_000, ..Default::default() };
        assert!(recent.active());
        assert!(recent.matches(&at(1_000)) && recent.matches(&at(5_000)));
        assert!(!recent.matches(&at(999)));
        let old = ViewFilter { older: 1_000, ..Default::default() };
        assert!(old.matches(&at(999)) && !old.matches(&at(1_000)));
    }

    #[test]
    fn categories_still_work_alone() {
        let f = ViewFilter { kinds: Category::Images.bit(), ..Default::default() };
        assert!(f.active());
        assert!(f.matches(&file("a.PNG", 10)));
        assert!(!f.matches(&file("a.mp3", 10)));
        assert!(!ViewFilter::default().active());
        assert!(ViewFilter::default().matches(&file("anything", 0)));
    }

    #[test]
    fn custom_combines_with_categories_and_sizes() {
        let f = ViewFilter { custom: custom("*beauty*"), ..Default::default() };
        assert!(f.active());
        assert!(f.matches(&file("sh010_beauty.1001.exr", 1)));
        assert!(!f.matches(&file("sh010_depth.1001.exr", 1)));
        // Every part has to agree.
        let f = ViewFilter { custom: custom("*beauty*"), kinds: Category::Audio.bit(), larger: 100, ..Default::default() };
        assert!(!f.matches(&file("sh010_beauty.1001.exr", 1000)), "not audio");
        assert!(f.matches(&file("beauty.wav", 1000)));
        assert!(!f.matches(&file("beauty.wav", 10)), "too small");
        // Equal patterns give equal filters (so results are reused), different ones don't.
        assert!(ViewFilter { custom: custom("*.exr"), ..Default::default() } == ViewFilter { custom: custom("*.exr"), ..Default::default() });
        assert!(ViewFilter { custom: custom("*.exr"), ..Default::default() } != ViewFilter { custom: custom("*.png"), ..Default::default() });
    }
}

/// The native window handle: the HWND on Windows (the shell menu, dragging out), the window's
/// NSView on macOS (dragging out).
fn window_handle(cc: &eframe::CreationContext) -> isize {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = cc.window_handle()
            && let RawWindowHandle::Win32(w) = h.as_raw()
        {
            return w.hwnd.get();
        }
    }
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = cc.window_handle()
            && let RawWindowHandle::AppKit(w) = h.as_raw()
        {
            return w.ns_view.as_ptr() as isize;
        }
    }
    let _ = cc;
    0
}

/// Rich's Q-025 decision (F-061): refreshing part of an analysis keeps the rules it was scanned
/// with; only a new scan (or Rescan) takes up changed settings.
#[cfg(test)]
mod refresh_rule_tests {
    use super::*;
    use std::path::Path;

    /// Two folders, each holding one 1024-byte file.
    fn fixture(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("dirmap-refresh-rules-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["a", "b"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
            std::fs::write(root.join(d).join("f.bin"), vec![7u8; 1024]).unwrap();
        }
        root
    }

    fn scan_with(path: &Path, s: &Settings) -> Node {
        scan::scan(path, &options_from(s, false, Metric::default()), &Progress::default(), &scan::new_live(path))
    }

    /// A refresh of `folder` started the way `start_scan_of` starts one, swapped in the way
    /// `merge_scan` does.
    fn refresh(tree: &mut Node, root: &Path, folder: &Path, analysis: &Settings, now: &Settings) {
        let with = job_rules(true, Some(analysis), now);
        let fresh = scan_with(folder, &with);
        let opts = options_from(analysis, false, Metric::default());
        menus::put_updates(tree, root, vec![(folder.to_path_buf(), Some(fresh))], Metric::default(), &opts);
    }

    fn totals(n: &Node) -> (u64, u64) {
        (n.files, n.logical)
    }

    #[test]
    fn refreshing_keeps_the_rules_the_analysis_was_scanned_with() {
        let root = fixture("keep");
        let old = Settings::default();
        assert_eq!(old.min_file_size, 0);
        let new = Settings { min_file_size: 4096, ..Settings::default() };
        assert!(old.scan_key() != new.scan_key(), "the change needs a rescan");

        let mut tree = scan_with(&root, &old);
        assert_eq!(totals(&tree), (2, 2048));
        assert_eq!(totals(&scan_with(&root, &new)), (0, 0), "a scan under the new rules finds nothing");

        // Refresh Analysis on one folder after the settings changed: still the old rules,
        // so the analysis isn't half old rules and half new.
        refresh(&mut tree, &root, &root.join("a"), &old, &new);
        assert_eq!(totals(&tree), (2, 2048));

        // Refresh Analysis on the top folder: the old rules again, and so the same as a fresh
        // scan under them, and a later F5 of one file agrees with it.
        refresh(&mut tree, &root, &root, &old, &new);
        assert_eq!(totals(&tree), totals(&scan_with(&root, &old)));
        let file = root.join("b").join("f.bin");
        let opts = options_from(&old, false, Metric::default());
        let again = menus::reread(&file, &opts).node();
        menus::put_updates(&mut tree, &root, vec![(file, again)], Metric::default(), &opts);
        assert_eq!(totals(&tree), (2, 2048));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_new_scan_uses_the_current_settings() {
        let old = Settings::default();
        let new = Settings { min_file_size: 4096, ..Settings::default() };
        assert!(job_rules(false, Some(&old), &new).scan_key() == new.scan_key(), "Scan and Rescan take up the change");
        assert!(job_rules(true, None, &new).scan_key() == new.scan_key(), "no recorded rules: the current ones, as F5 does");
        assert!(job_rules(true, Some(&old), &new).scan_key() == old.scan_key());
    }
}

#[cfg(test)]
mod tint_tests {
    use super::*;

    /// A file named in capitals is tinted like the File types list's lower-case entry, as on the
    /// map, wherever an icon is tinted (preview folder tree, preview header, folder overview).
    #[test]
    fn upper_case_extensions_get_their_types_colour() {
        let exts = ["jpg", "txt"];
        let colors: HashMap<String, Color32> =
            exts.iter().enumerate().map(|(i, e)| (e.to_string(), ext_color(e, i, TileStyle::Modern))).collect();
        assert_eq!(tint_of(&colors, "JPG"), colors["jpg"]);
        assert_eq!(tint_of(&colors, "Txt"), colors["txt"]);
        assert_eq!(tint_of(&colors, "jpg"), colors["jpg"]);
        assert_eq!(tint_of(&colors, "png"), Color32::GRAY);
        assert_eq!(tint_of(&colors, ""), Color32::GRAY);
    }
}
