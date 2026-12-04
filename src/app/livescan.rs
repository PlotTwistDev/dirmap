//! Keeping Storage Analysis up to date with changes made after the scan: a download landing in
//! Downloads, a file deleted in Finder, a folder moved in.
//!
//! A thread asks the system for change notices below the scanned folder (FSEvents on macOS and
//! ReadDirectoryChangesW on Windows watch the whole tree at once; on Linux, inotify watches each
//! scanned folder on its own, up to a limit). Notices are gathered until things go quiet, then
//! only the items they name are read again: a file costs one `stat`, and a folder is scanned only
//! when it is new (created or moved in). Nothing is opened, so cloud files stay in the cloud.
//! The fresh items go to the UI, which puts them into the tree with `apply_updates`.
//!
//! On macOS and Windows a new scan starts the watch first and walks only once it is running
//! ([`LiveScan::begin`]), so a change made while the walk goes on, in a folder it has already
//! read, is noticed too (F-059). The same watch keeps running when the analysis is put on
//! screen ([`LiveScan::arm`]) and reads those changes again with the scan's rules. Nothing is
//! dropped quietly: notices that can't be kept (too many, or the system lost some) make the
//! whole analysis be read again, and a watch that can't start says so beside the analysis.

use super::*;
use notify::{EventKind, RecursiveMode, Watcher as _};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{SyncSender, TrySendError};

/// Wait this long after the last notice before reading again…
const QUIET: Duration = Duration::from_millis(900);
/// …but no longer than this while something keeps changing (a download being written).
const MOST: Duration = Duration::from_secs(4);
/// Most notices waiting to be gathered; past this they are lost (and everything is read again).
/// The system's own callback never waits for room.
const MAX_QUEUED: usize = 32_768;
/// Most changed items remembered before reading them; past this, the deepest are replaced by
/// their folders, read again whole, until half as many are left.
const MAX_PENDING: usize = 20_000;
/// How long a new scan waits for the watch to start before walking anyway (and saying so).
pub(super) const READY_WAIT: Duration = Duration::from_secs(10);
/// More folders than this aren't watched on Linux (each takes one inotify watch).
#[cfg(target_os = "linux")]
const LINUX_MAX_WATCHES: usize = 30_000;

/// Fresh copies of changed items (`None`: gone), by path on disk, and what in them couldn't be read.
pub(super) type Batch = super::menus::Updates;

/// The watch on the analysis on screen.
pub(super) struct LiveScan {
    /// The analysis it belongs to: its root and when it was scanned.
    pub key: (PathBuf, i64),
    rx: mpsc::Receiver<Batch>,
    /// Set by the UI once a batch is in the tree; the thread sends nothing while it's clear.
    taken: Arc<AtomicBool>,
    /// Least time between batches, in ms, raised when putting one into the tree took long.
    gap_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    /// The watch couldn't start (or not before the walk did): changes may be missing until a
    /// rescan. Shown beside the analysis.
    incomplete: Arc<AtomicBool>,
    /// Asks the window to draw again when a batch is ready (known once the watch is armed).
    waker: Arc<std::sync::OnceLock<egui::Context>>,
    /// A batch that arrived while something else was changing the tree.
    held: Option<Batch>,
}

impl Drop for LiveScan {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Word from a watch begun before a scan that it is running.
pub(super) struct Ready {
    rx: mpsc::Receiver<bool>,
    incomplete: Arc<AtomicBool>,
}

impl Ready {
    /// Wait (at most [`READY_WAIT`], or until `cancel`) until the watch is running. If it
    /// failed or isn't running in time, the walk goes ahead and the analysis says changes may
    /// be missing.
    pub fn wait(self, cancel: &AtomicBool) {
        let until = Instant::now() + READY_WAIT;
        loop {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(true) => return,
                Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < until && !cancel.load(Ordering::Relaxed) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        self.incomplete.store(true, Ordering::Relaxed);
    }
}

/// What notices said about one path.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Seen {
    /// Created, moved or renamed (a folder is only scanned again for these).
    arrived: bool,
    /// The system lost track and asks for this folder to be read again, or the folder's own
    /// permissions or owner changed (what in it can be read may have changed).
    rescan: bool,
}

/// Notices gathered until they are read, at most [`MAX_PENDING`] items (more are folded into
/// their folders). When notices were lost it holds only the root, to be read again whole.
struct Gather {
    root: PathBuf,
    real: PathBuf,
    pending: HashMap<PathBuf, Seen>,
}

impl Gather {
    fn new(root: &Path) -> Gather {
        // The system may name paths by their real location (/private/var for /var on macOS).
        let real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        Gather { root: root.to_path_buf(), real, pending: HashMap::new() }
    }

    fn whole(&self) -> bool {
        self.pending.get(&self.root).is_some_and(|s| s.rescan)
    }

    /// Something was missed: read the whole analysis again (it covers every other item).
    fn lose(&mut self) {
        self.pending.clear();
        self.pending.insert(self.root.clone(), Seen { arrived: false, rescan: true });
    }

    fn note(&mut self, ev: notify::Event) {
        if matches!(ev.kind, EventKind::Access(_)) || self.whole() {
            return;
        }
        let rescan = ev.need_rescan()
            || matches!(ev.kind, EventKind::Modify(notify::event::ModifyKind::Metadata(notify::event::MetadataKind::Any | notify::event::MetadataKind::Ownership | notify::event::MetadataKind::Permissions)));
        // A notice that names nothing can't be put anywhere smaller than the whole analysis.
        if ev.paths.is_empty() && (rescan || !matches!(ev.kind, EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_))) {
            return self.lose();
        }
        let arrived = matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Any | EventKind::Other);
        for p in ev.paths {
            let Some(p) = inside(&p, &self.root, &self.real) else { continue };
            if self.pending.len() >= MAX_PENDING && !self.pending.contains_key(&p) {
                self.fold(MAX_PENDING / 2);
            }
            let s = self.pending.entry(p).or_default();
            s.arrived |= arrived;
            s.rescan |= rescan;
        }
    }

    /// Keep at most `keep` items: replace the deepest by their folders, which are then read
    /// again whole (a folder read again covers everything in it, deleted or not), until few
    /// enough are left. At worst that's the root alone.
    fn fold(&mut self, keep: usize) {
        while self.pending.len() > keep.max(1) {
            let Some(deepest) = self.pending.keys().map(|p| p.components().count()).max() else { return };
            let (fold, stay): (Vec<_>, Vec<_>) = self.pending.drain().partition(|(p, _)| p.components().count() == deepest && *p != self.root);
            if fold.is_empty() {
                // Only the root is left at the deepest level: nothing smaller covers the rest.
                return self.lose();
            }
            self.pending.extend(stay);
            for (p, _) in fold {
                let up = p.parent().filter(|d| d.starts_with(&self.root)).map_or_else(|| self.root.clone(), Path::to_path_buf);
                self.pending.entry(up).or_default().rescan = true;
            }
        }
    }
}

