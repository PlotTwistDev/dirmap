# Windows logs (T-0002)

| Log | What |
| --- | --- |
| `build-1-candidate-vulkan-sdk-missing.log` | Tail of the first build at `ee859f8` (as committed): `llama-cpp-sys-2` needs the Vulkan SDK |
| `build-deviation-no-vulkan.diff` | The one-line, uncommitted `Cargo.toml` change used for every build here |
| `build-candidate-bin-ok.log` | `cargo build` (the app) at `ee859f8` + deviation: **compiles** |
| `build-2-candidate-tests-E0425-E0433.log` | `cargo test --no-run` at `ee859f8` + deviation: **test target does not compile** (transfer.rs:1743-1781) |
| `build-3-13d55c5-tests.log` | Tests compile with the one-line gate fix `13d55c5` |
| `list-13d55c5.log`, `list-ignored-13d55c5.log` | `--list` / `--list --ignored`: 721 tests, 31 ignored |
| `excluded-on-windows-13d55c5.txt` | 85 `#[test]` functions in the source not compiled on Windows (cfg unix/macos/linux or a feature), by file |
| `suite-13d55c5.log` | **Full suite, candidate product code**: 689 passed, 1 failed, 31 ignored |
| `probes-13d55c5-prefix.log` | Native probes w01-w16, w20 on candidate product code |
| `build-4-c13941e-red.log`, `red-c13941e.log` | Red regressions for F-010/F-011 and F-042: both fail |
| `build-5-14967a7-fix.log`, `suite-14967a7.log` | After both fixes: 691 passed, 1 failed, 31 ignored |
| `probes-14967a7.log` | Probes after both fixes (w12/w14 probe bugs corrected here) |
| `build-6-19d7b2d-red.log`, `red-19d7b2d.log` | Red regression for deleting a junction: fails "Access is denied" |
| `build-7-7d32d2e-fix.log`, `suite-7d32d2e.log` | **Fix-branch tip**: 692 passed, 1 failed, 31 ignored |
| `probes-7d32d2e.log` | Probes at the tip: 16 passed, 1 failed (w08, an unfixed residual) |
| `probes/` | Probe sources (`win_probes.rs`, child of `transfer`; `win_probes_actions.rs`, child of `actions`), the runner and the build-environment script |

Log headers: `dirty=` is the worktree's state **when the run started**, not when its binary was
built. It counts the `Cargo.toml` deviation (1); in the probe worktree also the two probe files
and the two one-line `mod` declarations (5). `red-c13941e.log` says `dirty=2` because the fix
was already back in the worktree when the red binary (built at clean `c13941e` + deviation) ran.
Probe output lines: `EVIDENCE` (manifests: relative path | kind | size | SHA-256 | NTFS
volume serial:128-bit file id) and `CHECK <probe> PASS|FAIL <property>`.
