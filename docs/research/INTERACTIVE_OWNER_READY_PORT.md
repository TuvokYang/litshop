# Exact first owner continuation: implementation boundary (alpha.71)

This is independent source research following alpha.71 6bd2ff2 and
the Stage2/3 test-only integration 8bc80eb. All current interactive
journal appends, real mode launch and automatic event delivery remain
disabled. Reuse Stage2's actual SessionManager tests and Stage3's
existing same-journal reducer; do not introduce another ledger.
No test-only fixture grants authority. This note includes the narrow
cross-layer identity validator source test, not a provider test result.

## 1. Separate two real revisions

In alpha.71 StudyRunner::approve_inner retains the reviewed pending
task, obtains Claim, builds the AcpSessionSetup with
TaskAttemptBinding.task_revision equal to that original pending
revision, commits Running and then opens the provider. Claim writes
TaskRecord.claim_from_revision. Running writes a *new* revision.
Both have a role: the stable SessionLoop binding continues to use the
first, while the scheduler's first owner checkpoint uses the current
Running revision from the exact mode receipt. Never modify the
launch binding mid-session or compare them as equal. For the first
owner continuation, require both revisions exactly (same project/
generation/task/run and registered role/agent receipt). No additional
persisted revision is needed if the existing authoritative Claim and
Running evidence is retained and validated.

The new research test `study_scheduler::interactive_mode::tests::
interactive_ready_identity_distinguishes_launch_and_running_revisions`
joins existing AwaitCheckpoint, TaskRecord, LoopBinding and
LoopTerminal types in a disabled pure identity check. It rejects a
Running revision substituted into the original launch, a Pending
revision substituted into the checkpoint, changed project/gen/task/
run/epoch/config/profile or plain/non-completion transport, and an
incorrect logical terminal/counters. Native first logical input is
one physical provider round; XML may have multiple. The helper
accepts data-only metadata and is test-only; successful comparison
cannot append a live event or prove actual worker liveness, writer
admission or transcript integrity. Test source only so far.

## 2. Existing actual host seam to promote, after Stage2/3 acceptance

- Stage2 `SessionLoop` fixture reserves one host request UUID and next
  logical UUID; `FixtureReady::observe` requires exact live
  task-bound completion catalogue, same terminal and config, actual
  physical idle, no queued/config/compact/verification/worker/tool
  review/disclosure, complete untruncated transcript, exact epoch and
  counters. Promote the *same* implementation into a private typed,
  move-only Ready reservation. No generic later fresh send, queue
  resume, compaction, model/config mutation or role replacement while
  this mode is live. Keep ordinary one-shot/main/independent/resident
  paths unchanged. The caller must have already obtained an actual
  reviewed interactive launch, not a boolean or deserialized marker.
- `State::publish_logical` consumes SessionLoop's move-only pending
  receipt after physical transcript finalization; public
  `logical_terminal` only projects the stored LoopMachine terminal.
  Capture the exact AwaitingOwnerInput receipt in the existing
  publish path (expiring on close/revoke/config/stale source). Do not
  reconstruct Ready eligibility from a repeated status projection.
  SessionManager retains receipt and actual worker weak identity
  until exactly one reservation consumes it. Receipt also needs exact
  archived current actor physical transcript prefix commitment; a
  truncated/missing archive or failed persistence cannot qualify.
- Actual loaded tool state is already bound to the same held
  LazyTransport view. At launch, seal the real projected system
  instruction, native visible exact schema / XML catalogue, reviewed
  transport, exact task binding, owner Rules and role/graph setup.
  Existing AcpSessionSetup compaction digest is an implementation
  analogue (not a compaction request or a substitute for this seal).
  It currently hashes system prompt/schema/catalogue/transport but not
  task-attempt binding. SessionManager::open binds actual transport
  and AcpClient later applies result-guard system-prompt projection.
  A real seal must attest **those exact admitted bytes**, reject
  silently changed instructions or schemas, and not rebuild the
  prompt on continuation. Native/XML and result guards continue to
  enforce dynamic explicit loads in the same session; no reload.
- Stage2 `PreparedFixture` is a useful model for one private prepared
  payload: project the owner's text exactly once under current
  ResultGuard; prepare environment exactly once; retain complete
  scoped_binding bytes, visible safe input, environment delivery,
  next physical counter, current config and context budget; take
  host-generated IDs under the State lock. Public preview describes
  safe input and exact owner request; it cannot contain permission
  or profile internals. Do not persist wire/system prompt or keys.
  Consume/drop the reservation on explicit denial, expiration or
  stale review. A spent window may not be silently reserved again.

