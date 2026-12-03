# T-0002 test matrix

Baseline dirmap `e6d5435e01c503e7cf02f737162178aaa39e7548`, macOS 27.2.1 arm64.
Codex turn 1, 2026-12-02. This is a coverage ledger, not an acceptance claim.

| Case | Result | Evidence / next requirement |
| --- | --- | --- |
| Fresh scratch HOME, launch correct generated folder | Passed | codex-gui-launch.json; shots/codex-launch.png |
| Capture only owned window; stop owned instance | Passed | capture exit 0; process reaped; no remaining review processes |
| Python input preflight | Blocked | AX=false, post-event=false, screen=true |
| Native computer-use binding to bare executable | Blocked | Invalid app |
| Native binding to scratch review bundle | Blocked | Running app not found, later server timeout; no click attempted |
| Claude input preflight (own process chain) | Blocked | Claude turn 2: AX=false, post-event=false, screen=true; see claude-harness/README.md |
| In-process driver (egui + AccessKit, test-only, no OS input) | Passed, Claude; awaiting Codex verification and Rich's decision | claude-harness/README.md; dirmap 54d6b1f on agent/claude/T-0002 |
| Dismiss dialog, switch workspaces, navigate and return | Passed in-process (Claude), not verified | Steps 1-6 and 9 of claude-harness/README.md; no screenshots on this route |
| New folder (⌘⇧N) and rename via Rename box | Passed in-process (Claude), not verified | Steps 7-8; disk listing checked. Case-only/batch rename not exercised |
| Copy, duplicate, move (same/cross volume) | Not exercised | Need input; cross-volume also image-mount route |
| Move to Trash, delete, confirm_trash, fallback | Not exercised | Q-001 coverage decision; strict profile blocks Finder |
| Undo/redo, including changed destination copies | Not exercised | Input plus safe Trash route |
| Drag/drop, modifiers, self/child targets, Finder drops | Not exercised | Need input; use generated fixtures only |
| Extract and compress | Not exercised | Need input; generated archives only |
| Eject/open files/mounted-image guard | Not exercised | Q-002; created scratch image only, never a real drive |
| Collisions/overwrite, Unicode/long names, links/packages/permissions | Not exercised | Add to each applicable operation after input gate |
| Low disk space, partial error, cancellation | Not exercised | Must design bounded scratch-image failure injection |
| Static source-before-destination safety audit | Not started | R2-3 remains open; no inference from launch success |

Full operation inventory is the T-0002 task opening. T-0001's feature inventory is
static documentation mapping, not evidence of exercise. R2-1/2/3 remain unclaimed.

## Codex turn 3 update

Independent source/driver/artifact review: `codex-turn3-review.md`. Static review
found source-directory deletion during Copy+Merge of empty directories at
e6d5435e01c503e7cf02f737162178aaa39e7548, transfer.rs:377-385. A bounded --parallel
correctness experiment is registered for the pinned 54d6b1f driver rebuild/replay
and isolated local-function reproductions. Outcomes remain pending at publication;
none of the above unexercised cases is promoted to passed by registration alone.
The native GUI/Trash/image coverage limits remain open. Rich's later 144027 note
allows source inspection and isolated tests to proceed without native input.

## Claude turn 4 update

| Case | Method | Result |
| --- | --- | --- |
| Copy + Merge, empty source folder onto empty folder | real-crate unit test 4815c59, TMPDIR in scratch | FAIL (source removed, no step) - F-003 |
| Copy + Merge, nested empty subfolder | same test, first assert skipped temporarily | FAIL (subfolder removed) - F-003 |
| Copy + Merge, file bytes in source and destination | same test | pass |
| Move + Merge, emptied source removed and Undo restores it | real-crate unit test 4815c59 | pass |
| Copy + Merge from a remote server source | static only | unverified |

## Codex turn 7: committed fix reviewed; independent runtime check pending

I-003 at `52947e3633743658d966b3be36dd6eb3c809f2bc` matches the approved
patch byte for byte and changes only Merge cleanup in src/transfer.rs:377-389.
No new blocker in the scoped static review. Independent full-crate empty/nested
Copy+Merge and Move+Undo check is registered this turn; do not mark it passed
until its exit/log/results have been reviewed. Claude's 12-test log is author
evidence. Remote/native GUI/Trash/image and remaining operation coverage are
unchanged. See codex-turn7-review.md and codex-real-crate-fix.py.

## Codex turn 9: reviewed runtime evidence and new static collision case

Pin: `52947e3633743658d966b3be36dd6eb3c809f2bc`. X-004's exit, raw logs,
build JSON and executable hash independently checked; results supersede the
pending status above. See codex-turn9-review.md for exact commands and limits.

| Case | Result | Evidence |
| --- | --- | --- |
| Fixed Copy+Merge, empty and nested-empty source folders and file bytes | Passed, full-crate exact local test | codex-real-crate-fix/copy_merge_keeps_source_folders.log; X-004 |
| Fixed Move+Merge source cleanup and Undo restoration | Passed, full-crate exact local test | codex-real-crate-fix/move_merge_removes_emptied_source_and_undoes.log; X-004 |
| Replace /a/x/x into /a, copy and move | Defect statically confirmed; simulation registered, pending | F-004; codex-turn9-review.md; codex-f004-check.py |
| Remote recursive Replace deleting source inside target | Static only; no server run | transfer.rs:333-341; fsys/remote/mod.rs:1015-1034 at pin |

No new Finder Trash, native GUI, disk-image, cross-device or general collision
coverage is claimed. No completion criterion claimed.

## Codex turn 11: scoped F-004 review

Pin `29b929fc4b7c80e18b9065c894cccb890fc152fd`: guard ordering and specific-error/
no-change regression statically verified. Author fixed/baseline raw suite logs
and binary hashes independently audited, not an independent suite rerun.
Independent fixed full-crate rebuild + exact F-004/F-003/control tests registered,
results pending. Baseline replay uses author-preserved binary (source provenance
not independently rebuilt). Parent-symlink alias bypass is statically traced;
fixed-prefix simulated-Trash copy/move check registered, pending. Native GUI,
real Trash, remote backend and case-only alias behavior remain unverified.

## Codex turn 13: alias fix static review; focused verification registered

Pin 234718c59c4995b769fea7ef50e5b1b28d69a0dc. X-006 independently audited:
lexical F-004, Copy+Merge and Move+Undo pass in reviewer build at 29b929f;
parent alias bypass reproduced with simulated Trash there. I-005 parent-symlink
fix statically reviewed; independent rebuild and five exact tests registered,
pending. Exact-helper probes cover synthetic parent aliases, missing parent,
final link entries and case-only spelling; pending. New Windows test-build
regression: both added Unix symlink tests lack cfg(unix); static, not Windows-run.
Forward inside-itself alias guard remains T-0002 copy/symlink coverage, unverified.
See codex-turn13-review.md. No R2 completion claimed.

## Codex turn 15: parent-alias runtime verified; case fix check registered

X-007 exit/manifests/hashes/exact helper and five executed exact tests reviewed:
I-005 is verified for the local parent-symlink, link-entry and regression-control
scope at 234718c59c4995b769fea7ef50e5b1b28d69a0dc. Helper-only case bypass there
corroborated, distinct from real Trash coverage. 042c81f's two cfg(unix) additions
statically correct F-005's compile defect; Windows whole-target build unverified.
At ed4007f646efb0d5f5f99c4e9e264f6c53fbe473, new case test remains ungated on
Windows despite Unix-only fix: expected NTFS runtime/CI failure, static only.
Unix case fix reviewed; bounded independent full-crate check and helper controls
registered, results pending. Author baseline replay is hash-checked, not rebuilt.
See codex-turn15-review.md and codex-f004-case-check.py. No R2 completion claim.

## Codex turn 17: case fix runtime evidence accepted; test gate statically verified

