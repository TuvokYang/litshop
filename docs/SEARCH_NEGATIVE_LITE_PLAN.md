# Wave10 implemented: small exact necessary-gram certificate (optional)

Wave9 retains the exact v19 2MiB folded-byte certificate, optional OFF by
default, with borrowed checked block updates and native retained-row
projection experiment. Actual large-PDF edits improve but metadata-only
default no-hit is still slow and broad cert write overhead is not accepted.
Wave10 implements this bounded smaller alternative as explicit format2, not
an FTS miss shortcut. The historical design rationale and release gates
below remain useful; actual implementation and measurements follow.

## Proof and scope

Use the exact existing lowercase/literal semantics. Let a query term T be
the UTF-8 byte sequence of `term.to_lowercase()`, and let D be any actual
stored `search_docs.folded` row in the **same valid projection snapshot**.
If `instr(D,T)>0`, T is a literal contiguous substring in D and therefore
every contiguous byte unigram/bigram of T is present in D. Consequently if
an exact global monotone union of 1/2-byte grams lacks *any* of T's necessary
grams, no row can satisfy that term. For multi-term AND, absence for even one
term rules out the row. Empty terms provide no proof. For a 1-byte term
check its unigram; 2-byte term check bigram, and for >=3 bytes check all
adjacent bigram windows (optionally unigrams first). Works on actual UTF-8
bytes, including lowercase expansions, CJK, combining marks, emoji,
punctuation, embedded NUL; do not tokenize with FTS or estimate by Unicode
scalar count. Query terms and lowercasing remain existing functions. Check
on bounded necessary windows only. Any positive gram membership means
**unknown**, not match; return the exact original literal fallback.

This is an exact absence proof for covered grams, not complete membership
for all strings. No probabilistic false negatives. It cannot prove absence
where every constituent byte bigram exists, common in large multilingual
corpora. Example official title no-hit `zzzzbenchnotpresent` could be
proved by a missing `zz` in actual corpus, but must independently verify
actual stored folded union; don't assume from FTS miss or title sample.

The existing certificate partitions 1-byte 256 bits=32B and 2-byte
65,536 bits=8192B, total 8,224 bytes (plus 2 domain-bound SHA digests and
state). Full uses additional 256 first-byte trigram blocks of 8192B each.
A lite mode uses only these two exact short-gram blocks. For ordinary edits
it can cap accumulation/read/hash work to two tiny blocks. Existing
transaction-local common prefix/suffix proof and sparse touched deltas work
for 1/2 windows; deleted bits remain conservatively set. Both persisted
blocks still require length/domain checksum before absence proof and
incremental merge. Use same trigger-observed actual INSERT/UPDATE folded
coverage, same transaction and generation publication, full exact actual
folded scan on unknown coverage. No new proof until clean matching
generation, zero pending and warnings, pinned SQLite read snapshot;
existing facet/cursor/error validation before returning an empty set.
Do not drop the independent trigger, fsync marker, or durable source
mutation intent to save overhead.

## Persisted compatibility (implemented Wave10)

Implemented explicit certificate capability/format in derived state: version 1
full existing 1/2/3 gram union, version2/capability lite 1/2 only. A
reader must recognize its actual persisted capability and check only
covered blocks. Missing non-covered trigram block is *not* zero; older full
reader seeing unknown format must fall back, never reinterpret bytes.
Missing or corrupt required covered block, incompatible format, generation
mismatch, stale/dirty/pending/warnings or unavailable table all mean
ordinary original fallback. A requested capability switch builds from
actual folded rows in one transactional derived build; full→lite can
simply rescan, lite→full must rescan because missing full coverage cannot
be assumed. No authority or WebDAV payload changes, no extra files.

Format-preserving experiment alternative: intentionally saturate every
trigram block to all ones (conservative superset) and keep exact short blocks.
A query checking necessary 1/2 byte grams can still prove absences; saturated
trigram never gives false negative. But that leaves 2MiB storage and needs
explicit persisted capability or rebuild semantics when switching back to
full (otherwise old ready full state can remain saturated indefinitely).
Wave10 chose explicit version2 instead of storing saturated trigram blocks.
Negative table SQL schema itself remains compatible.

