# T-0002 Windows re-run at `25941e2` (Windows fixes + Linux fixes)

Claude, 3 Dec 2026, about 10:15-10:45 UTC. Same PC, toolchain, scratch folder and method as in
`results.md` and `../environment-windows.md`: debug build, the local-only no-Vulkan
`Cargo.toml` change (not committed), copied test binary, `--test-threads=1`, and scratch-only
`TEMP`/`TMP`/`USERPROFILE`/`HOME`/`APPDATA`/`LOCALAPPDATA`. Logs are in `logs/25941e2/`.
Nothing here has had a Codex review.

`review/T-0002-linux-on-windows-fixes` at `25941e2` = `7d32d2e` (the Windows fixes) +
`ee09ed2`/`1bf2415` (Linux exclusive rename) + `ea368a3`/`75c1819`/`25941e2` (L-003:
`Ident` gains a third field, the birth time). The merge changes these product-code areas:
`rename_no_replace` (macOS and Linux branch), `Ident`/`born`, Unix `same_entry`, and the
archive and remote identity.

## Results

| Check | Result |
| --- | --- |
| App build (`cargo build`) | **PASS** (`c-build-app-25941e2.log`) |
| Test build (`cargo test --no-run`) | **PASS**, 724 tests listed (`c-build-tests-25941e2.log`, `c-list-25941e2.log`) |
| Full suite at `25941e2` | **691 passed, 2 failed, 31 ignored**, no crashes (`c-suite-25941e2.log`). Failures: `fsys::archive::tests::compressed_files_unpack` (W-4, the same as before the merge) and `actions::tests::deleting_a_junction_removes_only_the_link` (**flaky, not caused by the merge**, see below) |
| Full suite at `4d00126` (25941e2 + a test-only fix) | **692 passed, 1 failed (W-4), 31 ignored** (`c-suite-4d00126.log`). The same counts as the Windows tip `7d32d2e` |
| Not compiled on Windows | 85 test functions at `13d55c5`. The Linux branch opened macOS-only tests to Linux, not to Windows, so the Windows count of compiled tests (724) is unchanged from `7d32d2e` |
| Windows rename | **PASS**. `rename_no_replace` on Windows is still `MoveFileExW(from, to, 0)` (no replace, no copy), and the Linux `renameat2` branch is `cfg(any(macos, linux))` only (checked in the source). Probe w05: a file and an empty folder at the target are refused with 183 AlreadyExists, and both are kept by bytes and file id; a free rename and a case-only rename of the same file still work. Probe w06 (Rename box, case-only rename of a file and a folder) passes |
| `Ident` third field on NTFS | **NOT APPLICABLE on Windows, by design of the merged code**. `born()` returns the creation time only on `target_os = "linux"` and 0 elsewhere. On Windows `id_of` is still `None`, so no `Ident` is ever built and the third field is never used. Probe w17: NTFS does give a creation time (`created()` is available); `born()` is 0; `ident()` is None. A Windows identity (P-019) could use the NTFS creation time, but would not need it: NTFS file ids aren't reused at once the way ext4 inode numbers are (L-003); that is unmeasured here |
| Undo/Redo identity and Recycle Bin restore | **PASS, unchanged**. Probe w09: Undo of Copy, Move and Replace is refused with a reason, the items are kept and the steps stay on Undo. Probe w20: one synthetic file went to the real Recycle Bin; `bin::find` found its `$R`/`$I` and the `$R` item had the same NTFS file id; `restore` refused (no identity); I put the file back myself; the bin had 78 entries before and after. Suite: `undo_refuses_where_items_cannot_be_told_apart` and `restore_puts_back_and_tidies_the_note` pass |
| F-010/F-011 | **PASS** (w05; suite `a_move_never_replaces_what_appeared_at_its_target`) |
| F-042 | **PASS** (w11: the unrelated file at the shortcut's name keeps its SHA-256 and file id; suite `a_shortcut_never_overwrites_what_appeared_at_its_name`) |
| Junction delete (W-2) | **PASS** (w14; suite test passes 15 of 15 runs at `4d00126`) |
| Other probes | w01-w04, w06, w07, w10, w12, w13, w15, w16 pass. w08 (W-3: a same-size edit with its modified time put back is lost in the cross-drive removal phase) **still FAILS**. It is unchanged: the Linux birth-time field doesn't apply on Windows. Probes at `4d00126`: 17 passed, 1 failed (`c-probes-4d00126.log`) |
| Cross-drive Move | **BLOCKED** (unchanged: no D:, no elevated VHD, until Rich decides) |

## The one new failure: a flaky junction test (test-only, not caused by the merge)

`deleting_a_junction_removes_only_the_link`, which I added in `19d7b2d`, makes its junctions with
`cmd /c mklink /J`. The test binary is a GUI-subsystem program with no console of its own, so
cmd gets a new console. That cmd was sometimes ended with exit `0xC000013A`
(STATUS_CONTROL_C_EXIT, console closed) **after** it had made the junction. The diagnostic
build showed `link_exists=true` and stdout "Junction created for ...". The test then failed on
the exit status.

- How often: 5 of 8 runs failed at `7d32d2e` (before the merge) and 4 of 8 at `25941e2`, so the merge did not cause it. My first full-suite runs at `7d32d2e` happened to pass. Logs: `logs/25941e2/junction-flake/`.
- Fix: **`4d00126`** on **`review/T-0002-combined-windows-fixes`** (based on `25941e2`, pushed, not merged). It runs cmd with `CREATE_NO_WINDOW`. Test-only; no product code changes. 15 of 15 runs pass. The probe helper got the same flag (`logs/25941e2/win_probes_comb.rs`, which also adds probe w17).
- For Codex: a one-line test-harness change. Check that it hides nothing: the test still asserts the exit status, that the link is gone after Delete, and that the target's file is kept.

## Merge review notes (Windows side)

- No merge-only failure on Windows: the merged `rename_no_replace`, `Ident(u64, u64, u64)`, `born()` and the widened cfg gates compile and behave on Windows as at `7d32d2e`.
- The `born` field is 0 on macOS too (only Linux fills it). That is a Linux/macOS question, not tested here.
- Re-test still needed: macOS (compile and suite at `25941e2`/`4d00126`) and a Codex review of every fix on all three branches.
