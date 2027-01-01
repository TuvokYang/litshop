# Reviewed task setup seal (alpha.72 independent feature)

Source base 6f280a55, after real controlled writer/lifetime proof.
This is an actual opt-in ACP setup validation path, not interactive
scheduler activation. The Studio Runner test explicitly uses it for
existing OneShot execution and the independent controlled interactive
worker fixture uses it for real Native/XML session creation. No new
model tool, GUI/RPC, Coordinator trigger, active prompt refresh,
interactive mode journal write or final-completion promotion.

## Implementation

- AcpSessionSetup::freeze_reviewed_task_setup takes the existing
  EffectiveToolTransport and current ResultGuard. It consumes the
  original setup into a move-only ReviewedTaskSetup, retaining exact
  frozen task binding (original pending Claim source revision, not
  current Running revision), SHA-256 digest and that same setup for
  eventual launch. No serialized authority token or raw prompt/
  profile/provider metadata is exported. This is setup evidence,
  not an approval or authorization to spawn/send.
- It requires a fresh exact project task with completion catalogue,
  safe already-reviewed system instruction, Native or XML transport,
  and live existing scope. Digest binds project/task/run/revisions,
  exact system text, reviewed transport observation, native full
  immutable **name ceiling** or XML reviewed name catalogue, and the
  initial materialized visible schema snapshot. It does not claim
  every dynamically available schema body has been frozen inside
  AcpSessionSetup. Actual ActiveGrant and independently reviewed
  ResearchSessionLease hold the complete permitted schema/extension
  scope; these existing runtime authorities continue unchanged.
- SessionManager::open checks the sealed setup against the freshly
  reviewed transport and current scoped result guard before starting
  the child; requires a new session (no historic load/resume). Actual
  AcpClient::set_session_setup checks again after initialize and
  actual disclosure projection. For this opt-in feature the real
  generic system append or exact AGY session/new append carrier must
  be supported. An unsupported first-message fallback is deliberately
  not admitted by this seal; existing unsealed ordinary XML fallback
  is unchanged.
- AcpSessionSetup::params uses the **same materialized initial schema
  snapshot** for validation and serialization. The actual
  new_session_with_config final guard evaluates any changed current
  schema/authority after provider config discovery, checks the exact
  already-built outgoing instruction carrier and native schemas,
  never replaces them with a new lazy projection. XML must not send
  native schemas. Current ResultGuard still verifies bytes, and the
  actual ACP exchange continues to enforce its normal authority.
- After real attach the seal does not recheck the initial visible
  catalogue for subsequent explicit lazy tool calls. Existing lazy
  selection, task/role ceiling, result disclosure and active
  LifecycleLease gates remain. No independent compaction or role/rule
  refresh is performed.

## Test sources and scope

- Plugin lib
  `acp::tests::reviewed_task_setup_seals_actual_initial_snapshot_and_exact_instruction_wire`
  (Linux): exact pending revision, one checked schema materialization
  serialized, later flapping view rejects rather than overwrites,
  mutated wire/duplicate instruction carrier rejects, mismatching
  reviewed transport fails, supported generic/AGY XML carriers and
  absent-carrier refusal. This is source-level unit test, not
  physical AGY runtime acceptance.
- Existing actual Plugin lib
  `acp_sessions::interactive_fixture::tests::actual_same_worker_interactive_fixture`
  (Linux ignored exact selector) now obtains the actual seal before
  opening each controlled Native/XML worker. The seven existing
  controlled cases still exercise same worker, owner continuation,
  physical writer witness, lifetime and failures with real local
  subprocess. No external provider/network.
- Existing Research lib
  `study_runner::tests::actual_scheduled_lifecycle_checks_exact_todo_and_retains_owner_question`
  exercises the real StudyRunner::approve_inner actual setup
  construction through private test-only opt-in, sealed and unsealed,
  exact owner lifecycle checklist/question/completion, both valid
  and invalid outcomes. It verifies original pending launch identity,
  normal OneShot final result/reap, and no interactive mode/owner
  event records. This is an actual cross-layer use of the opt-in
  setup validation, not a fake StudyStore/worker. The existing
  rule/role/lifecycle/authority review remains required.
  The ordinary XML fallback fixture remains unsealed and unchanged.

Added tests are source only so far, syntax and diff checked. Earlier
Stage2/3 and lifetime actual receipts do not prove these additions.
No physical Windows or provider system-prompt interpretation claim.

## Remaining actual scheduler integration

A real reviewed interactive launch will consume the same move-only
ReviewedTaskSetup at the sole scheduler's exact Running+mode CAS, bind
its digest and the separately reviewed full domain catalogue/graph/
role/owner Rules/Agent receipt to immutable journal evidence, then
open that exact original setup. The current Stage1 historical mode
and Stage3 actions remain hard denied on live append. No actual
interactive actor is launched by StudyRunner yet; this step only
prepares a trustworthy actual setup from the existing review path.
A later Ready receipt + exact same-worker reservation + durable
Claim/Intent + real writer receipt and cumulative lifetime/budgets
still need to be wired through the actual scheduler. Existing slot
and reap semantics and final-complete-only success must remain.

## Actual acceptance against alpha.73

Exact source `71f8ec0a39e07e2fbb8e881c36a6e610082247b4` passed locked offline Plugin test-agent and Research metadata (2m13s) and 15/15 selected actual Rust tests. Seven Plugin tests include the exact reviewed initial native tool snapshot and final instruction/capability carrier checks, the original nonblocking writer/loop guards, and the controlled seven-process sealed Native/XML continuation/refusal/expiry fixture. Eight Research tests include the six historical mode and journal checks, genuine scheduled Native OneShot sealed/unsealed and valid/invalid checklist cases, and genuine unsealed XML continuation/invalid-checklist regression. Existing terminal completion and actual worker cleanup held across these cases; ordinary OneShot did not create interactive journal events. Bounded normal process CPU affinity compiled both test executables without source changes. No actual production interactive Running+mode CAS, durable owner-to-writer hook, commercial provider acceptance or GUI/RPC activation is established by this proof.
