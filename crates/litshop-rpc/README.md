# Local application Protobuf IPC

This crate implements a real, continuously running `litshopd` child and
typed synchronous client intended for a frontend background worker. The
default is read-only; a separately reviewed startup may acquire the sole
native Core writer for single-item metadata mutations. It is not the full
GPUI cutover; the existing GUI remains a separate legacy client which cannot
acquire a second writer while the daemon owns the library.

## One protocol

`proto/litshop/application/v1/application.proto` defines the formal wire.
Cargo automatically generates Rust types with pinned prost/prost-build 0.13.5
and protoc-bin-vendored 3.2.0 (no separate protoc installation).
`proto/generated/ts` contains actual Buf protoc-gen-es 2.2.5 generated types,
with generator and runtime version-pinned by `proto/package-lock.json`.
From `proto`, developers regenerate using `npm ci --ignore-scripts` followed
by `npm run generate`; the generator resolves the Rust-pinned protoc from
Cargo metadata. Regeneration has been validated on Linux, not Windows.
Generated TypeScript is checked in, so application users don't need npm/protoc
just to build the Rust daemon.

Each stdio frame is a bounded unsigned 4-byte big-endian length followed by
one serialized Protobuf Frame. Both peers reject malformed/envelope-ambiguous
directions, duplicate IDs/operation envelopes, oversized frames and
mismatched responses. Application and Host request IDs are separate positive
JavaScript-safe integers. ACP remains its independent JSON-RPC transport.
Authenticated UDS/Win32 named pipes and later event subscriptions may reuse this
schema; v1 has no listener or bearer token.

## Direction and ownership

- GPUI / VS Code -> Application RPC -> litshopd: literature list/search/get,
  project list; explicit reviewed metadata create/edit and committed-event polling.
- litshopd -> Host RPC -> active GPUI / VS Code: actual PDF preview capability
  query now; later reviewed openDocument, showDiff, pickFile, workspaceCurrent
  and workspaceWatch. Use the editor's registered PDF viewer, native file tree,
  diff and editing UI. No arbitrary host command, native renderer or file editor
  is implemented here. Unsupported operations are denied.
- Backend owns the writable connection and derived indexes in writer mode;
  the Core lifetime lock prevents a parallel legacy writer. GPUI must replace
  its direct library operations with the typed RPC client on a background
  worker before the production cutover. No duplicate writer or CLI invocation
  implements this workflow.
- Future areas: `app/vscode` extension, `ui/webview` reusable UI, `ui/gpui`
  native RPC client. Existing native GUI remains in its Alpha30 location.
  Dline runtime is independent; no Zotero Bridge.

## Build and scoped launch

```sh
cargo build --locked -p litshop-rpc --bin litshopd
cargo test --locked -p litshop-rpc
target/debug/litshopd --library /absolute/owner-library --research-base /absolute/owner-studies
```

Application client starts the reviewed executable with private child pipes.
The optional research base must be explicitly granted. No implicit defaults,
change-root RPC, arbitrary file access or secret fields are accepted. Roots
are canonicalized with identity checks before/after dispatch. Public metadata
search uses the existing read-only projection; a failed projection is an
explicit error rather than a silent rebuild. The versioned response contains
whitelisted metadata/counts, never raw manifest extras or attachment paths.
This is not protection from a hostile concurrent filesystem replacement or a
hostile owner-selected daemon executable.

Current application methods: initialize, capabilities, library list/search/get,
research list, reviewed metadata create/edit, cancel-review, revoke-writer and
bounded committed event polling. Backend reverse Host request is issued during initialize only
when the active host explicitly declares preview capability. It reports actual
supported/unsupported; it does not open or render a PDF. The client is
synchronous and must run off UI thread. Deadline/cancellation revokes the
connection and kills its owned daemon; there is no automatic replay.

