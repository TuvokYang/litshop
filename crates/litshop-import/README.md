# Zotero initialization importer

This crate reads a Zotero data directory or `zotero.sqlite` file as an initialization source only. It neither links nor reuses Zotero application code, creates a Zotero-compatible database, contacts Zotero cloud services, nor writes to the source. The input schema is treated as a data interchange boundary.

The importer copies the source SQLite file and any WAL into a scratch directory, verifies SHA-256 equality before/after the copy, and opens the scratch copy read-only. A concurrently changing source or rollback journal is rejected; closing Zotero before importing is recommended. Attachments are rehashed and each complete native unit is verified before it is atomically installed. Deleted source items are not imported. An interrupted run can resume by rerunning from the same canonical source database path: previously migrated `(source namespace, library, item key)` records are skipped.

Carryover includes ordinary/standalone bibliographic items, creators and roles, bibliographic fields, tags, native hierarchical collection definitions and memberships (including empty folders), child/standalone notes, managed attachments, HTML snapshot resources, and annotation coordinates/text/comments. Native metadata retains selected source keys, parent relationships and diagnostics. Unresolved linked files, absent files and annotations with absent attachments are explicitly reported; the raw annotation is retained in migration metadata when its attachment is missing. Source-specific account-linked Zotero relation URIs are reduced to item keys for local unresolved references. Imported note HTML is retained exactly as inert source evidence and common markup has a safe typed projection (see V7). Zotero item links retain a native target side-map rather than activating an external Zotero account. Source HTML and external URIs are never automatically fetched or executed.

Limitations: external linked attachments are not automatically followed; use the explicit V2 linked-base/root authorization described below. The exact database path is part of the source namespace; a relocated source may be considered a new import. This is not a bidirectional synchronizer or an exhaustive converter for all historical/source versions, arbitrary extensions, stored searches, feed/group collaboration, custom field schemas, or Zotero-specific rich note semantics. Unknown/orphaned source records are reported rather than guessed. The migrated native unit retains metadata but cannot manufacture missing original bytes.

Public entry point:

```rust
let report = litshop_import::import_zotero(&mut library, std::path::Path::new("Zotero"))?;
```

Verified on Linux with `cargo test -p litshop-import` (three synthetic fixture tests). Windows compilation should use the workspace's standard MSVC Rust toolchain; no Windows runtime validation is claimed by these tests.

V1 relation recovery additionally resolves recognizable old item/child/annotation keys to native unit/target IDs after all source units have been staged. Unique targets are resolved; ambiguous cross-library key collisions, deleted/missing targets and metadata-only attachments are explicitly marked, not guessed. Embedded `zotero://` note links remain original inert content and have a native target side-map in `zotero_metadata.note_reference_links`. Child creator/collection/relation metadata and optional original read timestamp/charset are preserved. The report includes resolved/unresolved link counts, skipped deleted-source records, and unsupported source saved-search/feed-subscription counts, so the user can see the migration boundary without requiring an official account link.

## V2 linked-file authorization and identifier compatibility

When explicitly authorized, the importer can resolve Zotero `attachments:` paths against a user-selected linked base and absolute linked paths inside approved canonical root directories. All other external paths remain unresolved and diagnosed. Example:

```powershell
litshop --library C:\ResearchLibrary import-zotero C:\Users\me\Zotero --linked-base D:\Papers --allow-linked-root E:\Archives
```

Choose these options on the initial conversion: idempotent re-import of already migrated units does not silently replace their content to repair missing attachments. Attach an approved missing file manually if its unit already exists. Empty/missing combined schema lookup tables fall back to source base table names; unknown numeric field IDs are preserved. DOI, ISBN, PMID and arXiv normalization keeps original source values and validation diagnostics. Linux fixture tests now include three passing tests, including approved linked file import and denied out-of-root paths.

## V5 genuine historical schema test

