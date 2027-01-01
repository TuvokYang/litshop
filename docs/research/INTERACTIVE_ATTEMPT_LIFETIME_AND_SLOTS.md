# Interactive parked lifetime and owned worker slot (independent proof)

This source experiment extends the disabled Stage2 test-only worker
lane, not StudyRunner's real scheduler. Production interactive launch
and all Stage1/3 authoring remain denied. No new slot scheduler, event
routing, model/API or GUI. The complete two-held/third-researcher
acceptance cannot currently be connected to the actual scheduler.

## Actual existing slot and reap boundary

- `study_scheduler.rs::StudyStore::claim_ready_with_resident` counts
  all durable Claimed/Running tasks, then computes
  `max_active.saturating_sub(active)`, chooses only exact reviewed
  Pending task revisions with usable dependencies and appends Claim.
  It does not count physical ACP Ready as an available slot.
- `study_runner.rs::StudyRunner::approve_inner` separately requires
  `s.active.len() < s.max_active` before reviewed claim/launch.
  `poll_delegated_runs` also stops when `active.len() >= max_active`
  before selecting a group candidate. No extra per-interactive counter.
- `RunnerState::poll_one`, Phase::Closing, first waits/joins any actual
  owned XML job, then calls `SessionManager::forget_closed`, which
  refuses a still-running worker and joins/removes only an actually
  returned worker. Only after the exact final receipt, grant revoke
  and durable `finish_terminal` does the normal runner remove its
  Active entry. A durable failure faults/reaps the owner, not silently
  start another task. Worker close request/Ready/terminal metadata is
  not physical reap.
- Existing `study_runner::tests::actual_study_scheduler_dag_concurrency_review_and_cancel`
  and actual group fixture
  `study_runner::actual_child_runtime::actual_native_group_delegation_auto_dispatch_two_children`
  exercise the real existing one-shot scheduler capacity/cancel path;
  the new component proof does not replace or rerun them.
  The current scheduled OneShot path still closes after the first
  terminal. ResidentVerifier is separately tool-free and is not an
  interactive owner-input substitute.

## One fixed absolute lifetime, including parked owner wait

Stage1 interactive limits already include max_lifetime_ms. To prepare
real mode semantics, Stage2's test-only SessionLoop now records one
FixtureLifetime at explicit initial enable before first input, and
never replaces it. Its actual physical LoopMachine receives the
remaining duration against the same absolute Instant deadline at
creation; both first and second logical machines expose that same
deadline to test assertions. XML physical continuations do not renew
it. Parked Ready eligibility, preparation, owner claim/intent review
and later input all require this live deadline. The worker's actual
last writer-release callback is wrapped only for the fixture, checks
the same deadline before and after the existing guard (including
first/continued physical prompts). No production runtime state,
policy or scheduling changed.

The fixture clock normally uses actual monotonic Instant time. Tests
can monotonically advance it once to its original fixed deadline;
there is no ability to reset the deadline, move backwards, or change
other clocks. This avoids a flaky wall-clock sleep and is **injected
expiry**, not a measured natural timeout or OS scheduling proof.
An active LoopMachine's real deadline remains the fixed original
Instant. No staged clock value is persisted or exposed to the model.

The controlled subprocess fixture selector
`acp_sessions::interactive_fixture::tests::actual_same_worker_interactive_fixture`
now contains the prior Native/XML success, host refusal and late
writer refusal cases plus:
- Parked expiry: real physical Ready and verified intermediate
  logical terminal, advance the same attempt clock; reject fresh
  prepare, generic send and reset. Historical first transcript is
  intact; actual old worker still lives and remains counted, even
  after close request and physical return until actual join/forget.
  Only explicit close plus reap removes it. No final completion.
- After in-memory intent, before mailbox: advance the same deadline,
  real send admission refuses, no new archive/writer entry/receipt,
  no fresh retry; close/reap old worker.
- At actual writer boundary: after real worker exact claim and local
  archive, a fixture guard advances clock, then returns its original
  allowed boolean. The actual independent deadline recheck rejects
  before queue entry, so owner witness is false/None, no provider
  completion and no replay. Local failed owner prompt remains
  archived; one physical worker is reaped.

