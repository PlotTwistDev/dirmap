# T-0002 Windows native test report

Claude, 3 Dec 2026, Windows 11 Pro 26H2 x64, NTFS (see `../environment-windows.md`).
Candidate **`ee859f8`**. Fixes on **`review/T-0002-windows-fixes`** (tip `7d32d2e`, pushed,
not merged, **not independently reviewed**: each needs Codex review on the Mac).
This extends `../../test-matrix.md` and `../../integration-report.md`; it replaces nothing there.

## 1. Summary

| | Result |
| --- | --- |
| App build at `ee859f8` | **PASS** with the recorded no-Vulkan-SDK deviation (`Cargo.toml` feature only) |
| Test build at `ee859f8` | **FAIL**: 6 compile errors (E0425/E0433, `transfer.rs:1743-1781`). `ee859f8` inserted its ignored `DIRMAP_XVOL` test between the doc comment + `#[cfg(target_os = "macos")]` and `a_folder_moved_across_drives_keeps_children_not_in_its_copy`, which lost its gate and uses macOS-only `excl_fails`/`after_copy`/`libc::EXDEV`. Linux will hit the same. Fix `13d55c5` (test-only, moves the gate back) |
| Suite, candidate product code (`13d55c5`) | **689 passed, 1 failed, 31 ignored**, 0 crashes (`logs/suite-13d55c5.log`) |
| Suite, fix-branch tip (`7d32d2e`) | **692 passed, 1 failed, 31 ignored**, 0 crashes (+3 new Windows regressions, all pass) |
| The failure | `fsys::archive::tests::compressed_files_unpack` (line 1255): a failed decompression leaves its partial output `bad.txt` on Windows (section 4, W-4) |
| Ignored (31) | Same 31 as macOS: 25 model/shader/splat/bench/sample tests, 5 `fsys::remote::live*` (real servers and credentials), 1 GUI harness (`review_input_gate`, needs the macOS review sandbox). **None run; none counted as passed** |
| Not compiled on Windows | **85** `#[test]` functions (cfg unix/macos/linux, or the `licence-dev` feature): `logs/excluded-on-windows-13d55c5.txt`. File-operation ones: 35 `transfer`, 20 `fsys::remote` (all of `part_ownership`: the download S1 tests), 7 `archive`, 3 `batchren`, 1 `actions`. Native equivalents written for the ones that matter here: section 3 |
| Native probes (17, `logs/probes/`) | Candidate code: 12 pass, 5 fail (2 of the 5 were probe bugs, corrected). Tip: **16 pass, 1 fail** (w08, an unfixed residual) |
| S1 | **F-042 confirmed S1 on Windows** (unrelated file overwritten in place), fixed `14967a7`. Other S1s: section 2 |
| S2 | **F-010/F-011 fail on Windows** (Move/Rename replace a file or empty folder that appeared at the target), fixed `db3b066`. F-003/F-004/F-007/F-008/F-009/F-012/F-015/F-016/F-017/F-035 properties hold on NTFS (section 2) |
| New Windows findings | W-1 test target does not compile (fixed); W-2 Delete of a junction fails (fixed, no loss); W-3 same-size edit with modified time put back is lost by a cross-drive Move (residual, unfixed); W-4 failed Extract/decompress leaves partial output (policy consequence, unfixed) |
| BLOCKED | Real cross-volume Move (no elevation for a VHD; D: not a clear scratch volume); symbolic links (no Developer Mode / privilege); real servers (rules); GUI (no Windows harness) |

## 2. Matrix rows (Windows)

Method: **N** = native runtime, real crate code on real NTFS; **NS** = native, with one phase
called directly because the OS condition can't be injected on Windows (the EXDEV and
after-copy hooks are macOS-only); **ST** = static review only. Platform for every row:
Windows 11 26H2 x64. Commit: candidate product code (`ee859f8`, run as `13d55c5`, whose diff
is test-only) unless a fix commit is named. Evidence paths are under `logs/`.

