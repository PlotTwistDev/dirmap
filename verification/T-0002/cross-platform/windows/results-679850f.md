# T-0002 Windows run of Mac `679850f` (W-3 and W-4) on top of `4d00126`

Claude, 3 Dec 2026, about 12:50-13:10 UTC. Same PC and method as `results.md`, with the
local-only no-Vulkan `Cargo.toml` change, a copied test binary, `--test-threads=1` and
scratch-only user folders. Logs are in `logs/679850f/`. This is not an independent review.

## Source

- I read `verification/T-0002/patches/mac-4d00126..679850f.patch` in full first. Then `git am` in a detached worktree at `4d00126` gave local commits `1d31c2d` (W-3, = Mac `c521203`) and `cb57049` (W-4 test-only, = Mac `679850f`).
- `git rev-parse HEAD^{tree}` = **`012faf3f667f48a1d0a56f4c5c15f36405a82a10`**, as expected. The patched code was **not pushed**.
- What the patch does:
  - W-3: where there is no change time (Windows), a cross-drive Move removes an original file only if it reads byte for byte the same as its copy. Otherwise it keeps the file, and also keeps it if either file can't be read.
  - W-4: `compressed_files_unpack` now expects the partial output to be kept, with its location given in the error, where there is no identity. Test-only.

## Results

| Check | Result |
| --- | --- |
| Test build | **PASS** (`m-build-cb57049.log`) |
| Full suite | **699 passed, 0 failed, 31 ignored**, 730 tests, no crashes (`m-suite-cb57049.log`). At `4d00126` it was 692/1/31. The 6 new tests (5 `w3_*` and `w4_a_decompress_never_writes_over_what_is_there`) all pass, and `compressed_files_unpack` now passes. `w4_a_failed_decompress_never_removes_a_replacement` is `cfg(unix)`, so it isn't compiled on Windows |
| **W-4** | **PASS** under the new expectation: the partial output is kept, and the error names where. This is a test change: the product still can't remove the partial output on Windows (no identity, P-019), but it never removes anything by name |
| **W-3, real cross-volume** (probe x01, C: scratch → fresh disposable VHDX `T:`) | **PASS**. The same-size edit with its modified time put back is now kept: "1 item ... was left", the original holds "EDIT DATA", and the copy on T: holds the old "ONLY DATA". The other x01 cases pass too: cross-device detection; the undisturbed folder with hard links moved whole; a child's copy removed during the move (only copy kept); a child added plus a hard-linked file appended to (kept under both names); a single file rewritten (kept) |
| W-3, simulated on one volume (probe w08) | **PASS**, 4 of 4 scenarios |
| w05 (exclusive rename F-010/F-011) | **PASS** |
| w11 (F-042 shortcut) | **PASS** |
| w14 (junction delete, W-2) | **PASS** |
| Other probes (w01-w04, w06, w07, w09, w10, w13, w15-w17, w20) | **PASS** |
| w12, last check | **Probe expectation outdated, not a defect.** In the cross-drive removal phase, a child locked by another program (no sharing) used to make `remove_copied` return an error. Now `same_bytes` can't open it, so it is kept and counted (`Ok(1)`). The locked file `b` is still there with its data, the unlocked `a` was removed, and both copies are on the destination. Nothing is lost, and the move now reports it as "left" instead of failing. The probe's `is_err()` check would need updating |

## Disk

A fresh disposable VHDX, `C:\Users\rsean\filescape-scratch\t0002-vhd-20261203T125455Z\t0002-xvol.vhdx`
(2 GB maximum, NTFS), attached as T: and then detached. Rich accepted both UAC prompts.
The file is kept in the scratch folder, next to the earlier one at
`...\t0002-vhd-20261203T113742Z\`. No other disk was touched.

## Notes for review

- W-3 fix: the comparison reads each remaining file once more, with 64 KiB buffers, only where there is no change time. Large moves on Windows read their originals twice. An edit between the comparison and the removal is still not caught, as the commit message says.
- With this patch, nothing in the Windows suite or probes fails. Still open: Codex review of all the fixes; the W-4 product limitation and Windows identity (P-019); symlinks (no Developer Mode); real servers; GUI.
