# Terminal-task manual conversation (native owner core)

A terminal `Task` is not an active scheduler attempt. Its historical attempt,
events, completion and original transcript continue to be read via TaskHistory.
User-requested manual conversation is appended alongside that history, under
an independent fresh ACP session epoch. No implicit replay of the old prompt,
transcript, project/workspace scope, tools or session execution secret occurs.
The selected saved profile and exact reviewed executable, arguments, route
and other native launch inputs require owner approval. The current ACP process
is trusted-process, not OS-contained; no project host tools or unrestricted
execution authority are granted by this port. Disposable provider cwd only.

The project control directory contains `task-manual-chats.sqlite3`, using
the normalized message ledger and a separate immutable terminal source binding
(project id/generation, task id/revision/status, actual attempt and claim
revision if present, verified original epoch if available). Each manual actor
has a real fresh epoch and exclusive chat presence. Turn receipts associate
actual admitted physical turn IDs and immutable normalized message indices.
The owner-only read API lists metadata and read pages, including after another
attempt is assigned; it doesn't enumerate these chats in the ordinary sidebar.
Reopening creates a different epoch without replay. A previously open but
unowned epoch is marked interrupted, never automatically dispatched. Changes to
the source task or project generation close the live actor. A terminal manual
reply never changes the task's scheduler state or archived original attempt.

Manual history is locally durable but not yet attached to the current
`.research` export/import schema. Before a portable release, the archive
writer must fence quiescence of *both* scheduler and manual actors, include
a bounded consistent DB export with its source bindings and verified
message/epoch/turn receipts, and validate/remap the project-root association
on import without changing original task/attempt identities. The private
control DB must not accidentally travel through raw workspace synchronization.
This version does not advertise the manual history as covered by archive sync.
The existing normalized chat record limits (2 MiB, 8192 messages) remain;
bounded page reads and incremental append do not by themselves remove them.

This native core is not a browser RPC/approval endpoint and is not yet mounted
in GPUI/WebView. Reclaim is a separate scheduler action, not a manual chat
operation. An approved Coordinator reclaim receipt must be consumed once in
the scheduler transaction with exact terminal revision/attempt/epoch and
fresh dispatch later through the normal reviewed runner. Manual dialogue never
authorizes a Retry, Claim or provider tool.

## Explicit reclaim consumption

The native manual actor can request reclaim from the current actual Coordinator
actor. Request alone does not resume work. Consumption validates the exact
approved journal record, source terminal attempt/revision, live manual epoch,
actual current Coordinator process/epoch, the in-memory permit from the initial
owner request, and a five-minute approval lifetime. A stale, changed, rejected, already consumed or expired
decision cannot be applied. The scheduler commits the Consume event and its
normal Retry action in one SQLite journal transaction. If the existing Retry
policy rejects (e.g. an active dependent), neither event commits. The resulting
Pending revision still requires the existing reviewed scheduler dispatch and
fresh attempt; no old runtime/tool/secret is resurrected. The manual actor is
revoked after success or uncertain commit and its history remains visible.

The sole existing StudyRunner hosts NativeResearchOwnerRuntime alongside
scheduled child attempts. Its reviewed native owner methods create the actual
Coordinator and manual actors. The initial owner request authorizes one prompt
to the exact current Coordinator, when idle; its scoped native list/decide
tools validate the real admitted invocation. On approval, the runner consumes
once without a second owner modal. No automatic retry after uncertainty or
restart. GPUI/VSCode still must mount the native actions; no browser approval
endpoint is introduced. Invalidated tasks remain manual-history-only, not
reclaimable.

An explicit close of the manual session withdraws the in-memory undelivered
request permit. Reopening creates a fresh actual manual epoch. A new request
for the same terminal source and Coordinator supersedes the old pending or
approved receipt; its original journal/decision remains visible with
`superseded_by`, but it is no longer eligible for native decision or consumption.
Same-epoch duplicate requests are still refused. These internal request/decision
mutators are crate-private; native owner and actual Coordinator invocation
ports are the only production entry paths.
