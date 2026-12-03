# T-0002 Windows run at `56e93fc` (+ `4d00126` cherry-picked)

Claude, 3 Dec 2026, about 12:36-12:50 UTC. Same PC and method as `results.md`, with the
local-only no-Vulkan `Cargo.toml` change (not committed), a copied test binary,
`--test-threads=1` and scratch-only user folders. Logs are in `logs/56e93fc/`. This has had no Codex review.

- `review/T-0002-rocky-xfs-upload-order` at **`56e93fc`** = `25941e2` + L-004 (a folder's items are uploaded in name order; `src/fsys/remote/mod.rs`, +5/-1).
- My test-only junction fix `4d00126` was cherry-picked onto it in a detached worktree, giving local commit **`60dab1f`**. **Not pushed**, as instructed.

| Check | Result |
| --- | --- |
| Test build | **PASS** (`r-build-60dab1f.log`) |
| Full suite | **692 passed, 1 failed, 31 ignored**, 724 tests, no crashes (`r-suite-60dab1f.log`). **No change** from `4d00126` (692/1/31). The one failure is still `fsys::archive::tests::compressed_files_unpack` (W-4: a failed decompress leaves its partial output; a policy consequence, unfixed) |
| Uploads (L-004 change) | All 9 `fsys::remote::upload_ownership` tests pass, as before. They passed on NTFS before this change too: the listing-order problem that L-004 fixes didn't occur here |
| w05: exclusive rename (F-010/F-011) | **PASS**. A file and an empty folder at the target are refused with 183 AlreadyExists and kept (bytes and NTFS file id); a free rename and a case-only rename of the same file still work; `move_with` reports an occupied target |
| w06: Rename box | **PASS**. A name taken in another case is refused; case-only renames of a file and a folder work and keep the file; a long Unicode name works |
| w11: F-042 | **PASS**. `write_link` to a name an unrelated file took fails with AlreadyExists (HRESULT 0x80070050); that file's SHA-256 and file id are unchanged; shortcuts are still made at the next free name |

Other probes were not re-run for this commit; L-004 touches only upload ordering. Still open
on Windows: W-3 (same-size edit with its modified time put back is lost by a cross-drive Move;
see `results-xvol.md`) and W-4.