## 3. Same-journal CAS and actual admission ordering

The existing Stage3 AwaitingCheckpoint/Claim/Intent/HostAdmitted/
RejectedBeforeIntent/Uncertain records are the durable contract. Use
the sole scheduler owner; no second lock/store or worker-written
SQLite log. Introduce only a host-only preparation/consume port with
private move-only receipt fields. The actual permission remains the
held ReviewedStudyRole/executor+grant+LifecycleLease, frozen setup,
role and graph pin, and same worker under Stage2's exact guard.

1. After first verified provider logical terminal, keep attempt
   Running and slot occupied (do not enter the existing OneShot
   Closing branch). Runner drains exact LifecycleLease suffix,
   confirms no pending tool/owner question or completion, validates
   scheduler checklist/dependency and the active launch binding.
   Append the suffix and AwaitingCheckpoint to the same journal under
   the actual Ready guard (before consuming current recipient input).
   Do not add an owner-facing control until this observation really
   succeeds. Reopen still interrupts and never recreates Ready.
2. Owner selection binds the unique checkpoint sequence and exact
   prepared payload to a move-only reservation. Append Claim then
   Intent through scheduler CAS with full live authority. Claim is
   once; safe rejection if durable claim exists but no intent
   completed. A returned or uncertain commit after write must fault
   the scheduler and retain the owned process until reaped. Never
   issue a prepared send based on a success-looking projection when
   SQLite commit/sync result is unknown.
3. Before authorizing new effects, extend append_guarded capacity
   reservation with finite active interactive budgets (remaining
   checkpoint/intent/settlement events and bytes, bounded lifecycle
   suffix and terminal/recovery headroom). Existing active terminal,
   claim and summary reserves remain. If capacity cannot be proven,
   refuse launch, or stop before using a new reservation; reserve
   settlement capacity until exact terminal state/retirement.
4. Commit returns a move-only digest/sequence bound to the exact
   reservation (not a serialized event or caller boolean). Plugin
   receives this private host receipt only on a real reviewed runtime
   port; revalidate exact State, actual worker identity, current
   authority, disclosure and context budget. Reuse prepared wire and
   environment in the existing send_locked_reviewed/TurnRelease lane
   and actual provider payload permit. No extra source projection may
   silently modify reviewed bytes. Scope guard that can read the
   project is evaluated **outside** State/writer-admission locks;
   exact in-memory State and a revocable authority witness are
   checked again at the final boundary. Do not reenter scheduler
   SQLite from worker callbacks while the scheduler owns its write
   transaction (deadlock and competing authority).
