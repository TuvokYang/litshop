# Wave 16: scoped public metadata accelerated by necessary byte grams

The local full bibliographic index remains a separate, broader search surface.
External MCP gets only the public projection, whose values are the previously
approved per-field metadata and sanitized URL. It never searches the opaque raw
metadata JSON. Collection fields are matched only against the applicable live
collection keys. Scoped queries additionally restrict the candidate universe
to approved unit IDs before choosing a match mode or hydrating a manifest.

## Exact candidate proof

Both the existing exact per-field literal predicate and the posting generator
use the Rust Unicode lowercase result, not SQLite NOCASE or a tokenizer. If any
lowercased field contains a lowercased term literally, that field necessarily
contains every consecutive three-byte window of that term's UTF-8 encoding.
This property includes multibyte characters, lowercase expansions and
punctuation, without imposing a word boundary. Thus any *one* sampled gram from
any term is necessary for an AND of the terms. The query selects the least
frequent from at most twelve sampled distinct grams; the posting union of
public fields is a conservative superset, not a match. The SQL JSON per-field
literal predicate (AND across terms) and native authoritative candidate
validation still decide matches. Unmatched words spanning field boundaries do
not become matches. No FTS no-hit or term tokenization assumption is used.

No gram is necessary when every term is shorter than three UTF-8 bytes: the
existing exact literal scan remains. A bounded posting generator marks units
exceeding 65,536 distinct windows as explicit fallback, and every query
includes those units before exact filtering. This is not an all-case latency
guarantee. Postings and fallback markers are derived data, never WebDAV
authority and never a required part of a literature unit backup. Updating an
unchanged public payload keeps its posting row identity and postings.

## Transactional readiness and recovery boundary

v12 backfills the public projection only, from authoritative verified native
manifests, retaining semantic and PDF continuation state and source rows.
Transactional triggers track affected units and invalidate readiness on
ordinary direct SQL mutations of the public projection, relevant item identity
and revision fields, primary manifest identity, and gram/fallback tables.
Authorized primary transactions capture the prior seal, touch IDs, and verify
exact active/public/primary identity closure of those touched units before
publishing a new seal. A full backfill and explicit verification check global
closure; explicit verification also regenerates each exact posting set.
Read-side readiness checks the SQLite schema cookie to fail closed when a
trigger is dropped. Current authoritative manifest revision/title/hash and
regenerated public payload are independently checked for each result before
release. Scoped release also verifies live scope.

This is an application-owned disposable index with a transactional integrity
seal, not a cryptographic attestation against an attacker who can arbitrarily
rewrite the database, schema cookie and seal simultaneously. Such an attacker
could remove postings and cause missing candidates unless explicit verification
is performed; fabricated result disclosure is still blocked by authoritative
candidate validation. Direct ordinary SQL mutation and schema-trigger deletion
are covered by actual tests. An invalid/unavailable index is not a certificate
of absence; the caller must use the safe alternative or report unavailability.
No private raw index fallback is permitted for public search.

The source-only indexed path also filters approved IDs and current live
membership at each FTS/trigram/literal match-mode probe, including resumed
plaintext grouped search. This prevents a moved-out or never-approved source
match from suppressing a permitted match by influencing a shared selection mode.

## Recorded evidence

Actual v12 Core lib binary: 37 passed, 0 failed, 2 benchmark-only ignored,
26.45 seconds. The dedicated public tests passed 3/3 including Unicode/CJK,
short and mixed terms, hidden extras/credential URLs, scoped collections,
exact differential oracle, missing postings and direct SQL identity mutations,
a transaction rollback, schema trigger deletion, authoritative candidate
tamper rejection, stable note-edit row identity and exact additive migration
retaining in-progress PDF and semantic extraction. See
`（external validation archive）` for raw logs and source digests.

The preceding v11 native 10,000-item synthetic fixture was profiled with the
exact public SQL closure and candidate selection in read-only Python SQLite
(3.55.0), contended, 30 samples per operation. Global closure median/P95 was
23.138/32.486 ms; rare literal selection 19.612/28.274, group
19.313/23.794, absent 19.740/34.564 ms. These timings exclude authoritative
candidate verification and HTTP reply/audit; they localize the old SQL
bottleneck, not an end-to-end app comparison. The old scan plans and raw
samples are preserved. The parent-controlled matched optimized native MCP
benchmark measures actual end-to-end effects separately. No global 10× claim
is made on the basis of this diagnostic or the proof-oriented tests.

### Actual v11 → v12 native migration and planner finding

Using immutable early-debug CLI SHA256
`0b14dc0f4432f2c9261e5ba3836864f3e7fcf6264c8451c9fbe22aed2e329948`,
the same 10,000 native units migrated successfully (28.272s contended
unoptimized, 10,000 reused and zero reindexed/pending/warnings). All 20,000
authority files (8,940,371 bytes) had identical aggregate tree SHA256 before
and afterward:
`9527577c277b8f7039279fcd4990a9f655720cd383a753978d080fa3f350e368`.
The derived SQLite file grew from 61,640,704 to 78,577,664 bytes, with
695,009 gram postings and zero fallback units. The exact result counts
were 11/19/0.

The v12 SQL diagnostic also revealed an optimizer pitfall: the unconstrained
inner JOIN plan scanned the title-ordered item index and parsed JSON before
checking candidates. Contended median selection was 36.728/37.968/35.686
ms despite very selective gram candidates. Forcing candidate-first join
order with SQLite CROSS JOIN (same ON predicates) in the diagnostic
produced exact identical results, candidate-rowid and item-ID indexed
access, and medians 0.0422/0.0603/0.0123 ms with P95
0.0836/0.0908/0.0172 ms. These are SQL-only diagnostics, not HTTP/equivalent
GUI timings. Raw plans and both scripts/data are retained.

The production query was then corrected to candidate-first CROSS JOIN,
with exactly the same ON predicates, seal checks, scoped filters, literal
predicates and authoritative validation. Targeted actual bundled SQLite
Core tests 3/3 passed (4.16s), including EXPLAIN of the production candidate
clause and the scoped/unscoped literal oracle. Full Core37/37 evidence
above preceded only this planner-order correction and the new plan test;
the parent final aggregate verifies the final graph. No further production
changes were made in this wave.
