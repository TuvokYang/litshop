# Litshop application RPC and host separation (proposed)

User decision 2026-12-30: separate the entire Litshop frontend and backend. **GPUI itself must use RPC to connect to the backend executable**, rather than use a permanent direct in-process Core fallback. A future VS Code extension connects to the same backend protocol, uses VS Code's native rendering/editor/workbench where suitable, and adopts the currently open VS Code workspace. This is not a CLI wrapper, and is unrelated to connecting to Zotero. Current ACP JSON-RPC, MCP, and Zotero-specific compatibility bridge are different interfaces, not the universal application RPC.

## Architecture and ownership

```text
GPUI frontend              VS Code extension frontend
             \               /
              Application RPC
                    |
                litshopd <----> Dline standalone Agent host
           library / research / artifacts / sync / index
                    |
           reverse Host RPC (presentation capability calls)
                    |
                HostBridge
       GPUI host                 VS Code host
       own views                existing registered editors,
                                PDF preview, diff, files, workspace
```

- `litshop-rpc` describes versioned command/request/response/event schemas, codec, capability negotiation and client/server ports. Use a canonical, versioned Protocol Buffers (.proto) schema and actual generated Rust (prost) and TypeScript bindings with cross-language golden fixtures, not parallel hand-maintained DTOs.
- `litshopd` is an independently launched persistent service process. It owns library root selection, transactional writes, index rebuilds, WebDAV, research state/references/TODO/result manifests, local artifacts and workspace bindings. The service never owns GPUI windows or VS Code editor objects; it uses the existing core writer and checked read APIs. GPUI and VS Code use the same service DTOs and committed events. A local CLI may become a client of the service, but RPC must not spawn a CLI per operation or parse human-oriented output.
- Dline independent EXE remains the Agent/Task/Session/model/approval runtime, integrated through the approach in `DLINE_HOST_INTEGRATION.md`. The application RPC and Dline agent API are separate protocols with separate authority, not another task runtime. Dline can issue domain tool requests through the reviewed adapter.
- Only one live writer per actual library identity, using the existing writer lock and transactional authority, not a second database owner. Multiple frontend read/view attachments do not create new data writers. Closing frontends releases attachment/resources; backend shutdown is a distinct owner/lifecycle event.

## Two host adapters

`HostBridge` is **not** the frontend-to-backend application RPC client. It is the reverse, host-specific capability adapter used when Litshop calls the active workbench to open a document/preview/tab, pick a path, show a modal/notification, or access explicitly supported presentation features. The backend sends a typed HostRequest to the attached authorized host; the host returns the exact result and its actual supported capability. An open-document intent uses an opaque verified resource or workspace URI, media type and access mode. In VS Code it routes through native editors, the already registered PDF viewer/preview extension, diff and workspace/file APIs. It must not implement another PDF renderer, editor or file explorer inside the VS Code frontend. If a PDF viewer is not installed/registered, return unavailable or offer the user's existing viewer; no claim that VS Code has a universal built-in PDF renderer. `HostCapabilities` advises the workbench about available presentation features; it is not an execution grant. For a frontend request requiring user interaction, the server returns a typed action/interaction identity; the attached live host shows a real native dialog, and the exact correlated response is sent back to the original service request. Stale or unrelated responses do not revalidate themselves by display text. UI events and view state are derived state. Native GPUI displays through its adapter; a VS Code extension maps to the original VS Code APIs:

| Surface | VS Code host behavior |
|---|---|
| Literature/collections/results/references | Native TreeDataProvider/Tree View; data from RPC |
| Source files, manually edited research workspace, diff/code/text/Markdown | Existing VS Code native editors and workspace/file explorer, native change events and diagnostics |
| Immutable resource reads and verified historical content | `TextDocumentContentProvider` / scoped read-only virtual URI where needed |
| PDF, annotations, video and specialized resources | Prefer already installed/registered native/editor preview capability via HostBridge; only Litshop-specific unsupported workflows need a focused custom view, never rebuild a PDF viewer as the default VS Code path |
| Global actions, picker, notifications and status | VS Code commands, real `window` APIs, status bar; no emulated full desktop shell |

`WorkspaceBridge` is an independent domain adapter, not a presentation extension. GPUI standalone mode may create/manage an isolated research workspace; VS Code mode adopts the **currently open workspace** via its actual extension-host identity and reviewed workspaceFolders. For multi-root use explicit root bindings; distinguish WSL/SSH/container URIs and local filesystem identities, and keep the workspace adapter on the host that can actually read the remote resource. Host capability availability is negotiated. VS Code owns ordinary manual editing with editor/file APIs and reports actual durable file changes; the service verifies snapshots, versions, hashes and reconciles external edits with its domain journal instead of replacing or ignoring user edits. Agent writes require the existing exact domain scope/policy, and execution remains sandboxed; ordinary human editor actions and model-controlled execution are not interchangeable. Workspaces remain independent of the literature library; completed, explicitly confirmed research result packages may enter the library with stable workspace and literature references. Workspace WebDAV sync/recovery is a separate namespace and workflow, not copying the backend's live database.

## Protocol shape and lifecycle

