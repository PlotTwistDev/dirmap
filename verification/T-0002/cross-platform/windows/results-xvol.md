# T-0002 Windows: real cross-volume Move (disposable VHDX)

Claude, 3 Dec 2026, 11:37-12:05 UTC. Rich approved a disposable VHD on a decision card at
11:37. Logs are in `logs/xvol/`. Nothing here has had a Codex review.

## Disk

- I created `C:\Users\rsean\filescape-scratch\t0002-vhd-20261203T113742Z\t0002-xvol.vhdx`: expandable, 2 GB maximum, NTFS, label `T0002XVOL`, attached as **T:** (a drive letter that wasn't in use). It was done with `diskpart /s` run elevated (Rich accepted the UAC prompt). The scripts are `logs/xvol/diskpart-create.txt` and `diskpart-detach.txt`, and they name only that vdisk. No other disk was touched; D: was not used.
- Detached after the runs (Rich accepted a second UAC prompt). **The VHDX file was kept**, at the path above (100 MB on disk). T:'s contents before detaching are in `x-vhd-contents-before-detach.txt`.
- Source: the C: scratch folder `C:\Users\rsean\filescape-scratch\t0002-20261203T092624Z\probes\x01`. Target: `T:\t0002-xvol`. The probe checks that the two are on different volumes (NTFS volume serials differ).

## Method

The ignored `DIRMAP_XVOL` test is `cfg(macos)` at `ee859f8` and `cfg(macos, linux)` at
`4d00126`, and it uses Unix `dev()`, so it isn't compiled on Windows. I ported it as probe
**x01** (`logs/xvol/win_probes_xvol.rs`), with the same fixture: `x`, `sub/z`, and
`a/h` hard-linked as `sub/h2`. It uses NTFS volume serials, and adds W-3 and a single-file
case. Changes "during" the move use the test-only `after_copy` hook. That hook is not compiled on Windows,
so the probe build widens its two `cfg(all(test, ...))` attributes to include Windows
(`logs/xvol/apply_xvol.py`). This is test-only and uncommitted; no product code changes. The move itself is the
production `move_with`. The OS really answers `ERROR_NOT_SAME_DEVICE` (17), and the move
then copies and runs the real `remove_copied`. No error is injected.

The probe ran at two commits:
- **`4d00126`** (combined branch). The other Windows probes (w01-w20) ran in the same run.
- **`13d55c5`** (= `ee859f8` + the test-only W-1 gate; the candidate's product code). x01 only.

## Results (identical at both commits)

| Scenario | Expected | Actual | Status |
| --- | --- | --- | --- |
| Rename across volumes | cross-device, so the move copies | `rename_no_replace` → os error 17, `is_cross_device` true | **PASS** |
| Undisturbed folder with hard links (F-040/F-041) | moved, original gone, both link names copied | `Ok(None)`, original gone, `x`/`a/h`/`sub/h2` hold the data. No identity recorded (Windows, Q-009) | **PASS** |
| A child's copy removed during the move (F-040) | original child kept, the rest removed, move reports it | "1 item ... was left"; `x` kept with its data; `sub` and `a` removed | **PASS** |
| A child added, and a hard-linked file appended to, during the move (F-040/F-041) | both kept, under both link names | "3 items ... left"; `sub/new` kept; `a/h` and `sub/h2` = "HARDLINK DATA + EDIT"; `x` and `sub/z` removed | **PASS** |
| Single file rewritten (new size) during the move | original kept | "1 item ... left"; original holds the new bytes | **PASS** |
| **W-3**: same-size edit of `x` with its modified time put back, during the move | edited original kept | **`Ok(None)`: the original was removed, and the copy on T: holds the old "ONLY DATA". The edit "EDIT DATA" is lost** | **FAIL** |

The other probes at `4d00126` in the same run: as in `results-25941e2.md` (all pass except w08,
which is W-3 simulated on one volume).

## W-3 on a real second volume

W-3 is now confirmed natively across real volumes, at the candidate and at every fix branch.
It loses data: after the copy, a same-size edit whose modified time is put back isn't seen,
and the edited original is deleted. The copy has the old content. On macOS the change time
(ctime) catches this, and Linux adds the birth time (L-003, which covers a different case).
On Windows `Noted` holds only kind, size and modified time.

**Not fixed.** A fix changes what a cross-drive Move trusts before deleting, so it is a design
decision for Rich and Codex, not a narrow patch. Options:
1. P-019 identity plus an NTFS version signal: `ChangeTime` didn't reveal the edit in probe w08, so it isn't enough on its own. The USN journal is another option.
2. Compare the content of each file against its copy just before removing it. Safe and simple, but it reads every byte again; Windows only, or wherever no change time exists.
3. Hold the source files open with no write sharing from the note until removal. That blocks edits by others for the whole move.

Until one of these is chosen, W-3 stays an open S1-class residual on Windows (deliberate
time reset needed), and the same class as Linux L-005 on exFAT-FUSE.

## Status for the matrix

- Cross-volume Move on Windows: **no longer BLOCKED**. Native runtime, real second NTFS volume: 5 of 6 scenarios PASS. W-3 **FAIL**.
- Re-test needed after any W-3 fix: Windows (this probe), and macOS/Linux if the change is shared code.