/// Hand one notice from the system to the watch thread without ever waiting: if there's no
/// room, or the system reports an error, mark the notices lost instead.
fn deliver(tx: &SyncSender<notify::Event>, lost: &AtomicBool, res: notify::Result<notify::Event>) {
    match res {
        Ok(ev) => match tx.try_send(ev) {
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
            Err(TrySendError::Full(_)) => lost.store(true, Ordering::Release),
        },
        Err(_) => lost.store(true, Ordering::Release),
    }
}

/// The shared state of one watch thread.
struct Shared {
    taken: Arc<AtomicBool>,
    gap_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    incomplete: Arc<AtomicBool>,
}

impl LiveScan {
    /// Start watching `root`, whose analysis is `tree`. `opts` are the scan's own, so items
    /// read again follow the same rules (skipped folders, hidden files, cloud drives…).
    pub fn start(root: PathBuf, at: i64, tree: Arc<Node>, opts: Options, ctx: egui::Context) -> LiveScan {
        let l = Self::spawn(root, at, Some(tree), opts, true, None);
        let _ = l.waker.set(ctx);
        l
    }

    /// Start watching `root` for a new scan of it, before the walk. Nothing is read again until
    /// [`arm`](Self::arm); until then notices are only gathered. The receiver says once whether
    /// the watch is running; the walk should wait for it (at most [`READY_WAIT`]). `None` where
    /// the watch is built from the finished tree (Linux), which keeps the watch after the scan.
    pub fn begin(root: PathBuf, opts: Options) -> Option<(LiveScan, Ready)> {
        if cfg!(target_os = "linux") {
            return None;
        }
        let (ready_tx, rx) = mpsc::channel();
        let l = Self::spawn(root, 0, None, opts, false, Some(ready_tx));
        let ready = Ready { rx, incomplete: l.incomplete.clone() };
        Some((l, ready))
    }

    fn spawn(root: PathBuf, at: i64, tree: Option<Arc<Node>>, opts: Options, armed: bool, ready: Option<mpsc::Sender<bool>>) -> LiveScan {
        let (tx, rx) = mpsc::channel();
        let sh = Shared {
            taken: Arc::new(AtomicBool::new(armed)),
            gap_ms: Arc::new(AtomicU64::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
            incomplete: Arc::new(AtomicBool::new(false)),
        };
        let (taken, gap_ms, stop, incomplete) = (sh.taken.clone(), sh.gap_ms.clone(), sh.stop.clone(), sh.incomplete.clone());
        let waker: Arc<std::sync::OnceLock<egui::Context>> = Arc::default();
        let (r, wk) = (root.clone(), waker.clone());
        let _ = std::thread::Builder::new().name("filescape-livescan".into()).spawn(move || {
            run(r, tree, opts, tx, sh, ready, move || {
                if let Some(c) = wk.get() {
                    c.request_repaint();
                }
            });
        });
        LiveScan { key: (root, at), rx, taken, gap_ms, stop, incomplete, waker, held: None }
    }

    /// The scan this watch began with is now the analysis on screen, made at `at`: read again
    /// what changed since the watch started, and keep up from now on.
    pub fn arm(&mut self, at: i64, ctx: &egui::Context) {
        let _ = self.waker.set(ctx.clone());
        self.key.1 = at;
        self.taken.store(true, Ordering::Release);
    }

    /// Changes may be missing from the analysis until it is scanned again.
    pub fn incomplete(&self) -> bool {
        self.incomplete.load(Ordering::Relaxed)
    }

    /// The next batch to put into the tree, if one is ready.
    pub fn take(&mut self) -> Option<Batch> {
        self.held.take().or_else(|| self.rx.try_recv().ok())
    }

    /// Keep `b` for later (the tree is busy).
    pub fn hold(&mut self, b: Batch) {
        self.held = Some(b);
    }

    /// A batch went into the tree, which took `took`. Wait at least ten times that before the
    /// next one, so a huge analysis stays responsive while a folder in it churns.
    pub fn applied(&self, took: Duration) {
        let ms = (took.as_millis() as u64).saturating_mul(10).min(30_000);
        self.gap_ms.store(ms, Ordering::Relaxed);
        self.taken.store(true, Ordering::Release);
    }
}

fn run(root: PathBuf, tree: Option<Arc<Node>>, opts: Options, tx: mpsc::Sender<Batch>, sh: Shared, ready: Option<mpsc::Sender<bool>>, wake: impl Fn()) {
    let Shared { taken, gap_ms, stop, incomplete } = sh;
    let failed = |ready: Option<mpsc::Sender<bool>>| {
        incomplete.store(true, Ordering::Relaxed);
        if let Some(r) = ready {
            let _ = r.send(false);
        }
        wake();
    };
    let (ev_tx, ev_rx) = mpsc::sync_channel::<notify::Event>(MAX_QUEUED);
    let lost = Arc::new(AtomicBool::new(false));
    let l = lost.clone();
    let Ok(mut w) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| deliver(&ev_tx, &l, res)) else {
        return failed(ready);
    };
    #[cfg(target_os = "linux")]
    let mut watched = {
        let Some(tree) = tree.as_ref() else { return failed(ready) };
        let dirs = tree_dirs(&root, tree, LINUX_MAX_WATCHES);
        let mut n = 0usize;
        for d in &dirs {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if w.watch(d, RecursiveMode::NonRecursive).is_err() {
                break; // out of inotify watches: what's watched so far stays live
            }
            n += 1;
        }
        n
    };
    #[cfg(not(target_os = "linux"))]
    if w.watch(&root, RecursiveMode::Recursive).is_err() {
        return failed(ready);
    }
    drop(tree);
    if let Some(r) = ready {
        let _ = r.send(true);
    }

