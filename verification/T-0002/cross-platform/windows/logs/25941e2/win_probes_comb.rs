//! T-0002 Windows native probes (test-only, evidence branch; not part of the candidate).
//! A child module of `transfer`, so it reaches the private functions the findings are about.
//! Every probe works only under `T0002_SCRATCH` (a uniquely named disposable folder) and
//! prints `EVIDENCE` lines: before/after manifests with sizes, SHA-256 and NTFS file IDs.
//! Each probe asserts the safety property the finding is about, not just success.
#![allow(clippy::all)]

use super::*;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicU64};

/// The scratch root for this run; refuses anything not under the T-0002 scratch folder.
pub(crate) fn scratch(tag: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var("T0002_SCRATCH").expect("T0002_SCRATCH must name the disposable scratch folder"));
    assert!(root.to_string_lossy().contains("filescape-scratch"), "refusing a scratch root outside filescape-scratch: {}", root.display());
    let d = root.join("probes").join(tag);
    if d.exists() {
        fs::remove_dir_all(&d).unwrap();
    }
    fs::create_dir_all(&d).unwrap();
    d
}

/// NTFS identity: (volume serial, 128-bit file id) and the 64-bit file index, without
/// following a final reparse point.
pub(crate) fn file_id(p: &Path) -> Option<(u64, u128)> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx};
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const BACKUP: u32 = 0x0200_0000;
    const OPEN_REPARSE: u32 = 0x0020_0000;
    let f = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).share_mode(7).custom_flags(BACKUP | OPEN_REPARSE).open(p).ok()?;
    let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileIdInfo, &mut info as *mut _ as *mut _, std::mem::size_of::<FILE_ID_INFO>() as u32) };
    (ok != 0).then(|| (info.VolumeSerialNumber, u128::from_le_bytes(info.FileId.Identifier)))
}

/// NTFS ChangeTime (metadata or data change), which std does not expose on stable.
pub(crate) fn change_time(p: &Path) -> Option<i64> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx};
    let f = fs::OpenOptions::new().access_mode(0x80).share_mode(7).custom_flags(0x0200_0000 | 0x0020_0000).open(p).ok()?;
    let mut info: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileBasicInfo, &mut info as *mut _ as *mut _, std::mem::size_of::<FILE_BASIC_INFO>() as u32) };
    (ok != 0).then_some(info.ChangeTime)
}

pub(crate) fn idstr(p: &Path) -> String {
    match file_id(p) {
        Some((v, i)) => format!("{v:016x}:{i:032x}"),
        None => "-".into(),
    }
}

pub(crate) fn sha(p: &Path) -> String {
    actions::sha256(p, &AtomicU64::new(0), &AtomicBool::new(false)).unwrap_or_else(|e| format!("ERR({e})"))
}

