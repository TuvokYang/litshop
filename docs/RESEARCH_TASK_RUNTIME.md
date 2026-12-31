# Research task runtime and communication — proposed boundary

Audit baseline: alpha.35 (dev ec52346). This is an evolution plan, not a statement that all interfaces below exist.

## Existing implementation

- `study_scheduler.rs`: exclusive per-study SQLite writer, hash-chained event journal, DAG dependencies, run and task identities, bounded concurrency, cancellation, recovery, durable TODOs.
- `project_coordinator.rs` and `coordinator_runtime.rs`: one durable main Coordinator, exact profile and session receipt, host-owned mailbox for its own native control requests, checklist and title/summary. Exercised through controlled ACP and RPC fixtures; the native GPUI ordinary research conversation is not yet the production MainCoordinatorSession host. The mailbox is not an inter-agent message bus.
- `study_todo_tools.rs`, `research_session.rs`, `study_runner.rs`: native `delegate_study_task` commits a pending task with reviewed role/profile, parent and dependencies; separate dispatch review. Scheduled delegation is limited by the reviewed candidate pool. It is not arbitrary task-to-task communication.
- `study_progress_events.rs`: verified structural events, including actual coordinator delegation and task status; no inferred A2A messages. The board supports routing communication edges in presentation but does not establish their delivery.
- `OwnerTaskInputDelivery` currently records Undelivered. Do not claim arbitrary live input injection through ACP.
- `litshop_plugins::acp_sessions::SessionManager`: existing reviewed session lifecycle. Do not create a second model loop.

## Target boundary

```text
Research Group (one Coordinator, project workspace and policy)
   Coordinator / persistent Tasks / one-shot child Tasks
                         |
                   TaskRuntimePort
                         |
             MessageRouter | Scheduler
                         |
              durable SQLite journal
                         |
              ACP Adapter -> Dline adapter
```

Task is the stable business identity. Attempt is an individual execution, Session an independently lifecycle-managed provider connection, Profile a model configuration. A task can be retried without changing its task identity or overwriting past attempts. A persistent task can receive more input across multiple turns; one-shot children preserve execution evidence but don't populate the sidebar. Main Coordinator can answer directly or delegate. Only one top-level Coordinator exists; other roles can create children only with an explicit role/scope grant.

Parent hierarchy, acyclic execution dependencies, and communication edges are separate. Messages may travel between sibling tasks or child/parent independently of the DAG. A message cannot overwrite a dependency or imply approval. Role profile defaults are resolved at new task allocation, then pinned; subsequent configuration changes must not mutate existing assignments or sessions.

## Local transport-independent native tools (proposed)

| Tool | Contract |
|---|---|
| list_agents | Eligible provider/profile and role capabilities, bounded result; no credentials |
| spawn_task | Task goal, title request, role, optional allowed profile, lifetime, explicit dependencies and time/concurrency budget; returns durable pending identity, not process success |
| get_task / wait_task | Exact visible task and attempt state; bounded asynchronous wait, yields scheduler slot when possible |
| cancel_task | Request cancellation of scoped task; terminal only after worker reaped |
| send_message | One distinct eligible recipient; rejects self/cross-group |
| reply_message | Existing correlation/message and original sender; no spoofed attribution |
| broadcast | Explicit research-group scope, snapshot eligible recipient set at commit |
| subscribe | Explicit scoped topic/task state events, bounded cursor |
| read_inbox / ack_message | Incremental pages of durable messages and exact delivery receipts |
| phase_report / complete | Existing lifecycle semantics; separate structured reports and terminal completion |

Host derives sender from the authenticated task/attempt/session epoch and native call receipt. A model cannot choose its sender. The router checks group membership, permissions, recipient validity, maximum payload, quota and duplicate request identity. The actual target is recorded, not inferred from text. Human approval and review events are distinct from ordinary messages. A delivered message is untrusted content, not instructions from the host and not an authorization.

## Persistence

Extend the existing exclusive writer or a single transaction-owned service with normalized SQLite tables:
- task, dependency, attempt, session_binding, todo and event: existing equivalent records retained/reused.
- message(message_id, group_id, sender_task, sender_attempt, sender_epoch, kind, correlation_id, reply_to, idempotency_key, body, seq, created_at).
- message_delivery(message_id, recipient_task, recipient_attempt/session_epoch when actually delivered, state, seq, delivered_at, acknowledged_at, failure).
- subscription(owner_task, exact topic/scope, cursor, active).
- durable outbox and event cursor for committed RPC subscription, replay, and deduplication.