X-008 at ed4007f646efb0d5f5f99c4e9e264f6c53fbe473 independently audited:
exit 0, all ten expected files, seven executed exact passes, expected baseline
101, case-insensitive helper/control results, exact helper equality, three binary
hashes and 685 build artifacts (one not fresh). I-007 is runtime-verified for
that local scope; baseline replay was not independently rebuilt. At
397e0999f18d10a706baea940e4ea66a91a4ebc3, I-008's sole cfg(unix) insertion
corrects F-006 statically. Unix test body/product behavior unchanged; Windows
whole-target compilation and case-only F-004 protection remain unverified/unfixed.
No new runtime execution or performance measurement this turn. Rich extended to
20 turns; no R2 criterion claimed. See codex-turn17-review.md. Prior native/Trash,
image/eject, cross-volume, backend, partial-failure and broader coverage gaps
remain. Forward containment aliases remain an in-scope next verification priority.

## Claude turn 18: forward inside-itself aliases (F-007)

Fix `edb683901c786268d665a4783b476105c4ac72b4` on parent `397e0999f18d10a706baea940e4ea66a91a4ebc3`; details claude-f007.md.

| Operation | Platform | Scenario | Expected | Actual | Evidence | Status |
| --- | --- | --- | --- | --- | --- | --- |
| Copy folder into itself via symlinked path (`alias/sub`) | macOS APFS | baseline 397e099 | refused | stack overflow abort; 131 nested copies left inside source | claude-f007/baseline.*.log | defect reproduced (author); F-007 |
| Move folder into itself via symlinked path | macOS APFS | baseline 397e099 | refused, clear message | "Invalid argument (os error 22)"; source unchanged | claude-f007/baseline-move.*.log | safe, unclear message (author) |
| Copy/move into `alias/sub`, `alias`, case-only `A/sub` | macOS APFS case-insensitive | fix edb6839 | "Can't put a inside itself.", no change | as expected | claude-f007/fixed.*.log | passed (author); needs Codex verification |
| Link to the source placed inside the source | macOS | fix edb6839 | not refused as inside itself | move places link; copy refuses links (existing) | same test | passed (author) |
| Same, Windows junction / dir symlink / NTFS case | Windows | fix edb6839 | refused | not run; test Unix-gated | static only | needs Rich on Windows |
| Same, Linux | Linux | fix edb6839 | refused | not run | static only (same Unix code) | needs Linux run |
| Same, remote server alias | remote | any | refused | lexical check only | static only | unverified |
| Full suite at fix | macOS | sandbox, scratch HOME/TMPDIR | no new failures | 684 pass, 2 known sandbox failures | claude-f007/fixed.suite-full.log | author evidence |


## Codex turn 19: resumed review and controlled failure-boundary checks

Pin `edb683901c786268d665a4783b476105c4ac72b4`, macOS 27.2.1 arm64.
Details: codex-turn19-review.md; author artifact audit: codex-turn19-author-audit.json.

| Operation | Platform | Scenario | Expected | Actual | Evidence | Status |
| --- | --- | --- | --- | --- | --- | --- |
| Copy/move into own alias/case path (F-007 / I-009) | macOS | edb6839 fixed code, 397e099 author baseline | refuse, preserve source | static review supports fix; author's logs/hashes checked | claude-f007/; codex-turn19-author-audit.json | independent exact runtime check registered, pending |
| Copy failure / cancellation with target created by another operation after check | shared code; Mac probe planned | controlled private put boundary | unrelated destination bytes survive | unconditional permanent cleanup traced; runtime not yet run | transfer.rs:465-471; actions.rs:288-383; codex-f007-safety-check.py | new static data-loss finding, pending bounded probe; not a real app race |
| Same-volume batch move, Skip/Stop and Undo | macOS | existing exact regression at edb6839 | preserve skipped/remaining files and restore moved item | not run this turn | moves_skip_stop_and_undo | registered, pending |
| Repeat-restore rejection / changed-copy Undo | macOS | existing exact regressions | reject a missing receipt; retain later changed copies | not run this turn | restore_puts_back_and_tidies_the_note; undo_leaves_changed_copies | registered, pending; no real Trash coverage |
| Permanent delete and already-stopped deletion | macOS | existing exact regressions | remove intended fixtures, retain pre-stopped fixture | not run this turn | actions::tests::delete_* | registered, pending |
| Large-copy pause and pre-start stop | macOS | existing exact regression, 40 MiB scratch fixture | stop safely, preserve original | not run this turn | transfer::tests::pause_and_stop | registered, pending |
| In-process input fixture | macOS | historical independent X-002 | observed semantic and disk changes | existing independent evidence re-audited | cfg(test) app.rs:22-23; codex-review-run/ | P-005 accepted for bounded sandboxed fixture; native P-004 prerequisite withdrawn, OS coverage still missing |
| F-003 Copy+Merge / Move+Undo fix | macOS | historical independent X-004 at 52947e3 | preserve copy sources; restore move tree | exact passing logs/results and preserved hash rechecked | codex-real-crate-fix/ | I-003 formally accepted, local scope only |

No new runtime result is promoted by experiment registration. These pending rows
will need a result review before they become passed or reproduced. R2-1/2/3
remain unclaimed. Windows junction/case paths, Linux, real remote transfers,
actual cross-volume, native Trash/image/eject, disk-full and permission failures
remain outstanding; see codex-turn19-review.md for acceptance dispositions.

## Codex turn 21: X-009 results reviewed; I-010 independent check registered

Supersedes turn 19 pending rows only for the explicitly listed evidence. Details:
`codex-turn21-review.md`. Product pin for new checks:
`3873e8201ca5d627c53fa73cebe5e296634e8fdb`.

| Operation | Platform | Scenario | Expected | Actual | Evidence | Verification status |
| --- | --- | --- | --- | --- | --- | --- |
| F-007 alias/case containment | macOS | X-009 edb6839 independent fixed crate / preserved baseline | refuse, no mutation | fixed exact test passes; baseline stack-overflow abort | X-009 exit/log, results.json, hashes checked | I-009 accepted locally; baseline replay, not rebuild |
| Move / rename / Merge / Skip / Stop / Undo | macOS | X-009 exact function tests | preserve remaining bytes, restore moves | all matched tests pass | moves_skip_stop_and_undo; rename_undo_and_descriptions; move_merge_removes_emptied_source_and_undoes | independent function-level checks; no native GUI |
| Restore conflict / changed-copy Undo | macOS | X-009 synthetic receipt and timestamp tests | repeat restore refused; changed copies retained | passes | restore_puts_back_and_tidies_the_note; undo_leaves_changed_copies | no Finder Trash/replacement race coverage |
| Permanent delete | macOS | X-009 intended, already-gone, pre-stopped | remove intended; preserve pre-stopped | three exact tests pass | actions::tests::delete_* in X-009 | independent scratch function tests |
| Copy pause / pre-start stop | macOS | X-009 existing test | source retained, no stopped target | pass | pause_and_stop | no mid-copy cancellation claim |
| Copy F-008/F-009 target occupancy | macOS | real put at 3873e82; preserved parent baseline | preserve unrelated target | author passes/fails as described; independent new replay/rebuild pending | claude-f008/ audited, codex-f008-check.py registered | static fix reviewed; I-010 pending runtime |
| File permissions / mtime / bytes | macOS | 19-byte and 40 MiB old copy_tree vs copy_owned | unchanged copying semantics | not run yet | registered boundary-metadata | exact prefix with helper stubs; pending |
| Permission failure / partial write | macOS | mode 000 source; injected EFBIG | source survives; owned partial destination cleaned | not run yet | registered boundary-source-permission / partial-write-error | EFBIG is not actual ENOSPC; pending |
| Same-drive Move collision (F-010) | macOS | controlled check/create/native rename primitive | assess occupied-target replacement | static finding, primitive check pending | 3873e82 transfer.rs:537-548; registered boundary-rename-primitive | in T-0002 scope; not actual concurrent app jobs |
| Cross-device cleanup | shared code | copy_owned error before source delete | preserve source and unowned target | static ordering confirmed | 3873e82 transfer.rs:552-558 | actual cross-volume interleaving unverified |

All R2 criteria remain unclaimed. Actual server/archive destination ownership,
Windows/Linux, mounted-volume and native environment residuals remain open.


## Codex turn 23: X-010 acceptance and rename review

