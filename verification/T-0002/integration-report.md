# T-0002 integration report (Claude, turn 74; updated turns 76 and 78)

**Turn 78 update.** The candidate is now **`a406ccc7e86874438c236ffda46015e1d5c387ed`**:
`b7d8584` plus F-041 red `f58f921` and fix `a406ccc` (section 5.2). Corrected after Codex's
turn-77 audit (V-082): a Links row in section 4, the Compress wording, and the candidate
header below, which now gives only current numbers (historical pins are labelled). Codex has
not verified anything first published in turn 78.

**Turn 76 update.** The candidate is now **`b7d8584d7163ee27a0477ceb8f7eafaddc43728e`**: turn 74's
`704c89f` plus F-040 follow-up red `e6c1a38` and fix `b7d8584` (section 5.1). Corrected after
Codex's turn-75 audit (V-079, V-080): ignored-test arithmetic, the all-target compile claim,
the missing operation rows in section 4 and the source-loss map in section 6. Turn-74 text
that still describes `704c89f` says so. Codex has not verified anything first published in turn 76.

This is the consolidated report Rich asked for in `20261203T063543Z-human-fc46`. It covers
the ten S1 dossier, every finding's disposition, the operation coverage matrix, the
source-loss map for R2-3, the pinned suite run and what blocks each completion criterion.

It is the implementer's account. Turn 80 update: Codex has since verified I-040 (V-079, partly), I-041
(V-081, preservation) and I-042 (V-083, G-086), and audited the turn-78 logs (V-085, partly);
see `codex-turn79-review.md`. Where an older sentence below disagrees, the tables in this turn-80
revision win. Nothing has been merged,
pushed or released.

## 1. Integration candidate

| | |
| --- | --- |
| Repository | `projects/filescape/repos/dirmap-claude-T-0002`, branch `agent/claude/T-0002` |
| Candidate | **`a406ccc7e86874438c236ffda46015e1d5c387ed`** (clean; historical: turn 74 `704c89f`, turn 76 `b7d8584`) |
| Base | upstream `main` `e6d5435e01c503e7cf02f737162178aaa39e7548` (local `origin/main` is the same; not fetched this turn) |
| Size | 64 commits on top of main; 15 files, +5,364 / −242 lines (`git rev-list --count e6d5435..a406ccc`, `git diff --shortstat e6d5435 a406ccc`). Historical: `b7d8584` was 62 commits, +5,261 / −242 |
| Machine | Richards-Mac-mini.local, macOS 27.2.1 arm64 |
| Runner | Current: `claude-turn78/run.sh` (the turn-74 runner with the scratch folder renamed to `claude-turn78`). Historical runs used `claude-turn74/run.sh` and `claude-turn76/run.sh`. It works the same way as in turns 70 and 72: `cargo test --no-run`, copy the binary, then run it under `T-0001/isolation/review-gui.sb` with a scratch HOME/TMPDIR under `/Volumes/DevDrive/collab-scratch/filescape/claude-turn78` (`claude-turn74` for the historical runs) and `--test-threads=1`. Line 1 of every log gives the commit, the dirty count and the binary's sha256. The runner exits with the test binary's code, or 2 if the build fails. |

History: turn 74's candidate was `3349ef2` (I-039) plus F-040 red `91795d3` and fix `704c89f`
(section 5); turn 76 added I-041 (section 5.1); turn 78 adds the F-041 fix (section 5.2).

### 1.1 Regression suite at the candidate

| Run | Log | Result |
| --- | --- | --- |
| Complete suite at `a406ccc` (turn 78) | `claude-turn78/full-fix.log` | **760 passed, 2 failed, 31 ignored**, exit 101. Failures: `dmg_files_are_listed` (as before) and `livescan::notices_new_and_finished_downloads`. The livescan test also fails alone 3/3 at `a406ccc` (`claude-turn78/livescan-rerun{1,2,3}.log`) **and at `b7d8584`** (`livescan-base-b7d8584.log`), where it passed in turn 76; F-041 touches only `transfer.rs`. Counted as the known environment-dependent FSEvents test (row below), not a product finding. 761 = 760 + 1 new F-041 regression, which passes |
| Complete suite at `b7d8584` (turn 76, historical) | `claude-turn76/full-fix.log` | **760 passed, 1 failed, 31 ignored**, exit 101. The same single failure, `dmg_files_are_listed`. The one extra pass is the F-040 follow-up regression. |
| Complete unit/integration suite at `704c89f` (every non-ignored test) | `claude-turn74/full-fix.log` | **759 passed, 1 failed, 31 ignored**, exit 101. The failure is `diskimage::tests::dmg_files_are_listed` ("APFS wasn't listed"). It is the known `hdiutil` denial under the sandbox (Q-002, F-013). It failed the same way in turns 62, 64 and 72. |
| GUI harness (`app::review_harness::review_input_gate`, ignored by default) | `claude-turn74/gui-gate-candidate.log`, `gui-gate-candidate-out/` | **pass** (1/1). This runs the real `App::ui()` in process through AccessKit (I-001, P-005 agreed). It dismisses the notice, switches workspaces, navigates in and out of a folder, makes a new folder and renames it on disk, then opens Analysis. Fixture: generated `operations/` in scratch. |
| The same suite at the previous tip `3349ef2` | `full-candidate.log` | 756 passed, 2 failed (`dmg_files_are_listed`, and `livescan::notices_new_and_finished_downloads`), 31 ignored |
| `livescan::notices_new_and_finished_downloads` alone, 3 runs at `3349ef2` | `livescan-rerun{1,2,3}.log` | fail, fail, pass. The branch does not touch `src/app/livescan.rs` or the scanner (`git diff --stat e6d5435 3349ef2`), and the test failed the same way in turns 62/64. It is an FSEvents timing test under the sandbox on DevDrive. I count it as environment-dependent and not a product finding (Rich: no environment failures as defects without evidence). |
| Windows: `cargo check --tests --target x86_64-pc-windows-msvc` | `windows-check-tests.log` | **not compiled**. The `ring` build script needs MSVC C headers (`assert.h` not found), so this fails before any Filescape code is checked. Windows compilation and behaviour stay **unverified**. |

