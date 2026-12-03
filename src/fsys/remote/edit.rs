//! Editing files that live on a server: a server file opened in an app is fetched into a
//! folder of its own, and every time the app saves it, the copy is sent back (through the same
//! part-file upload as the transfer queue, so the server never holds half a file). If the
//! server's copy changed since it was fetched, the user is asked first.
//!
//! One background thread checks the copies once a second. A save is sent once the file has
//! stayed the same for a second, so an app that writes in several steps is sent once.

use super::*;
use std::sync::OnceLock;

/// A server file being edited here.
#[derive(Clone, Debug)]
pub struct Editing {
    pub remote: PathBuf,
    pub local: PathBuf,
    /// Times a save was sent.
    pub uploads: u32,
    /// The last problem sending it, if the last try failed.
    pub error: Option<String>,
    /// Sending now.
    pub busy: bool,
}

struct Entry {
    info: Editing,
    /// The server's (size, modified) when last fetched or sent: changes to it mean someone
    /// else changed the file. None when not known (a copy kept from an earlier session), so
    /// the next save asks first.
    server: Option<(u64, i64)>,
    /// The copy's (size, modified) when last fetched or sent.
    seen: (u64, Option<SystemTime>),
    /// A change seen on the last check, sent once it's still the same on the next.
    pending: Option<(u64, Option<SystemTime>)>,
}

fn edits() -> &'static Mutex<Vec<Entry>> {
    static E: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(Vec::new()))
}

fn events() -> &'static Mutex<Vec<(String, bool)>> {
    static E: OnceLock<Mutex<Vec<(String, bool)>>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(Vec::new()))
}

/// The connection lane used for sending saves, apart from browsing and the queue's.
const LANE_EDIT: u8 = 200;

fn local_state(p: &Path) -> Option<(u64, Option<SystemTime>)> {
    fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()))
}

/// What to do with a copy of a server file already here from an earlier session, which may
/// hold changes that were never sent (Q-007, Rich 2026-12-02). Never replaced unasked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeepCopy {
    /// Go on editing it; its first save asks before it's sent, since which version of the
    /// server's file it came from isn't known.
    Continue,
    /// Fetch the server's file into a folder of its own and leave the earlier copy as it is.
    Separate,
    /// Replace it with the server's file (its changes are lost): chosen explicitly.
    Replace,
}

/// How `open_copy` gets its local copy.
#[derive(Debug, PartialEq)]
enum Plan {
    /// Nothing is there: fetch it, never over anything that appears meanwhile.
    Fetch(PathBuf),
    /// Use the copy that's there. Which version of the server's file it came from isn't known
    /// (size and modified time can match a different one), so its first save asks.
    Reuse,
    /// Fetch over the copy that's there, as the user chose.
    Replace,
}

/// The server's (size, modified) as a copy fetched from it has them.
fn as_fetched(m: &Meta) -> (u64, Option<SystemTime>) {
    (m.len, m.modified_time())
}

/// What to do for an edit copy at `local` of a server file whose state is `m`, asking `choose`
/// when something is already there that may hold changes. Errors leave everything as it was.
fn plan(local: &Path, m: &Meta, choose: impl FnOnce() -> Answer) -> io::Result<Plan> {
    match fs::symlink_metadata(local) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Plan::Fetch(local.to_path_buf())),
        // Can't tell what's there: not evidence it's gone, so nothing is replaced.
        Err(e) => return Err(e),
        // Looks like an untouched fetch of the server's current file: opening it loses nothing.
        Ok(d) if d.is_file() && (d.len(), d.modified().ok()) == as_fetched(m) && m.modified > 0 => return Ok(Plan::Reuse),
        Ok(_) => {}
    }
    match choose() {
        Answer::Copy(KeepCopy::Continue) => Ok(Plan::Reuse),
        Answer::Copy(KeepCopy::Separate) => separate(local).map(Plan::Fetch),
        Answer::Copy(KeepCopy::Replace) => Ok(Plan::Replace),
        _ => Err(io::Error::new(
            io::ErrorKind::Interrupted,
            format!("not opened; the copy from before was left as it is at {}", local.display()),
        )),
    }
}

/// A free place for a separate copy of `local` (named the same), in a new folder next to its
/// folder: `<folder>-2`, `<folder>-3`, ...
fn separate(local: &Path) -> io::Result<PathBuf> {
    let (Some(dir), Some(name)) = (local.parent(), local.file_name()) else {
        return Err(io::Error::other("no folder for a separate copy"));
    };
    let base = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    for n in 2..1000 {
        let d = dir.with_file_name(format!("{base}-{n}"));
        let p = d.join(name);
        match fs::symlink_metadata(&p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(&d)?;
                return Ok(p);
            }
            Err(e) => return Err(e),
            Ok(_) => {}
        }
    }
    Err(io::Error::other("no free folder for a separate copy"))
}

