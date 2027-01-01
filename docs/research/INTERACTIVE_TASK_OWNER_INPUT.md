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

## Exact native-owner review response (controlled test gate)

The owner-input route remains **test-only**. Its previous move-only review
bound safe owner input and the frozen wire but exposed only digests and
accepted a direct fixture Boolean decision. That was not yet a truthful
native review entry. The existing controlled route now presents an immutable
host-local review view of the **actual projected safe owner text** (not raw
credentials and not a fabricated re-projection), exact task/run and schedule
cursor, request identity and an independent review digest over the original
head, three ordered CAS actions and exact safe input. The frozen provider/
environment wire stays private. A future native renderer shows the exact
safe text and current role/task context, not raw internal UUID or JSON.

The same controlled owner view holds a private one-way lifetime token.
A native decision consumes the exact request and review digest, proves
pointer identity of the original lifetime, and explicitly approves/declines.
An unrelated live token cannot borrow approval. It is not serializable or
reconstructible from the historical journal. Revocation is irreversible.
The same lifetime is checked at the actual transaction precommit guard and
travels with the move-only durable intent. After intent, a revoked lifetime
or stale held actor records exact no-authority Uncertain, closes/reaps, and
never creates a new Ready window or retries the prompt. The before-journal
source/role/lifecycle proof and existing actual before-writer callback both
check that same token; a writer callback can genuinely retire it. Positive
writer settlement also checks lifetime in the real head-CAS commit.
Only a known rolled-back settlement and unchanged healthy journal can
downgrade to explicit uncertainty. Unknown disk/commit outcome faults the
store; it is not retried. A historical writer queue bit is not a provider
success or permission to run again.

The existing actual controlled Native/XML tests now require the exact
native presentation (including a controlled known literal projected to a
different exact owner-safe sentence), test wrong review digest and unrelated owner lifetime
in addition to owner decline, stale checklist/head and late commit denial.
The real second-input fixture tests success, revoke the same lifetime
inside the actual before-writer callback, and revocation of an already
durable intent before local prompt admission. Assert actual provider
process/frame counts, matching transcript prefix, no invented terminal,
Uncertain when revoked and replay-safe original SQLite history after
physical reaping. No separate DB/schema/production feature or native UI/RPC
is enabled. Rust source syntax only in this checkpoint; actual locked
type-check and real tests still required.

Remaining production work is deliberately not hidden: a real trusted
native host modal/owner action must own this immutable review and live
lifetime, route close/cancel to the existing scheduler, and run the same
CAS/release logic through the **sole background StudyRunner**. Production
cannot hold the entire scheduler idle during multiple actors indefinitely;
an explicit bounded exact task/actor reservation must fence relevant
concurrent lifecycle/checklist/dependency/graph/role authors until writer
admission or uncertainty settles, without ever holding SQLite or State
across remote waits. The original test-only held-runner lane proves one
two-input sequence but does not yet provide that asynchronous production
reservation or Windows/native GUI acceptance. No role switch, automatic
Coordinator trigger, generic send or public endpoint is authorized.


## Alpha85 linked prerequisite and asynchronous scope-reservation follow-up

Exact source `f616f1c78bfd074295b28f6417369bb1c8ceb6e8` (normally merged
with Alpha85 dev) was built with the locked Research test graph. Four
actual controlled Native/XML tests and six historical store/replay tests
passed (10/10). This proves the preceding test-only same-worker
continuation, real writer witness and owner-review lifetime; it does not
authorize a production mode or provider. The ordinary production
Plugin/Research graph still excludes the interactive fixture lane.

The next **test-only** checkpoint consumes the exact original durable
intent at its reviewed head, then holds a private move-only bounded
writer observer in its own existing Active run. The sole StudyStore
creates an ephemeral reservation from that consumed row. Every existing
sole-writer append checks the forecast projection against the original
actor, row sequence and claim, graph/agent receipt, checklist,
dependency fences and original lifecycle prefix. Only an exact
private reviewed settlement for that same row can transition it.
Unrelated rows may advance the global head; no changed owner review is
restamped and settlement still uses the current healthy head CAS.
The reservation has no replay/open authority and is not persisted
as a new queue or schema.