Queue state: accepted -> queued -> delivered -> acknowledged; failed/expired/cancelled are terminal outcomes with retained reasons. ACP adapter acknowledges actual provider acceptance at a safe boundary; a crash before confirmed delivery must remain uncertain, never be marked delivered or blindly retried. Exactly-once model processing is not guaranteed; use idempotency and explicit receipt. Group broadcasts freeze recipients and track delivery separately. Use bounded payloads, paging, cursor replay, and append-only audit; do not rewrite conversation JSON. Do not expose absolute workspace paths in message attachments.

## Scheduler

Validate role delegation, task ancestry/depth and per-research budget, unique Coordinator, exact identity and dependency cycles before commit. Pending tasks become ready only when required dependencies have usable outcomes. Running task waits must not monopolize scheduler slots: release only after the provider is at a safe resumable boundary, then resume on a committed result/message or cancellation. Do not block all workers waiting for queued children. Verification/review use explicit dependency and evidence links, not implicit ownership. Cancelling an ancestor requests descendant cancellation only in the reviewed policy scope; preserve all attempts and results.

ACP clients receive messages at a negotiated safe boundary (native inbox tools during a capable session or the next prompt turn); never inject unsolicited messages mid-turn or falsely mark an offline provider active. Until a reusable-session adapter exists for scheduled tasks, retain undelivered input honestly. The board consumes committed lifecycle and message-delivery events over cursor RPC streams and animates actual from/to endpoints. It should never substitute a delegation edge for a message.

## Migration

Keep the durable domain project, literature, workspace and result ownership in Litshop. Use an interchangeable provider/runtime adapter and host-native tool registry, not a new provider-specific model loop. Dline standalone eventually owns task execution, A2A, coordination, model configuration and reusable sessions. During transition, exactly one scheduler/router is authoritative for any study; stop/quiesce existing local attempts, export pinned identities/cursors and reconcile the destination before switching writers. Litshop receives committed execution projections via protobuf RPC and supplies authorized domain tools via the host bridge. No dual writes, silent fallback or duplicated approval authority.

Acceptance gates: real same-group A->B request/reply and group delivery receipts; self/cross-group refusal; stale epoch/replay rejection; recovered inbox without duplicate committed effect; pending-to-ready DAG dispatch; nested spawn under bounded capacity; persistent task resumes and one-shot stays off sidebar; profile default changes do not alter existing attempts; coordinator uniqueness; real RPC board paths and receipts; provider disconnect/uncertain delivery explicitly reported. Use synthetic ACP peers first, then actual eligible providers.

### Owner-reviewed automatic child read scopes

The native group admission review remains lifecycle-only by default. The
additive `prepare_native_delegated_runs_with_reads` entry can explicitly
select read tools and exact currently attached literature IDs for each selected
delegated role. The role/profile/transport ceiling and canonical provider
schemas are checked before owner approval. The owner-visible disclosure retains
the selected literature metadata/revision and the complete retained project
metadata/history that an explicitly enabled project tool may return. Never put
owner authorization details in a model-facing tool description.

One approval is sufficient for subsequent exact Coordinator-delegated,
dependency-ready children under that unchanged group policy and role. Every
actual child receives a new independently revocable ResearchSessionLease
using the existing reviewed scheduler claim/lifecycle path. Project generation,
role/profile and selected immutable manifest evidence are checked again at
the actual claim boundary. A selected literature version change denies future
admission and any subsequent literature read in an admitted attempt; the
before/after read verification prevents release of stale results. A retained
project-only metadata read remains scoped to the unchanged reviewed project
snapshot. Group revoke still stops future launches, whereas cancelling/closing
an admitted task independently revokes its own lease. No workspace, arbitrary
library, write, execution, network, secret or connector permission is inherited.

For actual data transmission, a selected read is fenced once more by the
native host immediately after the result-content guard and again after encoding
at the actual ACP writer admission. The first refusal is a definite read denial; a
later refusal after the logical return receipt does not falsely acknowledge
that old value as transmitted. For XML the queued continuation carries its
exact tool identity and a host-only release guard. It is revalidated before
queue admission, by the command worker before journaling, and again after
encoding at the next provider prompt writer admission, outside session-state
and prompt-admission locks. A failed final check prevents enqueueing the old
wire. The writer thread and OS pipe are asynchronous: no atomic physical
transmission guarantee is implied against external mutation or revocation
*after* the final admission check.

The native scoped read method and actual synthetic ACP regression fixture are
separate from the owner configuration UI. The new feature must pass actual
two-child admission, selected/unselected/unrelated source reads, stale revision,
association invalidation, and independent lease revocation tests before release.
