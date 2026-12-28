# Wave 8 design: lower-cost exact negative certificates

Status: read-only code audit and proposed work, not yet implemented or timed.
The current default remains OFF. Preserve the exact folded-byte fallback
semantics, immutable source commit, projection recovery and SQLite durability.
No new index files, synchronization payload, authoritative data, or dependence
on probabilistic membership is required.

## Current behavior and actual evidence

Audited `lit-core/src/index/negative.rs` (SHA256
043dab1d5bcde67a1b62422bf535e6ef70762474887446146ce3ea06a88f100c)
and `index.rs` (a5e9953c69de71f0c00aaedcbf1170b2655a6385971c9aaa77ea74cd89b3f7c4).

* `Bitmap::default` allocates/zeros 2,105,376 bytes (32 + 257×8192)
  for every incremental and empty writer, even a one-word change. A touched
  bool per block is maintained; add loops through every folded byte and
  its 1/2/3-gram windows. The writer's state and trigger coverage include every
  actual inserted row (including partial metadata-ready rows).
* `publish_merge` scans 258 flags; for each touched block, it selects and
  copies the entire existing BLOB, hashes/verifies it, then bytewise ORs
  8192 bytes (even one new bit). It already avoids UPDATE if nothing changes,
  and only spills changed blocks (digest plus BLOB). Thus the main suspected
  repeated cost is **read/CPU/hash/preparation**, not rewriting all 2MiB.
  Measure before attributing: transaction state/trigger writes and actual
  new block writes matter too. Monotone old bits are intentionally retained.
* `write_projection_batched` deletes every previous projection row and
  reinserts every current doc (including unchanged notes/PDF text), so even
  a title-only edit feeds all folded docs to the gram loop. Relational
  insert batches are already covered, and metadata-ready completion reuses
  exact metadata rows when verified equal. `Writer::finish` compares
  trigger-observed count to seen; mismatch or invalid touched block triggers
  full folded scan + full certificate publication, inside same transaction.
* Projection commits and generation/marker publishing are unchanged by
  certificate use. `proves_absent` uses pinned read snapshot, current clean
  generation, zero pending/warnings and checked block; only literal fallback
  can be skipped, only on actual absent necessary UTF-8 byte gram. Positive
  membership means no conclusion. Corruption/missing block => original query.
  Force rebuild drops/reinstalls certificate schema.

Evidence: lit-core/（external validation archive）,v7-negative-10k-off.json,
v7-negative-10k-on.json,v7-negative-native-write.json,
v7-negative-50k-on-staged.json}. 10k same-fixture cold 24.876→31.771s;
native interactive title p50 22.114→43.952ms, note p50
19.052→54.312ms. 50k actual source units /100k source docs, 50 staged
completion batches, full verify passed; absent ASCII 248.006→2.054ms Core page
(120.75×), 493.494→4.406ms Reader (112×), absent CJK1 693.508→0.498ms Core
(1393.56×). All compared DTOs exact; tests proved no-hit use. The 100k-unit
build did not finish due to shared capacity. Bigger ratios on this synthetic
shared host are not typical-user or whole-app acceleration claims.

## Minimal safe implementation, ordered by expected return

**A. Cheap transaction-local accumulator, no on-disk format change.**
Separate dense full rebuild collector from incremental delta. Incremental
holds a small touched-ID list and lazy per-block accumulator: use a fixed
258-slot Option plus Vec of active indices, allocate 32/8192 only on first
touch. Accumulate unique local bit positions (u8 bit positions in block0,
u16 elsewhere) and transition a heavily occupied block to a dense bitmap
at an empirically chosen threshold; no lossy compression. For sparse
blocks, sort/dedup once (or use bitset + unique-index vector); merge into the
checked old BLOB only at actual distinct 0→1 candidate positions, rather
than scanning 8192 bytes for each touched block. Dense scans remain sensible
for batch/cold builds. Keep `checked_block` length/domain SHA verification
for every block actually read, `store_block` only on true change. Bind
prepared read/write statements outside the loop if possible; verify whether
existing prepare_cached already removes this overhead. Do not cache old
BLOBs across transactions. No schema bump. Instrument allocation bytes,
distinct grams, touched IDs, checked/hash bytes, changed-block bytes, SQL
calls and phase time to select dense cutoff by evidence, not intuition.

