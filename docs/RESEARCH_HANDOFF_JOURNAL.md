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

## Retained actual graph-signal visual acceptance (Linux, opt-in)

The existing ignored tests in `study_runner::actual_child_runtime` exercise
actual local Native/XML ACP, a real Coordinator-created and pinned graph,
reviewed group admission, a source and recipient, and a third excluded task.
The additional **test-only** retention mode runs precisely that path with a
fresh explicitly named synthetic root; it does not build a second scheduler,
inject journal records, modify the browser design or start a commercial
provider. The normal ignored tests remain disposable and do not wait.

Build only the existing Research unit-test binary in a coordinated warm build
slot (locked/offline); choose one existing exact test:
`actual_native_coordinator_group_dispatch_uses_exact_graph_pins_and_signal`,
`actual_xml_coordinator_group_dispatch_uses_exact_graph_pins_and_signal`, or
`actual_xml_scheduled_descriptor_group`.

For the Native route, from the project root, using that exact prebuilt **test**
binary and a private fresh absolute synthetic parent:

```sh
# Substitute the verified Research test executable and a new private parent.
base=/absolute/new/private/synthetic-parent
fixture="$base/litshop-graph-signal-fixture-native"
# Do NOT create fixture itself; the test refuses existing roots.
mkdir -m 700 "$base/home" "$base/cache" "$base/data" "$base/run" "$base/tmp"
env -i PATH=/usr/bin:/bin HOME="$base/home" \
  XDG_CONFIG_HOME="$fixture/config" XDG_CACHE_HOME="$base/cache" \
  XDG_DATA_HOME="$base/data" XDG_RUNTIME_DIR="$base/run" TMPDIR="$base/tmp" \
  LITSHOP_GRAPH_SIGNAL_FIXTURE_ROOT="$fixture" \
  /absolute/verified/litshop_research-test \
  study_runner::actual_child_runtime::actual_native_coordinator_group_dispatch_uses_exact_graph_pins_and_signal \
  --ignored --exact --nocapture --test-threads=1
```

The test creates only the fresh canonical fixture and its isolated owner
configuration. After the genuine Coordinator turn, three real pending tasks,
exact saved graph pins, and an explicitly denied group admission, it publishes
the existing `.litshop-preview.json` marker and `live-ready.json`. The latter
identifies the exact journal head, project/generation, Coordinator and source/
target/excluded task IDs. Start the unchanged actual read-only browser-preview
server with `LITSHOP_PREVIEW_ROOT="$fixture"` and
`LITSHOP_PREVIEW_HISTORY=1`, using its independently reviewed real local daemon
and explicit loopback port. Select the actual research project; do not switch
or start a user-facing preview without coordinating the current host.

Only after the real graph is visible and separately approved for release,
create one empty ordinary unlinked `release-events` file in the fixture
(`(set -C; : > "$fixture/release-events")`). The test refuses aliases,
nonempty files and hardlinks, and times out after 120 seconds with no child
admission. The same held scheduler checks that the pending baseline is
unchanged, then grants actual reviewed group dispatch. The original real
worker test verifies the source emits the frozen typed signal, only the
selected target receives it exactly once, the excluded task stays pending,
and both launched attempts complete.

After actual child/Coordinator retirement, the test releases its writer and
opens the existing canonical `ResearchProgressView` read-only, verifies the
original signal's ID, route and `ApiAdmitted` receipt at the exact final head
with no payload disclosure, then atomically publishes `fixture.json`
and `live-complete.json`. The test fixture receipt is for verification only;
browser rendering must obtain actual event and signal rows from the existing
RPC/preview `research/events` and handoff-history routes, never read the receipt
as replacement frontend data. The board watches the actual source/target
transport enqueue history; historical admission is not live authority.
No marker or failed/timeout fixture may be interpreted as completed execution.

**Status:** test-only source added; the new retained gate and real read-only
final projection have not yet been compiled/run. Earlier ordinary Native/XML
signal tests and the separate actual five-child DAG live fixture are distinct
evidence. Actual retained graph-signal WebView motion, commercial-model use,
Windows/macOS runtime and production authorization are not yet verified.

### Actual retained Native signal result

The exact retained-fixture source checkpoint
`1c1ef520e9e746789d6433f128563ed248381814` (tree
`f2a10576232ae06d35866cfbe0e4084ab11346b8`) was built in the coordinated
locked/offline Research test graph in 1m58s. The exact ignored Native fixture
completed **1/1**, exit 0, 7.65s, through its explicit release gate. The
verified durable head was 25; the actual graph signal enqueue sequence was
15, final row revision 21, protocol Native, graph revision 1, output port
`result_ready`, input slot `result_data`, with distinct source and recipient
task and attempt identities. The recorded terminal state was
`ApiAdmitted`, turn 1, through the original recipient's actual admission
rather than a simulated or inferred send; the excluded task stayed pending.
The final receipt records actual local ACP, actual child processes reaped,
and the true canonical board signal projection verified. Its read-only
projection contains no payload. The supervising actual Rust daemon facade
check against the same fixture also passed 1/1, preserving exact scope and
read-only journal. These are real isolated controlled peers and domain/RPC
observations, not commercial model or physical Windows use.

The original **five-role** live DAG preview separately completed 1/1 and
showed actual Coordinator and task/dependency events. The retained **graph
signal** fixture was not swapped into that currently inspected user view;
physical routed signal animation from this newly retained fixture is therefore
still not claimed. The XML retained variant remains independently unrun.