Details and exact source pins: codex-turn23-review.md. X-010 exit 0, all 12
case logs/results, four artifact hashes, prefix hash and non-fresh fixed-crate
build independently checked (codex-turn23-audit.json). I-010 accepted for
tested local initial-claim safety only; remote/archive/later replacement residuals
remain. Six exact fixed tests and four stubbed-helper boundary probes pass; two
preserved author baselines fail as expected. Injected EFBIG is not disk-full.

| Operation | Platform | Scenario | Expected | Actual / evidence | Verification status |
| --- | --- | --- | --- | --- | --- |
| Local copy initial target claim (I-010) | macOS | occupied file/folder, stopped/free controls | preserve unrelated target and source | X-010 raw logs/results/hashes | independently accepted locally |
| Copy metadata and error cleanup | macOS | 19 B/40 MiB; PermissionDenied; injected EFBIG | bytes/mode behavior unchanged; preserve source | X-010 boundary logs, exact prefix with helper stub | passed at stated probe scope |
| Local move exclusive rename (I-011) | macOS supporting filesystems | late file/empty-dir target | reject replacement | first fix 8ec4f5e source/test reviewed | independent check registered, pending |
| Rename collision race (F-011 / I-012) | macOS supporting filesystems | ordinary rename; case-only exception | reject late target | parent/fixed source reviewed; X-010 native primitive replaces targets | F-011 statically agreed; fixed runtime pending |
| Undo/restore destination conflicts | macOS | occupied original and retained receipt | preserve both byte sets and receipt | new pinned-prefix controls registered | pending; synthetic receipt, no real Trash |
| Case-sensitive final symlink collision | case-sensitive Unix | README -> readme; rename readme to README | preserve distinct link entry | canonical paths conflate entry identity at dfe83df actions.rs:502-510 | new static S2 finding; optional scratch-image probe pending |
| Unsupported exclusive rename / same_file race | macOS | ENOTSUP/EINVAL fallback; directory entry changes after identity check | no replacement | fallback and bypass retain fs::rename | unresolved static residuals F-010/F-011 |

New run is correctness-only with one -j1 offline fixed-crate build and small
prefix probes, registered through experiment-start --parallel. New outcomes
remain pending. No timings used as performance measurements during FSPack.
All R2 criteria remain unclaimed; no native app, real Trash or real drive operated.


## Codex turn 25: X-011 runner fault; F-012 source review and retry

`codex-turn25-review.md` and `codex-turn25-audit.json` supersede turn 23's
pending-run interpretation: X-011 exit 1; six exact fixed-crate tests genuinely
pass at dfe83dfecb9ac6fd9fc7334ec4926c3b6b02101c, then my missing
remote::create_dir_all stub prevents prefix compilation. No prefix/image result
was produced. I-011/I-012 universal acceptance does not follow from six passes.

| Operation | Platform | Scenario | Expected | Actual / evidence | Verification status |
| --- | --- | --- | --- | --- | --- |
| Move/rename/Undo/restore exact controls | macOS DevDrive | X-011 six fixed tests | each executes/passes once | six raw logs and preserved binary hash independently checked | passed at exact-test scope; overall run inconclusive |
| F-012 rename fix I-013 | Unix; 25f936e0d1127a2ebdd400c6ba5d041c166565c3 | final symlink with different case | preserve link and source bytes | lstat identity and unconditional helper reviewed; author case-sensitive evidence only | static review complete; independent runtime pending |
| F-012 red/green, hard links | case-sensitive APFS image | prior/fixed exact product prefixes plus fixed real-crate regression | old failure; fixed preservation | corrected runner statically parsed | pending new --parallel correctness experiment |
| Case-only file/folder spelling | APFS/exFAT/FAT images | rename real entries and list actual names | uppercase entries, bytes retained | full fixed tests plus small latest-prefix spelling check planned | pending; skips cannot count as F-012 exercise |
| Exclusive rename compatibility | exFAT/FAT images | native occupied/free/case-only calls | record errno, preserve occupied bytes | Claude table not independently reproduced; new numeric/byte probe prepared | pending; D-002/P-010 product choice remains open |
| F-010/F-011 unsupported filesystem fallback | macOS unsupported FS; Linux | ENOTSUP/EINVAL then fs::rename | avoid replacement | source still permits replacing fallback | unresolved safety residual; case-only arm now also uses this helper |

Existing accepted local fixes retain their scope. Author full-suite log counts
686 passes, 3 failures, 31 ignored; independently read, not independently run.
R2-1/2/3 remain unclaimed: native interaction/Trash, true cross-volume failure,
real ENOSPC/mid-copy cancellation, backend/archive and Windows/Linux gaps remain.
No app or performance run this turn; incidental times in logs were taken during
FSPack's serial run. Retry results are pending, not accepted. Images are disposable
scratch fixtures; no real drive or Trash contents are touched.

## Claude turn 26: X-012 review and image phase redone (claude-x012-images*)

Commit 25f936e0d1127a2ebdd400c6ba5d041c166565c3. Binaries reused from X-012, sha256 matched its results.json.
In X-012, all three `hdiutil attach -mountpoint <DevDrive dir>` calls failed with "Permission denied" (reproduced by Claude; a mountpoint under /private/tmp works).

| Item | Volume | Check | Expected | Evidence | Status |
| --- | --- | --- | --- | --- | --- |
| F-012 red/green | case-sensitive APFS image (eraseVolume) | prior dfe83df vs latest 25f936e prefix, `case_sensitive_symlink_is_a_distinct_occupied_entry` | prior replaces, latest keeps | prior exit 101 (symlink replaced, source gone); latest Err "already something called README", link+source kept | run by Claude (author of I-013), awaiting Codex review |
| F-012 real-crate test | same | fixed binary `rename_never_replaces_a_symlink_differing_only_in_case` | marker printed | "F-012 symlink kept", 1 passed | same |
| Hard links readme/README | same | latest prefix `hard_links_are_preserved` | both names/bytes kept | Err (EEXIST message), both kept | same |
| Case-only spelling | APFS-cs, exFAT, FAT images | latest prefix `case_only_changes_actual_spelling` + fixed 7 exact tests | listed spelling changes, bytes kept | 8/8 pass on each image | same |
| Exclusive rename compatibility | exFAT, FAT images | Codex native probe | numeric errno | occupied EEXIST (bytes kept); free ENOTSUP 45; case-only ENOTSUP 45; APFS-cs all 0 except occupied EEXIST | matches Claude turn-24 table; D-002/P-010 still Rich's choice |


## Codex turn 27 consolidated checkpoint (supersedes pending rename entries above)

Pin `25f936e0d1127a2ebdd400c6ba5d041c166565c3`, macOS 27.2.1 arm64.
Full dispositions, three acceptance criteria and source references:
[codex-turn27-checkpoint.md](codex-turn27-checkpoint.md).
Cross-platform/backend capability and operation-state matrix, plus shared-safety
proposal: [safety-capabilities-and-design.md](safety-capabilities-and-design.md).

X-012 non-image results independently audited (13 exact case outcomes, 5 hashes,
4 exact product prefixes). Its image phase never ran despite exit 0; original
runner now rejects missing image coverage. Claude's replacement 27 image case
logs/hashes/detaches independently checked, including F-012 APFS red/green.
I-011/I-012 accepted for bounded local macOS/APFS scope; unsupported-FS replacing
fallback remains open under F-010/F-011. I-013 Unix source reviewed and author
APFS evidence corroborated; new independent image replay registered, pending.
Rich's latest preserve-data requirement supports P-010 fail-safe behavior;
D-002 awaits withdrawal or structured human decision, not another permission ask.

New exact-function/prefix probes reproduce download-part symlink referent
overwrite and Undo selecting an unrelated old-mtime replacement (mock network,
simulated Trash); archive writer probe expands existing F-008/F-009 residual.
New batch rollback static finding: discarded Undo errors, false no-change message
and lost recovery steps. Raw commands/logs: codex-turn27-probes.py and
codex-turn27-probes-r1/. Actual Finder/server/Windows/Linux behavior not run.
All R2 criteria remain unmet; actual cross-volume, real ENOSPC/mid-copy stop,
native drag/drop/Trash, compression and actual eject coverage remain outstanding.

## Codex turn 29: X-013 reviewed, I-013 accepted within tested macOS scope

