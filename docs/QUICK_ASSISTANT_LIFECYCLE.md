# Temporary Quick Assistant owner lifecycle

The ordinary conversation archive is independent of the temporary directory.
This module has a single actual `SessionManager`, one conversation UUID and
one observed actor epoch. It prepares an owner-reviewed text-only ACP setup;
there is no dynamic tool provider, scheduler or study/document grant.
The private workspace path is never offered to a native ACP launcher in
the current production source. The reviewed text-only provider transport
has no provisioned assistant root or configured owner CWD; the provider's
own OS behavior is not isolated by tool-free ACP. Do not call this sandboxing.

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
this does not prove arbitrary descendant-process isolation. A root-bearing
owner cannot launch that transport at all; only a never-exposed owner root
can become eligible for artifact retirement/cleanup (after exact archive
verification and physical revalidation). Accidental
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
actual ACP protocol in text-only mode and verifies one actor spawn, explicit
close/reap, four actual durable chat messages and no transient artifact root.
A separate fixture attempts both reviewed and direct root-bearing launches:
both refuse before Opening/worker creation, with no fixture spawn marker.
Only owner-created bytes in that never-exposed root can be sealed and retired;
unknown files remain pending until explicitly reviewed.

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

## Transient execution capability boundary (held)

The device's current `litshop-mxc` is a separate SDK crate, not linked into
the desktop. Its production `workload_backend_accepted` is false for both
Linux Bubblewrap and Windows PSEC. `capability_probe` never returns a Runtime
for admitted workloads, even if the legacy diagnostic succeeds.
`Runtime::execute` is a one-shot offline request: `run_sdk` drops stdin,
captures bounded outputs and waits, not an interactive ACP transport.
Its deny-only request and current incomplete file-access audit must not be
treated as network or credential-bearing provider acceptance. macOS has no
supported SDK backend. In contrast, current `AcpClient::spawn_reviewed`
rejects strict OS isolation and uses plain `Command::spawn`; its teardown
attempts direct child kill/wait, and a worker join alone cannot attest
descendant exit or closed inherited handles.

`TransientExecutionPort` is private and bound to the actual host's
lease/chat UUID and whether its physically held transient root exists.
The only executable lane it can claim is trusted text-only without a
provisioned root or owner/project CWD, once, before any provider contact.
This is not itself a provider approval; the existing exact launch review
and trusted-process authorization still apply. A rejected root-bearing
review is NotAttempted; it creates no Opening journal, actor, execution
permission or fabricated successful result. `DisposeBasis` distinguishes
NoTransientRoot and NeverExposed, not process-tree death. Artifact access
and cleanup still require the exact lifecycle/archive and physical root
verification. No caller-provided boolean, PID, UI disappearance, archive
receipt or worker join can manufacture a sandbox retirement witness.

### Prerequisites for enabling a contained root-bearing actor

* Extend the **independent accepted native helper**, not an alternate shell,
  with a privately reviewed interactive framed stdin/stdout/stderr transport
  and separate authenticated control/cancel channel. Stream caps, deadlines,
  cancellation-before-writer admission and result filtering remain at the
  existing ACP boundaries; preserve SessionManager protocol semantics. No
  direct child passthrough or arbitrary caller-defined backend.
* Device-bound acceptance must cover actual executable/auxiliary identities,
  retained physical private root and workspace/tmp handles, exact environment
  policy, no inherited user home/account/credentials, no mount/link escape,
  no outside library/research access, no host IPC/network by default,
  bounded stream closure and **whole containment/process-tree teardown**.
  API/network access for a model is a different explicitly reviewed scope;
  do not reuse credentials or an unrestricted proxy from trusted ACP.
* Review exact owner, lease, chat and distinct one-use launch generation;
  bind actual allocated actor/session epoch to that generation before any
  turn. The future transport must quiesce and record a durable
  may-have-writer intent **before** offering the root. Loss of response,
  startup warnings, cancellation or unclear launch is Unknown, not
  NeverExposed. No retry/relaunch or cleanup from uncertain intent.
* Dispose via the same retained native containment handle: stop admitting
  commands, close/drain the actual protocol endpoints and kill/wait the
  entire scoped container. Only that backend can issue a private move-only
  receipt bound to exact lease/chat/launch/actor generation, held physical
  workspace/tmp IDs, process-container identity and verified teardown
  (not a PID or generic worker status). Receipt, quiescent owner, exact
  archive revision/contents, and physically pinned root all must be current
  when sealing or retiring artifacts. Ambiguous wait, lingering descendant
  or stream, stale/missing receipt, crash or identity change leaves pending;
  existing read-only journal inspection never reconstructs authority.
* Actual acceptance matrix: controlled reviewed ACP transport with normal
  multi-turn/stop/new; synthetic outside-root/library/research/cwd/mount/IPC
  denial, tmp-only writes, no inherited key, denied network, subprocess and
  inherited pipe termination, refused/stale/cancelled/timeout/crashed launch,
  wrong lease/epoch/root, receipt replay, artifact/archive CAS, unknown
  output retained. Test real native Windows and Linux separately; do not
  infer platform support from compile-only or a legacy probe.

No production code receives a positive containment or process-tree receipt
in this source checkpoint. No change to the ordinary research/ACP workflow.
