//! Copying and moving with name clashes handled, and Undo.
//!
//! `transfer` asks what to do each time an item would land on one that's already there
//! (Replace, Keep Both, Skip, Merge for two folders, or Stop), through a callback, so the UI
//! can ask the user while the work waits on a worker thread. Every change it makes is recorded
//! as a `Step`; `undo` plays the steps back in reverse. Replaced items go to the Recycle Bin or
//! Trash first, and the bin is searched for where they went, so Undo can put them back.

use crate::actions;
use crate::fsys::{archive, remote};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Files at least this big are copied in pieces, so a pause or a stop takes effect within the
/// file and progress moves smoothly; smaller ones are copied by the system in one go.
const CHUNKED_FROM: u64 = 32 << 20;
const CHUNK: usize = 4 << 20;

/// Pause, stop and progress for a running transfer, shared with the UI.
#[derive(Default, Debug)]
pub struct Ctl {
    pub paused: AtomicBool,
    pub stop: AtomicBool,
    /// Bytes to copy and copied (copies, and moves between drives).
    pub bytes_total: AtomicU64,
    pub bytes_done: AtomicU64,
    /// Top-level items to place, and placed.
    pub items_total: AtomicU64,
    pub items_done: AtomicU64,
    /// Still adding up what's to be copied.
    pub counting: AtomicBool,
    /// The file being copied now.
    pub current: Mutex<String>,
}

impl Ctl {
    /// Wait while paused. False once stopped.
    pub fn go_on(&self) -> bool {
        while self.paused.load(Ordering::Relaxed) && !self.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.stop.load(Ordering::Relaxed)
    }

    fn stopped() -> io::Error {
        io::Error::new(io::ErrorKind::Interrupted, "stopped")
    }
}

/// Bytes in the files under `p`, stopping early if asked to.
pub fn bytes_in(p: &Path, ctl: &Ctl) -> u64 {
    if remote::is_remote(p) {
        return remote::bytes_in(p, ctl);
    }
    if let Some((_, size, _)) = archive::item(p) {
        return size;
    }
    let Ok(md) = fs::symlink_metadata(p) else { return 0 };
    if md.is_dir() && !md.file_type().is_symlink() {
        let Ok(rd) = fs::read_dir(p) else { return 0 };
        let mut sum = 0;
        for e in rd.flatten() {
            if ctl.stop.load(Ordering::Relaxed) {
                break;
            }
            sum += bytes_in(&e.path(), ctl);
        }
        sum
    } else {
        md.len()
    }
}

/// Copy a file or folder tree, honouring pause and stop and counting progress. The copy keeps
/// each file's permissions and modified time.
pub fn copy_tree(src: &Path, dest: &Path, ctl: &Ctl) -> io::Result<()> {
    if !ctl.go_on() {
        return Err(Ctl::stopped());
    }
    // To or from a server.
    if remote::is_remote(src) || remote::is_remote(dest) {
        return remote::copy_tree(src, dest, ctl);
    }
    // Out of an archive: extracted.
    if archive::inside(src) && archive::item(src).is_some() {
        return archive::extract_path(src, dest, ctl);
    }
    let md = fs::symlink_metadata(src)?;
    if md.is_dir() && !md.file_type().is_symlink() {
        fs::create_dir(dest)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_tree(&e.path(), &dest.join(e.file_name()), ctl)?;
        }
        Ok(())
    } else if md.is_file() {
        if let Ok(mut c) = ctl.current.lock() {
            *c = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        }
        if md.len() < CHUNKED_FROM {
            fs::copy(src, dest)?;
            ctl.bytes_done.fetch_add(md.len(), Ordering::Relaxed);
            return Ok(());
        }
        let mut from = fs::File::open(src)?;
        let mut to = fs::File::create(dest)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if !ctl.go_on() {
                return Err(Ctl::stopped());
            }
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            ctl.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        }
        to.flush()?;
        if let Ok(m) = md.modified() {
            let _ = to.set_modified(m);
        }
        drop(to);
        let _ = fs::set_permissions(dest, md.permissions());
        Ok(())
    } else {
        actions::copy_all(src, dest)
    }
}

/// Where an item went in the Recycle Bin or Trash, to put it back.
#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    /// The item itself, inside the bin.
    pub in_bin: PathBuf,
    /// The bin's note of where it came from (removed when it's put back).
    pub info: Option<PathBuf>,
    /// Which item was binned, read before it went and checked again at `in_bin` (F-035). Undo
    /// puts back only that item. `None` when it couldn't be told.
    pub id: Option<Ident>,
}

impl Receipt {
    /// This receipt, recording `before` (the identity of the item read before it was binned)
    /// only if what is at `in_bin` now is that item (F-035). A bin that copied it, or found
    /// some other item, leaves it `None`, and Undo then refuses to put it back.
    pub(crate) fn bound(self, before: Option<Ident>) -> Receipt {
        let id = still(&self.in_bin, before);
        Receipt { id, ..self }
    }
}

/// Which item a step made or moved: its device and file number, read without following a link
/// (F-015). Renames keep it; a copy has its own. On Linux also its birth time (`born`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ident(u64, u64, u64);

#[cfg(unix)]
fn id_of(m: &fs::Metadata) -> Option<Ident> {
    use std::os::unix::fs::MetadataExt;
    Some(Ident(m.dev(), m.ino(), born(m)))
}

/// When an item was made, in nanoseconds, where Linux can say (statx birth time), else 0.
/// ext4 gives a new file the inode number of one just removed (seen on Linux 6.18; XFS, btrfs
/// and tmpfs did not in the same probe, but nothing promises it), so device and
/// inode alone can take a replacement for the item that was there (L-003). A rename keeps the
/// birth time; a new file has its own. File systems without one (FUSE exFAT, older kernels)
/// fall back to device and inode only.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn born(m: &fs::Metadata) -> u64 {
    #[cfg(target_os = "linux")]
    {
        m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = m;
        0
    }
}
#[cfg(not(unix))]
fn id_of(_: &fs::Metadata) -> Option<Ident> {
    None
}

/// The identity of what is at `p` now, without following a link. `None` on a server, where
/// the system gives none, or when it can't be read.
pub fn ident(p: &Path) -> Option<Ident> {
    if remote::is_remote(p) {
        return None;
    }
    fs::symlink_metadata(p).ok().as_ref().and_then(id_of)
}

/// `id`, if what is at `p` now is still that item.
fn still(p: &Path, id: Option<Ident>) -> Option<Ident> {
    id.filter(|i| ident(p) == Some(*i))
}

/// Whether items at `p` can be told apart by identity: on this computer, on Unix. Elsewhere
/// (servers, Windows) they can't yet, and Undo refuses to bin, delete or move back what is
/// there, rather than go by name and time (Q-009, Rich 2026-12-03).
fn identifiable(p: &Path) -> bool {
    cfg!(unix) && !remote::is_remote(p)
}

/// One change to the disk, recorded so it can be undone.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A new item (a copy, a new folder or file), and which item it was. Undo sends it to the
    /// bin, if it's still that item.
    Created(PathBuf, Option<Ident>),
    /// Moved or renamed, and which item was moved. Undo moves it back, if it's still that item.
    Moved { from: PathBuf, to: PathBuf, id: Option<Ident> },
    /// Sent to the bin. Undo puts it back, if the bin could be searched.
    Trashed { original: PathBuf, receipt: Option<Receipt> },
    /// An empty folder removed after its contents were moved into another (Merge). Undo makes
    /// it again.
    RemovedDir(PathBuf),
    /// Deleted for good (replaced on a server, which has no bin). Can't be undone.
    Deleted(PathBuf),
}

impl Step {
    /// A new item at `p`. Call straight after making it: its identity is read from `p` now.
    pub fn made(p: &Path) -> Step {
        Step::Created(p.to_path_buf(), ident(p))
    }

    /// An item moved from `from` to `to`, where `before` is its identity read at `from` before
    /// the move. It's recorded only if what is at `to` now is that same item.
    pub fn moved(from: &Path, to: &Path, before: Option<Ident>) -> Step {
        Step::Moved { from: from.to_path_buf(), to: to.to_path_buf(), id: still(to, before) }
    }
}

/// Undo takes away or moves back only the item its step made or moved (F-015). An item whose
/// identity wasn't recorded, that isn't the one there now, or that is where items can't be told
/// apart (servers, Windows: Q-009) is left where it is, and the step stays. (Something could
/// still replace it between this check and the move.)
fn ours(p: &Path, id: Option<Ident>) -> Result<(), String> {
    let shown = crate::fsys::PathShow::shown(p);
    if !identifiable(p) {
        let place = if remote::is_remote(p) { "on a server" } else { "on this system" };
        return Err(format!(
            "Filescape couldn't tell whether {shown} is still the item it put there (it can't tell items apart {place} yet), so it was left where it is. Undo it yourself if it is."
        ));
    }
    match id {
        Some(id) if ident(p) == Some(id) => Ok(()),
        Some(_) => Err(format!("{shown} has been replaced by another item since, so that item was left where it is.")),
        None => Err(format!("Filescape couldn't tell whether {shown} is still the item it put there (it may have been replaced), so it was left where it is.")),
    }
}

/// What's at a path, on disk or on a server: (folder, bytes, modified). Links aren't followed.
fn stat(p: &Path) -> io::Result<(bool, u64, Option<SystemTime>)> {
    if remote::is_remote(p) {
        return remote::meta(p).map(|m| (m.is_dir, m.len, m.modified_time()));
    }
    fs::symlink_metadata(p).map(|md| (md.is_dir(), md.len(), md.modified().ok()))
}

fn exists(p: &Path) -> bool {
    stat(p).is_ok()
}

/// Whether something is at a path, for Undo: `Ok(false)` only when the drive or server says
/// nothing is (NotFound). Any other failure (permission denied, timed out, a drive or server
/// gone) says nothing about the item, so it's an error, not "gone" (F-017).
fn presence(p: &Path) -> Result<bool, String> {
    match stat(p) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!(
            "Couldn't check {} ({}), so it was left on Undo.",
            crate::fsys::PathShow::shown(p),
            if remote::is_remote(p) { remote::describe(&e) } else { e.to_string() }
        )),
    }
}

/// What to do when an item would land on one with the same name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    /// The one that's there goes to the bin, and this one takes its place.
    Replace,
    /// This one gets a free name ("photo 2.jpg").
    KeepBoth,
    /// Leave this one where it is.
    Skip,
    /// Two folders: put this one's contents into the other, asking again about clashes inside.
    Merge,
    /// Stop: nothing more is copied or moved.
    Stop,
}

/// A clash, with what's needed to decide.
#[derive(Clone, Debug)]
pub struct Clash {
    pub src: PathBuf,
    pub dest: PathBuf,
    pub src_dir: bool,
    pub dest_dir: bool,
    pub src_size: u64,
    pub dest_size: u64,
    pub src_modified: Option<SystemTime>,
    pub dest_modified: Option<SystemTime>,
}

/// What a transfer did.
#[derive(Default, Debug)]
pub struct Outcome {
    /// The items as they now are in the destination (top level only).
    pub made: Vec<PathBuf>,
    /// Paths that changed (sources moved away, destinations), to read again.
    pub touched: Vec<PathBuf>,
    pub steps: Vec<Step>,
    pub errors: Vec<String>,
    pub skipped: usize,
    pub stopped: bool,
}

/// Copy or move `sources` into `dest_dir`. `ask` decides each clash.
#[cfg(test)]
pub fn transfer(sources: &[PathBuf], dest_dir: &Path, copy: bool, ask: &mut dyn FnMut(&Clash) -> Choice) -> Outcome {
    transfer_with(sources, dest_dir, copy, ask, &Ctl::default())
}

/// `transfer`, which can be paused and stopped through `ctl` and reports its progress there.
pub fn transfer_with(sources: &[PathBuf], dest_dir: &Path, copy: bool, ask: &mut dyn FnMut(&Clash) -> Choice, ctl: &Ctl) -> Outcome {
    let mut out = Outcome::default();
    // A caller running several of these as one job (a sync) sets the totals for all of it first.
    let preset = ctl.bytes_total.load(Ordering::Relaxed) > 0;
    if !preset {
        ctl.items_total.store(sources.len() as u64, Ordering::Relaxed);
    }
    if copy && !preset {
        ctl.counting.store(true, Ordering::Relaxed);
        let total = sources.iter().map(|s| bytes_in(s, ctl)).sum();
        ctl.bytes_total.store(total, Ordering::Relaxed);
        ctl.counting.store(false, Ordering::Relaxed);
        // Say so before starting rather than stopping half way with a full drive.
        if let Some(short) = short_of_space(dest_dir, total) {
            out.errors.push(short);
            return out;
        }
    }
    for s in sources {
        if out.stopped || !ctl.go_on() {
            out.stopped = true;
            break;
        }
        if let Some(p) = place(s, dest_dir, copy, ask, &mut out, ctl) {
            out.made.push(p);
        }
        ctl.items_done.fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// "Not enough space…" when copying `bytes` into `dest_dir` won't fit on its drive (this
/// computer's drives only; a server says so itself).
fn short_of_space(dest_dir: &Path, bytes: u64) -> Option<String> {
    if remote::is_remote(dest_dir) || archive::inside(dest_dir) {
        return None;
    }
    let free = crate::drives::free_at(dest_dir)?;
    (bytes > free).then(|| {
        let name = dest_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| crate::fsys::PathShow::shown(dest_dir));
        format!("Not enough space for this in {name}: it needs {}, and the drive has {} free. Nothing was copied.", crate::scan::human(bytes), crate::scan::human(free))
    })
}

/// Why a file operation failed, in words: the specific reason where there is one.
pub fn why(e: &io::Error) -> String {
    use io::ErrorKind::*;
    match e.kind() {
        PermissionDenied => "you don't have permission".into(),
        StorageFull | QuotaExceeded => "the drive is full".into(),
        ReadOnlyFilesystem => "the drive is read-only".into(),
        NotFound => "it isn't there any more".into(),
        FileTooLarge => "it's too big for the drive's format (FAT32 drives hold files up to 4 GB)".into(),
        InvalidFilename => "its name isn't allowed on that drive".into(),
        NetworkUnreachable | HostUnreachable | NetworkDown | NotConnected | ConnectionReset | ConnectionAborted | TimedOut | StaleNetworkFileHandle => {
            "the network location isn't available".into()
        }
        _ => e.to_string(),
    }
}

/// Whether binning or deleting `target` would take `src` with it: by name, or on this Mac through
/// a folder reached another way (a symlinked parent, or a name in another case on a
/// case-insensitive volume). The last part of each path isn't followed: replacing a link bins the
/// link, not what it points to.
fn holds(target: &Path, src: &Path) -> bool {
    if src.starts_with(target) {
        return true;
    }
    if remote::is_remote(target) || remote::is_remote(src) {
        return false;
    }
    fn real(p: &Path) -> Option<PathBuf> {
        Some(p.parent()?.canonicalize().ok()?.join(p.file_name()?))
    }
    if matches!((real(src), real(target)), (Some(s), Some(t)) if s.starts_with(&t)) {
        return true;
    }
    // Names can differ only in case and still be one folder, so compare the folders themselves:
    // is the target folder the source, or one of the folders the source really sits in?
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| fs::symlink_metadata(p).ok().map(|m| (m.is_dir(), m.dev(), m.ino()));
        if let Some(t @ (true, _, _)) = id(target) {
            if id(src) == Some(t) {
                return true;
            }
            if let Some(parent) = src.parent().and_then(|p| p.canonicalize().ok()) {
                return parent.ancestors().any(|a| id(a) == Some(t));
            }
        }
    }
    false
}

/// Whether `dir` is the folder `src` or inside it: by name, or reached another way (through a
/// symlink, or a name in another case on a case-insensitive volume). Putting `src` there would
/// copy it into itself without end. `src` itself isn't followed: placing a link places the link.
fn inside(dir: &Path, src: &Path) -> bool {
    if dir.starts_with(src) {
        return true;
    }
    if remote::is_remote(dir) || remote::is_remote(src) || !fs::symlink_metadata(src).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let (Ok(s), Ok(d)) = (src.canonicalize(), dir.canonicalize()) else { return false };
    if d.starts_with(&s) {
        return true;
    }
    // A canonical name can keep the case it was typed in, so compare the folders themselves.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        if let Some(s) = id(&s) {
            return d.ancestors().any(|a| id(a) == Some(s));
        }
    }
    false
}

