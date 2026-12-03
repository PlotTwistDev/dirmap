# Rich's brief (3 Dec 2026, 09:18 UK, verbatim)

Filescape — Cross-platform regression verification

Objective
Perform native cross-platform verification of the file-operation safety improvements developed during collaboration task T-0002.
This is primarily a validation exercise covering existing findings, implementations and regression tests. Do not restart the entire safety audit or unnecessarily repeat the research already undertaken on macOS.
Windows and Linux test systems are available.

1. Recover existing research
Locate and review the existing T-0002 research and collaboration records, including:
* Integration candidate and latest accepted source revision.
* Operation coverage matrix.
* S1 safety dossier.
* Source-loss map.
* Safety capability and ownership design documents.
* Findings F-003 through F-042.
* Implementation records I-001 through I-042.
* Independent Codex verification results.
* Existing regression tests.
* Outstanding findings and platform-specific limitations.
Use the existing coverage matrix as the authoritative starting point.
Do not create a competing matrix that loses the previous macOS verification history.

2. Establish a reproducible test baseline
Record:
* Operating system and version.
* CPU architecture.
* Filesystem type.
* Available storage.
* Rust toolchain version.
* Git commit and branch.
* Working-tree status.
* Build configuration and enabled features.
Coordinate with the collaboration controller to select a single current integration candidate for testing across macOS, Windows and Linux.
Do not assume that the earlier candidate at 704c89f includes the latest fixes.
All three platforms must initially test the same source revision.

3. Protect the test system
All destructive operations must be confined to uniquely identified disposable test directories, scratch volumes or test servers.
Do not operate on personal files, production data, mounted production network shares or existing user Trash contents.
Retain the test-only Trash safeguards introduced by I-029.
Use synthetic test fixtures with known directory structures and file checksums.

4. Execute existing regression tests
First, compile the application and execute the existing applicable regression suite.
Record:
* Passed tests.
* Failed tests.
* Ignored tests.
* Platform-excluded tests.
* Tests blocked by environmental limitations.
* Unexpected application crashes.
* Build and compilation failures.
Do not report skipped or unexecuted tests as passed.
Where a macOS-specific test has been excluded, establish whether an equivalent native Windows or Linux test is required.

5. Verify previously addressed findings
Replay all applicable T-0002 findings, prioritising S1 and S2.
Cover:
* Copy and Merge source preservation.
* Replace containment.
* Recursive copying prevention.
* Symbolic links and filesystem aliases.
* Exclusive destination creation.
* Same-drive and cross-drive Move.
* Rename and batch Rename.
* Hard-link handling.
* Upload and download ownership.
* Temporary file handling.
* Retry and cancellation behaviour.
* Archive extraction.
* Undo and Redo.
* Trash and restoration.
* Partial rollback recovery.
* Remote Open/Edit.
* Source preservation before destination verification.
For each finding, verify the expected safety property, not simply whether the operation returned success.
Where practical, use before-and-after manifests, file identity and checksums.

6. Windows-specific verification
On Windows, additionally investigate:
* NTFS filesystem identity.
* Native file identifiers for Undo and Redo.
* Junctions and reparse points.
* Symbolic links and hard links.
* Case-insensitive paths.
* Long and Unicode filenames.
* Sharing violations and locked files.
* Windows Recycle Bin.
* Cross-volume file operations.
* Non-overwriting Rename.
* Windows shortcut creation, including F-042.
* Existing refusal behaviour where reliable file identity is unavailable.
Evaluate the outstanding Windows native identity proposal P-019.
Do not weaken existing safety restrictions merely to make tests pass.

7. Linux-specific verification
On Linux, additionally investigate:
* Device and inode identity.
* Symbolic links and hard links.
* Case-sensitive paths.
* Permission-denied conditions.
* Read-only filesystems.
* Cross-filesystem Move.
* Exclusive destination creation.
* Non-overwriting Rename capabilities.
* Native Trash behaviour.
* Long and Unicode filenames.
* Interrupted operations and partial transfers.
Record the actual filesystem capabilities rather than assuming all Linux filesystems behave identically.

8. Update the master verification matrix
Extend the existing T-0002 matrix with separate macOS, Windows and Linux results.
Each test entry must include: Finding ID; Implementation ID; Commit; Operation; Test scenario; Platform; Filesystem or remote protocol; Expected result; Actual result; Verification method; Status; Evidence location; Remaining limitations.
Use the following statuses: PASS, FAIL, PARTIAL, BLOCKED, NOT APPLICABLE, NOT TESTED.
Distinguish native runtime verification from simulated testing and static inspection.

9. Handle failures
If an existing fix fails on Windows or Linux, record the failure and identify the underlying cause.
Create a reproducible regression test where practical.
Keep any necessary remediation on a dedicated review branch.
Do not introduce unrelated feature changes or substantial architectural refactoring.
If a fix changes the candidate revision, record which platforms require regression testing again.
All new fixes must receive independent Codex review before acceptance.

10. Deliverables
1. Updated master cross-platform verification matrix.
2. Windows native test report.
3. Linux native test report.
4. Consolidated regression results.
5. List of platform-specific failures.
6. Remaining S1 and S2 findings.
7. Required platform-specific fixes.
8. Evidence and test-log references.
9. Recommended integration candidate.
10. Updated assessment against R2-1, R2-2 and R2-3.
The immediate goal is to establish whether the existing safety improvements work correctly on Windows and Linux.
Do not merge into main or publish a release without human approval.

Layout:
research/T-0002/cross-platform/
    master-verification-matrix.md, master-verification-matrix.csv
    environment-macos.md, environment-windows.md, environment-linux.md
    macos/results.md, macos/logs/
    windows/results.md, windows/logs/
    linux/results.md, linux/logs/
    outstanding-findings.md, integration-readiness.md

(On this branch the same layout lives under verification/T-0002/cross-platform/. The
master matrix and integration-readiness are consolidated on the Mac afterwards; each
platform session writes environment-<platform>.md and <platform>/ only.)