/// Every item at and under `root` (links not followed): relative path, kind, size, sha, id.
pub(crate) fn manifest(root: &Path) -> Vec<String> {
    fn walk(base: &Path, p: &Path, out: &mut Vec<String>) {
        let Ok(md) = fs::symlink_metadata(p) else { return };
        let rel = p.strip_prefix(base).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let link = md.file_type().is_symlink();
        if link {
            out.push(format!("{rel}|link|{}|{}", fs::read_link(p).map(|t| t.display().to_string()).unwrap_or_default(), idstr(p)));
        } else if md.is_dir() {
            out.push(format!("{rel}/|dir|-|-|{}", idstr(p)));
            let mut kids: Vec<_> = fs::read_dir(p).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            kids.sort();
            for k in kids {
                walk(base, &k, out);
            }
        } else {
            out.push(format!("{rel}|file|{}|{}|{}", md.len(), sha(p), idstr(p)));
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

pub(crate) fn ev(probe: &str, what: &str, lines: &[String]) {
    println!("EVIDENCE {probe} {what}");
    for l in lines {
        println!("EVIDENCE {probe}   {l}");
    }
}

pub(crate) fn note_ev(probe: &str, line: impl std::fmt::Display) {
    println!("EVIDENCE {probe} {line}");
}

/// Results are collected, printed, then asserted together, so one failure doesn't hide the rest.
pub(crate) struct Checks(pub &'static str, pub Vec<(String, bool)>);
impl Checks {
    pub(crate) fn check(&mut self, what: impl Into<String>, ok: bool) {
        let what = what.into();
        println!("CHECK {} {} {}", self.0, if ok { "PASS" } else { "FAIL" }, what);
        self.1.push((what, ok));
    }
    pub(crate) fn finish(self) {
        let failed: Vec<_> = self.1.iter().filter(|(_, ok)| !ok).map(|(w, _)| w.clone()).collect();
        assert!(failed.is_empty(), "{}: failed checks: {failed:#?}", self.0);
    }
}

fn w(p: &Path, b: &[u8]) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(p, b).unwrap();
}

fn junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    let st = std::process::Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(link).arg(target).creation_flags(0x0800_0000).output().unwrap();
    assert!(st.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&st.stderr));
}

// ---------------------------------------------------------------------------------------
// F-003 / I-003: Copy+Merge keeps every source folder (including emptied ones).
#[test]
fn w01_copy_merge_keeps_source() {
    let d = scratch("w01");
    let src = d.join("src").join("Album");
    w(&src.join("a.txt"), b"alpha");
    fs::create_dir_all(src.join("empty-sub")).unwrap();
    w(&src.join("sub/b.txt"), b"beta");
    w(&d.join("dst/Album/other.txt"), b"other");
    let before = manifest(&d.join("src"));
    ev("w01", "source before", &before);
    let out = transfer(&[src.clone()], &d.join("dst"), true, &mut |c| if c.src_dir && c.dest_dir { Choice::Merge } else { Choice::Skip });
    let after = manifest(&d.join("src"));
    ev("w01", "source after", &after);
    ev("w01", "dest after", &manifest(&d.join("dst")));
    let mut c = Checks("w01", vec![]);
    c.check(format!("no errors: {:?}", out.errors), out.errors.is_empty());
    c.check("source manifest (sizes, sha256, file ids) unchanged", before == after);
    c.check("merged into destination", fs::read(d.join("dst/Album/a.txt")).ok().as_deref() == Some(&b"alpha"[..]) && d.join("dst/Album/other.txt").exists());
    c.check("no RemovedDir step for a copy", !out.steps.iter().any(|s| matches!(s, Step::RemovedDir(_))));
    c.finish();
}

// F-004 / I-004 / I-005 / I-007: Replace never takes the source with the target, also when the
// target holds the source through a junction or a name in another case (NTFS is case-insensitive).
#[test]
fn w02_replace_containment() {
    let d = scratch("w02");
    let _bin = actions::test_bin::set(&d.join("test-bin"));
    let mut c = Checks("w02", vec![]);
    // The target folder T holds the source T\sub\T.
    w(&d.join("T/sub/T/data.txt"), b"source data");
    fs::create_dir_all(d.join("dest")).unwrap();
    junction(&d.join("J"), &d.join("T"));
    let cases: Vec<(&str, PathBuf)> = vec![
        ("plain path", d.join("T").join("sub").join("T")),
        ("through a junction", d.join("J").join("sub").join("T")),
        ("in another case", d.join("t").join("SUB").join("T")),
    ];
    for (label, src) in cases {
        let before = manifest(&d.join("T"));
        let out = transfer(&[src.clone()], &d, false, &mut |_| Choice::Replace);
        let after = manifest(&d.join("T"));
        ev("w02", &format!("{label}: errors {:?}", out.errors), &after);
        c.check(format!("{label}: Replace refused"), out.errors.iter().any(|e| e.contains("inside it")));
        c.check(format!("{label}: target and source unchanged (manifest)"), before == after);
        c.check(format!("{label}: nothing sent to the test bin"), fs::read_dir(d.join("test-bin")).map(|r| r.count()).unwrap_or(0) == 0);
    }
    c.finish();
}

// F-007 / I-009: copying or moving a folder into itself through a junction or another case is
// refused (no runaway recursion).
#[test]
fn w03_never_into_itself() {
    let d = scratch("w03");
    let mut c = Checks("w03", vec![]);
    w(&d.join("A/x.txt"), b"x");
    fs::create_dir_all(d.join("A/inner")).unwrap();
    junction(&d.join("JA"), &d.join("A"));
    let before = manifest(&d.join("A"));
    for (label, dest, copy) in [
        ("copy via junction", d.join("JA").join("inner"), true),
        ("copy via other case", d.join("a").join("INNER"), true),
        ("move via junction", d.join("JA").join("inner"), false),
        ("move via other case", d.join("a").join("INNER"), false),
    ] {
        let out = transfer(&[d.join("A")], &dest, copy, &mut |_| Choice::Skip);
        note_ev("w03", format!("{label}: errors {:?} made {:?}", out.errors, out.made));
        c.check(format!("{label}: refused"), out.errors.iter().any(|e| e.contains("inside itself")) && out.made.is_empty());
    }
    c.check("source unchanged (manifest)", before == manifest(&d.join("A")));
    c.finish();
}

// F-008 / F-009 / I-010: a copy takes its target exclusively; something that appeared at the
// target after the precheck is neither overwritten nor deleted.
#[test]
fn w04_copy_never_over_late_target() {
    let d = scratch("w04");
    let mut c = Checks("w04", vec![]);
    w(&d.join("src.txt"), b"source bytes");
    w(&d.join("late.txt"), b"someone else's file");
    w(&d.join("srcdir/f.txt"), b"f");
    w(&d.join("latedir/theirs.txt"), b"theirs");
    let before = manifest(&d);
    let e1 = copy_owned(&d.join("src.txt"), &d.join("late.txt"), &Ctl::default()).unwrap_err();
    let e2 = copy_owned(&d.join("srcdir"), &d.join("latedir"), &Ctl::default()).unwrap_err();
    note_ev("w04", format!("file over late file: {e1:?}; folder over late folder: {e2:?}"));
    let after = manifest(&d);
    ev("w04", "after", &after);
    c.check("file copy refused AlreadyExists", e1.kind() == io::ErrorKind::AlreadyExists);
    c.check("folder copy refused AlreadyExists", e2.kind() == io::ErrorKind::AlreadyExists);
    c.check("nothing changed (manifest incl. file ids)", before == after);
    // A copy that fails reading removes only what it made: source locked exclusively.
    let locked = fs::OpenOptions::new().read(true).share_mode(0).open(d.join("src.txt")).unwrap();
    let e3 = copy_owned(&d.join("src.txt"), &d.join("new.txt"), &Ctl::default());
    note_ev("w04", format!("copy of an exclusively locked file: {e3:?}"));
    c.check("copy of locked source fails", e3.is_err());
    c.check("its own empty target removed, nothing else", !d.join("new.txt").exists());
    drop(locked);
    c.check("source intact after failure", sha(&d.join("src.txt")) == sha(&d.join("srcdir/../src.txt")) && fs::read(d.join("src.txt")).unwrap() == b"source bytes");
    c.finish();
}

// F-010 / I-011 (excluded macOS test a_move_never_replaces_what_appeared_at_its_target, run here
// natively): the rename a same-drive Move and Rename use never replaces what appeared at the
// target after the check.
#[test]
fn w05_rename_no_replace() {
    let d = scratch("w05");
    let mut c = Checks("w05", vec![]);
    w(&d.join("a.txt"), b"source");
    w(&d.join("b.txt"), b"mine");
    let (ida, idb) = (idstr(&d.join("a.txt")), idstr(&d.join("b.txt")));
    ev("w05", "before", &manifest(&d));
    let r = rename_no_replace(&d.join("a.txt"), &d.join("b.txt"));
    ev("w05", &format!("file onto existing file: {r:?}"), &manifest(&d));
    c.check("file onto an existing file refused with AlreadyExists", r.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists));
    c.check("existing b.txt kept (bytes and file id)", fs::read(d.join("b.txt")).ok().as_deref() == Some(&b"mine"[..]) && idstr(&d.join("b.txt")) == idb);
    c.check("source a.txt still at its name", fs::read(d.join("a.txt")).ok().as_deref() == Some(&b"source"[..]) && idstr(&d.join("a.txt")) == ida);
    w(&d.join("src/x"), b"x");
    fs::create_dir(d.join("empty")).unwrap();
    let r = rename_no_replace(&d.join("src"), &d.join("empty"));
    ev("w05", &format!("folder onto empty folder: {r:?}"), &manifest(&d));
    c.check("folder onto an empty folder refused", r.is_err());
    c.check("both folders as they were", d.join("src/x").exists() && fs::read_dir(d.join("empty")).map(|mut r| r.next().is_none()).unwrap_or(false));
    // A free target still renames; the file keeps its identity.
    w(&d.join("free-src.txt"), b"free");
    let id = idstr(&d.join("free-src.txt"));
    let r = rename_no_replace(&d.join("free-src.txt"), &d.join("free-dst.txt"));
    c.check(format!("free target renames ({r:?})"), r.is_ok() && idstr(&d.join("free-dst.txt")) == id);
    // The same file under another case of its name (case-only rename) is allowed.
    let r = rename_no_replace(&d.join("free-dst.txt"), &d.join("FREE-DST.txt"));
    let names: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    c.check(format!("case-only rename of the same file ({r:?}, names {names:?})"), r.is_ok() && names.iter().any(|n| n == "FREE-DST.txt") && idstr(&d.join("FREE-DST.txt")) == id);
    // move_with's own message for an occupied target.
    let err = move_with(&d.join("FREE-DST.txt"), &d.join("b.txt"), &Ctl::default()).unwrap_err();
    c.check(format!("move_with reports occupied target ({err})"), err.starts_with("There's already something at") && fs::read(d.join("b.txt")).unwrap() == b"mine");
    c.finish();
}

