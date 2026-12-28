# Wave 9: exact native projection retained rows (experimental)

## Rationale and status

The v19 optional folded negative certificate is exact and very fast for
large no-hit fallback queries, but previous actual durable edits showed
substantial and variable overhead. Optimizing the bitset alone cannot
remove the existing native update path's main unnecessary full-text work:
every ordinary revision deletes and reinserts every search document, FTS
row and trigram row for a unit, even a title-only edit with hundreds of
unchanged PDF pages and long notes.

Wave 9 implements a schema-preserving opt-in
`LIT_INDEX_REUSE_UNCHANGED=1` for that ordinary next-revision path. Default
OFF until matched tests/benchmarks justify a different default. Independent
`LIT_INDEX_NEGATIVE=1` remains OFF. This is not a storage format or sync
change. Authority is still immutable packed unit revisions; same dirty intent,
SQLite transaction, generation and fsync marker ordering. No asynchronous
acknowledgment or durability relaxation.

## Eligibility and proof

Only the native `project` call may request reuse, after verifying the
just-published manifest. Old projection must be complete, no per-unit or
global warnings/pending, nonempty old signature, next revision exactly old+1
with exact parent revision, prior clean generation marker and unchanged
units-directory identity. Read actual old immutable revision and compare its
SHA-256 to recorded prior projection identity, same unit ID and active
manifest. Any missing or malformed evidence falls back *before mutation* to
existing full writer. New units, migration, tombstones, same-revision derived
page/reader refresh, explicit rebuild, startup dirty/crash recovery,
synchronization/reconciliation, metadata-ready completion, warnings and
missing markers retain the full safe path.

Prepare new canonical full projection from actual source as before. Plan
inside the same writer SQLite transaction, no mutations during planning:
verify prior item revision/title and complete authoritative non-page source
key closure (metadata, all notes, annotations, attachments); previous
derived PDF rows must belong to a known old attachment/version/page key.
Read actual old search_docs rows by unit, verify both FTS5 and trigram
row membership. New rows unique by (kind,source_id). A row is retained only
by exact canonical field equality: kind/source_key, attachment_id, page,
body bytes, recomputed folded bytes, serialized anchor bytes, timestamp.
This is the canonical row fingerprint as exact tuple comparison, not a
hash-only assumption. Borrow long SQLite body/folded strings during compare.
Bound row count and simply full-fallback if no retained document or anything
uncertain. Compare exact facet set similarly.

Once planned, remove only changed/deleted rowids from FTS/trigram/search_docs;
check deletion row counts. Update guarded unit_projection and items row;
rewrite facets only if changed; insert current changed/new docs using the
existing bounded FTS writer. Retained rows are untouched, including their
stable rowids. SQL failure during apply rolls back entire projection
transaction, leaving already-durable source and dirty intent for the existing
full recovery route. Existing mode probes, sort order, BM25 corpus (same
document bodies), snippets, offsets, facets, scope and cursor logic unchanged.

SQLite FTS contentless virtual tables do not expose original body bytes;
membership+clean generation+actual canonical document equality is the same
ordinary derived-projection trust assumption used by warm reads, not proof
against a direct unauthorized edit of FTS token postings that preserves
rowid. Structural integrity checks and explicit full rebuild remain;
missing membership or row/authority mismatch disqualifies reuse. Do not
claim detection of every adversarially edited derived database or make this
default until measured. Full rebuild never uses reuse. Existing FTS integrity
and missing/excess row checks remain intact.

## Negative certificate

Retained folded strings already covered by prior ready generation; they
generate neither INSERT trigger nor observer. Changed/new rows still
observe each actual insert exactly; changed/removed rows' actual prior
folded text is captured in the same transaction, bounded, so prior equal
prefix/suffix grams can be omitted as before. Coverage mismatch, dirty,
pending, corruption and missing blocks retain prior full-scan/fallback
semantics. No bits cleared, no persistent cache or new file.

Separately, incremental certificate publication now uses one prepared
SQLite lookup across touched blocks and borrowed BLOBs. Exact block length
and domain SHA verification unchanged. A sparse delta whose actual
positions are already present skips cloned 8KiB block, cloned digest and
sort/dedup. Any novel bits are merged exactly and stored with new SHA; dense
path remains exact. Cursor dropped before UPDATE, all inside existing
transaction. No persisted schema/format migration. Read proof path unchanged.

## Validation and equivalent native workload

* Actual native tests use a valid authored multi-page text PDF (PDF xref and
  stream objects), actual attached file, the exact authored text via Core
  PageText API, large Unicode notes, annotation anchors and a later sentinel
  item. Retained rowids must remain exact across title edit; note update/
  removal, tags and anchor update; full query DTO equality vs subsequent
  forced full rebuild, explicit index/source verify and original PDF byte
  equality. Missing FTS membership must force full repair; same-revision
  derived text edit must not reuse. Existing negative differential, sparse
  exact bitset, pending/crash/migration tests and enabled relational
  integration continue to run.
* `external measurement harness`: independent libraries imported
  from same seed .lit archives (same original IDs, identical PDF/source,
  same notes and annotation stable IDs), exact authored text loaded through
  native PageText API. Balanced OFF/OFF, ON/ON, OFF/ON, ON/OFF pairs for
  reuse/negative. Actual durable title/tag/note/annotation edits at each
  mode, exact source verification and cross-mode ordered result DTOs plus
  forced full rebuild oracle, actual retained row IDs and diagnostics. Also
  actual LibraryReader open/list/search viewport and source-hit/no-hit
  requests (Core API workload, not GPUI rendering or PDFium extraction
  timing). Raw per-operation p50/p95 and proof/retained row counts, disk and
  verify times. Use real local filesystem for durable timings and label
  contended runs; compare same release build/hardware if possible. Large
  PDF edits are distinct from whole application/HTTP and Zotero official
  comparisons. No blanket 10× claim.
