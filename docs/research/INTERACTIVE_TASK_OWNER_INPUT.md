# Interactive task owner input: controlled staged admission

Status: independent source-only experiment based on the controlled worker
admission tree `0c64a464cdd98a340fe4a3d8c10cf2e8c893f9a6`. The preceding
worker-admission test and this new fixture await actual compilation and
execution. Earlier accepted same-worker/owner-intent reducer/CAS tests do
**not** establish that this combined lane works. No production activation,
ordinary task success, RPC/GUI control, Coordinator event delivery, or
provider second input is included.

## One existing owner and one immutable message window

- The actual existing StudyRunner owns the existing StudyStore and its
  exclusive scheduler lease. It must already have the actual controlled
  sealed worker parked at a verified first logical terminal, not merely
  a reported ACP Ready state. Scope includes the original frozen launch
  revision and the durable Running revision, task/run, session epoch,
  actual remote hash, configuration, launch seal and physical transcript
  prefix. The real role, lease and lifecycle must remain current.
- The host supplies one v4 request identity and the exact displayed
  scheduler cursor. The Plugin's opaque move-only preparation reuses the
  existing SessionLoop reservation and PreparedFixture. It snapshots only
  structural state and immutable/cloned references under the actor State
  lock, releases that lock, verifies the real ordered archived transcript,
  checks actual authority and computes the safe projected owner text and
  environment-bound wire, then rechecks the same structural actor,
  budget/capabilities/authority identity and actual untouched writer
  generation to reserve once. The authority callback, result policy and
  archive I/O are not invoked under the State lock in this new preparation
  and pre-CAS path.
- The same reserved window cannot prepare another request, even a different
  UUID; no queue or fall-through generic send. The host retains the
  original checkpoint, never recomputes it from later checklist/lifecycle
  changes. The actual live LifecycleLease snapshot must reproduce its
  exact ordered prefix with no pending question, completion or revocation.
  The frozen safe body stays private and the scheduler gets only its
  digest and the exact provider-bound wire digest.
- The sole scheduler's private controlled review owns the prepared message,
  exact head and three adjacent events: AwaitingCheckpoint, Claim, Intent.
  Their existing reducer validates current mode/role/graph/checklist/
  dependency commitments and the exact per-window sequence and globally
  unique request/logical IDs. The actual single SQLite transaction uses
  the existing exclusive head CAS and precommit guard. The test-only
  admission can authorize only those exact events at their exact sequences;
  ordinary append and every production current append still reject them.
  Existing terminal/recovery capacity is additionally reserved for one
  settlement per live claim/intent.
- Refusal, a stale cursor or a changed actual authority does not publish
  a partial triplet. A durable intent itself never proves a send. Dropping
  the returned opaque commitment does not release the reservation or
  trigger a retry. Existing Finish/Recover retire its exact historical
  state as uncertain admission. The controlled fixture closes and reaps
  that same actor; it never fabricates dependency success.

## Reproducible next independent actual gate

Use a Linux isolated test environment, with fresh temporary HOME and XDG
config/cache/data roots, writable TMPDIR, and `python3` available through
`/usr/bin/env`. The local controlled subprocess does not use an external
provider. Normal Cargo uses the nondefault Plugin dev-dependency feature
through the Research tests (resolver 2):

```sh
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_owner_input_stages_exact_cas_without_replaying \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_interactive_workers_park_and_hold_scheduler_slots_until_reaped \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_reviewed_interactive_running_mode_cas_is_atomic_and_never_spawns \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-research --lib study_scheduler::interactive_mode::tests::
```

Manual isolated dependency builds must explicitly pass
`--cfg 'feature="interactive-test-lane"'` to the Plugin linked into Research
unit tests. Do **not** enable that feature in ordinary product builds.
The new test covers real first logical Native and XML turns × 4 scenarios:
durable triplet, owner decline, changed checklist/head, and late real
transaction guard refusal. It asserts no duplicate request or window,
no stale displayed cursor, no partial triplet on denial, actual worker
reap and preserved reopen history with exact uncertain intent/no replay.
The controlled peer deliberately rejects any second input; physical first
turn counts remain Native 1 / XML 3 per scenario. Tests are source only
until the separately scheduled actual gate runs.