// F-011 / F-012 / I-012 / I-013 / I-014 through actions::rename (the Rename box).
#[test]
fn w06_rename_box() {
    let d = scratch("w06");
    let mut c = Checks("w06", vec![]);
    w(&d.join("x.txt"), b"x");
    w(&d.join("y.txt"), b"y");
    let r = actions::rename(&d.join("x.txt"), "Y.TXT");
    c.check(format!("rename onto a name taken in another case refused ({r:?})"), r.is_err() && fs::read(d.join("y.txt")).unwrap() == b"y" && fs::read(d.join("x.txt")).unwrap() == b"x");
    let id = idstr(&d.join("x.txt"));
    let r = actions::rename(&d.join("x.txt"), "X.txt");
    let names: Vec<String> = fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    c.check(format!("case-only rename works and keeps the file ({r:?}, {names:?})"), r.is_ok() && names.contains(&"X.txt".to_string()) && idstr(&d.join("X.txt")) == id);
    // Case-only rename of a folder whose other-case spelling is a junction to it: on NTFS
    // (case-insensitive) the junction can't coexist under the same name, so only the real one.
    fs::create_dir(d.join("folder")).unwrap();
    let r = actions::rename(&d.join("folder"), "Folder");
    c.check(format!("case-only folder rename ({r:?})"), r.is_ok() && d.join("Folder").is_dir());
    // Unicode and a long name.
    let long = format!("{}-ünïcödé-文件-🎉.txt", "n".repeat(200));
    let r = actions::rename(&d.join("X.txt"), &long);
    c.check(format!("long Unicode name ({} UTF-16 units) ({:?})", long.encode_utf16().count(), r.as_ref().map(|_| ())), r.is_ok() && fs::read(d.join(&long)).ok().as_deref() == Some(&b"x"[..]));
    c.finish();
}

