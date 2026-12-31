# Research handoff journal foundation

The handoff foundation extends the existing exclusive, hash-verified
`study-scheduler.sqlite3` event journal. It creates **no second database,
task, claim, process, prompt injection, or permission grant**. The
scheduler's transaction, sequence, hash chain, lifetime lock, replay, and
commit guard are reused. Existing task revisions, TODOs, progress observation,
and provider history are not rewritten by handoff operations.

## Recorded data and owner-only port

- Handoff is an attributed, untrusted payload, not scientific fact or an
  authorization receipt. Evidence, experiment plans, results, verification,
  review request/feedback and phase reports share one record type.
- Identity consists of exact project UUID/generation, a stable host origin
  request UUID for idempotency, source/target endpoint and event sequence.
  The source and target cannot be the same. Task endpoints contain exact
  task revision and observed attempt; a pending target has no attempt.
  The distinct main coordinator uses its actual conversation, revision and
  session epoch, not a synthetic scheduler node.
- The source's actual attempt is checked at enqueue and its lineage is
  rechecked before offer/resolve. A finished source may retain its handoff;
  a retried, invalidated or superseded actor cannot automatically transfer it.
  When the scheduler retained a role receipt, its project generation must
  match. Legacy owner-retained tasks without recorded role receipts are only
  attributed to the reviewed project snapshot and attempt; the journal does
  not infer a launch generation or permit runtime delivery from them.
- The target is exact at enqueue and offer/resolve. No implicit rebinding
  to a new task revision, generation or active attempt, including a
  pending-to-running transition. A reviewed new handoff is needed; a future
  explicit successor/rebinding protocol may address this. This foundation
  intentionally does not implement `/newtask` replacement or auto-wake.
- The summary is at most 128 characters; the payload is bounded.
  Literature references retain current reference generation/status, stable
  unit ID, unit revision, matching normalized DOI if available, and optional
  PDF page/section locator. A detached/missing record remains historical
  metadata, not access to bytes. Artifact references require a validated
  workspace-relative path and SHA-256 version. The journal neither opens
  the artifact nor declares its content verified. Remaining TODO identities
  must be unresolved and belong to the source task or main coordinator.
- The same verification finding supports literature authenticity, citation
  support, experimental or code reproduction. Its outcome is a claim
  (supported/not supported/inconclusive) linked to the evidence in the same
  handoff. Citation support requires a specific original locator, literature
  authenticity a literature reference, and reproduction an artifact version.
  No outcome authorizes another tool or marks an entire research verified.

The `StudyStore::enqueue_handoff`, `offer_handoff`, `resolve_handoff`,
and bounded `handoff_page` APIs are owner-side only; no native/XML or
RPC tool has been added. They use the actual StudyProject snapshot lock and
review guard; the active host result guard checks the payload before append
and offer, and on owner read. A path/digest is a reference rather than an
execution argument. The target's separate existing tool permissions remain
authoritative when evidence is subsequently opened. No secret or absolute
workspace path field is provided; text is untrusted and screened, never an
instruction to fetch, execute or authorize.

## Queue state

```text
queued → offered (unique offer UUID + exact event revision + attempt count)
              ├ acknowledged_by_host
              ├ definitely_not_delivered → retry_pending (max 3 offers)
              │                           └ exhausted
              └ uncertain (terminal, no automatic retry)
```

The same origin request UUID and exact payload return the first enqueue
receipt. The same UUID with different data is rejected. An offer/resolve
checks source lineage, target revision, project generation and its current
offer UUID. No delivery is automatically retried or inferred on restart.
An offered row persists after reopen without becoming an acknowledged row.
The owner must explicitly resolve uncertainty; **acknowledged_by_host is only
an inbox receipt, not proof of ACP delivery or model processing**. New offers
are bounded per target revision/generation and all records are retained
within the global journal/record bounds; stale generations remain available
as historical data, but cannot be consumed under a new generation.

## Exact API admission and both historical views

`handoff_history_page` reads the same journal ID and sequence from its source
(Outgoing) and target (Incoming). Terminal tasks and old project generations
remain inspectable by the reviewed owner. This is not two messages or two DBs.

Before the initial launch review, `prepare_handoff_delivery` freezes at most
eight exact pending-target records (64 KiB total), including payload hashes and
the batch hash. The dispatcher can show this immutable batch in the existing
reviewed prompt, preserving trusted host event metadata separate from untrusted
research text/evidence. Do not reopen or reassemble it after approval.
After a real scheduler attempt consumes precisely that pending revision,
the host adapter must verify SessionManager Ready/idle, exact local conversation,
epoch, project/generation/task/attempt transcript binding and live authority in
the guard. Then `claim_reviewed_handoff_delivery` consumes the move-only prepared
batch before any API admission. It writes the exact event, host request ID,
payload digest, attempt and session epoch in one journal transaction.
`resolve_handoff_delivery` records one actual admitted turn or uncertainty using
its move-only receipt. Admission does not prove wire delivery or provider
completion. A crash after the claim is left in ApiClaimed; no automatic replay,
even after restart. This port has not yet been connected to actual dispatch.

## Exited task requesting new work

A manually opened historical conversation is a separate host session, never
the old scheduler attempt. Its host adapter may record `request_task_reclaim`
with exact terminal revision/attempt, manual session epoch, and active
Coordinator conversation/epoch. A decision uses the existing accepted
`CoordinatorControl` (including deduplicated native control when present), and
`decide_task_reclaim` records approval/rejection without modifying old task,
attempt, outputs, permissions, or graph. Read-only `task_reclaim_history`
contains no model profile fields. The future runtime must verify actual
manual-session identity and consume an approved decision exactly once at a new
reviewed attempt admission. Approval alone is not a launch grant; archival
invalidated tasks remain terminal. This change does not implement manual
conversation opening or actual dispatch/UI/RPC.

## Live scheduler and owner-scoped RPC

The final reviewed launch prompt includes the frozen handoff batch as JSON
data, explicitly separated from trusted task/role instructions. The existing
launch approval covers the exact reviewed bytes, not another per-event dialog.
An omitted or newly changed pending batch invalidates the review. At the real
first Ready ACP session, the host fences exact transcript scope and epoch,
durably claims all frozen event IDs once, then admits exactly one initial turn
under the same SessionManager actor lock. The journal marks ApiAdmitted only
with the actual local admission watermark, never inferred model delivery or
completion. A failed/uncertain admission is not replayed. The visible ordinary
task transcript keeps its original instruction; incoming/outgoing cards come
from the sole journal, not duplicated prompt text.

Read-only application protobuf tag84 `ReadHandoffHistory` is available only
under the existing reviewed progress root, exact project/generation and frozen
journal head/view/session. Source and target each see the same original event
ID with direction. The bounded list contains metadata cards (not full payloads);
an explicit event_id detail selection reads the original Enqueue SQLite row
only, verifies the captured payload digest and unchanged head, and returns
typed references/artifacts/TODO IDs/verification findings. No provider profile,
absolute path, unrelated research or execution authority is serialized.
