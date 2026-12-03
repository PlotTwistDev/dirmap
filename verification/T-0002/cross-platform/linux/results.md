# T-0002 Linux native test report

Claude, 3 Dec 2026, Ubuntu 24.04.5, kernel 6.18.44, x86_64 (see `../environment-linux.md`).
Candidate **`ee859f8`**. Fixes on **`review/T-0002-linux-fixes`** (based on `ee859f8`, tip
`64916f1`) and the same four commits on top of the Windows fixes on
**`review/T-0002-linux-on-windows-fixes`** (tip `25941e2`). Pushed, not merged, **not
independently reviewed**: each needs Codex review on the Mac. This extends
`../../test-matrix.md` and `../../integration-report.md`; it replaces nothing there.

## 1. Summary

| | Result |
| --- | --- |
| App build at `ee859f8` | **PASS** (`cargo build`, default features) |
| Test build at `ee859f8` | **FAIL**: E0425/E0433 at `transfer.rs:1743-1781` (`logs/build.log`), the same ungated macOS-only test the Windows run found (W-1). Gating it (`logs/b0-gate.patch`, same as `13d55c5`) fixes the build |
| Suite, candidate product code (B0), unprivileged user | **744 passed, 6 failed, 31 ignored**, 0 crashes (`logs/b0-full-user.log`). `13d55c5` and `7d32d2e` give the identical result (`w13-full-user.log`, `win-full-user.log`) |
| Same, as root | 742 passed, 8 failed (`b0-full.log`): the 2 extra are permission tests that can't deny root. Not counted as product results |
| The 6 failures at the candidate | 4 download S1/S2 regressions (F-019, F-020 folder, server copy, server-to-server copy) **really fail on Linux**: section 3, L-002. 2 upload tests fail because ext4 lists a folder in hash order: L-004, test assumption, not product |
| Not compiled on Linux at the candidate | 20 file-op tests behind `cfg(target_os = "macos")`: 11 `transfer` (exclusive rename, P-010, cross-drive Move F-040/F-041), 6 `fsys::remote` download publication, 3 `batchren`. Their hooks were macOS-only, so they could not run at all. **None counted as passed** |
| Suite at the Linux fix tip (FIX `57af79e`) | **769 passed, 2 failed, 32 ignored** (`fix2-full-user.log`). +21 tests now compiled on Linux and +1 new regression, all pass. The 2 failures are L-004 |
| Suite with the Windows fixes and the Linux fixes (COMBO `75c1819`) | **769 passed, 2 failed (L-004), 32 ignored** (`combo-full-user.log`) |
| File-op tests per filesystem (FIX, 138 tests: `transfer:: actions:: fsys:: app::batchren:: undo`) | tmpfs **138/0**; ext4 image, XFS, btrfs **136/2** (L-004 only); exFAT-FUSE **116/22** (section 5) |
| Real cross-filesystem Move (ignored `DIRMAP_XVOL` test, COMBO) | **PASS** from ext4 to ext4 image, XFS, btrfs and tmpfs (`combo-xvol-*.log`) |
| Ignored (31 at the candidate, 32 with the gates) | 25 model/shader/splat/bench/sample, 5 `fsys::remote::live*` (real servers and credentials, forbidden), 1 GUI harness (`review_input_gate`, macOS sandbox). +1 `DIRMAP_XVOL` test, run by hand above. **None of the others run; none counted as passed** |
| S1 on Linux | **F-019 fails at the candidate** (a download replaced a file that appeared at its name). **New L-003: a cross-drive Move deleted its only original** when the copy was swapped for a same-size, same-time file that reused the copy's inode number (ext4). Both fixed on the review branch |
| S2 on Linux | **F-010/F-011 fail at the candidate** (plain `rename` off macOS). Fixed. New L-007 on exFAT-FUSE (F-004 by case, unfixed) |

## 2. New Linux findings