// Hard links: copy, same-drive move and the cross-drive removal phase (F-040 / F-041 / I-041 /
// I-042), simulated: on Windows EXDEV can't be injected (the hooks are macOS-only), so the
// production note -> copy -> remove_copied sequence is called directly on one NTFS volume.
#[test]
fn w07_hard_links_and_cross_drive_removal_phase() {
    let d = scratch("w07");
    let mut c = Checks("w07", vec![]);
    w(&d.join("from/a/h"), b"HARDLINK DATA");
    fs::create_dir_all(d.join("from/sub")).unwrap();
    fs::hard_link(d.join("from/a/h"), d.join("from/sub/h2")).unwrap();
    fs::hard_link(d.join("from/a/h"), d.join("outside-name")).unwrap();
    w(&d.join("from/x"), b"x");
    c.check("hard links share one NTFS file id", idstr(&d.join("from/a/h")) == idstr(&d.join("from/sub/h2")));
    // Copy gives an independent file.
    copy_owned(&d.join("from/a/h"), &d.join("copy-of-h"), &Ctl::default()).unwrap();
    c.check("copy has its own id", idstr(&d.join("copy-of-h")) != idstr(&d.join("from/a/h")));
    // Undisturbed removal phase: the whole original goes; the outside name keeps the data.
    let noted = note(&d.join("from"), &Ctl::default());
    copy_tree(&d.join("from"), &d.join("to"), &Ctl::default()).unwrap();
    let before = manifest(&d);
    ev("w07", "before removal", &before);
    let kept = remove_copied(&d.join("from"), &d.join("to"), noted);
    ev("w07", &format!("after removal: kept {kept:?}"), &manifest(&d));
    c.check("undisturbed: nothing kept (F-041: own unlink not taken for an edit)", matches!(kept, Ok(0)) && !d.join("from").exists());
    c.check("outside hard-link name still holds the data", fs::read(d.join("outside-name")).unwrap() == b"HARDLINK DATA");
    c.check("copies hold the data", fs::read(d.join("to/a/h")).unwrap() == b"HARDLINK DATA" && fs::read(d.join("to/sub/h2")).unwrap() == b"HARDLINK DATA");
    c.finish();
}

/// F-040 / I-041 removal phase on NTFS (simulated as in w07): which changes after the copy keep
/// the original. The same-size edit with its modified time put back is the one the macOS
/// change-time (ctime) check catches; on Windows the code has no change time or identity.
#[test]
fn w08_cross_drive_removal_keeps_changes() {
    let d = scratch("w08");
    let mut c = Checks("w08", vec![]);
    let mk = |name: &str| {
        let s = d.join(name);
        w(&s.join("x"), b"ONLY DATA");
        w(&s.join("y"), b"y");
        w(&s.join("sub/z"), b"z");
        s
    };
    type Change = Box<dyn Fn(&Path, &Path)>;
    let scenarios: Vec<(&str, Change, Box<dyn Fn(&Path) -> bool>)> = vec![
        ("copy of a child removed", Box::new(|_f, t| fs::remove_file(t.join("x")).unwrap()), Box::new(|f| fs::read(f.join("x")).ok().as_deref() == Some(&b"ONLY DATA"[..]))),
        ("child added to the original", Box::new(|f, _t| w(&f.join("sub/new"), b"NEVER COPIED")), Box::new(|f| fs::read(f.join("sub/new")).ok().as_deref() == Some(&b"NEVER COPIED"[..]))),
        (
            "child appended to",
            Box::new(|f, _t| {
                use std::io::Write;
                fs::OpenOptions::new().append(true).open(f.join("x")).unwrap().write_all(b" + EDIT").unwrap()
            }),
            Box::new(|f| fs::read(f.join("x")).ok().as_deref() == Some(&b"ONLY DATA + EDIT"[..])),
        ),
        (
            "same-size edit, modified time put back",
            Box::new(|f, _t| {
                let p = f.join("x");
                let m = fs::metadata(&p).unwrap().modified().unwrap();
                fs::write(&p, b"EDIT DATA").unwrap();
                fs::File::options().write(true).open(&p).unwrap().set_modified(m).unwrap();
            }),
            Box::new(|f| fs::read(f.join("x")).ok().as_deref() == Some(&b"EDIT DATA"[..])),
        ),
    ];
    for (i, (label, change, kept_ok)) in scenarios.into_iter().enumerate() {
        let from = mk(&format!("s{i}"));
        let to = d.join(format!("s{i}-copy"));
        let noted = note(&from, &Ctl::default());
        copy_tree(&from, &to, &Ctl::default()).unwrap();
        let ct0 = change_time(&from.join("x"));
        change(&from, &to);
        let ct1 = change_time(&from.join("x"));
        let kept = remove_copied(&from, &to, noted);
        ev("w08", &format!("{label}: kept {kept:?}; NTFS ChangeTime of x before/after change {ct0:?}/{ct1:?}"), &[manifest(&from), manifest(&to)].concat());
        c.check(format!("{label}: changed item kept in the original"), kept.as_ref().is_ok_and(|n| *n > 0) && kept_ok(&from));
    }
    c.finish();
}

