# Native Reader Assistant idle strategy controls

The native GPUI Reader Assistant dialog now contains a session-local owner
selector (Auto, HotHold, AutoCompact, Stop) and explicit USD/CNY budget
presets, initially no spend. These settings apply to the one logical
dialogue currently owned by this Reader dialog, never a global Model
setting, Translator, another document or independently opened session.
No durable preference is written to the literature record. A new logical
session resets it; a future explicitly opened saved history may have a
separate device-local preference keyed by that exact conversation.

The actual current ACP actor telemetry is obtained by the existing worker
off-frame: current context used/size, same actor/config/profile exact last
turn observed usage, cache read/write, output, normalized hit denominator
when known, and a peer-reported currency cost if present. Observed model
calls are explicitly distinguished from an actual provider turn total.
Missing values display Unavailable, not 0. A previous configuration's
turn cannot be projected as current. Peer-reported cost is NOT a session
billing ledger; no charge or spending authorization is inferred.

The existing read-only model catalog is queried at most once per exact
observed actor/config/model transition. It uses the device registry's
catalog only (no arbitrary path, writes or network); genuine absent
catalog+sidecars may use the validated bundled in-memory reference, never
a corrupt catalog fallback. Show the actual snapshot version, candidate
count and bounded known public source URLs explicitly as a reference.
A canonical model name or single reference offer does NOT identify the
actual ACP provider/API account, accepted capability, pricing plan, cache
TTL, usage basis or spending. Current ACP still does not establish an
exact offer, ordinary provider max-input/max-output, reusable frozen
prefix cache witness, effective tariff validity and durable budget ledger.
Accordingly the shared `reader_maintenance::unavailable` decision supplies
an explicit fail-safe Stop recommendation with no quote. It is advisory;
it does NOT silently close the actor or initiate any maintenance request.
Budget selection is a planning ceiling, not permission to spend. The
reference data stays a labeled observation of that configuration, not
a continuously refreshed quote.

**Only explicit owner Stop is an effective action in this increment**:
when the exact Conversation actor is idle, no live/pending prompt or
unsaved completed reply exists, the owner selects Stop. The worker
rechecks exact actor/session/epoch/config plus idle and source scope,
requests real close and waits for its actual reap/profile lease release.
The UI says closing until that real close/reap, then stopped. Stale
or busy requests fail; don't replay or automatically reopen it. The
existing saved dialogue can be explicitly opened/continued later.
HotHold, AutoCompact and Auto remain selected preferences with economic
advice unavailable on the current transport; they do not contact the
provider, reserve spend, summarize history, or switch sessions.

## Current UI lifetime and future host work

The existing dialog still owns its worker: closing the dialog revokes its
source lease and requests shutdown. This checkpoint does NOT make
HotHold survive panel close. To deliver actual resident persistence,
a separate host-owned Reader session manager must retain one exact
approved logical record/source/profile/actor outside the dialog, weakly
attach/re-attach an owner view, cap resident session count and lifetime,
revalidate current immutable source and actual configuration, and keep
worker ownership until real reaping. Only actual supported provider
non-dialogue-mutating cache renewal/explicit compaction and a durable
same-session budget reservation may enable a bounded maintenance timer.
Expected idle and quote must be repriced at exact current actual offer
and time before any approved contact. Owner Stop/revoke, source or role
change and uncertain contact deny further activity and settle without
automatic replay. Translator remains a true one-shot, never resident.

## Source acceptance

- `reader_maintenance_observation::tests::reader_hit_ratio_is_observed_not_estimated`:
  absent/contradictory input cannot become an estimated hit; explicit zero
  stays observed zero.
- `reader_maintenance_controls::tests::unknown_route_never_becomes_a_quote_and_budgets_are_exact`:
  owner-selected strategy/budget with unavailable route cannot produce a
  price or provider action.
- Linux ignored integration
  `actual_reader_maintenance_observation_and_idle_stop` uses a self-authored
  local ACP peer (no account/network), real Reader runtime and immutable
  fixture source. Translator has no maintenance observation; Assistant
  obtains actual usage_update, absence of cache telemetry is preserved,
  Stop denies while actual request runs, exact idle Stop closes/reaps and
  stale actor is denied. No heavy compile or physical GUI acceptance in
  this source-only checkpoint.
