# Asynchronous literature checking

A literature work item is `(unit UUID, immutable revision, manifest SHA256)`,
**not a task, ACP process or subagent**. The current implementation runs one
persistent local validator associated with the open library writer, in short
bounded batches on its own thread. Future coordinator integration must attach
one reviewed long-lived verifier session to that same explicitly selected
library/research scope, not launch a new task for every literature unit.
No provider or network route is configured or contacted by the current worker.

## Durable admission and execution

- The normal authoritative revision/publication path emits a bounded
  nonblocking `(unit, revision)` hint after the durable publication step.
  Private import staging never owns a validator. The importer/metadata editor
  does not wait for queue SQLite, local source reads, or external validation.
- A periodic bounded scan of authoritative unit directories (not the search
  projection) reconciles missed hints, interrupted imports, restored/merged
  libraries and process crashes. A burst of superseded intermediate revisions
  is coalesced to the current live revision. Already queued revisions remain
  distinct, and same-number divergent branch digests never reuse a result.
  Tombstones and sealed research-result units are not bibliographic tasks.
- A separate device-local `literature-validation.sqlite3` holds work items and
  individual bounded result receipts. It is not embedded in a `.lit` or a
  research archive, and carries no model profile, credentials or tool grants.
  Imported/migrated libraries can reconstruct pending work from authority.
- Claims use SQLite transactions, unique opaque lease tokens, expiry recovery,
  up to three interrupted/error attempts with backoff, and exact compare-and-set
  result publication. Previous attempts cannot complete a re-claimed row.
  `request_validation_pause` is asynchronous and returns a durable ack; pause
  is retained on reopen and cooperatively releases active local work.
- Status resolution reads the current immutable revision and digest. No old
  success result can label a newer revision, restored branch or deleted unit.
  Normal local metadata, notes, files and indexing remain unchanged.

## Evidence and states

Pending / Running are queue states; Verified / Suspicious / Unverifiable are
terminal per-revision results. Local checking uses DOI syntax normalization,
DOI URL consistency, and bounded title/author/year/venue presence. For at most
two small HTML originals (2 MiB each), it verifies the stored attachment SHA
and compares native, non-executed publication metadata (DOI/title/authors/year).
It does not treat publisher as journal title, does not read PDF or other formats
as bibliographic evidence, and reports evidence limits explicitly.

Malformed identifiers and observed conflicting evidence produce Suspicious
(requires review, not a conclusion of fabrication). Local completeness or
matching imported HTML cannot establish independent authenticity: absent
reviewed official evidence, the result is Unverifiable. The typed
`ReviewedCitationVerifier` seam is for a future explicitly authorized
coordinator-managed verifier with its actual official connector/network route
and bound evidence receipt. Verified requires matching DOI/title/authors/year/
venue from such a reviewed source. The synthetic test callback is not a
commercial provider verification. This feature makes no claim that a citation
supports a particular scientific assertion; that requires separately reviewing
the claim and original evidence (e.g. the existing verification/Handoff tools).
No metadata is repaired or rewritten automatically. No web queries, purchases,
CAPTCHA handling, or new authorizations occur during local checking.

## Coordinator-managed official-verification lane (host port)

The local asynchronous bibliography check and the reviewed official-source
validation lane are separate. SQLite schema v2 adds a project actor row and
project/key work rows; migration keeps all local validation records. Only the
same persistent verifier Task ID may drain a project's lane; each admitted
batch is at most four exact current references and carries the project
Generation, Task, Attempt, verifier session epoch and main Coordinator epoch.
One transaction claims the batch with an expiring UUID lease; an in-flight
batch blocks all other claims for that project. Expired/crashed claims are
fenced, bounded retry is three attempts, and each report is committed only if
its exact source revision and host authorization remain current. A pause
blocks both lanes. Local-only results remain separate from project-scoped
official evidence; a project does not gain access to another project's
scope or receipt.

`litshop_research::literature_verifier_port::CoordinatorLiteratureVerifier`
prepares the existing, actual running Verifier from the durable delegation of
the current main Coordinator. It checks both exact live ACP session epochs,
role receipts, project generation and retained Attached references, and rejects
an arbitrary independent chat, detached unit, changed reference or different
role. Owner-reviewed scope and a current external route/disclosure guard are
required; the callback is trusted host-only and receives one batch. A callback
must use the same resident actor; model-produced citations or hashes cannot
be promoted to trusted evidence without source-connector verification.

