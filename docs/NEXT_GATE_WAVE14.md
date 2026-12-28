# Next implementation/acceptance gate after Wave13

User wants a complete independent Rust + GPUI literature workbench aligned
with Zotero, full source-only recovery and real speed improvements. A code
count, one fast median or a cross-linked PE is not complete V1 or universal
10x. Preserve per-literature .lit, no Zotero login/code reuse/shared DB,
immutable originals, independent annotations/notes/display versions,
native app OAuth MCP, separately authorized plugins, default64MiB WebDAV.

## Durable PDF page/OCR extraction

Wave13 actual plaintext and native HTML/EPUB/VTT/SRT continuation passes
independent remote/no-Catalog, SQLite loss and offline recovery. PDF native
recovery already extracts actual PDFium pages, overlays authoritative human
OCR correction, but a large PDF can require working through all page
extraction in one operation. Implement bounded durable page receipt tasks,
not just an indicator.

- Cursor: exact unit/revision, attachment/version/SHA/size, parser/source
  identity, independently established source page count, next page ordinal
  and task anti-replay ID. Reader/OCR identity/version/options declared.
  Native adapter supplies verified local page results to Core (avoid a
  litshop-core -> litshop-pdf cycle), exact current source and page receipts.
- Distinguish native text, actual OCR text, verified empty page (only when
  proven by renderer or explicit workflow), pending OCR/unknown visual
  content, unavailable runtime, damaged source. Blank extracted string
  alone does not prove blank page; no false complete dense coverage when
  scanned page needs OCR. Respect budget/cancellation, no new fabricated
  audio transcription.
- Consolidated page-text SQLite is derived. Publish task and new searchable
  receipts in one primary projection transaction or exact recoverable staged
  page-cache + dirty marker protocol. Do not assume atomic multi-DB WAL
  commit. Interruption between page cache and search projection must
  recover from exact valid receipts or replay. Never advance displayed
  searchable coverage before its rows commit, and don't discard prior
  verified page progress on restart.
- Human OCR correction is authoritative native revisioned record; never
  overwritten by machine extraction. Same exact unchanged PDF identity can
  retain completed receipt progress through metadata edits; change/removal
  or obsolete parser/runtime invalidates only its source. Explicit derived
  reset rebuilds from clean originals, never modifies original.
- Actual trusted PDFium/Tesseract multi-page searchable, scanned, empty,
  mixed and large sources; fault mid-batch, stale cursor and corrupted
  source, missing runtime, crash between cache/projection publication,
  no-Catalog pull and SQLite loss. Exact PDF and source/page query anchors.
  Desktop explicit continue/cancel/reopen/reset and real source click.

## Semantic across-native-revision retention

Exact unchanged plaintext new-revision rebind passed and yields 11.613x
median for specific matched 16MiB edit+complete-index workload, not P95
or whole product. Extend precise retention to semantic HTML whole blocks,
EPUB chapters and subtitle cues. Bind parser/schema and exact source
attachment ID/version/SHA/size, verify old source anchors and row closure,
rotate task ID and atomically rebind revision. Revalidate against source or
safe fallback; no false retained completeness for old split HTML or parser
change. Metadata/note/other attachment edit should not reset large unchanged
semantic source. Only changed/removed sources invalidated; explicit reset
still intentional. Test actual new native revision and exact prior/current
query/hash, old cursor rejection, source-only current revision recovery.
Current whole HTML canonical block cap is16MiB and larger individual
blocks are explicitly unsupported. If supporting them, use bounded
UTF-8 overlap and same-block literal/AND semantics with exact original
block-relative anchor, never reintroduce the previously observed split
phrase loss or incorrectly AND across separate HTML blocks. Preserve
complete exact validation and explicit pending budget.

## Authenticated historical ancestry packing

Wave13 proof verified all map/page/container and Catalog ancestry with and
without Catalog; cumulative format pins old roots/pages/targets, zero safely
reclaimable targets. User wants fewer physical remote objects; implement
next authenticated copy-only ancestry archive described in
docs/REMOTE_RETENTION_WAVE13.md. Per-unit authenticated immutable archive
contains exact old encrypted root/page bytes, bounded records, exact
kind/generation/hash lookup; explicit compatible migration/fence rather than
silently reinterpreting existing gate4/root3. Preserve complete old/current
history and Catalog pins independently, no inferred unknown objects.
Actual archive and old physical originals verified, synthetic temporary
quarantine and independent recovery of all committed revisions/media.
No automatic deletion. Only separately reviewed backup+verification+
conditional reclaim proof can remove exact redundant originals; no history,
unpublished/orphans or uniquely referenced target deleted. Actual physical
counts and bytes before/after including retained archives, not projected
savings represented as actual.

## Performance and product gates

- Exact current optimized baseline, matched quiet 16MiB edit and 10k title
  evidence. Specific median11.6x native, P95/positive/whole product not 10x.
  Profile exact authorized query+audit, durable authoring and full recovery.
  No speculative SQL tuning without meaningful matched results; preserve
  source and security. New semantic/PDF retention comparisons, native cold/
  warm startup/import. Official Zotero comparison only genuine authorized
  runtime, no direct DB substitute or security bypass.