The normal scheduler poll settles the real local writer observation
before it projects this run's possible follow-up lifecycle suffix.
It does not block the UI or sibling poll on a remote response. A
before-writer guard checks the same approved owner lifetime, held
lease, role and original live lifecycle prefix. Same-run owner input
and checklist mutation remain blocked during the bounded reservation;
the test-only signal path refuses a same-run request until admission
settles. Cancellation, explicit owner retirement, timeout or ambiguous
observation settles exact Uncertain (if the store can still write)
and requests the existing worker close/reap. No resend and no new Ready
window. A faulted store is left to the existing physical reaper and
historical recovery. A positive local writer-generation bit is still
not a provider result; the existing exact final logical terminal,
completion report and actual worker join remain required for success.

New real fixture (source pending linked acceptance; run in isolated
Linux HOME/XDG/TMPDIR with local Python 3, no external provider):

```sh
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_async_writer_reservation_allows_unrelated_task_progress_once \
  -- --exact --nocapture
```

Both Native/XML use two actual controlled Researcher subprocesses.
A's real before-writer callback is bounded and held while B's existing
retained owner-input action advances the original scheduler journal.
An exact-current-head owner edit of A's checklist through the existing
store path is refused by the forecast reservation. Positive,
cancellation and revoked-lifetime cases settle once after the sibling
row, without a fabricated receipt or a repeat provider request.
The sibling retains the original physical actor/epoch and explicitly
completes its own reviewed next input. Fixture assertions cover actual
subprocess/prompt counts, terminal outcome and exact journal reopen.
An old synchronous fixture wrapper still runs the same reservation
poll; no production API or UI is enabled. Production promotion
requires separate actual native owner review integration, verified
asynchronous author denial semantics (including production signals),
and physical/native GUI acceptance. This is not a reusable paused
provider, repeated owner queue, or automatic Coordinator continuation.


### Linked asynchronous acceptance and pre-Intent withdrawal follow-up

The exact asynchronous source `e1e909e86e16d876430916c9b95c56b75cef4730`
was built with the locked Research test graph in 2m06s. All eleven
controlled/replay tests passed, including the real two-actor
Native/XML asynchronous reservation fixture (7.13s). This evidence
is for the preceding test-only implementation, not a production mode.

A prepared owner's draft is not yet an Intent. An explicit refusal
with the matching request, review digest and original owner lifetime
now consumes only the original private prepared review. Wrong
identities cannot take the stored review slot. The genuine decision's
lifetime is irrevocably retired; the sole scheduler requires the exact
active mode, original committed checklist/dependency/lifecycle scope,
no owner-turn journal row and no durable reservation. An unrelated
journal head may have advanced; abandonment never re-stamps approval
and writes no journal event.

The same real SessionManager requires the original attached worker,
remote/epoch/config/setup/Ready and persisted transcript, the exact
still-reserved request/logical identity and the same known-false
writer generation before locally clearing the reservation. The existing
monotonic attempt lifetime and cumulative limits are not reset. Keep
at most 32 withdrawn request/logical pairs in the actor; neither
identity may be re-used. A new prepared message receives new host
identities. Changed scope, ambiguous state, expiry, or a durable Intent
does not regain a Ready window: retire/close/reap instead. The previous
test-only direct commit-denial fixture still proves no partial intent
on refusal; an explicit pre-Intent withdrawal is a separate action.

New controlled real fixture (pending linked acceptance):

```sh
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_pre_intent_decline_restores_original_ready_without_replay \
  -- --exact --nocapture
```

Linux Native and XML cover wrong decline digest/lifetime preserving
the original review slot, genuine withdrawal, already retired owner
with unrelated head advancement, exact scope edit refusing release,
same-worker/new-request retry of a *new* owner operation, no old
request/transcript/wire, no withdrawal of a committed intent, and
actual final completion/join/reopen. The fixture uses a local controlled
Python protocol peer, not an external provider or executable PTC.
There is no production change. Later ordinary owner-authored Send is
itself the consent for the exact visible draft/actor, with no redundant
confirmation dialog; independent material authority changes and actual
launch continue to require the existing explicit owner reviews.
