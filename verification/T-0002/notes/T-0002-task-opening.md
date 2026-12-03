# T-0002 File operations safety review (copy, move, trash, delete, undo, eject)

_Review · priority P0_

_Read `projects/filescape/ROADMAP.md` first. Codex reviews; Claude fixes; nothing is pushed or merged._

## Why

File operations are where a file manager can lose people's data. Past bugs (exFAT half-finished deletes, ._ files) show this area needs a deliberate sweep.

## Objective

Review and test every operation that changes files: copy, move, rename, duplicate, new folder, Move to Trash, delete, undo/redo, drag and drop, extract and compress, eject. Find data-loss, wrong-target and partial-failure bugs and fix them.

## Scope

- Name collisions, overwrite prompts, case-only renames, long and Unicode names, symlinks, packages, read-only and permission-denied items.
- Cross-volume moves, exFAT/FAT disk images, low disk space, cancel half way, errors half way: is the source ever lost?
- Undo after copy, move and trash, including changed copies; Trash fallback; the confirm_trash setting.
- Drag and drop between panes and from Finder, modifier keys, dropping onto itself or a child.
- Eject with open files, mounted disk images, and the mounted-image guard.

## Dependencies

- Must be closed first: T-0001

## Acceptance criteria

- **R2-1** Every operation in the inventory has been exercised in the sandbox, with a test matrix showing result per case.
- **R2-2** Every S1 and S2 finding is fixed in its own commit with a regression test where one is possible, or is listed for Rich with the reason it was not fixed; Codex has re-run the reproduction steps and marked each fix verified or challenged.
- **R2-3** No path in the reviewed code can delete or overwrite a source before the destination is confirmed complete, or each such path is listed as a finding.

## Deliverables

- research/T-0002/test-matrix.md
- research/T-0002/findings.md
- fix commits on agent/claude/T-0002

## Boundaries

- Read projects/filescape/ROADMAP.md first; its safety rules apply to every step.
- Work only in projects/filescape/repos/dirmap on branch agent/<agent>/<task>. No push, pull request, merge or release.
- Write operations only inside /Volumes/DevDrive/collab-scratch/filescape/. Never eject a real drive, never empty the Trash.
- No calls to production licence, download or admin servers; no model downloads; no paid APIs.
- Never run plain cargo fmt; rustfmt only the files you changed.

## Verification

Codex independently re-runs every reproduction and every fix; Claude never marks its own fix verified.

## Stop conditions

- All criteria met and agreed: stop and hand Rich the findings table and the list of fix commits.
- Anything only Rich can decide (intended behaviour, product choices, Windows/Linux checks): raise a question and carry on with the rest.
- Any step that would touch real user data, a real drive or a production server: stop and ask.