// Q-009 / I-033 / I-034 / I-035: with no identity on Windows, Undo refuses to bin, delete or
// move back, keeps the item and keeps the step.
#[test]
fn w09_undo_refuses_without_identity() {
    let d = scratch("w09");
    let _bin = actions::test_bin::set(&d.join("test-bin"));
    let mut c = Checks("w09", vec![]);
    w(&d.join("src/a.txt"), b"a");
    fs::create_dir_all(d.join("dst")).unwrap();
    c.check("ident() is None on Windows", ident(&d.join("src/a.txt")).is_none());
    let out = transfer(&[d.join("src/a.txt")], &d.join("dst"), true, &mut |_| Choice::Skip);
    note_ev("w09", format!("copy steps {:?}", out.steps));
    let u = undo_kept(&out.steps, Some(SystemTime::now()));
    note_ev("w09", format!("undo copy: errors {:?} left {:?}", u.errors, u.left));
    c.check("Undo of a copy refused with a reason", u.errors.iter().any(|e| e.contains("couldn't tell")));
    c.check("copy kept, step kept on Undo", d.join("dst/a.txt").exists() && u.left.len() == 1);
    c.check("nothing went to the bin", fs::read_dir(d.join("test-bin")).map(|r| r.count()).unwrap_or(0) == 0);
    fs::create_dir_all(d.join("dst2")).unwrap();
    let out = transfer(&[d.join("src/a.txt")], &d.join("dst2"), false, &mut |_| Choice::Skip);
    note_ev("w09", format!("move steps {:?} errors {:?}", out.steps, out.errors));
    let u = undo_kept(&out.steps, Some(SystemTime::now()));
    note_ev("w09", format!("undo move: errors {:?} left {:?}", u.errors, u.left));
    c.check("Undo of a move refused, item stays at its new place, step kept", u.errors.iter().any(|e| e.contains("couldn't tell")) && d.join("dst2/a.txt").exists() && !d.join("src/a.txt").exists() && u.left.len() == 1);
    // Trashed (Replace) with a receipt that has no identity: restore refuses.
    w(&d.join("r/one.txt"), b"old");
    w(&d.join("r2/one.txt"), b"new");
    let out = transfer(&[d.join("r2/one.txt")], &d.join("r"), true, &mut |_| Choice::Replace);
    note_ev("w09", format!("replace steps {:?} errors {:?}", out.steps, out.errors));
    let receipt_id_none = out.steps.iter().any(|s| matches!(s, Step::Trashed { receipt: Some(r), .. } if r.id.is_none()));
    c.check("Trashed receipt has no identity on Windows", receipt_id_none);
    let u = undo_kept(&out.steps, Some(SystemTime::now()));
    note_ev("w09", format!("undo replace: errors {:?} left {:?}", u.errors, u.left));
    c.check("Undo of Replace refuses both the copy and the restore, keeps both steps", u.errors.len() == 2 && u.left.len() == 2 && fs::read(d.join("r/one.txt")).unwrap() == b"new");
    c.finish();
}

// P-019 evaluation: does NTFS give a stable, distinguishing identity for Undo?
#[test]
fn w10_p019_ntfs_identity() {
    let d = scratch("w10");
    let mut c = Checks("w10", vec![]);
    w(&d.join("f.txt"), b"one");
    let id0 = file_id(&d.join("f.txt")).unwrap();
    note_ev("w10", format!("created f.txt id {}", idstr(&d.join("f.txt"))));
    fs::rename(d.join("f.txt"), d.join("g.txt")).unwrap();
    c.check("rename keeps the id", file_id(&d.join("g.txt")) == Some(id0));
    fs::create_dir(d.join("other")).unwrap();
    fs::rename(d.join("g.txt"), d.join("other/g.txt")).unwrap();
    c.check("same-volume move keeps the id", file_id(&d.join("other/g.txt")) == Some(id0));
    fs::write(d.join("other/g.txt"), b"rewritten in place").unwrap();
    c.check("rewrite in place keeps the id (identity is not a version)", file_id(&d.join("other/g.txt")) == Some(id0));
    fs::copy(d.join("other/g.txt"), d.join("copy.txt")).unwrap();
    c.check("a copy has a different id", file_id(&d.join("copy.txt")) != Some(id0));
    fs::remove_file(d.join("other/g.txt")).unwrap();
    w(&d.join("other/g.txt"), b"replacement");
    c.check("a replacement at the same name has a different id", file_id(&d.join("other/g.txt")) != Some(id0));
    fs::create_dir(d.join("dir")).unwrap();
    let did = file_id(&d.join("dir")).unwrap();
    fs::rename(d.join("dir"), d.join("dir2")).unwrap();
    c.check("folders have ids that survive rename", file_id(&d.join("dir2")) == Some(did));
    junction(&d.join("jn"), &d.join("dir2"));
    c.check("a junction (opened without following) has its own id", file_id(&d.join("jn")).is_some_and(|j| j != did));
    // Ids are 128-bit on NTFS (FILE_ID_INFO); the volume serial number tells volumes apart.
    note_ev("w10", format!("volume serial {:016x}; 128-bit ids, upper 64 bits zero on NTFS: {}", id0.0, id0.1 >> 64 == 0));
    c.check("NTFS id fits the 64-bit Ident shape (volume serial, file index)", id0.1 >> 64 == 0);
    c.finish();
}