Read-only conversion now also understands the actual Zotero 4 schema: null local library identity, older sourceItemID child relationships, mimeType attachments, creatorData split table, and legacy tag/see-also forms. Legacy highlight/annotation tables are diagnosed rather than guessed. The official published historical SQLite fixture passed migration with exact literal creator and exact original child note retained in migration metadata (V7 additionally creates a structured native note), no source byte changes, verified native unit, and reimport idempotence. See [genuine fixture provenance and reproducible test](GENUINE_FIXTURES.md); no upstream binary fixture is bundled.

## V6 actual modern Zotero 11 schema

The official Zotero 11 application was used to construct a separate 1,000-reference synthetic benchmark SQLite database, with no user data. The prior migration implementation imported all 1,000 records without diagnostics, preserved the complete title/creator/date/DOI projections, left source SHA-256 unchanged, and idempotently skipped all 1,000 on reimport. V6 optimizes the metadata-only path to the Core's single initial metadata commit instead of a separate temporary database for every record; rich attachments/notes/annotations still use verified staged publication. A genuine modern database regression is available with `LIT_ZOTERO11_FIXTURE_DB=/path/to/zotero.sqlite cargo test -p litshop-import --test genuine_zotero11 -- --ignored --nocapture` (the expected fixture is the official benchmark's 1,000 synthetic references). No application-generated database is bundled with the importer.

Actual V6 native CLI measurement on that exact SHA-256-pinned official Zotero 11 synthetic database: **1,000 references in 12.068 s**, compared with **35.478 s** on the previous Wave 5 CLI/version (2.94× for the combined migration/storage implementation changes, not 10× or a Zotero-equivalent core benchmark). Reimport skipped all 1,000 in 3.676 s versus 7.206 s previously. The actual native bibliography export matched all 1,000 source titles, structured creators, DOI and date years. Every physical unit contained the V2 `unit.meta` / `unit.head` pair, no revision-directory metadata; ten representative native integrity verifies passed. The genuine Zotero 4 fixture also passed V2 packed migration, native verification, and idempotence. All source hashes remained unchanged. The modern database fixture hash was `b1d9d23c4064810cc18029b87a3aa9417b375db657cd40ab73cf6782c3768f4d`; the measured native V2 executable SHA-256 was `b448faa57aba38d662636503a7088ed61e6681189b0a3f0b57dbe2d680592dfa`.

The final shared Rust crate test suite also passed the explicit genuine Zotero 11 fixture: all 1,000 native units underwent individual native integrity verification, and exact title/creator/date/DOI/source-hash/idempotence assertions passed. This run under concurrent test/build load took 24.948 s for migration (37.60 s including full verification and reimport); it is retained alongside the faster actual CLI run rather than selecting only the best time. Final import/capture/citation suite: 30 tests passed, including the actual modern database, genuine historical database and official export data fixtures.


## V7 native collection, note, PDF anchor and modern-schema fidelity

Historical V7 measurements below use the V7 source/fixture. The current V8 generator and rich regression extend that fixture with scoped group references and native citations; use the V8 section for current reproduction.

