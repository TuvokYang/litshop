# Wave23 global desktop table ordering

Local desktop API `desktop_page(sort,collection,after,limit)` returns bounded
typed rows and an optional generation-bound keyset cursor. Sort fields:
Title, Creator, Year, ItemType, AttachmentStatus. Both directions. Collection
is an active canonical stable collection UUID; resolve authoritative
organization definition and exact native membership key before selecting
rows. Cursor includes current projection generation, sort field/direction,
stable collection UUID, organization revision, missing group, exact key and
unit UUID. Cursor position is rechecked against indexed data and current
scope. Any stale generation, changed definition, changed direction/scope or
forged cursor position rejects; reload the table. This is a **local desktop
API**, not an MCP raw-field query surface.

## Exact sortable metadata
Each active unit's desktop row contains ordered raw creators, title,
raw date, known year, publication, item type, attachment/note/annotation
counts and exact unit/revision identity. First nonempty creator in actual
native creator order (not alphabetical MIN), title and type keys are
Unicode Rust lowercase of trimmed text, compared BINARY in SQLite. This
is deterministic, not locale-specific collation. Year is known only
for an unambiguous YYYY, valid YYYY-MM or valid YYYY-MM-DD, including
month/day/leap-year validation; invalid, freeform, and absent dates remain
raw and sort as unknown. AttachmentStatus sorts absent/present, not file
integrity or local/download status. Creation/modification timestamps
remain unknown; no filesystem timestamp or revision is substituted.

Unknown keys are always last in both directions. Within the known and
unknown groups, key and canonical UUID both follow requested ASC/DESC
direction, giving an exact stable tie-break. A per-field composite index
and separate missing-group keyset seeks avoid OFFSET and sorting only a
current page. A single page can continue into the missing group after
known rows are exhausted. Bound 1..1000 rows and 64MiB aggregate raw
typed-row JSON. Exact collection membership posting is applied before
selection. Search-filter global ordering is not implemented by this list
API; do not relabel local page sorting of filtered hits as global.

## Schema and authority

Main SQLite desktop_items (one row per current active UUID) and five
composite sort indexes only, no additional per-unit index file.
Schema14 additive migration rederives the disposable public+desktop
metadata projection from verified native current manifests, preserving
ordinary fulltext rows and exact in-progress PDF/semantic source receipts.
All new, replaced, retained-row, incomplete→complete, relational bulk,
tombstone/delete and full rebuild paths update desktop metadata in the
existing clean-generation transaction. Desktop changes participate in
existing readiness invalidation/touched identity closure; a direct SQL
desktop mutation or missing trigger/index denies ready view. The touched
closure is integrated in the existing public identity query, not a second
query per commit. Explicit full verification regenerates each desktop
raw row and sort key from exact native manifest and checks equality.
The projection is disposable, not an independent authority, nor a
cryptographic attestation against coordinated hostile DB/schema/seal
forgery. Unit-only recovery reconstructs all desktop data; collection
definition names/empty folders need separate organization authority,
while whole-list ordering is independently reconstructible.

## Actual evidence

Core native targeted PASS1/1, 0.46s: real active stable scope with
rename/deletion/restore, whole+scope, all five sort fields and both
directions across pages of two, exact independently sorted authoritative
oracle, ordered first creator, ties, CJK, case, missing/invalid/leap dates,
stale cursor, tombstone, direct derived mutation refusal and recovery
from independently exported .lit units with SQLite removed. Exact final
standard full Core PASS54/54, 0 failed,4 benchmark-only ignored,22.58s.
Schema13→14 test retains exact in-progress PDF/semantic task tokens and
row IDs; previous scopes/privacy/public/negative/metadata crash/PDF/OCR/
backlink tests pass. Exact same binary with LIT_INDEX_PUBLIC_BATCH=1
and LIT_INDEX_RELATIONAL_BATCH=1 full PASS54/54,17.90s; this is correctness,
not a timing comparison. Raw logs and source digests under
（external validation archive）

Steady-state write cost changes by one typed row plus five sort indexes;
one-time desktop/public exact backfill should be separately profiled.
Wave22 actual default import median19.830s vs older Wave20 15.842s in
one matched quiet sequence, but the same Wave22 binary explicit
public-batch0 in another sequence measured15.162s, while explicit1
11.496s. Unset and explicit0 execute the same branch in code; host/storage
variability and lack of matched phase profiles prevent causal attribution.
Retain default OFF for optional public batching until additional paired
same-binary repeats and exact failure proofs. Parent actual optimized
10k desktop keyset and import/source-only benchmark separate.