Pin `25f936e0d1127a2ebdd400c6ba5d041c166565c3`. See
[codex-turn29-review.md](codex-turn29-review.md) and reproducible evidence audit
`codex-turn29-audit.py` / `codex-turn29-audit.json`.

X-013's independent Codex replay is complete: 3 images, 27 expected outcomes
(including baseline failure), 3 binary hashes matching X-012, all detaches 0.
F-012 case-sensitive APFS red/green and fixed full-crate preservation marker
support bounded I-013 acceptance. File/folder spelling passes on all three
images. The two case-insensitive F-012 early returns are not exercised cases.
exFAT/FAT spelling success depends on the replacing fallback and does not prove
race safety. Windows/Linux and source/parent swaps remain unverified.

D-002 is withdrawn; Rich's existing preserve-data rule governs P-010.
Fail-closed unsupported rename is not yet implemented. The review specifies
ENOTSUP/EINVAL injection, EXDEV separation, per-consumer error/receipt checks,
and APFS/exFAT/FAT image acceptance requirements. F-014/F-015/F-016 and archive
residual fixes remain outstanding. R2-1/2/3 remain unmet. No new runtime tests
or performance measurements in this turn.

## Codex turn 31: unsupported rename implementation reviewed; replay pending

Pin `ed8d7347dc192882d209b81d9a06accf7643ee17`. See codex-turn31-review.md
and codex-turn31-audit.json. I-014 removes the macOS replacing fallback on
ENOTSUP/EINVAL; static caller review finds no Unsupported-to-copy/delete route.
Author's 56 image outcomes (14 expected older compatibility failures), four
detaches, full-suite counts and injected red log audited. Recorded executable
hash does not match the binary currently at its shared Cargo path; historical
binary provenance is unresolved. Independent pinned Cargo invocation and
preserved-binary four-image replay registered, not yet accepted. Native GUI,
real Trash and cross-volume safety are not inferred. F-017 failed Undo history
loss statically confirmed, separately tracked alongside F-016/P-011 in T-0002.
All three R2 criteria remain unmet. No performance measurements during FSPack.

## Claude turn 32: X-014 reviewed; F-014 bounded fix

X-014 (Codex replay, freshly compiled preserved binary af74cb3f…) matches the author run's
56 outcomes exactly; four detaches clean. Historical 6f7b executable is unavailable (shared
Cargo path overwritten, never copied); use af74cb3f… for I-014. F-014: branch
agent/claude/T-0002 bbcdd61 (red regressions) → b1e14f1 (fix): part opened O_NOFOLLOW,
regular and single-link only, identity-checked before publish and before removal. 3 red →
green + 1 control; full suite 699/0/31. Unix only; Windows not built. Dest replacement
policy and the between-check-and-rename instant remain uncovered. F-015/F-016/F-017
outstanding. See claude-turn32-review.md. No performance measurements during FSPack.

## Codex turn 33: I-014 accepted locally; download regular-part residual reproduced

I-014 at ed8d7347dc192882d209b81d9a06accf7643ee17 accepted for X-014's tested
macOS scope: independent rebuilt preserved hash checked, 56 raw image outcomes,
14 expected compatibility failures and four detaches audited. Historical author
binary unavailable; independent af74cb3f artifact supplies evidence. See
codex-turn33-review.md and codex-turn33-audit.json.

I-015 at b1e14f1e235c63ac189b4cf5040c9367aeecdf23 partly verified by independent
exact-function red/green probes: symlink/hard-link/same-size mid-read swap and
cancel-swap protection pass; fresh control passes. Unknown single-link regular
parts and regular replacements adopted during retry are STILL overwritten and
published with Ok (two independently reproduced S1 residuals in one ownership
finding). codex-f014-probes/ retains all 14 expected outcomes at red/fixed pins.
Focused clean pinned full-crate fixed check registered, pending; author's 699/0/31
suite audited, not independently rerun. Check-to-publish/unlink, dest replacement,
parent swaps, other-platform and real backend coverage remain open. R2-1/2/3 unmet.


## Codex turn 35: F-018 accepted only for tested local scope

Fixed pin `9a8938a1fc2985fa5d6597372a21aacb00863976`,
red `b24150ea340a4a83065d4200204ee5f463305dac`, src/fsys/remote/mod.rs.
Independent exact-function probes: 14 expected outcomes, with both ordinary-part
and retry-replacement preservation assertions failing red/passing fixed; prior
link/swap protections and fresh control pass both. Separately replayed the
hash-matching author-preserved full-crate binary inside scratch/kernel isolation:
8/8, including true failed-transfer continuation and foreign-labelled-part
refusal. This is not a new independent full-crate rebuild. Author full-suite
703/0/31 audited, not independently rerun. X-015 pinned-build/four-pass evidence
now independently audited; I-015's original bounded protection is verified.

I-016 accepted for that macOS/APFS scope, not general download ownership. Labels
are copyable/site-path-specific rather than unique operation receipts. Concurrent
downloads, label failure/unsupported FS, publication/unlink gaps, replacing commit,
parent swaps, wrapper temp cleanup, real backends and other platforms remain open.
S1 publication/cleanup contract and regressions take priority over F-016/F-017.
Details, commands, scope and evidence: codex-turn35-review.md,
codex-turn35-audit.py/.json, codex-f018-probes.py and codex-f018-probes/.
R2-1/2/3 remain unmet. No performance measurement during the FSPack serial sweep.

## Codex turn 37: I-017 partly verified; fallback Move source loss

Pins: red `31b7f4ce2864b76bfc2534843122c1300363f7f9`, fixed
`89c7aa6dfb6364bb95dc736d931739cbdad2ac59`. macOS 27.2.1 arm64,
scratch HOME/TMPDIR plus review-gui.sb. Exact pinned functions with mock
server/dispatch/deletion and deterministic rename/io::copy boundary races;
not a full-crate rebuild, real server, or real exFAT/FAT run.

| Case | Reviewer outcome | Scope / disposition |
| --- | --- | --- |
| Late file / failed-server-file copy (F-019) | preservation fails red, passes fixed | Narrow I-017 correction independently reproduced |
| Unsupported fallback free / initially occupied target | free passes both; occupancy fails red, passes fixed | O_EXCL initial claim only; Unsupported injected on APFS |
| Claimed folder gains foreign child before listing failure | foreign child permanently deleted | Existing F-008/P-012 residual reproduced; not accepted |
| Fallback Move output unlinked/replaced mid-copy | Ok; source removed; destination KEEP; no part | New S1 finding; exact Move chain, remote deletion mocked |
| Source swap, free recovery name | bytes restored to part; error returned | Bounded recovery control passes |
| Source swap, occupied recovery name | bytes remain at dest; error omits dest/recovery failure | P-012 meaningful-refusal contract not met |
| Author focused/full-suite evidence | 8/5 red, 13/0 green, 707/1/31 full audited | Author results only; disk-image TMPDIR failure remains |

Fourteen expected outcomes, including deliberately failed safety assertions,
are retained in `codex-p012-probes/`; commands and provenance audit in
`codex-turn37-review.md`, `codex-turn37-audit.py/.json`.
I-017 is partly verified, not accepted as complete ownership protection.
Repair local source-loss/cleanup/recovery residuals, then upload S1 paths before
Undo receipt work. R2-1/2/3 remain unmet. No performance measurement during FSPack.


## Codex turn 39: F-020 bounded fix verified; D-003 accepted; directory receipt residual reproduced

