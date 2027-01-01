# Composer capabilities

Native owner UI uses one monochrome grid button immediately after @ / + in
the ordinary chat composer, and the same four-tab card in the existing
Coordinator, scheduled-task and terminal manual dialogue composer controls.
Hover or click MCP / Subagent / Skills / Workflow to inspect a bounded scroll
list. The context/token ring and model controls are unchanged.

This card is deliberately read-only. It observes the **reviewed launch
directory** from the exact live actor: research scope UUID/task UUID from
`SessionCatalog`, project generation from the held session/attempt, and
actual actor epoch or run ID. MCP entries come from the exact selected
tool/resource aliases, not all connected MCP servers. Only short labels are
shown; aliases, schemas, IDs, URIs, provider configuration and actual
extension body are not projected. Skills/Workflow are the frozen effective
global/workspace/task policy selections. The loaded badge is actual
`SessionCatalog` load state, not authorization. Subagents are the actual
reviewed launch candidate directory, not every globally enabled Agent;
independent chat only uses its own temporary text-helper provider.
Ordinary research conversations with only a filing witness can still inspect
their actual frozen directory, bound to the exact root, project generation,
conversation ID and physical session epoch. This never adds a project data
grant to Library or Off consent. A mismatch or locally observed stale or
revoked lease hides the directory; existing physical authorization checks
continue to invalidate that lease. Manual historical dialogue is tool-free. Disconnected/pending and stale
contexts display unavailable, not a global fallback.

An active directory does not imply current grant: revocation checks and
source/route/policy validation remain at existing tool execution. The card
does not reopen policy files, recheck extension bodies, launch a process,
load a tool, authorize a child, make a call, or refresh active prompts. Known
local revocation hides rows. No implicit toggles: existing global/workspace/
task extension edit reviews affect a later launch, and no immediate safe
scope mutation endpoint has been defined for this actor-bound card.

Test source: `lazy_capabilities::tests::composer_rows_exact_scope_and_load_observation_not_grant`
checks exact project/task mismatch, actual selected kinds, load-state
transition without authority, and omission of private candidate data and
recognized absolute paths. Native compositor compilation/visual verification
and native RPC/WebView projection are separate acceptance gates.
