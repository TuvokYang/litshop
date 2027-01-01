# Reader session maintenance: bounded local price decision

This is a pure host policy in `litshop-model-catalog::reader_maintenance`.
It does not connect a provider, keep a process alive, send a prompt, compact
a history, start a timer or assert the provider retains a cache. In
particular, ordinary ACP has not established an actual cache-renewal
operation or a safe autonomous compaction route. No such maintenance call
is enabled by this module. The Reader UI/worker integrations and owner
review/admission remain separate.

## Strategy and role boundaries

- Translation is a separate one-shot request. Its fixed document/role
  prefix may be reused when the actual provider supports it; each selection
  is independent, not cumulative assistant dialogue. The idle policy
  always returns Stop for Translator, regardless of cache/price/strategy.
- Assistant is persistent. Operator selection can be HotHold, AutoCompact
  or Stop; Optimal compares the complete eligible estimates. No strategy
  implies permission to send. No condition means a fabricated cache hit.
- Stop: no maintenance contact. For comparison only, price one expected
  **fresh reviewed continuation** with the retained exact prefix (cold
  cache estimate), if the host actually supports that continuation.
- HotHoldPassive: no maintenance contact. Assume only the actual observed
  reusable prefix read count, on a currently exact accepted cached text
  route, if the provider-specific estimated remaining TTL covers the
  complete expected idle horizon. An open process is not cache evidence.
- HotHoldRefresh: optional explicit, actual reviewed non-dialogue-mutating
  same-prefix renewal mechanism. The caller supplies each bounded planned
  call and provider-local billing time, including a reviewed estimate of
  TTL after its successful refresh. A generic ACP ping, prompt, quota
  check, or tool invocation is not such a mechanism. Offsets must occur
  before each estimated expiration and cover the expected idle horizon,
  with at least 60 seconds initial/inter-call cadence, at most 16 calls
  per plan, and remaining session calls/currency budget. No silent retry.
- AutoCompact: optional actual reviewed tool-free same-offer summary call,
  including bounded instruction/output and strictly smaller proposed
  prefix, retaining at least the fixed document/role tokens plus bounded
  summary. Estimate helper cold (no assumed shared cache); price one
  expected fresh compacted next-turn. This is neither automatic historical
  truncation nor proof a summary was actually generated/accepted/installed.
  Different summary provider/offer would require separate reviewed pricing
  and authority; it is not silently priced as the current provider.

This is one-step receding-horizon comparison (one expected return turn,
up to 24 hours of idle), not a lifetime forecast of human interaction or
provider cache eviction. Caller can reassess once the actual accepted
configuration, prefix, usage, TTL estimate, horizon or tariff changes.
Unknown/noncomparable inputs never become estimated free traffic. A
requested strategy that lacks evidence falls back only to local Stop
with its candidate reasons, not a different background call. Ties prefer
fewer maintenance calls, then Stop, then passive.

## Exact arithmetic and conservative envelope

Only a caller-held exact currently accepted provider/API id and ordinary
text capability/limits can be compared to a `Catalog::resolve` offer.
Canonical model-only lookups, display names, guessed endpoint or unreported
cache policy are not sufficient. Model catalog capacity/capability supplies
reference ceilings and cannot substitute for actual provider facts.

Normalize observed input using actual provider read basis:

- Fresh: total = reported fresh + observed read + observed write.
- Inclusive: fresh = reported total − observed read − observed write.

Absent counters are unknown; a zero is explicit only for a separately
known non-applicable meter. Require an actual observed prefix cache-hit count
bound to the exact current prefix; a generic historic hit percentage or
old configuration is not a reusable prefix witness.

At each hypothetical call, for total input P+Q (retained prefix + suffix),
use exact input-context tariff tier and explicitly supplied provider-local
billing time. The only implemented tier basis is verified total input.
If local time, timezone, source citation, exact tariff identity, rate or
meter semantics are missing/ambiguous, reject rather than use the machine
clock or choose a price. Time-limited rows are not treated as all-day rates.
Additionally a host must pin the actual current catalog version, generation
and explicitly reviewed absolute price-validity interval. Every planned
call must fall inside that half-open interval, and the catalog generation
must not be more than seven days old at the forecasted call. A changed
version, stale catalog, unknown effective instant/zone or uncertain
interval refuses the estimate. This is separate from the daily/weekday
price tiers. No automatic inference of a cutover is performed.

