# Controlled scheduler-to-worker interactive admission

Independent functional branch, published CAS base
473e45ba2802d942d04e54411114062edf15898b (tree
c75bfddc0b05a5274c5972668f0ce3969ba72889).
The prior CAS fixture is the actual reviewed Running+mode transaction.
This next stage uses its returned same move-only owned setup to start
real controlled ACP actors and verify that first logical Ready holds
the actual scheduler slot. It does not activate a production mode or
authorize a second owner input.

## Test-only boundary

- litshop-plugins has a dedicated non-default
  interactive-test-lane Cargo feature. The existing private Stage2
  SessionLoop, LoopMachine, writer/lifetime and fixture gates compile
  for tests or this explicit feature. No other test gates are widened.
  Research declares only a **dev-dependency** feature opt-in; workspace
  resolver=2 leaves normal production builds unselected. The cross-crate
  Rust bridge is available only with this non-default feature.
  Research's controlled launch/park path and mode CAS token
  constructor/caller are still cfg(test). No production UI/RPC, model
  tool, Coordinator action or general active-task input route.
- The successful actual sole scheduler transaction returns the original
  owned ReviewedTaskSetup, not a serialized authority. A private
  StudyRunner-controlled fixture may use that exact returned setup once
  after verifying durable current mode, original pending Claim revision,
  current Running revision, setup digest and reviewed mode lifetime.
  Other CAS fixtures still intentionally stop without spawning.
- The special controlled SessionManager launch consumes the sealed
  setup using the normal actual fresh-owned worker startup, existing
  scope and transport/credential gates, actual ACP initialize and
  session/new. The fixed lifetime is anchored before worker spawn;
  no reset on physical/owner turns. Existing first owner reviewed
  task input uses normal StudyRunner send path. Actual tool calls
  through native/XML remain subject to exact same lease/role guards;
  ordinary fresh subsequent send remains denied in this lane.

## Actual first logical Ready

Physical Ready alone is insufficient. The SessionManager host must
observe its exact live logical AwaitingOwnerInput (verified provider
end, no final report), same scope/epoch/remote/config, actual completed
physical counters, no pending tool/review/disclosure/queue/compaction
work or transcript failure, and approved current worker lifetime.
The nonclone ControlledInteractiveReady witness is consumable once
for this actor. It binds the actual LoopBinding and LoopTerminal,
sealed setup digest and Weak identity of the real owned worker.

The host reads the exact first logical input's completed physical
archive from the actual transcript store, verifying scope/run/epoch,
turn ordinal, nontruncated Completed terminal and the store's start
digest validation; commits an ordered SHA-256 prefix of actual rows.
This read is outside State's lock. The state lock is reacquired to
revalidate the exact same worker, logical receipt, setup and Ready
before consuming the one-time observation. No raw dialogue/profile
or executable detail is in the scheduler checkpoint.

The sole StudyStore validates actual Ready against the **durable**
Running+mode/launch seal and registered agent/role/graph identity,
the original pending Claim revision and current Running revision,
actual epoch/remote/config/logical/physical counters, reviewed
completion capability, and exact existing lifecycle/checklist/
dependency commitments. A private move-only captured checkpoint
retains the original commitments; later parked polling revalidates
those same values instead of recapturing them. The actual worker
must remain current and unexpired at every park check.

StudyRunner keeps the owned attempt in a private
Phase::InteractiveAwaiting, task remains Running, slot remains
occupied. Expiry/revocation/stale Ready closes on the normal existing
owned worker/actual XML job reap path; neither expiry nor close
request frees capacity. Ordinary OneShot success is blocked for this
controlled mode; final interactive proof does not exist yet.
There is deliberately **no current Stage3 AwaitCheckpoint/Claim/
Intent append, no later owner send, and no extra scheduler authority**.
The frozen checkpoint is only in memory at this stage.

## Reproducible actual acceptance

Use a fresh isolated test directory, ordinary local Python 3, and
existing locked dependency graph. Commands below are for execution
after applicable build slot is granted:

```sh
base="$(mktemp -d)"
mkdir "$base"/home "$base"/config "$base"/cache "$base"/data "$base"/tmp
export HOME="$base/home" XDG_CONFIG_HOME="$base/config" XDG_CACHE_HOME="$base/cache"
export XDG_DATA_HOME="$base/data" TMPDIR="$base/tmp"
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_controlled_interactive_workers_park_and_hold_scheduler_slots_until_reaped \
  -- --exact --nocapture
```

The test executes two genuine controlled local modes (Native and XML),
not external provider or arbitrary owner work. Each mode creates a
real project/library/registered Researcher, sole StudyRunner with
max_active=2 and actual task/lifecycle reviews. A/B explicitly
approved, both actual CAS plus same owned ACP process, phase report
and first logical terminal park. XML first logical input includes
two real tool result continuations (load, phase_report) before
physical round three completes. Exact provider epoch/witness and
frozen scheduler commitments checked; consuming a second witness or
generic next input refuses. Third independent researcher C remains
Pending, approval refuses while both slots held; dependent D cannot
use A. Injected monotonic expiry of A requires the existing real
close and reap boundary; a close request still holds both slots.
After actual join/Interrupted, B remains same epoch and C starts
once through explicit owner review. Cancel and reap all remaining
workers, exactly three actual subprocess spawns and three Native/
nine XML physical prompts, no final success or owner turn journal
action, no dependent success. Expiry is controlled fixture clock
advancement, not a measured natural timeout or product benchmark.

Additional exact regressions to run on the same branch:

```sh
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_reviewed_interactive_running_mode_cas_is_atomic_and_never_spawns \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-research --lib \
  study_scheduler::interactive_mode::tests:: -- --nocapture
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_scheduled_lifecycle_checks_exact_todo_and_retains_owner_question \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-research --lib \
  study_runner::tests::actual_scheduled_xml_lifecycle_resumes_and_never_accepts_invalid_checklist \
  -- --exact --nocapture
cargo test --locked --offline -p litshop-plugins --lib \
  acp_sessions::interactive_fixture::tests::actual_same_worker_interactive_fixture \
  -- --ignored --exact --nocapture
```

With a manual isolated rustc graph rather than Cargo, the Plugin
**dependency artifact of Research unit tests** must be compiled with
explicit cfg feature="interactive-test-lane"; the ordinary product
Plugin artifact must not carry that feature. The standalone Plugin
library test already uses cfg(test). Its existing seven subprocess
modes retain their own isolated HOME/XDG/TMPDIR. No production
artifact should be swapped with the experimental feature graph.

Current status: source patches diff-checked and controlled fixture
Python AST parsed; Rust toolchain/build not run in this source lane.
Prior published CAS16 and setup/lifetime acceptance do not attest the
new cross-crate bridge or scheduler test. No Windows physical,
production mode, real-provider semantic interpretation, automatic
next event, or durable owner continuation claim.

## Still necessary before enabling any production mode

A genuine durable AwaitingCheckpoint writer must consume this exact
live private Ready and frozen scheduler commitment once, reserve
bounded remaining lifecycle/interactive journal/terminal capacity,
then atomically authorize exact owner Claim/Intent and consume actual
same-worker ready generation/payload into the existing real writer
observation. Handle stale post-intent uncertainty with Stage3's
separate settlement; no replay. Keep cumulative round/tool/byte/
lifetime limits and explicit watchdog cancel/reap for in-flight
provider or XML work. Existing controlled first logical mode admits
no second owner input and cannot produce final success. Real owner
final report and reaped worker must jointly authorize future exact
success. Reuse actual sole scheduler; no second queue, owner command
or weaker Coordinator automatic route.
