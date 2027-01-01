# Temporary Quick Assistant owner lifecycle

The ordinary conversation archive is independent of the temporary directory.
This module has a single actual `SessionManager`, one conversation UUID and
one observed actor epoch. It prepares an owner-reviewed text-only ACP setup;
there is no dynamic tool provider, scheduler or study/document grant.
The private workspace path is only for the exact reviewed native launcher.
Only the owner-approved provider transport is used; the provider's own OS
behavior is not isolated by tool-free ACP. Do not call this sandboxing.

The separate `litshop-mxc` SDK component is not packaged in this build;
`ExecutionAvailability` denies program and network tools. No CUA, shell,
file-write or automatic acquisition is available in this lane. Only a
future independently accepted native MXC isolation backend and separate
network approval may add those effects.

On Linux the private root is a fixed sibling of the device registry,
`quick-assistant-transient/<generated-lease-uuid>/workspace/tmp`.
Review checks protected library and research roots; owner approval uses
create-new private directory entries, held parent/root descriptors and
openat2 NO_XDEV/NO_SYMLINKS/BENEATH. No cleanup path comes from an Agent.
The journal is a bounded append-only owner-private sibling, containing
only actor/conversation IDs, actual phase and verified archive revision.
It is synced before opening and before cleanup. An unresolved journal
or truncated record after crash is not success. Inspect never reopens a
writer, resumes a process, creates a root or deletes a file.

Actual text turns are explicit and sequential; after a normal terminal and durable chat append, the same actor remains idle. It never starts another prompt automatically. Explicit close/new requests cancellation/close, polls the owned
SessionManager until its returned handles have actually been joined,
then verifies the exact finalized ordinary chat archive. The existing
ACP worker owns the direct native process and calls kill/wait at teardown;
this does not prove arbitrary descendant-process isolation. The temporary
root stays retained until this reaping and archive verification. Accidental
owner Drop performs best-effort shutdown/reaping in its own background
worker and retains the journal/root, never auto-deletes data.

Final directory cleanup admits **only the three fixed host-created empty directories**.
It does not invoke recursive delete. A regular file, link, mount, arbitrary
directory, uncommitted result or unknown member leaves cleanup pending for
explicit inspection/archival. The separately merged actual committed-artifact port verifies exact retained
bytes before it permits retiring each explicitly selected temporary file. A failed or
interrupted cleanup cannot be reported as Cleaned.

Windows/macOS native secure private-root deletion is not established here;
explicit text-only mode without an added temporary root is available, but
does not imply an OS sandbox. The existing trusted ACP provider may create
its own disposable internal cache/work directory; no host tools or artifact
writes are admitted to that mode. Do not advertise execution or artifact
cleanup on that basis.

Tests: lifecycle phase/replay; actual Linux create-new roots against protected
library/study canaries, empty cleanup, retained unknown files, symlink and root
replacement refusal, separate concurrent UUID root, durable inspect after
restart. Source fixtures require actual platform acceptance. Native window
attachment, ordinary chat writer and artifact store/reaper integration are
separate owner bridge steps; no production automatic launch.

Normal merge includes the actual QuickChatWriter and QuickChatArchiveWitness.
QuickAssistantConversation owns them together with the sole SessionManager;
completed actual turns append real text, and only durable exact append permits
another owner prompt on the same epoch. No implicit turn, completion card,
or new task. The real archive witness verifies full transcript digest and
exact chat/epoch before cleanup. The controlled two-turn fixture uses the
actual ACP protocol and verifies one actor spawn, explicit close/reap, four
actual durable chat messages, unarchived-file retention and fixed root cleanup.

An explicitly selected, approved regular artifact can now be copied into
the actual durable QuickChatCatalog SQLite BLOB index. It is not classified
as provider-authored merely because it was found under the private root.
The host pins the separate canonical archive DB path before opening.
The sealed file retains exact relative location, source identity, full SHA
and size. Retirement rechecks the reaped lease, durable BLOB, archive
transcript witness and selected source. It uses a create-new quarantine
inside the held private session directory and RENAME_NOREPLACE. A changed
or ambiguous moved inode or content is retained in quarantine, never
deleted. On success the exact quarantined inode's full bytes are rechecked
and the durable archive is verified again before its single unlink.
No recursive removal, unknown file deletion or automatic path retry.
Same-UID races after the last kernel pathname check are not an independent
OS sandbox; no hostile descendant isolation is claimed by this patch.
Read-only bounded pending-journal inspection is available after restart;
there is no automatic recovery deletion or presumed former process death.

### Integrated source and controlled fixture results (alpha.78 development base)

The exact combined source 54abd0ef3cebe3e53086fa9f6932743a580cffd6
(remote source checkpoint fd3940ea3d0d4e0f7973a8af126fe77243d35fc3) compiled the
locked Linux Research test target in 2m27s. Nine selected tests passed:
one lifecycle phase test, two real private-root identity/cleanup tests,
three SQLite archive tests, two actual artifact repository tests, and
the separately enabled local controlled ACP two-turn/join/archive test.
The first private-root test invocation used a lexical `../` in TMPDIR
and correctly refused traversal; the unchanged binary passed in a
canonical isolated directory. The controlled Python fixture does not
attest operating-system containment or descendant reaping.

An independent source audit identified a race between sampling final
updates and removing the returned SessionManager actor. A final-returned
witness and exact immutable archive preflight are being implemented
before any production release. The external ACP spawn is also not
proven confined; the ordinary owner-reviewed text-only path and
temporary-root processing must remain distinct. No execution/network
grant, automatic provider launch, or production sandbox claim follows
from the nine tests. Windows/macOS physical cleanup and real externally
confined process-tree disposal remain pending.