Google Gemini 4 official caching note:
[Gemini 4 caching pricing changes](https://aistudio.google.com/docs/caching#gemini-4-caching-pricing-changes).
The announced effective date is 2027-01-12 for non-Batch Gemini 4 paid
cache writes at 1.25× base input, reads at 0.05×, minimum default TTL five
minutes; Batch excluded. The cited page does not establish an exact
effective UTC hour/timezone. Do not infer an exact cutover (or ACP support
for a cache-control request); leave the uncertain interval unpriced and
review actual provider route and fresh effective source separately.
The fixed-time arithmetic fixture's UTC boundary is synthetic, not a
claim about Google's real instant. No bundled catalog price is changed.

No rate is inferred from TTL reference notes (including the current catalog
cache-write reference-only entries).

Let R = estimated reusable cache-read tokens, W = separately billed
cacheable misses (zero only for an explicitly known ordinary-input-on-miss
policy), F = total input − R − W, O = bounded output. For the exact applicable
rates in currency micro-units per million tokens:

    estimate = F*p_input + R*p_cache_read + W*p_cache_write + O*p_output

The integer result is currency × 10^12; do not round each component.
Each call's conservative cache-risk ceiling is:

    ordinary_noncacheable*p_input
      + cacheable*max(applicable_input, applicable_read, applicable_write)
      + O*p_output

Every nonzero/possible meter has a sourced exact price. A caller-supplied
known route distinguishes Uncached, implicit-cache-read/ordinary misses,
or an actual separately priced explicit write option. A missing cache-write
price on a route that may bill writes is unavailable, never free. Read and
write tokens cannot be double-counted. Prior actual plus conservatively
reserved/uncertain spend, entire estimated maintenance and next-turn
ceiling must fit one immutable session currency/budget, using checked
integer arithmetic. The quote provides the expected cost, full risk
ceiling, idle-only risk ceiling and exact maintenance call count.

These ceilings are for the supplied exact hypothetical request sizes,
billing times and billing mode. They are NOT a guaranteed provider
invoice, not an authority or durable reservation. A future production
driver must recalculate at actual dispatch against the current exact
catalog revision/tier/time and actual token limits, atomically reserve
worst-case cost before any provider contact, settle from actual normalized
usage, and retain uncertain spend without automatic replay. Provider
eviction/TTL, extra service/tool/modality charges, non-text transport and
unreviewed provider routes are not predicted here. No foreign currency
conversion is attempted.

## Cache-risk warning

`ConfigWarning` is per logical reader session host-only UI state.
Only the actual accepted actor UUID, actual configuration revision, and
opaque canonical accepted profile revision/model/options/route digest
enter the latch. Initial acceptance is quiet. A new accepted revision or
changed accepted configuration yields a pending warning, acknowledged
only after displaying that exact warning. A failed display remains
pending; a stale acknowledgement cannot consume a newer warning. An
explicitly reviewed replacement actor with identical accepted fingerprint
transfers the pending/already-shown notice without creating another;
retired actors cannot reanimate. This receipt does not permit a prompt,
review bypass, provider reconnect or stale history replay. New turns still
require the exact reviewed current actor/source/model/config and actual
worker writer-admission fence.

## Source acceptance

`reader_maintenance::tests::`: six deterministic tests check exact
fixed-point arithmetic, full-miss upper bound, budget and cadence,
provider/cache evidence, fresh/inclusive count normalization, all four
meters including unknown cache writes, exact two-dimensional tariff
boundary/time, compaction estimate, translation one-shot and exact
configuration warning liveness/acknowledgement. Synthetic in-memory
catalog rows only; no real API calls, credentials or external data.
This checkpoint is source-only; no production worker or GUI integration
or heavy build is asserted.
