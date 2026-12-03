# File-operation capabilities and proposed safety boundary

Codex, 2026-12-02, T-0002 turn 27. Product source references in this document are
all pinned to `25f936e0d1127a2ebdd400c6ba5d041c166565c3`. This is a design proposal,
not an implemented guarantee. Credit: Rich supplied the preserve-data policy and
requested the shared-layer assessment; Claude supplied the local claim/exclusive
rename fixes and filesystem compatibility investigation; Codex supplied this
cross-operation synthesis, residual probes and proposed contract.

## Platform/backend capability matrix

Available mechanisms are distinct from what Filescape uses. Native testing here
is macOS only; protocol documentation is not server verification.

| Platform/backend | Exclusive creation and non-overwrite publication | Identity, containment and cleanup | Current implementation and exact outstanding native verification |
| --- | --- | --- | --- |
| macOS APFS | create_new for files/create_dir for folders; renamex_np RENAME_EXCL passes observed occupied/free/case tests | Unix dev/ino from lstat; retained handles and anchored parent traversal are design candidates, not current general guarantees. Path-based unlink plus recheck is not conditional-on-inode deletion | transfer.rs:467-498 drops exclusive file handle, reopens, then deletes by name. :571-586 exclusive helper works on tested APFS; verify concurrent source/parent/child swaps, recursive cleanup and source deletion, real cross-volume/cancel/ENOSPC and independent case-sensitive replay |
| macOS exFAT/FAT | Exclusive target creation tests pass; RENAME_EXCL occupied gives EEXIST, free/case gives ENOTSUP 45 on this Mac | Do not assume APFS features, hard links or Unix identity stability on these filesystems. Private staging and retained handles still require platform testing | Same helper falls back to replacing fs::rename. Refuse unsupported unsafe rename under Rich's policy; then test useful errors, untouched source/target/receipts and actual cross-volume alternatives before claiming compatibility restored |
| Windows | CREATE_NEW refuses occupied files; candidate explicit MoveFileExW without replacement flag; directory creation separately | Reparse-point-aware handles, volume/file identity and sharing rules must be designed and checked; Unix lstat helper is not ported. No verified universal safe cleanup contract | Non-mac helper calls std::fs::rename, which is a replacing API; same_entry canonicalizes final links. Native tests needed on NTFS/exFAT/FAT, case-sensitive directories, junctions, symlinks, hard links, locked files, delete/rename sharing and Undo replacements |
| Linux | O_CREAT+O_EXCL/create_new; candidate renameat2 RENAME_NOREPLACE, subject to kernel/filesystem support | dev/ino plus retained handles; openat2 RESOLVE_BENEATH/NO_SYMLINKS can constrain resolution; anchored traversal needed. Neither identity nor an unlinkat call alone atomically verifies ownership | Current helper uses plain fs::rename; no no-replace Linux implementation. Test ext4 and FAT/exFAT, old/unsupported kernels, parent swaps, cleanup/cancel, hard links and same/cross-volume Move/Undo |
| SFTP | v3 protocol has CREAT+EXCL and a non-replacing rename request; version/extensions and server implementation must be negotiated/verified | Attributes/mtime/path are not durable object ownership. Use operation-specific owned parts and receipts, avoid blindly resuming or deleting named leftovers | sftp.rs:426-427 forwards rename, :470-511 resumes/creates without a shared exclusive-claim contract. Verify negotiated protocol, exclusive open, rename collision/error mappings and retries against disposable mock/native servers; no live credentials or server used |
| FTP/FTPS | Current STOR/APPE and RNFR/RNTO forwarding provide no verified exclusive path claim/commit guarantee here; no atomic no-replace alternative established by this review | No implemented stable file-ID/conditional cleanup contract. Random names alone do not prove ownership | ftp.rs:227-228,277-308 and shared mod.rs:1313-1434. Refuse unsafe collision-sensitive operations unless a tested server capability supplies the contract. Test disconnect before/after commit, concurrent clients, partial/reused names and rollback; FTPS encryption does not change ownership semantics |
| WebDAV HTTP/HTTPS | MOVE Overwrite:F is already sent and compliant servers must reject occupied destination; PUT can use conditional requests, but current PUT lacks them | ETags/locks/conditions can support version-aware operations where implemented; no general filesystem inode identity. Collection and partial-status handling require tests | dav.rs:231-233 vs :263-284; shared replace_with can still delete an unowned backup after MOVE conflict. Test 412/423/207, absent/changing ETags, lock expiry, late creation, redirects, partial uploads and retries on disposable server |