5. `send_locked_reviewed` currently returns after mailbox try_send;
   started_turn_count increments for this local admission, not
   transport. Worker verifies before transcript journal, claims the
   exact LoopPermit payload, then actual ACP send_prompt checks its
   before_writer guard. A future receipt must state exactly which
   actual boundary was reached: local mailbox is not proof of
   transport writer admission or provider acceptance.

   There is already a suitable **exact-generation observation**
   in alpha.71, without a new callback inside the transport mutex.
   AcpClient::send_prompt encodes the bounded packet, checks release
   plus existing session authority outside its short admission mutex,
   acquires the current `prompt_enqueued: Arc<Mutex<bool>>`, checks
   cancel, performs writer.try_send(line), and only then sets true
   under the same lock. CancelHandle clones the exact cancel flag
   and enqueued generation; retire_cancel_handle replaces both Arcs
   while old clones remain exact. The worker already captures
   `dispatch=client.cancel_handle()` before its prompt invocation.

   **Do not reuse the current prompt_enqueued() getter as a
   positive receipt.** It maps a poisoned lock to true, deliberately
   conservative for cancellation classification. The new internal
   observation uses nonblocking try_lock, returning known
   true/false only on a healthy acquired lock (busy/poison unknown);
   exact generation equality checks both Arc::ptr_eq identities. No raw worker handle or provider metadata crosses the
   model/GUI. In the existing worker pre-dispatch path, bind the
   actual dispatch generation once to the reserved next logical
   ID/physical counter/request/epoch/config/bound digest after
   verifying the reserved State.cancel generation; this is not an
   acknowledgement. The sole scheduler's poll observes the bound
   generation outside State locks. Emit one private exact receipt
   on known true from this actual writer queue; otherwise wait while
   live or classify unknown after Intent on loss/revocation/reap.
   Recheck exact actor/intent and live source fence before durable
   HostAdmitted. A stale source can only settle Uncertain. No DB or
   arbitrary callback is needed under the writer mutex, preserving
   existing cancellation ordering. A pre-queue false observation
   alone does not prove no future enqueue; never turn it into a
   pre-intent rejection or retry.

   The subsequent independent test-only dispatch-witness patch
   demonstrates this exact observation in the real worker lane.
   PreparedFixture captures the original cancel generation at Ready;
   the move-only PreparedWriterWitness travels in the existing
   InteractiveFixture release. After State's actual logical payload
   claim, the worker checks the frozen request/epoch/config/logical/
   physical/digest, then compares the actual AcpClient generation to
   both the reservation and current State.cancel. It binds exactly
   one handle to a bounded private observer channel; the observer
   cannot obtain a receipt until that same generation is observed
   healthy and true. No worker callback at writer lock, no positive bit
   manufactured, no queue/prompt changes outside the test-only lane.
   The receipt is move-only, once consumed, and historical only even
   if the exact generation has retired. It is not an authority to send.

   New controlled Native/XML fixture assertions reject stale request,
   logical ID, epoch, config, physical turn and digest, verify empty/
   disconnected channel cannot produce a receipt, and take the exact
   actual receipt once after retirement. New actual late-writer-denial
   mode deliberately denies the existing release guard after logical
   payload claim, preserving the locally journaled owner input but
   observing no writer admission or final completion and reaping the
   worker. The previous pre-mailbox refusal still retains no added
   transcript. Added assertions are source only so far; the earlier
   Stage2/3 test acceptance does not attest this new witness.

   A known true proves exactly a local writer queue admission, not
   OS pipe bytes, provider execution or response. A packet can fail
   after admission. Public behavior, cancel handle semantics and
   actual writer mechanism should remain unchanged until the
   reviewed first owner port consumes this observation.
6. If exact recorded authority or worker receipt unavailable after
   Intent, settle uncertainty using Stage3's separate no-authority
   settlement route. Refusal before durable intent or uncertainty
   after it cannot create a new ready window or admit/send; stale
   checklist/lifecycle/dependency no longer blocks settling the
   exact old claim/intent. Stop/revoke/reap the same owned worker.
   Do not retry or use the resident/tool-free task route to bypass
   proof. Finish/Recover retains original journal evidence.
7. The first experiment permits exactly two explicit logical
   inputs on one attempt (one continuation); cumulative actual
   rounds/tool/byte/lifetime including idle window are enforced
   across both LoopMachines, not reset by instantiating a second
   one. LifecycleLease completion remains mandatory once for the
   entire attempt, not per logical turn, and never renew it via
   independent chat renewal. Final verified normal logical terminal
   plus actual complete report, checklist/dependency fence and
   joined real worker use the existing final success path only
   with an additional explicit admitted final interactive receipt.
   Stage1/3 currently hard deny that success; do not remove this
   guard before the production actual acceptance.

## 4. Minimal next real acceptance gates

After Stage2 (actual controlled same worker native/XML) and Stage3
(actual private historical reducer) pass, use a single test-owned
StudyRunner, genuine reviewed project role and LifecycleLease,
temporary SQLite scheduler, real controlled ACP subprocess. One
reviewed child, two owner logical inputs, native and XML separately.
Verify one physical process/remote/epoch, exact both revisions,
one checkpoint/claim/intent/writer admission receipt, real prior
transcript and environment once, same setup/role/tool scope, intermediate
no final success; then actual final report and joined worker success.
Withhold production mode switch until those paths and failure
fixtures pass: stale role/source before intent, stale after commit,
cancel before writer, wrong worker/epoch/config, corrupt/truncated
archive, insufficient reserved journal capacity, duplicate/reopen
request, crash/lost response after durable intent, missing completion,
no active worker after shutdown. Exact negative fixtures must leave
no unintended provider sends or replay. Stage2's in-memory fixture
intent is not this durable test; Stage3 cannot attest a live worker.

No Coordinator automatic event routing, recurring request, generic
active recipient command, GUI or RPC activation is included here.
The remaining blockers genuinely require the actual launch seal,
move-only checkpoint ownership and worker receipt boundary plus
scheduler CAS and real tests, not another provisional event schema.