Actual Linux test coverage includes real Core/Research fixture, actual
long-lived subprocess, binary wire, pagination/search/get, a reverse-host
operation, root scope, wrong ID/direction, frame bounds and cancellation.
Optional Node 24 generated-binding interoperability fixture:
`LITSHOP_TEST_RPC_NODE=/absolute/node LITSHOP_TEST_RPC_TS_SCRIPT=/absolute/proto/verify.mjs cargo test --locked -p litshop-rpc`
(after pinned npm dependencies installed). No Windows runtime, full UI cutover,
native Windows writer operation, real VS Code editor registration or Dline task
execution is claimed.

## Metadata writer: review, commit and recovery

A frontend must explicitly approve opening the selected **existing** library
in writable mode. Pass the extra fixed argv pair `--metadata-writes allow`
(or `SpawnOptions.metadata_writes = true`) only for that approved mode.
The child holds Core's existing lifetime writer lock from startup until a
successful `revokeWriter` or process termination. Another daemon, CLI or
legacy GPUI writer cannot concurrently acquire it. A separate read-only
connection can read the committed projection. This is not authentication of
an arbitrary remote client: the command is launched by the owner and the
private inherited pipes are the only exposed transport. No external server,
network RPC, default write mode, external process or shell is used.

1. Read item detail. Writer scope returns its whitelisted `EditableMetadata`
   and SHA-256 of the complete, serialized logical current manifest. The SHA
   binds notes, attachments and reserved extra metadata without disclosing
   their raw contents or permitting their mutation. Existing items use exact
   revision + SHA to prevent stale concurrent edits. A new item has no prior
   manifest. All fields must be within the bounded wire representation.
2. Allocate a fresh canonical operation UUID; retain it locally. Request
   `reviewMetadata` with the exact operation and the negotiated connection
   owner session. The server echoes exact before/after metadata, operation ID,
   item ID/revision/digest when editing, and an opaque one-use review ID +
   review SHA. It does not mutate Core during review. The owner-facing UI
   must show the actual reviewed fields and require explicit approval; this
   is a trusted application-client boundary, not an Agent tool or external
   authorization endpoint. No default acceptance.
3. On approval call `commitMetadata` with that exact owner session, review ID
   and SHA, with no replacement data. A cancellation removes the ephemeral
   review; revoking destroys all reviews and releases the writer. A new
   connection never accepts a prior connection's review or owner token. The
   client rechecks retained storage/root/lock/units/staging identities, and
   Core rechecks the exact revision and durable native edit plan before
   publication. The original metadata's non-editable extra fields, source
   files, notes, annotations and retained history remain untouched.
4. A committed result carries the operation UUID and exact verified
   historical item revision. Creation reuses Core's durable metadata-ingest
   operation mapping, with a SHA-bound origin. Editing reuses Core's
   single-entry metadata edit journal and its native before/after witness.
   Retrying the same operation ID with changed input is refused. If a reply
   is lost, explicitly re-review the exact operation UUID/fields after
   reconnect: the native journal verifies and reports an existing disposition
   instead of creating a duplicate or publishing another revision. An
   observed-equivalent revision, authority committed with projection pending,
   or in-doubt result is not a successful fresh commit; inspect/recover it
   before further changes. No automatic replay. A crash after the commit
   boundary may have committed; a timeout/process stop cannot promise
   rollback of durable authority. The native journal remains independently
   recoverable by existing Core recovery routines. A separate RPC recovery
   workflow for journal recovery is described below. Broad/unresolved index
   repair is not an implicit mutation and remains outside this slice.
5. `pollCommittedEvents` is a bounded, cursor-based read of the **current
   daemon's** committed mutations, not a push subscription or a cross-process
   event log. Initial/missing cursor, epoch mismatch on reconnect, future
   cursor or expired 128-event replay window returns `reset_required` plus
   a new high-water cursor: reload library state and resume polling. A prior
   committed operation re-inspected does not emit a duplicate event.
   Canonical units, not events, remain authoritative.

Linux actual isolated subprocess integration verifies default read-only
refusal, exact create/edit, existing note/extra preservation, two-writer denial, stale revision/digest, wrong
owner, review cancellation and revocation, no duplicate after reconnect,
committed event cursor, explicit reset, canceled precommit and replaced
storage root refusal. The protocol does not claim protection against a
hostile same-user process racing filesystem operations, or recoverable
transactional multi-unit mutation; Core's independent durable unit
publication remains the authority.