/// Put one item into `dest_dir`. Returns where it ended up.
fn place(src: &Path, dest_dir: &Path, copy: bool, ask: &mut dyn FnMut(&Clash) -> Choice, out: &mut Outcome, ctl: &Ctl) -> Option<PathBuf> {
    let Some(name) = src.file_name().map(|n| n.to_string_lossy().to_string()) else {
        out.errors.push(format!("Can't {} a drive.", if copy { "copy" } else { "move" }));
        return None;
    };
    if inside(dest_dir, src) {
        out.errors.push(format!("Can't put {name} inside itself."));
        return None;
    }
    let in_place = src.parent() == Some(dest_dir);
    if in_place && !copy {
        // Moving something to where it already is does nothing.
        return None;
    }
    // A copy into the folder it's in is a duplicate: "name copy.ext", as in Finder and Explorer.
    let target = if in_place { actions::free_name(dest_dir, &name, "copy") } else { dest_dir.join(&name) };
    let Ok((existing_dir, existing_len, existing_modified)) = stat(&target) else {
        return put(src, &target, copy, out, ctl);
    };
    // What's being placed (in an archive, from its table of contents).
    let here = match archive::item(src) {
        Some((dir, size, m)) => Some((dir, size, (m > 0).then(|| std::time::UNIX_EPOCH + Duration::from_secs(m as u64)))),
        None => stat(src).ok(),
    };
    let Some((src_dir, src_size, src_modified)) = here else {
        out.errors.push(format!("{name} isn't there any more."));
        return None;
    };
    let clash = Clash {
        src: src.to_path_buf(),
        dest: target.clone(),
        src_dir,
        dest_dir: existing_dir,
        src_size,
        dest_size: existing_len,
        src_modified,
        dest_modified: existing_modified,
    };
    match ask(&clash) {
        Choice::Skip => {
            out.skipped += 1;
            None
        }
        Choice::Stop => {
            out.stopped = true;
            None
        }
        Choice::KeepBoth => {
            let free = actions::free_name(dest_dir, &name, "");
            put(src, &free, copy, out, ctl)
        }
        // Replacing a folder that holds what's being placed would bin or delete the source with it.
        Choice::Replace if holds(&target, src) => {
            out.errors.push(format!("Can't replace {name} with something inside it."));
            None
        }
        Choice::Replace if remote::is_remote(&target) => {
            // A server has no bin: what's there is deleted.
            if let Err(e) = remote::delete(&target) {
                out.errors.push(format!("Couldn't replace {name}: {}", remote::describe(&e)));
                return None;
            }
            out.steps.push(Step::Deleted(target.clone()));
            out.touched.push(target.clone());
            put(src, &target, copy, out, ctl)
        }
        Choice::Replace => {
            match actions::trash_keep(&target) {
                Ok(receipt) => out.steps.push(Step::Trashed { original: target.clone(), receipt }),
                Err(e) => {
                    out.errors.push(format!("Couldn't replace {name}: {e}"));
                    return None;
                }
            }
            out.touched.push(target.clone());
            put(src, &target, copy, out, ctl)
        }
        Choice::Merge if clash.src_dir && clash.dest_dir => {
            let listed = match archive::split(src).filter(|_| archive::inside(src)) {
                Some((a, inner)) => archive::list(&a, &inner).map(|es| es.iter().map(|e| src.join(&*e.name)).collect::<Vec<_>>()).map_err(io::Error::other),
                None if remote::is_remote(src) => remote::read_dir(src),
                None => fs::read_dir(src).map(|rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>()),
            };
            let entries = match listed {
                Ok(v) => v,
                Err(e) => {
                    out.errors.push(format!("Couldn't read {name}: {}", why(&e)));
                    return None;
                }
            };
            for e in entries {
                if out.stopped {
                    break;
                }
                if !ctl.go_on() {
                    out.stopped = true;
                    break;
                }
                place(&e, &target, copy, ask, out, ctl);
            }
            // Only a move takes the emptied folder away; a copy leaves the source as it was.
            let emptied = !copy
                && if remote::is_remote(src) {
                    remote::read_dir(src).is_ok_and(|d| d.is_empty()) && remote::remove_dir(src).is_ok()
                } else {
                    fs::read_dir(src).is_ok_and(|mut d| d.next().is_none()) && fs::remove_dir(src).is_ok()
                };
            if emptied {
                out.steps.push(Step::RemovedDir(src.to_path_buf()));
                out.touched.push(src.to_path_buf());
            }
            out.touched.push(target.clone());
            Some(target)
        }
        Choice::Merge => {
            out.errors.push(format!("{name}: only two folders can be merged."));
            None
        }
    }
}

/// Copy to a path that was free when looked at, taking the path first so that something put
/// there since (by another job, say) is never overwritten, nor deleted as if half-made by this
/// copy. A stopped or failed copy removes only what it made itself.
/// Returns the identity of the copy, where it could be told (F-015): taken from the file it
/// opened or the folder it made, and still the item at `to` when it finished.
fn copy_owned(src: &Path, to: &Path, ctl: &Ctl) -> io::Result<Option<Ident>> {
    if !ctl.go_on() {
        return Err(Ctl::stopped());
    }
    if remote::is_remote(src) && !remote::is_remote(to) {
        // From a server: it tidies only what it made itself (P-012), so nothing here.
        return remote::download_new(src, to, ctl).map(|()| ident(to));
    }
    if remote::is_remote(to) {
        // To a server: never over something that appears at a name meanwhile, and a failed
        // copy removes only what it made there.
        return remote::send_new(src, to, ctl).map(|()| None);
    }
    if archive::inside(src) {
        // Out of an archive: extraction claims `to` itself and tidies only what it made (F-029).
        // Its identity is read from `to` when it finishes.
        return copy_tree(src, to, ctl).map(|()| ident(to));
    }
    let md = fs::symlink_metadata(src)?;
    let made;
    let r = if md.is_dir() && !md.file_type().is_symlink() {
        // Fails if anything is there now: nothing of this copy's to tidy.
        fs::create_dir(to)?;
        made = ident(to);
        fs::read_dir(src).and_then(|rd| {
            for e in rd {
                let e = e?;
                copy_tree(&e.path(), &to.join(e.file_name()), ctl)?;
            }
            Ok(())
        })
    } else if md.is_file() {
        let f = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        made = f.metadata().ok().as_ref().and_then(id_of);
        drop(f);
        copy_tree(src, to, ctl)
    } else {
        // A link or the like is made in one step, and fails if the name is taken.
        return copy_tree(src, to, ctl).map(|()| ident(to));
    };
    if r.is_err() {
        let _ = actions::delete(to);
    }
    r.map(|()| still(to, made))
}

/// Copy or move to a path that's free.
fn put(src: &Path, to: &Path, copy: bool, out: &mut Outcome, ctl: &Ctl) -> Option<PathBuf> {
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let r = if copy {
        copy_owned(src, to, ctl).map_err(|e| {
            if e.kind() == io::ErrorKind::Interrupted { String::new() } else { format!("Couldn't copy {name}: {}", why(&e)) }
        })
    } else {
        move_with(src, to, ctl)
    };
    if r.as_ref().is_err_and(|e| e.is_empty()) {
        out.stopped = true;
        return None;
    }
    match r {
        Ok(id) => {
            out.steps.push(if copy { Step::Created(to.to_path_buf(), id) } else { Step::Moved { from: src.to_path_buf(), to: to.to_path_buf(), id } });
            if !copy {
                out.touched.push(src.to_path_buf());
            }
            out.touched.push(to.to_path_buf());
            Some(to.to_path_buf())
        }
        Err(e) => {
            out.errors.push(e);
            None
        }
    }
}

/// Move a file or folder to a free path, copying then removing the original across drives.
#[cfg(test)]
pub fn move_path(from: &Path, to: &Path) -> Result<(), String> {
    move_with(from, to, &Ctl::default()).map(|_| ())
}

/// `move_path` with pause and stop (an empty error means it was stopped; nothing moved).
/// Returns the identity of the item now at `to`, where it could be told (F-015): a rename
/// keeps the one read at `from` before it; a copy across drives has the copy's own.
fn move_with(from: &Path, to: &Path, ctl: &Ctl) -> Result<Option<Ident>, String> {
    let name = from.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if exists(to) {
        return Err(format!("There's already something at {}.", crate::fsys::PathShow::shown(to)));
    }
    let before = ident(from);
    let renamed = if remote::same_site(from, to) {
        remote::rename(from, to)
    } else if remote::is_remote(from) || remote::is_remote(to) {
        // Between a server and here, or two servers: copied, then the original removed.
        Err(io::Error::new(io::ErrorKind::CrossesDevices, "between servers"))
    } else {
        rename_no_replace(from, to)
    };
    match renamed {
        Ok(()) => Ok(still(to, before)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(format!("There's already something at {}.", crate::fsys::PathShow::shown(to))),
        Err(e) if actions::is_cross_device(&e) => {
            ctl.bytes_total.fetch_add(bytes_in(from, ctl), Ordering::Relaxed);
            // F-040: what the original holds is noted before it is copied, so that only what is
            // unchanged and in the copy is removed afterwards. With a server at either end too
            // (Q-012): there, an item is told by its kind, size and modified time only.
            let noting = !archive::inside(from);
            let noted = if noting { note(from, ctl) } else { Default::default() };
            let id = match copy_owned(from, to, ctl) {
                Ok(id) => id,
                Err(e) => return Err(if e.kind() == io::ErrorKind::Interrupted { String::new() } else { format!("Couldn't move {name}: {}", why(&e)) }),
            };
            #[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
            after_copy::run(from, to);
            // F-040: the original goes only while its copy is still the item this move made at
            // `to`, and what is at `from` is still the item that was copied. Checked where items
            // can be told apart (on this computer, on Unix); a change in the moment between this
            // look and the removal is not caught.
            let shown = crate::fsys::PathShow::shown;
            if identifiable(to) && still(to, id).is_none() {
                return Err(format!("Copied {name} to {}, but the copy changed or went before the original was removed, so the original was kept.", shown(to)));
            }
            if before.is_some() && ident(from) != before {
                return Err(format!(
                    "Copied {name} to {}, but the original was replaced while it was copied, so what is at {} now was left.",
                    shown(to),
                    shown(from)
                ));
            }
            if !noting {
                return actions::delete(from).map(|()| id).map_err(|e| format!("Moved {name}, but couldn't remove the original: {}", why(&e)));
            }
            match remove_copied(from, to, noted) {
                Ok(0) => Ok(id),
                Ok(n) => Err(format!(
                    "Copied {name} to {}, but {} in the original changed or weren't in the copy, so {} left at {}.",
                    shown(to),
                    if n == 1 { "1 item".to_string() } else { format!("{n} items") },
                    if n == 1 { "it was" } else { "they were" },
                    shown(from)
                )),
                Err(e) => Err(format!("Moved {name}, but couldn't remove the original: {}", why(&e))),
            }
        }
        Err(e) => Err(format!("Couldn't move {name}: {}", why(&e))),
    }
}

/// What an item on this computer was when it was noted: its kind, size, times and identity.
/// Any change to a file's contents or details changes it.
#[derive(Clone, Debug, PartialEq)]
struct Noted {
    dir: bool,
    link: bool,
    len: u64,
    modified: Option<SystemTime>,
    changed: Option<(i64, i64)>,
    id: Option<Ident>,
}

fn noted_of(md: &fs::Metadata) -> Noted {
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        Some((md.ctime(), md.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let changed = None;
    let link = md.file_type().is_symlink();
    Noted { dir: md.is_dir() && !link, link, len: md.len(), modified: md.modified().ok(), changed, id: id_of(md) }
}

/// What is at `p` now, here or on a server, links not followed. A server gives no identity or
/// change time, and its modified time only to the second (Q-012).
fn look(p: &Path) -> io::Result<Noted> {
    if !remote::is_remote(p) {
        return fs::symlink_metadata(p).map(|m| noted_of(&m));
    }
    let m = remote::meta(p)?;
    let dir = m.is_dir && !m.is_link;
    Ok(Noted { dir, link: m.is_link, len: if dir { 0 } else { m.len }, modified: m.modified_time(), changed: None, id: None })
}

/// The paths of the items in a folder, here or on a server.
fn items_in(p: &Path) -> io::Result<Vec<PathBuf>> {
    if remote::is_remote(p) {
        return remote::read_dir(p);
    }
    fs::read_dir(p)?.map(|e| e.map(|e| e.path())).collect()
}

/// Where a link points, here or on a server.
fn points_to(p: &Path) -> Option<String> {
    if remote::is_remote(p) {
        return remote::link_target(p).ok();
    }
    fs::read_link(p).ok().map(|t| t.to_string_lossy().into_owned())
}

/// Remove a folder only if it is empty, here or on a server. A server folder is looked in
/// first: WebDAV removes a folder with everything in it.
fn remove_empty(p: &Path) -> io::Result<()> {
    if !remote::is_remote(p) {
        return fs::remove_dir(p);
    }
    if !remote::read_dir(p)?.is_empty() {
        return Err(io::Error::other("folder not empty"));
    }
    remote::remove_dir(p)
}

/// Remove a file or link, here or on a server.
fn remove_item(p: &Path) -> io::Result<()> {
    if remote::is_remote(p) { remote::delete(p) } else { actions::delete(p) }
}

/// Everything at and inside `p` (links not followed), as it is now, here or on a server. A
/// stop leaves it short, and what it lacks is then kept by `remove_copied`.
fn note(p: &Path, ctl: &Ctl) -> std::collections::HashMap<PathBuf, Noted> {
    fn walk(p: &Path, out: &mut std::collections::HashMap<PathBuf, Noted>, ctl: &Ctl) {
        let Ok(n) = look(p) else { return };
        let dir = n.dir;
        out.insert(p.to_path_buf(), n);
        if dir && let Ok(items) = items_in(p) {
            for e in items {
                if ctl.stop.load(Ordering::Relaxed) {
                    return;
                }
                walk(&e, out, ctl);
            }
        }
    }
    let mut out = std::collections::HashMap::new();
    walk(p, &mut out, ctl);
    out
}

/// After a move across drives, or with a server at either end (Q-012), has copied `from` to `to`: remove from `from`
/// only each item that is as it was noted before the copy and has its copy, of the same kind
/// and size, at the same place under `to` (F-040). Anything else (added or changed since it was
/// noted, or whose copy went) is kept, with the folders holding it, which are removed only once
/// empty, never with what is in them. Returns how many items were kept. (Something could still
/// change in the moment between an item's look and its removal; a copy changed without its size
/// changing isn't noticed.)
///
/// One file can have several names (hard links) in the original. Removing one of them changes
/// the file's change time, so after each removal the other names still to be looked at have
/// the change time this removal gave them noted instead, provided they are still that file with
/// its noted size and modified time (F-041). A change before the removal has already kept the
/// name being removed and so all its names; one in the moment between a removal and that look
/// is not caught.
fn remove_copied(from: &Path, to: &Path, mut noted: std::collections::HashMap<PathBuf, Noted>) -> io::Result<u64> {
    let mut names: std::collections::HashMap<Ident, Vec<PathBuf>> = std::collections::HashMap::new();
    for (p, n) in &noted {
        if let (false, false, Some(id)) = (n.dir, n.link, n.id) {
            names.entry(id).or_default().push(p.clone());
        }
    }
    names.retain(|_, v| v.len() > 1);
    remove_noted(from, to, &mut noted, &names)
}

fn remove_noted(
    from: &Path,
    to: &Path,
    noted: &mut std::collections::HashMap<PathBuf, Noted>,
    names: &std::collections::HashMap<Ident, Vec<PathBuf>>,
) -> io::Result<u64> {
    let now = match look(from) {
        Ok(n) => n,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let Some(was) = noted.get(from) else { return Ok(1) };
    // A folder's own times change as items go in and out; it's the same folder if it's the same item.
    let same = if now.dir { was.dir && was.id == now.id } else { *was == now };
    let copy = look(to).ok();
    let copied = copy.is_some_and(|c| {
        if now.dir {
            c.dir
        } else if now.link {
            c.link && points_to(from).is_some() && points_to(from) == points_to(to)
        } else {
            !c.dir && !c.link && c.len == now.len
        }
    });
    if !same || !copied {
        return Ok(1);
    }
    if !now.dir {
        remove_item(from)?;
        // F-041: this removal moved the change time of the file's other names.
        if let Some(others) = now.id.and_then(|id| names.get(&id)) {
            for p in others.iter().filter(|p| p.as_path() != from) {
                let (Ok(m), Some(was)) = (fs::symlink_metadata(p), noted.get_mut(p)) else { continue };
                let n = noted_of(&m);
                if n.id == was.id && !n.dir && !n.link && n.len == was.len && n.modified == was.modified {
                    was.changed = n.changed;
                }
            }
        }
        return Ok(0);
    }
    let entries: Vec<_> = items_in(from)?.into_iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())).collect();
    let mut kept = 0;
    for n in entries {
        kept += remove_noted(&from.join(&n), &to.join(&n), noted, names)?;
    }
    if kept > 0 {
        return Ok(kept);
    }
    match remove_empty(from) {
        Ok(()) => Ok(0),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        // Something was put in it since it was listed.
        Err(_) if items_in(from).is_ok_and(|d| !d.is_empty()) => Ok(1),
        Err(e) => Err(e),
    }
}

/// Rename that never replaces what is at `to`: something that appeared there after the check
/// in `move_with` (or `actions::rename`) is left alone and the move fails with `AlreadyExists` (F-010).
/// macOS asks the file system to refuse (`RENAME_EXCL`). A file system that can't do that
/// (exFAT and FAT32 answer `ENOTSUP` even for a free name, checked on macOS 27.2.1) is refused
/// too, with `Unsupported`: a plain rename there could replace something named so after the
/// check (P-010). This stops renames and same-drive moves on such drives until a safe way is
/// verified; it is never treated as a move between drives. Windows asks MoveFileExW without
/// MOVEFILE_REPLACE_EXISTING, which refuses an occupied target in the same call (AlreadyExists),
/// and without MOVEFILE_COPY_ALLOWED, so another drive answers ERROR_NOT_SAME_DEVICE and the
/// caller copies across (T-0002 Windows: std's rename replaced files there). Linux asks the
/// same as macOS with `renameat2(RENAME_NOREPLACE)`; a file system or kernel that can't
/// (`EINVAL`, `ENOSYS`, `ENOTSUP`) is refused the same way. Elsewhere, a plain rename.
pub(crate) fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let (f, t) = (win_path(from)?, win_path(to)?);
        let (f, t): (Vec<u16>, Vec<u16>) = (f.as_os_str().encode_wide().chain(Some(0)).collect(), t.as_os_str().encode_wide().chain(Some(0)).collect());
        // SAFETY: both are NUL-terminated wide paths that outlive the call. Flags 0: never
        // replace, never copy.
        if unsafe { MoveFileExW(f.as_ptr(), t.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        // ERROR_FILE_EXISTS and ERROR_ALREADY_EXISTS read as AlreadyExists; 17 is another drive.
        return Err(io::Error::last_os_error());
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let (f, t) = (CString::new(from.as_os_str().as_bytes())?, CString::new(to.as_os_str().as_bytes())?);
        #[cfg(test)]
        let injected = excl_hook::take(from, to);
        #[cfg(not(test))]
        let injected: Option<i32> = None;
        let e = match injected {
            Some(errno) => io::Error::from_raw_os_error(errno),
            // SAFETY: both are valid NUL-terminated paths that outlive the call.
            #[cfg(target_os = "macos")]
            None if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) } == 0 => return Ok(()),
            // SAFETY: as above; AT_FDCWD resolves both relative to the working folder, like rename.
            #[cfg(target_os = "linux")]
            None if unsafe { libc::renameat2(libc::AT_FDCWD, f.as_ptr(), libc::AT_FDCWD, t.as_ptr(), libc::RENAME_NOREPLACE) } == 0 => return Ok(()),
            None => io::Error::last_os_error(),
        };
        #[cfg(target_os = "linux")]
        if e.raw_os_error() == Some(libc::ENOSYS) {
            return Err(io::Error::new(io::ErrorKind::Unsupported, UNSAFE_RENAME));
        }
        if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
            return Err(io::Error::new(io::ErrorKind::Unsupported, UNSAFE_RENAME));
        }
        Err(e)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    fs::rename(from, to)
}