- The immutable source snapshot's version-dependent metadata schema is inspected once and SQLite statements are cached, rather than running the same schema queries and preparing statements for each item. Native metadata-only initial commits remain durable, and unnecessary second manifest reads for records without relations are avoided. Source DB/WAL/attachment hashes, staging verification and final index rebuild remain unchanged.
- Zotero collection definitions, including empty collections, become independent native stable UUIDs. IDs are scoped to the canonical-source namespace and source library/key; a single conditional organization publication imports the tree. Equal names in an unrelated destination are not automatically merged; colliding native names are disambiguated and diagnosed. Retry does not restore a user-deleted collection or undo a rename/move. Exact historical source paths/keys remain in migration evidence and the unit includes native path hints for independent .lit recovery. Invalid/malformed/excessively deep source branches fall back to legacy membership paths; saved searches still require manual migration.
- Common Zotero note HTML is parsed inertly into native heading, paragraph, bold/italic/code, basic list, quote, table, divider and safe explicit HTTP(S) link blocks. No JavaScript, remote image/CSS, arbitrary local path or account link is fetched/executed. Exact original source markup and SHA-256 remain in the corresponding migration child metadata, independently of the editable Markdown/typed projection. The raw source may itself contain historical IDs or private note content authored by the user: inspect it before sharing a complete .lit. Unsupported/combined formatting, complex tables, unsupported media and markup are flattened or represented as placeholders with projection warnings; over-budget/invalid notes retain the original literal note with a diagnostic. Native target mappings of Zotero links are preserved in metadata but are not automatically clickable typed citations. Only a successfully copied/hash-verified local image attachment whose parent is that exact source note and whose data-attachment-key is explicitly referenced can become a native note image resource. Standalone embedded image paragraphs are represented in the typed note; unsupported inline placement is a placeholder. The source image remains available as a unit attachment, with identical bytes in the note resource.
- Zotero rectangular PDF anchor geometry is transformed from the exact verified staged original PDF's bottom-left point coordinates into native normalized visible-page top-left coordinates via PDFium. Source position, source page label/sort index/annotation metadata, text, comment, color, and original bytes remain intact. This is optional runtime conversion: use the same trusted PDFium discovery as the rest of the application (LIT_PDFIUM_PATH, executable-adjacent runtime, or supported system loader); no runtime, invalid/out-of-page or unsupported ink/path geometry is reported in unresolved_annotation_geometry and raw source geometry is retained without drawing a guessed annotation. An annotation with a missing source attachment is retained as unresolved metadata. The PDFium engine's separate real rendering fixture verifies all four intrinsic page rotations and nonzero crop/media boxes against independently rasterized color geometry. Managed directory aliases that resolve outside the expected storage directory are not treated as native managed snapshots. URL-only attachment link mode is intentional metadata (no file to migrate), not a failure.
- Native tests verify exact metadata, PDF/HTML/CSS/local image SHA-256, actual PDFium normalized coordinates, source files unchanged, native unit integrity, typed note document/Markdown and local embedded resource, native organization collision and retry preservation, relation resolution/diagnostics, and independent .lit export, import, and index reconstruction.

The rich fixture uses the genuine **official application-created Zotero 11 database schema** from the exact pinned 1,000-record synthetic benchmark. Two existing app-authored synthetic reference rows remain; child attachments, notes, tags, collections, relation/annotation and deletion rows are **independently SQL-authored test data**, not official UI-authored rich records. The fixture generator only accepts the pinned synthetic database SHA and constructs a new temporary copy; it verifies SQLite integrity and foreign keys, and creates a valid one-page original PDF, HTML/CSS and one-pixel PNG using independent own code. The original database is not edited. Reproduce:

    python3 crates/litshop-import/tests/make_zotero11_rich_fixture.py /path/to/official-synthetic/zotero.sqlite /tmp/lit-rich-fixture
    LIT_ZOTERO11_RICH_FIXTURE=/tmp/lit-rich-fixture LIT_PDFIUM_PATH=/path/to/trusted/libpdfium.so cargo test -p litshop-import --test genuine_zotero11_rich -- --ignored --nocapture

Actual Linux V7 run: **7 importer tests passed** (4 unit tests, modern original 1,000-reference fixture, modern rich fixture, genuine historical v4 fixture). The rich fixture migrated 3 native units, 3 native collections including an empty folder, 3 exact attachments, 2 structured notes including an exact local image resource, 2 native normalized PDF annotations and 1 missing anchor retained, 3 resolved / 1 unresolved references, in 1.284 s. Original input hashes, retries after user collection edits, and independent .lit recovery passed. The verified genuine 1,000-unit migration took 23.277 s under concurrent build/test workload (41.50 s including individual integrity verifies and retry), versus the previous 24.948 s concurrent workload run, **not a matched benchmark or a 10× claim**. Older exact native CLI timing remains reported above. Native Linux library tests are actual runtime executions; Windows/official UI rich-record creation and all historical rich formats remain unverified.

## V8 scoped relations, actual native note references and 10,000-record scale