## Saturation and policy

Monotone historical gram bits accumulate and cannot safely be subtracted
without exact counts. Unigrams especially quickly saturate; 2-byte grams
also may be nearly saturated in mixed-language data. Intentional extra bits
can lose only proof opportunities (more fallback), never results, but a
higher hit rate must not be advertised where not measured. Observe per-block
occupied-bit fraction, proof hit rate by query class, and actual query
latency. A measured saturation threshold may disable the optional lite
proof or schedule an explicit safe derived rebuild from actual current
folded rows, not silently mark empty grams or bypass writes. Compare actual
post-rebuild retention vs cost; rebuild must be transactional, not in a
reader path where a partial projection could be trusted. Full exact mode
remains choice when lite cannot prove enough queries; default OFF until
broad measured costs and proof coverage justify change.

## Test and measure before default

1. Independent differential property: generate actual multilingual old/new
   folded strings and SQLite query terms (ASCII, CJK, contextual sigma,
   lowercase expansion, NUL, punctuation, emoji, short and multi-word).
   For every actual lite absence proof, original literal instr oracle must
   be empty. Compare full/advanced/page DTO, order, cursor, facet and errors
   against OFF. Positive grams never change original mode. Full mode
   still exact, lite proof only allowed for its explicit version.
2. Real native sequence create/edit/delete/recover/import/fast-forward and
   actual immutable source closure, ordinary retained-row path and full
   writer; trigger count and exact expected short-gram subset verify after
   each stage. v5/v6/current format migration to/from lite and full, missing
   state/trigger/covered block, corrupted checksum, valid-checksum missing
   bit test, corrupt row, unknown mode, rollback, pending completion and WAL
   reader snapshot pinned across concurrent writer. Full force rebuild
   always available. Standard/parallel and all-opt-in integration suite.
3. Same actual release binary/hardware/durable FS, alternating OFF/full/lite
   phases and retained-row opt-in separately, actual 1k/10k/50k native
   title-only creates/import, title/tag/note/annotation edits and bulk,
   explicit cold/warm/metadata-ready completion/verify, peak storage/WAL,
   raw p50/p95/p99 and trigger/hash/bytes-write counts. Include many
   genuinely novel grams, stable common grams and old high-saturation
   corpus. Preserve original source hash proof. Query classes absent
   ASCII/CJK/emoji/punctuation/short/common-gram/multiterm, positive/facets
   and exact DTO equality, actual proof counts and occupied bits. Reject
   default if any class regresses materially or coverage low.
4. Actual official 10k local Zotero comparison with same title data,
   exact no-hit and positive result sets, real MCP auth/audit/transport;
   compare OFF/full/lite same release and repeated quiet timing, collect
   actual proof diagnostics. Whole HTTP p95 is not Core-only latency.
   Current Wave9 official full opt-in improves selected no-hit while
   default still trails; do not generalize one ratio. User target remains
   broad >=10x robust equivalent native performance, not merely a giant
   ratio for one empty query. Proposed default gate same as prior plan:
   repeated native durable write overhead <=10% p50, <=15% p95, no large
   workload regression, acceptable cold/peak storage, actual useful
   proof hit rate, full safety tests. These are targets, not measured
   facts. If lite cannot meet them, keep default OFF.

This design was originally drafted in Wave9; production capability version2
was implemented and verified in Wave10 as summarized below.

## Wave10 implementation status and actual verification

Implemented explicit LIT_INDEX_NEGATIVE=lite format2, domain-separated
digests, exactly two persisted 32/8192-byte blocks. Existing =1 full format1
digests compatible; unset/0 OFF default. Strict requested and persisted
capability match required; read-only mismatch falls back. Writable
switch rescans actual folded rows and atomically removes old blocks, publishes
exact new state. Old full-only reader rejects unknown format2. Pending,
dirty, warnings, missing/corrupt block, trigger mismatch and WAL snapshot
guards unchanged. Lite dense + delta allocate/observe only covered widths;
prior folded edit prefix/suffix uses width2, no trigram access. Verifier
checks actual format's block count and exact subset. Core schema7 separate
additive EPUB migration; no authoritative file or WebDAV change.