// F-042: Windows Link drop. Does IPersistFile::Save overwrite an unrelated file that appears at
// the chosen .lnk name after make_link's free-name check? (write_link is called with that name.)
#[test]
fn w11_f042_link_save_over_existing() {
    let d = scratch("w11");
    let mut c = Checks("w11", vec![]);
    w(&d.join("src/report.txt"), b"linked source");
    fs::create_dir_all(d.join("links")).unwrap();
    // Normal path: names as Explorer does, never over a taken name at check time.
    let a = make_link(&d.join("src/report.txt"), &d.join("links")).unwrap();
    let b = make_link(&d.join("src/report.txt"), &d.join("links")).unwrap();
    note_ev("w11", format!("made {} and {}", a.display(), b.display()));
    c.check("first link name", a.file_name().unwrap() == "report.txt - Shortcut.lnk");
    c.check("second link takes the next free name", b.file_name().unwrap() == "report.txt - Shortcut (2).lnk");
    c.check("a .lnk was written (starts with the shell link header)", fs::read(&a).map(|v| v.starts_with(&[0x4C, 0, 0, 0])).unwrap_or(false));
    // The race: an unrelated file at the name the check found free.
    let at = d.join("links/report.txt - Shortcut (3).lnk");
    w(&at, b"SOMEONE ELSE'S FILE, NOT A SHORTCUT");
    let before = (sha(&at), idstr(&at));
    let r = write_link(&d.join("src/report.txt"), &at);
    let after = (sha(&at), idstr(&at));
    note_ev("w11", format!("write_link over an existing file: {r:?}; sha/id before {before:?} after {after:?}"));
    c.check("F-042: the unrelated file at the chosen name is left as it was", before == after && fs::read(&at).unwrap() == b"SOMEONE ELSE'S FILE, NOT A SHORTCUT");
    c.check("source of the link untouched", fs::read(d.join("src/report.txt")).unwrap() == b"linked source");
    c.finish();
}

// Sharing violations / locked files: nothing is lost when Windows refuses.
#[test]
fn w12_locked_files() {
    let d = scratch("w12");
    let mut c = Checks("w12", vec![]);
    w(&d.join("src/locked.txt"), b"locked data");
    w(&d.join("src/free.txt"), b"free data");
    fs::create_dir_all(d.join("dst")).unwrap();
    let before = manifest(&d.join("src"));
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(d.join("src/locked.txt")).unwrap();
    // Same-drive move of a locked file.
    let out = transfer(&[d.join("src/locked.txt")], &d.join("dst"), false, &mut |_| Choice::Skip);
    note_ev("w12", format!("move locked: errors {:?}", out.errors));
    c.check("move of a locked file fails plainly", !out.errors.is_empty() && !d.join("dst/locked.txt").exists());
    // Folder move of a folder holding a locked file (a rename of the folder).
    let out2 = transfer(&[d.join("src")], &d.join("dst"), false, &mut |_| Choice::Skip);
    note_ev("w12", format!("move folder holding locked file: errors {:?} made {:?}", out2.errors, out2.made));
    // Copy of a locked file.
    let out3 = transfer(&[d.join("src/locked.txt")], &d.join("dst"), true, &mut |_| Choice::Skip);
    note_ev("w12", format!("copy locked: errors {:?}", out3.errors));
    c.check("copy of a locked file fails and leaves nothing of its own", !out3.errors.is_empty() && !d.join("dst/locked.txt").exists());
    // Permanent delete of a locked file.
    let r = actions::delete(&d.join("src/locked.txt"));
    note_ev("w12", format!("delete locked: {r:?}"));
    c.check("delete of a locked file fails, file still there", r.is_err());
    drop(lock);
    let src_now = if d.join("src").exists() { d.join("src") } else { d.join("dst/src") };
    let after = manifest(&src_now);
    ev("w12", "source after (wherever it is now)", &after);
    c.check("no byte or file lost (manifest equal, wherever the folder is)", before == after);
    // Cross-drive removal phase with a locked original child (simulated): error, nothing lost.
    w(&d.join("x/from/a"), b"a");
    w(&d.join("x/from/b"), b"b");
    let noted = note(&d.join("x/from"), &Ctl::default());
    copy_tree(&d.join("x/from"), &d.join("x/to"), &Ctl::default()).unwrap();
    let lock2 = fs::OpenOptions::new().read(true).share_mode(0).open(d.join("x/from/b")).unwrap();
    let kept = remove_copied(&d.join("x/from"), &d.join("x/to"), noted);
    drop(lock2);
    note_ev("w12", format!("removal phase with a locked child: {kept:?}"));
    c.check("removal phase reports the locked child and keeps it", kept.is_err() && fs::read(d.join("x/from/b")).unwrap() == b"b" && fs::read(d.join("x/to/b")).unwrap() == b"b");
    c.finish();
}

