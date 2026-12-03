//! T-0002 Windows real cross-volume probes (test-only, evidence only; never committed).
//! A child of `transfer`. Source under T0002_SCRATCH on C:, target under T0002_XVOL on the
//! disposable VHDX (T:). Changes "during" the move use the test-only `after_copy` hook, whose
//! cfg the probe build widens to Windows (test-only; product code unchanged).
#![allow(clippy::all)]

use super::*;
use super::win_probes::{Checks, ev, file_id, idstr, manifest, note_ev, scratch, sha};

fn other(tag: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var("T0002_XVOL").expect("T0002_XVOL: a folder on the disposable VHD"));
    assert!(root.to_string_lossy().contains("t0002-xvol"), "refusing a target outside the t0002-xvol folder");
    let d = root.join(format!("{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn mk(d: &Path, name: &str) -> PathBuf {
    let s = d.join(name);
    fs::create_dir_all(s.join("a")).unwrap();
    fs::create_dir_all(s.join("sub")).unwrap();
    fs::write(s.join("x"), b"ONLY DATA").unwrap();
    fs::write(s.join("sub").join("z"), b"z").unwrap();
    fs::write(s.join("a").join("h"), b"HARDLINK DATA").unwrap();
    fs::hard_link(s.join("a").join("h"), s.join("sub").join("h2")).unwrap();
    s
}

/// The ignored DIRMAP_XVOL test (macOS/Linux only), ported to Windows, plus W-3.
#[test]
fn x01_real_cross_volume_move() {
    let d = scratch("x01");
    let mut c = Checks("x01", vec![]);
    let vol = |p: &Path| file_id(p).map(|(v, _)| v);
    fs::create_dir_all(other("probe-root").parent().unwrap()).unwrap();
    let probe_to = other("probe");
    c.check(format!("source and target on different volumes ({:x?} vs {:x?})", vol(&d), vol(probe_to.parent().unwrap())), vol(&d) != vol(probe_to.parent().unwrap()));
    let r = rename_no_replace(&mk(&d, "probe"), &probe_to);
    note_ev("x01", format!("rename_no_replace across volumes: {r:?}"));
    c.check("a real move across volumes: ERROR_NOT_SAME_DEVICE (17), seen as cross-device", r.as_ref().is_err_and(|e| e.raw_os_error() == Some(17) && actions::is_cross_device(e)));

    // Undisturbed, with hard links: the whole original goes; the copy holds it all.
    let src = mk(&d, "u");
    let to = other("u");
    ev("x01", "u: source before", &manifest(&src));
    let r = move_with(&src, &to, &Ctl::default());
    ev("x01", &format!("u: move_with {r:?}; target after"), &manifest(&to));
    c.check("undisturbed: moved, original gone", r.is_ok() && !src.exists());
    c.check("undisturbed: copies hold the data (both hard-link names)", fs::read(to.join("x")).ok().as_deref() == Some(&b"ONLY DATA"[..]) && fs::read(to.join("sub").join("h2")).ok().as_deref() == Some(&b"HARDLINK DATA"[..]) && fs::read(to.join("a").join("h")).ok().as_deref() == Some(&b"HARDLINK DATA"[..]));
    c.check("Windows: the move records no identity (Q-009)", matches!(r, Ok(None)));

    // A child's copy goes during the move: the original child stays, the rest goes.
    let src = mk(&d, "g");
    let to = other("g");
    {
        let _a = after_copy::set(|_, to| fs::remove_file(to.join("x")).unwrap());
        let r = move_with(&src, &to, &Ctl::default());
        ev("x01", &format!("g: {r:?}; source after"), &manifest(&src));
        c.check("child's copy gone: move reports what was left", r.as_ref().is_err_and(|e| e.contains("left")));
    }
    c.check("child's copy gone: THE ONLY COPY STAYS", fs::read(src.join("x")).ok().as_deref() == Some(&b"ONLY DATA"[..]));
    c.check("child's copy gone: copied children removed", !src.join("sub").exists() && !src.join("a").exists());

    // A child added, and a hard-linked file edited (appended), after the copy.
    let src = mk(&d, "e");
    let to = other("e");
    {
        let _a = after_copy::set(|from, _| {
            use std::io::Write;
            fs::write(from.join("sub").join("new"), b"NEVER COPIED").unwrap();
            fs::OpenOptions::new().append(true).open(from.join("a").join("h")).unwrap().write_all(b" + EDIT").unwrap();
        });
        let r = move_with(&src, &to, &Ctl::default());
        ev("x01", &format!("e: {r:?}; source after"), &manifest(&src));
        c.check("added/edited: move reports what was left", r.as_ref().is_err_and(|e| e.contains("left")));
    }
    c.check("added child kept", fs::read(src.join("sub").join("new")).ok().as_deref() == Some(&b"NEVER COPIED"[..]));
    c.check("edited hard-linked file kept under both names", fs::read(src.join("a").join("h")).ok().as_deref() == Some(&b"HARDLINK DATA + EDIT"[..]) && fs::read(src.join("sub").join("h2")).ok().as_deref() == Some(&b"HARDLINK DATA + EDIT"[..]));
    c.check("unchanged copied children removed", !src.join("x").exists() && !src.join("sub").join("z").exists());

    // W-3: a same-size edit with its modified time put back, after the copy.
    let src = mk(&d, "w3");
    let to = other("w3");
    let before = (sha(&src.join("x")), idstr(&src.join("x")));
    {
        let _a = after_copy::set(|from, _| {
            let p = from.join("x");
            let m = fs::metadata(&p).unwrap().modified().unwrap();
            fs::write(&p, b"EDIT DATA").unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(m).unwrap();
        });
        let r = move_with(&src, &to, &Ctl::default());
        ev("x01", &format!("w3: {r:?}; source after"), &manifest(&src));
        ev("x01", "w3: target after", &manifest(&to));
    }
    note_ev("x01", format!("w3: x before the edit sha/id {before:?}; copy now {:?}", fs::read(to.join("x")).ok().map(|b| String::from_utf8_lossy(&b).into_owned())));
    c.check("W-3: the edited original (EDIT DATA) is kept", fs::read(src.join("x")).ok().as_deref() == Some(&b"EDIT DATA"[..]));

    // A single file edited (rewritten, new size) after the copy: original kept.
    let f = d.join("f.txt");
    fs::write(&f, b"before").unwrap();
    {
        let _a = after_copy::set(|from, _| fs::write(from, b"after!!").unwrap());
        let r = move_with(&f, &other("f.txt"), &Ctl::default());
        note_ev("x01", format!("single file edited: {r:?}"));
    }
    c.check("single file edited after the copy: original kept", fs::read(&f).ok().as_deref() == Some(&b"after!!"[..]));
    c.finish();
}
