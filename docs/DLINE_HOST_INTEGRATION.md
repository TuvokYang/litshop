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

## Litshop evolution while the standalone host is still under development

User decision 2026-12-30: make the current ACP path usable first, but ensure the temporary implementation can be replaced rapidly. Dline should eventually own external ACP agent adaptation as well as direct model APIs, rather than leaving model-specific connection behavior scattered in Litshop. No Dline executable is required to use today's temporary ACP backend.

- Alpha29: actual ordinary Research ACP input, image/PDF/TXT, verified attachment receipts, complete/queue/stop, reconnect, preserved history and user-facing error states. Actual provider initialization is separate from authenticated model turns and platform-native proof.
- Alpha30: simplify controls and policy (internal lifecycle without a user permission toggle, explicit domain read scope, scoped automatic or reviewer/manual for the actual approved effects), session failure recovery and capability-driven model/usage presentation. Avoid expanding permanent model adapters in Litshop.
- Alpha31: define and adopt a thin transport-neutral AgentRuntimePort (connect, negotiate, create/attach session, submit typed prompt, queue, cancel, subscribe, request configuration, respond to interaction, close), TaskBackend (create/attach/start/stop/observe), and one domain ToolHandler/canonical descriptor/result interface. Existing ACP SessionManager/StudyRunner implement temporary versions behind these ports; do not clone their state or build a second execution loop. Keep backend capabilities explicit and derive controls from actual negotiation. The same ResearchContext/Attachment receipts and domain handlers remain stable across implementations.
- With Dline standalone available: implement DlineBackend by the Host API above; Dline can choose its direct provider model adapter or its own external ACP agent adapter. Litshop receives the same normalized Session events, configuration/usage, task and tool results, without needing to know which model interface Dline used. Only use native model tool registration where the actual adapter supports it; stock ACP agents without a negotiated native registration mechanism may use an explicitly selected XML compatibility mode, not an invisible MCP or native fallback.
- Pin backend ownership for each conversation; existing active ACP sessions remain on their current backend until safely settled or explicitly closed. New sessions default to Dline once accepted. Preserve existing transcripts and attachments, and when provider session identities are incompatible, explicitly create a new Dline Session with reviewed historical context/links rather than silently reusing foreign state or replaying effects. Final cutover retires temporary model configuration, approval orchestration, task execution and duplicate transport paths. Litshop domain state remains the sole authority for its literature/research data.

## Temporary ACP transport evidence and the future domain receipt port

The current native Litshop extension is a **specific negotiated protocol** (`_meta.litshop.researchTools` version 1, `_litshop/research/call`), not a feature all ACP agents obtain from standard tool progress events. The recorded AGY 1.6.2 initialization did not advertise it; AGY's separate system prompt append capability is not native function declaration. A Codex ACP initialize or installed executable is not proof of this extension either. See the actual existing acceptance evidence in `DEVELOPMENT_STATE.md`; do not infer authenticated model access.

The transitional transport branch introduces a bounded, device-local observation keyed to the exact saved profile revision and reviewed executable/auxiliary/argv/route identity. Actual initialize supplies safe capability booleans even if authentication or session attachment fails. A Both profile selects precisely one observed Native or XML mode **before** approving the corresponding catalogue/prompt. A fresh initialize must match the frozen observation before any session is attached; an incompatible change is a refusal, not a second automatic attach or mode fallback. Explicit Native remains extension-required, explicit XML remains intentionally selected compatibility. A previously observed capability and a profile tool ceiling grant no tool. Unknown or stale exact observations require a reviewed connection check or an explicit transport choice. Generic or AGY-specific system append is distinct from fallback first-input instructions. No real third-party credential or model behavior is established by the controlled fixture. Scheduled XML uses the same reviewed Task descriptor/lifecycle reducer; unsupported program/OS-isolated execution, scoped writes and provider-native registration are not silently enabled.

The existing `ToolCatalog` describes possible `surface + owner + name + input schema`; `LazyTransport` freezes selected definitions and maintains the `load`/`call_loaded` capability catalogue. Neither is a second executable registry or a grant. The direct native and claimed XML adapters converge on the existing `ResearchSessionLease`/Main Coordinator typed handlers. That is the extraction boundary for Dline, not a new autonomous Litshop provider loop. In particular, the same name can have different meanings in a main workflow and child catalogue; a stable future domain key must include the owning surface and provider namespace, not just that name.

