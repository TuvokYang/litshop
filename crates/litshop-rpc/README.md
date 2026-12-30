# Local application Protobuf IPC

This crate implements a real, continuously running, **read-only** `litshopd`
child and a typed synchronous client intended for a frontend background worker.
It is a foundation, not full GPUI/VS Code cutover. Frontend application
behavior and Core storage schema are unchanged in this revision.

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
  project list; later single-authority mutation and events.
- litshopd -> Host RPC -> active GPUI / VS Code: actual PDF preview capability
  query now; later reviewed openDocument, showDiff, pickFile, workspaceCurrent
  and workspaceWatch. Use the editor's registered PDF viewer, native file tree,
  diff and editing UI. No arbitrary host command, native renderer or file editor
  is implemented here. Unsupported operations are denied.
- Backend owns storage and derived indexes; frontends will not invoke Core
  directly **after** the full cutover, which is still pending.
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
research list. Backend reverse Host request is issued during initialize only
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
write authority, real VS Code editor registration or Dline task execution is
claimed.
