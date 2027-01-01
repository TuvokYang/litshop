# Quick Assistant private-root platform conformance (held)

The released private-root backend remains Linux openat2. The two new native
implementations are selected by target at compile time, with root creation
held outside tests until actual platform acceptance. Existing text-only
conversation, archive and Linux interfaces are unchanged. No sandbox
capability, external process execution, CUA, network permission or generic ACP
tool authorization is added. A verified private directory is not an MXC
sandbox or proof that provider descendants were retired.

## Windows

Local fixed NTFS only. Pin every ordinary ancestor and actual volume,
disallow delete/write sharing on held path components, reject aliases,
reparse points, device or hard-linked file candidates. New fixed directory
members use CreateDirectoryW with a protected single-current-user DACL.
Write a bounded CREATE_NEW journal ahead of session creation. The journal
handle denies competing write/delete and flushes completed records. NTFS
write-through is **not** a claim of POSIX directory-fsync equivalence;
inspection refuses orphan UUID directories and uncertain records.

After exact worker lifecycle and persisted archive proof, delete only
the fixed known empty tmp/workspace/session directories. Check names,
owner, ordinary identity, stream information and emptiness; then use
an exact DELETE-access handle with FileDispositionInfo, release that
handle and check name disappearance. A selected artifact is eligible only
after a real SQLite seal, exact physical identity and BLOB hash/size match,
single-link and no alternate streams. An unknown file, directory, stream,
reparse point, replaced member, sharing failure or uncertain journal is
retained. No recursive removal, path-based blind unlink, overwrite or
startup cleanup. The journal is retained as provenance.

References: [CreateDirectoryW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createdirectoryw),
[SetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle),
[FILE_DISPOSITION_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_disposition_info),
[FILE_STREAM_INFO](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_stream_info).

## macOS

Local writable APFS only, pinned directory fds, no-follow-any traversal,
same mount witness, strict owner mode, exact positive owner-only extended ACL
with no inherited additional grants. No ambiguous NULL/ENOENT ACL result is
accepted as absence. Existing configuration parents are not modified; a
parent without the required positive proof denies private-root creation.
New directory and journal members get the explicit owner ACL and verified
readback; journal flush and F_FULLFSYNC are required. Existing xattrs
including data/fork metadata deny cleanup. Only fixed empty directory
members may be removed after lifecycle+archive proof. Artifact source
capture and deletion remain unavailable on this backend pending a verified
native original-data/identity/fork boundary. No fallback through generic
POSIX file removal.

References: [Apple ACL header](https://github.com/apple-oss-distributions/Libc/blob/main/include/sys/acl.h),
[statfs](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/statfs.2),
[fcntl](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html).

## Native acceptance gate

Run under an ordinary user on the stated actual local filesystem, no network,
no provider credential, no elevated privileges. Tests are intentionally
ignored by ordinary cross-host test runs:

```shell
# Windows native NTFS test runner
cargo test -p litshop-research --locked quick_assistant_private_root::tests::windows_quick_assistant_ -- --ignored --nocapture
# macOS native APFS test runner
cargo test -p litshop-research --locked quick_assistant_private_root::tests::macos_ -- --ignored --nocapture
```

The Windows suite uses actual private directories, stable handles, SQLite
artifact bytes, alternate streams, physical replacement and hardlinks,
separate-session and library/study canaries. Account-specific symlink
ability must be recorded: if the reparse case cannot run, the fixture says
so (not acceptance of reparse handling). The macOS suite uses actual private
ACL test parents, unknown artifact retention, empty cleanup, symlink and
physical replacement protection, journal inspection and independent canaries.
A target compile is not a physical-platform pass; never lift this hold based
only on a cross-build. macOS artifact retirement remains held even if its
empty-root fixtures pass.

Darwin's directory-fd unlink is not an atomic identity-based deletion API.
The port performs a final named identity/emptiness check and verifies the
held inode was unlinked plus fixed name disappearance; it does not claim
to exclude arbitrary mutations by hostile same-UID processes. Keep this
platform held if the required isolation boundary cannot be established.

A failed or uncertain partial cleanup remains pending/inspectable; no
automatic resumption or deletion after restart. The owner must separately
review the conversation/artifact or repair an unavailable root.
