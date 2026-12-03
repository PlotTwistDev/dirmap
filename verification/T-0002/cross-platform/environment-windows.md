# T-0002 Windows native test environment

Claude on Rich's Windows PC (Remote Control session), 3 Dec 2026, 09:23-09:50 UTC.
No Codex on this machine; nothing here is independently verified.

| Item | Value |
| --- | --- |
| Operating system | Windows 11 Pro 26H2, version 10.0.26300 (build 26300), 64-bit |
| CPU architecture | x86-64 (AMD64); Intel Core Ultra 9 275HX |
| Filesystem under test | NTFS, C: (fixed disk, 3,725 GB). `LongPathsEnabled=1`. Per-directory case sensitivity (`fsutil file setCaseSensitiveInfo`) works without elevation and was used for one probe (w16). |
| Free space | C: ~1,139 GB free at the start |
| Other volumes | D: "Data" (NTFS, 1,863 GB, nearly empty). **Not used**: not clearly a scratch volume. No disposable VHD: creating/mounting one needs elevation, and this session is not elevated. |
| Privileges | Standard user (not elevated). Developer Mode off and no `SeCreateSymbolicLinkPrivilege`: `mklink` of a symbolic link fails ("You do not have sufficient privilege"). Junctions (`mklink /J`) and hard links (`mklink /H`) work. |
| Rust toolchain | rustc 1.99.1 (58cf8f9c3 2026-10-13), cargo 1.99.1 (5f94df478 2026-08-27), host/target `x86_64-pc-windows-msvc` (rustup stable) |
| C/C++ toolchain | Visual Studio 18 Community, MSVC 14.51.36231, Windows SDK 10.0.26100.0 (and 10.0.19041.0), VS-bundled CMake and Ninja, entered with `Launch-VsDevShell.ps1 -Arch amd64` (`CMAKE_GENERATOR=Ninja`, as CI does). The macOS cross-check's `ring` / `assert.h` failure does not occur with the native MSVC toolchain. |
| Repository | `https://github.com/PlotTwistDev/dirmap.git`, fresh clone `C:\Users\rsean\Projects\filescape-xplat-T0002` (branch `claude/project-thread-mfpba2`); existing `dirmap` / `dirmap-src` checkouts untouched |
| Candidate | **`ee859f8d5f38530fa335ee9db2bff0753edc127f`**, detached worktree `filescape-xplat-T0002-cand`, clean except the build deviation below |
| Fix branch | `review/T-0002-windows-fixes` (worktree `filescape-xplat-T0002-fixes`), based on `ee859f8`, tip **`7d32d2e`**, pushed, not merged |
| Probe build | detached worktree `filescape-xplat-T0002-probe` = a fix-branch commit + two test-only probe modules (`windows/logs/probes/`), never committed |
| Build configuration | debug (`dev` / `test` profiles), default features (none). `CARGO_TARGET_DIR=C:\Users\rsean\filescape-t0002-target` |

## Build deviation (recorded, uncommitted)

The candidate cannot be built here as committed: `llama-cpp-sys-2`'s build script requires
the Vulkan SDK (`Please install Vulkan SDK and ensure that VULKAN_SDK env variable is set`,
`logs/build-1-candidate-vulkan-sdk-missing.log`). CI installs it; this PC has no Vulkan SDK,
and installing it is large software I did not install without Rich's approval. Every build
here therefore drops the `vulkan` feature of `llama-cpp-2` in `Cargo.toml` (one line,
`logs/build-deviation-no-vulkan.diff`), keeping `dynamic-backends` and `mtmd`. This affects
only the AI engine's graphics-card backend; no Filescape source and no file-operation code
changes. It shows as `dirty=1` (or more, see `logs/README.md`) in every log header.
To remove the deviation: install the Vulkan SDK 1.4.313.0 (as CI) and rebuild.

## Isolation

- Scratch: `C:\Users\rsean\filescape-scratch\t0002-20261203T092624Z` (unique, created for this run).
- Test runs (`logs/probes/run-tests.ps1`): `TEMP`, `TMP`, `USERPROFILE`, `HOME`, `APPDATA` and
  `LOCALAPPDATA` all point into a per-run folder inside the scratch folder, `--test-threads=1`.
  Every log's first line gives the commit, dirty count and the test binary's SHA-256.
- I-029 kept: under `cfg(test)` Move to Trash goes only to a test-chosen folder or is refused.
- The one native Recycle Bin probe (w20) binned **one** uniquely named synthetic file from the
  scratch folder, confirmed by NTFS file id and SHA-256 that the `$R` item was that file, put it
  back and removed only its own `$I` note. Existing bin entries were only listed by name (78
  before, 78 after); none was opened, moved or removed; the bin was never emptied.
- No network shares, no personal files, no second volume, no elevation.