/// Fetch a server file to edit and start sending its saves back. Returns the local copy to
/// open. A file already being edited isn't fetched again (the copy may hold saved work), and
/// neither is a copy left from an earlier session replaced without asking (Q-007).
pub fn open_copy(path: &Path) -> io::Result<PathBuf> {
    if let Some(e) = edits().lock().unwrap().iter().find(|e| e.info.remote == path) {
        if e.info.local.exists() {
            return Ok(e.info.local.clone());
        }
    }
    let (site, p) = site_path(path)?;
    let m = with(&site, |c| c.stat(&p))?;
    if m.is_dir {
        return Err(io::Error::other("it's a folder"));
    }
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        site.hash(&mut h);
        p.hash(&mut h);
        h.finish()
    };
    let dir = temp_dir().join("edit").join(format!("{key:016x}"));
    fs::create_dir_all(&dir)?;
    let name = local_name(p.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("file"))?.to_string();
    let here = dir.join(&name);
    let shown = name.clone();
    let asked = || ask(Ask::EditCopy { site: site.short(), name: shown, local: here.display().to_string() });
    // The server's state the copy is from: unknown for a copy kept from before, so its first
    // save asks before replacing the server's file.
    let (local, server) = match plan(&here, &m, asked)? {
        Plan::Fetch(to) => {
            download_to(&site, &p, &to, m, &Ctl::default(), false, true)?;
            (to, Some((m.len, m.modified)))
        }
        Plan::Reuse => (here, None),
        Plan::Replace => {
            download_replacing(&site, &p, &here, m, &Ctl::default())?;
            (here, Some((m.len, m.modified)))
        }
    };
    let seen = local_state(&local).unwrap_or((0, None));
    let mut list = edits().lock().unwrap();
    list.retain(|e| e.info.remote != path);
    list.push(Entry {
        info: Editing { remote: path.to_path_buf(), local: local.clone(), uploads: 0, error: None, busy: false },
        server,
        seen,
        pending: None,
    });
    drop(list);
    start_watching();
    Ok(local)
}

/// Files being edited now.
pub fn editing() -> Vec<Editing> {
    edits().lock().unwrap().iter().map(|e| e.info.clone()).collect()
}

/// Stop sending a file's saves (the local copy stays until dirmap's temporary folder is
/// cleared).
pub fn stop(remote: &Path) {
    edits().lock().unwrap().retain(|e| e.info.remote != remote);
}

/// What happened since last asked: (message, is an error).
pub fn take_events() -> Vec<(String, bool)> {
    std::mem::take(&mut *events().lock().unwrap())
}

fn start_watching() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        std::thread::spawn(|| {
            set_lane(LANE_EDIT);
            loop {
                std::thread::sleep(Duration::from_secs(1));
                check();
            }
        });
    });
}

/// One pass: note changed copies, and send those that stayed the same since the last pass.
fn check() {
    let due: Vec<PathBuf> = {
        let mut list = edits().lock().unwrap();
        let mut due = Vec::new();
        for e in list.iter_mut() {
            let Some(now) = local_state(&e.info.local) else { continue };
            if now == e.seen {
                e.pending = None;
            } else if e.pending == Some(now) {
                due.push(e.info.remote.clone());
            } else {
                e.pending = Some(now);
            }
        }
        due
    };
    for remote in due {
        send(&remote);
    }
}

/// Send one copy back, asking first if the server's copy changed meanwhile.
fn send(remote: &Path) {
    let Some((local, server, now)) = edits().lock().unwrap().iter_mut().find(|e| e.info.remote == remote).map(|e| {
        e.info.busy = true;
        (e.info.local.clone(), e.server, e.pending.unwrap_or(e.seen))
    }) else {
        return;
    };
    let name = local.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let r = site_path(remote).and_then(|(site, p)| {
        let sent = gated_send(
            server,
            || with(&site, |c| c.stat(&p)),
            || ask(Ask::Overwrite { site: site.short(), name: name.clone() }),
            || upload_file(&local, &site, &p, &Ctl::default()),
        )?;
        if sent.is_some() {
            note(&site, false, format!("Sent the saved {name} back to {p}"));
        }
        Ok(sent)
    });
    let site_name = split(remote).map(|(s, _)| s.short()).unwrap_or_default();
    let mut list = edits().lock().unwrap();
    let Some(e) = list.iter_mut().find(|e| e.info.remote == remote) else { return };
    e.info.busy = false;
    e.pending = None;
    // Not sent again until the next save, whatever happened.
    e.seen = now;
    let msg = match r {
        Ok(Some(server)) => {
            e.server = Some(server);
            e.info.uploads += 1;
            e.info.error = None;
            (format!("Saved {name} to {site_name}."), false)
        }
        Ok(None) => {
            e.info.error = Some("Not sent: the server's copy was kept".into());
            (format!("{name} wasn't sent to {site_name}: its copy there was kept. Save again to be asked again."), true)
        }
        Err(err) => {
            let d = describe(&err);
            e.info.error = Some(d.clone());
            (format!("Couldn't send {name} to {site_name}: {d}. Save again to try again."), true)
        }
    };
    events().lock().unwrap().push(msg);
}

