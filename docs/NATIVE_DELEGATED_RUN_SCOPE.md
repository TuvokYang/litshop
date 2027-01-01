# Native Coordinator delegated run scope

The trusted owner may review a run policy once for the **actual active
Coordinator epoch**. This review fixes the selected research role bindings,
role-routing and project generation, full saved profile revisions, canonical
executable hashes, arguments, auxiliary launch inputs, network route, provider
auth reference policy, and the maximum number of parallel children. It is an
in-memory native-owner approval, not a model capability flag or a serialized
authorization. It is not automatically recovered after app restart.

StudyRunner's existing poll loop schedules only unchanged Pending tasks
genuinely delegated by that same live main Coordinator, with ready dependencies
and a matching exact approved role/profile receipt. Owner-authored tasks,
other Coordinator epochs, changed task prompts/assignments and reclaimed
attempts are not implicitly granted. Every admitted child still passes the
existing reviewed role, prompt, handoff, lifecycle and scheduler claim
transactions. The approved group/current actor is revalidated at the scheduler
claim's durable commit fence; roles, actual executable and dependency outputs
are checked again as in ordinary individual dispatch. The existing parallel
limit also includes other active child attempts. No automatic retry of a
refused/uncertain launch, no automatic restart, no new scope outside the group.

This initial policy explicitly grants only internal lifecycle tools
(phase report, question, completion, supported native attempt descriptor).
There is no filesystem, program execution, PTC, MCP, public search/network,
execution-secret or literature modification tool grant. Provider auth refs
are admitted only if specifically reviewed per profile; the actual provider
may be a trusted process, not an OS-contained execution sandbox. Native owner
question callback is separately attached and must obtain the user's real
answer. If unavailable, the question is denied rather than invented. Actual
reviewer permission brokers and external/workspace grants remain separate and
fail closed. Revoking the group policy stops future automatic launch admission;
previously admitted children keep their independent existing scopes and can
be explicitly cancelled. Closing the parent research owner closes all actors.

Native owner API is on the existing StudyRunner:
`prepare_native_delegated_runs` → `approve_native_delegated_runs` /
`revoke_native_delegated_runs`; its normal tick delivers the actual
`DelegatedRunStarted` or `DelegatedRunUnavailable` notices. No separate journal
writer or new scheduler. Native GPUI/VS Code hosts must render the actual review
and attach the owner question interface; browser preview has no authority.