The tests additionally compare both real LoopMachine deadlines to
the original fixed deadline in actual Native/XML success. Source
only so far. Earlier Stage2/3 accepted results do not attest these
new lifetime/witness assertions. No actual build was started here.

**Not proved yet:** automatic hard interruption during an in-flight
ACP provider wait, watchdog cancellation/reap, cross-crate durable
mode and same-journal claim/intent admission, real parked scheduler
slot, or the queued third researcher. The fixture explicitly closes
expired worker; expiry by itself never retires it. A real integration
needs the sole Runner to observe monotonic absolute deadline from
reviewed launch (not first prompt), revoke any pending owner
reservation, actively cancel/close the same worker including any
in-flight XML worker/provider, and only finalize after actual reap.
Do not rely on LoopMachine::Tick while blocked in the ACP prompt.
Finite cumulative round/tool/byte budgets and journal terminal/
settlement reservation remain separate requirements.

## Next actual scheduler acceptance (blocked until real mode admission)

Use the existing test-owned StudyRunner/StudyStore and real controlled
ACP processes with reviewed project role bindings. Set max_active=2.
Have two independent researcher tasks A/B with genuine interactive
scope, no dependency between them, each first logical input ends
AwaitingOwnerInput without complete. Third researcher C is Pending
under exact reviewed scope, and dependent D consumes A's eventual
success only. Use explicit owner input, not Coordinator automatic
event routing; manual historical chat and top-level Coordinator
remain their separate existing actors.

1. A/B acquire real journal Claim/Running+reviewed mode, launch actual
   workers, then exact AwaitingCheckpoint+physical Ready. Assert
   Running, active_count==2, both owned worker identities/epochs,
   no current completion, and C remains Pending despite repeated
   real scheduler/group polls. Neither expiry nor a status view can
   free a slot. Scheduler state and actual worker identity are checked
   together, not a test-side fake capacity queue.
2. Inject A's monotonic deadline at parked owner input. Assert
   subsequent admission/prepare rejects, no transcript replay, no
   final report or usable dependency result. Runner enters Closing,
   revokes pending input and closes actual owned worker. Hold actual
   child or XML job return with a controllable fixture gate; C remains
   Pending through this interval despite close request. Release the
   gate, observe actual join/terminal journal, then C may start once,
   max live workers remain 2. Repeated polls cannot duplicate C.
3. Repeat from exact durable Stage3 Claim/Intent point: expire before
   writer; current authority no longer allows dispatch, exact old
   intention may only settle Uncertain (or later retired uncertain
   via actual Finish/Recover), never claim no delivery from unknown,
   never replay to the same/new actor. If writer admitted, only an
   exact matching historical queue observation is eligible, not a
   final success. A stale/revoked source still settles uncertainty.
   The current Stage2 in-memory intent/refusal fixture is emphatically
   not this durable acceptance.
4. B's explicit fresh owner continuation must keep its own initial
   deadline and same task/run/epoch/worker, exact role/graph/capacity
   and cumulative budget. On actual final complete report and reaped
   worker, success may become usable only via the future reviewed
   interactive final receipt. Expiring A does not grant D success;
   C's launch does not change B's deadline or scope. No task may be
   restarted automatically after reopen.

Do not activate production until these actual assertions, crash/
uncertainty and existing one-shot/Resident/Coordinator/manual
regression paths pass. Stage1/3 deliberately reject mode/success today.

## Actual controlled acceptance against alpha.72

Exact source `6f280a55e5cc8419441e68665f8a06c22c10bdc6` passed locked offline Plugin test-agent and Research metadata (2m11s) and 12/12 selected Rust tests. Six Plugin tests include the actual seven-process controlled Native/XML fixture: successful same-worker continuation in both transports, pre-mailbox refusal, actual final-writer refusal, and deterministic expiry while parked, after prepared intent, and at the actual final writer boundary. Nonblocking writer-generation observation and busy/poison uncertainty were also exercised. Six Research SQLite tests verify exact launch/current-running identities, lifecycle prefix, claims/intents, recovery and disabled historical mode; they do not connect the journal to a production live worker. Initial Research codegen was killed by a resource limit before test execution; relinking the identical source and experimental Plugin with the available two-CPU process affinity passed all six. No test assertion changed. The production build graph remained untouched. Full two-held/third-queued real scheduler acceptance and production activation are still outstanding.
