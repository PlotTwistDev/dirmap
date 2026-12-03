//! T-0002 Windows native probes for the Recycle Bin (test-only, evidence branch). A child of
//! `actions`, so it reaches `bin::find`. The real bin is never reached from Filescape's test
//! build (I-029: `trash_inner` is `test_bin::take` under cfg(test)), so this probe makes the
//! same SHFileOperationW call as `real_trash` (actions.rs, identical flags) on ONE uniquely named
//! synthetic file in the scratch folder, then puts back only that item and removes only its own
//! `$I` note. Existing bin contents are only listed (names), never opened, moved or removed;
//! the bin is never emptied.
#![allow(clippy::all)]

use super::*;
use crate::transfer::win_probes::{Checks, idstr, note_ev, scratch, sha};

fn sid_bins() -> Vec<PathBuf> {
    fs::read_dir("C:\\$Recycle.Bin").map(|rd| rd.flatten().map(|e| e.path()).filter(|p| fs::read_dir(p).is_ok()).collect()).unwrap_or_default()
}

fn bin_names() -> Vec<String> {
    let mut v: Vec<String> = sid_bins().iter().flat_map(|b| fs::read_dir(b).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()).unwrap_or_default()).collect();
    v.sort();
    v
}

fn real_trash_same_flags(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
    let mut from = wide(path.as_os_str());
    from.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 {
        return Err(format!("SHFileOperationW error {r:#x}"));
    }
    if op.fAnyOperationsAborted != 0 {
        return Err("aborted".into());
    }
    if path.exists() {
        return Err("still there (in use or no permission)".into());
    }
    Ok(())
}

#[test]
fn w20_recycle_bin_native() {
    let d = scratch("w20");
    let mut c = Checks("w20", vec![]);
    let names_before = bin_names();
    note_ev("w20", format!("bin entries before (names only): {}", names_before.len()));
    let stamp = format!("{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let item = d.join(format!("t0002-bin-probe-{stamp}.txt"));
    fs::write(&item, format!("T-0002 synthetic bin probe {stamp}")).unwrap();
    let (sha0, id0) = (sha(&item), idstr(&item));
    let original = std::path::absolute(&item).unwrap();
    let since = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
    // A locked file is refused and stays.
    let locked = d.join("locked.txt");
    fs::write(&locked, b"locked").unwrap();
    {
        use std::os::windows::fs::OpenOptionsExt;
        let _h = fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
        let r = real_trash_same_flags(&locked);
        note_ev("w20", format!("bin a locked file: {r:?}"));
        c.check("binning a locked file fails and leaves it", r.is_err() && locked.exists());
    }
    c.check("bin unchanged after the refused locked file", bin_names() == names_before);
    let r = real_trash_same_flags(&item);
    note_ev("w20", format!("bin the synthetic file: {r:?}"));
    c.check("synthetic file went to the Recycle Bin", r.is_ok() && !item.exists());
    let receipt = bin::find(&original, since);
    note_ev("w20", format!("bin::find receipt: {receipt:?}"));
    let Some(rc) = receipt else {
        c.check("bin::find found the receipt", false);
        // Leave a clear note; nothing in the bin is touched without a receipt we can verify.
        c.finish();
        return;
    };
    c.check("bin::find found it: $R and $I in the user's own bin", rc.in_bin.exists() && rc.info.as_ref().is_some_and(|i| i.exists()));
    let parsed = rc.info.as_ref().and_then(|i| fs::read(i).ok()).and_then(|b| bin::parse_i(&b));
    c.check(format!("$I note names the original ({parsed:?})"), parsed.as_ref().is_some_and(|(_, p)| p.eq_ignore_ascii_case(&original.to_string_lossy())));
    c.check("the $R item is the binned file: same NTFS file id and sha256", idstr(&rc.in_bin) == id0 && sha(&rc.in_bin) == sha0);
    c.check("receipt carries no identity on Windows (Q-009)", rc.id.is_none());
    // Filescape's restore refuses where it can't tell items apart.
    let r = crate::transfer::restore(&rc, &original);
    note_ev("w20", format!("transfer::restore: {r:?}"));
    c.check("restore refuses without identity and leaves the item in the bin", r.is_err() && rc.in_bin.exists() && !item.exists());
    // Put back only our own item (checked by file id first), and remove only its own note.
    if idstr(&rc.in_bin) == id0 {
        fs::rename(&rc.in_bin, &item).unwrap();
        if let Some(i) = &rc.info {
            fs::remove_file(i).unwrap();
        }
    }
    note_ev("w20", format!("bin entries after putting back our item: {}", bin_names().len()));
    c.check("our item back in scratch, same file id and bytes", idstr(&item) == id0 && sha(&item) == sha0);
    c.check("bin listing back to exactly what it was", bin_names() == names_before);
    c.finish();
}
