//! Reading folders for the preview panel's folder tree, a level at a time.
//!
//! A few reader threads take folders from a queue, newest first, and hand back what is
//! directly inside each one, folders first. Nothing here reads a file's data or follows a link,
//! so a cloud folder downloads nothing and a link can't lead round in a loop. Choosing another
//! folder drops the reads still queued for the last one ([`Reader::forget_queue`]); results that
//! arrive anyway still go in the cache, which makes going back to a folder instant.

use crate::fsys::listing::{self, Entry};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Files kept per folder, at most: the tree only lists them when asked to, and counts the rest.
const FILES_KEPT: usize = 2000;
/// Folders remembered.
const CACHE_MAX: usize = 3000;
/// A remembered folder older than this is read again in the background (still shown meanwhile).
const FRESH: Duration = Duration::from_secs(20);
/// Reader threads.
const THREADS: usize = 4;

/// What one folder holds.
pub struct Read {
    pub path: PathBuf,
    /// Its folders, A to Z (links to folders among them).
    pub dirs: Vec<Entry>,
    /// Its files, A to Z, the first [`FILES_KEPT`].
    pub files: Vec<Entry>,
    /// How many files it has in all, and how many of them are only (or partly) in the cloud.
    pub file_count: u64,
    pub not_local: u64,
    /// Where each link among `dirs` points, by name.
    pub links: HashMap<Box<str>, PathBuf>,
    /// Why it couldn't be read (or not completely).
    pub error: Option<String>,
    /// It couldn't be opened at all because of permissions.
    pub denied: bool,
    pub at: Instant,
}

impl Read {
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.file_count == 0 && self.error.is_none()
    }
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<PathBuf>,
    stop: bool,
}

pub struct Reader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    rx: mpsc::Receiver<Read>,
    tx: mpsc::Sender<Read>,
    started: bool,
    cache: HashMap<PathBuf, Arc<Read>>,
    /// Asked for and not back yet.
    pending: std::collections::HashSet<PathBuf>,
    waker: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Default for Reader {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Reader { queue: Arc::default(), rx, tx, started: false, cache: HashMap::new(), pending: Default::default(), waker: None }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let (q, cv) = &*self.queue;
        if let Ok(mut q) = q.lock() {
            q.stop = true;
            q.jobs.clear();
        }
        cv.notify_all();
    }
}

impl Reader {
    /// Called from a reader thread whenever a folder has been read (to repaint the window).
    pub fn set_waker(&mut self, f: impl Fn() + Send + Sync + 'static) {
        self.waker = Some(Box::new(f));
    }

    fn start(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        let wake: Arc<dyn Fn() + Send + Sync> = match self.waker.take() {
            Some(w) => Arc::from(w),
            None => Arc::new(|| {}),
        };
        for i in 0..THREADS {
            let (queue, tx, wake) = (self.queue.clone(), self.tx.clone(), wake.clone());
            let _ = std::thread::Builder::new().name(format!("filescape-tree-{i}")).spawn(move || {
                loop {
                    let path = {
                        let (q, cv) = &*queue;
                        let mut g = q.lock().unwrap();
                        loop {
                            if g.stop {
                                return;
                            }
                            if let Some(p) = g.jobs.pop_back() {
                                break p;
                            }
                            g = cv.wait(g).unwrap();
                        }
                    };
                    if tx.send(read(&path)).is_err() {
                        return;
                    }
                    wake();
                }
            });
        }
    }

    /// Take what the readers have finished. True if anything arrived.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(r) = self.rx.try_recv() {
            self.pending.remove(&r.path);
            self.cache.insert(r.path.clone(), Arc::new(r));
            any = true;
        }
        if self.cache.len() > CACHE_MAX {
            // Forget the oldest reads.
            let mut ages: Vec<(Instant, PathBuf)> = self.cache.iter().map(|(p, r)| (r.at, p.clone())).collect();
            ages.sort();
            for (_, p) in ages.into_iter().take(self.cache.len() - CACHE_MAX * 3 / 4) {
                self.cache.remove(&p);
            }
        }
        any
    }

    /// What is known of `path`, asking for it (or for a fresher copy) when needed.
    pub fn get(&mut self, path: &Path) -> Option<Arc<Read>> {
        let have = self.cache.get(path).cloned();
        if have.as_ref().is_none_or(|r| r.at.elapsed() > FRESH) {
            self.ask(path);
        }
        have
    }

    /// What is known of `path`, without asking for anything.
    pub fn peek(&self, path: &Path) -> Option<&Arc<Read>> {
        self.cache.get(path)
    }

    /// Queue `path` to be read (most recently asked first).
    pub fn ask(&mut self, path: &Path) {
        if self.pending.contains(path) {
            return;
        }
        self.start();
        self.pending.insert(path.to_path_buf());
        let (q, cv) = &*self.queue;
        q.lock().unwrap().jobs.push_back(path.to_path_buf());
        cv.notify_one();
    }

    /// Drop every read still waiting in the queue (another folder was chosen).
    pub fn forget_queue(&mut self) {
        let (q, _) = &*self.queue;
        let mut g = q.lock().unwrap();
        for p in g.jobs.drain(..) {
            self.pending.remove(&p);
        }
    }

    /// Still being read.
    pub fn busy(&self, path: &Path) -> bool {
        self.pending.contains(path)
    }
}

