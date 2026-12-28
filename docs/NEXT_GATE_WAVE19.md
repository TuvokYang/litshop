# Wave19 continuation (planning during Wave18 freeze)

User needs full independent Zotero-aligned Rust+GPUI, Windows-compilable,
self-contained .lit per literature unit, no Zotero core reuse/login/database,
remote unit-only complete index recovery, 64MiB adaptive WebDAV, immutable
originals and independent annotations/notes/deltas, strict recovery and
rollback, native built-in OAuth MCP and ACP, compatible TS/XPI interfaces.
All14 product gates remain open until proven. Stable whole-product 10×
requires actual equivalent workloads, not best case or internal phase.
Do not weaken authority, privacy, scope, audit or strict process isolation.

## A: bounded exact native metadata-only ingest batch
Wave18 read-only Core design identified per-unit durable DB/marker overhead:
litshop-capture apply_records loops create_with_metadata; each native unit
stages and fsyncs files, dirty intent, authority rename + parent fsync,
project FULL SQLite transaction incl public+FTS, new clean generation and
sync marker. 10k units lead to 10k pairs of durable commits/markers.
Add bounded explicit *new-unit-only* batch (64/128 units and byte limit),
with unique canonical UUIDs and nonexistence prevalidation. Preserve fully
self-contained per-unit .lit authority and independent native recovery.
Each unit fully stage/fsync before publication, persist an atomically fsynced
explicit local operation receipt (operation UUID, ordered row ordinal,
assigned UUID, exact original record/initial revision digest, bounded chunk
identity) before dirty intent and first rename. Receipt not authority and
not required to rebuild from units. Under exclusive writer lock repeat
target absent check; deterministic rename fully staged units; fsync units
and staging parents before any SQLite clean commit; exact native current
head SHA read-back for each published new unit; one bounded existing
projection/public/FTS/negative transaction, clean generation then marker.
Final receipt only after publication and index commit. No cross-unit
atomicity claim. Crash midway exposes only durable complete units, dirty
projection forces reconciliation, never delete published authority.
Restart evaluates existence plus exact historical revision1 digest (even
if later user edit advanced head), not merely matching ID. Missing target
is unpublished/resumable only with matching original input/receipt;
ambiguous rename or receipt failure status unknown until verified, never
invent or overwrite. Missing receipt doesn't prevent independent source
recovery; no automatic idempotent retry without exact mapping. Rich notes
and replacements retain existing separate safe path. Test actual kill
at dirty intent, kth rename, directory sync, DB commit/marker, exact
idempotent retry/duplicate refusal, user edits between retries, no private
MCP release while dirty, independent .lit/source-only index and all history.
Measure actual same 1k/10k optimized import with exact data and
stage/fsync/publication/SQL-public-FTS/commit+marker phases; no speculative
ratio; no official Zotero import comparison on nine-thousand SQL-authored
synthetic benchmark records.

## A/F: bounded new-only public-index writer
Existing refresh_internal FULL outer transaction, FtsWriteBatch512 and
optional relational NewProjectionBatch64/4MiB. Even in relational flush,
each prepared unit separately public_metadata::write SELECT prior/UPSERT/
SELECT rowid, recompute grams and insert per-unit gram chunks plus membership.
Potential new native public bulk writer batches projection rows/gram pairs/
membership postings across bounded new-unit groups, precompute exact grams/
raw collection keys alongside prepared projection, byte and gram caps,
large/out-of-shape fallback. Explicit MAX(rowid)+1 only after same transaction
proves new IDs/no existing/reused rowid/orphan, otherwise ordinary safe writer.
Retain exact manifest digest, touched bidirectional membership closure/seal,
negative/FTS/source receipts; never bulk existing replacements, history,
or PDF continuation. Measure separate public prepare/SQL/gram/member closure,
FTS, final commit/marker and public backfill. Existing relational experiment
showed mixed results; actual matched source-only 10k and import evidence
must decide whether to keep. Prior source references lib.rs:348–410,
capture/lib.rs:946–965,index.rs:1974–2148, FtsWriteBatch1095–1140,
NewProjectionBatch1265–1410, public_metadata.rs:307–338 at Wave18 review.
No relaxed synchronous or deferred public readiness falsely complete.

Carry remaining F strict sandbox/official type-field-role schema, native
declarative plugin UI/reader/context, E citation integration and D actual
native UI/Windows physical MSVC, C exact reader source/correction, B verified
remote backup/history performance from previous plan and final Wave18 data.
No arbitrary third-party plugin code execution absent actual strict OS
sandbox. Actual native unit-only reconstruction benchmark now creates
immutable identical unit-only roots (only units copied, no derived DB,
Catalog, auth or PDF receipts), genuine PDF extraction and exact history/
typed source anchors, tombstone and unchanged authority. Prior 1k same
binary contention smoke is validation, not performance evidence.