**B. Proven pre-existing folded coverage on replacement.** In
`write_projection_batched`, only when `replace` and Writer mode
Incremental, read prior exact `search_docs.folded` rows for this unit inside
the same writer transaction *before* deletion. Current generation's ready
certificate is a superset of all those actual old folded rows. For new
records with byte-identical folded string among the prior rows, count each
INSERT in `seen` but do not reaccumulate its grams. Source metadata, note IDs,
anchors, timestamps, FTS and all authoritative commits remain unchanged.
Compare full bytes (not doc ID, hash alone, case-insensitive collation,
or old in-memory manifest). Prefer matched kind/source_id then byte
equality, using borrowed values/bounded memory. Exact bytes can be covered
by any old row; do not infer containment from matching identifiers. If old
read errors, budget exceeded, mode not Incremental, force/rebuild, or
generation mismatch, just accumulate normally. No new negative proof is
permitted on pending/dirty/warnings. Relational new rows remain normal.

Option B2, only if B and A measured inadequate: accumulate exact old-unit
gram set and subtract it from exact new-unit gram set, even when folded docs
changed. This is a *set operation* with same byte-window rule, not deleting
anything from persistent bitmap. Prior covered folded set P implies all its
grams contained in C_old; if N are actual newly inserted folded docs,
C_new = C_old OR (grams(N) minus grams(P)) is still a superset of every
new gram. Unchanged rows, deletions, duplicates and arbitrary old-note
reordering cannot violate inclusion. For large units, rereading/processing
old text may cost more than hashing a few blocks; use bounded per-unit
policy, benchmark. Test nullable anchors, repeated doc bodies, short
Unicode/lowercase expansion, folded strings containing NUL. Trigger count
must *still* count every inserted/updated folded row; separate seen-row
counter from new-gram accumulator. Never mark transaction ready on mismatch.

A/B avoid ordering changes and do not rely on an external cache.
If full-rebuild accumulator or deliberate proof verification sees corruption,
retain existing error/rebuild behavior. Skipping an already-covered string
never converts a corrupt/missing block into a new proof: queried blocks still
require checksum and explicit verify checks even well-checksummed missing
bits. Existing logical fault model (SQLite unauthorized changes that bypass
triggers and generate valid hashes are not a supported edit path) must not
be expanded.

**C. Batch and deferred build, not relaxed commit.** Use actual existing
single-transaction relational writer and bounded metadata-completion
transactions (`<=1000`), one Writer for whole transaction. Don't add a
per-unit negative commit; do not silently batch acknowledged user source
writes without their durable per-revision commits. For pending metadata-ready
bulk indexing no proof is allowed already; optional policy can mark
certificate not-ready for intermediate batches and build once from actual
folded rows at final clean completion (same transaction), rather than
maintaining bitmap when no reader can use it. Keep trigger/state logic,
including if there is a crash before final completion: no ready cert
publication, next enabled writer detects not-ready and rebuilds/defers.
A separate eventual post-completion build is also safe with ready=false
until committed, but must not block or advertise proof before actual full
source projection has been scanned. Explicit verify and read remain valid
without certificate. Instrument this separately from A/B.

**D. Saturation heuristics, optional after evidence.** A positive bit is
not a proof. Within one transaction, a verified all-ones block can skip
new-bit merging, but current checks must still verify actual stored block.
Don't persist an unchecked saturated flag. For format-preserving reduction,
skip accumulating unigrams/bigrams or individual block grams only IF
checked current block is known all ones, or intentionally publish all ones
(a conservative superset). That latter optimization sacrifices recall
of negative proofs (not query-result recall); only consider for measured
high-entropy blocks with negligible useful proofs. Avoid intentionally
saturating CJK/short-term blocks without measured representative query use.
Rebuild resets historical excess bits from actual current projection.
Calendar or threshold-triggered rebuild must happen only derived/idle
and measure peak storage and latency. If disabled due to saturation, set
ready=false and do original query; re-enable explicit or after measured best
policy. Compare proof hit rates by term class, not just total saturation
and average query speed.

## Explicitly rejected shortcuts

* Cross-transaction writer cache keyed just by generation UUID, process-local
  root string, path, SQLite data_version, or last attempted commit: unsafe
  across rollback/reopen/replacement/external connection edits or unsupported
  physical modification; stale bitmap could omit newly added grams. Dirty
  source marker changes before projection, and old generation can remain
  unchanged on an intent or rollback. Use transaction-local objects only.
  Future cache needs exact DB identity, same connection and committed
  generation receipt, all mutation invalidations, rollback/crash protocol and
  still checked persisted proof data. A generation-only cache also risks
  masking corruption instead of triggering existing checks. Not needed now.
* Probabilistic fingerprint/digest equality instead of exact old folded
  bytes; deleting bits by count without transactional exact reference
  counts; trusting FTS no-hit, cached negative query result across edits,
  only indexing titles or current visible scopes; weakening block digest,
  triggers, checksum verification, snapshots, schema/recovery, or fsync.
* Changing 8KiB blocks to smaller repartitioned format immediately. Could
  reduce hashing of a few novel trigrams but increases row/probe/digest
  overhead and migration complexity, and old full BLOBs are already only
  updated if changed. Evaluate only after A/B/C measurements. If needed use
  new explicit certificate format + transactional drop/rebuild from actual
  folded rows; old schema reader falls back. Never reinterpret old block
  bytes or version.