/// Send a save, given the server's (size, modified) as last seen (`server`, None when not
/// known): asked first (`ask`) unless the server's file is checked (`stat`) and still the one
/// seen. If it can't be checked, nothing is sent; one that's gone is asked about. Returns the
/// server's state after sending, or None when the answer was not to send.
fn gated_send(
    server: Option<(u64, i64)>,
    mut stat: impl FnMut() -> io::Result<Meta>,
    ask: impl FnOnce() -> Answer,
    upload: impl FnOnce() -> io::Result<()>,
) -> io::Result<Option<(u64, i64)>> {
    let same = match stat() {
        Ok(t) => server == Some((t.len, t.modified)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        // Can't tell what the server holds: not sent (D-009).
        Err(e) => return Err(e),
    };
    if !same && !matches!(ask(), Answer::Trust { .. }) {
        return Ok(None);
    }
    upload()?;
    let t = stat()?;
    Ok(Some((t.len, t.modified)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("dirmap-edit-{tag}-{}", std::process::id())).join("0123abcd");
        let _ = fs::remove_dir_all(d.parent().unwrap());
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// The server's file as `Meta`: `len` bytes, modified at `secs`.
    fn server(len: u64, secs: i64) -> Meta {
        Meta { len, modified: secs, ..Default::default() }
    }

    /// A copy fetched from a server file modified at `secs`, as download_to leaves it.
    fn fetched(p: &Path, bytes: &[u8], secs: i64) {
        fs::write(p, bytes).unwrap();
        fs::File::options().write(true).open(p).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(secs as u64)).unwrap();
    }

    #[test]
    fn an_edit_copy_from_before_is_never_replaced_unasked() {
        // Q-007: nothing there is fetched; an untouched fetch of the server's current file is
        // used as it is, unasked; anything else is asked about, and every answer but an explicit
        // Replace leaves it as it was.
        let d = tmp("q007");
        let local = d.join("notes.txt");
        let m = server(5, 1_700_000_000);
        let never = || -> Answer { panic!("asked") };
        assert_eq!(plan(&local, &m, never).unwrap(), Plan::Fetch(local.clone()));
        fetched(&local, b"first", 1_700_000_000);
        assert_eq!(plan(&local, &m, never).unwrap(), Plan::Reuse);
        // Edited since (size and time differ), or the server's file changed since: asked.
        for (bytes, secs, srv) in [(&b"first, edited"[..], 1_700_000_500, m), (b"first", 1_700_000_000, server(5, 1_700_000_900))] {
            fetched(&local, bytes, secs);
            let asked = std::cell::Cell::new(0);
            let ask = |a: Answer| {
                let asked = &asked;
                move || {
                    asked.set(asked.get() + 1);
                    a
                }
            };
            let e = plan(&local, &srv, ask(Answer::Cancel)).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::Interrupted);
            assert!(e.to_string().contains("left as it is"), "{e}");
            assert!(plan(&local, &srv, ask(Answer::Trust { always: false })).is_err());
            assert_eq!(plan(&local, &srv, ask(Answer::Copy(KeepCopy::Continue))).unwrap(), Plan::Reuse);
            assert_eq!(plan(&local, &srv, ask(Answer::Copy(KeepCopy::Replace))).unwrap(), Plan::Replace);
            assert_eq!(asked.get(), 4);
            assert_eq!(fs::read(&local).unwrap(), bytes);
        }
        // Something other than a file (a folder) is asked about too.
        let odd = d.join("odd");
        fs::create_dir(&odd).unwrap();
        assert!(plan(&odd, &m, || Answer::Cancel).is_err());
        assert!(odd.is_dir());
        fs::remove_dir_all(d.parent().unwrap()).ok();
    }

    #[test]
    fn a_separate_edit_copy_goes_in_a_folder_of_its_own() {
        // Q-007: the copy from before stays; the separate one is in <folder>-2, then -3, never
        // over anything.
        let d = tmp("separate");
        let local = d.join("notes.txt");
        fetched(&local, b"mine, unsent", 1_700_000_500);
        let m = server(5, 1_700_000_000);
        let Plan::Fetch(two) = plan(&local, &m, || Answer::Copy(KeepCopy::Separate)).unwrap() else { panic!() };
        assert_eq!(two, d.with_file_name("0123abcd-2").join("notes.txt"));
        assert!(two.parent().unwrap().is_dir() && fs::symlink_metadata(&two).is_err());
        fs::write(&two, b"second").unwrap();
        let Plan::Fetch(three) = plan(&local, &m, || Answer::Copy(KeepCopy::Separate)).unwrap() else { panic!() };
        assert_eq!(three, d.with_file_name("0123abcd-3").join("notes.txt"));
        assert_eq!(fs::read(&local).unwrap(), b"mine, unsent");
        assert_eq!(fs::read(&two).unwrap(), b"second");
        fs::remove_dir_all(d.parent().unwrap()).ok();
    }
    #[test]
    fn a_save_is_sent_unasked_only_over_the_server_file_last_seen() {
        // D-009: a save goes without asking only when the server's file is checked and is the
        // one fetched or last sent. An unknown baseline (a copy kept from before) or a changed
        // or missing file asks; only Replace (Trust) sends; a server that can't be checked gets
        // nothing, asked or not. No UI answers Cancel (`ask`), the same as Don't Send.
        use std::cell::Cell;
        let seen = (5u64, 1_700_000_000i64);
        let now = server(5, 1_700_000_000);
        let after = server(9, 1_700_000_100);
        let err = |k: io::ErrorKind| io::Error::new(k, "x");
        for (baseline, first, answer, asks, sends, out) in [
            // (server last seen, its first stat, the answer, asked, uploaded, result)
            (Some(seen), Ok(now), Answer::Cancel, 0, 1, Ok(Some((9, 1_700_000_100)))),
            (Some(seen), Ok(server(6, 1_700_000_050)), Answer::Cancel, 1, 0, Ok(None)),
            (Some(seen), Ok(server(6, 1_700_000_050)), Answer::Trust { always: false }, 1, 1, Ok(Some((9, 1_700_000_100)))),
            (None, Ok(now), Answer::Cancel, 1, 0, Ok(None)),
            (None, Ok(now), Answer::Copy(KeepCopy::Continue), 1, 0, Ok(None)),
            (None, Ok(now), Answer::Trust { always: false }, 1, 1, Ok(Some((9, 1_700_000_100)))),
            (None, Err(io::ErrorKind::NotFound), Answer::Cancel, 1, 0, Ok(None)),
            (Some(seen), Err(io::ErrorKind::NotFound), Answer::Cancel, 1, 0, Ok(None)),
            (None, Err(io::ErrorKind::NotFound), Answer::Trust { always: false }, 1, 1, Ok(Some((9, 1_700_000_100)))),
            (None, Err(io::ErrorKind::PermissionDenied), Answer::Trust { always: true }, 0, 0, Err(io::ErrorKind::PermissionDenied)),
            (None, Err(io::ErrorKind::TimedOut), Answer::Trust { always: true }, 0, 0, Err(io::ErrorKind::TimedOut)),
            (Some(seen), Err(io::ErrorKind::TimedOut), Answer::Trust { always: true }, 0, 0, Err(io::ErrorKind::TimedOut)),
            (Some(seen), Err(io::ErrorKind::ConnectionReset), Answer::Trust { always: true }, 0, 0, Err(io::ErrorKind::ConnectionReset)),
        ] {
            let (stats, asked, uploads) = (Cell::new(0), Cell::new(0), Cell::new(0));
            let r = gated_send(
                baseline,
                || {
                    stats.set(stats.get() + 1);
                    if stats.get() == 1 {
                        first.clone().map_err(err)
                    } else {
                        Ok(after.clone())
                    }
                },
                || {
                    asked.set(asked.get() + 1);
                    answer.clone()
                },
                || {
                    uploads.set(uploads.get() + 1);
                    Ok(())
                },
            );
            let case = format!("{baseline:?} {first:?} {answer:?}");
            assert_eq!(asked.get(), asks, "asked: {case}");
            assert_eq!(uploads.get(), sends, "uploaded: {case}");
            assert_eq!(r.map_err(|e| e.kind()), out, "{case}");
        }
        // A failed upload is reported, and the server isn't checked again.
        let stats = Cell::new(0);
        let r = gated_send(Some(seen), || {
            stats.set(stats.get() + 1);
            Ok(now.clone())
        }, || panic!("asked"), || Err(err(io::ErrorKind::BrokenPipe)));
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(stats.get(), 1);
    }
}