The port is intentionally scheduler-neutral and does not launch the verifier.
The existing ordinary scheduled-runner close-on-completion behavior has not
been changed here; the future resident-runner pump must keep this actor alive,
call the port at safe idle boundaries and supply actual trusted official-source
receipts. No commercial ACP/provider or network was invoked in the fixtures.
The research host port additionally checks the actual resident session's
started-turn count, completion cursor, epoch and Ready state before/after the
callback. Exactly one completed provider turn is needed per nonempty batch;
a connector receipt without a verifier turn does not satisfy this port.

### Resident scheduler mode

An explicitly owner-reviewed `StudyAttemptReview::with_resident_literature_verifier`
uses the existing `StudyRunner` and one real delegated Verifier ACP session.
It requires a dedicated no-dependency, tool-free task and rejects an ordinary
scheduled lifecycle grant. On opening it waits without a prompt. The host's
library/task event handler calls `claim_resident_validation`, resolves any
reviewed independent sources off the scheduler's polling loop, calls
`dispatch_resident_validation` once with that exact ticket, and then polls
`poll_resident_validation` for the real same-session completion. The normal
runner does not interpret this batch as final task completion. After the
fenced commit, the actor is idle and can receive another batch with the same
session epoch. A second resident actor is refused; cancellation/revocation
closes and reaps the task using normal scheduler ownership. No network route
is automatically opened. The real controlled ACP fixture checks 5 texts as
4+1, two actual turns, exact same session epoch, and explicit cancellation.
Automatic GPUI/RPC event scheduling and actual provider/source connector
wiring are separate application integration items.
The owner-local `ResidentValidationPump` is the nonblocking event adapter:
`on_linked_revision` only accepts an exact unit revision already in the
reviewed attached set and coalesces duplicate wakeups. `tick` returns a
`NeedSources` event for a bounded source-worker lookup, then accepts one
matching `sources_ready` reply and observes the subsequent actual provider
completion. A five-second reconciliation tick repairs missing signals. An
unknown or changed association cannot expand scope. Current project metadata
shares a single authority generation, so changes to associations still
invalidate the old reviewed actor; the user must re-review the same task's
scope/new epoch rather than silently transferring authority or creating a new
per-literature task. A future independent reference revision can refine this
boundary without weakening workspace or role revocation.

### Association revision and same-task renewal

`ResidentAssociationLease` freezes and hashes the selected **reference IDs +
unit UUID/revision/manifest digest**, independently of unrelated project
metadata. Revocation and exact project/root/current referenced bytes are
checked before disclosure. The existing global project authority generation
still fences live roles/workspaces/ACP sessions: association edits in this
version do not silently mutate that authority. On successful link,
refresh/replace, detach/missing transitions and reviewed reference edit,
`StudyProject` posts a nonblocking bounded event to one local association
worker; it reconciles current retained associations into durable pending rows
with no actual provider, external network, or new task. The project manifest
is the recovery source if hints overflow or the process exits; the reviewed
lease reconciles again at the next pump. Superseded/detached work is not sent.

The Coordinator journal now records the original resident assignment and
later owner-approved scope renewal of the **same Task ID**, retaining its
immutable original delegation. To advance across the current strict project
generation boundary, stop/reap old actor, activate the current exact main
Coordinator, review new `ResidentAssociationLease`, then explicitly approve
renewal. The journal atomically records that scope and retries the same task
when terminal. The next launch is independently reviewed; previously
validated exact revisions are not replayed. A second resident Task ID,
unsigned/stale renewal, different association hash or live old attempt is
refused. This is the safe migration path until independently versioned
project authority/association state can support in-session scope changes.

The production native owner runtime now exposes inert review + start of the
resident driver on the actual `StudyRunner`, which automatically ticks the
pump against its real main Coordinator and scheduled Verifier managers.
Official source lookups are explicit `NeedSources` events for a bounded,
separately authorized host connector, with one matching `sources_ready`
callback and a recoverable pending-offer view. No provider call is made until
scope and route are approved, sources supplied (empty is unavailable), and
the existing verifier is Ready. Route/scope revocation fences and cancels its
actor; ordinary validation pause/expiration cannot publish stale reports.
The native UI/source connector must still select the mode and bind its owner
review; no arbitrary external or unlinked documentation is sent.