The importer now distinguishes source personal and group library scopes before resolving an item key. Recognized Zotero user/group URI paths are matched using the **local SQLite snapshot only**; account identifiers and group IDs are transient and are not exported in the native relation map. An unknown or different account/group, ambiguous source identity, wrong annotation attachment or inconsistent annotation page is unresolved, not guessed. Legacy imports that already discarded URI scope can only resolve within their own source library. Explicit legacy itemSeeAlso rows retain their local database scope. Cross-library parent corruption is diagnosed rather than merging a child into a different library.

Common actual note links (Zotero select/open-pdf hrefs and a single unambiguous data-citation URI) are initially inert labels with exact typed block/run positions. After native unit IDs exist, the migration replaces only those exact untouched positions with native SourceLink citations. A PDF annotation link is bound to its actual original native attachment/version, annotation ID, page and verified normalized PDF geometry if available. A source note target without a native inline address stays metadata-only rather than linking to the wrong item. Multiple/ambiguous citation URIs and unsupported markup remain inert text with source reference metadata. No external Zotero URI is opened. The raw source HTML remains exact in migration evidence and can contain historical IDs authored in that source; the normalized relation map does not expose them.

The importer compares the immutable note document SHA with the last importer projection before any such update. If a user has edited a note, or a migration was interrupted after the document commit but before updating its metadata digest, it leaves the document alone and records the projection status. A retry preserves user edits; declarative source relations and unresolved evidence remain independently recoverable. Annotation relation metadata has its own resolved side-map. Metadata-only imports with no old or new relation-bearing items in the selected source namespace skip the otherwise unnecessary second native manifest inventory, but retain every normal durable native commit, source hash check and final complete index rebuild.

The modern rich schema regression now includes independently SQL-authored personal/group records with the same source key; an out-of-scope group and account; an annotation URI with the correct attachment and another with the wrong attachment; a safe single data-citation span; and a later user's explicit native note edit. It creates actual native three typed references (personal item, distinct same-key group item, exact PDF annotation). The genuine-schema sources are test data, not an official application-authored rich collection.

Actual native Linux CLI, initial Wave 8 executable SHA-256 2310b881e6647d9d08c4515301e6a8878a57a3a3a93ed110ebece2e4881adf08: rich source imported in 0.530 s (4 units, 3 collections, 3 exact attachments, 2 typed notes, 2 normalized PDF annotations, 7 resolved / 5 correctly unresolved scoped references). Actual static HTML note projection with local image, native note document/typed citations, native organization, all unit verifies, .lit export/recovery/index rebuild, retry and source SHA passed. Run the source fixture generator and actual CLI smoke:

    python3 crates/litshop-import/tests/make_zotero11_rich_fixture.py /path/to/pinned/zotero.sqlite /tmp/lit-rich-wave8
    python3 crates/litshop-import/tests/test_native_rich_cli.py /path/to/litshop /tmp/lit-rich-wave8 /path/to/trusted/libpdfium.so

The prior actual 1,000-reference official app-authored synthetic archive can now be expanded reproducibly into a 10,000-reference database in the **genuine Zotero 11 schema**, without running upstream code or copying user data. The first 1,000 official app-authored records remain byte-equivalent in SQL fields; the added 9,000 are independently SQL-authored synthetic rows. The generator validates the exact pinned original archive/database SHA, exact titles/creators/date/journal and query sets for every row, SQLite integrity and foreign keys, and original archive unchanged. It emits the same four-entry data-only fixture format for the isolated official local API benchmark.

    LIT_ZOTERO11_SCALE_FIXTURE_DB=/tmp/lit-scale-10000/zotero.sqlite cargo test -p litshop-import --test genuine_zotero11 derived_zotero11_10000_migration -- --ignored --nocapture