| Finding | Impl. | Commit | Operation | Test scenario | FS | Expected | Actual | Method | Status | Evidence | Remaining limitations |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| W-1 (new) | fix `13d55c5` | ee859f8 | build | `cargo test --no-run` | NTFS | test target compiles | 6 errors, ungated macOS-only test | N | **FAIL** → fixed (test-only) | build-2-*, build-3-* | Linux needs the same commit |
| F-003 | I-003 | ee859f8 | Copy+Merge | folder with an empty and a filled subfolder merged into an existing folder | NTFS | source unchanged, nothing removed, no RemovedDir | manifest (size, SHA-256, file ids) identical; merged | N (w01) + suite `copy_merge_keeps_source_folders` | **PASS** | probes-13d55c5-prefix.log | none seen |
| F-004 | I-004/I-005/I-007 | ee859f8 | Replace | target folder holds the source: plain path, **through a junction**, **in another case** | NTFS | refused, nothing binned | refused all three; manifests identical; test bin empty | N (w02) + suite `replace_never_takes_away_the_source` | **PASS** | probes-13d55c5-prefix.log | symlink variant BLOCKED (no symlink privilege); `holds` uses canonicalize on Windows (no id) |
| F-004 (case-sensitive dir) | I-007 | ee859f8 | Replace | NTFS case-sensitive folder: `Box` vs distinct `box/sub/Box` | NTFS (CS dir) | distinct folder not mistaken for the container; replace works; old item recoverable | as expected | N (w16) | **PASS** | same | |
| F-007 | I-009 | ee859f8 | Copy / Move | folder into its own subfolder through a junction and in another case | NTFS | refused, no recursion | refused 4/4; source unchanged; no crash | N (w03) | **PASS** | same | symlink variant BLOCKED |
| F-008/F-009 | I-010 | ee859f8 | Copy | file over a file, folder over a folder that appeared after the check; copy of an exclusively locked file | NTFS | AlreadyExists, nothing changed; failed copy removes only its own empty target | AlreadyExists (80/183); manifest incl. file ids identical; own target removed, source intact | N (w04) + suite `a_copy_leaves_what_appeared_at_its_target_alone` | **PASS** | same | F-008 residual (path-based cleanup of `to`) unchanged |
| **F-010/F-011** | I-011/I-012 | ee859f8 | same-drive Move, Rename | `rename_no_replace(a.txt → existing b.txt)`; folder onto an empty folder (the excluded macOS test, run natively) | NTFS | refused, b.txt kept | **b.txt replaced** (its bytes and file id gone, a.txt's id now at b.txt); empty folder replaced | N (w05) + red `c13941e` | **FAIL** | probes-13d55c5-prefix.log, red-c13941e.log | root cause: off macOS `rename_no_replace` was `std::fs::rename` (replacing) |
| F-010/F-011 | **fix `db3b066`** | db3b066 | same as above | same + free target, case-only rename of the same file, long path | NTFS | refused (AlreadyExists); free/case-only renames still work | refused (183) for file and folder; free and case-only renames keep the file id | N (w05) + `a_move_never_replaces_what_appeared_at_its_target` | **PASS** (fix unreviewed) | probes-14967a7.log, suite-14967a7.log | MoveFileExW flags 0; another drive still answers 17; network shares/FAT not run |
| F-011 (Rename box) | I-012/I-014 | ee859f8 | Rename | onto a name taken in another case; case-only file and folder renames; 218-unit Unicode name | NTFS | taken refused; case-only allowed, same file | as expected | N (w06) | **PASS** | probes-13d55c5-prefix.log | |
| F-012 | I-013 | ee859f8 | Rename (case-only) | case-sensitive folder: `readme.txt` → `README.txt` (distinct file); `data` → `DATA` (junction to it) and back | NTFS (CS dir) | refused, both kept | refused ("already something", "Access is denied"); all kept | N (w16) | **PASS** | same | Windows `same_entry` follows links (canonicalize); refusal here came from the OS. Symlink variant BLOCKED |
| F-040/F-041 | I-040/I-041/I-042 | ee859f8 | cross-drive Move, removal phase | hard links inside and outside the folder, undisturbed | NTFS | whole original removed; outside name keeps the data | Ok(0); outside name and copies hold the data; NTFS ids show the links share one file | NS (w07) | **PASS** (simulated) | same | real second volume BLOCKED |
| F-040 | I-041 | ee859f8 | cross-drive Move, removal phase | copy of a child removed; child added; child appended to | NTFS | changed/uncopied item and its folders kept | kept 3/3 | NS (w08) | **PASS** (simulated) | same | |
| **W-3** (F-040 residual) | I-041 | ee859f8, 7d32d2e | cross-drive Move, removal phase | same-size edit of a child, modified time put back (the case macOS catches by ctime) | NTFS | edited original kept | **original removed; copy holds the old bytes: the edit is lost**. NTFS ChangeTime read through a handle was the same before and after in this run | NS (w08) | **FAIL** (known residual, unfixed) | probes-7d32d2e.log | needs identity/version (P-019); a deliberate time reset, but a real loss |
| F-015, Q-009 | I-030/I-033/I-035 | ee859f8 | Undo of Copy, Move, Replace | `ident()` on Windows; undo each | NTFS | refused with reason, item kept, step kept | refused 3/3 with reasons; items kept; steps left on Undo; nothing binned | N (w09) + suite `undo_refuses_where_items_cannot_be_told_apart` etc. | **PASS** | probes-13d55c5-prefix.log | no automatic Undo on Windows (policy); F-037 intermediate names remain |
| F-016/F-017 | I-025/I-026 | ee859f8 | Batch Rename, Undo | suite only (`app::batchren` 4 of 7 run; 3 Unix-gated) | NTFS | as macOS | 4 pass, `app::menus::a_failed_undo_stays_on_undo` passes | N (suite) | **PARTIAL** | suite-13d55c5.log | failed-rollback tests not compiled on Windows |
| F-035 | I-032 | ee859f8 | Trash restore / Redo | Windows receipt identity | NTFS | no identity → restore refused | `Receipt.id` None; restore refused | N (w09, w20) | **PASS** | same | |
| Recycle Bin | I-029, actions.rs `real_trash`/`bin::find` | ee859f8 | Move to Trash and restore | ONE synthetic file binned with the same SHFileOperationW flags; locked file | NTFS | locked: refused, kept; binned: `bin::find` finds `$R`/`$I`; `$R` is the same file; restore refused (no id); bin listing restored | all as expected; `$R` same NTFS id and SHA-256; 78 entries before and after | N (w20; the call replicates `real_trash`, which is cfg(not(test))) | **PASS** | probes-*.log (w20) | Explorer "Put back" not exercised; folder bin, other drives, network shares not run |
| F-042 | none | ee859f8 | Link drop (shortcut) | `write_link` to a name an unrelated file took after the free-name check | NTFS | file left as it was | **overwritten in place** (same file id, new SHA-256): S1 confirmed | N (w11) + red `c13941e` | **FAIL** | probes-13d55c5-prefix.log, red-c13941e.log | |
| F-042 | **fix `14967a7`** | 14967a7 | Link drop | same + beside/elsewhere/next free name | NTFS | AlreadyExists; file kept; normal shortcuts made | `HRESULT 0x80070050`, AlreadyExists; SHA-256 and id unchanged; controls pass | N (w11) + `a_shortcut_never_overwrites_what_appeared_at_its_name` | **PASS** (fix unreviewed) | probes-14967a7.log | Explorer still has to open the made `.lnk` (only header checked); cleanup after a failed save is by path (stated) |
| Locked files | various | ee859f8 | Move, folder Move, Copy, Delete, cross-drive removal | exclusively locked file (share mode 0) | NTFS | plain error, nothing lost | all fail plainly ("used by another process" / "permission"); manifests identical; removal phase reports and keeps the locked child | N (w12, w04, w20) | **PASS** | probes-14967a7.log (w12 corrected) | "you don't have permission" for a folder Move hides the sharing cause (wording) |
| Long / Unicode | — | ee859f8 | Copy, Rename, Move, Delete | 519-unit path, NFD/emoji/CJK names | NTFS | all work, bytes kept | all work | N (w13, w06) | **PASS** | probes-13d55c5-prefix.log | F-023 (part names +13 bytes) is server-side, not run |
| Junctions | — | ee859f8 | Delete | delete a junction; delete a folder holding one | NTFS | link only removed; target kept | target kept, but **delete fails "Access is denied"** (W-2) | N (w14) + red `19d7b2d` | **FAIL** (no loss) | probes-14967a7.log, red-19d7b2d.log | |
| W-2 | **fix `7d32d2e`** | 7d32d2e | Delete | same | NTFS | link only removed | both deleted; target and its file kept | N (w14) + `deleting_a_junction_removes_only_the_link` | **PASS** (fix unreviewed) | probes-7d32d2e.log, suite-7d32d2e.log | |
| Junctions | — | ee859f8 | Copy | folder holding a junction | NTFS | never copies through the link | refused ("a link or special file; not copied"); own partial copy removed; target unchanged | N (w14) | **PASS** (safe refusal) | same | such folders can't be copied or moved across drives at all (usability) |
| Case-insensitive | — | ee859f8 | Copy clash; New file/folder | `report.TXT` into a folder with `REPORT.txt`; Keep Both; new file/folder at taken names | NTFS | clash asked; never overwrites; free names | as expected | N (w15) | **PASS** | probes-13d55c5-prefix.log | |
| Exclusive creation | I-010 | ee859f8 | Copy, New file/folder | `create_new`/`create_dir` at a taken name | NTFS | refused | AlreadyExists | N (w04, w15) | **PASS** | same | |
| **W-4** (F-029/F-030 on Windows) | I-027/I-028 | ee859f8 | Decompress / Extract | broken `.gz` | NTFS | nothing left behind | **`bad.txt` left**: cleanup removes only what it can identify, and Windows gives no identity (F-030 policy) | N (suite `compressed_files_unpack`) | **FAIL** (no loss; leftover) | suite-*.log | needs P-019 identity for `Made`, or a capability-aware test (D-008-style decision). F-029/F-030 regressions are cfg(unix): not run |
| F-014/F-018/F-019/F-020 | I-015..I-018/I-020 | ee859f8 | Download parts and publication | — | — | — | `part_ownership` is cfg(all(test, unix)); no mock server on Windows. Static: Windows refuses every existing part (no label, `create_new`), so F-014/F-018 hold; but `still_ours`/`same_entry` have no identity, so `discard_part` removes the part name by path and folder cleanup keeps unproven items | ST | **NOT TESTED** (native) | — | Windows identity (P-019) for part ownership; publication now uses the fixed rename where it calls `rename_no_replace` |
| F-025..F-028 | I-023/I-024 | ee859f8 | Upload (mock server) | suite `upload_ownership` (9) | mock | as macOS | 9 pass | S (mock) | **PASS** (simulated) | suite-*.log | real servers not run |
| Q-007/D-009 | I-036/I-037 | ee859f8 | Remote Open/Edit save | suite `fsys::remote::edit` (3) | mock | as macOS | 3 pass | S | **PASS** (simulated) | same | real servers not run |
| Q-012 | d0dfe10 | ee859f8 | server-to-server / server Move | `a_move_with_a_server_removes_from_its_original_only_what_was_copied_unchanged` | — | — | cfg(unix): not compiled on Windows | — | **NOT TESTED** | excluded list | |
| Cross-volume Move | I-040..I-042 | — | Move across drives | real second volume | — | — | no elevation for a VHD; D: not a clear scratch volume | — | **BLOCKED** | — | needs an elevated VHD or Rich naming a scratch volume |
| Symlinks | I-005/I-009/I-013 | — | Replace / Copy / Rename via symlink | — | — | — | `mklink` (symlink) refused: no privilege | — | **BLOCKED** | — | needs Developer Mode or elevation (junction variants run above) |
| Cancellation | — | ee859f8 | Copy/Move/Delete stop | suite `pause_and_stop`, `moves_skip_stop_and_undo`, `delete_counts_progress_and_stops` | NTFS | as macOS | pass | N (suite) | **PASS** | suite-*.log | mid-file cancel on a real second volume not run |
| Eject | — | ee859f8 | planning only | suite `eject::` (4) | — | — | pass | N (planning) | **PARTIAL** | same | eject itself not run (no disposable volume) |
| GUI / drops | — | — | Link drop, drag and drop, confirm_trash | — | — | — | no Windows GUI harness (the review harness needs the macOS sandbox) | — | **NOT TESTED** | — | |

## 3. Platform-excluded tests and Windows equivalents

The 85 excluded functions are listed in `logs/excluded-on-windows-13d55c5.txt`. For the
file-operation ones, a Windows equivalent was needed where the protection runs on Windows:

- `a_move_never_replaces_what_appeared_at_its_target` (macOS) → now runs on Windows too (`c13941e`); it found F-010/F-011.
- `replace_never_takes_away_the_source_{through_a_link,spelled_another_case}`, `never_put_inside_itself_by_another_name`, `rename_never_replaces_a_symlink_differing_only_in_case` (Unix) → probes w02, w03, w16 with junctions, other case and case-sensitive folders (symlinks BLOCKED).
- F-040/F-041 cross-drive tests (macOS hooks) → w07/w08 call the production `note`/`copy_tree`/`remove_copied` on NTFS (simulated phase); found W-3.
- Undo identity tests (Unix) → on Windows the refusal path is what runs; w09 plus the suite's `undo_refuses_where_items_cannot_be_told_apart`.
- `part_ownership` (download S1) and archive F-029/F-030 tests (Unix) → **not replaced**: they need Unix identity and a Unix mock server. Windows equivalents depend on P-019; until then those paths are static only (rows above).
- Batch-rename failed-rollback tests (Unix: they inject an unwritable folder by permission bits) → not replaced; NOT TESTED on Windows.

## 4. Failures, root causes, fixes

| Id | Failure | Root cause | Fix (branch `review/T-0002-windows-fixes`) | Regression |
| --- | --- | --- | --- | --- |
| W-1 | Test target doesn't compile (Windows, and Linux) | `ee859f8` put its new ignored test between another test's `#[cfg(target_os = "macos")]` and that test | `13d55c5`: gate and doc comment back on `a_folder_moved_across_drives_keeps_children_not_in_its_copy`. Test-only | the build itself |
| F-010/F-011 on Windows (S2) | Move/Rename replace a file or empty folder that appeared at the target | `rename_no_replace` was `std::fs::rename` off macOS, which replaces on Windows | `db3b066`: Windows calls `MoveFileExW(from, to, 0)` (no replace, no copy), paths in `\\?\` / `\\?\UNC\` form after `std::path::absolute`. Occupied → AlreadyExists (existing messages); another drive → 17 → existing copy path. Case-only renames still work | `a_move_never_replaces_what_appeared_at_its_target` (red `c13941e`) |
| F-042 (S1) | Link drop's `IPersistFile::Save` overwrites an unrelated file at the chosen name | Save opens the name for overwrite | `14967a7`: `IPersistStream::Save` into `SHCreateStreamOnFileEx(..., STGM_WRITE \| STGM_SHARE_EXCLUSIVE \| STGM_FAILIFTHERE, ..., fCreate=TRUE)`, then `Commit`; occupied → AlreadyExists; a failed save removes only its own new file (path-based; instant window stated) | `a_shortcut_never_overwrites_what_appeared_at_its_name` (red `c13941e`) |
| W-2 | Delete of a junction, or a folder holding one, fails "Access is denied" (no loss) | std's `Metadata::is_dir()` is false for a junction, so `delete_local` used `remove_file` | `7d32d2e`: a folder link (reparse point + directory attribute) is removed with `remove_dir` (link only). Unix unchanged | `deleting_a_junction_removes_only_the_link` (red `19d7b2d`) |
| W-3 | Cross-drive Move loses a same-size edit whose modified time was put back (simulated phase) | Windows has no identity or change time in `Noted` | **not fixed**: part of P-019 (identity + a version signal) | probe w08 |
| W-4 | Failed decompress/extract leaves its partial output | I-028/F-030: only identified items are removed; Windows has none | **not fixed**: P-019 identity for `Made`, or a capability-aware test (Rich/Codex choice) | `compressed_files_unpack` |

Candidate change: the fixes alter the product code of `rename_no_replace` (all platforms'
`cfg` structure, Windows body only), `write_link` (Windows only) and `delete_local` (Windows
behaviour only). **Re-test needed:** Windows (done here, unreviewed), macOS (the `rename_no_replace`
cfg split and the regression's gate changed; compile + suite), Linux (W-1 fix, compile + suite).

## 5. P-019 evaluation (Windows native identity)

Measured natively on NTFS with `GetFileInformationByHandleEx(FileIdInfo)` on a handle opened
with `FILE_READ_ATTRIBUTES`, `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`
(probe w10, w07, w20):

- Same file id after rename, same-volume move, rewrite in place and a trip through the Recycle Bin (`$R` keeps the id); a copy and a replacement at the same name get new ids; hard links share one; folders have ids that survive rename; a junction has its own id (not its target's).
- On NTFS the 128-bit id's upper half is zero, so `(volume serial, file index)` fits the existing `Ident(u64, u64)`; ReFS uses all 128 bits, so a Windows `Ident` should hold the full id.
- Identity is not a version: an in-place rewrite keeps the id (as Unix inodes). The Undo/F-040 "changed since" judgement still needs a version signal; the NTFS ChangeTime did not reveal W-3's edit in this run, so it should not be assumed sufficient without more tests.
- Recommendation: P-019 is practical for NTFS/ReFS local volumes. Implement `id_of` for Windows via a handle (std's `file_index`/`volume_serial_number` are unstable), use it in `transfer::ident`, `actions` bin receipts, archive `Made`, and download `still_ours`/`same_entry`, and keep refusing where the id is missing or not stable: FAT/exFAT (no stable ids), network shares unless proven, and any volume where `FileIdInfo` fails. Native tests: rename/move/replace/copy/hard link/junction/Recycle Bin as in w10/w20, plus FAT/exFAT and SMB (not available here). Not implemented here: it changes the Q-009 refusal into identity checks and needs agreement and Codex review first.

## 6. R2 assessment, Windows contribution

- **R2-1** (every operation exercised): Windows now has native runtime coverage for Copy, Merge, Replace, Rename (incl. case-sensitive folders), same-drive Move, Delete, Undo refusal, exclusive creation, locked files, long/Unicode paths, junctions and one real Recycle Bin round trip; simulated cross-drive removal. Not exercised: real second volume, symlinks, GUI/drops, eject, real servers, download parts. Not met on Windows.
- **R2-2** (S1/S2 fixed with regressions, verified): two Windows-specific S1/S2 failures (F-042, F-010/F-011) now have red/green commits; **Codex review outstanding**. W-3 (loss) and W-4 (leftover) are open and listed for Rich.
- **R2-3** (no source/destination loss path unlisted): add W-3 (cross-drive Move on Windows can lose a same-size edit with a reset time) and the Windows download cleanup by path (`discard_part`, static) to the source-loss map.
