# Lazy capability catalog and reviewer-owned task authorization

User direction, superseding eager skill text/schema inclusion. Design applies to the current ACP adapter and future Dline executable integration.

## Model-visible ability catalog

The frozen system prompt contains separate small catalogs:
- Tools: name and task-use description only.
- Skills and workflows: name and description only, max **1024 UTF-8 bytes** for each description, truncate at a Unicode boundary if necessary. Full approved source is loaded only after an explicit request.
- MCP: names/descriptions of available registered tools or endpoints, not endpoint credentials, connection instructions or private policy.
- Subagents: opaque role/candidate identity, function and tool availability (capability names), not Model Profile, execution path, actual permission ceiling, reviewer strategy or details of which operation will be automatically approved.

The catalog is not an authorization list. Avoid putting allowed/denied rules, human/AI approval matrices, credentials or scope internals into model-facing tool descriptions or prompt text. A model can request a capability; only the host decides.

## Lifecycle

Initial active schemas: `load`, common authorized file read, and required lifecycle controls (complete, phase_report, ask_question where supported). Other tools, PTC, MCP, skill/workflow contents load on demand. A loader resolves an exact approved catalog revision, then validates live authority independently. Loading is not permission escalation or execution. Do not auto-register changed files during a running session. Record actually completed calls, not model mentions or untrusted claimed counts.

The shared CapabilityRegistry and activated set are provider independent. For API-native dynamic registration and Dline, the next model request contains the current activated function definitions. Today's ACP adapter advertises an immutable native schema catalog during initialization; absent a successfully negotiated dynamic extension, it cannot claim arbitrary direct post-start registration. Its compatibility route is a native `load` plus mediated loaded-tool dispatch (or strict XML activation) routed into the same real domain handler. Clearly describe the distinction; no hidden MCP substitute.

Compression produces a separate host-owned preload receipt: bounded frequently used capability IDs and reviewed fingerprints from actual execution events. The new prompt assembler validates them against current owner/project policy and restores only still-eligible selections once during the *approved successful* fresh session handoff. No repeated load prompts, no automatic refresh while old session is active, no reopening removed or changed tool version. The common authorized file reader stays initial. Skill/workflow body references are restored only as approved context; loader must not inflate fixed system prompt.

## Reviewer runtime

All sensitive task requests are decided in the host, never by a permission claim returned from the requester model. The project owner establishes a maximum scope/ceiling; the coordinator and subagents cannot expand it. A newly spawned task receives an immutable subset/intersection of the parent's granted scope, project's reviewed ceiling and the selected task's own capability ceiling. Grant data is carried host-to-host in task metadata, not inserted into model instructions.

For a request inside the host ceiling not already covered by inherited authorization:
1. Host computes exact subject (task/attempt/session, operation and resource digest, precondition, scope, nonce, expiry).
2. Selected independent Reviewer session receives the scoped review request in an isolated control lane, with only enough operation evidence to evaluate it; no requester permission-policy disclosure or arbitrary reviewer tools.
3. Reviewer returns structured Approve / Reject / MoreReasonNeeded / ChangeRequired. AP-2/requester runtime verifies identity, exact nonce, live scope and current precondition again, records the single winning decision, then creates an exact one-use authorization for the handler. The reviewer response alone is never a permission token.
4. If the reviewer is unavailable, same actor, stale, unverified, rejects, or response is invalid, reject; do not approve by timeout or bypass the gate. MoreReasonNeeded/ChangeRequired do not grant the original call. Independent owner authority is still required before widening the project ceiling.

The task model only receives actual operation result or a concise failure, never the policy matrix, raw reviewer inputs, profile details or a reusable grant token. Tool loading, prompt compression and the environment manager are independent of this control plane.

The current implementation has static ACP schema negotiation, existing exact reviewer evidence fencing, scoped native handlers and a manual owner review UI; do not claim dynamic native registration or fully automatic reviewer takeover until the actual paths are exercised.