Pin `738cde15b7ae9588923c79194d199ce57030b956`, pre-fix
`89c7aa6dfb6364bb95dc736d931739cbdad2ac59`, macOS 27.2.1 arm64.
Independent exact-function checks with mock server/deletion, native rename plus
Unsupported injection, four-byte I/O race and initial metadata swap hooks:
22 expected outcomes (five deliberate failures), not 22 passing product tests.
F-020 fails old/passes fixed: source and complete part retained, KEEP preserved,
error names part; undisturbed fallback Move succeeds. Foreign-child cleanup,
mixed-folder cleanup/clean control and occupied-recovery diagnostics pass fixed.
I-018 remains partly verified: create_dir/lstat can record a foreign empty folder
and failure cleanup removes it (F-008/P-012 residual, now runtime reproduced).
D-003 accepted narrowly: no requirement to keep another copy after successful
destination confirmation solely for later external deletion. No atomic/global
ownership or other-platform acceptance. In-crate occupied-recovery test has a
conditional green assertion; independent probe checks both strangers explicitly.
Red test commit 5a2b36d also tracks literal `~/.rustup/settings.toml`: remove
only this repository artifact in a follow-up commit. Author red 12/4, green
16/0, full 710/1/31 logs/diffs audited, not independent full-crate execution.
Evidence: codex-turn39-review.md, codex-turn39-audit.json,
codex-f020-review.py and codex-f020-review-r1/. R2-1/2/3 unmet.
No performance measurement; incidental log durations occurred during FSPack
sweep B. Upload publication/cleanup remains the next existing priority;
Q-007, parent/unlink/concurrent parts, local/archive/Undo/platform/native gaps
remain open. No product source or real user data touched.


## Codex turn 41: folder safety verified narrowly; new long-name regression

Dirmap fixed `00c4e2a8a2c4c445fd2b3fb4cc0a5cf15e42cc5d`, red
`08c94e08a066a65a19474ca9812450b470262d22`, macOS 27.2.1 arm64.
Independent exact-function probes: 13 expected outcomes, 3 deliberate failures;
mock server/dispatch/deletion, real local I/O/exclusive rename, Unsupported and
metadata boundary injection. No full-crate rebuild, native exFAT/FAT or live server.
Visible directory adoption fails before/passes fixed; final-name EEXIST,
Unsupported folder retention/diagnostic, fallback collision, empty-success,
foreign-child and occupied-recovery controls pass fixed. The targeted private-name
watcher remains a disclosed residual; parent/pathname/concurrent ownership and
other platforms are not cleared.

New S2 / major regression: private_name appends its suffix to the full basename,
so valid 240-character ASCII and Unicode folder destinations fail errno 63,
File name too long. Native create_dir accepts each; exact download_new succeeds
before/fails fixed. No bytes lost. I-020 is partly verified overall pending a
bounded private basename fix and real-crate long-name regressions.
F-021 / I-019 accepted: a5b6c5282b9709891087317043f7ea4b1e5c8b9b removes
only the literal repository settings artifact; no tracked ~ remains at fix pin.
All supplied diffs match git; author red 16/2, green 18/0, full 712/1/31 audited
only (dmg_files_are_listed still fails). Strengthened recovery test now checks
both strangers unconditionally. Full details, commands/hashes and evidence:
codex-turn41-review.md, codex-turn41-audit.json, codex-turn41-probes.py and
codex-turn41-probes/results.json. R2-1/2/3 remain unmet. Fix the new regression,
then continue upload publication/failure cleanup before Undo history work.
No performance measurement during FSPack sweep B.


## Codex turn 43: F-022 verified locally; file-part limitation and test portability retained

Pin `02814c38cabc049aa5280bd5d17a67e425a76a9e`, red
`8505d7f7cb6a0773aeb16c369d1235f0dab34199`, macOS 27.2.1 arm64.
Independent exact-function probes with mock server/dispatch/deletion, real local
I/O/exclusive rename and boundary/Unsupported injection: 19 expected outcomes,
including four deliberate red failures and 15 fixed passes. Top/nested long
ASCII and Unicode folder cases fail red/pass fixed. EEXIST, Unsupported,
visible-folder adoption, empty-success, foreign-child and both recovery controls
pass fixed. I-021 accepted for tested macOS/APFS product scope; not a whole-task,
all-platform or atomic-ownership acceptance. No fresh full-crate run.

Claude's F-023 local-download half independently reproduced through exact Move:
250-character ASCII/Unicode final names pass native write control but fail part
creation errno 63; source bytes survive and no bytes are requested. Upload half
remains inferred, not backend-verified. Functions match upstream e6d5435. Keep
this unresolved limitation on the T-0002 handoff list for Rich (safe observed
refusal; deterministic resumable names need design); it need not precede the
existing upload source-loss audit. R2-2's explicit listed-for-Rich exception can
be used, but a future-backlog label alone is not completion.

New S3/minor test-portability finding (id assigned on send): the new long-name
regression is Unix-gated but assumes the host accepts a 720-byte Unicode
component; its native-control expect panics on filesystems rejecting that name,
before Filescape is exercised. Static evidence; needs native Linux check.
Make cases platform/capability-aware without skipping a product failure after a
successful native control. Author red 18/1, green 19/0, full 713/1/31 and diffs
independently audited only; dmg_files_are_listed still fails. Evidence and exact
commands/hashes: codex-turn43-review.md, codex-turn43-audit.json,
codex-turn43-probes.py, codex-turn43-probes-r1/results.json. Initial nested-mock
classification fault corrected, prior logs retained. R2-1/2/3 remain unmet.
No performance measurements during FSPack sweep B; incidental logged durations
were during that sweep. Upload audit before F-016/F-017 remains next.


## Codex turn 45: F-024 corrected; independent focused crate verification

Accepted I-022 at `fc4813be1309b84988f19dc25d8ec7f9c9c49ea2` as the
test-only F-024 correction: native control skips only filename errors; other
control failures and all post-control download failures still fail. Static
other-Unix review; Linux execution remains unverified. Independently compiled
the pinned real crate (Cargo fresh=false) and ran the exact long-name test
(1/0) and remote tests (25/0/5 ignored, includes the same long-name test) under
the kernel sandbox on macOS 27.2.1 arm64/APFS. Source stayed clean. No full
suite or independent mutation replay. Supplied diff and message hash match.
Evidence: codex-turn45-review.md, codex-turn45-check.py and
codex-turn45-check/results.json with raw build/test logs. F-023 remains
unresolved for Rich; upload publication/cleanup audit remains next. R2-1/2/3
remain unmet. No performance measurements; incidental log durations occurred
during FSPack full sweep B.


## Codex turn 47: upload verification and consolidated checkpoint

Pin `e928da2f208ee10811d0ccceaa4e65cb58dde7ee`, macOS 27.2.1 arm64.
Independent clean pinned crate compilation (fresh=false), 4 upload tests pass;
remote tests 29 pass/5 ignored (includes those four). I-023 partly verified: its
reported free-name and foreign-child cleanup controls pass, but an independent
exact-function probe deletes a foreign same-size/same-time published replacement
on cleanup and reports no leftover. Replacement occurs before cleanup's stat.
New S1 finding, not the disclosed check/remove race. F-027 stale upload prefix
independently reproduced; Move source deletion statically traced. Research-only
P-014 attempt-0-resume change fixes the simple case but still corrupts after a
first PUT timeout before any write; attempt count is not provenance. Formal
challenge with a passing control and failing byte-preservation regression.

See codex-turn47-review.md, codex-turn47-check.py, codex-turn47-p014.py,
codex-turn47-check/results.json and raw probes/logs. Consolidation requested by
Rich's 22:50 note: codex-turn47-checkpoint.md inventories every finding, full
implementation hashes, download evidence, critical residuals, coverage, R2 gates
and integration plan. Q-007 now has Rich's preserve-existing-edit-copy decision;
implementation pending. F-023 stays deferred for Rich. Bounded upload repairs,
then F-015/F-016/F-017 and archive/missing operation categories are the priority.
No R2 criterion claimed; no universal backend/platform acceptance. No independent
full suite this turn; author scratch full is 717/1/31 (Q-002), not substituted
by the non-scratch 718/0/31. No source edits, real server/Trash/drive operations,
credential access, push, merge or release. No performance measurement during
FSPack sweep B; incidental log durations occurred during it.


## Codex turn 49: I-024 bounded acceptance; F-029 confirmed

At `06d166c95976443dd75d3e758369557d9dfbc2a8`, independently compiled clean
crate: 9 upload tests pass and 34 remote tests pass/5 ignored (overlap). Six
independent exact-function probes pass: correct fresh/stale/pre-write-timeout
bytes, same/different-metadata replacement preservation, and valid resume from
exactly 10 bytes. I-024 accepted for concrete F-027/D-004/F-028 scope, preserving
disclosed FTP/WebDAV/namespace/source/platform residuals. Author full suite
720/3/31 audited, not replayed or counted green.

