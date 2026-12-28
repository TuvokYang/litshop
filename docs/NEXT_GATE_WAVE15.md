# Wave15 next implementation and acceptance

Continue the requested independent Rust + GPUI literature manager, not
just a demo. All 14 V1 acceptance gates remain open. The user requires
source-only independent recovery, fewer per-unit index/metadata files,
64 MiB default flexible WebDAV pieces, immutable original PDFs, separate
notes/annotations/rendered versions, TypeScript plugin compatibility,
built-in app OAuth MCP and ACP/citation integrations. No Zotero login or
code/database reuse; read-only migration only.

## A / native authority and index performance
1. Fix ordinary deleted-unit mutation guards BEFORE writing files or
   versions. See TOMBSTONE_MUTATION_INVARIANT_PLAN.md: explicit reviewed
   revision restore and semantic tombstone merge remain permitted; rejected
   ordinary writes leave native inventory, manifest, search and history
   byte-exact unchanged. Do not blanket-block the private commit primitive.
2. Preserve independently verified HTML/EPUB/subtitle derived rows across
   unchanged native revisions, not just plaintext and PDF. Validate
   original source, parser version, exact semantic records/ranges and
   FTS closure using bounded work; reject stale cursor and changed source.
3. Profile PDF page receipt projection and repeated source/runtime hashes
   with actual medium/large synthetic document after Wave14. Preserve
   page cache/primary dirty reconciliation and authoritative corrections;
   do not skip source/runtime integrity for speed. Target equivalent
   durable end-to-end work, not one micro-operation or an unverified cache.
   64 MiB total per-PDF derived text is current conservative limit; expose
   limits honestly and design bounded extension if needed.

## B / remote live archive compatibility
Follow REMOTE_ANCESTRY_WAVE14.md. Wave14 exact real WebDAV stage is copy-only.
Old 8 encrypted roots/pages -> one pack + one authenticated index, but
physical file count increases before a future safe reclaim. Never claim
hypothetical quarantine reduction as production. Versioned gate5/root4
must authenticate old staged indexes, preserve exact old AAD/header
digests, current/history/Catalog pins and verify all dependent objects.
Old executable (Wave13 actual optimized baseline) must fail closed at all
supported stale write entrances, not only discovery. Normal sync,
compaction and independent recovery must support the new gated format,
including process kill/lost ACK/missing/corrupt index/provider limits.
Plan first, only synthetic isolated provider for fault/test. No real
user remote operation, no automatic deletion. Distinct exact backup/
conditional reclaim after genuine live gate and independent proof, not
part of initial publication unless every guard is established.

## C / reader
Actual mixed native/scan/structural blank/unknown white raster Wave14
source-only recovery + 162 CLI calls passed. Work with A to measure
equivalent source/page anchors, verified original and correction
preservation at very large page counts, actual PDFium + Tesseract
through cancellation. Improve reader responsiveness and bounded memory
without caching untrusted stale runtime/source. Continue actual PDF
external-readonly/Save As and annotation interoperability. EPUB/html
and media remain independent authoritative sources; never fabricate OCR
or audio transcription.

## D / GPUI desktop and Windows
Actual Linux GPUI native workflow verification, keep source trust
explicit and local. Current Wave14 CLI/GUI new features require current
Windows union cross-link; Wave13 dual PE was real link only, not
physical Windows/MSVC. Build/packaging with trusted runtime dependencies,
license inventory, and correct Windows native controls. Clean Windows
compile/run and actual app/Word/browser workflow remains a release gate,
not proved by Linux or headless mock. Test actual desktop scrolling,
large library navigation, per-unit review/conflict/reset and source
continuations. No implicit destructive actions.

## E / capture, migration, citations
Actual all five provider parsers offline and public PubMed response
successfully imported. Actual live registry verified TLS failed all
five in this environment; no unsafe bypass. Determine why normal OS
trust succeeds while current reqwest TLS roots refuse. Consider
explicit vetted normal OS CA trust (including Windows installed trust)
and preserve fixed HTTPS/host/identity safeguards; retest known public
IDs, no user data sent. Continue genuine schema migration and citation
parity including actual Office/LibreOffice/browser integration where
authorized. No static format/double presented as actual app.

## F / TS/XPI and ACP, MCP
Current native 25 host tests, ACP 15 tests; actual privileged third-party
Zotero plugin compatibility remains incomplete. Implement defensible
capability-scoped native bridge and isolate third-party execution, with
actual platform sandbox evidence before executing untrusted plugin.
No insecure broad permissions, no forced downgrade. Incremental actual
compatibility suite: plugin preference/item/collection/note/HTTP
permissions, cancellation and exact optimistic parent authority;
external agent receives only explicitly chosen excerpt, no native
unit/attachment/file paths. Continue genuine UI OAuth authorize/revoke
and app-local permission/audit.

## Root integration and performance
Keep exact Windows and native source evidence and archive checkpoints.
Build final frozen optimized native candidate; compare matched quiet
work against exact Wave13 optimized baseline (same fixtures/result
digests, history, source identity, durable audit). Previously particular
16 MiB complete-index edit median11.6× against preceding own build,
P95 2.45×, no general product or Zotero 10×. Only actual official Zotero
authorized native app comparison; no DB raw substitute or weakened
security. Record failures and exclusions. All 14 gates stay in progress
until each actual acceptance passes; users receive meaningful verified
updates, not line count as capability claim.