    let mut gather = Gather::new(&root);
    let mut first = Instant::now();
    let mut last = Instant::now();
    let mut sent = Instant::now() - Duration::from_secs(60);
    while !stop.load(Ordering::Relaxed) {
        match ev_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(ev) => {
                let was_empty = gather.pending.is_empty();
                gather.note(ev);
                // More that came in meanwhile, without waiting.
                while let Ok(ev) = ev_rx.try_recv() {
                    gather.note(ev);
                }
                if was_empty && !gather.pending.is_empty() {
                    first = Instant::now();
                }
                last = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if lost.swap(false, Ordering::AcqRel) {
            if gather.pending.is_empty() {
                first = Instant::now();
            }
            gather.lose();
            last = Instant::now();
        }
        if gather.pending.is_empty() || !taken.load(Ordering::Acquire) {
            continue;
        }
        let now = Instant::now();
        let quiet = now - last >= QUIET || now - first >= MOST;
        if !quiet || now - sent < Duration::from_millis(gap_ms.load(Ordering::Relaxed)) {
            continue;
        }
        let todo = std::mem::take(&mut gather.pending);
        let batch = reread_all(&root, todo, &opts);
        if batch.is_empty() {
            continue;
        }
        #[cfg(target_os = "linux")]
        for (p, n) in &batch.items {
            if let Some(n) = n.as_ref().filter(|n| n.is_dir) {
                for d in tree_dirs(p, n, LINUX_MAX_WATCHES.saturating_sub(watched)) {
                    if w.watch(&d, RecursiveMode::NonRecursive).is_ok() {
                        watched += 1;
                    }
                }
            }
        }
        taken.store(false, Ordering::Release);
        sent = Instant::now();
        if tx.send(batch).is_err() {
            return;
        }
        wake();
    }
}

/// `p` as a path below `root` (as the analysis names it), if it is one. The root itself counts.
fn inside(p: &Path, root: &Path, real: &Path) -> Option<PathBuf> {
    if p.starts_with(root) {
        return Some(p.to_path_buf());
    }
    if let Ok(rel) = p.strip_prefix(real) {
        return Some(root.join(rel));
    }
    // FSEvents may name a home folder by where it really is on the data volume.
    #[cfg(target_os = "macos")]
    if let Ok(rel) = p.strip_prefix("/System/Volumes/Data")
        && let Some(q) = inside(&Path::new("/").join(rel), root, real)
    {
        return Some(q);
    }
    None
}

/// The folders of `tree` (found at `at` on disk), widest first, at most `max`. Folders of
/// mounted cloud drives are left out: watching them would ask the service about each one.
#[cfg(target_os = "linux")]
fn tree_dirs(at: &Path, tree: &Node, max: usize) -> Vec<PathBuf> {
    let mounts: Vec<String> = crate::cloud::known().iter().filter(|r| r.kind == crate::cloud::Kind::Mount).map(|r| crate::cloud::norm(&r.path)).collect();
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([(at.to_path_buf(), tree)]);
    while let Some((p, n)) = queue.pop_front() {
        if out.len() >= max {
            break;
        }
        if mounts.contains(&crate::cloud::norm(&p)) {
            continue;
        }
        for c in n.children.iter().filter(|c| c.is_dir) {
            queue.push_back((p.join(&*c.name), c));
        }
        out.push(p);
    }
    out
}

/// A download still being written: Chrome's .crdownload, Firefox's .part, Safari's .download
/// bundle (and anything in it). It's left out until the browser gives it its real name.
fn partial_download(rel: &Path) -> bool {
    let n = rel.components().count();
    rel.components().enumerate().any(|(i, c)| {
        let name = c.as_os_str().to_string_lossy().to_lowercase();
        name.ends_with(".download") || (i + 1 == n && [".crdownload", ".part", ".partial", ".opdownload"].iter().any(|x| name.ends_with(x)))
    })
}

/// Read the items notices named, as the scan would see them. A folder is only scanned again if
/// it arrived (or the system asks); items below a folder being scanned are left to that scan.
fn reread_all(root: &Path, todo: HashMap<PathBuf, Seen>, opts: &Options) -> Batch {
    let mut items: Vec<(PathBuf, Seen)> = todo.into_iter().collect();
    items.sort_by_key(|(p, _)| p.components().count());
    let mut scanning: Vec<PathBuf> = Vec::new();
    let mut out = Batch::default();
    for (p, seen) in items {
        if scanning.iter().any(|d| p.starts_with(d)) {
            continue;
        }
        let Ok(rel) = p.strip_prefix(root) else { continue };
        let md = match std::fs::symlink_metadata(&p) {
            Ok(md) => md,
            // Gone (deleted, or renamed away). Taking out what isn't in the tree does nothing.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !rel.as_os_str().is_empty() {
                    out.gone(p);
                }
                continue;
            }
            // There, but out of reach (its folder was locked): not a deletion. It stays in the
            // tree as it was and counts as unreadable (F-060).
            Err(_) => {
                out.add(p, super::menus::Reread::Unreadable);
                continue;
            }
        };
        if partial_download(rel) {
            continue;
        }
        let root_again = rel.as_os_str().is_empty();
        // An item the scan's rules now leave out (hidden, too small or too old, in a skipped
        // folder, no longer a file or folder) comes out of the tree, as a fresh scan would
        // leave it out; taking out what isn't in the tree does nothing.
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !root_again && opts.skip_hidden && scan::is_hidden(&name, &md) {
            out.gone(p);
            continue;
        }
        if md.is_dir() {
            if !(seen.rescan || (seen.arrived && !root_again)) {
                continue;
            }
            if !root_again && !admit_folder(root, &p, &md, opts) {
                out.gone(p);
                continue;
            }
            scanning.push(p.clone());
            let r = super::menus::reread(&p, opts);
            out.add(p, r);
        } else if md.is_file() {
            let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            if opts.file_excluded(&name, md.len(), modified) {
                out.gone(p);
                continue;
            }
            let r = super::menus::reread(&p, opts);
            out.add(p, r);
        } else if !root_again {
            out.gone(p); // now a symlink, socket or device, which the scan skips
        }
    }
    out
}