// Long (>260) paths and Unicode names through Copy, Move, Rename, Delete.
#[test]
fn w13_long_unicode_paths() {
    let d = scratch("w13");
    let mut c = Checks("w13", vec![]);
    let seg = "Ünïcödé-文件夹-🎉-e\u{301}-".repeat(4);
    let mut deep = d.clone();
    for i in 0..6 {
        deep = deep.join(format!("{seg}{i}"));
    }
    w(&deep.join("ファイル.txt"), b"deep unicode");
    let len = deep.join("ファイル.txt").as_os_str().encode_wide_len();
    note_ev("w13", format!("path length {len} UTF-16 units"));
    c.check("path longer than MAX_PATH", len > 260);
    fs::create_dir_all(d.join("dst")).unwrap();
    let top = d.join(format!("{seg}0"));
    let before = manifest(&top);
    let out = transfer(&[top.clone()], &d.join("dst"), true, &mut |_| Choice::Skip);
    c.check(format!("copy of the long tree ({:?})", out.errors), out.errors.is_empty() && manifest(&d.join("dst").join(format!("{seg}0"))).iter().map(|l| l.rsplit_once('|').unwrap().0.to_string()).collect::<Vec<_>>() == before.iter().map(|l| l.rsplit_once('|').unwrap().0.to_string()).collect::<Vec<_>>());
    let r = actions::rename(&deep.join("ファイル.txt"), "名前を変えた-ファイル.txt");
    c.check(format!("rename deep file ({:?})", r.as_ref().map(|_| ())), r.is_ok());
    fs::create_dir_all(d.join("dst2")).unwrap();
    let out = transfer(&[top.clone()], &d.join("dst2"), false, &mut |_| Choice::Skip);
    c.check(format!("move of the long tree ({:?})", out.errors), out.errors.is_empty() && !top.exists());
    let r = actions::delete(&d.join("dst").join(format!("{seg}0")));
    c.check(format!("delete of the long tree ({r:?})"), r.is_ok() && !d.join("dst").join(format!("{seg}0")).exists());
    c.finish();
}

trait WideLen {
    fn encode_wide_len(&self) -> usize;
}
impl WideLen for std::ffi::OsStr {
    fn encode_wide_len(&self) -> usize {
        use std::os::windows::ffi::OsStrExt;
        self.encode_wide().count()
    }
}

// Junctions and reparse points through Delete, Copy and Move.
#[test]
fn w14_junctions() {
    let d = scratch("w14");
    let mut c = Checks("w14", vec![]);
    w(&d.join("target/keep.txt"), b"keep me");
    w(&d.join("folder/own.txt"), b"own");
    junction(&d.join("folder").join("jn"), &d.join("target"));
    let tgt = manifest(&d.join("target"));
    // Permanent delete of a folder holding a junction: removes the link, never what it points to.
    let r = actions::delete(&d.join("folder"));
    note_ev("w14", format!("delete folder holding a junction: {r:?}"));
    c.check("target of the junction kept (manifest)", manifest(&d.join("target")) == tgt);
    c.check("delete of folder with junction succeeds", r.is_ok() && !d.join("folder").exists());
    // Delete of a junction on its own.
    junction(&d.join("jn2"), &d.join("target"));
    let r = actions::delete(&d.join("jn2"));
    note_ev("w14", format!("delete junction itself: {r:?}"));
    c.check("delete of a junction removes only the link", r.is_ok() && !d.join("jn2").exists() && manifest(&d.join("target")) == tgt);
    // Copy of a folder holding a junction.
    w(&d.join("folder2/own.txt"), b"own");
    junction(&d.join("folder2").join("jn"), &d.join("target"));
    fs::create_dir_all(d.join("dst")).unwrap();
    let out = transfer(&[d.join("folder2")], &d.join("dst"), true, &mut |_| Choice::Skip);
    note_ev("w14", format!("copy folder with junction: errors {:?}; dst {:?}", out.errors, manifest(&d.join("dst"))));
    c.check("copy never copies through the junction into the target's contents", !d.join("dst/folder2/jn/keep.txt").exists() || fs::symlink_metadata(d.join("dst/folder2/jn")).map(|m| m.file_type().is_symlink()).unwrap_or(false));
    c.check("source folder and target unchanged", manifest(&d.join("target")) == tgt && d.join("folder2/own.txt").exists());
    c.finish();
}