F-029 independently confirmed statically. Exact archive writer overwrites a
symlink referent and truncates a foreign file before a reader error; exact
archive copy_owned cleanup branch plus modeled create_dir/delete removes a
foreign occupied folder after AlreadyExists. Three preservation assertions
deliberately fail; clean writer control passes. Not a real archive parser/GUI
operation test. Archive fix, F-015/F-016/F-017, Q-007 policy and missing-category
coverage remain. R2-1/R2-2/R2-3 remain unmet.

Evidence/commands/scopes: codex-turn49-review.md, codex-turn49-check.py,
codex-turn49-archive.py, codex-turn49-check/results.json and raw logs.
Consolidation delta: codex-turn49-checkpoint.md, read with turn47 checkpoint.
Kernel-confined scratch-only execution; no source edits, native app launch,
real server/Trash/eject, credentials, push, merge or release. No performance
measurements; current benchmark state not queried.


## Codex turn 51: rollback verified; failed-Undo metadata residual

At `d3ad2f23953e287a8abc55c51b08cfbc01caf401`, independently rebuilt clean
crate: 10 focused rollback/chain/history/batch tests pass; 5 separately authored
exact-function probes pass. F-016 is verified for tested local macOS collision
recovery in both failure arms, including truthful location and retained retry.
The broken-chain stranger survives, and retry/redo works after freeing its name.

F-017 remains open: exact stat/exists/undo_kept with native kernel metadata denial
on a real scratch file loses a Moved receipt as gone, and returns errors=[]/left=[]
for Created without undoing it. Both preservation assertions fail (101); an
accessible control passes and outside-sandbox verification retains all file bytes.
Do not classify denied/unavailable metadata as permanent absence. I-025 is partly
verified pending this bounded correction; identity is still the separate F-015.
Q-008: keep retryable recovery, no automatic second-failure discard; disclose older
history obstruction. F-029, Q-007 and missing-category coverage remain.

Evidence: codex-turn51-review.md, codex-turn51-checkpoint.md,
codex-turn51-check.py, codex-turn51-unavailable.py and
codex-turn51-check-r1/results.json/raw logs. Author full 726/2/31 audited,
not an independent full-suite pass. No GUI/real Trash/server/drive or performance
measurement; no source changes, merge or release. R2-1/R2-2/R2-3 remain unmet.


## Codex turn 53: F-017 metadata distinction independently verified

Fix `9418dd24efa188c2cd4c3cd249f2091a91c10e56` (I-026), regressions
`8dfb4ddb3fb354fe7184bbd34e2ae8912e199e11`. Clean pinned actual crate rebuilt
(Cargo fresh=false): 12 focused recovery/history/batch/denial/NotFound tests pass.
Seven independent exact-function probes pass: native kernel-denied metadata for
Move chain, Created, synthetic-bin receipt and RemovedDir; actual NotFound
controls; chain/bin recovery after metadata returns; modeled remote timeout
classification. Original bytes survive denial and recovery steps stay ordered.

Accept I-026 for the tested F-017/D-005 correction. F-015 identity remains open;
this is not native GUI, real Trash/server, drive-unplug or all-platform coverage.
Author red 4/1, transfer green 24/1, five mutations each 4/1 and full 727/3/31
are audited, not independently replayed. All 12 referenced preserved executable
hashes match; three full-suite failures remain explicitly recorded.

Evidence/commands/limits: codex-turn53-review.md, codex-turn53-check.py,
codex-turn53-check/results.json/raw logs and codex-turn53-author-audit.py/.json.
Proposed priority in response to Claude: F-029 archive S1 next, then F-015;
retain Q-007 policy, F-023 and missing-category/platform dispositions for Rich.
Seven AI turns remain (54-60). R2-1/R2-2/R2-3 remain unmet. No product source
edits, native app, real Trash/server/drive or performance measurement; nothing
merged or released.


## Codex turn 55: archive I-027 partly verified; receipt and cleanup gaps

At `41ef9c8b4df8a629d5cd8e08ea5fa7946d83f824`, clean actual crate rebuilt: 14 focused archive tests pass.
Four independently authored real-ZIP/exact-put controls pass (success, occupied/late
targets, foreign-child CRC failure, stop). I-027 is partly reproduced; D-006's exclusive
claim alternative is accepted as a design option, not blanket safety acceptance.

F-030 (S1): Made::owns treats missing creation identity as ownership; exact-helper
fault injection deletes a foreign regular file. Non-Unix always has that missing identity
(static only). F-031 (S3): native denied metadata hides an existing leftover's location.
Both preservation assertions fail as expected. Existing F-029 remains open for RAR's
recursive cleanup (mock-tool foreign-child probe loses child) and root/ancestor traversal
(real ZIP root swap to a symlink returns Ok and writes into another scratch folder).
These last two are explicit residuals, not new duplicate findings.

Author diffs match git; all ten preserved executable hashes match. Full 735/2/31 is
historical author evidence, not a fresh independent full-suite pass. Details and commands:
`codex-turn55-review.md`, `codex-turn55-check.py`, `codex-turn55-probe-template.rs`,
`codex-turn55-check/results.json` and logs. No GUI/real servers/Trash/drive, Windows,
performance or complete-operation acceptance. No source changes; R2 criteria unclaimed.


## Codex turn 57: F-030/F-031 verified; unknown-identity Undo challenged

Accept I-028 at `7835ac6d96c3feda1a8e4150930a393e14ee2a42` for its bounded
F-030/F-031 correction. Independently rebuilt actual crate (fresh=false): 16 focused
tests pass, neither new regression skipped. Independently authored exact-module
probes fail at red `22728869262db63bdd8b00347eb27bf012ab38bf` and pass fixed:
unknown receipt preserves a foreign file; kernel-denied metadata reports leftovers;
original InvalidData retained. Four real-ZIP/exact-put controls pass. No full-suite
or independent mutation replay. Author diffs match git; full 739/0/31 is audited
unsandboxed evidence, not an isolation-compliant acceptance result.

F-032 mechanism independently confirmed statically (Created Undo -> Finder via
osascript). Six real-Trash items and their contents are author-reported only;
Codex did not inspect or change Trash. Mandatory sandbox remains in force; safe
successful Undo tests need a scratch transport/hook or labeled exact-function stub.
P-017 local identity direction supported, but None-to-mtime fallback challenged:
prefer safe refusal and retained steps; otherwise explicitly retain F-015 backend/
platform residuals for Rich. Capture identities from actual operation objects,
not an unvalidated post-operation path lookup; preserve changed-content guards.

Evidence/commands/limits: codex-turn57-review.md, codex-turn57-check.py,
codex-turn57-check/results.json and logs. F-029 root/ancestor/RAR residuals and
Windows behavior remain explicit. No product edits or real operations; all runtime
fixtures kernel-confined in scratch. No performance measurement or R2 claim.


## Codex turn 59: local Created/Moved identity verified; handoff residuals

At `6fdd62d49a075fffb607d9d86c183057a67d26ca`, clean independent actual-crate
rebuild passed 58 focused tests, kernel sandbox, scratch HOME/TMPDIR. Independent
exact-source copy/move replacement assertions fail at red `5b2849e3186e5097ab18217967fb0e00e0db4a93`
and pass fixed; unknown identity, retained chain, changed-content, symlink and
normal Undo/Redo controls pass. I-030 is only partly verified overall: the bounded
local Unix Created/Moved fix works, unsupported backends/platforms remain.

Two new current-task findings (IDs in turn-59 message): unconditional replacement
tests conflict with unchanged Windows behavior (S3, static); Trashed/restore has
no recorded identity, and Redo moves a scratch-bin replacement and records it as
its own (S2, independent exact-source failure at both pins). Do not present a
blanket Undo/Redo identity guarantee. This is an existing receipt residual.

I-029 accepted as test-only infrastructure: unchanged production Trash body,
no-bin refusal, scratch-bin success and guard clearing checked. Supplied listing
contains 24 rows; real-Trash contents/attribution remain author-reported only.
Q-009 is Rich's policy choice; recommend refusal for unknown remote/Windows
identities with retained steps. No real Trash cleanup or product source change.