/// Would the scan have walked into this folder? Not if it's skipped in Settings, on another
/// drive (with "Stay on the scanned drive"), or a mounted cloud drive the user didn't ask for.
fn admit_folder(root: &Path, p: &Path, md: &std::fs::Metadata, opts: &Options) -> bool {
    if opts.folder_excluded(p) {
        return false;
    }
    #[cfg(unix)]
    if opts.one_file_system {
        use std::os::unix::fs::MetadataExt;
        if std::fs::metadata(root).is_ok_and(|r| r.dev() != md.dev()) {
            return false;
        }
    }
    #[cfg(not(unix))]
    let _ = (root, md);
    let me = crate::cloud::norm(p);
    !crate::cloud::known().iter().any(|r| r.kind == crate::cloud::Kind::Mount && !opts.cloud_mounts && crate::cloud::norm(&r.path) == me)
}

impl App {
    /// Should an analysis of `root` be kept up to date with changes?
    pub(super) fn watchable(&self, root: &Path) -> bool {
        self.settings.watch_changes && !crate::fsys::remote::is_remote(root) && !crate::fsys::archive::inside(root) && !self.ejecting(root)
    }

    /// Changes may be missing from the analysis on screen: its watch couldn't start in time.
    pub(super) fn live_incomplete(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.key == (self.scanned_path.clone(), self.scanned_at) && l.incomplete())
    }

    /// Keep the watch on the analysis on screen running, and put what it found into the tree.
    /// Call once per frame.
    pub(super) fn live_poll(&mut self, ctx: &egui::Context) {
        let wanted = self.tree.is_some() && self.watchable(&self.scanned_path);
        let key = (self.scanned_path.clone(), self.scanned_at);
        if !wanted {
            self.live = None;
            return;
        }
        if self.live.as_ref().is_none_or(|l| l.key != key) {
            let opts = self.options_for(self.scanned_with.as_ref().unwrap_or(&self.settings));
            self.live = Some(LiveScan::start(key.0, key.1, self.tree.clone().unwrap(), opts, ctx.clone()));
            return;
        }
        let Some(batch) = self.live.as_mut().and_then(LiveScan::take) else { return };
        // Not while a scan, a file operation or a duplicate search is using tree positions, nor
        // while duplicate results are up (putting changes in would clear them).
        if self.job.is_some() || self.ops.job.is_some() || self.dup_job.is_some() || !self.dup_groups.is_empty() {
            if let Some(l) = &mut self.live {
                l.hold(batch);
            }
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        let t = Instant::now();
        // Read with the size shown when the watch began; the switch above the map may have moved.
        let mut batch = batch;
        for n in batch.items.iter_mut().filter_map(|(_, n)| n.as_mut()) {
            scan::set_metric(n, self.metric);
        }
        self.apply_updates(batch);
        self.dock.invalidate();
        if let Some(l) = &self.live {
            l.applied(t.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch folder for one test (its real path, so notices and the tree agree).
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("filescape-livescan-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn scan_of(dir: &Path, opts: &Options) -> Node {
        scan::scan(dir, opts, &Progress::default(), &scan::new_live(dir))
    }

    /// Read `changed` again as the watch would and put the batch into `tree`, as the app does.
    fn apply(tree: &mut Node, root: &Path, changed: &[PathBuf], opts: &Options) {
        apply_seen(tree, root, changed, Seen::default(), opts);
    }

    fn apply_seen(tree: &mut Node, root: &Path, changed: &[PathBuf], seen: Seen, opts: &Options) {
        let todo = changed.iter().map(|p| (p.clone(), seen)).collect();
        let batch: Vec<_> = reread_all(root, todo, opts).items.into_iter().filter(|(d, n)| !super::super::menus::unchanged(tree, root, d, n.as_ref())).collect();
        super::super::menus::put_updates(tree, root, batch, opts.metric, opts);
    }

    fn totals(n: &Node) -> (u64, u64, u64) {
        (n.files, n.logical, n.alloc)
    }

    /// F-060 through the watch: a folder read again brings its unreadable count along, even
    /// when it looks as it did (an error-only batch still goes out); an item that can't be
    /// looked at isn't taken for a deletion; one that's gone takes its count with it.
    #[cfg(unix)]
    #[test]
    fn watch_batches_carry_what_couldnt_be_read() {
        use super::super::menus::unreadable_tests::{apply, Fixture};
        let Some(f) = Fixture::new("watch") else { return };
        let opts = Options::default();
        let (mut tree, mut bad) = f.scan(&opts);
        let rescan = Seen { arrived: false, rescan: true };
        let batch = |p: &Path, seen: Seen| reread_all(&f.root, HashMap::from([(p.to_path_buf(), seen)]), &opts);

        f.lock("empty");
        let b = batch(&f.p("empty"), rescan);
        assert!(!apply(&mut tree, &mut bad, &f.root, b, &opts), "the tree is left alone");
        assert_eq!(bad.len(), 3);

        f.unlock("lock_a");
        apply(&mut tree, &mut bad, &f.root, batch(&f.p("lock_a"), rescan), &opts);
        assert!(!bad.contains(&f.p("lock_a")));
        assert_eq!(tree.files, 2);

        f.lock("lock_a");
        let b = batch(&f.p("lock_a/f.bin"), Seen::default());
        assert!(b.items.is_empty(), "not a deletion: {b:?}");
        assert!(!b.is_empty(), "an error-only batch is still sent");
        apply(&mut tree, &mut bad, &f.root, b, &opts);
        assert_eq!(tree.files, 2);
        assert!(bad.contains(&f.p("lock_a/f.bin")));

        f.unlock("empty");
        std::fs::remove_dir(f.p("empty")).unwrap();
        apply(&mut tree, &mut bad, &f.root, batch(&f.p("empty"), Seen::default()), &opts);
        assert!(!bad.contains(&f.p("empty")));
        assert_eq!(bad.len(), 2);
    }

    /// A file that stops passing the scan's rules (here: now under the smallest size counted)
    /// leaves the tree, and comes back once it passes again: the tree matches a fresh scan.
    #[test]
    fn items_the_rules_now_leave_out_come_out() {
        let dir = scratch("rules");
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("f.bin"), vec![1u8; 8192]).unwrap();
        std::fs::write(dir.join("keep.bin"), vec![1u8; 8192]).unwrap();
        let opts = Options { min_file_size: 4096, ..Options::default() };
        let mut tree = scan_of(&dir, &opts);
        assert_eq!(tree.files, 2);

        let f = dir.join("sub").join("f.bin");
        std::fs::write(&f, vec![1u8; 1024]).unwrap();
        apply(&mut tree, &dir, std::slice::from_ref(&f), &opts);
        assert_eq!(totals(&tree), totals(&scan_of(&dir, &opts)));
        assert_eq!(tree.files, 1);

        std::fs::write(&f, vec![1u8; 8192]).unwrap();
        apply(&mut tree, &dir, std::slice::from_ref(&f), &opts);
        assert_eq!(totals(&tree), totals(&scan_of(&dir, &opts)));
        assert_eq!(tree.files, 2);

        // A file replaced by a symlink: the scan skips links.
        #[cfg(unix)]
        {
            let k = dir.join("keep.bin");
            std::fs::remove_file(&k).unwrap();
            std::os::unix::fs::symlink(dir.join("sub"), &k).unwrap();
            apply(&mut tree, &dir, std::slice::from_ref(&k), &opts);
            assert_eq!(totals(&tree), totals(&scan_of(&dir, &opts)));
            assert_eq!(tree.files, 1);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Two names of one file in different folders count its space once, as a full scan does,
    /// whichever name or folder is read again, after the name carrying the space is deleted,
    /// after a new name is made, and after a name is replaced by a different file.
    #[cfg(unix)]
    #[test]
    fn hard_links_count_once_through_live_updates() {
        let dir = scratch("links");
        let (d1, d2) = (dir.join("d1"), dir.join("d2"));
        std::fs::create_dir(&d1).unwrap();
        std::fs::create_dir(&d2).unwrap();
        let data: Vec<u8> = (0..65536u32).map(|i| (i * 7 + 1) as u8).collect();
        let (a, b) = (d1.join("a.bin"), d2.join("b.bin"));
        std::fs::write(&a, &data).unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::write(d2.join("other.bin"), vec![3u8; 3000]).unwrap();
        let opts = Options::default();
        let fresh = |dir: &Path| totals(&scan_of(dir, &opts));
        let mut tree = scan_of(&dir, &opts);
        let one = std::fs::symlink_metadata(&a).map(|m| scan::on_disk(&m, PathBuf::new, 0).0).unwrap();
        assert!(one >= 65536);
        assert_eq!(totals(&tree), fresh(&dir));

        // Each name read again on its own; then the second folder scanned again on its own.
        for p in [&a, &b] {
            apply(&mut tree, &dir, std::slice::from_ref(p), &opts);
            assert_eq!(totals(&tree), fresh(&dir), "after reading {p:?} again");
        }
        apply_seen(&mut tree, &dir, std::slice::from_ref(&d2), Seen { arrived: false, rescan: true }, &opts);
        assert_eq!(totals(&tree), fresh(&dir), "after scanning d2 again");

        // The name carrying the space is deleted: the other one carries it now.
        let charged = |tree: &Node| -> PathBuf {
            let d1n = tree.children.iter().find(|c| &*c.name == "d1").unwrap();
            if d1n.children[0].alloc > 0 { a.clone() } else { b.clone() }
        };
        let (gone, left) = if charged(&tree) == a { (a.clone(), b.clone()) } else { (b.clone(), a.clone()) };
        std::fs::remove_file(&gone).unwrap();
        apply(&mut tree, &dir, std::slice::from_ref(&gone), &opts);
        assert_eq!(totals(&tree), fresh(&dir), "after deleting the counted name");
        assert_eq!(tree.alloc, fresh(&dir).2);

        // A new name for it made after the scan.
        let c = d1.join("c.bin");
        std::fs::hard_link(&left, &c).unwrap();
        apply(&mut tree, &dir, std::slice::from_ref(&c), &opts);
        assert_eq!(totals(&tree), fresh(&dir), "after a new name");

        // One name replaced by a different file (as an editor saves): the other keeps the space.
        let tmp = dir.join("tmp.bin");
        std::fs::write(&tmp, vec![9u8; 65536]).unwrap();
        std::fs::rename(&tmp, &left).unwrap();
        apply(&mut tree, &dir, &[left.clone(), tmp.clone()], &opts);
        assert_eq!(totals(&tree), fresh(&dir), "after replacing one name");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A hard-linked file written through one name changes length under every name, though only
    /// the written name is noticed: in either size mode the tree matches a fresh scan (F-056).
    #[cfg(unix)]
    #[test]
    fn a_linked_file_written_through_one_name_grows_under_all() {
        use std::io::Write;
        for m in [scan::Metric::Disk, scan::Metric::Logical] {
            let dir = scratch(&format!("grow-{m:?}"));
            let (d1, d2) = (dir.join("d1"), dir.join("d2"));
            std::fs::create_dir(&d1).unwrap();
            std::fs::create_dir(&d2).unwrap();
            let (a, b) = (d1.join("a.bin"), d2.join("b.bin"));
            std::fs::write(&a, vec![5u8; 65536]).unwrap();
            std::fs::hard_link(&a, &b).unwrap();
            let opts = Options { metric: m, ..Options::default() };
            let mut tree = scan_of(&dir, &opts);
            let seen = |n: &Node| (totals(n), n.size, n.modified);
            assert_eq!(seen(&tree), seen(&scan_of(&dir, &opts)));

            std::fs::OpenOptions::new().append(true).open(&a).unwrap().write_all(&[6u8; 65536]).unwrap();
            apply(&mut tree, &dir, std::slice::from_ref(&a), &opts);
            let fresh = scan_of(&dir, &opts);
            assert_eq!(fresh.logical, 2 * 131072, "{m:?}");
            assert_eq!(seen(&tree), seen(&fresh), "{m:?}: after writing through {a:?}");
            // Which name carries the space differs between scans; every name's length doesn't.
            for d in ["d1", "d2"] {
                let at = |t: &Node| t.children.iter().find(|c| &*c.name == d).map(|n| (n.files, n.logical, n.modified)).unwrap();
                assert_eq!(at(&tree), at(&fresh), "{m:?}: folder {d}");
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// A hard-linked file changed through one name so that the scan's rules now leave it out
    /// (shorter than the smallest size counted, or older than the oldest date counted) leaves
    /// the tree under every name, though only the changed name is noticed (F-058).
    #[cfg(unix)]
    #[test]
    fn a_linked_file_the_rules_now_leave_out_leaves_under_all_names() {
        type Change = fn(&Path);
        let shrink: Change = |a| std::fs::write(a, vec![1u8; 1024]).unwrap();
        let age: Change = |a| {
            let f = std::fs::File::options().write(true).open(a).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000)).unwrap();
        };
        let cases: [(&str, Options, Change); 2] = [
            ("size", Options { min_file_size: 4096, ..Options::default() }, shrink),
            ("date", Options { min_modified: 1_500_000_000, ..Options::default() }, age),
        ];
        for (tag, opts, change) in cases {
            for m in [scan::Metric::Disk, scan::Metric::Logical] {
                let dir = scratch(&format!("linked-out-{tag}-{m:?}"));
                let (d1, d2) = (dir.join("d1"), dir.join("d2"));
                std::fs::create_dir(&d1).unwrap();
                std::fs::create_dir(&d2).unwrap();
                let (a, b) = (d1.join("a.bin"), d2.join("b.bin"));
                std::fs::write(&a, vec![5u8; 65536]).unwrap();
                let f = std::fs::File::options().write(true).open(&a).unwrap();
                f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(2_000_000_000)).unwrap();
                drop(f);
                std::fs::hard_link(&a, &b).unwrap();
                std::fs::write(d2.join("other.bin"), vec![3u8; 8192]).unwrap();
                let opts = Options { metric: m, ..opts.clone() };
                let mut tree = scan_of(&dir, &opts);
                assert_eq!(tree.files, 3, "{tag} {m:?}: two names and other.bin");

                change(&a);
                apply(&mut tree, &dir, std::slice::from_ref(&a), &opts);
                let fresh = scan_of(&dir, &opts);
                assert_eq!(fresh.files, 1, "{tag} {m:?}");
                assert_eq!((totals(&tree), tree.size), (totals(&fresh), fresh.size), "{tag} {m:?}: after changing {a:?}");
                for d in ["d1", "d2"] {
                    let at = |t: &Node| t.children.iter().find(|c| &*c.name == d).map(|n| (n.files, n.logical, n.alloc, n.children.len())).unwrap();
                    assert_eq!(at(&tree), at(&fresh), "{tag} {m:?}: folder {d}");
                }
                std::fs::remove_dir_all(&dir).ok();
            }
        }
    }

    /// Every item in `n` (found at `at`): its path, whether it's a folder, its files and size.
    fn items(at: &Path, n: &Node, out: &mut Vec<(PathBuf, bool, u64, u64)>) {
        out.push((at.to_path_buf(), n.is_dir, n.files, n.logical));
        for c in n.children.iter() {
            items(&at.join(&*c.name), c, out);
        }
    }

    fn listing(root: &Path, n: &Node) -> Vec<(PathBuf, bool, u64, u64)> {
        let mut v = Vec::new();
        items(root, n, &mut v);
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    fn ev(kind: EventKind, paths: &[&Path]) -> notify::Event {
        paths.iter().fold(notify::Event::new(kind), |e, p| e.add_path(p.to_path_buf()))
    }

    /// F-059: what can't be kept item by item turns into reading the whole analysis again,
    /// never into nothing: a notice that names nothing but asks for a rescan, more items than
    /// are kept, and (via `deliver`) notices lost for want of room or reported as errors.
    #[test]
    fn notices_that_cant_be_kept_read_everything_again() {
        use notify::event::{MetadataKind, ModifyKind};
        let root = PathBuf::from("/r");
        let whole = HashMap::from([(root.clone(), Seen { arrived: false, rescan: true })]);

        let mut g = Gather::new(&root);
        g.note(ev(EventKind::Modify(ModifyKind::Any), &[Path::new("/r/a")]));
        g.note(ev(EventKind::Access(notify::event::AccessKind::Any), &[Path::new("/r/b")]));
        g.note(ev(EventKind::Create(notify::event::CreateKind::Any), &[Path::new("/elsewhere/c")]));
        assert_eq!(g.pending.len(), 1, "{:?}", g.pending);
        // A folder's own permissions or owner changed: read it again (what can be read in it may differ).
        for k in [MetadataKind::Any, MetadataKind::Permissions, MetadataKind::Ownership] {
            let mut g = Gather::new(&root);
            g.note(ev(EventKind::Modify(ModifyKind::Metadata(k)), &[Path::new("/r/d")]));
            assert_eq!(g.pending.get(Path::new("/r/d")), Some(&Seen { arrived: false, rescan: true }), "{k:?}");
        }
        // A rescan request naming nothing.
        g.note(notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan));
        assert_eq!(g.pending, whole);
        g.note(ev(EventKind::Create(notify::event::CreateKind::Any), &[Path::new("/r/e")]));
        assert_eq!(g.pending, whole, "the whole analysis covers everything after it");

        // Too many items: the deepest fold into their folders, read again whole.
        let mut g = Gather::new(&root);
        let file = |i: usize| root.join(format!("d{}", i % 10)).join(format!("f{i}"));
        for i in 0..MAX_PENDING - 1 {
            g.note(ev(EventKind::Modify(ModifyKind::Any), &[&file(i)]));
        }
        g.note(ev(EventKind::Create(notify::event::CreateKind::Any), &[Path::new("/r/top.bin")]));
        assert_eq!(g.pending.len(), MAX_PENDING);
        g.note(ev(EventKind::Modify(ModifyKind::Any), &[&file(0)]));
        assert_eq!(g.pending.len(), MAX_PENDING, "one already kept is no more");
        g.note(ev(EventKind::Modify(ModifyKind::Any), &[Path::new("/r/d3/one-more")]));
        assert!(g.pending.len() <= MAX_PENDING / 2 + 1, "{}", g.pending.len());
        for i in 0..MAX_PENDING - 1 {
            let p = file(i);
            assert!(g.pending.iter().any(|(q, s)| *q == p || (s.rescan && p.starts_with(q))), "{p:?} is still covered");
        }
        assert!(g.pending[Path::new("/r/d3")].rescan);
        assert_eq!(g.pending[Path::new("/r/top.bin")], Seen { arrived: true, rescan: false }, "shallower items stay as they were");
        assert!(g.pending.contains_key(Path::new("/r/d3/one-more")));
        // Folding as far as it goes ends at the root, read again whole.
        let mut g = Gather::new(&root);
        for i in 0..5 {
            g.note(ev(EventKind::Modify(ModifyKind::Any), &[&root.join(format!("f{i}"))]));
        }
        g.fold(1);
        assert_eq!(g.pending, whole);

        // The system's callback: never waits, and a lost or failed notice is remembered.
        let (tx, rx) = mpsc::sync_channel(1);
        let lost = AtomicBool::new(false);
        let t = Instant::now();
        deliver(&tx, &lost, Ok(ev(EventKind::Any, &[Path::new("/r/a")])));
        assert!(!lost.load(Ordering::Acquire));
        deliver(&tx, &lost, Ok(ev(EventKind::Any, &[Path::new("/r/b")])));
        assert!(t.elapsed() < Duration::from_millis(500), "the callback doesn't wait for room");
        assert!(lost.swap(false, Ordering::AcqRel), "a notice with no room is lost, and says so");
        assert_eq!(rx.try_recv().unwrap().paths, vec![PathBuf::from("/r/a")]);
        deliver(&tx, &lost, Err(notify::Error::generic("dropped")));
        assert!(lost.load(Ordering::Acquire), "an error from the system counts as lost notices");
    }

    /// Reading folded folders again (too many items), or the whole analysis (lost notices),
    /// leaves the tree as a fresh scan with the same rules would, whatever changed: new,
    /// changed, deleted, renamed. A folded folder is read again although nothing new arrived.
    #[test]
    fn reading_everything_again_catches_up() {
        let dir = scratch("whole");
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a").join("old.bin"), vec![1u8; 3000]).unwrap();
        std::fs::write(dir.join("a").join("grow.bin"), vec![1u8; 100]).unwrap();
        std::fs::write(dir.join("gone.bin"), vec![1u8; 500]).unwrap();
        let opts = Options::default();
        let mut tree = scan_of(&dir, &opts);
        std::fs::write(dir.join("a").join("grow.bin"), vec![1u8; 9000]).unwrap();
        std::fs::remove_file(dir.join("gone.bin")).unwrap();
        std::fs::rename(dir.join("a").join("old.bin"), dir.join("moved.bin")).unwrap();
        std::fs::create_dir(dir.join("new")).unwrap();
        std::fs::write(dir.join("new").join("n.bin"), vec![1u8; 700]).unwrap();
        let changed = ["a/grow.bin", "gone.bin", "a/old.bin", "moved.bin", "new", "new/n.bin"];
        let notices = |g: &mut Gather| {
            for c in changed {
                g.note(ev(EventKind::Any, &[&dir.join(c)]));
            }
        };
        // Folded into their folders (`a` and `new`, read again whole), or the whole root.
        for keep in [4, 0] {
            let mut tree = tree.clone();
            let mut g = Gather::new(&dir);
            notices(&mut g);
            if keep == 0 {
                g.lose();
            } else {
                g.fold(keep);
                assert_eq!(g.pending.len(), 4, "{:?}", g.pending);
                assert!(g.pending[&dir.join("a")].rescan);
            }
            let b = reread_all(&dir, g.pending, &opts);
            super::super::menus::put_updates(&mut tree, &dir, b.items, opts.metric, &opts);
            assert_eq!(listing(&dir, &tree), listing(&dir, &scan_of(&dir, &opts)), "keep {keep}");
        }
        tree = scan_of(&dir, &opts);
        assert_eq!(tree.files, 3);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A watch begun for a scan that can't start says so (the analysis then shows "Changes may
    /// be missing"), and the walk isn't held up past the failure.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_watch_that_cant_start_says_so() {
        let missing = std::env::temp_dir().join(format!("filescape-livescan-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&missing);
        let (l, ready) = LiveScan::begin(missing, Options::default()).unwrap();
        let t = Instant::now();
        ready.wait(&AtomicBool::new(false));
        assert!(t.elapsed() < READY_WAIT, "a failure doesn't wait out the limit");
        assert!(l.incomplete());

        // A watch not running in time (here: the scan was cancelled while waiting) says so too.
        let (_tx, rx) = mpsc::channel();
        let ready = Ready { rx, incomplete: Arc::default() };
        let flag = ready.incomplete.clone();
        ready.wait(&AtomicBool::new(true));
        assert!(flag.load(Ordering::Relaxed));
    }

    /// F-059 end to end with the real watch: it starts before the walk; changes made after the
    /// walk read a folder and before the analysis is on screen (new, grown, deleted, renamed
    /// across folders, a new folder, a folder locked) are read again once it is armed, under the
    /// scan's rules, and so is a change made after that. Each time the tree and what couldn't be
    /// read end up as a fresh scan has them. Dropping the watch ends its thread.
    #[cfg(target_os = "macos")]
    #[test]
    fn changes_made_during_the_walk_are_caught_up() {
        use super::super::menus::unreadable_tests::{apply, Fixture};
        let Some(f) = Fixture::new("handoff") else { return };
        let opts = Options::default();
        let (mut l, ready) = LiveScan::begin(f.root.clone(), opts.clone()).unwrap();
        ready.wait(&AtomicBool::new(false));
        assert!(!l.incomplete(), "the watch started");
        let thread_holds = l.incomplete.clone();
        // The walk.
        let (mut tree, mut bad) = f.scan(&opts);
        assert_eq!(bad.len(), 2);
        // Changes in folders it already read, before the result is on screen.
        std::fs::write(f.p("ok/new.bin"), vec![2u8; 5000]).unwrap();
        std::fs::write(f.p("ok/f.bin"), vec![2u8; 9000]).unwrap();
        std::fs::write(f.p("ok/old.bin"), vec![2u8; 300]).unwrap();
        std::fs::create_dir(f.p("fresh")).unwrap();
        std::fs::write(f.p("fresh/a.bin"), vec![2u8; 700]).unwrap();
        std::fs::rename(f.p("ok/old.bin"), f.p("fresh/moved.bin")).unwrap();
        f.unlock("lock_b");
        std::fs::remove_file(f.p("lock_b/f.bin")).unwrap();
        f.lock("lock_b");
        f.lock("empty");
        // Nothing is read again until the result is on screen.
        std::thread::sleep(QUIET + Duration::from_millis(600));
        assert!(l.take().is_none(), "nothing before arming");
        l.arm(1, &egui::Context::default());

        let mut catch_up = |tree: &mut Node, bad: &mut BTreeSet<PathBuf>, what: &str| {
            let until = Instant::now() + Duration::from_secs(25);
            loop {
                let (fresh, fresh_bad) = f.scan(&opts);
                if listing(&f.root, tree) == listing(&f.root, &fresh) && *bad == fresh_bad {
                    return;
                }
                assert!(Instant::now() < until, "{what}: still differs from a fresh scan\n tree {:?}\n fresh {:?}\n bad {bad:?} vs {fresh_bad:?}", listing(&f.root, tree), listing(&f.root, &fresh));
                match l.take() {
                    Some(b) => {
                        apply(tree, bad, &f.root, b, &opts);
                        l.applied(Duration::ZERO);
                    }
                    None => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        };
        catch_up(&mut tree, &mut bad, "changes during the walk");
        assert!(bad.contains(&f.p("empty")), "a folder locked during the walk counts as unreadable");
        assert!(tree.children.iter().any(|c| &*c.name == "fresh"));

        // A change while catching up (after arming), and a folder unlocked again.
        std::fs::write(f.p("fresh/later.bin"), vec![3u8; 1234]).unwrap();
        f.unlock("empty");
        catch_up(&mut tree, &mut bad, "a change after arming");
        assert!(!bad.contains(&f.p("empty")));

        drop(l);
        let until = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&thread_holds) > 1 {
            assert!(Instant::now() < until, "the watch thread ends when the watch is dropped");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn partial_downloads_are_left_out() {
        assert!(partial_download(Path::new("Downloads/movie.mp4.crdownload")));
        assert!(partial_download(Path::new("big.iso.part")));
        assert!(partial_download(Path::new("Downloads/x.zip.download/x.zip")));
        assert!(!partial_download(Path::new("Downloads/movie.mp4")));
        assert!(!partial_download(Path::new("parts/notes.txt")));
    }

    #[test]
    fn maps_real_paths_back_to_the_scanned_one() {
        let (root, real) = (Path::new("/var/x"), Path::new("/private/var/x"));
        assert_eq!(inside(Path::new("/private/var/x/a.txt"), root, real), Some(PathBuf::from("/var/x/a.txt")));
        assert_eq!(inside(Path::new("/var/x/a.txt"), root, real), Some(PathBuf::from("/var/x/a.txt")));
        assert_eq!(inside(Path::new("/elsewhere/a.txt"), root, real), None);
    }

    /// A file written into a scanned folder shows up in the batch with its size; a partial
    /// download doesn't, and its final name does once it's renamed.
    #[test]
    fn notices_new_and_finished_downloads() {
        let dir = std::env::temp_dir().join(format!("filescape-livescan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let opts = Options::default();
        let tree = Arc::new(scan::scan(&dir, &opts, &Progress::default(), &scan::new_live(&dir)));
        let (tx, rx) = mpsc::channel();
        let (taken, stop) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let sh = Shared { taken: taken.clone(), gap_ms: Arc::default(), stop: stop.clone(), incomplete: Arc::default() };
        let d = dir.clone();
        let th = std::thread::spawn(move || run(d, Some(tree), opts, tx, sh, None, || {}));
        let wait_for = |rx: &mpsc::Receiver<Batch>, want: &Path, secs: f32| -> Option<Node> {
            let until = Instant::now() + Duration::from_secs_f32(secs);
            while Instant::now() < until {
                if let Ok(b) = rx.recv_timeout(Duration::from_millis(200)) {
                    assert!(b.items.iter().all(|(p, _)| !p.to_string_lossy().ends_with(".crdownload") || !p.exists()));
                    taken.store(true, Ordering::Release);
                    if let Some((_, n)) = b.items.into_iter().find(|(p, _)| p == want) {
                        return n;
                    }
                }
            }
            None
        };
        let wait = |rx: &mpsc::Receiver<Batch>, want: &Path| wait_for(rx, want, 8.0);
        // The system only reports changes made after the watch has started, which under load
        // can take well over the 400 ms this test used to sleep: write a marker until it's seen.
        let ready = (0..10).any(|i| {
            let marker = dir.join(format!("ready-{i}"));
            std::fs::write(&marker, b"x").unwrap();
            wait_for(&rx, &marker, 3.0).is_some()
        });
        assert!(ready, "watching started");

        std::fs::write(dir.join("sub").join("new.bin"), vec![0u8; 5000]).unwrap();
        std::fs::write(dir.join("film.mp4.crdownload"), vec![0u8; 100]).unwrap();
        let n = wait(&rx, &dir.join("sub").join("new.bin")).expect("new file noticed");
        assert_eq!(n.logical, 5000);

        std::fs::rename(dir.join("film.mp4.crdownload"), dir.join("film.mp4")).unwrap();
        let n = wait(&rx, &dir.join("film.mp4")).expect("finished download noticed");
        assert_eq!(n.logical, 100);

        std::fs::create_dir(dir.join("fresh")).unwrap();
        std::fs::write(dir.join("fresh").join("a.txt"), b"hello").unwrap();
        let n = wait(&rx, &dir.join("fresh")).expect("new folder noticed");
        assert!(n.is_dir);

        stop.store(true, Ordering::Relaxed);
        th.join().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