The first cross-platform implementation uses a persistent spawned stdio Protobuf service: bounded four-byte big-endian length prefix followed by a binary Protobuf Frame. The transport is full duplex for typed application and reverse host calls; protocol stdout only, safe bounded logs separately. This is not CLI subcommands or a JSON-RPC wrapper. ACP remains its independent JSON-RPC protocol. Subsequent transport adapters may use authenticated named pipes/Unix sockets or a suitable local gRPC transport without changing the application data ownership or canonical schema. For resident multi-client connection use authenticated per-user named pipes/Unix sockets with capability checks and no default network listener. Reuse the actual existing library lock and ownership, reject competing writers. A VS Code remote extension host routes workspace operations to the correct authorized host; it never guesses a local path from a remote URI. Explicit launch/attach/close, immutable identity and live subscription session. Reconnect replays committed deltas after an acknowledged cursor or receives an explicit bounded reset snapshot. Request IDs and domain idempotency keys distinguish query/read, transactional mutation, and cancellation. An ambiguous mutation must return its actual known/unknown disposition; never silently reissue an effect.

Application RPC and reverse Host RPC are independently negotiated, on the same authenticated duplex transport when possible or separate bounded channels. Host RPC methods may include `host.openDocument`, `host.showDiff`, `host.pickFile`, `host.showInteraction`, `host.workspaceCurrent`, `host.workspaceWatch`, and `host.previewCapability`; the backend cannot execute arbitrary host commands by name. The host does not gain direct write access to the literature database.

Illustrative application method groups (not yet implemented as a complete application server): `initialize`, `library.query`, `library.item`, `library.edit`, `library.import`, `library.attachment`, `library.annotation`, `library.search`, `research.list`, `research.open`, `research.link`, `research.todos`, `research.archive`, `workspace.bindCurrent`, `workspace.reconcile`, `workspace.sync`, `workspace.restore`, `result.list`, `sync.preview`, `sync.commit`, `recovery.rebuild`, `events.subscribe`, `events.ack`, `interaction.respond`, `request.cancel`. Each method is a typed application service operation; errors are typed and localized at the host. Large payloads use bounded opaque resource references and verified chunk transfer rather than huge unbounded RPC messages. Paths and secret data are device-local and capability-checked. Authentication and per-client scope are needed for a resident or remote host; protocol success or attachment is not general data/tool authorization.

## Migration plan

1. Establish an actual small independently executable RPC server/client slice using current domain reads (library list/search/item and research list), version handshake, bounded strict messages, errors, lifecycle, and actual subprocess tests with synthetic owned fixtures. This is a foundation, not full application separation.
2. Move application services from GUI callbacks into backend adapter groups. Add canonical writes, review interactions, list changes, index/sync, artifact and workspace contracts; keep one authoritative writer. Test known/unknown failure and reconnect. Do not maintain two canonical implementations. GPUI migrates one cohesive workflow at a time, with old direct Core path removed after that workflow's RPC acceptance.
3. GPUI becomes an actual lightweight RPC client; source check ensures no direct domain writes or command-loop bypass. Validate complete product with persistent backend and real native frontend, including import, search, reader, annotation, research, sync and recovery. Do not claim complete separation before this gate.
4. VS Code extension connects to the identical backend service via HostBridge/WorkspaceBridge. Use existing workspace and native editor UI, provide domain literature/results views, typed attachment/reader panels and user interaction callbacks. Confirm multi-root/remote workspace semantics, manual edits and safe agent effects with actual integration fixtures. Client capability matrix and event protocol remain common; platform-specific UI implementations can differ.
5. When Dline standalone becomes available, use its own native tool contribution and TaskProcess Host API adapter; retire temporary Litshop ACP scheduling/model config after single-authority cutover. Do not create a permanent parallel runtime.

References: [VS Code Tree View](https://code.visualstudio.com/api/extension-guides/tree-view), [Virtual Documents and File System Provider](https://code.visualstudio.com/api/extension-guides/virtual-documents), [Custom Editor](https://code.visualstudio.com/api/extension-guides/custom-editors), [Remote Extensions](https://code.visualstudio.com/api/advanced-topics/remote-extensions).

## Repository placement (user decision)

```text
app/
  vscode/      VS Code extension entry, activation, native HostBridge and current WorkspaceBridge
ui/
  webview/     reusable presentation components and specialized views (no direct domain writes)
  gpui/        Rust native frontend and GPUI HostBridge, actual application RPC client
crates/
  litshop-rpc/  versioned typed application/host RPC protocol and transport contracts
  ...          core/domain/service crates without GPUI or VS Code dependencies
```

The current `crates/litshop-gui` moves to `ui/gpui` as part of the reviewed frontend isolation cutover, not in the middle of the ACP UI stabilization build. Update workspace membership, build/runtime provisioning, asset paths and platform scripts together in the migration; validate exact builds and retain package naming where needed. `app/vscode` consumes `ui/webview` where custom UI is necessary while delegating editors/PDF preview/native views/workspace to actual VS Code Host RPC capabilities. No frontend is permitted to become a second core writer. The service executable and schema remain independent of either frontend layout.

## Protobuf evolution and compatibility

Application and reverse host call IDs and capabilities remain separate. Protobuf field numbers are durable and retired numbers/names reserved; use typed oneof envelopes, explicit presence for optional values such as unknown counters, typed errors and bounded message sizes. Never interpret unknown capabilities as authorization; reject unknown request variants safely. The service validates semantics and direction after decoding. The shared schema generates both language bindings; direct cross-language request/response test vectors, generated-code drift checks, exact frame limit and malformed-message tests gate integration. Until domain workflows actually migrate, the standalone RPC foundation is not a claim that GPUI has completed frontend/backend separation.