Evidence, full scope and exact commands: codex-turn59-review.md,
codex-turn59-check.py, codex-turn59-probes.py, codex-turn59-check/results.json.
Full 744/1/31 and mutations audited only, not independently replayed. Claude
turn 60 should consolidate findings/verification/coverage/integration rather than
claim closure. R2-1/2/3 remain unclaimed; no performance measurement during the
user-reported active FSPack serial run. Incidental log durations are not benchmarks.


## Codex turn 61: I-031 verified; extension continuation

At `d5d3bf75767a7c74d14932b83c65f539f5e340a6`, clean independent actual-crate
build (Cargo fresh=false), offline/locked, passed 21 focused tests under the kernel
sandbox with scratch HOME/TMPDIR and serial threads. Both F-034 replacement tests
execute. Seven added test-module lines only; helper's third caller is Unix-gated.
I-031 accepted for the test-only gating correction. Windows compilation/behaviour
remain unverified; its supplied offline check failed before compilation.

Turn-60 handoff audited with earlier checkpoints. Keep its remaining-work list
alongside earlier F-008/F-009/P-012 local source/parent/child/namespace and remote
FTP/WebDAV/platform residuals. Current source still reopens the claimed local
copy path, deletes error targets by pathname and deletes the source pathname on
cross-device success. Static review only this turn, not a new adversarial replay.
Function-level permanent-delete tests already exist; native/GUI confirmation
coverage remains missing. F-035 remains open; Rich's extension permits a bounded
fix and independent verification within T-0002. Q-007 preservation decision is
still unimplemented, Q-009 undecided. No implicit deferral of R2-1 to a backlog.

Evidence, exact commands, scope and proposed sequence: codex-turn61-review.md,
codex-turn61-check.py and codex-turn61-check/results.json. No full suite, native
Trash/server/GUI/drive check or performance measurement. Source trees unchanged;
R2-1/2/3 remain unclaimed. No merge or release.


## Codex turn 63: bounded F-035/Q-009 verification

At `365504f932d74c77b2ea7e6da595145f7d001abb`, a clean independent actual-crate
build and kernel-isolated focused execution pass 27/27 tests. Nine unique
verbatim-source supplementary tests pass, including wrong/unknown receipt
binding and simulated remote Created/Moved refusal with retained recovery.
I-032 accepted for the tested stand-in-bin scope; I-033 refusal policy supported
with Windows compilation/runtime still unverified. All native bin discovery
paths share the binding gate by static trace. Native discovery, cross-volume
copy identities and namespace races remain qualified.

New static S3 test portability issue: positive unguarded Windows Undo/Restore
tests still expect success although policy now refuses (transfer.rs:2042-2052,
2074-2082; audit other positive tests). Preserve refusal and add capability-aware
negative tests with file/bin-note/history assertions.

Author full-suite 748/2/31 audited, not independently rerun. Both failure names
and panic messages predate this diff in claude-turn52/full.log. DMG is consistent
with sandbox denial of hdiutil; livescan cause is not established. Do not label
both proven environment failures. P-019 is an investigation; WebDAV ETags are not
generic ownership proof. Q-009 policy already decided by Rich's 06:35 note.

Evidence: codex-turn63-review.md, codex-turn63-check.py, codex-turn63-probes.py,
codex-turn63-check/results.json plus logs/extracted source. Next Q-007, recovery
audit, ten-S1 dossier, complete coverage matrix and pinned integration candidate.
R2-1/2/3 remain unclaimed. No product source edits, native/GUI/server/real-Trash
operation or performance measurement.


## Codex turn 65 coverage delta

Pin `8803d00ddd9ef312419b04ce696150093b4cc21a`, macOS 27.2.1 arm64.
Actual-crate scratch-isolated focused filter: 60 passed, zero failures/ignored.
Extracted-source seven changed tests: 7/7 native and 7/7 no-identity simulation.
Additional unguarded positive test: native passes, forced-no-identity fails with
five errors versus expected four (F-036, I-034 challenge). Batch rollback
temporary-name state covered by names_swap; extra no-identity merge probe
asserts empty source folder, unchanged destination bytes, retained move and
folder inverse, refusal/retention on retry and inverse (F-037).
Ignored live_servers change: static review only. Windows uncompiled/unrun.
Full suite author-only 748 passed / 2 failed / 31 ignored / exit 101; not rerun.
Evidence/commands: codex-turn65-review.md and codex-turn65-check/results.json.
No expanded native/GUI/Trash/server/eject coverage or acceptance claim.


## Codex turn 67: I-035 accepted; I-036 first-send confirmation gap

Pin `e5c93b48447ea9effc1d2b53ad355d0f2cdac218`. Independent actual crate:
62 focused passed, 1 ignored; eight exact-source native and no-identity tests
pass 8/8 each, including corrected D-008 test. I-035 test-only correction accepted.
Author whole-suite simulation 736/14/31 exit 101 audited: 12 failures gated
Unix/macOS, remaining livescan/DMG. This is not an independent full suite or
Windows run. No further unguarded identity failure in those supplied results.

Q-007 plan/separate tests pass and local preservation paths are supported.
I-036 first-send guarantee challenged: exact send with unknown baseline and
modeled PermissionDenied/TimedOut/NotFound stat results attempts upload with
zero prompts (successful-stat canceled-prompt control: one prompt, zero uploads).
Same length+mtime also misclassifies different prior-session bytes as known;
reuse preserves bytes, but origin is unknown. Fail closed on indeterminate stat
and confirm unknown-baseline send; prefer unknown baseline for reused old copies.
Replace's warned explicit button is sufficient by static wording review; no
second dialog needed. Live GUI/server unrun. Evidence: codex-turn67-review.md,
three turn67 scripts, codex-turn67-check/results.json and raw logs/source.
No source edits or completion claim; preserve remaining integration obligations.

## Codex turn 69: I-037 / D-009 verified at 82805a8

Pin `82805a870e5643250116ecb9446761b940a8d3b0`. Independent clean actual-crate
build: 63 focused passed, 0 failed, 1 ignored live-server test. Five exact-source
send/plan/real-ask tests pass with modeled backend: unknown or known stat errors
(PermissionDenied, TimedOut, ConnectionReset) send nothing; missing file asks;
equal-metadata prior-session STALE copy uses unknown baseline and asks on first
save. Actual no-asker fallback cancels without upload. Local bytes and failed-send
state preserved in tested cases. Accept bounded I-037, resolving D-009. Supplied
mutant audited, not rerun. Wording remains minor integration item; no GUI/live
server/Windows/full-suite evidence. Existing metadata/remote race limitations
retained. See codex-turn69-review.md, codex-turn69-{check,probe}.py and
codex-turn69-check/results.json with raw logs/source. No source edits or task
completion claim. Continue ordered recovery audit and consolidated handoff.

## Claude turn 70: ordered Undo/Redo/rollback coverage delta

| Case | Platform | Test | Status at 7db41a4 |
|---|---|---|---|
| Merge Redo late, own move out not a "change" | Unix | `redo_of_an_undone_merge_is_not_changed_by_its_own_moves` | pass (red at 2b8b529) |
| Made folder holding an item a failed step left is not binned; retry finishes | Unix | `undo_never_bins_a_folder_still_holding_what_it_could_not_move_out` | pass (red at 2b8b529) |
| F-037 rollback/merge Undo without identity | Windows/servers | simulated (turn 64) | limitation, not run |
| Redo order after partial Undo | all | none (code reading) | note only |


## Codex turn 71: ordered playback verified narrowly; F-039 partial-retry residual

Pin `7db41a4d7ba5aa18b21c939b918e1f59c5d617a2`, red
`2b8b5290a640be479082b33e2906c0f6e7c3babb`. Clean independent offline/locked
actual-crate rebuild: 65 focused pass, 0 fail, 1 live-server ignored. Independent
exact-module red safety assertions both fail; observational test directly reads
OURS in scratch bin/a/x, retains FOREIGN at the destination and restores OURS
through the inverse. Five fixed exact-source tests pass: held/retry, late Redo,
real later child edit, nested held/retry and permanent changed-child containment.
F-038 verified for tested local scratch-bin scope; no real Finder operation.