- Current Windows GNU union CLI/GUI cross-link valuable, not real physical
  runtime/MSVC/installer. Pair exact source with pinned trusted runtime
  DLL/install scripts/licenses; clean Windows build and application native
  runtime only actual authorized device. Same for Word/Docs/installed
  browser toolbar; host doubles not actual app.
- Native16 official-schema kinds+1000 genuine app-authored source verified.
  Continue remaining type/creator relational migration and capture/translator
  compatibility with actual fixtures. Default Rust citation backend, explicit
  trusted local Pandoc optional, no executable chosen by untrusted data.
- Actual native OAuth consent/query/revoke and runtime root identity
  fail-closed. Continue owned TS/XPI/API compatibility + ACP lifecycle.
  Strict actual third-party execution isolation required, no unsafe bypass.
- Keep all V1 statuses in_progress until evidence fully satisfies acceptance;
  report exact source/binary/entry-point/failure boundaries each wave.

### Wave14 Core PDF receipts implemented (verification boundary)

The existing single local `indexes/page-text.sqlite` migrated additively
from v1 to v2, with source-bound task rows and bounded per-page receipt
rows (digest checked individually). No per-page file proliferation or
synchronized derived authority. Task token derives from fresh task UUID,
committed receipt sequence and current native unit revision. Source identity
includes unit/attachment/version/SHA/size, independently obtained page count
and declared reader/OCR identity and policy. Exact source hash is verified
on publication/advance. Native metadata/note revision keeps unchanged PDF
receipts and rebinds cursor token; changed/removed attachment-version tasks
are pruned. Native-only to OCR policy changes preserve compatible native
text/verified-empty receipts and invalidate stale OCR results; policy
identity is reviewed explicitly, not inferred from cached text.

Receipt states distinguish native text, actual OCR text, explicit native
verified-empty proof, pending OCR, and unavailable runtime. Legacy dense
page text alone cannot certify an empty page. Known exact page count
and every terminal receipt or nonempty authoritative page correction are
required for complete coverage. A reader failure with no independently known
page count leaves extraction pending, not a fabricated task. Actual visual
blank proof is a trusted reader-adapter operation, not re-inferred from an
empty Core receipt string. Human OCR corrections remain authoritative
immutable revision records, overlaid last, and survive typed task
re-extraction, reset, source-only restore and loss of all derived indexes.
Ordinary legacy machine page writes cannot silently replace an active typed
task.

Durable protocol: primary SQLite sets dirty intent first, then the separate
consolidated page-cache transaction commits the task/receipts and bumps the
unit cache generation; primary projection reads exact verified task receipts,
commits search rows, typed coverage/cursor and generation, then publishes
clean marker. This is **not** an atomic multi-DB transaction. A pre-cache
commit abort leaves prior receipts; a post-cache/pre-projection crash leaves
dirty intent, and reopen reconciles the actual new cache generation before
exposing new searchable progress. The PDF queue checks its cursor against
the committed primary coverage token. Native-path fault injection exercises
both transaction boundaries, stale token rejection, restart and correction.
A same-revision PDF cache write also retains verified unchanged plaintext
rows; semantic across-revision retention remains a separate gate.

Bounds: at most 1,000,000 declared pages; at most 64 pages per receipt
transaction, 16MiB newly supplied text, 16MiB/page, 64MiB aggregate text per PDF
in this implementation. Exceeding bounds refuses continuation explicitly
and retains committed earlier receipts; no unrestricted huge-document
completion claim. Pending rows may need explicit OCR retry; cursor first
visits unattempted pages and then unresolved ones (not monotonically
increasing across retry). Each step re-verifies source bytes and projects
the unit; optimizing incremental page-projection writes and aggregate
memory remains work. Runtime/model identity and actual PDFium/Tesseract
reader evidence are tested in reader/native adapter suites, not fabricated
by Core's storage fixture.

Raw actual native storage-protocol Cargo logs and exact source checksums:
`（external validation archive）`. The Core test fixture uses authored PDF and
simulated trusted reader receipts solely to exercise storage/fault protocol;
root/C native PDFium/Tesseract tests separately establish actual extraction,
blank-page evidence and OCR. No global performance multiplier or physical
Windows runtime claim follows from this test.

### Wave15 semantic native revision retention

Implemented exact unchanged-source rebind for HTML whole blocks, EPUB
chapters, VTT and SRT cues in the same primary projection transaction.
Old clean generation receipt and exact immutable old/current attachment
identity required; actual source SHA checked before and after bounded
parser replay of the committed semantic prefix. Compare each body,
lowercase folded bytes, full typed anchor, row identity/time and FTS
memberships against parser output; verify the exact prior next cursor or
actual complete terminal extent. Retain only proven rows/receipts,
rebind unit revision and rotate task token. Uncertain or changed source
alone falls back to extraction. Same-revision PDF cache projection writes
also preserve exact semantic rows without rotating native revision-bound
token. Explicit rebuild remains intentional.

Actual all-four-format native test passed partial rebind after metadata
and note edits with same row IDs and cursor position/new task token,
restart, complete retention after unrelated attachment removal,
deliberately damaged HTML disposable row repaired without discarding
the other sources' rows, exact query anchors and .lit independent restore.
Parser replay and full SHA verification have real cost; matched native
edit-plus-complete-index benchmark is separate, no extrapolated 10x claim.
Partial receipts without a provable next cursor or uncertain legacy/parser
scope fall back to source re-extraction, not silently retained completion.