Exact derived fixture SHA-256: database 1f900fe0140d9ae8652cafe1155f013c76bc8bc8a0e632c980c77dbc43abb0ca; archive cae01765e9f74c9ce8e37d12629cb6ea1178f3e301df62bc8ee8ecdd3edaf32f; canonical sorted all-title digest 8b6b45bcd3743ca461e5a4f8431e66a22a6f58f618f06fa4bb2f1147dabac9d9. Expected three query sets: 11 sparse / 19 group / 0 missing. Actual official Zotero 11 local API separately verified all 10,000 title digests and all three exact hit sets in a fresh isolated synthetic profile (actual validation evidence under （external validation archive）; the creation manifest correctly records that official API validation had not yet occurred at creation). This is a data/compatibility check, not official import time for the 9,000 SQL-authored rows, not a matched import comparison, and not itself a speedup claim. Never restore the synthetic fixture into a user library.

Actual native Linux CLI direct 10,000-item migration (concurrent build/benchmark workload): 165.649 s, all 10,000 imported with zero diagnostics. The native CLI export verified **every** title, structured author, projected year and journal against the source schema (26.352 s), all 10,000 physical unit.meta/unit.head pairs existed, seven deterministic individual native integrity verifies passed, and repeat import skipped all 10,000 in 34.642 s. Source database SHA unchanged. Initial migration executable SHA 2310b881e6647d9d08c4515301e6a8878a57a3a3a93ed110ebece2e4881adf08; root relinked during the long migration, so post-import export/verify/retry used actual SHA 35a8e1f5d7f2efe8718fd582f7784ed99d789a8851ebe36fbe2e5c0d0b847aed. The reproducible script now takes an immutable executable copy per complete run. This run is **not matched to official import timing** and makes no 10x import claim. Actual final debug SHA35a8... also reran the rich migration and date-range/literal CSL JSON smoke successfully (1.071 s rich migration under concurrent workload). See raw evidence under （external validation archive）

Final combined Rust suite passed 36/36 (importer 9, capture 19, citation 8), including genuine historical and original modern 1,000-reference databases, the genuine schema rich regression, genuine data-format fixtures, and actual native typed note edit/retry protection. The fixed rich regression compares typed document semantics and exact immutable note SHA (generic JSON floating-point parsing can differ by a last f64 digit for identical typed f32 geometry). Rich migration 0.893 s in the final combined run. Original official 1,000-reference fixture was individually verified in two actual runs: migration 14.516 s direct artifact and 25.493 s final combined under concurrent loads; all metadata, source hash and repeat checks pass. Both retained as unmatched measurements. See （external validation archive） and import-capture-citation-final-summary.json. The separately tested actual 10,000 direct CLI run did not execute the duplicate ignored 10,000 full individual integrity test.


## V9 combined native rich-note marks

Common Zotero note HTML now carries orthogonal native bold, italic, underline
and strikethrough marks simultaneously, including safe external links and
resolved native item/PDF annotation citations. Explicit common inline CSS
font-weight, font-style and text-decoration values are projected without
interpreting full CSS layouts/class selectors, scripts or URLs. Code runs
retain their text and compatible marks; a native linked reference has its own
semantic run type. Mixed styles inside a hyperlink can become adjacent marked
runs of the same reference. Unsupported CSS/layout or richer original markup
remains in the exact retained source HTML. Post-resolve projection preserves
marks when converting inert exact source run positions into native citations;
the prior immutable document SHA guard still prevents overwriting user edits.

Actual current Linux CLI SHA-256
1ddf85a2c11dd8cc21c69440bdc5d1b310dd80311a4c53f6093f95da75cd698c passed the
genuine modern schema rich fixture with 4 units, 3 collections, 3 attachments,
2 typed notes, 2 native PDF anchors, 7 resolved and 5 correctly unresolved
scoped references, including three actual typed citations: combined bold+
italic personal reference, underlined distinct same-key group reference and
exact PDF annotation. Exact original markup, local embedded image, PDF hashes,
wrong scope/attachment rejection, native static note HTML, independent .lit
recovery/index reconstruction and retry/source hashes passed (0.676 s).
Seven native importer unit tests passed including nested marks/links and
previous WAL/linked path/scope checks. Reproduce with the updated rich fixture
generator and test_native_rich_cli.py; the genuinely official app-created
database schema is reused as a data fixture, independently SQL-authored rich
records are not a claim of official UI-authored rich data.

