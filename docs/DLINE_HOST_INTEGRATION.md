# Dline standalone host integration (proposed)

This is the Litshop integration design against the user-supplied **WS-106 Unified Task Platform** architecture (reviewed 2026-12-30), not a statement that the Dline executable or third-party activation is already implemented. WS-106 UR-8 preserves a future host-neutral executable boundary. Its Controlled Extension Platform explicitly chooses F13 option B: typed extension points, snapshot and built-in adapters only in the current task-platform cutover; third-party discovery, activation, broker, grant verification, isolation and audit are future boundaries. Dline should complete this boundary in its standalone release. Litshop must not fork or duplicate the new Dline runtime.

## Ownership

| Authority | Owner |
|---|---|
| Literature units, PDF/annotation layers, WebDAV, workspace domain files, research reference links, shared research TODO and artifacts | Litshop domain/core and one original writer |
| Profile selection, credentials, model/API adapters, prompt rendering and compaction | Dline |
| Task composition, session/work identity, execution, scheduling, coordination, peer and group communication, approvals, state, journal, recovery and usage | Dline's WS-106 platform |
| Research views, local file pickers and preview, research-scoped DTOs/ToolHandlers, attachment receipts | Litshop |
| Cross-process control and tool requests | A host-neutral Dline transport boundary and one Litshop client/adapter, not another scheduler/registry |

ResearchId is a Litshop domain identity, not a substitute for TaskId or SessionId. A research can attach to a Dline main/coordinator and multiple independently addressed managed peer Tasks for long-lived research, reproduction, and review. Direct Subagents are owned by their actual MainTask for bounded work; OneShot uses its declared ephemeral contract. Litshop stores typed mappings and display projections, not a duplicate Dline journal or provider history. A view attaching, detaching, or being closed does not start or stop the managed Session. Restore follows the original owner and identity, not a newly invented task. Dline's workspace identity is independent of literature-root location; a path or research UUID alone grants no file authority.

The existing Litshop ACP/catalog/provider and scheduler are transitional until Dline's executable and integration pass acceptance. All future agent model configuration belongs to Dline. Keep the core domain handlers transport-independent; do not grow new provider-specific integrations in Litshop just to work around the temporary gap. Once Dline ownership is cut over, remove the duplicate runtime instead of long-lived dual writes, shadow approval state, or silent fallback.

## Reuse WS-106, don't create a second registry

- §4 `TaskProcess.control(TaskCommandEnvelope)` and `subscribe` provide the single host control/attachment entry; expose them through a DTO adapter, never raw Task Runtime or stores.
- §8 `ToolCatalog` is static descriptor authority. `TaskBlueprintResolver` plus `OpeningSnapshotPublisher` adopt one `SelectedToolSet` under captured inputs/ceilings; native/XML projectors, ExecutorRegistry, admission, lane, presentation and recovery consume that same identity. An extension is a contribution, not an additional dynamic tool registry that bypasses selection.
- §9. `TaskLaunchConfig` already includes `features.tools: SelectedToolSetPolicy`, `DptlPrompt` reference, Profile selection and ceilings. Extend the existing tool selection policy with externally contributed composition choices; keep immutable launch inputs, ordered adoption, and explicit scope. Do not introduce a second Task holder or new global fencing scheme (UR-10 preserves TaskLockService and normal unlock).
- Controlled Extension Platform: implement transport-backed `PluginRuntimeAdapter`, validated Tool/DPTL contributions through `TaskExtensionPointMap` / `TaskExtensionPointRegistry`, `ExtensionCatalog`, and existing `PluginInvocationBroker` / `PluginExecutionGrantVerifier` boundaries. The canonical Runtime alone admits, commits grants, begins and settles actual effects.

### Three composition modes

1. **Extend:** default selected tools plus validated application contributions.
2. **Override:** explicit existing ToolId mapped to an approved substitute implementation, with exact schema/effect/version compatibility or an explicitly reviewed contract replacement. Duplicate names are rejected deterministically; no load-order winner.
3. **Exclusive:** only the explicitly selected Litshop contributions are advertised to the model. No implicit Dline file, shell, MCP or other default tool fallback. This replaces the ordinary *model-visible* tool catalog, not Runtime's control, cancellation, recovery, approval, commit and publication authority. Completion is derived from a validated actual result and Runtime settlement, not a plugin or model assertion alone.

Each adopted snapshot freezes ToolId, descriptor revision, executor binding, prompt and policy (WS-106 RevisionTuple). Updates adopt together through existing opening machinery, never mutate the tool contract of an in-flight request. Revocation remains immediately enforceable. Old results retain their original descriptor/receipt, not a freshly selected default. Re-registration is idempotent for exact revisions.

## Prompt ownership

WS-106 direct DPTL: `TaskLaunchConfig.prompt` stores a reference entryId, not preassembled text. Litshop provides validated product DPTL assets and locale resources, type-checked bindings and domain-specific facts as contributions; use the shared engine unchanged. Prompt composition is independent of tool composition: extend a template via explicit fragment, override a specific fragment or select the exclusive Litshop entry (for example `litshop.research.standard` or `litshop.research.reviewer`). DPTL source compilation/registering happens outside the request hot path and is cached by immutable revisions. `TaskPromptBindingAdapter` builds the prompt from the same adopted SelectedToolSet and semantic snapshot. Don't duplicate DPTL parser/evaluator in Rust or interpolate model tool source through raw strings. Tool schemas are transmitted as provider-native structured declarations; restricting or changing a prompt does not change actual host permission rules. Replacing Dline's owned product template does not override model-provider system constraints. Large document context is an explicit bounded input/resource receipt, not automatic mutation of a system template.