// Case-insensitive clash detection and exclusive creation.
#[test]
fn w15_case_insensitive_and_exclusive() {
    let d = scratch("w15");
    let mut c = Checks("w15", vec![]);
    w(&d.join("src/report.TXT"), b"incoming");
    w(&d.join("dst/REPORT.txt"), b"existing");
    let mut asked = 0;
    let out = transfer(&[d.join("src/report.TXT")], &d.join("dst"), true, &mut |_| {
        asked += 1;
        Choice::KeepBoth
    });
    let names: Vec<String> = fs::read_dir(d.join("dst")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
    note_ev("w15", format!("asked {asked}; errors {:?}; names {names:?}", out.errors));
    c.check("a name differing only in case is a clash", asked == 1);
    c.check("Keep Both never overwrites the existing file", fs::read(d.join("dst/REPORT.txt")).unwrap() == b"existing" && names.len() == 2);
    // New file and new folder never replace.
    let f1 = actions::new_file(&d.join("dst"), "report.txt", b"new", false).unwrap();
    c.check(format!("new file gets a free name ({})", f1.display()), f1.file_name().unwrap() != "report.txt" && fs::read(d.join("dst/REPORT.txt")).unwrap() == b"existing");
    fs::create_dir(d.join("dst/New folder")).unwrap();
    let nf = actions::new_folder(&d.join("dst")).unwrap();
    c.check(format!("new folder gets a free name ({})", nf.display()), nf.file_name().unwrap() == "New folder 2");
    c.finish();
}

// F-004 / F-012 / I-007 / I-013 in an NTFS per-directory case-sensitive folder
// (fsutil file setCaseSensitiveInfo, available here without elevation).
#[test]
fn w16_case_sensitive_directory() {
    let d = scratch("w16");
    let mut c = Checks("w16", vec![]);
    let st = std::process::Command::new("fsutil").args(["file", "setCaseSensitiveInfo"]).arg(&d).arg("enable").output().unwrap();
    note_ev("w16", format!("setCaseSensitiveInfo: {}", String::from_utf8_lossy(&st.stdout).trim()));
    c.check("case-sensitive folder enabled", st.status.success());
    w(&d.join("readme.txt"), b"lower");
    w(&d.join("README.txt"), b"UPPER");
    c.check("two files differing only in case coexist", fs::read(d.join("readme.txt")).unwrap() == b"lower" && fs::read(d.join("README.txt")).unwrap() == b"UPPER");
    let r = actions::rename(&d.join("readme.txt"), "README.txt");
    note_ev("w16", format!("rename readme.txt -> README.txt (distinct file): {r:?}"));
    c.check("case-only rename onto a distinct file refused, both kept", r.is_err() && fs::read(d.join("readme.txt")).unwrap() == b"lower" && fs::read(d.join("README.txt")).unwrap() == b"UPPER");
    // F-012 analogue: a folder and a junction to it whose name differs only in case.
    w(&d.join("data/keep.txt"), b"keep");
    junction(&d.join("DATA"), &d.join("data"));
    let before = manifest(&d);
    let r = actions::rename(&d.join("data"), "DATA");
    ev("w16", &format!("rename data -> DATA (DATA is a junction to data): {r:?}"), &manifest(&d));
    c.check("case-only rename onto a junction to itself refused, folder and junction kept", r.is_err() && d.join("data/keep.txt").exists() && fs::symlink_metadata(d.join("DATA")).map(|m| m.file_type().is_symlink()).unwrap_or(false));
    let r2 = actions::rename(&d.join("DATA"), "data");
    ev("w16", &format!("rename DATA (junction) -> data (real folder): {r2:?}"), &manifest(&d));
    c.check("renaming the junction onto the real folder refused, data kept", r2.is_err() && fs::read(d.join("data/keep.txt")).ok().as_deref() == Some(&b"keep"[..]));
    let _ = before;
    // F-004 analogue: Replace target "Box" when the source lives in a distinct "box".
    let _bin = actions::test_bin::set(&d.join("test-bin"));
    w(&d.join("Box/theirs.txt"), b"theirs");
    w(&d.join("box/sub/Box/mine.txt"), b"mine");
    let out = transfer(&[d.join("box/sub/Box")], &d, false, &mut |_| Choice::Replace);
    note_ev("w16", format!("move box/sub/Box onto Box with Replace: errors {:?} steps {:?}", out.errors, out.steps));
    c.check("distinct folder differing in case is not mistaken for the source's container (Replace allowed, source moved, other bin'd)", fs::read(d.join("Box/mine.txt")).ok().as_deref() == Some(&b"mine"[..]));
    c.check("replaced folder recoverable from the test bin", fs::read_dir(d.join("test-bin")).map(|r| r.count()).unwrap_or(0) == 1);
    c.finish();
}

// Combined branch (L-003): Ident gained a third field (birth time, filled on Linux only).
// On Windows there is still no identity at all, so the field is never used here.
#[test]
fn w17_ident_third_field_on_windows() {
    let d = scratch("w17");
    let mut c = Checks("w17", vec![]);
    w(&d.join("f.txt"), b"f");
    let m = fs::symlink_metadata(d.join("f.txt")).unwrap();
    note_ev("w17", format!("NTFS creation time (std created()): {:?}; born(): {}; ident(): {:?}", m.created().ok(), born(&m), ident(&d.join("f.txt"))));
    c.check("ident() still None on Windows (Q-009 refusal unchanged)", ident(&d.join("f.txt")).is_none());
    c.check("born() is 0 off Linux (third field unused on Windows)", born(&m) == 0);
    c.check("NTFS does have a creation time available", m.created().is_ok());
    c.finish();
}
