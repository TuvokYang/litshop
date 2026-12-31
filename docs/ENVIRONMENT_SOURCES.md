# Research turn environment

Delivery is scoped to a frozen (project, revision, task, actor epoch). The native
composer, its attachment path, a queue entry **at dispatch** (not enqueue), and
project-bound scheduler attempts use the same host port. Unbound/test actors do
not inherit a project. The transport sends a separate ACP text content block
marked as untrusted observations. The existing user/attachment blocks, fixed
system prompt, visible user history and compatibility envelope are unchanged.
Tool continuations and the compacted-transcript handoff itself do not inject a
new environment block. A fresh target actor's next ordinary user turn starts
with a full observed baseline. No silent prompt reassembly on configuration edits.

| Source | Actual evidence | Visibility |
|---|---|---|
| Time | Host UTC Unix seconds | Every fresh turn |
| Usage | Current actor's ACP context usage and available cumulative counters | Changed fields as a snapshot; unknown is not zero |
| Peers | Last loaded scheduler snapshot for that exact group/revision | Requires reviewed `list_study_tasks`; known task siblings, or top-level tasks for the coordinator. Only ID, title and state. |
| Files | Successful workspace transaction's committed receipt plus bound local author | Live subscriber only, same root/group/revision, other task. Requires transaction-list grant and enabled in-workspace reads. Relative path and operation, never bytes or absolute paths. |
| Shell / background execution | No production MXC execution emitter bound in this native session path | Omitted. No guessing from PATH, process environment, tool text or stdout. |

The port freezes its frame before the logical loop binds the wire payload. An
explicit normal ACP end-turn response, not a local turn ID, advances the
observation cursor. Unknown delivery is not acknowledged. Established turn
telemetry keeps the exact JSON frame SHA-256 and acknowledgement flag under
the existing actor/turn identity; this is an integrity receipt, not a stored
copy of the full environment. Raw model profiles, commands and file contents
are never part of the projection.

The projection is a bounded, process-local observation cache, not a filesystem
history scanner. An incomplete bounded projection is marked
`observations_limited`. The transaction receipts themselves remain in the
workspace journal, but legacy receipts do not durably identify the originating
task. Reopening a session does not reconstruct historical per-task file change
streams. Freshly observed clock/usage/project state can be projected again;
the native cross-epoch handoff does not replay vanished log bytes.
