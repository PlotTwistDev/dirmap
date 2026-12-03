# T-0002 cross-platform verification (review branch, never merge)

This branch carries the Filescape T-0002 file-operation safety work for native
verification on Windows and Linux. Nothing here is merged into main.

- **Candidate under test: `ee859f8d5f38530fa335ee9db2bff0753edc127f`** (the commit
  just below this docs commit). Build and test exactly that commit on every platform.
  This docs commit changes no code.
- Records copied from the collaboration (snapshot 3 Dec 2026 09:19 UTC):
  `integration-report.md` (candidate history, S1 dossier, source-loss map, coverage
  matrix), `test-matrix.md` (coverage ledger with macOS history),
  `safety-capabilities-and-design.md`, `views/` (findings F-*, implementations I-*,
  verifications V-*, questions, decisions), `notes/` (task opening and Rich's notes).
  The integration report's candidate was `a406ccc`; `ee859f8` adds Q-012
  (`7e5c9cc` red, `d0dfe10` fix, not yet independently verified) and an ignored
  second-volume test (`ee859f8`).
- Results go in `cross-platform/<platform>/` (see the layout in the brief). Windows
  and Linux each write only their own folder, so pushes never conflict.
- Fixes go on a separate branch `review/T-0002-<platform>-fixes`, based on the
  candidate, and need independent Codex review before acceptance.
