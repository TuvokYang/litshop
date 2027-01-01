# Resident Reader host and scoped maintenance accounting

Independent host foundation; no Reader dialog/worker implementation is
changed in this checkpoint. The baseline GPUI still closes its actor
with dialog Drop. No automatic provider calls, cache renewals, background
timer, automatic summary, or ACP built-in compaction are enabled.

## Lifecycle

`ReaderResidentHost` is an owner-held background host manager, not a
window entity. A logical Reader ID binds exactly one immutable library
identity + selected source/anchor digest. An adopted physical actor binds
UUID, opaque epoch, actual accepted configuration revision+digest and
exact retained prefix digest. A move-only owner activation review pins
this exact already separately reviewed idle worker, scope and host
revision; this API neither launches a provider nor grants tools.
Rejected adoption returns the worker to its current owner, who must stop
and reap it. Four simultaneous actual owned actors and 32 logical
records are bounded, and retired actor identities cannot reanimate.

An attached view receives an ephemeral exact actor ticket; a second view
invalidates the older ticket. Explicit detach closes only the view
attachment. The host owns the same actual worker, never creating
another or contacting provider merely because a panel closes. Strategy
is per logical conversation, carried across a separately reviewed actual
actor replacement after reap, not global model settings. Selecting
HotHold/AutoCompact/Auto is not a grant. Explicit idle Stop requires an
owner review and the actor port's **actual checked close admission** at
the same identity and idle state; stale or busy actors deny it. An
explicit shutdown review may cancel a running actor. Revoked scope/
configuration or failed actor triggers only idempotent owned shutdown,
never paid activity. Worker/capacity is retained until actual physical
join and lease release. Unsettled maintenance intent stays retained
even after reap, blocking same-logical replacement until exact recovery.
Host shutdown owns close-and-join; the host must live off the GUI frame.
No port method can send a model prompt. A future actual Reader worker
adapter must implement the checked-close and actual join contract, not
infer reap from a provider state flag. The tests use controlled real
threads only, not an actual provider process.

## Maintenance ledger boundary

`Ledger` is a cumulative immutable-budget projection with a typed
exclusive journal CAS port. Amounts are exact currency × 10^12.
Opening an existing journal cannot replace the logical scope, currency,
cap or initial spend. Unknown initial spend and unknown user-turn
charges block new paid maintenance. Actual ordinary user-turn receipt
and actual known/uncertain spend must be accounted for too; no
interpretation of an ACP cost hint as a verified session invoice.

The pure catalog policy must produce a feasible paid single-contact
forecast under the exact currently accounted budget. A plan is pinned
to the actual actor/source/config/prefix and exact hashed catalog offer
and tariff witness, catalog effective version, prepared plan witness,
scheduled time/window and conservative idle upper bound. Multi-renewal
plans are NOT admitted as one generic authority; each next action needs
a fresh exact review/quote. Dates and freshness use the independently
verified pricing interval, never an assumed cache TTL/cutover.
Review has no effect; an explicit approval with unchanged head writes
the immutable reservation first, before any writer admission. The
reservation receipt is move-only and can be checked into the matching
resident host only while that ledger row is actually reserved.

At the actual future provider boundary, the native writer must
revalidate accepted exact actor/source/config, actual reviewed
operation/capability, current tariff/effective window and bounded
actual cost, with the same plan/tariff witnesses. The ledger's separate
CAS Admit must durably succeed before any contact. Its move-only
accounting receipt still does not grant network or prompt permission.
A provider result's known actual charge is booked, including any
overrun (then fault closed); uncertain admission/physical delivery or
usage books the entire upper reservation and blocks future paid work.
There is no automatic retry, no replay, and no release of an admitted
reservation just because the process is gone. A known unadmitted intent
may release; unresolved replayed records require explicit exact
reaped-worker recovery. Settlement witness is generated only for a
journal-proven Released/Settled row, not from an owner-editable display
balance.

Journal records contain only typed opaque UUID/digests, bounded costs,
timings and states, not prompt, path, auth, raw profile or provider
session data. The replay-derived projection checks exact sequence,
previous hash, legal transition, source and hard budget, caps contacts
and record count, and preserves terminal record capacity. Ambiguous
append/receipt freezes the current writer, gives no admission token;
authoritative reopen replays original records with no regenerated
receipt. The actual production journal implementation must hold its
writer and physical storage identity, fsync/transaction and CAS before
ack, return definite rejection only if no effect, and preserve all
actual user-turn receipt/reconciliation across crash. A lost external
usage event must not be treated as zero. There is no production storage
adapter or provider admission route in this source checkpoint. The
synthetic test-only SQLite journal exercises actual reopen/atomic CAS
and unknown-after-commit; it is deliberately not a production database
initializer or general caller-selected path.

## Acceptance source

- `reader_resident_host::tests::` (2): controlled actual worker thread
  retained after view detach, same actor reattach, superseded view
  callback denial, busy idle-stop denial, retained capacity before real
  join, exact reactivation and old actor denial, source revocation,
  stale stop review and manager-owned shutdown.
- `reader_maintenance_ledger::tests::` (4): actual disposable SQLite
  journal and resolved sourced bundled tariff used only with simulated
  host facts; reserve/admit/settle/reopen, immutable budget, stale
  actor, unknown user invoice, unknown reserve/admit post-commit,
  exact reaped settlement with full uncertain charge, actual overrun
  recorded and blocks later paid work.

No actual provider network, commercial account, generic tool, cache
control, prompt, summary or UI behavior is exercised by this independent
source milestone. Before native GUI integration, verify actual existing
Reader worker ownership and same-source binding, implement the sole
authoritative durable device-local ledger and reviewed exact provider
writer admission, pair the host's held intent with the ledger's one-use
admission and settlement, reprice actual calls and account all actual
usage. Unknown price/cost/TTL/capability stays fail closed. No production
timer or automatic retry.
