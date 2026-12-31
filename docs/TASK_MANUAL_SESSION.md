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