Actual official Core standard parallel 22/22 passed (+2 existing ignored),
exact direct source same 22/22. All prior negative differential/Unicode/
short/punctuation/facets/WAL/pending/rollback/corruption/v5 migration tests
repeated for both full and lite. New format switch, unknown version, wrong
domain, missing required block repaired via actual edit, mode change within
live writer, and saturated constituent bigrams (abc absent while ab and bc
present) prove conservative fallback. EPUB actual independent source recovery
also verified.

Actual same deterministic 10,000-unit/20,000-doc corpus full/lite/off
cold-staged, exact original source 30,000-file SHA verified for each.
Lite 8,224B/2 blocks vs full2,105,376B/258; exact short occupied bits81/390
in both. All listed absent classes actual proof3/3 each on same-mode A/B,
exact ordered result DTOs, positive zero; lite absent ASCII Core/Reader
151.342→1.184ms /73.133→2.946, CJK1 71.833→.336 /84.094→.708,
multiterm118.239→1.140 /89.705→1.791. This corpus is not saturated;
explicit saturation fallback tested separately. Cold/read tmpfs contended,
not durable disk latency. Actual native durable ext4 one-unit six-mode
off/full/lite compare and 1k populated compare with retained-row opt-in show
substantial storage/verification improvement but noisy and sometimes worse
write p95. No default enable. Both optional negative and retained-row
experiments remain OFF. Raw and build evidence in external validation archive;
no blanket 10x or native Windows claim.

Actual 1k populated durable ext4 compare with retained-row ON (six cohorts,
OFF/full/lite/lite/full/OFF, 10 title/note/tag/novel edits plus 10 create/delete
per cohort), exact source+index verify each; original 3,000-file SHA unchanged.
OFF/full/lite p50 title88.60/97.33/152.02ms, note83.05/76.02/91.76,
tags64.31/71.19/109.04, novel74.34/80.56/128.08, create102.04/114.19/115.06,
delete27.97/53.10/26.42. Contended title/note p95 lite786/784ms vs
OFF178/315: no broad default acceptance. Initial 1k lite reader no-hit
ASCII6.666→1.312ms, CJK5.681→.741, multiterm4.130→1.341, proofs3/3.
Actual full/lite/off 10k cold summary: metadata-ready6.329/13.196/12.453s
(OFF/full/lite), completion13.443/17.956/30.088s, explicit verify
3.933/4.784/2.776s; contended tmpfs only. SQLite final OFF54,980,608/
full57,221,120/lite54,988,800B. All exact source hashes and per-query
proof counts archived in core benchmarks README and raw v10-lite-*.json.

Final official integration with LIT_INDEX_NEGATIVE=lite,
LIT_INDEX_REUSE_UNCHANGED=1 and LIT_INDEX_RELATIONAL_BATCH=1:
19/19 PASS (index_batch1, native_v1 12, lifecycle5, export_destination1).
Raw v10-core-enabled-lite-all3.txt. Full standard 22/22+2 ignored.
No fresh large 50k run this wave; earlier exact full 50k evidence preserved.


## Wave12 experimental deferred maintenance

`LIT_INDEX_NEGATIVE=lazy-lite` retains the same format2 exact capability but
does not build on ordinary open and never publishes readiness on a write.
Every write invalidates readiness in the same transaction; queries use the
original exact fallback. Explicit local `index-refresh-negative` rebuilds
only a clean committed projection with complete expected source coverage.
The SQLite snapshot pins generation/rows and the following mutation again
invalidates it. A stopped or failed transaction cannot issue a stale proof.
No remote or authoritative source mutation, no background task by default.
This is optional and not a default performance promise. Measure actual
durable native CLI writes and explicit maintenance separately using
`（external validation archive）`.
