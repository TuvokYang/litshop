# First explicit owner continuation journal contract (disabled)

This is the next independent stage after the disabled interactive mode
receipt and the queued same-worker SessionManager experiment. It adds
no live continuation sender, public tool, Coordinator trigger, new
session type or UI. All current appends of the new action are denied,
with no authority from a deserialized receipt. No alternate database.

The existing single scheduler Action::InteractiveOwnerTurn is keyed by
the exact original task/run, immediately preceding reviewed mode and
registered Agent receipt; it is a typed historical replay contract:

- AwaitingCheckpoint: one first actual logical terminal observation for
  the already recorded interactive attempt, same project/gen and
  task revision, epoch/remote hash/config, exact mode fingerprint, host
  logical ID and physical turn counters. Require available reviewed
  cumulative round/tool/byte headroom. It binds a durable transcript
  prefix commitment and current exact checklist/dependency commitments.
  The same original Action::Lifecycle sequence is committed into a
  bounded replay-derived rolling digest only for marked interactive
  attempts. A pending/interrupted question remains pending until
  explicit matching settlement, and a final completion report cannot
  be relabeled AwaitingOwnerInput. Existing OneShot/Resident event
  bytes and transition behavior are not altered.
- Claim: consume that exact checkpoint sequence once, with one fresh
  host request UUID and next logical UUID and digest of the approved
  safe owner input and final frozen provider wire. Text is not
  duplicated from the conversation archive.
- Intent: exact claim sequence, request and unchanged bound-wire
  digest. This is the event to make durable immediately before actual
  host send in a future admitted runtime.
- HostAdmitted: matching actor, exact reserved logical ID, physical
  turn and one increment of the previous started count, unchanged
  frozen wire. It is a *host send-admission observation*, not a model
  response or task success.
- RejectedBeforeIntent is valid only before any intent; after intent
  use Uncertain unless there is the actual exact HostAdmitted receipt.
  The original claim remains retained, no new claim/replay or
  automatic retry after any consumed checkpoint.

New records retain order and exact CAS using the original scheduler
sequence. Checkpoint/claim/intent/host admission recheck the exact
recorded active attempt, mode and tracked lifecycle/checklist/dependency
commitments. Refusal and uncertainty are distinct **no-authority
settlement** transitions: they retain the original immutable mode,
actor and exact active run/claim or intent sequence/request even if
the current checklist, dependency result or lifecycle prefix is no
longer admissible. After intent only uncertainty (not pre-intent
refusal) may settle stale admission; no new intent, HostAdmitted,
success or replay follows. The current writer still denies all new
owner turn events, including settlement.
An existing actual Finish or Recover (reopen interrupted task)
derives a separate retirement observation without changing original
claim/intent/admission history: an unresolved intention becomes
UncertainAdmission, not delivered or replayable. An ordinary retry is
a new run and never inherits old receipts. Stage-one unsupported mode
still cannot Finish(Succeeded), including replay. Historical records
cannot create a live actor. This stage deliberately has only the first
AwaitingCheckpoint and single subsequent explicit owner input, no
next-event or repeated checkpoint route.

## Current prompt and tool boundary audit

StudyAttemptReview and its exact approval reconstruct the initial task
prompt, including frozen owner Rules/registered role, delegated override,
saved graph binding and the reviewed pending handoff payload. Separately,
scheduled_native_prompt / xml_system_prompt and ActiveGrant::setup build
the reviewed actual native/XML tool surface and the single
AcpSessionSetup with exact task binding and role/grant current guard.
The held ActiveGrant, same LifecycleLease, actual session and
LazyTransport/catalog are the boundaries to preserve across a later
owner input. Do not rebuild the role prompt, recapture owner Rules,
reload MCP/Skills or create a new context on that input. Host
environment observations remain separate typed untrusted blocks and
the actual projected safe owner input must be frozen before intent.

AttemptAgentReceipt.prompt_sha256 currently commits the **first task
prompt**, not the full system-prompt and registered tool schema or
capability-state bytes. Stage-one mode fingerprint covers that existing
agent receipt; stage-two fixture's same physical actor is only a proof
experiment. Actual production activation additionally needs a reviewed
frozen setup/system-prompt/role/rules/schema commitment bound into the
mode launch receipt, exact unchanged actual session config, and the
legitimate same-session loaded tool state. Any explicitly authorized
dynamic loads still pass their existing host fence, not a new prompt
refresh. No profile values, provider credentials or device paths in
owner continuation metadata.

## Entry into production, after actual transport proof

The stage-two test-only sender is not this durable action's grant.
Actual owner mode review must atomically append Running + approved
mode, then capture live logical terminal and exact transcript/lifecycle
prefix from the same worker while retaining its concurrency slot.
Before the first continuation, the host must capture the real final
wire and environment in a move-only ready-window permit, reserve
completion/interruption/uncertainty event and byte headroom in the
sole scheduler, atomically append lifecycle suffix + AwaitingCheckpoint,
consume Claim and durable Intent with actual actor/grant/role/freshness,
and recheck that same permit at exact ACP writer admission. Persist
actual queue-admission receipt or explicit uncertainty; no model-
provided observations or persisted Ready flags suffice. Support
cancellation/revocation and same-worker final complete with authoritative
checklist/dependency fence and physical reap. The current stage
intentionally refuses final success and has no actual scheduling code.
Do not expose event-triggered tasks until this owner-first path works.

Source regression selectors (not yet compiled or executed):

- study_scheduler::interactive_mode::tests::interactive_owner_checkpoint_requires_exact_lifecycle_prefix_and_no_pending_question
- study_scheduler::interactive_mode::tests::interactive_owner_intent_recovery_preserves_exact_receipt_without_replay
- study_scheduler::interactive_mode::tests::interactive_owner_stale_source_settles_exact_claim_without_admission

These use only small test-owned SQLite journals through the same
historical replay fixture writer, assert production append remains
denied, retain old records on reopen, reject malformed/duplicate and
wrong-scope/wire/physical receipts, and distinguish pre-intent refusal,
possible-send uncertainty and host admission. They do not attest any
actual ACP transport, crash at a physical writer, approval, model
completion, production mode or Windows GUI. No live scheduler
integration or release change is claimed.