/// A full path Windows APIs take at any length: `\\?\C:\…` or `\\?\UNC\server\share\…`, as
/// std does for its own calls (no MAX_PATH limit; the path is made absolute and normalized
/// first, because the `\\?\` form is taken literally).
#[cfg(windows)]
fn win_path(p: &Path) -> io::Result<std::ffi::OsString> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let starts = |v: &[u16], s: &str| v.starts_with(&w(s));
    let raw: Vec<u16> = p.as_os_str().encode_wide().collect();
    // Already in a device form (`\\?\…` or `\\.\…`): taken as given.
    if starts(&raw, r"\\?\") || starts(&raw, r"\\.\") {
        return Ok(p.as_os_str().to_owned());
    }
    let abs: Vec<u16> = std::path::absolute(p)?.as_os_str().encode_wide().collect();
    let mut out = w(r"\\?\");
    if starts(&abs, r"\\") {
        out.extend(w(r"UNC\"));
        out.extend_from_slice(&abs[2..]);
    } else {
        out.extend_from_slice(&abs);
    }
    Ok(std::ffi::OsString::from_wide(&out))
}

/// Shown when a drive can't rename without the risk of replacing something (P-010).
pub(crate) const UNSAFE_RENAME: &str = "this drive's format can't rename without risking replacing another item, so Filescape refused";

/// Tests make the next exclusive rename fail with a chosen error, optionally after running
/// something first (to put a file at the target after the check).
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(crate) mod excl_hook {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path, &Path) -> Option<i32>>;
    thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });
    /// Clears the hook when dropped, also when a test fails.
    pub(crate) struct Set;
    impl Drop for Set {
        fn drop(&mut self) {
            HOOK.with(|c| *c.borrow_mut() = None);
        }
    }
    #[must_use]
    pub(crate) fn set(h: impl FnMut(&Path, &Path) -> Option<i32> + 'static) -> Set {
        HOOK.with(|c| *c.borrow_mut() = Some(Box::new(h)));
        Set
    }
    pub(super) fn take(from: &Path, to: &Path) -> Option<i32> {
        HOOK.with(|c| c.borrow_mut().as_mut().and_then(|h| h(from, to)))
    }
}

/// Tests run something after a move across drives has copied, before it removes the original
/// (to change the copy or the original in between).
#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
pub(crate) mod after_copy {
    use std::cell::RefCell;
    use std::path::Path;
    type Hook = Box<dyn FnMut(&Path, &Path)>;
    thread_local!(static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) });
    /// Clears the hook when dropped, also when a test fails.
    pub(crate) struct Set;
    impl Drop for Set {
        fn drop(&mut self) {
            HOOK.with(|c| *c.borrow_mut() = None);
        }
    }
    #[must_use]
    pub(crate) fn set(h: impl FnMut(&Path, &Path) + 'static) -> Set {
        HOOK.with(|c| *c.borrow_mut() = Some(Box::new(h)));
        Set
    }
    pub(super) fn run(from: &Path, to: &Path) {
        HOOK.with(|c| {
            if let Some(h) = c.borrow_mut().as_mut() {
                h(from, to)
            }
        })
    }
}

/// Undo recorded steps, last first. Returns the problems (empty when all went back), the
/// paths that changed and the steps that would redo it.
pub fn undo(steps: &[Step]) -> (Vec<String>, Vec<PathBuf>, Vec<Step>) {
    undo_since(steps, None)
}

/// Slack for clocks and file systems that keep coarse times (FAT keeps 2 seconds).
const CHANGED_SLACK: Duration = Duration::from_secs(3);

/// How many items inside a made folder are looked at for changes before giving up looking.
const CHANGED_LOOK: usize = 50_000;

/// Something at or inside `p` was changed after `since`: a file saved, or something added
/// to or removed from a folder (which changes the folder's time). Only times are read.
fn changed_since(p: &Path, since: SystemTime) -> bool {
    let after = |t: Option<SystemTime>| t.is_some_and(|t| t > since + CHANGED_SLACK);
    if remote::is_remote(p) {
        return stat(p).is_ok_and(|(_, _, t)| after(t));
    }
    let Ok(md) = fs::symlink_metadata(p) else { return false };
    if after(md.modified().ok()) {
        return true;
    }
    if !md.is_dir() {
        return false;
    }
    let mut left = CHANGED_LOOK;
    let mut dirs = vec![p.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if left == 0 {
                return false;
            }
            left -= 1;
            let Ok(md) = e.metadata() else { continue };
            if after(md.modified().ok()) {
                return true;
            }
            if md.is_dir() {
                dirs.push(e.path());
            }
        }
    }
    false
}

/// `undo`, for a change that finished at `since`: an item it made that has been changed since
/// (a copy edited, files put into a new folder) is left where it is, so Undo never takes away
/// someone's later work.
pub fn undo_since(steps: &[Step], since: Option<SystemTime>) -> (Vec<String>, Vec<PathBuf>, Vec<Step>) {
    let u = undo_kept(steps, since);
    (u.errors, u.touched, u.redo)
}

/// What `undo_kept` did.
#[derive(Debug, Default)]
pub struct Undone {
    /// The problems (empty when all went back).
    pub errors: Vec<String>,
    /// The paths that changed or were looked at.
    pub touched: Vec<PathBuf>,
    /// The steps that would redo what went back.
    pub redo: Vec<Step>,
    /// The steps still in effect that a later Undo may yet put back (a name was taken, the
    /// drive refused), in their original order (F-016/F-017). Steps that can never go back
    /// (a server deleted the item, the bin lost it, the item is gone, or it was changed since
    /// and is left on purpose) are reported in `errors` only.
    pub left: Vec<Step>,
    /// What `left` is judged against when tried again: a later change to a folder it made is
    /// one after this time: the end of this playback, unless a folder made by a step in `left` had
    /// already changed.
    pub left_since: Option<SystemTime>,
}

/// `undo_since`, also saying which steps are still in effect. When a move can't be put back,
/// the item is still at its `to`, so an earlier move whose `to` is this one's `from` is not
/// undone either: what is at that name now is someone else's (F-016). Likewise a folder it
/// made isn't taken away while it still holds an item a later step couldn't move out or take
/// away.
pub fn undo_kept(steps: &[Step], since: Option<SystemTime>) -> Undone {
    let mut errors = Vec::new();
    let mut touched = Vec::new();
    let mut redo = Vec::new();
    let mut left = Vec::new();
    // A name a later step's item should have gone back to, but didn't: whether it may yet.
    let mut blocked: std::collections::HashMap<PathBuf, bool> = std::collections::HashMap::new();
    // Whether what a step made was changed after `since`, judged before anything is put back:
    // what this Undo itself moves out of a folder it then takes away isn't a later change.
    let changed: Vec<bool> = steps.iter().map(|s| matches!(s, Step::Created(p, _) if since.is_some_and(|t| changed_since(p, t)))).collect();
    // Where items are that a step couldn't move back or take away, and whether it may yet.
    let mut held: Vec<(PathBuf, bool)> = Vec::new();
    // Whether a folder made by a step still in effect was changed since.
    let mut left_changed = false;
    for (i, s) in steps.iter().enumerate().rev() {
        if let Step::Moved { from, to, .. } = s
            && let Some(&again) = blocked.get(to)
        {
            touched.push(from.clone());
            blocked.insert(from.clone(), again);
            if again {
                left.push(s.clone());
            }
            continue;
        }
        // Whether a failure may go away (a name freed, a drive or server back), so the step
        // stays on Undo.
        let mut again = true;
        let r = match s {
            Step::Created(p, id) => {
                touched.push(p.clone());
                let there = presence(p);
                if let Err(e) = there {
                    Err(e)
                } else if there == Ok(false) {
                    Ok(())
                } else if let Err(e) = ours(p, *id) {
                    Err(e)
                } else if let Some((inner, may)) = held.iter().find(|(h, _)| h != p && h.starts_with(p)).cloned() {
                    again = may;
                    Err(format!(
                        "{} still holds {}, which couldn't be put back, so it was left where it is.",
                        crate::fsys::PathShow::shown(p.as_path()),
                        crate::fsys::PathShow::shown(inner.as_path())
                    ))
                } else if changed[i] {
                    again = false;
                    Err(format!(
                        "{} has changed since, so it was left where it is (move it to the {} yourself if you don't want it).",
                        crate::fsys::PathShow::shown(p.as_path()),
                        actions::BIN
                    ))
                } else if remote::is_remote(p) {
                    remote::delete(p).map_err(|e| format!("Couldn't remove {}: {}", crate::fsys::PathShow::shown(p.as_path()), remote::describe(&e)))
                } else {
                    match actions::trash_keep(p) {
                        Ok(receipt) => {
                            redo.push(Step::Trashed { original: p.clone(), receipt });
                            Ok(())
                        }
                        Err(e) => Err(format!("Couldn't remove {}: {e}", p.display())),
                    }
                }
            }
            Step::Moved { from, to, id } => {
                touched.push(from.clone());
                touched.push(to.clone());
                let there = presence(to);
                if let Err(e) = there {
                    Err(e)
                } else if there == Ok(false) {
                    again = false;
                    Err(format!("{} isn't there any more.", crate::fsys::PathShow::shown(to.as_path())))
                } else if let Err(e) = ours(to, *id) {
                    Err(e)
                } else {
                    move_with(to, from, &Ctl::default()).map(|id| redo.push(Step::Moved { from: to.clone(), to: from.clone(), id }))
                }
            }
            Step::Trashed { original, receipt } => {
                touched.push(original.clone());
                match receipt {
                    Some(r) => restore(r, original).map(|id| redo.push(Step::Created(original.clone(), id))).inspect_err(|_| {
                        // Only an item the bin really doesn't have can never go back.
                        again = fs::symlink_metadata(&r.in_bin).err().is_none_or(|e| e.kind() != io::ErrorKind::NotFound);
                    }),
                    None => {
                        again = false;
                        Err(format!(
                            "{} couldn't be found in the {}. Put it back from there yourself.",
                            original.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                            actions::BIN
                        ))
                    }
                }
            }
            Step::RemovedDir(p) => {
                touched.push(p.clone());
                let there = presence(p);
                if let Err(e) = there {
                    Err(e)
                } else if there == Ok(true) {
                    // Someone else's folder is there now: not this Undo's, so redo won't remove it.
                    Ok(None)
                } else if remote::is_remote(p) {
                    remote::create_dir_all(p).map(|()| None).map_err(|e| format!("Couldn't make {} again: {e}", crate::fsys::PathShow::shown(p.as_path())))
                } else {
                    fs::create_dir_all(p).map(|()| ident(p)).map_err(|e| format!("Couldn't make {} again: {e}", p.display()))
                }
            }
            .map(|id| redo.push(Step::Created(p.clone(), id))),
            Step::Deleted(p) => {
                touched.push(p.clone());
                again = false;
                Err(format!("{} was deleted on the server when it was replaced, and can't be brought back.", p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()))
            }
        };
        if let Err(e) = r {
            errors.push(e);
            match s {
                Step::Moved { from, to, .. } => {
                    blocked.insert(from.clone(), again);
                    // Unless it's gone, the item is still at `to`.
                    if again {
                        held.push((to.clone(), true));
                    }
                }
                Step::Created(p, _) => held.push((p.clone(), again)),
                _ => {}
            }
            if again {
                left_changed |= changed[i];
                left.push(s.clone());
            }
        }
    }
    left.reverse();
    // `left` goes back on the stack. When every folder it made in there was judged unchanged
    // before this playback, a retry need only look for changes after it: what this playback
    // moved out of such a folder isn't one (F-039). Otherwise the old time stays, so the change
    // already seen still counts.
    let left_since = since.map(|t| if left_changed { t } else { t.max(SystemTime::now()) });
    // `redo` is in the order they were undone: undoing it goes through it backwards, which is
    // the order of the original steps.
    Undone { errors, touched, redo, left, left_since }
}

/// Put an item back from the bin. Returns its identity, where it could be told.
pub fn restore(r: &Receipt, original: &Path) -> Result<Option<Ident>, String> {
    match fs::symlink_metadata(&r.in_bin) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(format!("{} isn't in the {} any more.", original.display(), actions::BIN)),
        Err(e) => return Err(format!("Couldn't check the {} for {} ({e}), so it was left on Undo.", actions::BIN, original.display())),
        Ok(_) => {}
    }
    // Only the item that was binned comes back (F-035, Q-009): checked by identity, never by the
    // bin's path or name. Where identity can't be told (Windows for now), nothing is put back
    // automatically and the step stays. (Something could still replace it between this check
    // and the move.)
    let name = original.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match r.id {
        Some(id) if identifiable(&r.in_bin) && ident(&r.in_bin) == Some(id) => {}
        Some(_) if identifiable(&r.in_bin) => {
            return Err(format!("The item in the {} where {name} went has been replaced by another since, so it was left there.", actions::BIN));
        }
        _ => {
            return Err(format!(
                "Filescape couldn't tell whether the item in the {} is still {name} (it may have been replaced), so it was left there. Put it back from the {} yourself.",
                actions::BIN,
                actions::BIN
            ));
        }
    }
    if let Some(parent) = original.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let id = move_with(&r.in_bin, original, &Ctl::default())?;
    if let Some(info) = &r.info {
        let _ = fs::remove_file(info);
    }
    Ok(id)
}