| ID | Sev. | What | Cause | Status |
| --- | --- | --- | --- | --- |
| **L-001** | build | Test target doesn't compile on Linux at `ee859f8` | Same as Windows W-1 | Fixed by the gate (`13d55c5`, or `11397be` here, which instead enables the hooks on Linux) |
| **L-002** | **S1/S2** | `rename_no_replace` is a plain `rename` on Linux, so F-010 (Move), F-011 (Rename), F-019/F-020 (download publication), batch rename and archive extraction publication can replace an item that appeared after the check. F-019 is S1 (an unrelated file at the download's name is overwritten) | `cfg(target_os = "macos")` only; the Linux equivalent `renameat2(RENAME_NOREPLACE)` was not used. All five Linux filesystems here support it | **Fixed** `5094773` (red `11397be`). EINVAL/ENOTSUP/ENOSYS refuse (P-010), as on macOS. `make_dir`'s private-name route (P-012) enabled on Linux too |
| **L-003** | **S1** | A cross-drive Move removed its original after its copy was replaced by another file of the same size and modified time, because the replacement got the same inode number. The original was the only copy | Identity is `(dev, ino)`. ext4 hands out a just-freed inode number at once (`fs-capabilities.txt`); APFS doesn't, so macOS never saw it | **Fixed** `57af79e` (red `bfbaec4`): identity adds the statx birth time (`Metadata::created`) on Linux in `transfer::Ident`, the download/extraction identities and `same_entry`. FS without a birth time (exFAT-FUSE) fall back to `(dev, ino)` |
| **L-004** | test | `a_failed_folder_upload_removes_only_what_it_made` and `a_failed_upload_keeps_a_copied_file_replaced_with_one_of_the_same_size_and_time` fail on ext4, XFS and btrfs, pass on tmpfs (`up-tmpfs.log`) | The tests inject "another client's file" while `a` uploads and a failure at `sub/b`; they assume `a` is read before `sub`. ext4/XFS/btrfs list `sub` first, so the failure comes first and the injection never happens | Test defect, not a product loss. Not fixed: needs a test that doesn't depend on listing order (or a sorted upload order), for Codex/Rich |
| **L-005** | S2 (residual) | exFAT-FUSE: a file edited in place with the same size within the same second after it was copied is removed by a cross-drive Move (`a_folder_moved_across_drives_keeps_children_not_in_its_copy`, "single file changed in place") | exFAT-FUSE keeps whole-second times and no ctime, and has no birth time; F-040's change check reads size and times only | Unfixed. Same class as Windows W-3. Needs content comparison or holding the source open |
| **L-006** | usability | exFAT-FUSE: a case-only rename of the same file is refused ("There's already something called README here") | Same cause as L-007: the two spellings give different inode numbers, so `same_entry` says they differ | Safe refusal, nothing lost |
| **L-007** | **S2** | exFAT-FUSE: F-004 by case. Replace of `a/X` when `a/X` *is* `a/x`, which holds the source, is not recognised; Filescape tries to bin the folder that holds the source. In the test, the test-only bin refused, so nothing moved; with a real Trash the source's folder would go to the Trash (recoverable) | F-004's containment check compares `(dev, ino)`; exFAT-FUSE gives the same folder a different inode number per spelling (`fs-capabilities.txt`) | Unfixed. In-kernel exFAT could not be tested here and may behave differently. Needs a case-folded path comparison or a refusal where identity is unstable |

## 3. Matrix rows (Linux)

Method: **N** = native runtime, real crate code on a real Linux filesystem; **NI** = native,
with the OS condition injected by the test hooks (EXDEV, ENOTSUP, after-copy), which were
macOS-only at the candidate and run on Linux from `11397be`; **ST** = static review.
Platform for every row: Ubuntu 24.04.5, kernel 6.18.44, x86_64. FS = ext4 root unless named.
Logs are under `logs/`.

| Finding | Impl. | Commit | Operation | Test scenario | FS | Expected | Actual | Method | Status | Evidence | Remaining limitations |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| L-001 | gate | ee859f8 | build | `cargo test --no-run` | - | compiles | 5 errors (E0425/E0433) | N | **FAIL** → fixed (test-only) | build.log | |
| F-003 | I-003 | ee859f8 | Copy+Merge | empty and nested empty source folders | ext4, XFS, btrfs, tmpfs, exFAT | source unchanged | as expected | N `copy_merge_keeps_source_folders` | **PASS** | b0-full-user, fix-fs-* | |
| F-004 | I-004/5/7 | ee859f8 | Replace | target folder holds the source; through a symlink | ext4, XFS, btrfs, tmpfs | refused, nothing binned | as expected | N `replace_never_takes_away_the_source{,_through_a_link}` | **PASS** | same | exFAT: no symlinks (BLOCKED) |
| F-004 by case | I-007 | ee859f8 / 57af79e | Replace | `a/X` is `a/x` on a case-insensitive FS | exFAT-FUSE | "Can't replace X with something inside it" | tried to bin `a/X` (the source's folder); stopped only by the test bin | N `..._spelled_another_case` | **FAIL** (L-007) | fix-fs-exfat.log | case-sensitive FS: test returns early, NOT APPLICABLE |
| F-007 | I-009 | ee859f8 | Copy/Move | into itself through a symlink | ext4, XFS, btrfs, tmpfs | refused, no recursion | as expected | N `never_put_inside_itself_by_another_name` | **PASS** | same | exFAT: BLOCKED (no symlinks), so the by-case route is NOT TESTED there |
| F-008/F-009 | I-010 | ee859f8 | Copy | file/folder appears at the target after the check | all five | AlreadyExists, nothing changed | as expected | N `a_copy_leaves_what_appeared_at_its_target_alone` | **PASS** | same | F-008 residual unchanged |
| F-010 | I-011 | ee859f8 | same-drive Move | file and empty folder at the target after the check | ext4 | AlreadyExists, both kept | **replaced** (plain rename) | N `a_move_never_replaces_what_appeared_at_its_target` | **FAIL** (L-002) | red-full-user.log | |
| F-010 | L-002 fix | 5094773 | same | same | ext4, XFS, btrfs, tmpfs, exFAT | same | as expected | N | **PASS** | fix2-full-user, fix-fs-* | |
| F-011 | I-012 | ee859f8 / 5094773 | Rename | through `actions::rename` / `rename_no_replace` on the real drive | all five | never replaces | candidate: plain rename (FAIL); fix: as expected | N `real_drive_renames_exclusively_or_refuses_without_change` | **FAIL → PASS** | red/fix2/fix-fs-* | exFAT: test fails at a case-only rename (L-006, refusal) |
| F-012 | I-013 | ee859f8 | Rename (case only) | `README -> readme` symlink, case-sensitive FS | ext4, XFS, btrfs, tmpfs | never replaces the other entry | as expected | N `rename_never_replaces_a_file_differing_only_in_case` | **PASS** | b0/fix-fs-* | exFAT: refuses a real case-only rename (L-006) |
| P-010 | I-014 | 5094773 | Move/Rename/Undo | ENOTSUP/EINVAL injected | ext4 | refused, nothing changed | as expected | NI (4 tests) | **PASS** | fix2-full-user | No Linux FS here lacks NOREPLACE, so the refusal is NOT TESTED on a real drive |
| F-014 | I-015 | ee859f8 | download | part is a symlink / hard link / swapped | ext4, XFS, btrfs, tmpfs | refused, others kept | as expected | N `part_ownership::` | **PASS** | b0-full-user, fix-fs-* | exFAT: BLOCKED (no links); mock server |
| F-018 | I-016 | ee859f8 | download | unrelated / other-server / swapped-before-retry part | ext4, XFS, btrfs, tmpfs | refused, kept | as expected (xattr labels work on Linux) | N | **PASS** | same | exFAT: no user xattr, so parts can't be labelled; those tests fail at setup (BLOCKED) |
| **F-019** | I-017 | ee859f8 | download, server copy | a file appears at the destination while downloading | ext4 | left alone | **replaced; download reported Ok** | N `a_destination_made_while_downloading_is_left_alone`, `a_server_copy_never_removes_what_appeared_at_its_destination` | **FAIL (S1, L-002)** | b0-full-user.log | |
| F-019 | L-002 fix | 5094773 | same | same | all five | same | as expected | N | **PASS** | fix2, fix-fs-* | mock server |
| F-020 | I-018/I-020 | ee859f8 / 5094773 | download Move | copy replaced on a drive without exclusive rename; failed folder download | ext4 | source kept; only own items removed | candidate: folder test FAIL (made at the name directly), drive tests not compiled; fix: as expected | N + NI | **FAIL/NOT TESTED → PASS** | b0, fix2 | |
| F-025/F-027 | I-023/I-024 | ee859f8 | upload | file appears at the name; stale parts | all five | stranger kept; never continue foreign part | as expected | N `upload_ownership::` (8 tests) | **PASS** | same | mock server |
| F-026/F-028 | I-023/I-024 | ee859f8 | failed folder upload | stranger injected while `a` uploads | tmpfs | stranger kept | as expected | N | **PASS** | up-tmpfs.log | ext4/XFS/btrfs: test never injects (L-004), **NOT TESTED** there |
| F-029/F-030/F-031 | I-027/I-028 | ee859f8 | Extract, copy out of an archive | taken name, appears meanwhile, failed, stopped, denied look | ext4, XFS, btrfs, tmpfs | nothing of others removed | as expected (F-031 needs a non-root user) | N `archive::tests::` | **PASS** | b0-full-user | exFAT: fixtures need symlinks (BLOCKED). RAR mocked |
| F-015/F-017 | I-030/I-025/I-026 | ee859f8 | Undo/Redo | item replaced, chains, cannot look | all five (cannot-look: not root, not exFAT) | identity checked, steps kept | as expected | N `transfer::tests::undo_*` | **PASS** | same | identity hole L-003 (fixed) |
| F-016 | I-025 | ee859f8 / 5094773 | batch Rename rollback | failed rollback, unsupported drive | ext4 | reported, kept for Undo | candidate: tests macOS-only; fix: as expected | NI | **NOT TESTED → PASS** | fix2 | |
| F-035 | I-032 | ee859f8 | Redo/Restore | bin item replaced | all five | not restored | as expected | N (test bin) | **PASS** | same | real Trash: see below |
| F-038/F-039 | I-038/I-039 | ee859f8 | Merge Redo | as macOS | all five | as macOS | as expected | N | **PASS** | same | F-039 mixed-root residual unchanged |
| **F-040/F-041** | I-040..I-042 | ee859f8 | cross-drive Move | copy replaced/removed, source swapped, children, hard links | ext4 | source kept | tests macOS-only (NOT TESTED) | - | **NOT TESTED** | - | |
| F-040 (L-003) | - | 11397be/bfbaec4 | cross-drive Move | copy replaced by a same-size, same-time file reusing its inode | ext4 | source kept | **source deleted; the stranger left as the only "copy"** | NI `..._replaced_by_a_lookalike` | **FAIL (S1)** | fix-lookalike.log | |
| F-040/F-041 | L-003 fix | 57af79e | same, all F-040/F-041 tests | same | ext4, XFS, btrfs, tmpfs | source kept | as expected | NI | **PASS** | fix2, fix-fs-* | exFAT: L-005 (same-second edit), hard-link cases BLOCKED |
| F-040/F-041 | I-040..I-042 + L-002/L-003 | 75c1819 | real cross-FS Move | ext4 → ext4 image, XFS, btrfs, tmpfs; undisturbed with hard links, a child's copy gone, child added + hard-linked file edited | real | only unchanged copied items removed | as expected; `rename` really EXDEV | N `moves_to_a_real_second_volume_...` | **PASS** | combo-xvol-*.log | |
| Q-007 | I-036/I-037 | ee859f8 | Remote Open/Edit | edit copy, never replaced unasked | ext4, XFS, btrfs, tmpfs, exFAT | as macOS | as expected | N `fsys::remote::edit::` | **PASS** | same | mock server |
| F-042 | - | - | Windows shortcut | - | - | - | - | - | **NOT APPLICABLE** | | Linux "Link" makes a symlink (`link_tests` pass) |
| Trash | I-029 | ee859f8 | Move to Trash / restore | real freedesktop Trash | ext4, XFS | item in `Trash/files` + `.trashinfo`; Undo finds it | `gio trash` works with a scratch `XDG_DATA_HOME`, home Trash on the home FS and `.Trash-<uid>` at the top of another FS (probe only) | ST of `actions::real_trash` / `bin::find` + gio probe | **PARTIAL** | this report | Filescape's own call path to the real Trash **NOT TESTED**: tests never use the real bin by design (I-029) and no GUI run was done. `transfer::bin_tests` (2, Linux-only) return early and print "skipped" but report **ok**: they are skips, not passes |
| Permission denied | - | ee859f8 | Undo, extract cleanup | unreadable folder | ext4 | step kept / item counted as left | as expected as `vtest`; meaningless as root | N | **PASS** (non-root) | b0-full-user vs b0-full | |
| Read-only FS | - | - | any | - | - | - | - | - | **NOT TESTED** | | `rename_no_replace` returns EROFS unchanged (ST) |
| Long and Unicode names | I-021/I-022 | ee859f8 | download, copy | `folders_with_long_names_download`, Unicode fixtures | all five | as macOS | as expected | N | **PASS** | same | |
| Interrupted / stopped | - | ee859f8 | Copy, Extract | `pause_and_stop`, stopped extract | ext4, XFS, btrfs, tmpfs | nothing partial left | as expected | N | **PASS** | same | exFAT image too small for `pause_and_stop` (environment). The first 64 MiB ext4 image ran out of space (83 failures, all ENOSPC); rerun on 1 GiB |

## 4. Fix branches

`review/T-0002-linux-fixes` (base `ee859f8`):

1. `11397be` red: Linux test gates (hooks and the 20 macOS-only file-op tests build on Linux).
2. `5094773` fix L-002: `renameat2(RENAME_NOREPLACE)`, P-010 refusal, `make_dir` private name.
3. `bfbaec4` red L-003: `a_move_across_drives_keeps_its_source_if_its_copy_is_replaced_by_a_lookalike`.
4. `57af79e` fix L-003: birth time in identities on Linux.
5. `64916f1` comments only (not re-run).

`review/T-0002-linux-on-windows-fixes` = `7d32d2e` plus the same five, conflicts resolved in
`rename_no_replace` (Windows `MoveFileExW`, macOS/Linux exclusive rename, plain elsewhere) and
the test gates. Tip `25941e2`. Windows was **not** compiled here (`ring` needs MSVC headers),
so the Windows thread should rebuild this combination.

**Regression testing again:** both fixes change shared code (`rename_no_replace` doc/cfg,
`Ident` gains a field, `same_entry`). macOS needs a full suite rerun (identity is unchanged
there, `born` returns 0, but the structure changed). Windows needs a rebuild of the combined
branch.

## 5. exFAT-FUSE: the 22 failures at FIX

- 14 BLOCKED by the filesystem: fixtures need symlinks (ENOSYS) or hard links (EPERM), or
  user xattr for part labels.
- 2 environment: `pause_and_stop` (image too small), `a_denied_look_is_left_not_gone`
  (exFAT-FUSE does not enforce permissions; the test also has a bug: it prints "skipped" and
  then still asserts, so it fails as root anywhere).
- 1 BLOCKED, permissions not enforced: `undo_that_cannot_look_keeps_the_step_and_says_why`.
- 3 L-006 (case-only rename refused): `rename_never_replaces_a_file_differing_only_in_case`,
  `real_drive_renames_exclusively_or_refuses_without_change`,
  `a_drive_that_cant_rename_exclusively_is_refused_not_replaced`.
- 1 L-007: `replace_never_takes_away_the_source_spelled_another_case`.
- 1 L-005: `a_folder_moved_across_drives_keeps_children_not_in_its_copy`.

## 6. Remaining S1 and S2 on Linux

- S1: none open in tested local scope after L-002/L-003 fixes, pending Codex review.
- S2: L-005 (exFAT-FUSE same-second edit), L-007 (exFAT-FUSE case containment); F-008 and
  F-039 residuals unchanged from macOS. In-kernel exFAT/FAT, NTFS (ntfs3) and network
  filesystems (NFS, SMB, sshfs) were not available: NOT TESTED.

## 7. R2-1, R2-2, R2-3 (Linux view)

- **R2-1 (operations safe as described):** not met at the candidate on Linux (L-002, L-003).
  Met for local ext4/XFS/btrfs/tmpfs at FIX/COMBO in the tested scope, pending Codex review.
- **R2-2 (regressions cover it):** the candidate excluded the decisive tests on Linux; at FIX
  they compile and run. L-004 leaves two upload tests order-dependent.
- **R2-3 (source preserved before destination verified):** holds at FIX for local Moves on
  the four case-sensitive filesystems; fails on exFAT-FUSE for same-second in-place edits
  (L-005).

## 8. Recommended integration candidate

`review/T-0002-linux-on-windows-fixes` tip `25941e2` (Windows fixes plus Linux fixes), after
Codex reviews `5094773` and `57af79e`, the Windows thread rebuilds it on Windows, and macOS
reruns the full suite at that commit.

## 9. Rich's own Linux VMs (added 3 Dec, 12:30 UTC)

Run natively by Claude through Remote Control on two VMs Rich set up. Logs stay on the VMs
(paths below); nothing was committed or pushed from them. Same rules: normal user, fresh
HOME/TMPDIR/XDG per run, `--test-threads=1`, scratch folders and disposable images only.

| | Ubuntu VM | Rocky VM |
| --- | --- | --- |
| OS / kernel | Ubuntu 26.04.1 LTS, Linux 7.0.0-44-generic, x86_64, 12 CPU, 11 GiB | Rocky Linux 10.3, Linux 6.12.0-264.16.1.el10_3, x86_64 |
| Root FS | ext4 (`/dev/sda2`, rw,relatime) | XFS (`/` and `/home`, reflink=1, bigtime=1, nrext64=1); `/dev/shm` tmpfs |
| Rust | 1.97 (the project's toolchain). **Stable 1.100.1 fails to build**: `llama-cpp-sys-2` 0.1.161 `build.rs:1568` panics (NotFound) because it derives the target folder from `OUT_DIR`, whose layout changed in cargo 1.100 | 1.100.1 (built) |
| Logs | `/home/rich/Projects/t0002-linux/logs/` | `/home/rich/Projects/dirmap-rocky/` |
| `13d55c5` full suite | 744 / 6 / 31: the same 4 download + 2 upload failures as section 1 | 744 / 6 / 31, same 6 |
| `64916f1` full suite | 769 / 2 / 32 (L-004 only) | 769 / 2 / 32 (L-004 only, 3 reruns) |
| `25941e2` full suite | 769 / 2 / 32 (L-004 only) | 769 / 2 / 32 (L-004 only, 3 reruns) |
| `25941e2` file-op tests on images (udisksctl, no sudo) | ext4 138/0, XFS 136/2, btrfs 136/2 (L-004) | - |
| Real cross-FS Move (`DIRMAP_XVOL`) | **PASS** onto ext4, XFS and btrfs images | - |
| Inode reused at once after unlink+create | root ext4 50/50, ext4 image 50/50, XFS 0/50, btrfs 0/50 | XFS (/home, /tmp) 0/200, tmpfs 0/200 |
| `renameat2(RENAME_NOREPLACE)` | EEXIST on taken, ok on free: all | same: all |
| statx birth time | present on all | present on all |

**L-004 resolved:** listing order is hash order on root ext4, XFS and btrfs (`sub` before `a`)
but was `a, sub` on a freshly made ext4 image. The Rocky run found the cause in
`copy_tree_in` (unsorted `read_dir`) and proposed sorting by name. Recreated as
`56e93fc` on **`review/T-0002-rocky-xfs-upload-order`** (on top of `25941e2`): uploads send a
folder's items in name order. Full suite: **771 passed, 0 failed, 32 ignored** on cloud ext4
(`logs/order-full-user.log`) and on Rocky XFS. Product change, small; needs Codex review.

**Updated recommendation:** `review/T-0002-rocky-xfs-upload-order` tip `56e93fc`
(Windows fixes + Linux fixes + upload order), after Codex review of `5094773`, `57af79e` and
`56e93fc`, a Windows rebuild and a macOS full-suite rerun at that commit.

## 10. Q-015: Linux rerun of 4d00126 and the Mac pair's 679850f (3 Dec, 13:00 UTC)

`679850f` = `4d00126` + `verification/T-0002/patches/mac-4d00126..679850f.patch` applied with
`git am` (tree `012faf3f667f48a1d0a56f4c5c15f36405a82a10` checked on both machines; local
commit ids differ because the committer differs).

| Run | 4d00126 | 679850f (W-3 fix + W-4 tests) |
| --- | --- | --- |
| Cloud, Ubuntu 24.04, ext4, rustc 1.97 (`logs/m4d-full-user.log`, `logs/mac-full-user.log`) | 769 / 2 / 32 | **776 / 2 / 32** (+7 W-3/W-4 tests, all pass) |
| Rocky 10.3 VM, XFS, rustc 1.100.1 (logs on the VM: `/home/rich/Projects/dirmap-rocky/logs/test-4d.log`, `test-mac.log`) | 769 / 2 / 32 | **776 / 2 / 32** |
| Cloud exFAT-FUSE, file-op tests (`logs/mac-fs-exfat.log`) | - | 123 / 22 / 6: the same 22 as section 5; all 5 `w3_*` tests pass |

The 2 failures in every run are L-004 (`upload_ownership::a_failed_folder_upload_removes_only_what_it_made`
and `..._replaced_with_one_of_the_same_size_and_time`): **`4d00126` is built on `25941e2` and
does not contain `56e93fc`** (`git merge-base --is-ancestor 56e93fc 4d00126` is false). With
`56e93fc` they pass (section 9). No other failure, no crash.

**W-3 on Linux:** the byte-for-byte check in `9a59a44`/`c521203` applies only where the system
gives no change time (Windows). exFAT-FUSE on Linux reports a ctime, but it is just the
modified time to the second, so L-005 (a same-size edit within the same second is removed by
a cross-drive Move) is **still open there**: `a_folder_moved_across_drives_keeps_children_not_in_its_copy`
still fails on exFAT-FUSE at `679850f`. Suggest also comparing bytes on Unix when the drive's
times are coarse (or always, for files under some size), for the Mac pair to decide.

**Toolchain note:** Rocky built with rustc 1.100.1 while the Ubuntu VM's 1.100.1 build of
`llama-cpp-sys-2` failed (section 9); not investigated further.