## 1k actual HTTP: separate bottleneck from 50k Core

Use wave7 release paired raw fixtures (official Zotero11 and same candidate
CLI SHA b10637dafec24633b0c314d495c3595a58320911d17389c4413f9d4d42daf362,
1,000 titles, 30 measured requests/5 warmups, exact no-hit set).
`（external validation archive）`:

| Candidate run | Lit MCP no-hit p50 / p95 ms | Zotero no-hit p50 / p95 ms |
|---|---:|---:|
| off pass1 | 8.185 / 11.698 | 11.686 / 15.896 |
| on pass1 | 7.907 / 14.814 | 28.747 / 102.407 |
| off pass2 | 10.114 / 18.672 | 13.128 / 17.203 |
| on pass2 | 4.962 / 9.222 | 14.867 / 26.172 |

Same Lit candidate mode off→on p50 ratio ~1.04× and ~2.04×; p95
~0.79× (regression) and ~2.02×. Zotero-side p95 varied by ~6×; its
paired ratio cannot isolate certificate effect, and no endpoint 10× claim.
Import time also varied (off1 1.582s, on1 4.042s; off2 2.040s, on2 3.427s).
Unlike 50k full-text-heavy corpus, 1k title-only fallback may be small.
Endpoint includes transport, OAuth bearer checking/rechecking, durable
request and outcome ledger commits, read-only SQLite open, Core search,
JSON serialization and queueing. Wave7 paired raw end-to-end results have
**no embedded phase timing or proof diagnostic**. Do not assert an exact
wave7 bottleneck or even that every no-hit exercised certificate from
these measurements alone.

The plausible floor is durable audit and transport, supported by distinct
actual wave6 quiet 1k MCP-to-MCP profiling
(`（external validation archive）`): fresh rare query WAL/FULL
before/after medians 4.626/4.518ms, Core open+query 1.595ms, whole
14.747ms. Steady trimmed rare 4.487/5.410ms vs Core 2.158ms, whole
16.163ms. Empty fresh 2.356/1.967ms vs Core .921ms. Standalone open
microprobe .031ms p50; not subtractable from endpoint median. These are
different build/workload and indicative **candidate** bottlenecks only.
Do not delete/write-behind audit or weaken OAuth/scope checks.

Next measure exact candidate release on same 1k fixture, off/on
off/on interleaving on a quiet host and real durable disk; augment existing
test-only `litshop-mcp::phase_profile` to include no-hit, current grant scopes
and proof-counter deltas separately, Core mode probe duration, certificate
and literal query duration. Use actual loopback requests, same auth path
and request/outcome counts, actual fresh/steady 10k audit retention. Capture
server authentication/auth_recheck, audit_before/audit_outcome, reader_open,
sqlite_open_and_query, result_projection, JSON, HTTP response and client
roundtrip; nested phases not additive; per-request rather than subtracting
aggregate medians. Capture proof hit and query correctness; no benchmark
instrumentation exposed to MCP clients. Measure title-only and mixed
attachment/note 1k, 10k, 50k. If audit remains floor, investigate safe
prepared statement reuse, bounded audit trim amortization inside same
durable per-request transactions, connection reuse under existing auth
mutex, actual fsync latency. Avoid asynchronous durability/approval changes.
Transport measures may compare a normal persistent HTTP client versus
new connection per request, both endpoint release paths and same grants.

## Acceptance matrix and actual measurement

1. Keep all current four negative differential/fault tests, enabled
   relational/native/lifecycle tests (previous 19/19), extend for exact
   pre-delete coverage and sparse/dense conversion. Randomized edit histories
   including unchanged body with changed source ID, addition/removal/order,
   multiple equal bodies, casefold expansion, ASCII/Unicode/CJK short terms,
   punctuation, embedded NUL, multiword and facets/cursors, metadata-ready
   pending, dirty generation, tombstone/recovery, force rebuild. Compare
   identical page/advanced DTO/order/errors vs certificate OFF and verify
   actual folded gram subset. Repeat with v5→v6 migration/missing block,
   corrupted block checksums, checksum-consistent missing bits, missing
   trigger/schema, accidental unobserved INSERT/UPDATE and transaction
   rollback. Concurrent reader pinned across writer commit; kill/reopen from
   before intent, after source commit, before/after SQLite commit+marker.
   Exact source unit/.lit and no lost edits. If future state allows a
   different result/error than current oracle, stop and investigate.