/// Read one folder: from a server, inside an archive, or on this computer.
pub fn read(path: &Path) -> Read {
    let mut out = Read { path: path.to_path_buf(), dirs: Vec::new(), files: Vec::new(), file_count: 0, not_local: 0, links: HashMap::new(), error: None, denied: false, at: Instant::now() };
    let mut entries = Vec::new();
    if crate::fsys::remote::is_remote(path) {
        match crate::fsys::remote::list(path) {
            Ok(e) => entries = e,
            Err(e) => out.error = Some(e),
        }
    } else if let Some((archive, inner)) = crate::fsys::archive::split(path)
        && archive.is_file()
    {
        match crate::fsys::archive::list(&archive, &inner) {
            Ok(e) => entries = e,
            Err(e) => out.error = Some(e),
        }
    } else {
        match fs::read_dir(path) {
            Ok(rd) => {
                let mut skipped = 0u64;
                for e in rd {
                    match e.ok().and_then(|e| {
                        let en = listing::entry(&e)?;
                        if en.is_link && en.is_dir
                            && let Ok(t) = fs::read_link(e.path())
                        {
                            out.links.insert(en.name.clone(), if t.is_absolute() { t } else { path.join(t) });
                        }
                        Some(en)
                    }) {
                        Some(en) => entries.push(en),
                        None => skipped += 1,
                    }
                }
                if skipped > 0 {
                    out.error = Some(format!("{skipped} item{} couldn't be read.", if skipped == 1 { "" } else { "s" }));
                }
            }
            Err(e) => {
                out.denied = e.kind() == std::io::ErrorKind::PermissionDenied;
                out.error = Some(listing::describe(&e));
            }
        }
    }
    let key = |e: &Entry| e.name.to_lowercase();
    let (mut dirs, mut files): (Vec<Entry>, Vec<Entry>) = entries.into_iter().partition(|e| e.is_dir && !crate::apps::own_icon(e.bundle) && crate::packages::kind(&e.name).is_none());
    dirs.sort_by_cached_key(|e| NaturalKey(key(e)));
    out.file_count = files.len() as u64;
    out.not_local = files.iter().filter(|f| f.not_local()).count() as u64;
    files.sort_by_cached_key(|e| NaturalKey(key(e)));
    files.truncate(FILES_KEPT);
    out.dirs = dirs;
    out.files = files;
    out
}

/// A name ordered with its numbers in order (`2` before `10`).
#[derive(PartialEq, Eq)]
struct NaturalKey(String);

impl PartialOrd for NaturalKey {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for NaturalKey {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        crate::inspect::natural(&self.0, &o.0)
    }
}

/// Places where reading many folders at once is slow or costs something: servers, network
/// shares, mounted cloud drives and archives. The tree opens only one level there by itself.
pub fn slow_place(path: &Path, drives: &[crate::drives::Drive]) -> bool {
    if crate::fsys::remote::is_remote(path) || crate::fsys::archive::split(path).is_some() {
        return true;
    }
    if crate::drives::holding(path, drives).is_some_and(|d| d.network || d.info.kind == crate::drives::Kind::Network) {
        return true;
    }
    if cfg!(windows) && path.to_string_lossy().starts_with(r"\\") {
        return true;
    }
    crate::cloud::root_of(&crate::cloud::known(), path).is_some_and(|r| r.kind == crate::cloud::Kind::Mount)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_folders_first_in_natural_order() {
        let d = std::env::temp_dir().join(format!("ftree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for n in ["b10", "b2", "A1"] {
            fs::create_dir_all(d.join(n)).unwrap();
        }
        fs::write(d.join("z.txt"), b"hi").unwrap();
        fs::write(d.join("a.txt"), b"hi").unwrap();
        let r = read(&d);
        let names: Vec<&str> = r.dirs.iter().map(|e| &*e.name).collect();
        assert_eq!(names, ["A1", "b2", "b10"]);
        assert_eq!(r.file_count, 2);
        assert_eq!(&*r.files[0].name, "a.txt");
        assert!(read(&d.join("b2")).is_empty());
        assert!(read(&d.join("missing")).error.is_some());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&d, d.join("A1/loop")).unwrap();
            let r = read(&d.join("A1"));
            assert!(r.dirs[0].is_link);
            assert_eq!(r.links.get("loop").map(PathBuf::as_path), Some(d.as_path()));
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn reader_threads_deliver_and_cache() {
        let d = std::env::temp_dir().join(format!("ftree-r-{}", std::process::id()));
        fs::create_dir_all(d.join("x")).unwrap();
        let mut r = Reader::default();
        assert!(r.get(&d).is_none());
        let t = Instant::now();
        while r.peek(&d).is_none() && t.elapsed() < Duration::from_secs(5) {
            r.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(r.peek(&d).unwrap().dirs.len(), 1);
        assert!(!r.busy(&d));
        let _ = fs::remove_dir_all(&d);
    }
}
