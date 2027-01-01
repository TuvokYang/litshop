# Interactive task mode, stage 1 (non-admitting)

Source baseline: accepted alpha.67. This adds an exact *schema and replay*
boundary, not a usable multi-turn Agent. Ordinary task launches remain
OneShot, and the dedicated persistent Verifier is untouched. No new
owner/Coordinator action, RPC, session setup, permission, automatic event
or live send is installed.

The sole scheduler's additive `Action::InteractiveAttempt` receipt
identifies the exact initial Running task/run/revision, project generation,
registered role binding/revision, prior immutable agent-receipt fingerprint
and graph receipt, and a unique owner-review nonce and bounded limits.
The current writer rejects every new mode marker. The replay validator
requires it immediately after the exact non-resident Running action,
matching the recorded role/profile/configuration commitment and any
saved graph pin. It preserves that historical receipt, without changing
task revision/status, timeline or dependency readiness; a legacy OneShot
has no new marker, and an explicit redundant OneShot marker is rejected.
Old journal event bytes are unchanged. Old readers reject unfamiliar
mode actions. A newer mode receipt does not grant a live worker or
authorize future input; unsupported interactive success is explicitly
rejected rather than interpreted as existing OneShot success.

The safe historical interruption/retry path still works. The retained
mode evidence is keyed by original run; an explicit ordinary retry has a
new run and never inherits the old mode or nonce. There is no bypass for
the current writer. Physical worker/epoch and sole live review must
be proven by the future host before the non-admitting guard is replaced.
Do not expose a mode toggle until that actual path exists.

The actual logical reducer has a test-only explicit interactive policy,
requiring a bound Native/XML task and unchanged `requires_completion_report`
and `complete` capability. Ordinary no-report task logical completion
still fails. A verified normal logical end with no report in that
test mode emits `AwaitingOwnerInput`, not success, queue advancement,
or a new send. XML physical tool review/execution/result disclosure
remains part of the same logical input. Native final report only
completes at exact provider end; XML final report keeps existing accepted
terminal tool-result behavior, not an invented additional ACP prompt.
Blocked, failed, cancelled, interrupted and normal completed outcomes
keep their existing classification. No production constructor can emit
the new intermediate terminal.

Source regression selectors:

- `study_scheduler::interactive_mode::tests` (2 tests): exact mode
  scope/role/run/graph fingerprint, limits and immediate Running order,
  disabled append, actual SQLite historical append/replay in a private
  fixture, old Running bytes, no final success or duplicate nonce,
  reopen interruption and independent ordinary retry.
- `agent_loop::tests::reviewed_interactive_logical_end_distinct_from_oneshot_task_success`:
  Native and XML actual reducer, physical versus logical turn and no
  queue advancement.
- `agent_loop::tests::interactive_completion_and_failure_still_require_actual_terminal`:
  Native/XML accepted complete, blocked and failed reports and cancellation.

These are source tests, not claims of execution or actual ACP/Windows
acceptance. Next integrate an exclusive move-only SessionManager logical
Ready reservation, exact frozen wire and owner continuation claim/intent
in the same scheduler journal; reserve event/byte headroom for all active
attempt interruption and pending-intent uncertainty receipts. The
held one-time lifecycle lease must survive intermediate inputs; never
reset it, expose an independent queue, or register another actor.
Only after actual Native/XML two-turn same-worker acceptance should
`StudyRunner` project a derived live AwaitingInput phase and the native
owner UI expose interactive launch/continuation. Resident DOI/claim work,
historical manual sessions, the existing undelivered owner input inbox,
and pending-initial Handoff stay separate. No automatic event lane yet.