Proposed Dline-facing domain adapter contract (not implemented by the current ACP transport):

- Immutable selected declaration receipt: `{tool_id, owner_namespace, schema_revision, input_schema_digest, output_schema_digest, effect_class, scope_contract_revision, cancellation/disposition contract, host_binding_id}`. Canonical public schemas and product DPTL contributions have separate versioned digests; dynamic workspace PTC/selected resources use their exact reviewed revision. The model receives useful descriptions/schema, never raw grants, executable paths, account profiles or private policy details. Selection/prompt Extend/Override/Exclusive is Dline-owned and independently versioned.
- `invoke` receives the original admitted **Dline** Task/Session/attempt/tool-call identity, exact selected declaration receipt and validated data. It translates the real host-verified Dline admission into the existing domain handler's authority guard. Do not counterfeit a `NativeInvocation` ACP permit or accept a model-supplied task ID as authorization. The host rechecks local project generation, domain scope, revision and revocation at commit; asynchronous review/cancel uses the same original occurrence ID. Repeated/uncertain effects reconcile the original durable receipt rather than execute again.
- Return the existing typed result/disposition and a durable domain effect receipt where relevant. Dline owns provider result delivery, Task/Session state, scheduling, A2A, prompt selection, compaction, and its approval winner. Litshop owns its literature/workspace/result domain handles and source evidence. Temporary scheduler/Coordinator/`emit_signal` tools are runtime control specific to the current adapter; Dline must not adopt them as a parallel domain scheduler. No new generic relay server, duplicate journal, MCP substitution for native, or silent XML retry.
- Verify first with the exact synthetic native-capable and AGY-like ACP capability cases, authentication refusal, stale capability fencing, cancelled effects and same-task lifecycle across transports. Then verify a real Dline admitted call through the original domain handler with exact selection and one durable receipt, old attempt/call refusal, authority revocation, and resume/recovery. Dline owns the provider-specific declaration and result protocol after cutover. No commercial model use or Windows/macOS physical acceptance is implied by these Linux controlled tests.

### Independent-chat lazy capability adapter

Independent ordinary chat uses a typed chat UUID catalogue scope, distinct
from a research/project scope even if UUID spellings match. The existing
reviewed chat workspace lease and same-chat temporary helper provider are
both retained by one host adapter. Initial capabilities list names and short
descriptions, logical helper aliases and descriptions, and the already
available reviewed file reader. Native and XML share the load ledger:
non-reader tools and temporary helpers cannot dispatch until loaded, and
existing call-time review/permit/result checks still apply. Native publishes
the dynamic function list and call_loaded compatibility handle only to a
provider with the verified native extension. XML uses the exact existing
logical permit and XML continuation without exposing research task controls.
The adapter neither adds MCP/skill access to independent chat nor enables
compaction for that chat; that requires a distinct accepted history scope.

### Explicit compaction capability preload review (ordinary project conversation)

The fresh continuation setup is a move-only host object, not model-supplied
instructions or an authorization token. After the owner accepts the exact
summary, resolve the current enabled extension snapshot and select successful
frequent tool revisions from the still-idle source actor. Restore that bounded
selection once into a fresh private lazy catalogue. The resulting complete
model-facing prompt (including the restored schemas) is shown in the existing
continuation review before confirmation. The confirmation digest binds the
prompt, visible native/XML schemas, transport catalogue and project scope to
the exact source receipt/epoch, through-turn, config and launch identity. A
changed source, digest, projected credential text or destination catalogue
rejects the prepared setup. No implicit prompt rebuild occurs after review.
The prepared object is consumed by one staging attempt; dropping it or
rejecting the confirmation does not alter the old actor. Actual ACP setup
checks the seal again prior to session creation, and existing compaction CAS
retains the old actor until the new negotiated model/configuration is ready.

This is the existing ordinary filed project chat continuation path. Scheduled
research task, resident verifier, actual main Coordinator and independent-chat
compaction are not enabled by this change. Changing rules, skills, workflows
or MCP configuration is not a compaction trigger; old prompt snapshots are not
rewritten. Existing live leases still govern each load/dispatch and may revoke
access without changing the prompt.