## Proposed public Host API

Method names below are proposed transport names, not current public Dline methods. Use versioned JSON-RPC 2.0 over child stdio first, then authenticated per-user Unix domain socket or Windows named pipe for a resident standalone executable if required. No TCP listener by default. Schema can use OpenRPC/JSON Schema, generated TypeScript/Rust codecs and cross-language fixture tests. A2A is the agent collaboration domain, not native tool registration; do not use MCP for this native path.

| Method | Direction | Purpose |
|---|---|---|
| initialize | host→Dline | negotiate exact protocol and feature capabilities, authenticate the active host resource |
| extensions/register | host→Dline | validate versioned application manifest and typed contributions, persist references/receipts; produces no execution authority |
| profiles/list | host→Dline | safe model/profile/role choice projection with opaque IDs, no credentials |
| tasks/open | host→Dline | create or restore by existing owner/factory identities and approved launch configuration |
| tasks/control | host→Dline | map exactly to TaskProcessCommandEnvelope/result; domain/lifecycle dispatch remains internal |
| tasks/subscribe | host→Dline | committed state/message/activity/usage projections with bounded pages/cursor, reset and reattach |
| tools/invoke | Dline→host | exact selected ToolId/revision, original opening/work/attempt/call identity, validated arguments and authorized effect/request; normalized typed result/receipt |
| tools/cancel | Dline→host | original call/cancellation identity, returns real stop/release facts under declared deadline |

A tool declaration carries stable namespaced ID, semantic/schema version, localized description, input/output schema, effect class, scope contract, concurrency/resource class, cancellation/deadline and idempotency/disposition contract, presentation variant and opaque executable binding. All transport methods are strict typed, bounded and capability-negotiated. No credentials, arbitrary source paths, raw private model transcript, or arbitrary executor handles are exposed. Avoid extra identity copies: extension domain values are opening-free and are bound once by WS-106 adopted opening identity; IPC call evidence refers to original admitted work/attempt and grant. Transport retries retain original identity. Protocol trust is not a new Task ownership or cross-process database locking protocol.

Provider call lifecycle: selected schema is projected to provider-native function definitions; provider's structured function call is associated to the original Dline work/attempt. Runtime admission/approval commits a begin record; ExecutorRegistry invokes selected PluginRuntimeAdapter, which sends one callback to Litshop. Litshop independently verifies the original reviewed domain scope and atomically records/returns a typed outcome and durable effect receipt (if mutation). Dline records the exact result and feeds it back as the provider-correlated result. No MCP/XML intermediary for the native call. A non-native external model or agent must explicitly negotiate its supported method; don't claim native if unavailable.

## Approval and recovery

Internal `complete`, `phase_report`, `ask_question` and protocol/format control do not appear in per-tool user permission settings; their semantics are still validated. Scope-read grants permit bounded already-reviewed categories of literature and workspace data; no automatic disclosure of arbitrary files or external destinations. Edit/delete, execute and external connection policy: manual by default, explicit scoped-auto or workspace Reviewer option. Reviewer is one resident instance per workspace in Dline, not a new per-request task pool in Litshop. §11 AP-2 requester's Runtime owns the unique winner and execution grant. Reviewer may return approve/reject/more_reason_needed/change_required under exact request revision and target digest; no self-approval, no privilege expansion, no execution. Present human after the original 60s rule (related compaction may extend up to five minutes), not an invented AI timeout; human presentation serial and effective AI review parallel. Litshop checks domain authorization at its actual commit but must not create a second approval decision/writer. Dline runtime owns task state; reviewer responses, collaboration replies and tool effect receipts remain distinct facts.

If a tool/host disconnects, revoke old invocation authority, reconcile original receipts and recover the task by existing Runtime rules. Proven completed side effects are not replayed; unknown results are explicitly unknown and not guessed. Source/manifest changes require matching schema and selected revision; no silently reused new handler. Retain existing TaskLockService/opening lifecycle and use per-operation/attempt identity for late callbacks, not new cross-process ownership locks or a second task coordinator. Any peer/A2A message may convey evidence and requests, not directly confer execution scope or settle another request.

## Delivery order and acceptance

1. Extract/stabilize existing Litshop domain ToolCatalog descriptor/handler/typed result and ResearchContext/Attachment codecs independently from temporary provider/ACP layers.
2. Dline standalone stage adds Host API and process-outside plugin runtime contribution adapter, manifest validation and invocation/revoke/health boundaries previously deferred by WS-106 F13. Dline owns all model adapter behavior; no provider secrets passed to Litshop.
3. Build thin Litshop DlineClient, attach and project Research/Task/Session and user input, typed tool calls and domain effects. Map role assignments and shared TODO native tools; no private direct data path for agent.
4. Verify real provider-native call and real ToolHandler, Extend/Override/Exclusive and prompt replacement, permission/reviewer, independent peer communication, attach/detach, lifecycle/resume and cancellation; test old callback denial, exact duplicate receipts, corrupted/unknown state recovery and unavailable plugin. Test Windows/macOS/Linux actual transports, with available API/model use only under explicit authorization.
5. Single authority cutover after native acceptance. Retire temporary Litshop ACP model config/loop/scheduler duplicates; no permanent dual runtime or implicit fallback. Keep existing Litshop domain data, UI and verified local capabilities.

External specifications (not assumed to auto-register arbitrary tools in an existing agent): [OpenRPC](https://www.open-rpc.org/), [A2A](https://a2a-protocol.org/latest/topics/what-is-a2a/), [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling). Dline reference: user-supplied WS-106 spec §§4, 8, 9, 11, 11.1 and Controlled Extension Platform, which are the integration boundary authority.