### V12 linked local note images

A standalone approved embedded image inside an explicit Zotero item/attachment/
PDF annotation anchor now retains its actual local image resource, rather than
flattening to an alt-text placeholder. Provenance is added to the native
image's typed SourceLink only after the existing exact scoped resolver
identifies an attachment or annotation (with version, page/geometry when
known). Wrong attachment or account references stay inert, and image-only
external anchors are not activated. No inference from image pixels or
unknown data attributes, no external resource fetch. Exact original HTML
and resource hashes remain unchanged, and a user's changed note digest
prevents reimport from overwriting the later edit.

To reproduce the actual official-schema synthetic fixture extension:

    python crates/litshop-import/tests/make_zotero11_rich_fixture.py \
      /path/to/pinned/zotero.sqlite /path/to/new-fixture --linked-images
    LIT_ZOTERO11_RICH_FIXTURE=/path/to/new-fixture \
      LIT_PDFIUM_PATH=/path/to/trusted/libpdfium.so \
      cargo test -p litshop-import --test genuine_zotero11_rich -- --ignored --nocapture

The default fixture remains backward compatible. The optional linked-image
fixture uses independent SQL-authored child/group data in a copy of the
pinned official Zotero 11 synthetic library. The real native test verified
8 scoped resolved and 6 unresolved relation records, 4 typed note
references including the linked image, exact image bytes, wrong attachment
image kept inert, original hashes, later user edit, idempotence and
independent .lit recovery.

### V13 migration of bibliographic item types

The importer reads the source database's declared base field mappings once
(official combined/base schema tables, or a bounded set of known legacy
aliases if the mapping table is absent). Exact original field names and
values, creator roles and order remain in the native migration metadata.
Only an unambiguous populated alias is projected into a canonical field;
the selected physical field is recorded in `zotero_base_fields`, with the
source type and native publication role. Examples: legal case
`dateDecided`, patent `issueDate`, statute `dateEnacted`; report
`institution`, thesis `university`, dataset `repository` as publisher;
conference proceedings and dictionary/forum titles as publication container.
Native date/publication values are editable and clearing them does not
restore stale source values during CSL export.

To reproduce the independent schema-validated type fixture:

    python crates/litshop-import/tests/make_zotero11_type_fixture.py \
      /path/to/pinned/zotero.sqlite /path/to/new-types-fixture
    LIT_ZOTERO11_TYPES_FIXTURE=/path/to/new-types-fixture \
      cargo test -p litshop-import --test genuine_zotero11_types -- --ignored --nocapture
    python crates/litshop-import/tests/test_native_type_cli.py \
      /path/to/litshop /path/to/new-types-fixture

The fixture is independently SQL-authored against the genuine official
Zotero 11 schema, with field/creator-role validation against its tables,
foreign-key and integrity checks. No user data or copied Zotero code is
involved. It covers 16 item kinds across legal, technical, research,
media, artwork, and web records. Exact original values remain recoverable
in standalone .lit even where a portable citation format lacks a role
or date representation.

Actual V13 exact native CLI SHA-256
`f849534e4d8f88b1e7272b32492836ecb5e5144be350ced205ea2bd48756d394`
passed the 16-kind full fixture: exact original fields/roles, standardized
CSL JSON export and reimport (excluding newly assigned native IDs),
real native citation rendering for legal, patent, thesis, report and
conference fields, uncertain date controlled error, all 16 independent
.lit recovery metadata equal, idempotent and original database unchanged.
The final actual ignored test also reverified all 1,000 official
app-authored synthetic records' exact title/creator/date/canonical DOI
and individual unit integrity, source SHA unchanged and retry skipped all
1,000. Logs: （external validation archive） and
bibliographic-genuine1000-final.txt. The 13.590s contended 1,000 migration
time is not a matched Zotero import comparison.