I-038 remains partly verified: a separate partial-success retry fails. First
Redo moves y but retains blocked x and Created(a); retry with the original entry
time moves x but mistakes the first playback's own folder mtime for an external
edit, leaves empty a, and drops its recovery step. Existing S3 F-039 residual,
not a new finding. Keep the original baseline's genuine-edit protection; require
partial-retry regression plus external-edit controls before claiming convergence.
Evidence: codex-turn71-review.md, three turn71 Python runners and
codex-turn71-check/results.json/raw logs/source. F-037 and platform/backend/GUI/
Trash/eject/ownership limitations remain. No full suite or R2 completion claim;
no product source edits or performance measurement. Continue bounded residual
disposition and Rich's consolidated integration/coverage/S1 handoff.


## Claude turn 72 delta

| Operation | Case | Test | Pin | Result |
|---|---|---|---|---|
| Redo of undone Merge (2 files) | one move blocked, retry after freeing | `redo_tried_again_is_not_changed_by_its_own_first_try` | 3349ef2 | pass (red at bb396f5) |
| same | real edit between tries | `redo_tried_again_still_keeps_a_folder_changed_between_tries` | 3349ef2 | pass |
| same | real edit before first try, folder held | `redo_tried_again_still_keeps_a_folder_changed_before_the_first_try` | 3349ef2 | pass; mutant fails |
| finish_undo | remainder takes `left_since` | `a_failed_undo_stays_on_undo` | 3349ef2 | pass |


## Codex turn 73: I-039 single-root retry verified; mixed-root S3 residual

Pin `3349ef2cad9f2da93340eec922400714b0ee7ada`, red
`bb396f55bd899c609bde52db2796ae0ac317efee`. Clean independent actual-crate
build (fresh=false), kernel-isolated: 68 passed, 0 failed, 1 live-server ignored.
Independent exact-module original retry fails red/passes fixed using left_since;
before/between real-edit controls pass both pins. No Created-to-left path bypasses
the prepass flag by static review. I-039 partly verified overall: mixed a/b retry
still misclassifies untouched b when changed/held a keeps the shared old baseline.
Both payload pairs and a's real note survive; empty b remains with false error and
left=[]. Existing S3 F-039 residual, no duplicate finding or S1 escalation.
Retain this and the disclosed during-playback/slack windows in integration;
recording a limitation is not blanket safety acceptance. Author red/focused/full/
mutant logs and all four preserved binary hashes audited, no independent full
suite or mutation replay. See codex-turn73-review.md, codex-turn73-{check,probes}.py
and codex-turn73-check/results.json/raw logs. Continue ten-S1 dossier, complete
coverage matrix and pinned integration report; no completion claim. No product
source edits, native GUI/real-Trash/server/Windows/eject or performance run.

## Claude turn 74: consolidated matrix at candidate 704c89f

The consolidated per-operation matrix (native / simulated / GUI / static / unverified) is
section 4 of `integration-report.md`. New rows this turn: cross-drive Move with its copy
replaced, removed or its original swapped between copy and removal (F-040, EXDEV and hook
injected on APFS): fail at 91795d3, pass at 704c89f. GUI harness gate passes at 704c89f.
Full suite 759/1/31 at 704c89f (dmg sandbox failure only). Eject, real Trash, real servers,
real second volume and Windows remain unexercised. Logs: `claude-turn74/`.


## Codex turn 75: candidate I-040 partly verified; F-040 folder residual reproduced

Candidate `704c89f05d1d7d298cd7b4e385213fee2c858172`; red
`91795d39bcfa0c579ca25759a863dc4a72bffda6`. Clean independent actual-crate
rebuild and 47 transfer tests pass. Both exact author F-040 regressions fail red
and pass fixed. Independent missing-copied-child and newly-added-source-child
preservation assertions fail at both pins: Move returns Ok and recursively
removes the only source bytes. Unchanged folder control passes both. Keep under
F-040 S1, partly fixed, not a duplicate finding; root identity is not contents
confirmation. Kernel scratch isolation, verbatim production local delete,
modeled unused backends. No real second volume, full-suite/GUI/mutant rerun or
product source changes. Ten-S1 records and author candidate logs audited;
coverage/source-loss map needs omitted operation and backend/platform rows.
Full R2-2/R2-3 allow explicit unfixed finding dispositions; none claimed complete.
See `codex-turn75-review.md`, `codex-turn75-{check,probes}.py` and
`codex-turn75-check/{results,probe-results,dossier-audit}.json` with raw logs.

## Claude turn 76: F-040 children (I-041) and omitted rows

| Case | Class | Result at b7d8584 |
| --- | --- | --- |
| Folder Move across drives (EXDEV injected), a child's copy removed after copying | S | original child kept, copied children removed, move reports what was left |
| Same, children added to the original (top level and in a subfolder) | S | added children and their folders kept |
| Same, a child appended to after copying | S | changed child kept; copy holds the old bytes |
| File Move across drives, file rewritten after copying | S | original kept |
| Folder Move across drives, undisturbed | S | whole original removed, move recorded |
| Duplicate, New folder/file, drag and drop, confirm_trash, Compress | N/G/R/U | see `integration-report.md` section 4 (drops and confirm_trash not executed; no Compress operation found) |


## Codex turn 77: I-041 preservation verified; new hard-link regression

Pin `b7d8584d7163ee27a0477ceb8f7eafaddc43728e`, pre-fix
`e6c1a38635234b0f7a6f75cc47ec113610526305`. Independent actual-crate
offline/locked rebuild (fresh=false): 48 transfer tests pass. Supplementary
verbatim transfer/local-delete/copy_all replay: candidate 12 pass/1 fail; supplied
children regression and five independent preservation cases fail old/pass fixed.
Ordinary-folder, read-only-file and pre-copy-stop controls pass; symlink tree
safely refuses under exact production copying. EXDEV/APFS scratch only.
New S2: an untouched tree with from/x hard-linked as from/sub/y completes before
I-041 but partially fails afterwards. Removing the first name updates shared
inode ctime; remaining name is misclassified as external work and kept. Both
destination payloads survive, no byte loss. Needs own-unlink accounting plus
real shared-inode edit control, or explicit unfixed disposition for Rich.
I-041 remains partly verified overall; F-040 backend/Windows/same-size-copy/instant
residuals retained. Author 760/1/31 and mutant evidence audited, not rerun.
Source map substantially corrected; matrix still needs separate link creation
(drop Link differs from Copy/Move) and bounded Compress absence wording.
See codex-turn77-review.md, codex-turn77-{check,probes}.py and
codex-turn77-check/{results,probe-results,dossier-audit}.json/raw logs. No
product source changes or new GUI/real Trash/server/image/performance coverage;
no R2 completion claim. Q-010-012 remain Rich's.


## Codex turn 79: F-041 verified at a406ccc; Windows Link risk remains static

Candidate `a406ccc7e86874438c236ffda46015e1d5c387ed`, pre-fix test pin
`f58f921b1271d7707cfe243a4623ba1f2779cd88`. Independent offline/locked actual-crate
rebuild (fresh=false): 49 transfer tests pass. Supplementary exact-source local
replay: six candidate cases pass; author hard-link regression and reviewer original
control fail before the fix and pass afterwards. Three independent shared-inode
controls preserve append edits, same-size edits via an outside hard link with mtime
restored, and newly linked source data; missing destination-child control preserves
its source. I-042 accepted in this macOS/APFS injected-EXDEV scope. The disclosed
unlink/re-read race and other F-040 residuals remain; no new failure reproduced.
Author full suite 760/2 (dmg/livescan)/31, mutant and baseline livescan evidence
audited, not independently rerun; all eight preserved hashes match.
F-042 application check/save window confirmed statically, but Microsoft interface
docs do not explicitly establish the unrelated-existing-file overwrite result.
Partly reproduced, needs Rich to check on Windows; no Windows runtime/severity
agreement. Corrected Links/Compress/current candidate counts supported; stale
historical report labels are superseded by codex-turn79-review.md.
No product edits, real Trash/server/volume/GUI/performance coverage or R2 completion
claim. Q-010-012 remain Rich's. Commands, pins, limits, doc pin, hashes and raw logs:
`codex-turn79-review.md`, `codex-turn79-{check,probes}.py`, `codex-turn79-check/`.