2. Profile A alone, B alone, A+B, optional C separately, compare baseline
   OFF and current ON. Instrument Writer begin/observe/old-folded read/
   collect/publish/hash/check SQL/trigger counter/commit, actual allocations,
   unique/touched/changed blocks, SHA input bytes, sqlite/WAL bytes and
   transactions. Distinguish no-op bitmap merges from true new rare gram
   updates. Keep same digest/verification paths. Benchmark harness logs raw
   per-operation samples, p50/p95/p99, process RSS/peak disk, CPU if feasible.
3. Same deterministic native source corpus 1k/10k/50k units (report actual
   searchable docs distinct from unit count). Separate source generation
   from fresh cold rebuild wall time, metadata-ready first actionable open,
   bounded completion, explicit verify and warm open. Sequentially clean
   derived DB/WAL before repeat and use known private disposable roots; 100k
   only if capacity permits. Cold compare identical corpus same hardware,
   release build with recorded SHA/features, disk+filesystem+OS, free space,
   thread count. At least 3 alternating paired trials after warmup, retain
   every trial; stage/pause other builds/tests.
4. On each populated 1k/10k/50k corpus use native V2 authoritative edits
   (not direct SQL benchmarks). Pick fixed deterministic cohorts and
   distribute e.g. 200 each title-only, existing note, new note, tag/facet,
   annotation/OCR/derived page text updates; also new unit creation,
   deletion/restore and bulk import batches. Include small edits to 10+ large
   unchanged docs and one long/novel multilingual note. Same initial valid
   snapshot, operation sequence and source lengths each mode; no shared
   mutations across modes. Include repeated edits with stable grams and
   novel ASCII/CJK/emoji grams, no-op or duplicate note bodies, and
   historically saturated library. Measure individual durable user-visible
   latency, end-to-end batch throughput and verification. Verify latest
   positive new unique marker and deleted prior marker after every sampled
   interval, full end exact unit/index verify per mode. Compare exact
   normalized IDs/DTO/order on identical source replay.
5. After each build/write stage, no-hit and positives across representative
   query classes, exact A/B result matching, proof/check counters.
   On 1k supplement actual HTTP benchmark above. On 10k/50k reuse real Core/
   Reader benchmark, including impossible facets and globally common grams,
   lexical advance/advanced pagination and actual positive hits. Do not
   optimize only all-empty corpus.
6. Release recommendation: default OFF unless repeated optimized ON has
   acceptably small durable native-write overhead (target <=10% p50 and <=15%
   p95; no major workload regressions), cold and peak DB/WAL also acceptable,
   unchanged all regressions and representative no-hit proof benefit remains.
   These are proposed gates, not measured facts. Even successful certificate
   work is only one query class, not the user-wide 10× target. Report exact
   actual matched native Windows + Zotero comparison separately when possible.

No changes to production source or builds were performed in this planning pass.

## Wave 8 implementation status

Implemented A and B with a simpler exact B2-style boundary optimization:
incremental state uses lazy touched blocks with sparse u16 positions; converts
an individual block to a dense exact bitmap at a fixed bounded cutoff.
Rebuild/empty still uses original dense collector. No persisted format/schema
change. A replacement captures actual prior folded bytes by (kind, source_id)
from the same SQLite writer transaction before deletion, with 8MiB/100k-row
budget and safe full observation fallback. Equal byte prefix/suffix windows
are already contained in the prior certificate: only windows intersecting
the modified span or crossing a prefix/suffix join are new. In particular
deleting a middle substring does not drop the unigrams/bigrams/trigrams
crossing the new adjacency. Entirely equal prior/new byte strings return
without adding bits, while trigger-observed inserted-row count still
advances. No stale cache, no hash-equality substitute. Each actually
touched stored block still receives length/domain SHA check and only
changed BLOBs are written. Full scan fallback remains.

Implemented C: metadata-only initial refresh and intermediate completion
transactions intentionally leave optional certificate not-ready while pending;
opening incomplete projection won't build it. Final complete batch or last
ordinary author edit publishes a full scan of actual folded rows and
generation together when needed. Existing pending/dirty/warnings gate,
same snapshot, trigger coverage, and original query validation are unchanged.
Actual source edits and projection generation/marker durability unchanged.
No saturation heuristic or format partitioning implemented; default OFF.

Official targeted tests 7/7 passed (7.14s test runtime), including original
exact search/Unicode/facets/WAL/corruption/migration/rollback, new
bit-for-bit dense oracle sparse delta (changed UTF-8/NUL, insert/remove/
join boundaries, duplicate-heavy conversion randomized edits), actual
native V2 note/title replacement + duplicate note + .lit import + rebuild,
and actual deferred 3-unit staged completion/reopen/last ordinary-edit
publication. The separate final aggregate/regression tracks broader
workspace validation. Benchmark results are in external validation archive;
same v18 vs candidate source hash and toolchain evidence retained.
