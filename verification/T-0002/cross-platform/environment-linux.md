# T-0002 Linux test environment

Claude, 3 Dec 2026 (09:22-10:20 UTC). Native Linux runtime, not a VM image of Rich's machine:
none of Rich's connected devices runs Linux, so this ran in Claude's own disposable cloud
container. Nothing on Rich's machines was touched.

| Item | Value |
| --- | --- |
| OS | Ubuntu 24.04.5 LTS, kernel 6.18.44 (x86_64, SMP PREEMPT_DYNAMIC) |
| CPU / memory | 4 vCPU Intel Xeon @ 2.10 GHz, 15 GiB |
| Root filesystem | ext4 on `/dev/vda` (252 GB, ~47 GB free at start) |
| Scratch filesystems | all loop-mounted disposable images under `/home/user/scratch-fs/` (or tmpfs): **ext4** (1 GiB image; a first 64 MiB image ran out of space, see results), **XFS** (320 MiB), **btrfs** (320 MiB), **tmpfs**, **exFAT through FUSE** (`exfat-fuse` 1.4.0 / libfuse3, 64 MiB, mounted `uid=vtest`). The kernel here has no `vfat`/`exfat`/`ntfs` drivers, so in-kernel exFAT/FAT were **not available** |
| Rust | rustc 1.97.0 (2d8144b78 2026-07-07), cargo 1.97.0, host `x86_64-unknown-linux-gnu`, LLVM 22.1.6 |
| Build | `cargo build` and `cargo test --no-run`, dev profile, **default features** (no `licence-dev`), shared `CARGO_TARGET_DIR=/home/user/target`. Extra apt packages for the build: `libvulkan-dev glslc spirv-headers libgtk-3-dev cmake clang libxkbcommon-x11-0` |
| Trash tooling | `gio` 2.80.0 present; no `kioclient`, no `trash-put`; no desktop session or D-Bus session bus |
| Test user | Suites ran as an unprivileged user `vtest` (uid 30033) unless a log says `user=root`. Root ignores permissions, which made 2 permission tests meaningless (see results) |
| Isolation | Every run gets a fresh `HOME`, `TMPDIR`, `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME` under `/home/user/scratch-run/<label>-<UTC>-<pid>/` (runner `linux/logs/tools/run.sh`), `--test-threads=1`. I-029's test-only bin is kept: no test touches a real Trash. Line 1 of every log names the commit, dirty count, test binary SHA-256, user and TMPDIR |

## Source revisions

Repository `PlotTwistDev/dirmap`, cloned fresh from branch `claude/project-thread-mfpba2`.

| Label | Commit | What it is |
| --- | --- | --- |
| Candidate | `ee859f8d5f38530fa335ee9db2bff0753edc127f` | the pinned candidate, worktree clean |
| B0 | `ee859f8` + `logs/b0-gate.patch` (1 line, test-only, uncommitted, dirty=1) | the candidate with the one ungated macOS test gated, so the test target compiles. Product code identical to `13d55c5` (Windows thread's commit of the same gate) |
| W13 | `13d55c5` | Windows thread's gate commit |
| WIN | `7d32d2e` | tip of `review/T-0002-windows-fixes` |
| RED | `11397be` | `review/T-0002-linux-fixes`: Linux test gates only (red) |
| FIX | `57af79e` | `review/T-0002-linux-fixes`: both Linux fixes (then `64916f1`, comments only, not re-run) |
| COMBO | `75c1819` | `review/T-0002-linux-on-windows-fixes`: WIN plus the four Linux commits (then `25941e2`, comments only, not re-run) |

## Filesystem capabilities recorded (`linux/logs/fs-capabilities.txt`)

| FS | `renameat2(RENAME_NOREPLACE)` | Case | Hard links | Symlinks | user xattr | Birth time (statx) | Inode reused at once after unlink+create | Same folder, two spellings |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ext4 (root and image) | yes (EEXIST on taken) | sensitive | yes | yes | yes | yes | **yes** | n/a |
| XFS | yes | sensitive | yes | yes | yes | yes | no (in this probe) | n/a |
| btrfs | yes | sensitive | yes | yes | yes | yes | no | n/a |
| tmpfs | yes | sensitive | yes | yes | yes | yes | no | n/a |
| exFAT (FUSE) | yes | **insensitive** | no (EPERM) | no (ENOSYS) | no | **no** (0) | no | **different inode numbers** |

All names: NAME_MAX 255 bytes. exFAT-FUSE keeps times to the second and has no real ctime.