/// Describe the steps for a menu: "Undo Move of 3 items".
pub fn describe(steps: &[Step]) -> String {
    let n = |k: &dyn Fn(&Step) -> bool| steps.iter().filter(|s| k(s)).count();
    let moved = n(&|s| matches!(s, Step::Moved { .. }));
    let made = n(&|s| matches!(s, Step::Created(..)));
    let binned = n(&|s| matches!(s, Step::Trashed { .. }));
    let items = |c: usize| if c == 1 { "1 item".to_string() } else { format!("{c} items") };
    if moved > 0 && steps.iter().all(|s| matches!(s, Step::Moved { from, to, .. } if from.parent() == to.parent())) {
        "Rename".into()
    } else if moved > 0 {
        format!("Move of {}", items(moved))
    } else if made > 0 && binned == 0 && steps.len() == 1 {
        "New Item".into()
    } else if made > 0 {
        format!("Copy of {}", items(made))
    } else if binned > 0 {
        format!("Delete of {}", items(binned))
    } else {
        "Last Change".into()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dirmap-transfer-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reasons_are_plain() {
        assert_eq!(why(&io::Error::from(io::ErrorKind::PermissionDenied)), "you don't have permission");
        assert_eq!(why(&io::Error::from(io::ErrorKind::StorageFull)), "the drive is full");
        assert!(short_of_space(Path::new("/"), u64::MAX).is_some_and(|s| s.starts_with("Not enough space")));
        assert!(short_of_space(Path::new("/"), 1).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_out_of_an_archive_never_removes_what_was_there() {
        // F-029: Copy/Move out of an archive (copy_owned's archive arm). A name taken after
        // the free-name check, by a file, a folder or a link, is refused and left as it was;
        // a copy that fails reading the archive removes only what it made; a stop leaves
        // nothing. The archive is a generated zip.
        use crate::fsys::archive::tests::{Foreign, check, damage, foreign, names, zip_of};
        let d = tmp("f029copy");
        let zp = d.join("set.zip");
        zip_of(&zp, &[("day1/a.txt", b"alpha"), ("day1/b.txt", b"BROKEN-BODY"), ("good/c.txt", b"gamma"), ("top.txt", b"top")]);
        damage(&zp, b"BROKEN-BODY");
        let ctl = Ctl::default();
        // Controls: a file and a readable folder come out.
        copy_owned(&zp.join("top.txt"), &d.join("top.txt"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("top.txt")).unwrap(), b"top");
        copy_owned(&zp.join("good"), &d.join("good"), &ctl).unwrap();
        assert_eq!(fs::read(d.join("good/c.txt")).unwrap(), b"gamma");
        for kind in [Foreign::File, Foreign::Folder, Foreign::Link] {
            for inner in ["top.txt", "good"] {
                let to = d.join(format!("taken-{inner}-{kind:?}"));
                foreign(kind, &to, &d);
                let e = copy_owned(&zp.join(inner), &to, &ctl).expect_err("over a taken name");
                assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{inner} over a {kind:?}: {e}");
                check(kind, &to, &d);
            }
        }
        // A folder that can't be read whole: nothing of it is left.
        assert!(copy_owned(&zp.join("day1"), &d.join("day1"), &ctl).is_err());
        assert!(fs::symlink_metadata(d.join("day1")).is_err());
        // ... and someone else's file put in it meanwhile stays.
        let theirs = d.join("day1/theirs.txt");
        let t2 = theirs.clone();
        let _h = archive::write_hook::set(move |_| {
            if !t2.exists() {
                fs::write(&t2, b"someone else's").unwrap();
            }
        });
        assert!(copy_owned(&zp.join("day1"), &d.join("day1"), &ctl).is_err());
        assert_eq!(fs::read(&theirs).unwrap(), b"someone else's");
        assert_eq!(names(&d.join("day1")), ["theirs.txt"]);
        drop(_h);
        // Stopped: nothing left.
        let stop = Ctl::default();
        stop.stop.store(true, Ordering::Relaxed);
        assert!(copy_owned(&zp.join("good"), &d.join("stopped"), &stop).is_err());
        assert!(fs::symlink_metadata(d.join("stopped")).is_err());
        assert!(names(&d).iter().all(|n| !n.starts_with(".filescape")), "{:?}", names(&d));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn a_move_never_replaces_what_appeared_at_its_target() {
        // F-010: something made at the target after move_with's check (here, the check is
        // skipped by calling the rename directly) is never replaced, file or empty folder.
        // Runs on Windows too (T-0002 Windows verification: there the rename replaced the file).
        let d = tmp("norep");
        fs::write(d.join("a.txt"), b"source").unwrap();
        fs::write(d.join("b.txt"), b"mine").unwrap();
        let e = rename_no_replace(&d.join("a.txt"), &d.join("b.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"source");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"mine");
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/x"), b"x").unwrap();
        fs::create_dir(d.join("empty")).unwrap();
        let e = rename_no_replace(&d.join("src"), &d.join("empty")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert!(d.join("src/x").exists() && fs::read_dir(d.join("empty")).unwrap().next().is_none());
        // A free target still moves, and move_with reports an occupied one plainly.
        rename_no_replace(&d.join("a.txt"), &d.join("c.txt")).unwrap();
        assert_eq!(fs::read(d.join("c.txt")).unwrap(), b"source");
        let err = move_with(&d.join("c.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
        assert!(err.starts_with("There's already something at"), "{err}");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"mine");
        fs::remove_dir_all(&d).ok();
    }

    /// The names in `d`, sorted, without the `._` files macOS adds on exFAT/FAT drives.
    pub(crate) fn listed(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with("._")).collect();
        v.sort();
        v
    }

    /// Every exclusive rename on this thread fails with `errno` (as exFAT/FAT answer ENOTSUP).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn excl_fails(errno: i32) -> excl_hook::Set {
        excl_hook::set(move |_, _| Some(errno))
    }

    #[test]
    fn undo_never_moves_a_stranger_along_a_chain_it_could_not_finish() {
        // F-016/F-017: a -> t -> b (as a batch rename records). Undoing t -> b fails because
        // something else now has the name t, so a -> t must not be undone either: that would
        // move the stranger at t to a.
        let d = tmp("chain");
        fs::write(d.join("b"), b"mine").unwrap();
        fs::write(d.join("t"), b"theirs").unwrap();
        let id = ident(&d.join("b"));
        let steps = [Step::Moved { from: d.join("a"), to: d.join("t"), id }, Step::Moved { from: d.join("t"), to: d.join("b"), id }];
        let (errs, _, redo) = undo(&steps);
        assert!(!errs.is_empty());
        assert!(redo.is_empty(), "{redo:?}");
        assert_eq!(fs::read(d.join("t")).unwrap(), b"theirs");
        assert_eq!(fs::read(d.join("b")).unwrap(), b"mine");
        assert!(fs::symlink_metadata(d.join("a")).is_err());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn undo_keeps_what_may_yet_go_back_and_drops_what_cant() {
        // F-016/F-017: a move blocked by a taken name stays, and so does the move before it in
        // its chain; a bin item with no receipt, a moved item that's gone and a server deletion
        // can never go back, so they're reported only. What went back is redoable.
        let d = tmp("kept");
        fs::write(d.join("b"), b"mine").unwrap();
        fs::write(d.join("t"), b"theirs").unwrap();
        fs::write(d.join("y"), b"y").unwrap();
        let id = ident(&d.join("b"));
        let chain = [Step::Moved { from: d.join("a"), to: d.join("t"), id }, Step::Moved { from: d.join("t"), to: d.join("b"), id }];
        let never = [
            Step::Trashed { original: d.join("binned"), receipt: None },
            Step::Moved { from: d.join("p"), to: d.join("gone"), id: None },
            Step::Deleted(d.join("on-server")),
        ];
        let y = ident(&d.join("y"));
        let fine = Step::Moved { from: d.join("x"), to: d.join("y"), id: y };
        let steps: Vec<Step> = chain.iter().cloned().chain(never.iter().cloned()).chain([fine.clone()]).collect();
        let u = undo_kept(&steps, None);
        if !cfg!(unix) {
            // Q-009/F-036: where items can't be told apart, neither the chain nor `fine` goes
            // back: both are refused with the reason and stay (the chain's first move with
            // them), the three that never can are reported only, nothing moves, and there is
            // nothing to redo. Freeing the name doesn't change that: still refused and kept.
            let kept: Vec<Step> = chain.iter().cloned().chain([fine.clone()]).collect();
            let unchanged = |d: &Path| {
                assert_eq!(fs::read(d.join("y")).unwrap(), b"y");
                assert_eq!(fs::read(d.join("b")).unwrap(), b"mine");
                assert!(fs::symlink_metadata(d.join("x")).is_err() && fs::symlink_metadata(d.join("a")).is_err());
            };
            assert_eq!(u.errors.len(), 5, "{:?}", u.errors);
            assert_eq!(u.errors.iter().filter(|e| e.contains("couldn't tell") && e.contains("on this system")).count(), 2, "{:?}", u.errors);
            assert!(u.redo.is_empty(), "{:?}", u.redo);
            assert_eq!(u.left, kept);
            assert_eq!(fs::read(d.join("t")).unwrap(), b"theirs");
            unchanged(&d);
            fs::rename(d.join("t"), d.join("theirs")).unwrap();
            let u = undo_kept(&u.left, None);
            assert_eq!(u.errors.len(), 2, "{:?}", u.errors);
            assert!(u.errors.iter().all(|e| e.contains("couldn't tell")), "{:?}", u.errors);
            assert!(u.redo.is_empty(), "{:?}", u.redo);
            assert_eq!(u.left, kept);
            unchanged(&d);
            assert_eq!(listed(&d), ["b", "theirs", "y"]);
            fs::remove_dir_all(&d).ok();
            return;
        }
        assert_eq!(u.errors.len(), 4, "{:?}", u.errors);
        assert_eq!(u.left, chain);
        assert_eq!(u.redo, [Step::Moved { from: d.join("y"), to: d.join("x"), id: y }]);
        assert_eq!(fs::read(d.join("x")).unwrap(), b"y");
        assert_eq!(fs::read(d.join("t")).unwrap(), b"theirs");
        assert_eq!(fs::read(d.join("b")).unwrap(), b"mine");
        // With the name free again, Undo of what was left finishes the job.
        fs::rename(d.join("t"), d.join("theirs")).unwrap();
        let u = undo_kept(&u.left, None);
        assert!(u.errors.is_empty() && u.left.is_empty(), "{:?}", u.errors);
        assert_eq!(fs::read(d.join("a")).unwrap(), b"mine");
        assert_eq!(listed(&d), ["a", "theirs", "x"]);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_that_cannot_look_keeps_the_step_and_says_why() {
        // F-017 (D-005): a folder whose metadata can't be read (here: no search permission)
        // is not evidence that the item is gone. A move, a made item, the move before it in
        // its chain and a bin receipt all stay on Undo, with the real error, and go back once
        // the folder can be read again. Only NotFound means gone.
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("denied");
        let shut = d.join("shut");
        fs::create_dir_all(shut.join("bin")).unwrap();
        fs::write(shut.join("moved"), b"thirty-five bytes of original data!").unwrap();
        fs::write(shut.join("made"), b"made").unwrap();
        fs::write(shut.join("bin/old"), b"old").unwrap();
        let id = ident(&shut.join("moved"));
        let chain = [Step::Moved { from: d.join("a"), to: d.join("b"), id }, Step::Moved { from: d.join("b"), to: shut.join("moved"), id }];
        let made = Step::made(&shut.join("made"));
        let binned = Step::Trashed { original: d.join("old"), receipt: Some(Receipt { in_bin: shut.join("bin/old"), info: None, id: ident(&shut.join("bin/old")) }) };
        let steps: Vec<Step> = chain.iter().cloned().chain([made.clone(), binned.clone()]).collect();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::symlink_metadata(shut.join("moved")).err().map(|e| e.kind()) != Some(io::ErrorKind::PermissionDenied) {
            fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
            fs::remove_dir_all(&d).ok();
            panic!("this test needs a folder whose items can't be looked at (not root)");
        }
        let u = undo_kept(&steps, None);
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(u.left, steps, "{:?}", u.errors);
        assert!(u.redo.is_empty(), "{:?}", u.redo);
        assert_eq!(u.errors.len(), 3, "{:?}", u.errors);
        assert!(u.errors.iter().all(|e| !e.contains("any more")), "{:?}", u.errors);
        assert!(u.errors.iter().filter(|e| e.to_lowercase().contains("permission denied")).count() == 3, "{:?}", u.errors);
        assert_eq!(fs::read(shut.join("moved")).unwrap(), b"thirty-five bytes of original data!");
        assert_eq!(fs::read(shut.join("made")).unwrap(), b"made");
        assert!(fs::symlink_metadata(d.join("a")).is_err() && fs::symlink_metadata(d.join("b")).is_err());
        // Readable again: the chain and the bin item go back. (The made item would go to the
        // real bin, so it isn't undone here.)
        let rest: Vec<Step> = steps.iter().filter(|s| **s != made).cloned().collect();
        let u = undo_kept(&rest, None);
        assert!(u.errors.is_empty() && u.left.is_empty(), "{:?}", u.errors);
        assert_eq!(fs::read(d.join("a")).unwrap(), b"thirty-five bytes of original data!");
        assert!(fs::symlink_metadata(d.join("b")).is_err() && fs::symlink_metadata(shut.join("moved")).is_err());
        assert_eq!(fs::read(d.join("old")).unwrap(), b"old");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn undo_of_what_is_really_gone_still_drops_it() {
        // F-017 control: NotFound (and a missing bin item) are still permanent.
        let d = tmp("reallygone");
        let steps = [
            Step::Moved { from: d.join("p"), to: d.join("gone"), id: None },
            Step::Trashed { original: d.join("o"), receipt: Some(Receipt { in_bin: d.join("bin/missing"), info: None, id: None }) },
            Step::Created(d.join("never"), None),
        ];
        let u = undo_kept(&steps, None);
        assert_eq!(u.errors.len(), 2, "{:?}", u.errors);
        assert!(u.left.is_empty(), "{:?}", u.left);
        assert_eq!(u.redo, []);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_drive_that_cant_rename_exclusively_is_refused_not_replaced() {
        // P-010: ENOTSUP and EINVAL from RENAME_EXCL refuse; no plain rename, copy or delete.
        for errno in [libc::ENOTSUP, libc::EINVAL] {
            let d = tmp(&format!("unsup{errno}"));
            fs::write(d.join("a.txt"), b"source").unwrap();
            fs::create_dir(d.join("dir")).unwrap();
            fs::write(d.join("dir/x"), b"x").unwrap();
            let _h = excl_fails(errno);
            // A free name: refused, nothing made, the source kept.
            let e = rename_no_replace(&d.join("a.txt"), &d.join("free.txt")).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::Unsupported);
            assert!(!actions::is_cross_device(&e));
            let err = move_with(&d.join("a.txt"), &d.join("free.txt"), &Ctl::default()).unwrap_err();
            assert!(err.contains(UNSAFE_RENAME), "{err}");
            let err = move_with(&d.join("dir"), &d.join("dir2"), &Ctl::default()).unwrap_err();
            assert!(err.contains(UNSAFE_RENAME), "{err}");
            assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"source");
            assert_eq!(fs::read(d.join("dir/x")).unwrap(), b"x");
            assert!(fs::symlink_metadata(d.join("free.txt")).is_err() && fs::symlink_metadata(d.join("dir2")).is_err());
            // Through actions::rename too, including a change of case only.
            let err = actions::rename(&d.join("a.txt"), "renamed.txt").unwrap_err();
            assert!(err.contains(UNSAFE_RENAME), "{err}");
            let err = actions::rename(&d.join("a.txt"), "A.txt").unwrap_err();
            assert!(err.contains(UNSAFE_RENAME), "{err}");
            assert_eq!(listed(&d), ["a.txt", "dir"]);
            assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"source");
            fs::remove_dir_all(&d).ok();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn an_unsupported_drive_never_replaces_what_appeared_after_the_check() {
        // P-010: a file or folder named so after move_with's check, then ENOTSUP: both kept.
        let d = tmp("unsup-late");
        fs::write(d.join("a.txt"), b"source").unwrap();
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/x"), b"x").unwrap();
        let _h = excl_hook::set(|_, to| {
            if to.ends_with("b.txt") {
                fs::write(to, b"late").unwrap();
            } else {
                fs::create_dir(to).unwrap();
            }
            Some(libc::ENOTSUP)
        });
        let err = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
        assert!(err.contains(UNSAFE_RENAME), "{err}");
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"source");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"late");
        let err = move_with(&d.join("src"), &d.join("dst"), &Ctl::default()).unwrap_err();
        assert!(err.contains(UNSAFE_RENAME), "{err}");
        assert_eq!(fs::read(d.join("src/x")).unwrap(), b"x");
        assert!(fs::read_dir(d.join("dst")).unwrap().next().is_none());
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn exists_and_cross_drive_stay_distinct_from_unsupported() {
        let d = tmp("unsup-distinct");
        fs::write(d.join("a.txt"), b"source").unwrap();
        {
            let _h = excl_fails(libc::EEXIST);
            let err = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
            assert!(err.starts_with("There's already something at"), "{err}");
        }
        {
            // A genuine EXDEV still takes the copy-then-remove path.
            let _h = excl_fails(libc::EXDEV);
            move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap();
        }
        assert!(!d.join("a.txt").exists());
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"source");
        fs::remove_dir_all(&d).ok();
    }

    /// F-040: a move across drives (EXDEV) removes the original only while the copy it made is
    /// still at the target and the original is still the item it copied.
    /// Linux (L-003): ext4 gives a new file the inode number of one just
    /// removed, so device and inode alone can take a replacement for the copy. A copy replaced
    /// by a file of the same size and modified time must still keep the original.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_move_across_drives_keeps_its_source_if_its_copy_is_replaced_by_a_lookalike() {
        let d = tmp("xdev-lookalike");
        fs::write(d.join("a.txt"), b"source").unwrap();
        let _h = excl_fails(libc::EXDEV);
        let reused = std::rc::Rc::new(std::cell::Cell::new(false));
        let r2 = reused.clone();
        let _a = after_copy::set(move |_, to| {
            let old = fs::symlink_metadata(to).unwrap();
            fs::remove_file(to).unwrap();
            let f = fs::File::create(to).unwrap();
            use std::io::Write;
            (&f).write_all(b"STRNGR").unwrap();
            f.set_modified(old.modified().unwrap()).unwrap();
            drop(f);
            r2.set(ident(to) == id_of(&old));
        });
        let r = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default());
        eprintln!("inode reused by the replacement: {}", reused.get());
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"STRNGR");
        assert_eq!(fs::read(d.join("a.txt")).ok().as_deref(), Some(&b"source"[..]), "THE ORIGINAL MUST STAY: {r:?}");
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_move_across_drives_keeps_its_source_if_its_copy_is_replaced_or_removed() {
        let d = tmp("xdev-copy-gone");
        fs::write(d.join("a.txt"), b"source").unwrap();
        fs::write(d.join("c.txt"), b"source c").unwrap();
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/x"), b"x").unwrap();
        let _h = excl_fails(libc::EXDEV);
        {
            // The copy is replaced by another file between the copy and the removal.
            let _a = after_copy::set(|_, to| {
                fs::remove_file(to).unwrap();
                fs::write(to, b"stranger").unwrap();
            });
            let err = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
            assert!(err.contains("original was kept"), "{err}");
        }
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"source");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"stranger");
        {
            // The copy is removed.
            let _a = after_copy::set(|_, to| fs::remove_file(to).unwrap());
            let err = move_with(&d.join("c.txt"), &d.join("e.txt"), &Ctl::default()).unwrap_err();
            assert!(err.contains("original was kept"), "{err}");
        }
        assert_eq!(fs::read(d.join("c.txt")).unwrap(), b"source c");
        assert!(!d.join("e.txt").exists());
        {
            // A folder whose copy is swapped for another folder.
            let _a = after_copy::set(|_, to| {
                fs::rename(to, to.with_file_name("dst-copy")).unwrap();
                fs::create_dir(to).unwrap();
            });
            let err = move_with(&d.join("src"), &d.join("dst"), &Ctl::default()).unwrap_err();
            assert!(err.contains("original was kept"), "{err}");
        }
        assert_eq!(fs::read(d.join("src/x")).unwrap(), b"x");
        assert!(fs::read_dir(d.join("dst")).unwrap().next().is_none());
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_move_across_drives_never_removes_what_replaced_its_source() {
        // F-040: the original is swapped for another item while it is copied.
        let d = tmp("xdev-src-swapped");
        fs::write(d.join("a.txt"), b"source").unwrap();
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/x"), b"x").unwrap();
        let _h = excl_fails(libc::EXDEV);
        {
            let _a = after_copy::set(|from, _| {
                fs::rename(from, from.with_extension("old")).unwrap();
                fs::write(from, b"stranger").unwrap();
            });
            let err = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
            assert!(err.contains("original was kept") || err.contains("was left"), "{err}");
        }
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"stranger");
        assert_eq!(fs::read(d.join("a.old")).unwrap(), b"source");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"source");
        {
            let _a = after_copy::set(|from, _| {
                fs::rename(from, from.with_file_name("src-old")).unwrap();
                fs::create_dir(from).unwrap();
                fs::write(from.join("theirs"), b"theirs").unwrap();
            });
            let err = move_with(&d.join("src"), &d.join("dst"), &Ctl::default()).unwrap_err();
            assert!(err.contains("original was kept") || err.contains("was left"), "{err}");
        }
        assert_eq!(fs::read(d.join("src/theirs")).unwrap(), b"theirs");
        assert_eq!(fs::read(d.join("dst/x")).unwrap(), b"x");
        fs::remove_dir_all(&d).ok();
    }

    /// F-040 and F-041 on a real second volume, with no injected error: run by hand with
    /// `DIRMAP_XVOL` set to a folder on a disposable disk image (Q-011, Rich 3 Dec), and the
    /// test's own temporary folder on another volume. Checks the rename really crosses volumes.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    #[ignore]
    fn moves_to_a_real_second_volume_remove_only_what_was_copied_unchanged() {
        use std::os::unix::fs::MetadataExt;
        let other = PathBuf::from(std::env::var("DIRMAP_XVOL").expect("DIRMAP_XVOL: a folder on another volume"));
        let d = tmp("xvol");
        assert_ne!(fs::metadata(&d).unwrap().dev(), fs::metadata(&other).unwrap().dev(), "the image must be another volume");
        let mk = |name: &str| {
            let s = d.join(name);
            fs::create_dir_all(s.join("a")).unwrap();
            fs::create_dir_all(s.join("sub")).unwrap();
            fs::write(s.join("x"), b"ONLY DATA").unwrap();
            fs::write(s.join("sub/z"), b"z").unwrap();
            fs::write(s.join("a/h"), b"HARDLINK DATA").unwrap();
            fs::hard_link(s.join("a/h"), s.join("sub/h2")).unwrap();
            s
        };
        let to = |n: &str| other.join(format!("{n}-{}", std::process::id()));
        let renamed = rename_no_replace(&mk("probe"), &to("probe"));
        assert_eq!(renamed.unwrap_err().raw_os_error(), Some(libc::EXDEV), "a real move across volumes");
        {
            // Undisturbed, with hard links: the whole original goes, the copy holds it all.
            let src = mk("u");
            let id = move_with(&src, &to("u"), &Ctl::default()).unwrap();
            assert!(id.is_some() && !src.exists());
            assert_eq!(fs::read(to("u").join("sub/h2")).unwrap(), b"HARDLINK DATA");
            assert_eq!(fs::read(to("u").join("x")).unwrap(), b"ONLY DATA");
        }
        {
            // A child's copy goes: the original child stays, the rest goes.
            let src = mk("g");
            let _a = after_copy::set(|_, to| fs::remove_file(to.join("x")).unwrap());
            assert!(move_with(&src, &to("g"), &Ctl::default()).unwrap_err().contains("left"));
            assert_eq!(fs::read(src.join("x")).unwrap(), b"ONLY DATA", "THE ONLY COPY MUST STAY");
            assert!(!src.join("sub").exists() && !src.join("a").exists());
        }
        {
            // A child added, and a hard-linked file edited, after the copy: both stay, with all names.
            let src = mk("e");
            let _a = after_copy::set(|from, _| {
                use std::io::Write;
                fs::write(from.join("sub/new"), b"NEVER COPIED").unwrap();
                fs::OpenOptions::new().append(true).open(from.join("a/h")).unwrap().write_all(b" + EDIT").unwrap();
            });
            assert!(move_with(&src, &to("e"), &Ctl::default()).unwrap_err().contains("left"));
            assert_eq!(fs::read(src.join("sub/new")).unwrap(), b"NEVER COPIED");
            assert_eq!(fs::read(src.join("a/h")).unwrap(), b"HARDLINK DATA + EDIT");
            assert_eq!(fs::read(src.join("sub/h2")).unwrap(), b"HARDLINK DATA + EDIT");
            assert!(!src.join("x").exists() && !src.join("sub/z").exists());
        }
        let _ = fs::remove_dir_all(&d);
    }

    /// F-040 (Codex turn 75): with both folders still the same items, a move across drives
    /// removes from the original only what its copy holds unchanged. A child whose copy went,
    /// one added or changed while it was copied, and the folders holding them, are kept.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_folder_moved_across_drives_keeps_children_not_in_its_copy() {
        let d = tmp("xdev-children");
        let mk = |name: &str| {
            let s = d.join(name);
            fs::create_dir_all(s.join("sub")).unwrap();
            fs::write(s.join("x"), b"ONLY DATA").unwrap();
            fs::write(s.join("y"), b"y").unwrap();
            fs::write(s.join("sub/z"), b"z").unwrap();
            s
        };
        let _h = excl_fails(libc::EXDEV);
        let kept = |err: &str| assert!(err.contains("left"), "{err}");
        {
            // The copy of a child goes after it was copied.
            let src = mk("a");
            let _a = after_copy::set(|_, to| fs::remove_file(to.join("x")).unwrap());
            kept(&move_with(&src, &d.join("a2"), &Ctl::default()).unwrap_err());
            assert_eq!(fs::read(src.join("x")).unwrap(), b"ONLY DATA");
            assert!(!src.join("y").exists() && !src.join("sub").exists(), "copied children still go");
            assert_eq!(fs::read(d.join("a2/y")).unwrap(), b"y");
        }
        {
            // New work is added to the original, at its top and inside a subfolder.
            let src = mk("b");
            let _a = after_copy::set(|from, _| {
                fs::write(from.join("new-work"), b"NEVER COPIED").unwrap();
                fs::write(from.join("sub/new-too"), b"NEVER COPIED").unwrap();
            });
            kept(&move_with(&src, &d.join("b2"), &Ctl::default()).unwrap_err());
            assert_eq!(fs::read(src.join("new-work")).unwrap(), b"NEVER COPIED");
            assert_eq!(fs::read(src.join("sub/new-too")).unwrap(), b"NEVER COPIED");
            assert!(!src.join("x").exists() && !src.join("sub/z").exists());
            assert_eq!(fs::read(d.join("b2/sub/z")).unwrap(), b"z");
        }
        {
            // A child of the original is changed in place after it was copied.
            let src = mk("c");
            let _a = after_copy::set(|from, _| {
                use std::io::Write;
                fs::OpenOptions::new().append(true).open(from.join("x")).unwrap().write_all(b" + EDIT").unwrap();
            });
            kept(&move_with(&src, &d.join("c2"), &Ctl::default()).unwrap_err());
            assert_eq!(fs::read(src.join("x")).unwrap(), b"ONLY DATA + EDIT");
            assert_eq!(fs::read(d.join("c2/x")).unwrap(), b"ONLY DATA");
        }
        {
            // A single file changed in place after it was copied.
            fs::write(d.join("f.txt"), b"before").unwrap();
            let _a = after_copy::set(|from, _| fs::write(from, b"after!").unwrap());
            kept(&move_with(&d.join("f.txt"), &d.join("g.txt"), &Ctl::default()).unwrap_err());
            assert_eq!(fs::read(d.join("f.txt")).unwrap(), b"after!");
        }
        {
            // Undisturbed, the whole original goes, and the move is recorded.
            let src = mk("e");
            let id = move_with(&src, &d.join("e2"), &Ctl::default()).unwrap();
            assert!(id.is_some() && !src.exists());
            assert_eq!(fs::read(d.join("e2/x")).unwrap(), b"ONLY DATA");
            assert_eq!(fs::read(d.join("e2/sub/z")).unwrap(), b"z");
        }
        fs::remove_dir_all(&d).ok();
    }

    /// F-041 (Codex turn 77): a folder holding several names of one file (hard links), in
    /// separate subfolders, moved across drives undisturbed goes whole: removing one name
    /// changes the file's link count and change time, and that is this move's own doing, not an
    /// edit. A real edit to the shared file after it was copied still keeps every name of it,
    /// also one that keeps its size and modified time. A name outside the folder is untouched.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_folder_with_hard_links_moved_across_drives_goes_whole_unless_edited() {
        let d = tmp("xdev-hardlinks");
        let mk = |name: &str| {
            let s = d.join(name);
            fs::create_dir_all(s.join("a")).unwrap();
            fs::create_dir_all(s.join("b/c")).unwrap();
            fs::write(s.join("a/x"), b"HARDLINK DATA").unwrap();
            fs::hard_link(s.join("a/x"), s.join("b/c/y")).unwrap();
            fs::hard_link(s.join("a/x"), s.join("z")).unwrap();
            fs::write(s.join("plain"), b"plain").unwrap();
            s
        };
        let _h = excl_fails(libc::EXDEV);
        {
            // Undisturbed: every name goes, each copy holds the data.
            let src = mk("u");
            let id = move_with(&src, &d.join("u2"), &Ctl::default()).unwrap();
            assert!(id.is_some() && !src.exists());
            for n in ["a/x", "b/c/y", "z"] {
                assert_eq!(fs::read(d.join("u2").join(n)).unwrap(), b"HARDLINK DATA", "{n}");
            }
        }
        {
            // Another name of the file outside the folder: the folder goes, that name stays.
            let src = mk("o");
            fs::hard_link(src.join("a/x"), d.join("outside")).unwrap();
            move_with(&src, &d.join("o2"), &Ctl::default()).unwrap();
            assert!(!src.exists());
            assert_eq!(fs::read(d.join("outside")).unwrap(), b"HARDLINK DATA");
        }
        {
            // The shared file is changed after it was copied: none of its names go.
            let src = mk("e");
            let _a = after_copy::set(|from, _| {
                use std::io::Write;
                fs::OpenOptions::new().append(true).open(from.join("b/c/y")).unwrap().write_all(b" + EDIT").unwrap();
            });
            let err = move_with(&src, &d.join("e2"), &Ctl::default()).unwrap_err();
            assert!(err.contains("left"), "{err}");
            for n in ["a/x", "b/c/y", "z"] {
                assert_eq!(fs::read(src.join(n)).unwrap(), b"HARDLINK DATA + EDIT", "{n}");
            }
            assert!(!src.join("plain").exists(), "unchanged items still go");
        }
        {
            // Changed with its size and modified time put back: still kept (its change time moved).
            let src = mk("s");
            let _a = after_copy::set(|from, _| {
                let p = from.join("z");
                let when = fs::metadata(&p).unwrap().modified().unwrap();
                fs::write(&p, b"SAME-SIZE-EDT").unwrap();
                fs::File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();
            });
            let err = move_with(&src, &d.join("s2"), &Ctl::default()).unwrap_err();
            assert!(err.contains("left"), "{err}");
            for n in ["a/x", "b/c/y", "z"] {
                assert_eq!(fs::read(src.join(n)).unwrap(), b"SAME-SIZE-EDT", "{n}");
            }
        }
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn undo_and_restore_on_an_unsupported_drive_keep_everything() {
        let d = tmp("unsup-undo");
        fs::write(d.join("moved.txt"), b"moved").unwrap();
        fs::write(d.join("binned"), b"binned").unwrap();
        fs::write(d.join("binned.info"), b"info").unwrap();
        let receipt = Receipt { in_bin: d.join("binned"), info: Some(d.join("binned.info")), id: ident(&d.join("binned")) };
        let steps = vec![
            Step::Moved { from: d.join("orig.txt"), to: d.join("moved.txt"), id: ident(&d.join("moved.txt")) },
            Step::Trashed { original: d.join("restored"), receipt: Some(receipt.clone()) },
        ];
        let _h = excl_fails(libc::ENOTSUP);
        let (errors, _, redo) = undo(&steps);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().all(|e| e.contains(UNSAFE_RENAME)), "{errors:?}");
        assert!(redo.is_empty());
        assert_eq!(fs::read(d.join("moved.txt")).unwrap(), b"moved");
        assert!(!d.join("orig.txt").exists() && !d.join("restored").exists());
        // The receipt is kept: the item and the bin's note are both still there.
        let err = restore(&receipt, &d.join("restored")).unwrap_err();
        assert!(err.contains(UNSAFE_RENAME), "{err}");
        assert_eq!(fs::read(d.join("binned")).unwrap(), b"binned");
        assert_eq!(fs::read(d.join("binned.info")).unwrap(), b"info");
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn real_drive_renames_exclusively_or_refuses_without_change() {
        // P-010 on whatever drive holds the temp folder (no injection): every rename either
        // succeeds exclusively or is refused with everything left as it was, the same way each
        // time. Disk-image runs set TMPDIR to exFAT/FAT/APFS and check the printed marker.
        let d = tmp("p010-real");
        fs::write(d.join("a.txt"), b"source").unwrap();
        fs::write(d.join("b.txt"), b"mine").unwrap();
        fs::create_dir(d.join("src")).unwrap();
        fs::write(d.join("src/x"), b"x").unwrap();
        fs::write(d.join("binned"), b"binned").unwrap();
        fs::write(d.join("binned.info"), b"info").unwrap();
        let names = || listed(&d);
        // Occupied: refused as occupied on every drive, both kept.
        let err = move_with(&d.join("a.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
        assert!(err.starts_with("There's already something at"), "{err}");
        let e = rename_no_replace(&d.join("a.txt"), &d.join("b.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(d.join("b.txt")).unwrap(), b"mine");
        let before = names();
        let refused = match actions::rename(&d.join("a.txt"), "free.txt") {
            Ok(p) => {
                assert_eq!(fs::read(&p).unwrap(), b"source");
                actions::rename(&p, "a.txt").unwrap();
                false
            }
            Err(err) => {
                assert!(err.contains(UNSAFE_RENAME), "{err}");
                true
            }
        };
        assert_eq!(names(), before);
        let check = |r: Result<(), String>| match r {
            Ok(()) => assert!(!refused, "renamed after an earlier refusal"),
            Err(err) => assert!(refused && err.contains(UNSAFE_RENAME), "{err}"),
        };
        // A change of case only: the actual spelling changes, or nothing does.
        check(actions::rename(&d.join("a.txt"), "A.txt").map(|_| ()));
        let spelled = if refused { "a.txt" } else { "A.txt" };
        assert!(names().iter().any(|n| n == spelled), "{:?}", names());
        assert_eq!(fs::read(d.join(spelled)).unwrap(), b"source");
        // Same-drive moves of a file and a folder.
        check(move_with(&d.join(spelled), &d.join("moved.txt"), &Ctl::default()).map(|_| ()));
        check(move_with(&d.join("src"), &d.join("dst"), &Ctl::default()).map(|_| ()));
        let (file, dir) = if refused { (spelled, "src") } else { ("moved.txt", "dst") };
        assert_eq!(fs::read(d.join(file)).unwrap(), b"source");
        assert_eq!(fs::read(d.join(dir).join("x")).unwrap(), b"x");
        // Undo of a recorded move, and Restore from the bin keeping its receipt on refusal.
        if !refused {
            let (errors, _, _) = undo(&[Step::Moved { from: d.join("again.txt"), to: d.join(file), id: ident(&d.join(file)) }]);
            assert!(errors.is_empty(), "{errors:?}");
            fs::rename(d.join("again.txt"), d.join(file)).unwrap();
        } else {
            let (errors, _, redo) = undo(&[Step::Moved { from: d.join("again.txt"), to: d.join(file), id: ident(&d.join(file)) }]);
            assert!(errors.len() == 1 && errors[0].contains(UNSAFE_RENAME) && redo.is_empty(), "{errors:?}");
        }
        let receipt = Receipt { in_bin: d.join("binned"), info: Some(d.join("binned.info")), id: ident(&d.join("binned")) };
        check(restore(&receipt, &d.join("restored")).map(|_| ()));
        if refused {
            assert_eq!(fs::read(d.join("binned")).unwrap(), b"binned");
            assert_eq!(fs::read(d.join("binned.info")).unwrap(), b"info");
            assert!(!d.join("restored").exists());
        } else {
            assert_eq!(fs::read(d.join("restored")).unwrap(), b"binned");
            assert!(!d.join("binned.info").exists());
        }
        assert!(!d.join("again.txt").exists() && fs::read(d.join("b.txt")).unwrap() == b"mine");
        println!("{}", if refused { "P-010 refused unsupported, nothing changed" } else { "P-010 renamed exclusively" });
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn pause_and_stop() {
        let d = tmp("pause");
        let src = d.join("big.bin");
        let f = fs::File::create(&src).unwrap();
        f.set_len(40 << 20).unwrap();
        drop(f);
        let dest = d.join("to");
        fs::create_dir(&dest).unwrap();
        // Paused: nothing is copied until it's resumed.
        let ctl = std::sync::Arc::new(Ctl::default());
        ctl.paused.store(true, Ordering::Relaxed);
        let (c, s2, d2) = (ctl.clone(), src.clone(), dest.clone());
        let h = std::thread::spawn(move || transfer_with(&[s2], &d2, true, &mut |_| Choice::Stop, &c));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(ctl.bytes_done.load(Ordering::Relaxed), 0);
        assert_eq!(ctl.bytes_total.load(Ordering::Relaxed), 40 << 20);
        ctl.paused.store(false, Ordering::Relaxed);
        let out = h.join().unwrap();
        assert!(out.errors.is_empty() && !out.stopped, "{out:?}");
        assert_eq!(fs::metadata(dest.join("big.bin")).unwrap().len(), 40 << 20);
        assert_eq!(fs::metadata(dest.join("big.bin")).unwrap().modified().unwrap(), fs::metadata(&src).unwrap().modified().unwrap());
        // Stopped: nothing half-made is left, and it isn't an error.
        let ctl = Ctl::default();
        ctl.stop.store(true, Ordering::Relaxed);
        let out = transfer_with(&[src.clone()], &d.join("to"), true, &mut |_| Choice::KeepBoth, &ctl);
        assert!(out.stopped && out.errors.is_empty() && out.made.is_empty(), "{out:?}");
        let stopped_dir = d.join("to2");
        fs::create_dir(&stopped_dir).unwrap();
        let ctl = Ctl::default();
        ctl.stop.store(true, Ordering::Relaxed);
        assert!(copy_tree(&src, &stopped_dir.join("x"), &ctl).is_err());
        fs::remove_dir_all(&d).ok();
    }

    /// F-008: something put at the target after it was seen free (by another job) is neither
    /// overwritten nor deleted by a copy that fails or is stopped there.
    #[test]
    fn a_copy_leaves_what_appeared_at_its_target_alone() {
        let d = tmp("owned");
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::write(d.join("src/sub/a.txt"), "mine").unwrap();
        fs::write(d.join("f.txt"), "mine").unwrap();
        let theirs = |t: &Path| {
            fs::create_dir_all(t).unwrap();
            fs::write(t.join("theirs.txt"), "unique unrelated bytes").unwrap();
        };
        // A folder: the other job's folder and bytes survive; no step to undo.
        let t = d.join("t1");
        theirs(&t);
        let mut out = Outcome::default();
        assert_eq!(put(&d.join("src"), &t, true, &mut out, &Ctl::default()), None);
        assert_eq!(fs::read(t.join("theirs.txt")).unwrap(), b"unique unrelated bytes");
        assert!(out.steps.is_empty() && out.errors.len() == 1 && !out.stopped, "{out:?}");
        // Stopped before starting: the same.
        let t = d.join("t2");
        theirs(&t);
        let ctl = Ctl::default();
        ctl.stop.store(true, Ordering::Relaxed);
        let mut out = Outcome::default();
        assert_eq!(put(&d.join("src"), &t, true, &mut out, &ctl), None);
        assert_eq!(fs::read(t.join("theirs.txt")).unwrap(), b"unique unrelated bytes");
        assert!(out.steps.is_empty() && out.stopped, "{out:?}");
        // A file is not written over, and no Created step would let Undo delete theirs.
        let t = d.join("t3.txt");
        fs::write(&t, "their file").unwrap();
        let mut out = Outcome::default();
        assert_eq!(put(&d.join("f.txt"), &t, true, &mut out, &Ctl::default()), None);
        assert_eq!(fs::read(&t).unwrap(), b"their file");
        assert!(out.steps.is_empty() && out.errors.len() == 1, "{out:?}");
        // Free targets still copy, and a stopped copy still tidies what it made.
        let mut out = Outcome::default();
        assert!(put(&d.join("src"), &d.join("free"), true, &mut out, &Ctl::default()).is_some());
        assert_eq!(fs::read(d.join("free/sub/a.txt")).unwrap(), b"mine");
        let ctl = Ctl::default();
        ctl.paused.store(true, Ordering::Relaxed);
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                ctl.stop.store(true, Ordering::Relaxed);
            });
            let mut out = Outcome::default();
            // Paused before it starts, then stopped: nothing was made, nothing is left.
            assert_eq!(put(&d.join("src"), &d.join("free2"), true, &mut out, &ctl), None);
            assert!(out.stopped, "{out:?}");
        });
        assert!(fs::symlink_metadata(d.join("free2")).is_err());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn clashes_are_asked_and_undone() {
        let d = tmp("clash");
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(b.join("sub")).unwrap();
        fs::write(a.join("x.txt"), "new").unwrap();
        fs::write(b.join("x.txt"), "old").unwrap();
        fs::write(a.join("y.txt"), "y").unwrap();
        fs::write(a.join("sub/z.txt"), "z").unwrap();
        fs::write(b.join("sub/keep.txt"), "k").unwrap();

        // Keep Both for the file, Merge for the folder; y.txt has no clash.
        let mut asked = Vec::new();
        let srcs = vec![a.join("x.txt"), a.join("y.txt"), a.join("sub")];
        let out = transfer(&srcs, &b, true, &mut |c| {
            asked.push(c.dest.file_name().unwrap().to_string_lossy().to_string());
            if c.src_dir { Choice::Merge } else { Choice::KeepBoth }
        });
        assert_eq!(asked, ["x.txt", "sub"]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(fs::read_to_string(b.join("x 2.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(b.join("x.txt")).unwrap(), "old");
        assert!(b.join("y.txt").exists() && b.join("sub/z.txt").exists() && b.join("sub/keep.txt").exists());
        // Undo removes the copies only (into the test's own bin, never the real one: F-032).
        let _bin = actions::test_bin::set(&d.join("bin"));
        let u = undo_kept(&out.steps, None);
        if !cfg!(unix) {
            // Q-009/F-036: where items can't be told apart, nothing is binned and every step stays.
            refused_everywhere(&u, &out.steps);
            assert!(b.join("x 2.txt").exists() && b.join("y.txt").exists() && b.join("sub/z.txt").exists());
            assert!(listed(&d.join("bin")).is_empty());
            fs::remove_dir_all(&d).ok();
            return;
        }
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert!(!b.join("x 2.txt").exists() && !b.join("y.txt").exists() && !b.join("sub/z.txt").exists());
        assert!(b.join("x.txt").exists() && b.join("sub/keep.txt").exists());
        assert_eq!(listed(&d.join("bin")), ["x 2.txt", "y.txt", "z.txt"]);
        fs::remove_dir_all(&d).ok();
    }

    /// Q-009/F-036: where items can't be told apart (Windows for now), every step of `steps` was
    /// refused with the reason, none went back, and all stay for a later Undo.
    fn refused_everywhere(u: &Undone, steps: &[Step]) {
        assert_eq!(u.errors.len(), steps.len(), "{u:?}");
        assert!(u.errors.iter().all(|e| e.contains("couldn't tell") && e.contains("on this system")), "{u:?}");
        assert!(u.redo.is_empty(), "{u:?}");
        assert_eq!(u.left, steps);
    }

    /// Puts a new item (made while `p`'s item still exists, so it can't reuse its identity) at
    /// `p` in its place, with an old modified time, as another program replacing it would.
    #[cfg(unix)]
    fn replace_with_stranger(p: &Path, text: &str) {
        let s = p.with_file_name("stranger-being-made");
        fs::write(&s, text).unwrap();
        fs::File::options().write(true).open(&s).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        actions::delete(p).unwrap();
        fs::rename(&s, p).unwrap();
    }

    // Identity checks are Unix-only (`identifiable`); on Windows and servers Undo refuses
    // instead (F-015, F-034, Q-009).
    #[cfg(unix)]
    #[test]
    fn undo_never_bins_what_replaced_a_copy() {
        // F-015: a copy that someone else's item has replaced (an old modified time, so the
        // changed-since check doesn't see it) is not Undo's to take away. The stranger stays,
        // and the step stays on Undo.
        let d = tmp("f015copy");
        fs::create_dir_all(d.join("a")).unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("a/x.txt"), "ours").unwrap();
        fs::create_dir_all(d.join("a/dir")).unwrap();
        let out = transfer(&[d.join("a/x.txt"), d.join("a/dir")], &d.join("b"), true, &mut |_| Choice::Stop);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let done = SystemTime::now();
        replace_with_stranger(&d.join("b/x.txt"), "stranger");
        replace_with_stranger(&d.join("b/dir"), "stranger dir");
        let _bin = actions::test_bin::set(&d.join("bin"));
        let u = undo_kept(&out.steps, Some(done));
        assert_eq!(fs::read_to_string(d.join("b/x.txt")).unwrap(), "stranger");
        assert_eq!(fs::read_to_string(d.join("b/dir")).unwrap(), "stranger dir");
        assert!(listed(&d.join("bin")).is_empty(), "binned: {:?}", listed(&d.join("bin")));
        assert_eq!(u.errors.len(), 2, "{:?}", u.errors);
        assert!(u.errors.iter().all(|e| e.contains("replaced")), "{:?}", u.errors);
        assert_eq!(u.left, out.steps);
        fs::remove_dir_all(&d).ok();
    }

    // Identity checks are Unix-only (`identifiable`); on Windows and servers Undo refuses
    // instead (F-015, F-034, Q-009).
    #[cfg(unix)]
    #[test]
    fn undo_never_moves_back_what_replaced_a_moved_item() {
        // F-015: an item moved away and then replaced at its new place by someone else's is
        // not moved back. The stranger stays, nothing appears at
        // the old place, and the steps stay on Undo.
        let d = tmp("f015move");
        fs::create_dir_all(d.join("a")).unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("a/m.txt"), "ours").unwrap();
        let out = transfer(&[d.join("a/m.txt")], &d.join("b"), false, &mut |_| Choice::Stop);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        replace_with_stranger(&d.join("b/m.txt"), "stranger");
        let u = undo_kept(&out.steps, None);
        assert_eq!(fs::read_to_string(d.join("b/m.txt")).unwrap(), "stranger");
        assert!(fs::symlink_metadata(d.join("a/m.txt")).is_err(), "the stranger was moved back");
        assert_eq!(u.errors.len(), 1, "{:?}", u.errors);
        assert!(u.errors[0].contains("replaced"), "{:?}", u.errors);
        assert_eq!(u.left, out.steps);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_takes_an_item_it_cannot_identify() {
        // F-015 (D-007): where items can be told apart, a step with no recorded identity is
        // refused, not decided by name and time; the item stays and the step stays on Undo.
        let d = tmp("f015none");
        fs::write(d.join("made"), "theirs?").unwrap();
        fs::write(d.join("moved"), "theirs?").unwrap();
        let steps = [Step::Created(d.join("made"), None), Step::Moved { from: d.join("back"), to: d.join("moved"), id: None }];
        let _bin = actions::test_bin::set(&d.join("bin"));
        let u = undo_kept(&steps, Some(SystemTime::now()));
        assert_eq!(u.errors.len(), 2, "{:?}", u.errors);
        assert!(u.errors.iter().all(|e| e.contains("couldn't tell")), "{:?}", u.errors);
        assert_eq!(u.left, steps);
        assert!(u.redo.is_empty());
        assert_eq!(listed(&d), ["bin", "made", "moved"]);
        assert!(listed(&d.join("bin")).is_empty());
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn undo_refuses_where_items_cannot_be_told_apart() {
        // Q-009 (Rich, 2026-12-03): on a server no identity is recorded, so Undo never deletes or
        // moves back what is at the name; it says why. No server is contacted by this check.
        let p = Path::new("sftp://example.invalid/home/me/copy.txt");
        assert!(remote::is_remote(p) && !identifiable(p));
        for id in [None, Some(Ident(1, 2, 0))] {
            let e = ours(p, id).unwrap_err();
            assert!(e.contains("couldn't tell") && e.contains("on a server"), "{e}");
        }
    }

    /// F-035: an item sent to the bin, the receipt Undo will use, and the one-step history.
    #[cfg(unix)]
    fn binned(d: &Path, text: &str) -> (Receipt, Vec<Step>) {
        fs::write(d.join("o"), text).unwrap();
        let r = actions::trash_keep(&d.join("o")).unwrap().expect("the test bin says where it went");
        let steps = vec![Step::Trashed { original: d.join("o"), receipt: Some(r.clone()) }];
        (r, steps)
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_restores_what_replaced_an_item_in_the_bin() {
        // F-035: the receipt names the item that was binned, not just a place in the bin. If
        // something else is at that place now, it isn't brought out; the step stays on Undo.
        let d = tmp("f035swap");
        let _bin = actions::test_bin::set(&d.join("bin"));
        let (r, steps) = binned(&d, "ours");
        assert!(r.id.is_some(), "the binned item's identity is recorded: {r:?}");
        replace_with_stranger(&r.in_bin, "stranger");
        let u = undo_kept(&steps, None);
        assert_eq!(u.errors.len(), 1, "{:?}", u.errors);
        assert!(u.errors[0].contains("replaced"), "{:?}", u.errors);
        assert!(fs::symlink_metadata(d.join("o")).is_err(), "the stranger was brought out of the bin");
        assert_eq!(fs::read_to_string(&r.in_bin).unwrap(), "stranger");
        assert_eq!(u.left, steps);
        assert!(u.redo.is_empty());
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_restores_from_the_bin_an_item_it_cannot_identify() {
        // F-035: no recorded identity (the bin was searched and the item there wasn't the one
        // binned, or none could be read) is refused, not decided by the bin's path.
        let d = tmp("f035none");
        fs::create_dir_all(d.join("bin")).unwrap();
        fs::write(d.join("bin/o"), "whose?").unwrap();
        let steps = vec![Step::Trashed { original: d.join("o"), receipt: Some(Receipt { in_bin: d.join("bin/o"), info: None, id: None }) }];
        let u = undo_kept(&steps, None);
        assert_eq!(u.errors.len(), 1, "{:?}", u.errors);
        assert!(u.errors[0].contains("couldn't tell"), "{:?}", u.errors);
        assert!(fs::symlink_metadata(d.join("o")).is_err());
        assert_eq!(fs::read_to_string(d.join("bin/o")).unwrap(), "whose?");
        assert_eq!(u.left, steps);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_restores_from_the_bin_over_an_occupied_name() {
        // F-035: something new at the original name stays; the binned item stays in the bin and
        // the step on Undo, to put back once the name is free.
        let d = tmp("f035occupied");
        let _bin = actions::test_bin::set(&d.join("bin"));
        let (r, steps) = binned(&d, "ours");
        fs::write(d.join("o"), "someone's new file").unwrap();
        let u = undo_kept(&steps, None);
        assert_eq!(u.errors.len(), 1, "{:?}", u.errors);
        assert!(u.errors[0].contains("already something"), "{:?}", u.errors);
        assert_eq!(fs::read_to_string(d.join("o")).unwrap(), "someone's new file");
        assert_eq!(fs::read_to_string(&r.in_bin).unwrap(), "ours");
        assert_eq!(u.left, steps);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn restored_items_keep_their_identity_through_redo() {
        // F-035: put back from the bin, binned again by Redo, put back again: each step records
        // the item's own identity. And Redo won't bin a stranger that replaced the restored item.
        let d = tmp("f035round");
        let _bin = actions::test_bin::set(&d.join("bin"));
        let (r, steps) = binned(&d, "ours");
        let mine = r.id.unwrap();
        let u = undo_kept(&steps, None);
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert_eq!(fs::read_to_string(d.join("o")).unwrap(), "ours");
        assert_eq!(u.redo, [Step::Created(d.join("o"), Some(mine))]);
        // Redo: back to the bin, with a receipt bound to the same item.
        let again = undo_kept(&u.redo, None);
        assert!(again.errors.is_empty(), "{:?}", again.errors);
        let [Step::Trashed { receipt: Some(r2), .. }] = again.redo.as_slice() else { panic!("{:?}", again.redo) };
        assert_eq!(r2.id, Some(mine));
        // Undo again: out of the bin again.
        let back = undo_kept(&again.redo, None);
        assert!(back.errors.is_empty(), "{:?}", back.errors);
        assert_eq!(fs::read_to_string(d.join("o")).unwrap(), "ours");
        // Someone replaces it: Redo leaves theirs.
        replace_with_stranger(&d.join("o"), "stranger");
        let refused = undo_kept(&back.redo, None);
        assert_eq!(refused.errors.len(), 1, "{:?}", refused.errors);
        assert!(refused.errors[0].contains("replaced"), "{:?}", refused.errors);
        assert_eq!(fs::read_to_string(d.join("o")).unwrap(), "stranger");
        assert_eq!(refused.left, back.redo);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_and_redo_keep_track_of_the_item() {
        // F-015: a copy undone (to the bin) and redone (put back) is still recognised, so it can
        // be undone again; a move undone and redone likewise. The recorded identities are the
        // items' own.
        let d = tmp("f015round");
        fs::create_dir_all(d.join("a")).unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("a/c.txt"), "copy me").unwrap();
        fs::write(d.join("a/m.txt"), "move me").unwrap();
        let _bin = actions::test_bin::set(&d.join("bin"));
        let copied = transfer(&[d.join("a/c.txt")], &d.join("b"), true, &mut |_| Choice::Stop);
        let moved = transfer(&[d.join("a/m.txt")], &d.join("b"), false, &mut |_| Choice::Stop);
        assert!(copied.errors.is_empty() && moved.errors.is_empty());
        assert_eq!(copied.steps, [Step::Created(d.join("b/c.txt"), ident(&d.join("b/c.txt")))]);
        assert!(ident(&d.join("b/c.txt")).is_some() && ident(&d.join("b/c.txt")) != ident(&d.join("a/c.txt")));
        assert_eq!(moved.steps, [Step::Moved { from: d.join("a/m.txt"), to: d.join("b/m.txt"), id: ident(&d.join("b/m.txt")) }]);
        let steps: Vec<Step> = copied.steps.iter().chain(&moved.steps).cloned().collect();
        let u = undo_kept(&steps, None);
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert_eq!(listed(&d.join("b")), Vec::<String>::new());
        assert_eq!(listed(&d.join("bin")), ["c.txt"]);
        assert_eq!(fs::read_to_string(d.join("a/m.txt")).unwrap(), "move me");
        let r = undo_kept(&u.redo, None);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(fs::read_to_string(d.join("b/c.txt")).unwrap(), "copy me");
        assert_eq!(fs::read_to_string(d.join("b/m.txt")).unwrap(), "move me");
        assert!(r.redo.iter().all(|s| matches!(s, Step::Created(_, Some(_)) | Step::Moved { id: Some(_), .. })), "{:?}", r.redo);
        let again = undo_kept(&r.redo, None);
        assert!(again.errors.is_empty(), "{:?}", again.errors);
        assert_eq!(listed(&d.join("b")), Vec::<String>::new());
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_keeps_a_chain_whose_item_was_replaced() {
        // F-015 with F-016: a -> t -> b (a batch rename), then a stranger replaces the item at
        // b. Neither move is undone, so nothing reaches t or a; both steps stay on Undo.
        let d = tmp("f015chain");
        fs::write(d.join("b"), "ours").unwrap();
        let id = ident(&d.join("b"));
        let steps = [Step::Moved { from: d.join("a"), to: d.join("t"), id }, Step::Moved { from: d.join("t"), to: d.join("b"), id }];
        replace_with_stranger(&d.join("b"), "stranger");
        let u = undo_kept(&steps, None);
        assert_eq!(u.left, steps, "{:?}", u.errors);
        assert_eq!(u.errors.len(), 1, "{:?}", u.errors);
        assert_eq!(listed(&d), ["b"]);
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "stranger");
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn redo_of_a_merge_never_removes_a_folder_someone_else_made() {
        // F-015: undoing a Merge makes its emptied folder again; if a folder of that name is
        // already there it isn't Undo's, so Redo refuses to bin it.
        let d = tmp("f015merge");
        fs::create_dir_all(d.join("theirs")).unwrap();
        let u = undo_kept(&[Step::RemovedDir(d.join("theirs")), Step::RemovedDir(d.join("gone"))], None);
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert_eq!(u.redo, [Step::Created(d.join("gone"), ident(&d.join("gone"))), Step::Created(d.join("theirs"), None)]);
        let _bin = actions::test_bin::set(&d.join("bin"));
        let r = undo_kept(&u.redo, None);
        assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
        assert_eq!(listed(&d), ["bin", "theirs"]);
        assert_eq!(listed(&d.join("bin")), ["gone"]);
        fs::remove_dir_all(&d).ok();
    }

    /// A merge move of `from/album/one.txt` into `to/album`, undone: the steps that redo it.
    #[cfg(unix)]
    fn undone_merge(d: &Path) -> Vec<Step> {
        fs::create_dir_all(d.join("from/album")).unwrap();
        fs::write(d.join("from/album/one.txt"), "1").unwrap();
        fs::create_dir_all(d.join("to/album")).unwrap();
        let out = transfer(&[d.join("from/album")], &d.join("to"), false, &mut |_| Choice::Merge);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let u = undo_kept(&out.steps, None);
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert_eq!(fs::read_to_string(d.join("from/album/one.txt")).unwrap(), "1");
        assert!(matches!(u.redo.as_slice(), [Step::Created(..), Step::Moved { .. }]), "{:?}", u.redo);
        u.redo
    }

    #[cfg(unix)]
    #[test]
    fn redo_of_an_undone_merge_is_not_changed_by_its_own_moves() {
        // Ordered playback: redoing an undone merge moves the file out of the remade folder,
        // then bins the folder. Moving the file out changes the folder's time, but that is this
        // Redo's own doing, not a later change, so the emptied folder still goes. (Redone a
        // while after the Undo: the folder's and the file's times are set back to before `since`.)
        let d = tmp("redo-merge-late");
        let redo = undone_merge(&d);
        let old = SystemTime::now() - Duration::from_secs(60);
        fs::File::open(d.join("from/album/one.txt")).unwrap().set_modified(old).unwrap();
        fs::File::open(d.join("from/album")).unwrap().set_modified(old).unwrap();
        let _bin = actions::test_bin::set(&d.join("bin"));
        let r = undo_kept(&redo, Some(SystemTime::now() - Duration::from_secs(30)));
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(fs::read_to_string(d.join("to/album/one.txt")).unwrap(), "1");
        assert_eq!(listed(&d.join("from")), Vec::<String>::new());
        assert_eq!(listed(&d.join("bin")), ["album"]);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn undo_never_bins_a_folder_still_holding_what_it_could_not_move_out() {
        // Ordered playback: redoing an undone merge must move the file out before it bins the
        // remade folder. When that move can't happen (its name in the other folder is taken),
        // the folder still holds the file, so it isn't binned with it: both steps stay, in order.
        let d = tmp("redo-merge-held");
        let redo = undone_merge(&d);
        fs::write(d.join("to/album/one.txt"), "theirs").unwrap();
        let _bin = actions::test_bin::set(&d.join("bin"));
        let r = undo_kept(&redo, None);
        assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
        assert_eq!(r.left, redo, "{:?}", r.errors);
        assert!(r.redo.is_empty(), "{:?}", r.redo);
        assert_eq!(fs::read_to_string(d.join("from/album/one.txt")).unwrap(), "1");
        assert_eq!(fs::read_to_string(d.join("to/album/one.txt")).unwrap(), "theirs");
        assert!(fs::symlink_metadata(d.join("bin")).map_or(true, |_| listed(&d.join("bin")).is_empty()));
        // Once the name is free again, trying again finishes it.
        fs::remove_file(d.join("to/album/one.txt")).unwrap();
        let again = undo_kept(&r.left, None);
        assert!(again.errors.is_empty(), "{:?}", again.errors);
        assert_eq!(fs::read_to_string(d.join("to/album/one.txt")).unwrap(), "1");
        assert_eq!(listed(&d.join("bin")), ["album"]);
        fs::remove_dir_all(&d).ok();
    }

    /// `undone_merge` with two files, `one.txt` and `two.txt`, all times set back a minute (the
    /// Redo comes a while after the Undo), and a bin.
    #[cfg(unix)]
    fn undone_merge_of_two(d: &Path) -> (Vec<Step>, actions::test_bin::Set) {
        fs::create_dir_all(d.join("from/album")).unwrap();
        fs::write(d.join("from/album/one.txt"), "1").unwrap();
        fs::write(d.join("from/album/two.txt"), "2").unwrap();
        fs::create_dir_all(d.join("to/album")).unwrap();
        let out = transfer(&[d.join("from/album")], &d.join("to"), false, &mut |_| Choice::Merge);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let u = undo_kept(&out.steps, None);
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert!(matches!(u.redo.as_slice(), [Step::Created(..), Step::Moved { .. }, Step::Moved { .. }]), "{:?}", u.redo);
        let old = SystemTime::now() - Duration::from_secs(60);
        for f in ["from/album/one.txt", "from/album/two.txt", "from/album"] {
            fs::File::open(d.join(f)).unwrap().set_modified(old).unwrap();
        }
        (u.redo, actions::test_bin::set(&d.join("bin")))
    }

    #[cfg(unix)]
    #[test]
    fn redo_tried_again_is_not_changed_by_its_own_first_try() {
        // F-039 retry (Codex D-010): a Redo that moved one file out of the remade folder but not
        // the other keeps [Created, Moved]. Its first try changed the folder's time; trying again
        // once the name is free must not count that as a later change.
        let d = tmp("redo-merge-retry");
        let (redo, _bin) = undone_merge_of_two(&d);
        let since = SystemTime::now() - Duration::from_secs(30);
        let blocked = redo.iter().find_map(|s| match s { Step::Moved { from, .. } => Some(from.clone()), _ => None }).unwrap();
        fs::write(&blocked, "theirs").unwrap();
        let r = undo_kept(&redo, Some(since));
        assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
        assert!(matches!(r.left.as_slice(), [Step::Created(..), Step::Moved { .. }]), "{:?}", r.left);
        fs::remove_file(&blocked).unwrap();
        let again = undo_kept(&r.left, r.left_since);
        assert!(again.errors.is_empty(), "{:?}", again.errors);
        assert!(again.left.is_empty(), "{:?}", again.left);
        assert_eq!(fs::read_to_string(d.join("to/album/one.txt")).unwrap(), "1");
        assert_eq!(fs::read_to_string(d.join("to/album/two.txt")).unwrap(), "2");
        assert_eq!(listed(&d.join("from")), Vec::<String>::new());
        assert_eq!(listed(&d.join("bin")), ["album"]);
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn redo_tried_again_still_keeps_a_folder_changed_between_tries() {
        // A real change to the remade folder after the first try is still a later change: the
        // retry moves the file out but leaves the folder with the new file in it.
        let d = tmp("redo-merge-retry-edit");
        let (redo, _bin) = undone_merge_of_two(&d);
        let blocked = redo.iter().find_map(|s| match s { Step::Moved { from, .. } => Some(from.clone()), _ => None }).unwrap();
        fs::write(&blocked, "theirs").unwrap();
        let r = undo_kept(&redo, Some(SystemTime::now() - Duration::from_secs(30)));
        assert_eq!(r.left.len(), 2, "{:?}", r.errors);
        fs::remove_file(&blocked).unwrap();
        fs::write(d.join("from/album/new.txt"), "mine").unwrap();
        fs::File::open(d.join("from/album/new.txt")).unwrap().set_modified(SystemTime::now() + Duration::from_secs(60)).unwrap();
        let again = undo_kept(&r.left, r.left_since);
        assert_eq!(again.errors.len(), 1, "{:?}", again.errors);
        assert!(again.errors[0].contains("has changed since"), "{:?}", again.errors);
        assert!(again.left.is_empty(), "{:?}", again.left);
        assert_eq!(fs::read_to_string(d.join("from/album/new.txt")).unwrap(), "mine");
        assert_eq!(listed(&d.join("to/album")), ["one.txt", "two.txt"]);
        assert!(fs::symlink_metadata(d.join("bin")).map_or(true, |_| listed(&d.join("bin")).is_empty()));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)]
    #[test]
    fn redo_tried_again_still_keeps_a_folder_changed_before_the_first_try() {
        // A change made before the first try, to a folder that try couldn't take away because it
        // still held a file, is still a later change when trying again from the new baseline.
        let d = tmp("redo-merge-retry-before");
        let (redo, _bin) = undone_merge_of_two(&d);
        let blocked = redo.iter().find_map(|s| match s { Step::Moved { from, .. } => Some(from.clone()), _ => None }).unwrap();
        fs::write(&blocked, "theirs").unwrap();
        let since = SystemTime::now() - Duration::from_secs(30);
        fs::write(d.join("from/album/new.txt"), "mine").unwrap();
        let r = undo_kept(&redo, Some(since));
        assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
        fs::remove_file(&blocked).unwrap();
        let again = undo_kept(&r.left, r.left_since);
        assert_eq!(fs::read_to_string(d.join("from/album/new.txt")).unwrap(), "mine");
        assert_eq!(listed(&d.join("to/album")), ["one.txt", "two.txt"]);
        assert!(fs::symlink_metadata(d.join("bin")).map_or(true, |_| listed(&d.join("bin")).is_empty()), "{:?}", again.errors);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn copy_merge_keeps_source_folders() {
        // F-003: merging a copied folder into one of the same name must leave the source alone,
        // including folders that are (or end up) empty.
        let d = tmp("copy-merge");
        let (from, to) = (d.join("from"), d.join("to"));
        fs::create_dir_all(from.join("empty")).unwrap();
        fs::create_dir_all(to.join("empty")).unwrap();
        let out = transfer(&[from.join("empty")], &to, true, &mut |_| Choice::Merge);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(from.join("empty").is_dir(), "an empty source folder survives a copy: {out:?}");
        assert!(!out.steps.iter().any(|s| matches!(s, Step::RemovedDir(_))), "{out:?}");

        fs::create_dir_all(from.join("album/inner")).unwrap();
        fs::write(from.join("album/keep.txt"), "keep").unwrap();
        fs::create_dir_all(to.join("album/inner")).unwrap();
        let out = transfer(&[from.join("album")], &to, true, &mut |_| Choice::Merge);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(from.join("album/inner").is_dir(), "an empty source subfolder survives a copy: {out:?}");
        assert_eq!(fs::read_to_string(from.join("album/keep.txt")).unwrap(), "keep");
        assert_eq!(fs::read_to_string(to.join("album/keep.txt")).unwrap(), "keep");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn replace_never_takes_away_the_source() {
        // F-004: placing a/x/x into a clashes with a/x, which holds the source. Replacing a/x would
        // bin (or on a server, delete) the source before it's placed. Merge and Keep Both still work.
        for copy in [true, false] {
            let d = tmp(if copy { "replace-holder-copy" } else { "replace-holder-move" });
            let (a, holder) = (d.join("a"), d.join("a/x"));
            let src = holder.join("x");
            fs::create_dir_all(&src).unwrap();
            fs::write(src.join("payload.txt"), "source").unwrap();
            fs::write(holder.join("old.txt"), "target").unwrap();
            let mut asked = 0;
            let out = transfer(&[src.clone()], &a, copy, &mut |c| {
                asked += 1;
                assert_eq!(c.dest, holder);
                Choice::Replace
            });
            assert_eq!(asked, 1);
            assert_eq!(out.errors, ["Can't replace x with something inside it."], "{out:?}");
            assert!(out.made.is_empty() && out.steps.is_empty() && out.touched.is_empty(), "{out:?}");
            assert_eq!(fs::read_to_string(src.join("payload.txt")).unwrap(), "source");
            assert_eq!(fs::read_to_string(holder.join("old.txt")).unwrap(), "target");
            let mut names: Vec<_> = fs::read_dir(&holder).unwrap().flatten().map(|e| e.file_name()).collect();
            names.sort();
            assert_eq!(names, ["old.txt", "x"]);

            let out = transfer(&[src.clone()], &a, copy, &mut |_| Choice::KeepBoth);
            assert!(out.errors.is_empty(), "{out:?}");
            assert_eq!(fs::read_to_string(a.join("x 2/payload.txt")).unwrap(), "source");
            assert_eq!(src.exists(), copy);
            fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    #[cfg(unix)]
    fn replace_never_takes_away_the_source_through_a_link() {
        // F-004 through a symlinked parent: alias -> a, so alias/x/x is a/x/x by another name.
        // Its name doesn't start with a/x, but replacing a/x would still bin the source.
        for copy in [true, false] {
            let d = tmp(if copy { "replace-alias-copy" } else { "replace-alias-move" });
            let (a, holder) = (d.join("a"), d.join("a/x"));
            fs::create_dir_all(holder.join("x")).unwrap();
            fs::write(holder.join("x/payload.txt"), "source").unwrap();
            fs::write(holder.join("old.txt"), "target").unwrap();
            std::os::unix::fs::symlink(&a, d.join("alias")).unwrap();
            let src = d.join("alias/x/x");
            assert!(!src.starts_with(&holder));
            let mut asked = 0;
            let out = transfer(&[src.clone()], &a, copy, &mut |c| {
                asked += 1;
                assert_eq!(c.dest, holder);
                Choice::Replace
            });
            assert_eq!(asked, 1);
            assert_eq!(out.errors, ["Can't replace x with something inside it."], "{out:?}");
            assert!(out.made.is_empty() && out.steps.is_empty() && out.touched.is_empty(), "{out:?}");
            assert_eq!(fs::read_to_string(src.join("payload.txt")).unwrap(), "source");
            assert_eq!(fs::read_to_string(holder.join("old.txt")).unwrap(), "target");
            let mut names: Vec<_> = fs::read_dir(&holder).unwrap().flatten().map(|e| e.file_name()).collect();
            names.sort();
            assert_eq!(names, ["old.txt", "x"]);
            assert!(fs::symlink_metadata(d.join("alias")).unwrap().file_type().is_symlink());
            fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_inside_the_target_is_not_held_by_it() {
        // The link entry itself is what's placed, so replacing the folder it points into is allowed.
        let d = tmp("replace-link-entry");
        fs::create_dir_all(d.join("a/x/inner")).unwrap();
        fs::create_dir_all(d.join("b")).unwrap();
        std::os::unix::fs::symlink(d.join("a/x/inner"), d.join("b/x")).unwrap();
        assert!(!holds(&d.join("a/x"), &d.join("b/x")));
        assert!(holds(&d.join("a/x"), &d.join("a/x/inner")));
        fs::create_dir_all(d.join("c")).unwrap();
        std::os::unix::fs::symlink(d.join("a"), d.join("c/alias")).unwrap();
        assert!(holds(&d.join("a/x"), &d.join("c/alias/x/inner")));
        assert!(!holds(&d.join("a/y"), &d.join("c/alias/x/inner")));
        fs::remove_dir_all(&d).ok();
    }

    #[cfg(unix)] // the folder-identity check in `holds` is Unix-only; Windows stays unfixed
    #[test]
    fn replace_never_takes_away_the_source_spelled_another_case() {
        // F-004 by case alone: on a case-insensitive volume (the Mac default), a/x/X is a/x/x, so
        // placing it into a clashes with a/X, which is a/x and holds the source. No name or
        // resolved parent starts with the other, so only the folders' identities show it.
        for copy in [true, false] {
            let d = tmp(if copy { "replace-case-copy" } else { "replace-case-move" });
            let (a, holder) = (d.join("a"), d.join("a/x"));
            fs::create_dir_all(holder.join("X")).unwrap();
            fs::write(holder.join("X/payload.txt"), "source").unwrap();
            fs::write(holder.join("old.txt"), "target").unwrap();
            if !d.join("A/X").exists() {
                fs::remove_dir_all(&d).ok();
                return; // a case-sensitive volume: a/X is a different, absent folder
            }
            let src = holder.join("X");
            let mut asked = 0;
            let out = transfer(&[src.clone()], &a, copy, &mut |c| {
                asked += 1;
                assert_eq!(c.dest, a.join("X"));
                Choice::Replace
            });
            assert_eq!(asked, 1);
            assert_eq!(out.errors, ["Can't replace X with something inside it."], "{out:?}");
            assert!(out.made.is_empty() && out.steps.is_empty() && out.touched.is_empty(), "{out:?}");
            assert_eq!(fs::read_to_string(src.join("payload.txt")).unwrap(), "source");
            assert_eq!(fs::read_to_string(holder.join("old.txt")).unwrap(), "target");
            fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    #[cfg(unix)]
    fn never_put_inside_itself_by_another_name() {
        // F-007: a/sub reached through a symlink (alias -> a), the link itself, or (on a
        // case-insensitive volume) A/sub is inside a, though no name starts with a. Copying a there
        // copied it into itself level after level until the stack overflowed; moving it there failed
        // only with the system's "Invalid argument". Both are refused, and a is left as it was.
        fn listing(root: &Path) -> Vec<(PathBuf, Option<String>)> {
            let mut all = Vec::new();
            let mut dirs = vec![root.to_path_buf()];
            while let Some(d) = dirs.pop() {
                for e in fs::read_dir(&d).unwrap().flatten() {
                    let rel = e.path().strip_prefix(root).unwrap().to_path_buf();
                    if e.file_type().unwrap().is_dir() {
                        dirs.push(e.path());
                        all.push((rel, None));
                    } else {
                        all.push((rel, Some(fs::read_to_string(e.path()).unwrap())));
                    }
                }
            }
            all.sort();
            all
        }
        for copy in [true, false] {
            let d = tmp(if copy { "inside-alias-copy" } else { "inside-alias-move" });
            let a = d.join("a");
            fs::create_dir_all(a.join("sub")).unwrap();
            fs::write(a.join("payload.txt"), "source").unwrap();
            fs::write(a.join("sub/inner.txt"), "inner").unwrap();
            std::os::unix::fs::symlink(&a, d.join("alias")).unwrap();
            let before = listing(&a);
            let mut dests = vec![d.join("alias/sub"), d.join("alias")];
            if d.join("A/sub").exists() {
                dests.push(d.join("A/sub")); // a case-insensitive volume
            }
            for dest in dests {
                assert!(!dest.starts_with(&a));
                let out = transfer(&[a.clone()], &dest, copy, &mut |c| panic!("no clash expected: {c:?}"));
                assert_eq!(out.errors, ["Can't put a inside itself."], "{dest:?}: {out:?}");
                assert!(out.made.is_empty() && out.steps.is_empty() && out.touched.is_empty(), "{out:?}");
                assert_eq!(listing(&a), before, "{dest:?}");
            }
            // A link to a, placed into a, is the link itself, not a folder inside itself. Moving it
            // moves the link; copying refuses links for its own reason.
            fs::create_dir_all(d.join("links")).unwrap();
            std::os::unix::fs::symlink(&a, d.join("links/la")).unwrap();
            let out = transfer(&[d.join("links/la")], &a.join("sub"), copy, &mut |c| panic!("no clash expected: {c:?}"));
            assert!(!out.errors.iter().any(|e| e.contains("inside itself")), "{out:?}");
            if copy {
                assert!(out.errors.iter().all(|e| e.contains("is a link or special file")) && out.made.is_empty(), "{out:?}");
            } else {
                assert!(out.errors.is_empty(), "{out:?}");
                assert!(fs::symlink_metadata(a.join("sub/la")).unwrap().file_type().is_symlink());
            }
            assert_eq!(fs::read_to_string(a.join("payload.txt")).unwrap(), "source");
            fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    fn move_merge_removes_emptied_source_and_undoes() {
        let d = tmp("move-merge");
        let (from, to) = (d.join("from"), d.join("to"));
        fs::create_dir_all(from.join("album")).unwrap();
        fs::write(from.join("album/one.txt"), "1").unwrap();
        fs::create_dir_all(to.join("album")).unwrap();
        let out = transfer(&[from.join("album")], &to, false, &mut |_| Choice::Merge);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert!(!from.join("album").exists());
        assert_eq!(fs::read_to_string(to.join("album/one.txt")).unwrap(), "1");
        assert!(out.steps.iter().any(|s| matches!(s, Step::RemovedDir(p) if *p == from.join("album"))), "{out:?}");
        let u = undo_kept(&out.steps, None);
        if !cfg!(unix) {
            // Q-009/F-036: the emptied folder is made again (nothing is at its name), but the
            // moved file isn't moved back, and its move stays for a later Undo.
            let moves: Vec<Step> = out.steps.iter().filter(|s| matches!(s, Step::Moved { .. })).cloned().collect();
            assert!(!moves.is_empty());
            assert_eq!(u.errors.len(), moves.len(), "{u:?}");
            assert!(u.errors.iter().all(|e| e.contains("couldn't tell")), "{u:?}");
            assert_eq!(u.left, moves);
            assert_eq!(fs::read_to_string(to.join("album/one.txt")).unwrap(), "1");
            assert!(!from.join("album/one.txt").exists());
            fs::remove_dir_all(&d).ok();
            return;
        }
        assert!(u.errors.is_empty(), "{:?}", u.errors);
        assert_eq!(fs::read_to_string(from.join("album/one.txt")).unwrap(), "1");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn moves_skip_stop_and_undo() {
        let d = tmp("move");
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        for n in ["1.txt", "2.txt", "3.txt"] {
            fs::write(a.join(n), n).unwrap();
        }
        fs::write(b.join("2.txt"), "there").unwrap();
        fs::write(b.join("3.txt"), "there").unwrap();
        let srcs: Vec<PathBuf> = ["1.txt", "2.txt", "3.txt"].iter().map(|n| a.join(n)).collect();
        let mut n = 0;
        let out = transfer(&srcs, &b, false, &mut |_| {
            n += 1;
            if n == 1 { Choice::Skip } else { Choice::Stop }
        });
        assert_eq!((out.skipped, out.stopped), (1, true));
        assert!(b.join("1.txt").exists() && !a.join("1.txt").exists());
        assert!(a.join("2.txt").exists() && a.join("3.txt").exists());
        assert_eq!(fs::read_to_string(b.join("2.txt")).unwrap(), "there");
        // Undo moves 1.txt back.
        let u = undo_kept(&out.steps, None);
        if cfg!(unix) {
            assert!(u.errors.is_empty(), "{:?}", u.errors);
        } else {
            // Q-009/F-036: not where items can't be told apart; it stays where it is, and on Undo.
            refused_everywhere(&u, &out.steps);
            assert!(b.join("1.txt").exists() && !a.join("1.txt").exists());
            fs::rename(b.join("1.txt"), a.join("1.txt")).unwrap();
        }
        assert!(a.join("1.txt").exists() && !b.join("1.txt").exists());
        // Moving to where it is does nothing; into itself is refused.
        let out = transfer(&[a.join("1.txt")], &a, false, &mut |_| Choice::Replace);
        assert!(out.steps.is_empty() && out.errors.is_empty());
        let out = transfer(std::slice::from_ref(&a), &a, false, &mut |_| Choice::Replace);
        assert_eq!(out.errors.len(), 1);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn copy_in_place_makes_a_duplicate() {
        let d = tmp("dup");
        fs::write(d.join("f.txt"), "f").unwrap();
        let out = transfer(&[d.join("f.txt")], &d, true, &mut |_| panic!("no clash expected"));
        assert_eq!(out.made, vec![d.join("f copy.txt")]);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn rename_undo_and_descriptions() {
        let d = tmp("ren");
        fs::write(d.join("b"), "b").unwrap();
        let steps = vec![Step::Moved { from: d.join("a"), to: d.join("b"), id: ident(&d.join("b")) }];
        assert_eq!(describe(&steps), "Rename");
        assert_eq!(describe(&[Step::Moved { from: d.join("a/x"), to: d.join("b/x"), id: None }, Step::Moved { from: d.join("a/y"), to: d.join("b/y"), id: None }]), "Move of 2 items");
        assert_eq!(describe(&[Step::Created(d.join("n"), None)]), "New Item");
        if !cfg!(unix) {
            // Q-009/F-036: where items can't be told apart, the rename isn't undone.
            refused_everywhere(&undo_kept(&steps, None), &steps);
            assert!(d.join("b").exists() && !d.join("a").exists());
            fs::remove_dir_all(&d).ok();
            return;
        }
        let (errs, _, redo) = undo(&steps);
        assert!(errs.is_empty());
        assert!(d.join("a").exists() && !d.join("b").exists());
        // Redo is the undo of the inverse, and gives the original steps back.
        let (errs, _, again) = undo(&redo);
        assert!(errs.is_empty() && d.join("b").exists() && !d.join("a").exists());
        assert_eq!(format!("{again:?}"), format!("{steps:?}"));
        undo(&again);
        // Steps that depend on each other (a rename through a temporary name) redo in order.
        fs::rename(d.join("a"), d.join("c")).unwrap();
        let id = ident(&d.join("c"));
        let chain = vec![Step::Moved { from: d.join("a"), to: d.join("t"), id }, Step::Moved { from: d.join("t"), to: d.join("c"), id }];
        let (errs, _, redo) = undo(&chain);
        assert!(errs.is_empty() && d.join("a").exists(), "{errs:?}");
        let (errs, _, again) = undo(&redo);
        assert!(errs.is_empty() && d.join("c").exists() && !d.join("t").exists(), "{errs:?}");
        assert_eq!(format!("{again:?}"), format!("{chain:?}"));
        fs::rename(d.join("c"), d.join("a")).unwrap();
        // Gone since: says so, and changes nothing.
        let (errs, _, _) = undo(&steps);
        assert_eq!(errs.len(), 1);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn restore_puts_back_and_tidies_the_note() {
        let d = tmp("restore");
        let bin = d.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("f.txt"), "f").unwrap();
        fs::write(bin.join("f.txt.info"), "x").unwrap();
        let r = Receipt { in_bin: bin.join("f.txt"), info: Some(bin.join("f.txt.info")), id: ident(&bin.join("f.txt")) };
        if !cfg!(unix) {
            // Q-009/F-036: where the item in the bin can't be identified, it and its note stay.
            let e = restore(&r, &d.join("back/f.txt")).unwrap_err();
            assert!(e.contains("couldn't tell"), "{e}");
            assert!(bin.join("f.txt").exists() && bin.join("f.txt.info").exists() && !d.join("back/f.txt").exists());
            fs::remove_dir_all(&d).ok();
            return;
        }
        restore(&r, &d.join("back/f.txt")).unwrap();
        assert!(d.join("back/f.txt").exists() && !bin.join("f.txt.info").exists());
        assert!(restore(&r, &d.join("back/f.txt")).is_err());
        fs::remove_dir_all(&d).ok();
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod bin_tests {
    use super::*;

    /// With a real Trash (gio): replacing sends the old file there, and Undo puts it back.
    #[test]
    fn replace_then_undo_restores_from_the_trash() {
        if std::process::Command::new("gio").arg("version").output().is_err() {
            return;
        }
        let d = std::env::temp_dir().join(format!("dirmap-bin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("shot.exr"), "new").unwrap();
        fs::write(b.join("shot.exr"), "old").unwrap();
        let out = transfer(&[a.join("shot.exr")], &b, false, &mut |_| Choice::Replace);
        if !out.errors.is_empty() {
            // No usable Trash here (gio without a session): nothing to check.
            eprintln!("skipped: {:?}", out.errors);
            fs::remove_dir_all(&d).ok();
            return;
        }
        assert_eq!(fs::read_to_string(b.join("shot.exr")).unwrap(), "new");
        assert!(matches!(&out.steps[0], Step::Trashed { receipt: Some(_), .. }), "{:?}", out.steps);
        let (errs, _, _) = undo(&out.steps);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(fs::read_to_string(b.join("shot.exr")).unwrap(), "old");
        assert_eq!(fs::read_to_string(a.join("shot.exr")).unwrap(), "new");
        fs::remove_dir_all(&d).ok();
    }

    /// With a real Trash: Undo of a copy sends the copy there, and Redo puts it back.
    #[test]
    fn copy_undo_and_redo_go_through_the_trash() {
        if std::process::Command::new("gio").arg("version").output().is_err() {
            return;
        }
        let d = std::env::temp_dir().join(format!("dirmap-bin-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(a.join("plates")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("plates/one.exr"), "1").unwrap();
        let out = transfer(&[a.join("plates")], &b, true, &mut |_| Choice::Stop);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        let (errs, _, redo) = undo_since(&out.steps, Some(SystemTime::now()));
        if errs.iter().any(|e| e.contains("Couldn't remove")) {
            eprintln!("skipped: {errs:?}");
            fs::remove_dir_all(&d).ok();
            return;
        }
        assert!(errs.is_empty(), "{errs:?}");
        assert!(!b.join("plates").exists());
        assert!(a.join("plates/one.exr").exists(), "the original stays");
        assert!(matches!(&redo[0], Step::Trashed { receipt: Some(_), .. }), "{redo:?}");
        let (errs, _, _) = undo(&redo);
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(fs::read_to_string(b.join("plates/one.exr")).unwrap(), "1");
        fs::remove_dir_all(&d).ok();
    }
}

#[cfg(test)]
mod changed_tests {
    use super::*;

    /// A copy changed after the copy finished is left alone by Undo, file or folder.
    #[test]
    fn undo_leaves_changed_copies() {
        let d = std::env::temp_dir().join(format!("dirmap-changed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("folder/deep")).unwrap();
        fs::write(d.join("file.txt"), "edited").unwrap();
        fs::write(d.join("folder/deep/new.txt"), "added").unwrap();
        let before = SystemTime::now() - Duration::from_secs(60);
        assert!(changed_since(&d.join("file.txt"), before));
        assert!(changed_since(&d.join("folder"), before));
        assert!(!changed_since(&d.join("folder"), SystemTime::now()));
        let steps = vec![Step::made(&d.join("file.txt")), Step::made(&d.join("folder"))];
        let (errs, _, redo) = undo_since(&steps, Some(before));
        assert_eq!(errs.len(), 2, "{errs:?}");
        // Where items can't be told apart (Q-009, F-036) Undo refuses before it looks at times.
        let why = if cfg!(unix) { "has changed since" } else { "couldn't tell" };
        assert!(errs.iter().all(|e| e.contains(why)), "{errs:?}");
        assert!(redo.is_empty());
        assert!(d.join("file.txt").exists() && d.join("folder/deep/new.txt").exists());
        fs::remove_dir_all(&d).ok();
    }
}

// ---------- links ----------

/// What a new link to `name` is called, the `n`th try (0 first): the plain name when it's free
/// elsewhere (`first_free`), then as each system names them: "report.pdf alias" (macOS), "Link to
/// report.pdf" (Linux), "report.pdf - Shortcut.lnk" (Windows), numbered after that.
pub fn link_name(name: &str, n: usize, first_free: bool) -> String {
    if cfg!(windows) {
        return if n == 0 { format!("{name} - Shortcut.lnk") } else { format!("{name} - Shortcut ({}).lnk", n + 1) };
    }
    match (n, first_free) {
        (0, true) => name.to_string(),
        (k, true) => link_name(name, k - 1, false),
        (0, false) if cfg!(target_os = "macos") => format!("{name} alias"),
        (0, false) => format!("Link to {name}"),
        (k, false) if cfg!(target_os = "macos") => format!("{name} alias {}", k + 1),
        (k, false) => format!("Link to {name} {}", k + 1),
    }
}

/// Make a link to `src` in `dir`: a symbolic link (an alias Finder follows) on macOS and Linux,
/// a shortcut on Windows. Returns where it was made.
pub fn make_link(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    let name = src.file_name().map(|n| n.to_string_lossy().to_string()).ok_or_else(|| format!("{} can't be linked to.", src.display()))?;
    let first_free = src.parent() != Some(dir);
    let at = (0..1000).map(|n| dir.join(link_name(&name, n, first_free))).find(|p| p.symlink_metadata().is_err()).ok_or("There are too many links with that name already.")?;
    write_link(src, &at).map_err(|e| format!("Couldn't make a link to {name}: {}", why(&e)))?;
    Ok(at)
}

#[cfg(unix)]
fn write_link(src: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, at)
}

#[cfg(windows)]
fn write_link(src: &Path, at: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistStream, STGC_DEFAULT, STGM_FAILIFTHERE, STGM_SHARE_EXCLUSIVE, STGM_WRITE};
    use windows::Win32::UI::Shell::{IShellLinkW, SHCreateStreamOnFileEx, ShellLink};
    use windows::core::{Interface, PCWSTR};
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (target, file) = (wide(src), wide(at));
    let dir = src.parent().map(wide);
    // SAFETY: COM calls on this thread with NUL-terminated wide strings that outlive them.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(io::Error::other)?;
        link.SetPath(PCWSTR(target.as_ptr())).map_err(io::Error::other)?;
        if let Some(d) = &dir {
            let _ = link.SetWorkingDirectory(PCWSTR(d.as_ptr()));
        }
        // F-042: the .lnk is written into a file this call creates itself, never over one that
        // appeared at the name after make_link's check (IPersistFile::Save would overwrite it).
        // STGM_FAILIFTHERE with fCreate: the file is made new or the call fails.
        let stream = match SHCreateStreamOnFileEx(PCWSTR(file.as_ptr()), (STGM_WRITE | STGM_SHARE_EXCLUSIVE | STGM_FAILIFTHERE).0, 0x80, true, None) {
            Ok(s) => s,
            Err(e) if at.symlink_metadata().is_ok() => return Err(io::Error::new(io::ErrorKind::AlreadyExists, e)),
            Err(e) => return Err(io::Error::other(e)),
        };
        let saved = link.cast::<IPersistStream>().and_then(|p| p.Save(&stream, true)).and_then(|()| stream.Commit(STGC_DEFAULT));
        drop(stream);
        if let Err(e) = saved {
            // Only the file this call made, which nothing else has had a chance to use: the
            // stream held it exclusively until just now. (An item swapped in between that
            // release and this removal would be removed: the same instant window as elsewhere.)
            let _ = fs::remove_file(at);
            return Err(io::Error::other(e));
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn write_link(_src: &Path, _at: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "links aren't supported here"))
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn links_are_named_as_the_system_does() {
        if cfg!(windows) {
            assert_eq!(link_name("a.txt", 0, true), "a.txt - Shortcut.lnk");
            assert_eq!(link_name("a.txt", 1, true), "a.txt - Shortcut (2).lnk");
        } else if cfg!(target_os = "macos") {
            assert_eq!(link_name("a.txt", 0, true), "a.txt");
            assert_eq!(link_name("a.txt", 1, true), "a.txt alias");
            assert_eq!(link_name("a.txt", 0, false), "a.txt alias");
            assert_eq!(link_name("a.txt", 1, false), "a.txt alias 2");
        } else {
            assert_eq!(link_name("a.txt", 0, true), "a.txt");
            assert_eq!(link_name("a.txt", 1, true), "Link to a.txt");
            assert_eq!(link_name("a.txt", 2, true), "Link to a.txt 2");
        }
    }

    #[cfg(unix)]
    #[test]
    fn makes_a_link_beside_or_elsewhere() {
        let d = std::env::temp_dir().join(format!("fs-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("a.txt"), b"x").unwrap();
        let here = make_link(&d.join("a.txt"), &d).unwrap();
        assert_ne!(here, d.join("a.txt"));
        let there = make_link(&d.join("a.txt"), &d.join("b")).unwrap();
        assert_eq!(there, d.join("b").join("a.txt"));
        assert_eq!(fs::read(&there).unwrap(), b"x");
        let _ = fs::remove_dir_all(&d);
    }

    /// F-042: a Windows shortcut is saved only to a name nothing else holds. Something that
    /// appeared at the chosen `.lnk` name after make_link's free-name check (here, write_link is
    /// called with that name directly) is left as it was, and the save fails with AlreadyExists.
    #[cfg(windows)]
    #[test]
    fn a_shortcut_never_overwrites_what_appeared_at_its_name() {
        let d = std::env::temp_dir().join(format!("fs-lnk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("b")).unwrap();
        fs::write(d.join("a.txt"), b"x").unwrap();
        // Controls: shortcuts are made, beside and elsewhere, at the next free name.
        let here = make_link(&d.join("a.txt"), &d).unwrap();
        assert_eq!(here, d.join("a.txt - Shortcut.lnk"));
        let again = make_link(&d.join("a.txt"), &d).unwrap();
        assert_eq!(again, d.join("a.txt - Shortcut (2).lnk"));
        let there = make_link(&d.join("a.txt"), &d.join("b")).unwrap();
        assert!(fs::read(&there).unwrap().starts_with(&[0x4C, 0, 0, 0]), "a shell link");
        // Someone else's file at the name.
        let taken = d.join("b").join("a.txt - Shortcut (2).lnk");
        fs::write(&taken, b"someone else's file").unwrap();
        let e = write_link(&d.join("a.txt"), &taken).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(&taken).unwrap(), b"someone else's file");
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"x");
        let _ = fs::remove_dir_all(&d);
    }
}

/// `copy_owned`, for the server tests.
#[cfg(test)]
pub(crate) fn copy_owned_for_test(src: &Path, to: &Path, ctl: &Ctl) -> io::Result<()> {
    copy_owned(src, to, ctl).map(|_| ())
}
