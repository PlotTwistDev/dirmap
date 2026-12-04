//! Keeping Storage Analysis up to date with changes made after the scan: a download landing in
//! Downloads, a file deleted in Finder, a folder moved in.
//!
//! A thread asks the system for change notices below the scanned folder (FSEvents on macOS and
//! ReadDirectoryChangesW on Windows watch the whole tree at once; on Linux, inotify watches each
//! scanned folder on its own, up to a limit). Notices are gathered until things go quiet, then
//! only the items they name are read again: a file costs one `stat`, and a folder is scanned only
//! when it is new (created or moved in). Nothing is opened, so cloud files stay in the cloud.
//! The fresh items go to the UI, which puts them into the tree with `apply_updates`.

use super::*;
use notify::{EventKind, RecursiveMode, Watcher as _};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// Wait this long after the last notice before reading again…
const QUIET: Duration = Duration::from_millis(900);
/// …but no longer than this while something keeps changing (a download being written).
const MOST: Duration = Duration::from_secs(4);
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
    /// A batch that arrived while something else was changing the tree.
    held: Option<Batch>,
}

impl Drop for LiveScan {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What notices said about one path.
#[derive(Default, Clone, Copy)]
struct Seen {
    /// Created, moved or renamed (a folder is only scanned again for these).
    arrived: bool,
    /// The system lost track and asks for this folder to be read again.
    rescan: bool,
}

impl LiveScan {
    /// Start watching `root`, whose analysis is `tree`. `opts` are the scan's own, so items
    /// read again follow the same rules (skipped folders, hidden files, cloud drives…).
    pub fn start(root: PathBuf, at: i64, tree: Arc<Node>, opts: Options, ctx: egui::Context) -> LiveScan {
        let (tx, rx) = mpsc::channel();
        let taken = Arc::new(AtomicBool::new(true));
        let gap_ms = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (t, g, s, r) = (taken.clone(), gap_ms.clone(), stop.clone(), root.clone());
        let _ = std::thread::Builder::new().name("filescape-livescan".into()).spawn(move || {
            run(r, tree, opts, tx, t, g, s, move || ctx.request_repaint());
        });
        LiveScan { key: (root, at), rx, taken, gap_ms, stop, held: None }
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

#[allow(clippy::too_many_arguments)]
fn run(
    root: PathBuf,
    tree: Arc<Node>,
    opts: Options,
    tx: mpsc::Sender<Batch>,
    taken: Arc<AtomicBool>,
    gap_ms: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    wake: impl Fn(),
) {
    let (ev_tx, ev_rx) = mpsc::channel::<notify::Event>();
    let Ok(mut w) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let _ = ev_tx.send(ev);
        }
    }) else {
        return;
    };
    // The system may name paths by their real location (/private/var for /var on macOS).
    let real = root.canonicalize().unwrap_or_else(|_| root.clone());
    #[cfg(target_os = "linux")]
    let mut watched = {
        let dirs = tree_dirs(&root, &tree, LINUX_MAX_WATCHES);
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
        return;
    }
    drop(tree);

    let mut pending: HashMap<PathBuf, Seen> = HashMap::new();
    let mut first = Instant::now();
    let mut last = Instant::now();
    let mut sent = Instant::now() - Duration::from_secs(60);
    while !stop.load(Ordering::Relaxed) {
        match ev_rx.recv_timeout(Duration::from_millis(250)) {
            Ok(ev) => {
                if matches!(ev.kind, EventKind::Access(_)) {
                    continue;
                }
                let arrived = matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)) | EventKind::Any | EventKind::Other);
                let rescan = ev.need_rescan();
                for p in ev.paths {
                    let Some(p) = inside(&p, &root, &real) else { continue };
                    if pending.is_empty() {
                        first = Instant::now();
                    }
                    let s = pending.entry(p).or_default();
                    s.arrived |= arrived;
                    s.rescan |= rescan;
                }
                last = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if pending.is_empty() || !taken.load(Ordering::Acquire) {
            continue;
        }
        let now = Instant::now();
        let quiet = now - last >= QUIET || now - first >= MOST;
        if !quiet || now - sent < Duration::from_millis(gap_ms.load(Ordering::Relaxed)) {
            continue;
        }
        let todo = std::mem::take(&mut pending);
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
    /// Keep the watch on the analysis on screen running, and put what it found into the tree.
    /// Call once per frame.
    pub(super) fn live_poll(&mut self, ctx: &egui::Context) {
        let wanted = self.settings.watch_changes
            && self.tree.is_some()
            && !crate::fsys::remote::is_remote(&self.scanned_path)
            && !crate::fsys::archive::inside(&self.scanned_path)
            && !self.ejecting(&self.scanned_path);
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
        let (taken, gap, stop) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (d, t, g, s) = (dir.clone(), taken.clone(), gap.clone(), stop.clone());
        let th = std::thread::spawn(move || run(d, tree, opts, tx, t, g, s, || {}));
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