The 31 ignored tests are not applicable here. **25** are model, shader, splat, bench and sample
tests unrelated to file operations. Five are `fsys::remote::live*` tests that need real
servers and credentials, which the hard rules forbid. The GUI harness is the only applicable
ignored test, and it was run (above). 25 + 5 + 1 = 31 (counted from `claude-turn76/full-fix.log`;
turn 74 said 26, which was wrong, as Codex found).

## 2. The ten S1 findings

"Verified" names Codex's independent verification. All the listed regressions pass at the
candidate (`full-fix.log`). "Platforms" means where the protection is **tested**. Only macOS has been compiled here; the
Windows check stops in `ring`'s build script before any Filescape code (section 1.1), so no
claim is made that the code compiles for other targets.

| S1 | What could be lost | Red / fix commits (impl.) | Regression tests (all pass at 704c89f) | Independent verification | Tested platform | Remaining limitations |
| --- | --- | --- | --- | --- | --- | --- |
| **F-014** | Download through a predictable part symlink overwrote an unrelated local file | `bbcdd61` / `b1e14f1` (I-015) | `part_ownership::` `a_part_that_is_a_symlink_is_refused_and_its_target_kept`, `a_part_that_is_a_hard_link_is_refused_and_the_other_name_kept`, `a_part_swapped_while_downloading_is_not_published`, `own_parts_still_download_and_continue` | V-049 partly (residual became F-018), V-051 **reproduced** | macOS/APFS, mock server (the module is `cfg(all(test, unix))`) | General ownership not claimed; parent-path and other-platform races open |
| **F-018** | Download adopted and overwrote an unrelated regular part file, or a replacement before a retry | `b24150e` / `9a8938a` (I-016) | `a_part_left_by_a_failed_download_is_continued_by_the_next`, `an_unrelated_regular_part_is_refused_and_kept`, `a_part_of_another_server_file_is_refused_and_kept`, `a_regular_file_swapped_in_before_a_retry_is_left_alone` | V-052 **reproduced**, G-036 agreed | macOS/APFS, mock server | G-036: copied-label/concurrent-download, unsupported filesystem, parent and other-platform residuals |
| **F-019** | Failed server copy permanently deleted whatever appeared at its local destination | `31b7f4c` / `89c7aa6` (I-017), then I-018/I-020 | `a_destination_made_while_downloading_is_left_alone`, `a_part_swapped_at_publication_is_not_left_in_place`, `a_drive_without_exclusive_rename_gets_a_new_file_never_a_replacement`, `a_server_copy_never_removes_what_appeared_at_its_destination`, `a_server_to_server_copy_removes_only_its_own_temporary_file` | V-053 finding reproduced; V-054 **partly** (late target protected; three residuals, closed by I-018/I-020, see F-020 and F-008) | macOS/APFS native `RENAME_EXCL`; Unsupported injected; mock server | Native exFAT/FAT not run; real servers not run |
| **F-020** | Fallback download copy reported success after its output was unlinked, so Move deleted the only copy | `5a2b36d` / `738cde1` (I-018) | `a_move_to_a_drive_without_exclusive_rename_keeps_its_source_if_its_copy_is_replaced`, `a_stranger_published_by_mistake_is_reported_where_it_is_even_when_its_old_name_is_taken`, `a_failed_folder_download_removes_only_what_it_made` | V-055 **partly** (the original source-loss case fails old and passes fixed; folder residual moved to I-020/V-056); D-003/G-040 agreed | macOS/APFS, injected Unsupported | G-040: no atomic cleanup, immutable contents, stable parents or universal platform claim |
| **F-025** | Upload to a free name permanently deleted a file that appeared there during the upload | `2ba6d09`, `a47b681` / `e928da2` (I-023) | `upload_ownership::` `a_move_never_replaces_a_file_that_appears_at_its_name_while_it_uploads`, `uploads_to_free_names_still_complete` | G-048 finding; V-060 **partly** (its cleanup residual became F-028, fixed by I-024) | Mock server (cross-platform test module) | FTP publication and WebDAV conditional operations not exercised on real servers |
| **F-026** | Failed upload recursively deleted whatever was at its server destination | `2ba6d09` / `e928da2` (I-023) | `a_failed_folder_upload_removes_only_what_it_made`, `a_failed_upload_leaves_a_folder_that_appears_at_its_name` | G-049 finding; V-060 partly; covered again by V-061 | Mock server | WebDAV directory cleanup and observer races retained (G-053) |
| **F-027** | Upload continued a stale part on its time alone, so Move could publish corrupt bytes and delete the source | `d1edbd1` / `06d166c` (I-024; P-014 replaced after D-004) | `an_upload_never_continues_a_part_it_did_not_write`, `a_retry_after_a_failure_before_writing_never_continues_a_stale_part`, `a_retry_continues_the_part_it_wrote` | V-061 **reproduced**, G-053 agreed | Mock server | Cross-operation resume deliberately removed; random part names do not prove atomic ownership |
| **F-028** | Failed upload cleanup deleted an unrelated replacement with the same size and time | `d1edbd1` / `06d166c` (I-024) | `a_failed_upload_keeps_a_copied_file_replaced_with_one_of_the_same_size_and_time`, `a_failed_upload_removes_its_own_part` | V-061 **reproduced**, G-053 agreed | Mock server | As F-027 |
| **F-029** | Failed archive Extract, or a Copy/Move out of an archive, permanently deleted whatever appeared at its target | `4ad11a0` / `41ef9c8` (I-027) | `archive::tests::` `extract_works_and_leaves_nothing_else`, `extract_to_a_taken_name_leaves_what_is_there`, `extract_never_writes_over_what_appears_meanwhile`, `a_failed_extract_removes_only_its_own`, `a_failed_unpack_leaves_nothing`, `a_stopped_extract_leaves_nothing`; `transfer::tests::a_copy_out_of_an_archive_never_removes_what_was_there` | V-062 finding; V-065 **partly** (4 gaps → F-030, F-031 fixed; root symlink and RAR remain); D-006/G-057 agreed | macOS/APFS, real ZIP/tar/gz; RAR mocked | G-061: a replaced **root symlink is followed**, a **failed RAR tool can lose an injected foreign child**, ancestor races, Windows identity |
| **F-030** | A missing extraction identity authorized deleting unrelated replacements | `2272886` / `7835ac6` (I-028) | `an_unknown_identity_never_removes_or_replaces` (and F-031's `a_denied_look_is_left_not_gone`) | V-066 **reproduced**, G-061 agreed | macOS/APFS | As F-029 |

**Status in one line:** each S1 has its own red and fix commits and regressions that pass at
the candidate, and Codex has independently reproduced the fix for the case each finding
describes. None is accepted beyond the tested macOS/mock-server scope. None has run against
a real server, on Windows, or through native GUI input.

## 3. Every other finding

| Finding | Sev. | Fix (impl., commit) | Verified | Disposition |
| --- | --- | --- | --- | --- |
| F-003 Copy+Merge removed empty source folders | S2 | I-003 `52947e3` | V-016, G-016 | Fixed |
| F-004 Replace bins/deletes a target holding the source (also through symlinks and other case) | S2 | I-004 `29b929f`, I-005 `234718c`, I-007 `ed4007f` | V-020, V-022, V-025 | Fixed (Unix) |
| F-005, F-006 Unix-only tests ungated | S2 (tests) | I-006 `042c81f`, I-008 `397e099` | V-023, V-026 | Fixed |
| F-007 Copy into itself through an alias recursed to a stack overflow | S2 | I-009 `edb6839` | G-019 | Fixed, local macOS |
| F-008 Copy error cleanup could delete a target made after the precheck | S2 | I-010 `3873e82`, I-020 `00c4e2a` | G-023; V-056 partly | Fixed for the initial claim and download folders. **Residual:** local `copy_owned` error cleanup still deletes `to` by pathname (`transfer.rs:606-608`), so it could delete a stranger that **replaced** this copy's own target or was put inside its folder mid-copy (Codex turn 61). Not a source loss. |
| F-009 File copy overwrote a file that appeared after the precheck | S2 | I-010 `3873e82` | V-044, G-020 | Fixed (`create_new`) |
| F-010 Same-drive move could replace a late arrival | S2 | I-011 `8ec4f5e` | G-026 | Fixed, macOS (`RENAME_EXCL`); other Unix still use a plain rename |
| F-011 Rename could replace a late arrival | S2 | I-012 `dfe83df` | G-027 | Fixed, macOS |
| F-012 Case-only rename followed a symlink | S2 | I-013 `25f936e` | V-045, G-032 | Fixed, macOS |
| P-010 Drive that can't rename exclusively | S2 | I-014 `ed8d734` | G-034 | Refuses (exFAT/FAT renames are refused, a visible limitation) |
| F-013 Image mounts on DevDrive; runner reported success | minor (harness) | runner corrected (V-039) | V-039 | Runner fixed; the `hdiutil` denial is still environmental (Q-002) |
| F-015 Undo identified items by path only | S2 | I-030 `6fdd62d` | V-067 partly | Fixed on local Unix; refused elsewhere (I-033) |
| F-016 Batch-rename rollback lost recovery steps | S2 | I-025 `d3ad2f2` | V-063 | Fixed |
| F-017 Failed Undo dropped its entry | S3 | I-025, I-026 `9418dd2` | V-064, G-056 | Fixed |
| F-021 Stray `~/.rustup/settings.toml` committed | S4 | I-019 `a5b6c52` | G-042 | Fixed |
| F-022 Private staging name broke long folder names | S2 | I-021 `02814c3` | V-057, G-044 | Fixed |
| **F-023** File part names add 13 bytes, so long names fail | minor, pre-existing | none | V-058 partly | **Unfixed, for Rich.** Safe refusal, no loss (P-013 agreed) |
| F-024 Long-name test assumed APFS | S3 | I-022 `fc4813b` | G-047 | Fixed |
| F-031 Extraction cleanup treated denied metadata as gone | S3 | I-028 `7835ac6` | V-066 | Fixed |
| F-032/F-033 `cargo test` used the real Trash (24 test files, incident record) | info | I-029 `48f7f8f` | G-064 | Fixed for tests. Rich's real Trash was **not** changed by any later run, and the files from the incident are still there for Rich to remove. |
| F-034, F-036 Windows test gates and policy | S3 | I-031 `d5d3bf7`, I-034 `7278937`/`a763d1a`, I-035 `36773d8` | V-069, V-074 | Fixed (not compiled on Windows) |
| F-035 Redo/Restore trusted a bin pathname | S2 | I-032 `76fd031` | V-070, G-069 | Fixed, macOS stand-in bin |
| Q-009 decision (identity or refuse) | policy | I-033 `365504f` | V-071, G-070 | Implemented: Windows and servers refuse automatic Undo (visible regression; P-019 open for Windows file IDs) |
| **F-037** No identity leaves rollbacks at intermediate names | minor | none (policy consequence) | V-073, G-072 | **Accepted limitation** (Windows, servers) |
| Q-007/D-009 Edit copy and save | S2 | I-036 `e5c93b4`, I-037 `82805a8` | V-076, G-076 | Fixed |
| F-038 Merge Redo binned a folder still holding a file | S2 | I-038 `7db41a4` | V-077, G-077 | Fixed |
| **F-039** Late or retried Merge Redo counts its own moves as changes | S3 | I-038, I-039 `3349ef2` | V-077, V-078 partly | Single root fixed. **Mixed-root residual open** (V-078): one Redo of two roots, where only one changed, leaves an empty folder; no bytes lost |
| **F-042** (turn 78) Windows Link drop saves its `.lnk` with a non-exclusive `IPersistFile::Save` after a free-name check | **S1 if confirmed** (overwrites an unrelated file that appears at the name; turn 78's "minor" withdrawn in substance, Codex V-084) | none | V-084 partly (static) | **Needs Rich to check on Windows**, or an unverified-risk disposition. A fix needs exclusive publication (save through a held handle/stream, or temp name + no-replace rename), not `create_new` then pathname Save |
| **F-041** (Codex turn 77) I-041 treated its own removal of one hard-link name as an edit of the file's other names, so an untouched folder with hard links was only partly moved | S2 (no bytes lost; ordinary Move fails part way) | **I-042** `f58f921` / `a406ccc` (turn 78) | V-081 found it; I-042 **verified** (V-083, G-086: 49/49 actual crate, red/green hard-link controls) | macOS/APFS, EXDEV injected. One window remains (section 5.2) |
| **F-040** Cross-drive Move removed its original after its copy was replaced or removed, or after the original was swapped; and (Codex turn 75) a folder's children whose copy went, or that were added or changed meanwhile | S1 (source loss; needs a concurrent change) | **I-040** `91795d3` / `704c89f`; **I-041** `e6c1a38` / `b7d8584` (turn 76) | V-079 partly (I-040: root cases reproduced fixed; children not); I-041 preservation verified (V-081), with I-042 (V-083) | Local-to-local only (section 5.1). Server directions, Windows and the instant windows are listed residuals (section 6) |

### Other known limitations (no finding of their own)
- **Retry windows (I-039):** two kinds of change are not seen on a retry: one made *during* playback (between its prepass and its end), and one made within `CHANGED_SLACK` (3 s) after the new baseline.
- **Wording item:** some messages are long or technical. This is a usability point for the planned workspace audit.
- **Stack-order note:** a remainder entry goes back onto the Undo stack in place of the original entry. Agreed as described in turns 70-71.
- **Ownership/backend/platform:** FTP has no conditional operations. WebDAV ETag/If-Match is not implemented (P-019). Windows has no identity, so automatic Undo is refused there. Same-drive moves and renames on non-macOS Unix use a plain rename. exFAT/FAT renames are refused.
- **Concurrency in general:** each fix closes the window it was tested against. There is still no atomic "remove only if unchanged" primitive, so a change in the instant between a final check and an action can still be missed (stated per fix above).

## 4. Operation coverage matrix (at 704c89f; rows marked turn 76 at b7d8584)

Classes:
- **N** = native runtime test: real crate code on a real APFS filesystem in the sandbox, run at the candidate.
- **S** = simulated: injected error or hook, mock server, or stand-in bin.
- **G** = driven through the in-process GUI harness.
- **R** = static review only.
- **U** = unverified.

| Operation | Covered (class, tests at candidate) | Not covered |
| --- | --- | --- |
| Copy | N: `copy_in_place_makes_a_duplicate`, `a_copy_leaves_what_appeared_at_its_target_alone`, `never_put_inside_itself_by_another_name`, `actions::copy_rename_new_folder`; S: download/upload/archive variants below | U: GUI copy, exFAT/FAT, Windows |
| Move (same drive) | N: `moves_skip_stop_and_undo`, `a_move_never_replaces_what_appeared_at_its_target`, `actions::moving` | U: non-macOS Unix (plain rename), Windows |
| Move (across drives) | S: EXDEV injected on APFS: `exists_and_cross_drive_stay_distinct_from_unsupported`, F-040's two turn-74 tests, (turn 76) `a_folder_moved_across_drives_keeps_children_not_in_its_copy` and (turn 78) `a_folder_with_hard_links_moved_across_drives_goes_whole_unless_edited` | U: real second volume (the image mount is denied, F-013); Windows (uncompiled) |
| Duplicate (turn 76) | N: `copy_in_place_makes_a_duplicate` (a Copy into the item's own folder; this is how a file is duplicated). The server-list "Duplicate" button (`remoteui.rs:1132`) copies a saved site entry, not files | U: GUI duplicate command |
| New folder / new file (turn 76) | N: `actions::copy_rename_new_folder`, `actions::new_files_never_replace`; G: new folder made and renamed through the GUI harness | U: new-from-template through the GUI |
| Drag and drop, modifiers, drops from Finder (turn 76) | R/N (judgement only): `app::drag` unit tests (`judges_specific_reasons`, `nouns_count_kinds`, `wording_is_specific`, `held_folders_open_once`, `card_stays_on_screen`) check which drops are allowed and how they are worded. A Copy or Move drop that is allowed then runs Copy/Move (rows above); a Link drop does not (Links row below) | **U:** no drop was executed: no pane-to-pane drag, no modifier key, no Finder drop (`raw.dropped_files`), no drop onto itself or a child through the GUI. The unit tests are not file drops |
| confirm_trash setting and its fallback (turn 76) | R: `app/menus.rs:961` skips the dialog only for a plain Move to Trash when `confirm_trash` is off; a failed bin (`why`) or an open disk image always shows the dialog, and "Delete Permanently" is offered only there; `menus.rs:1019` turns asking off from "Don't ask again" | **U:** no runtime test, no GUI run of the dialog or the setting |
| Links / aliases / shortcuts (turn 78) | N: `transfer::link_tests::links_are_named_as_the_system_does`, `makes_a_link_beside_or_elsewhere` (real Unix symlink); `app::dnd::tests::keys_force_the_action` (which keys choose Link: Option+Command on macOS, `dnd.rs:63-74`). A Link drop does **not** go through Copy/Move: `drag.rs:421-451` calls `make_links` → `transfer::make_link` (`transfer.rs:2876`), recorded as a made step for Undo. R: on Unix `symlink` refuses a taken name, so nothing is overwritten. On Windows `write_link` saves a `.lnk` with `IPersistFile::Save` (`transfer.rs:2889-2910`), which is not an exclusive create: something that appears at the chosen name between the free-name check and the save could be written over. If it happens, the user file at that name is lost: **S1** under ROADMAP's rule (Codex V-084), pending Rich's Windows check (static only, F-042) | **U:** no Link drop executed; Windows shortcuts uncompiled |
| Compress (turn 76; corrected turn 78) | Not applicable at the candidate as far as I can find: no file-manager command creates an archive (consistent with `docs/src/about/feature-status.md:37-51`), and `style.rs:250` lists a "Compress" icon with no command using it. Archive *writers* do exist outside the file manager: `craftfile.rs:330-363` builds an in-memory ZIP for previews, and splat writing uses gzip; those are not file operations on the user's files and are outside this task. `compress::` tests are about model weights | If Rich expects a Compress operation, it is missing, not untested |
| Replace | N: `replace_never_takes_away_the_source{,_through_a_link,_spelled_another_case}`, `clashes_are_asked_and_undone` (I-029 test bin) | U: real Finder Trash; server Replace (R) |
| Merge | N: `copy_merge_keeps_source_folders`, `move_merge_removes_emptied_source_and_undoes`, `redo_of_*merge*` | F-039 mixed-root residual |
| Rename | N: `actions::rename_never_replaces_*`, `rename_undo_and_descriptions`; G: rename box in the GUI harness; S: unsupported drive | U: native exFAT (refused by design, I-014) |
| Batch Rename | N: `batchren::` 7 tests incl. failed rollback and unsupported drive | U: GUI |
| Trash (Move to Trash) | S: stand-in bin (I-029): `actions::bin::bin_notes`, `restore_puts_back_and_tidies_the_note`, `restored_items_keep_their_identity_through_redo` | **U by rule:** the real Finder Trash (Rich: never touch) and Windows Recycle Bin |
| Permanent delete | N: `actions::delete_and_empty`, `delete_counts_progress_and_stops`, `delete_counts_what_is_already_gone_as_deleted`, `delete_errors_name_the_item_*` | U: GUI confirmation dialog |
| Undo | N/S: 20+ `transfer::tests::undo_*`, `app::menus::a_failed_undo_stays_on_undo`; S: unsupported/no-identity refusal | U: Windows/server positive paths (refused by policy); GUI Ctrl+Z |
| Redo | N: `redo_*` (5), `undo_and_redo_keep_track_of_the_item`, `restored_items_keep_their_identity_through_redo` | F-039 mixed-root; GUI |
| Archive extraction | N: real ZIP/tar/tar.zst/gz `fsys::archive::tests` (15); S: RAR tool mocked, identity injected | Root-symlink and RAR residuals (G-061) |
| Uploads | S: mock server `upload_ownership` (9) | U: real SFTP/FTP/WebDAV (live tests need credentials) |
| Downloads | S: mock server, native local files, `part_ownership` (19) | U: real servers; native exFAT/FAT |
| Cancellation | N: `pause_and_stop`, `moves_skip_stop_and_undo`, `a_stopped_extract_leaves_nothing`, `delete_counts_progress_and_stops` | U: cancel mid cross-drive copy on a real second volume |
| External drive eject | N (planning only): `eject::tests::` `what_can_be_ejected`, `protects_the_system_home_and_itself`, `plan_takes_images_and_siblings`, `reads_who_is_using_it`; R: `eject.rs:112-360` | **U:** the eject itself was never run. A real drive is forbidden, and the scratch-image route is blocked by the `hdiutil` denial (Q-002). |
| Edit save to server | N/S: `fsys::remote::edit::tests` (3) | U: real server |

## 5. F-040: cross-drive Move removed its original without re-checking (fixed this turn)

**Defect (at `3349ef2`, `src/transfer.rs` `move_with`).** When a rename fails with EXDEV,
`copy_owned(from, to)` copies the item and returns `still(to, made)`. The original is then
removed with `actions::delete(from)` without any further check. Two windows follow from
that:

1. **The copy is replaced or removed after it is made.** `copy_owned` finishes, something
   replaces or removes `to`, and the original is still deleted. The moved data then exists
   nowhere. This is the local version of F-020 (a fallback copy unlinked before Move removed
   the source).
2. **The original is swapped for another item while it is copied.** `delete(from)` removes
   whatever is at that pathname now, which is an unrelated item, recursively for a folder.

Codex noted the pathname deletion statically at turn 61 ("deletes the source pathname on
cross-device success"). It was never raised as a finding. I count it as blocking R2-3, so I
fixed it rather than leave it for the backlog.

**Red (`91795d3`, tests only, plus a `cfg(all(test, macos))` hook `after_copy` that runs
between the copy and the removal, built on the same pattern as `excl_hook`):**
- `a_move_across_drives_keeps_its_source_if_its_copy_is_replaced_or_removed`: a file whose copy is replaced, a file whose copy is removed, and a folder whose copy is swapped.
- `a_move_across_drives_never_removes_what_replaced_its_source`: a file, and a folder, swapped at `from`.

`red.log` at clean `91795d3`: **both fail** (exit 101). Before the fix, `move_with` returned
Ok and the original or the stranger was deleted.

**Fix (`704c89f`, 15 lines in `move_with`, `transfer.rs:674-690`).** Immediately before
`delete(from)`:
- where items can be told apart at `to`, the copy must still be the item `copy_owned` made (`still(to, id)`); otherwise the move fails with "…the copy changed or went before the original was removed, so the original was kept.";
- where `from` had an identity before the move, it must still be the same; otherwise "…the original was replaced while it was copied, so what is at … now was left."

**Evidence.**

| Log | Commit | Result |
| --- | --- | --- |
| `red.log` | 91795d3, clean | 0 pass, 2 fail |
| `focused-fix.log` | 704c89f, clean | 2/2 pass |
| `fix-uncommitted.log` | 91795d3 + fix (dirty=1) | all 47 `transfer::` tests pass |
| `full-fix.log` | 704c89f, clean | 759 pass / 1 known sandbox fail / 31 ignored |
| `mutant-no-copy-check.{diff,log}` | 704c89f + copy check disabled | the copy test fails |
| `mutant-no-source-check.{diff,log}` | 704c89f + source check disabled | the source test fails |

Clippy (`--bin filescape --tests`) gives no warning on the changed lines. The one warning it
reports in the file is `undo` never used (non-test), which was already there; only its line
number moved.

**Limits.**
- Local Unix only. Windows and servers have no identity here, so nothing changes there.
- A change in the instant between this check and `delete(from)` is still not caught; there is no atomic primitive.
- For a folder, only the top-level folder's identity is checked. A child removed from the copy in the window is not detected, and its original is deleted with the folder.
- Run on APFS with EXDEV injected, not on a real second volume.
- A move refused this way leaves the copy at `to` (reported by path) and the original in place. Nothing is recorded for Undo, as with any failed move.

Codex reproduced the third limit at turn 75 (V-079) and extended it to children **added** to
the original after they were copied. Both lose data deterministically, before the final
check, not only in an instant window. I-040 is therefore **partly** fixed; I-041 below follows.

### 5.1 Turn 76: I-041, remove only what was copied unchanged (Codex P-020's preferred direction)

**Red `e6c1a38` (test only):** `a_folder_moved_across_drives_keeps_children_not_in_its_copy`.
With EXDEV injected and the `after_copy` hook, five cases in one test:
1. a child's copy (`to/x`) is removed after copying: the original `from/x` must stay;
2. `from/new-work` and `from/sub/new-too` are added after copying: both must stay;
3. `from/x` is appended to after copying: it must stay, changed;
4. a single file is rewritten in place after copying: it must stay;
5. control: undisturbed, the whole original goes and the move returns its identity.

`red-uncommitted.log` (704c89f plus the test, dirty=1; the committed red is the same file):
**fails** at case 1, `unwrap_err()` on `Ok(Some(..))`, i.e. the move succeeded and removed the only `x`.

**Fix `b7d8584` (`transfer.rs`, `move_with` plus `Noted`, `note`, `remove_copied`).** Only for
a move with both ends on this computer and not out of an archive:
- before copying, `note(from)` records every item at and under `from` (links not followed):
  kind, size, modified time, Unix status-change time (`ctime` with ns), and identity;
- after the existing root checks, `remove_copied(from, to)` walks `from` again. An item is
  removed only if it is as noted (a folder: the same item) **and** its counterpart under `to`
  is of the same kind and (for a file) the same size; a link must point to the same place.
  Anything else is kept, together with every folder above it;
- folders are removed with `remove_dir` (non-recursive) only once empty; one that gained an
  entry after it was listed is kept;
- if anything was kept, the move fails with "Copied … to …, but N items in the original
  changed or weren't in the copy, so they were left at …". The copy stays at `to`.

Server directions and archive sources keep the turn-74 behaviour (section 6 lists them).

| Log (`claude-turn76/`) | Commit | Result |
| --- | --- | --- |
| `red-uncommitted.log` | 704c89f + red test | 0 pass / 1 fail, exit 101 |
| `fix-uncommitted.log` | e6c1a38 + fix (dirty=1; identical to b7d8584) | all **48** `transfer::` pass, exit 0 |
| `full-fix.log` | b7d8584, clean | **760 pass / 1 fail** (`dmg_files_are_listed`, known sandbox denial) **/ 31 ignored**, exit 101 |
| `mutant-no-unchanged-check.{diff,log}` | b7d8584 with "as noted" replaced by `true` for non-folders | the new test fails |
| `mutant-no-copy-entry-check.{diff,log}` | b7d8584 with the counterpart check removed | the new test fails |

Runner `claude-turn76/run.sh`: the turn-74 runner with the scratch folder
`/Volumes/DevDrive/collab-scratch/filescape/claude-turn76`, `review-gui.sb`, `env -i`,
scratch HOME/TMPDIR, `--test-threads=1`. Line 1 of each log: commit, dirty count, binary sha256.
No warning from the build. The changed lines are not run through rustfmt: the file was never
rustfmt-clean (see `claude-p012.md`), so I matched its style by hand.

**Limits of I-041 (stated, not fixed):**
- A change in the instant between an item's final look and its removal is still not caught.
- A copy changed after copying **without its size changing** is not noticed (contents are not
  compared; doing so would read every byte twice).
- The note costs one more metadata walk and memory for every item (a path and about 80 bytes);
  for a folder of a million items that is a few hundred MB. Not measured.
- Conservative cost: anything that touches an item in the original while it is copied (a
  Finder `.DS_Store`, an added extended attribute, which changes `ctime`) makes the move keep it
  and report a partial move.
- Windows: the code path runs but there is no identity or `ctime`, so folders are matched by
  kind only and files by size and modified time. Uncompiled and untested.
- APFS with EXDEV injected, not a real second volume.

### 5.2 Turn 78: F-041, hard links in a folder moved across drives (I-042)

**Cause (Codex V-081, reproduced).** I-041 notes every item's size, times and identity before
the copy and removes an item only if it is still exactly as noted. Several names of one file
share one inode, so removing the first name changes that inode's link count and change time;
the next name then no longer matched its note and was kept. Red (`f58f921`, test only):
`claude-turn78/red-uncommitted.log`, 0/1, "2 items in the original changed" for an untouched folder.

**Fix (`a406ccc`, `transfer.rs` `remove_copied`/`remove_noted`).** Before removing, the noted
items are indexed by identity, keeping only identities with more than one name. After each file
removal, every other noted name of the same identity is looked at again; if it is still that
inode with the noted size and modified time, its noted change time is replaced by the one the
removal just gave it. Nothing else is relaxed: the name being removed is still compared in full
(change time included) immediately before its removal, so an edit after the copy keeps it and
therefore all its names. `Ident` gains `Hash`. No non-test behaviour changes for files with one name.

**Remaining window.** An edit to the shared file in the instant between removing one name and
re-reading the others, that keeps size and modified time, is not caught (the same class as the
existing instant-window residual).

**Test** `a_folder_with_hard_links_moved_across_drives_goes_whole_unless_edited` (names in
`a/x`, `b/c/y` and the top, plus a plain file): (1) undisturbed, the whole folder goes and all
three copies hold the data; (2) with a fourth name outside the folder, the folder goes and the
outside name keeps the data; (3) the shared file appended to after the copy: every name kept
with the edit, the plain file still goes; (4) a same-size edit with its modified time put back:
every name kept (only the change time shows it).

| Log (`claude-turn78/`) | Commit | Result |
| --- | --- | --- |
| `red-uncommitted.log` | b7d8584 + test (= `f58f921`) | 0/1, exit 101 |
| `fix-uncommitted.log` | f58f921 + fix (= `a406ccc` code) | `transfer::` 49/49, exit 0 |
| `mutant-ignore-ctime.{diff,log}` | a406ccc with the change time dropped from the file comparison (the "just ignore ctime" alternative) | 48/1: case (4) fails, the same-size edit would be deleted |
| `full-fix.log` | a406ccc clean | 760 / 2 (dmg, livescan; see 1.1) / 31 ignored |

## 6. R2-3 source-loss map (rewritten turn 76, at b7d8584)

R2-3: "No path in the reviewed code can delete or overwrite a source before the destination
is confirmed complete, or each such path is listed as a finding."

**Scope.** This map covers the file-manager operations reviewed in T-0002 (`transfer.rs`,
`actions.rs`, `batchren`, `fsys::remote`, `fsys::archive`, the Undo/Redo playback). It is not
a whole-repository claim; turn 74's "every path" overstated it (Codex V-080). One path outside
that scope is listed for visibility at the end.

Three different things can "confirm" a destination, and the map keeps them apart (Codex V-080):
**publication** (the copy finished and was put at its name exclusively), **identity** (the item
at the name is still the one this move made / the original is still the one copied), and
**contents** (every item in the copy is there and matches what is removed from the source).

All cross-device moves go through the EXDEV arm of `move_with` (`transfer.rs:668-710` at b7d8584).

| Path | Publication | Identity checked before removal | Contents checked before removal | Findings | Status |
| --- | --- | --- | --- | --- | --- |
| Same-drive Move / Rename | n/a: atomic rename, no deletion | n/a | n/a | F-010, F-011, P-010 | OK on macOS (`RENAME_EXCL`); plain rename on other Unix (late-arrival race, disclosed) |
| Cross-drive Move, local to local, Unix | `copy_owned` exclusive claim | copy root and source root (I-040) | **per item** (I-041): each removed item unchanged since noted and present in the copy with the same kind/size; rest kept, folders removed only when empty. Hard links: other names re-noted after this move's own removal (I-042) | F-040, F-041 | I-040 partly verified (V-079); I-041 preservation verified (V-081, partly: F-041); I-042 verified (V-083, G-086). Residual: instant windows; a same-size change to the copy |
| Cross-drive Move, local to local, **Windows** | as above | **none** (`identifiable(to)` false, `before` None) | I-041's walk runs, with size and modified time only, no identity | F-040 | **Static only, uncompiled.** Listed under F-040 |
| Move from a server to here | `download_new` exclusive publication (F-019, F-020) | the local copy, on Unix; **not** the remote source (no identity on servers) | **none**: the remote source is deleted recursively (`remote::delete`) | F-040 (residual), F-014/F-018-F-020 | **Listed residual.** A remote source replaced, or a child added to it, while it is downloaded is deleted. Mock-tested publication only; no live server |
| Move from here to a server | `send_new` own part, exclusive publication (F-025-F-028) | the local source root only; **not** the server copy | **none**: the local source is deleted recursively after the root check | F-040 (residual), F-025-F-028 | **Listed residual.** The F-040 child cases (a child added to the source, a child removed from the server copy) apply here. Publication is the only confirmation |
| Move between servers | s2s copy owns its temporary file | **none** | **none** | F-040 (residual), F-019 | **Listed residual** (Q-012). Mock only |
| Archive Copy/Move out | extraction claims `to` exclusively (F-029) | the copy (`ident(to)` after extraction) | n/a for the archive (Move out of an archive does not delete the archive member) | F-029-F-031 | Fixed; root-symlink and RAR residuals (G-061) |
| Merge (Move) folder cleanup | per item, as the moves above | per item | `remove_dir` only if empty | F-003 | OK |
| Copy, Copy+Merge, Duplicate | never removes the source | n/a | n/a | F-003, F-009 | OK |
| Replace | bins the **target**, never one holding the source | n/a | n/a | F-004 | Fixed (Unix) |
| Batch rename | renames only; rollback keeps recovery | n/a | n/a | F-016 | Fixed |
| Undo / Redo playback | n/a | identity per step; refused without identity | n/a | F-015, F-035, F-038, F-039, Q-009 | Fixed; F-039 mixed-root (no loss) |
| Edit save to a server | gated; never sent over an unknown version | n/a | n/a | D-009 | Fixed |
| Link drop (make_link), Windows (turn 78) | free-name check, then `IPersistFile::Save` | none | n/a (no source removed) | F-042 | **Static only, uncompiled.** Can write over something that appeared at the chosen `.lnk` name in the instant after the check. Not a loss of the linked source, but a loss of whatever file appeared there: S1 if confirmed. Unix `symlink` refuses a taken name |
| Copy error cleanup | n/a (removes the *target*, not a source) | none: deletes `to` by pathname (`copy_owned`) | n/a | F-008 residual | Open: could remove a stranger that replaced this copy's target. Not a source loss |
| *Outside scope:* model relocation `relocate.rs:116-232` (static only) | copies to a partial name, then renames it | n/a | `same()` compares names, kinds and file sizes (not contents) before the original is removed with `remove_dir_all` | none | **Static only.** No runtime concurrency check; a change after `same()` is not seen. Not a T-0002 operation; carry to the AI Models review (T-0008) rather than reopen here. No defect is claimed |

**What this map says for R2-3.** At b7d8584 the paths that can still delete a source without
a confirmed complete destination are: (1) the instant windows after the final look, on every
path (no atomic primitive); (2) a same-size change to a local copy; (3) Moves with a server at
either end, where nothing checks contents and the server side has no identity; (4) Windows
local cross-drive Moves (static only). Each is listed under **F-040** (or G-061 for archives),
which is what R2-3's "or each such path is listed as a finding" allows. Listing them is not a
claim that they are safe to ship; that is Rich's decision (Q-012 for the server directions).

## 7. What blocks each criterion (turn 76)

Criteria are quoted in full from `backlog/started/T-0002.json`, as Codex asked; R2-2 and R2-3
both allow listing unfixed cases for Rich with a reason.

| Criterion | What blocks acceptance |
| --- | --- |
| **R2-1** "Every operation in the inventory has been exercised in the sandbox, with a test matrix showing result per case." | Section 4, now with rows for Duplicate, new folder/file, drag and drop, confirm_trash and Compress. Not exercised: (a) **eject** (real drive forbidden; image route denied, Q-002/Q-011); (b) **real Finder Trash** (forbidden; stand-in bin only); (c) **real servers** (credentials forbidden; mock only); (d) **drag and drop**: no drop executed, judgement unit tests only; (e) **confirm_trash** dialog and setting: static only; (f) GUI limited to navigation, new folder and rename; (g) **real cross-volume** moves. (h) Compress has no operation at the candidate. Q-010 (do stand-ins count?) and Q-011 (scratch image mountpoint) are Rich's. |
| **R2-2** "Every S1 and S2 finding is fixed in its own commit with a regression test where one is possible, or is listed for Rich with the reason it was not fixed; Codex has re-run the reproduction steps and marked each fix verified or challenged." | (a) done: I-042 verified (V-083, G-086); (b) the F-040 residuals in section 6 (server directions, Windows, instant window, same-size copy change) listed for Rich with their reasons: no identity on servers/Windows, no atomic primitive, contents not re-read; (c) Rich's dispositions for F-023, F-037, F-039 mixed-root and the F-008 cleanup residual; (d) F-042 (Windows Link overwrite): Rich's Windows check or disposition. |
| **R2-3** "No path in the reviewed code can delete or overwrite a source before the destination is confirmed complete, or each such path is listed as a finding." | Section 6 lists each remaining path under F-040 (or G-061). Needs Codex to check the rewritten map for missed paths, and Rich's Q-012 for the server directions. |

None of the three is claimed met in this turn.