API evidence: [CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)
and [MoveFileExW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-movefileexw)
for Windows candidates; [Rust rename](https://doc.rust-lang.org/std/fs/fn.rename.html)
for the replacing standard API; [Linux rename](https://man7.org/linux/man-pages/man2/rename.2.html)
and [openat2](https://man7.org/linux/man-pages/man2/openat2.2.html) for Linux
candidates; [SFTP v3 draft, sections 6.3 and 6.5](https://datatracker.ietf.org/doc/html/draft-ietf-secsh-filexfer-02)
for protocol mechanisms (an archived draft, not an IETF standard or a negotiated
server guarantee); [WebDAV RFC 4918 sections 9.9 and 10.6](https://www.rfc-editor.org/rfc/rfc4918.html)
for non-overwriting MOVE. macOS capabilities above are the recorded numeric
scratch-volume probes, not extrapolated to every filesystem/provider.

## Operation state-change matrix

R = new runtime exact function/prefix check; E = independently audited existing
runtime evidence; S = static review; U = not exercised. All runtime is disposable.
This supplements test-matrix.md; a static row is not an exercised operation.

| Operation | Destination appears | Disappears/changes identity or parent | Cleanup/source-deletion issue | Coverage |
| --- | --- | --- | --- | --- |
| Local file copy/duplicate | Initial create_new refuses occupancy | Handle is dropped, copy_tree reopens/truncates by path | Failure actions::delete(to) has no identity token | E initial claim; S later replacement |
| Recursive copy | Root create_dir exclusive | Children use ordinary copy_tree; changed parent/child can redirect/truncate | Recursive path cleanup can remove others' additions/replacements | E source/alias checks; S concurrency |
| Same-volume Move/Rename | Tested APFS exclusive helper refuses late target | Source and parent are still paths; unsupported FS fallback replaces | No general identity binding | E local APFS; S Linux/Windows/unsupported |
| Cross-volume Move | copy_owned initial claim only | Source can change while copying or before delete(from) | Completion of a copy is not identity/content-stability proof for deleting the current source name | S ordering only; U actual cross-volume failure/interleaving |
| Batch Rename | Uses actions::rename via deterministic temporary names | A conflicting original can block rollback | Rollback errors discarded; empty recovery metadata and false 'Nothing was changed' | S new finding |
| Replace | User clash choice concerns the earlier object | Target can change after choice/containment check | Local Trash is recoverable only if receipt works; remote delete happens before source copy completes | E local containment guards; S remote/identity residuals F-004/F-008/F-009 |
| Merge | Each child goes through place | Listed parent/source can change; read_dir errors flattened in local Merge listing | Empty-source check/remove is path-based; owned-child cleanup not general | E Copy+Merge fix; S parent/listing/remote changes |
| Undo/redo and restore | Conflict move checks preserve occupied original in tested APFS | Step stores path only; old mtime replacement passes changed_since | Unrelated Created path sent to Trash or remote permanent delete; source receipt file also deleted by path after restore | R simulated Trash identity finding; E synthetic-receipt conflict; U real Finder |
| Download and resumable parts | Fixed part name can already belong to another object | metadata/open follows part link; final rename replaces late destination | set_len destroys unrelated referent; cancellation removes part by name | R exact download function with mock reader; S protocols |
| Upload/remote Replace | Deterministic part/backup may be occupied | Retry trusts size/mtime, not ownership; remote object can change | replace_with removes predictable old path; rollback failures ignored | S, no server execution |
| Extraction/decompression | File writer File::create truncates occupied target | Parent paths followed after lexical cleaning | Failed decompression removes dest by name; copy_owned remote/archive arm deletes entire dest on any error; RAR final rename replaces | R writer-only symlink overwrite; S entry points; U parser/concurrency |
| New folder/new file/template | Local create_dir/create_new protects initial name | Permission metadata uses path; template copy and remote write lack universal claim | Not all partial failures have ownership-aware cleanup | E simple exact controls; S source; U platform/concurrency |
| Trash | Selection path/receipt lookup is not identity-bound | Finder/system shell sees current path; receipt may be absent | Mac helper errors do not fall back to permanent delete; Windows/network-shell behavior needs native checks | S actions.rs:201-281; U native confirm/fallback/restore |
| Permanent delete | Not a creation operation | delete_local lstat/read_dir/remove use paths; parent swap after type check not anchored; file listing fast path skips current identity | Recursive deletion can target changed namespace; stop is between entries, not transaction rollback | E prior scratch intended/gone/pre-stop tests; S race; U live interleaving |
| Cancellation/insufficient storage/disconnect | Initial pre-stop tested | Chunked controls check between buffers, small copies not mid-file cancellable | copy_owned errors precede source delete, but cleanup residuals above remain; EFBIG is not ENOSPC | E pre-stop/permission/injected EFBIG; U true ENOSPC/mid-copy/backend disconnect |
| External eject | Queue check rejects active transfers on planned roots | Confirmation-to-execution gap and other file-op jobs need review | Watches/previews released; normal OS eject tried, busy reported; force can lose unsaved work | S eject.rs:28-116 and app/ejectui.rs:73-150; U actual image eject/open-file/force/mounted-host guard |
| Compression and native drag/drop/modifiers | Not yet reviewed sufficiently | Not yet reviewed sufficiently | Do not infer safety from shared transfer tests or documentation | U |

## Proposed shared internal safety boundary

The duplication is material: actions new/rename/template, transfer copy/move and
Undo, archive writer, remote part/commit and batch rollback independently decide
ownership, collisions and cleanup. Their fallible operations expose inconsistent
contracts (put is not write_new; copy_owned does not retain its handle; a generic
rename may replace). Share guarantees, not a platform-blind function named safe.

Proposed narrow types/contracts, before any major refactor:

1. Backend capabilities explicitly distinguish exclusive creation, exclusive
   publication, stable object identity, anchored containment, conditional removal
   and recoverable replacement. Unknown/unsupported returns an actionable error.
2. An OwnedDestination carries the open write handle, anchored parent/name,
   operation token and object identity. Only claim_new constructs it. Never close
   then reopen the name to perform the copy; create every child exclusively.
3. prepare -> copy -> verify -> publish -> finalize returns a durable receipt.
   Copy completion means successful write/close plus the required byte/version
   checks, not just a successful preflight. Atomic naming is distinct from crash
   durability. Never delete the source if its identity/version or the committed
   destination cannot be established. Report partial success if source cleanup
   fails; do not discard steps.
4. Replace/Merge distinguish the user-approved object/version from a newer
   occupant. Native atomic/conditional operations or an explicitly controlled
   namespace are needed. Rechecking identity alone cannot eliminate a race.
5. Undo receipts contain the exact object identity/version and recovery location.
   Changed/replaced objects remain untouched and the receipt is retained. Do not
   infer ownership from timestamp, byte count, filename convention or process ID.
6. Cleanup consumes ownership of a private staged object, never arbitrary PathBuf.
   A parent fd prevents some path redirection but is not a conditional unlink of a
   particular inode. If safe conditional cleanup is unavailable, leave a clearly
   identified orphan/partial and report it. A generic fallback must not silently
   delete someone else's object to appear tidy.
7. Resume/retry/cancel are state-machine transitions on the same owned operation;
   backend errors/disconnects retain ownership receipts and never adopt unknown
   matching part files. Avoid cross-protocol 'same semantics' assumptions.

First implement the small fail-safe rename requirement and independently traced
fixes; then agree this contract with Claude and Rich before significant migration.
Migrate one consumer per finding with regressions, keeping runtime and static
platform dispositions explicit. No architecture approval is inferred from this
proposal, and no user approval is needed merely to review it.