## Recover an existing metadata journal

The negotiated `metadata_recovery` capability is independent and absent/false
on older or read-only daemons. The owner can retain only the operation UUID
and canonical review SHA in a local recovery ledger. `inspectMetadataRecovery`
accepts either a current owner session + UUID + exact SHA, or the original
typed proposal and SHA re-entered explicitly. No metadata or path persistence
is required in the frontend for operations recoverable from the native
journal. All reconstruction is verified against the original proposal SHA:
a native edit plan retains the exact approved change; a published create
has verified historical revision 1. A create with an incomplete journal and currently absent authority has only
the native plan mapping/initial digest, not the original plaintext: inspect
returns Pending with `requires_original_proposal` and no recovery action
until the owner supplies the exact proposal matching the original SHA.
Core v1 has no durable per-unit historical rename marker. Such Pending
means **currently absent / original publication history unknown**, not proof
of never having been published. If a previously published unit or its
completion marker might have been lost to external damage, inspect and
restore original authority from a verified backup before resuming this plan.
Without a journal, no prior operation is established and there is **no**
automatic replay or inferred success.

Every inspect response contains the current observed state, optional exact
recovery action, the original approved proposal SHA and a state SHA binding
the canonical Core-verified status witness (not a byte digest of every raw
journal marker), current revision/digest/tombstone and safe
bounded before/after/current metadata (current projection may be absent
while its exact head SHA remains). Inspect and Review create no durable
records or authority. To recover, the owner must approve the reported action
and state again: `reviewMetadataRecovery` binds the exact inspect state,
then `commitMetadataRecovery` consumes its ephemeral connection-bound
recovery ID and state SHA. The backend re-inspects before acting; any changed
journal/current head or invalid owner token fails closed. CancelReview also
cancels a recovery review, and writer revocation destroys all of them.
Ordinary review of a durable unresolved operation refuses to proceed and
directs the caller to the explicit recovery workflow.

Supported exact actions:

- **Pending create, current authority absent / prior publication unknown:**
  resume the existing, matching native plan for the same deterministic UUID
  only with the original proposal and fresh explicit review acknowledging this
  uncertainty. A narrow native wrapper observes whether this recovery truly
  renamed its staged unit. It cannot overwrite an existing identity. The
  resulting commit event records only this recovery publication, not a claim
  of first-ever or lossless publication. If the journal proves authority
  already published, use reconciliation instead, not resume-create.
- **Published but completion/projection marker missing (create):** verify
  the exact retained native initial revision, repair its derived projection
  through Core and complete its journal marker. This path cannot stage or
  rename a unit and never reconstructs missing authority. If authority is
  lost, use independent native backup/restore rather than inferring an
  unpublished plan.
- **Pending edit:** resume the existing native plan under its exact
  before/after digest and current revision check. Only the verified new
  Core commit is eligible for a fresh committed event.
- **ObservedEquivalent edit:** explicitly acknowledge the existing exact
  historical target where the native commit receipt is absent. This is not
  proof that the operation authored the revision; no new revision, no
  new committed event. The guarded Core callback refuses any pending write
  in this nonpublishing action.
- **Committed edit receipt, terminal marker absent:** finalize the exact
  native journal without replay. If the native receipt marks projection
  pending, this action exists only when Core's real index status is already
  complete; otherwise inspect only. No broad index rebuild is implicitly
  authorized by this action.
- **Conflict, aborted, no journal, or unavailable required original:**
  no action. Never silently roll back durable authority.

The current daemon emits one commit event only for a verified new authority
publication by the reviewed recovery itself. Reconciliation and equivalent
acknowledgement return actual dispositions and current state; they do not
manufacture a duplicate event. The owner-facing client can refresh its
projection after recovery. A crash/timeout during an approved recovery may
have crossed publication; re-inspect the same operation and do not replay
it automatically. This release does not infer missing history from a plan,
nor promise protection from a malicious same-user process replacing
filesystem objects concurrently.