## Next exact release boundary (not implemented)

Reuse the Plugin's actual existing generation-bound writer observation
and logical turn transport for a **consumed** durable intent, not a new
generic message route. In a bounded private controlled test, the sole
StudyRunner can retain its exclusive mutable StudyStore ownership without
polling other journal authors between exact intent validation and positive
writer observation. There is no SQLite transaction held across the actual
provider dispatch. Worker rechecks sealed owner bytes, original archived
prefix and real role/lease/lifecycle/epoch before local journaling and again
in the existing pre-writer callback outside State and writer-admission locks.
Only a true observation of the exact cancellation-generation writer queue
bit is positive HostAdmitted evidence. A false/unknown/late/unavailable bit
is never proof of non-delivery or permission to retry; settle uncertainty
and close/reap. Actual provider terminal and exact lifecycle completion
need independent validation after admission, not inferred from a queue
bit. Existing controlled ordinary success remains prohibited.

For production asynchronous delivery, preserve the same sole-writer
authority: the owner intent reservation must fence mutations to the exact
recipient's checklist/lifecycle/dependency/graph/role until real writer
admission or uncertainty is settled. An advisory snapshot, polling a
journal head or a boolean checked before dropping a mutable state lock
does not by itself establish this ordering. Enforce cumulative logical
input/provider round/tool call/byte budget across both actual logical
turns and keep the one original absolute attempt lifetime; the present
controlled batch only tests the initial remaining input bound and
reserves settlement capacity, not full cumulative production policy.
Opening an already recorded history record cannot activate an actor.


## Controlled second-input and final-completion checkpoint

This followup extends the same experimental branch (no production capability).
The sole existing StudyRunner consumes the exact durable intent once. It
does not poll another journal author until positive actual writer-generation
observation or explicit uncertainty has been persisted. No SQLite transaction
is held while waiting. The real worker rechecks its frozen source transcript,
current role/lease/lifecycle, exact logical identity, and disclosure at both
journal and writer boundaries. A denied/unknown observation does not imply
unsent and cannot authorize a repeat. The owner actor is closed and reaped.

The controlled two-input worker uses one absolute lifetime and one
cumulative provider-round/tool/byte budget: the second logical reducer gets
only the first's remaining allowance. The actual completed logical receipt
must match the same local actor, remote digest, epoch, config, sealed setup,
original archive prefix, admitted logical ID and exact physical sequence.
The Plugin reads and hashes every completed physical transcript before a
private final observation. A positive queue bit alone is never completion.
The sole StudyRunner still checks the real lifecycle completion report and
authoritative checklist/dependency state, revokes and joins the actual
worker, and commits the exact final receipt plus Finish in one journal
transaction. Replay checks the adjacent final receipt and its matching
recorded lifecycle/output digest and cumulative counts. Generic current
writes and ordinary production builds continue to deny interactive mode,
admission and final success. Unknown provider or journal outcomes must not
cause replay; no production UI or Coordinator auto-trigger is introduced.

Actual acceptance **pending** for this new source. In addition to the prior
filters, run (isolated device config/data/home/TMPDIR):

```sh
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_owner_intent_reaches_same_native_xml_worker_once_and_settles \
  -- --exact --nocapture
```

This fixture covers positive and actual before-writer denial in both Native
and XML, verifies the writer callback was reached, one process and same epoch,
exact durable second-input physical transcript, no repeat, correct actual
final lifecycle report and successful result only after the worker reaps;
denial records uncertainty and never accepted scientific success. Reopen
the original scheduler history and compare exact rows. A real provider
or production interactive mode is not being claimed.
