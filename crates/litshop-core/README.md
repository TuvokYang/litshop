# Independent native literature storage (litshop-core)

A library is a user-chosen directory containing one physical unit per literature item.
No Zotero schema, global object pool, or external login is needed. Separate library
roots can be opened independently. A .lit file is a native portable ZIP/ZIP64 archive,
not legacy Microsoft Reader .lit.

## Authority, revision and projection layout

    library/
      library.sqlite                   disposable SQLite projection
      index-projection.json            clean generation receipt
      .writer.lock
      staging/
      indexes/
        page-text.sqlite              derived version/hash-bound PDF page text
        verified-files.sqlite          derived local verified file identity accelerator
      units/<uuid>/
        unit.json
        attachments/<uuid>-v1.pdf
        attachments/<snapshot-uuid>-v1/index.html
        attachments/<snapshot-uuid>-v1/assets/
        notes/<uuid>*.md
        notes/<uuid>*.json             structured note documents
        notes/<uuid>-resources/...
        annotations/<uuid>.json        independent annotation data
        changes/<uuid>.pdf             external/derived version; original untouched
        revisions/<20-digit-revision>/manifest.json

Immutable finalized revision manifests and unit-local files are authoritative. The
exclusive Library writer lock prevents concurrent native mutations. Historical restore
publishes a new revision; logical deletion is a retained tombstone. External viewers
receive a separate read-only display copy. Internal native readers can verify an
attachment once and retain that immutable reference; lightweight attachment_path
checks containment, type and length without rehashing GB-sized originals each page.

### Crash-safe incremental index

Before publishing a native revision or page-text cache, SQLite commits a dirty=1 intent
with FULL synchronous durability. Source immutable files and revision publish first;
the SQLite projection and new generation commit together. A separate fsynced clean
marker records that generation and units-directory identity. A crash at any boundary
leaves dirty or mismatched generation and reopening reconciles source directories.
A subsequent mutation on an instance with unfinished intent also reconciles first.

Clean matching open within the 5-minute scrub interval does not scan units. A dirty,
missing or expired marker, changed top-level directory, or explicit refresh does
revision-aware stat reconciliation; unchanged units reuse their projection. Changed
units reproject and prior indexed manifest digests must still match. The
last_index_refresh and refresh_projection(force) APIs report scanned/reused/reindexed/
removed/pending counters and warnings. A corrupt/not-a-database SQLite index is preserved
under a unique backup name; newer unsupported schemas are rejected, not overwritten.
An old derived schema is migrated/rebuilt.

open_metadata_ready allows a first actionable metadata/facet projection on a virgin
library. index_status reports the persisted number of pending full-text units;
complete_index_step(limit 1..1000) indexes them in bounded durable batches. Restart
continues remaining units. An incomplete projection uses literal matching over available
records and cannot return unindexed note/PDF text; the UI should show that status.
Standard Library::open remains a complete, synchronous projection for CLI/tests.

**Trust boundary:** application-managed data is immutable. Manual editing inside an
existing unit between scrubs is unsupported; reading that unit checks revision,
filesystem identity and stored manifest digest. External additions/removals of entire
units trigger root directory checking; use refresh_projection(false) after external
maintenance. rebuild_index reprojects every unit; verify_unit hashes every retained
referenced file and cross-checks annotation/structured note records; verify_index checks
SQLite, FTS5 and source-row consistency. Filesystem identity receipts are performance
optimizations, not cryptographic attestations against a privileged local adversary who
rewrites timestamps and files. Explicit full verification remains available. Unix
file/directory fsync is used; Windows power-loss behavior still needs NTFS validation.

## Native search and editing

- search returns matching item summaries; search_advanced returns source kind, IDs,
  attachment/page anchors, literal UTF-8 offsets, annotation/timestamp anchors and
  snippets. FTS5 Unicode word matching is ranked with BM25; separate trigram matching
  accelerates CJK and partial tokens of 3+ code points. Parameterized literal matching
  handles shorter CJK/tokenizer misses. Query terms are escaped, not raw FTS operators.
- Native facets index tag, collection path and creator names independently; exact
  case-insensitive all-of filters and counts are supported. Collection subtree rename
  preview preserves descendant paths. Metadata patches clear optional fields, preview
  changes, guard revisions optimistically and batch per-unit commits with partial
  error reporting. Collections are self-contained path names; stable empty collection
  entities are not implemented here.
- Duplicate DOI/title groups are candidates only. Confirmed merge previews conflicts,
  copies and verifies source resources within target, remaps references, preserves
  source provenance and conflicting values, and then tombstones sources. All original
  source histories remain recoverable. Cross-unit batch operations are not one
  filesystem transaction; completed prefixes remain valid and errors are reported.
- Rich notes use revision-guarded independent JSON block documents, Markdown projections
  and owned image/resource files. Core validates document/block identities and resource
  closure. Typed rendering/editing semantics belong to the notes/reader module. Plain
  text notes remain compatible and plain updates cannot silently overwrite a rich
  note. Prior packages read unchanged; old readers may reject richer packages rather
  than silently discard new content.
- replace_page_text validates the immutable PDF hash, persists extracted page records
  (1-based) bound to attachment version and SHA, and enables SQLite rebuild from those
  records. This is derived local data, excluded from portable units. A recipient can
  extract its own text again. The core itself does not claim PDF rendering or OCR.

## Portable .lit and file-level sync

The .lit root unit.json contains magic LIT-LITERATURE-UNIT, format version 1 and a
canonical lowercase UUID. The archive includes every referenced file of all retained
revisions, actual SHA-256 and exact lengths. Text/JSON/HTML/XML etc. <=64 MiB are Deflate;
PDF/video/already compressed or larger files are Stored. Import limits: 200,000 entries,
128 GiB expanded size. Unknown/legacy ZIP formats, traversal, symlinks, duplicate/case-
colliding paths, unexpected files, invalid references and checksums are rejected.
Identity-bound import is idempotent for identical history, and byte-identical verified
prefixes may fast-forward; divergence is rejected.

- unit_inventory(id, true) hashes the unit and seeds verified per-file identity receipts;
  unit_inventory(id, false) checks manifest history, safe paths and lengths, returning
  declared hashes without rereading big originals. Transport must hash changed bytes
  while streaming and authenticate the complete remote inventory. False is not a
  substitute for explicit disaster recovery verification.
- export_unit_directory creates a fully verified physical copy; inspect_unit_directory
  and recover_unit_expected verify exact identity and history; useful for first download
  and disaster recovery.
- apply_unit_changes(id, sparse_directory, authenticated_remote_files) or identity-bound
  apply_sparse_unit(prior, remote, sparse) is normal incremental pull. Local committed
  inventory must prefix remote history exactly. New staged files are hashed and checked
  against complete manifest closure; existing immutable paths are never overwritten.
  Unchanged identity receipts reuse past SHA verification; changed/missing identity
  forces a rehash. New resources publish first, immutable revisions in ascending order,
  then projection. A crash after a finalized prefix can resume; divergent history,
  unexpected staged files and tampered media stop apply. Remote authenticity is the
  transport's responsibility.

## Tests and benchmark

Run cargo test -p litshop-core --locked. Reproducible synthetic fixtures and the benchmark
harness are provided in examples. Measured checkpoint/V1 comparison, raw files and
methodology appear in benchmarks. Real Zotero and native Windows performance are
not inferred.

## Full-library snapshot backup

export_library_snapshot writes a catalog plus verified independent unit directories
under a single staged snapshot directory; includes tombstones and complete retained
history, excludes live SQLite, derived indexes, device credentials and uncommitted
orphan resources. verify_library_snapshot checks exact catalog membership and each
unit's complete SHA-256 inventory. restore_snapshot_new validates and stages a complete
new library, rebuilds/validates its independent SQLite projection, then publishes only
to a previously absent destination. restore_snapshot_into prevalidates the complete
snapshot and reports per-unit unchanged/advanced/conflicting results; divergent and
local-only units are left untouched. Catalog integrity is verified against unit-content
digests; this local snapshot is not an encrypted/signed transport.

## Bounded list/viewport and note history

list_page(after, limit) and search_page(text, after, limit) return 1..1000 item
summaries and an optional next keyset cursor (stable title NOCASE plus unit ID).
The GUI can render only the first viewport instead of transmitting every record.
summary_count and list_facets are separate calls; the complete list API remains
available for export. Cursor ordering is over the current projection: refresh
after metadata changes that reorder records.

load_note_document_at and note_history read verified immutable historical note
documents; restore_note_revision restores just that note into a new unit revision,
with a new structured document revision above previous history and retained owned
resources. Plain/structured note history remains independently recoverable.

## Explicit native semantic merge and canonical convergence

Identity-bound divergence is never silently resolved by ordinary fast-forward.
`preview_unit_merge` compares a fully verified remote unit directory against
the local unit and discovers a matching ancestral manifest/history. It merges
independent metadata fields, tag/collection membership, stable note block IDs,
and annotation fields/IDs. Overlapping changes, note block ordering conflicts,
deletion versus edit, and incompatible attachment dependencies are explicit
conflict records. `merge_unit` requires a choice for every conflict and verifies
both immutable inventory digests and both head digests again. Stale previews,
unknown or missing choices, unrelated or ambiguous ancestry and damaged
resources fail closed. Creator ordering is conservative; plain notes with
overlapping text require a choice rather than attempting a textual diff.

The new canonical revision records a verified remote branch as a self-contained
nested .lit under merge-branches/. Its complete inventory and ancestry proofs
travel with that unit through export, WebDAV and full snapshots.
`verify_merge_provenance_inventory` can prove the exact remote tree hash, not
merely its head revision number. A remote device whose exact local pre-merge
inventory is archived in that canonical branch can subsequently adopt it using
`preview_adopt_merged_unit` and `apply_adopt_merged_unit`. Native adoption is a
durable, staged rename protocol with a local backup in recovery/adopted/. A
crash between renames resumes the canonical installation before the index
opens; if the staged incoming tree is damaged it restores the verified original.
No unconditional overwrite of a divergent unit is supported. Transport must
authenticate inventories independently. Current history retention intentionally
keeps nested archives and original adoption backups; no destructive automated
garbage collection is implemented.

## Portable OCR correction records

Machine extraction and OCR page cache remain derived local files.
`store_ocr_correction` stores a source-bound, revision-guarded human correction
as an immutable, hashed authoritative JSON sidecar. The record binds attachment
ID, attachment version, original PDF SHA-256, page, machine-text SHA-256 and
corrected text. The current manifest references it and the PDF page projection
overlays it, including after a complete SQLite/index rebuild. Re-OCR cannot
silently erase it. Explicit reset removes the active reference in a new revision;
prior history remains recoverable. Corrections travel in .lit, sync and snapshots;
concurrent OCR correction edits or reset-versus-edit are semantic merge conflicts
when not independently applicable. Original PDF bytes are never modified.
Legacy derived-only OCR markers from experimental older builds are not
automatically promoted into portable authoritative corrections.

## Cold projection profiling

`IndexRefresh.profile` exposes scan, preparation worker CPU/wall work, single
SQLite writer and commit measured durations. Default preparation is serial,
to avoid observed regression from four workers on the synthetic 10k fixture.
Optional `LIT_INDEX_PREPARATION_WORKERS=2` (1..4) enables bounded concurrent
read-only preparation for experiments; all index mutations are still serialized.
See （external validation archive） and external measurement harness for actual
same-fixture measurements. Initial full index cold build remains a performance
gap, not a claimed universal 10x improvement.

## Stable library-level organization

Organization is stored separately from disposable SQLite, in immutable
`organization/revisions/<20-digit revision>/state.json` snapshots. Each state
contains its content digest and previous record digest; finalized revisions
must be contiguous and validate the complete parent DAG. Publishing uses a
durable staged directory rename. Interrupted unpublished staging directories
are ignored; corrupt finalized history is reported rather than reset. The
default legacy library has virtual revision zero and empty definitions.

`Library::organization` returns the current local monotonic revision,
collection UUID definitions (name, optional parent UUID, tombstone), and saved
search UUID definitions (name, structured SearchQuery, tombstone). Mutations
require the expected revision; renames and moves never rewrite unit membership.
Sibling active names are Unicode-lowercase unique; cycles, missing parents and
active children under deleted parents fail closed; nesting is capped at 128 levels. Delete only tombstones a
single definition (move/delete active children first); all member literature
units remain intact. Restoring a definition or an older organization revision
is explicit and creates a new revision. Empty folders are first-class.

Each unit still independently stores its collection membership:
`collection_membership_key` gives the reserved `lit-collection:<UUID>` key in
the unit's existing metadata.collections vector. Legacy path names are
preserved verbatim, not automatically converted. Membership writes validate
the unit revision and active collection, except removing an orphan/tombstoned
membership is allowed. A standalone .lit carries its member UUID markers
and a historical last-known display path in Metadata.extra under the owned
key lit.collection.path/<UUID>, but does not depend on or carry the separate
library-wide organization journal. Current definitions take precedence; the
hint is portable and explicitly historical. Removing a membership removes its
hint. Definitions come from full-library backup or synchronization.
Saved searches use the existing bounded structured query engine, without
executable SQL or stored commands.

For authenticated synchronization, OrganizationSnapshot excludes local
revision counters and hashes canonical UUID-sorted content.
`apply_organization_snapshot` checks exact expected local content and validates
the entire incoming state before appending; it is an explicit conditional
replacement, not silent last-writer-wins. The sync coordinator is responsible
for conflict decisions. Prior local state remains in the journal even when a
chosen remote snapshot omits a definition.

Full-library backup format version 2 includes the complete organization
journal in the catalog's exact verified inventory. Version 1 snapshots
remain readable (empty organization). Restore to a new root copies the
verified journal; restore into an existing root only fast-forwards an exact
file inventory prefix and reports divergent organization independently of
unit restore outcomes. Device credentials and SQLite remain excluded from
backup. Corrupt finalized organization history is never automatically reset: restore
a verified full snapshot to a new root, or explicitly recover the damaged
source outside this API. Restore into an existing corrupt journal reports a
conflict; no lossy repair is attempted.

Organization display reads verify the journal in streaming order; complete
historical snapshots are materialized only by the explicit history API.
There is no automatic compaction or destructive history pruning yet.
Synchronization of current organization content does not itself transfer all
other devices' local revision histories; use the full-library snapshot for
complete journal backup. Indexed collection_members_page supports keyset
viewport paging without materializing every member.

### Semantic organization reconciliation

`preview_organization_merge` takes a verified common ancestor (if available)
and the canonical local/remote organization snapshots. Stable UUIDs, not names
or device revision counters, identify each collection or saved search.
Independent additions and independent fields merge without overwriting unrelated
definitions (e.g. moving a collection on one device and renaming it on another,
or renaming a saved search while editing its query elsewhere). Competing edits
are explicit local/remote/base decisions; a search query is kept as a whole
semantic expression. Tombstone/restore versus another edit, physical absence
of a previously known definition, concurrent creation at the same ID, and
definition-kind reuse require whole-definition decisions. Without a verified
base, every differing definition (including absent/present) needs explicit
approval; identical definitions need no choice.

The deterministic plan ID binds the three content digests. A preview exposes
every unresolved conflict and, only when fully resolved and valid, the candidate
snapshot. The algorithm also checks the resulting parent graph, case-insensitive
sibling/search names, parent tombstones, nesting bound and definition count.
Independently valid edits can produce an invalid merged graph: these are explicit
whole-definition structural choices, not an arbitrary automatic rename or
silent deletion. `preview_organization_merge_with_choices` recomputes the
same plan after selections, exposing newly implicated definitions if needed.
An explicit structural choice supersedes earlier scalar choices on that exact
definition. Choosing a verified side where an ID is physically absent removes
that definition from the active snapshot only; its proven source state remains
in the retained audit. Invalid choice combinations cannot produce a candidate.
`resolve_organization_merge` replays the supplied preview and decisions from
the verified inputs and rejects stale/tampered previews, unknown or no-longer-
applicable choices and incomplete graph resolution.

`Library::apply_organization_merge` checks the expected local revision and
snapshot, recomputes the target, and appends one immutable organization revision
with an audit of the exact canonical remote and ancestor snapshots, content
digests, plan and selected choices. It never temporarily installs the remote
state. Even a merge that chooses the current local content records remote
evidence. An exact retry of the latest audited merge is idempotent; coincidental
target equality without matching evidence is not enough to bypass local stale-
state checking. The journal verifies each audit against its actual previous
local state and target, and full snapshot backup/restore retains it.
The explicit `organization_merge_history` API retrieves these audit records.
Older records without the optional field retain their original canonical
hashes; an older reader that does not understand the new audit field should
reject the newer record rather than silently discard evidence.

Organization reads currently stream and validate the full immutable journal,
including semantic merge evidence, rather than trusting a cached head.
History-heavy organization workloads therefore remain a measurable future
optimization target: a verified local generation/head receipt tied to source
identity and durable journal publication could reuse earlier verified prefixes,
with full verification on cache loss, corruption or explicit recovery. No such
cache is assumed in the current correctness or performance claims.

### Optional cold relational batch experiment

`LIT_INDEX_RELATIONAL_BATCH=1` optionally batches only new projection rows
in bounded transactional ordinary SQLite statements before the existing FTS
batches. IndexRefresh.profile now separates FTS write time from total writer
time and records actual batched unit count. It is off by default: two full
10k samples were modestly faster, but metadata-ready startup regressed on the
measured shared host; see the raw benchmarks for exact values. The standard
single-projection mutation/replacement and pending-completion paths are unchanged.
No reduced durability or universal speed-up is claimed.

## Native V2 authoritative metadata pack

Newly created literature units use two physical metadata files, `unit.meta`
and `unit.head`, plus ordinary immutable attachments, note image resources,
external display deltas and merged-branch archive resources inside the same
unit directory. No global object/CAS directory or cross-unit reference exists.
Header, every revision, note Markdown, structured note JSON, annotation JSON
and human OCR correction records are stored in the pack, not in individual
per-edit files. The public UnitManifest and historical DTOs remain unchanged.

V2 stores the exact original logical file bytes, paths, lengths and SHA-256
values (including the V1 header and raw revision bytes). A bounded 128 MiB
expanded frame contains newly referenced immutable logical metadata records,
one exact revision manifest, and the header in genesis. Frame payloads are
compressed as a group with Deflate when smaller, so duplicated short logical
contents can compress together without changing old hash proofs. Full
revision manifests remain logically present in every revision; differential
manifest encoding and longer-term history compaction are not implemented.
The packed record index is disposable in-process memory, not authoritative.

Physical format: meta magic LITMETA2, then consecutive frames with LITFRM2!
magic, little-endian revision, previous frame SHA-256, expanded/stored
lengths, record count and codec; bounded path/size/SHA/bytes record payload;
frame SHA-256 and LITEND2! footer. Head magic LITHEAD2 followed by fixed
80-byte receipts (revision, committed pack end, frame SHA-256, receipt SHA-256
chained to the previous receipt). Both are append-only at committed offsets.
The writer fsyncs new resources and frame, then appends/fsyncs the receipt.
A partial final receipt or unreferenced metadata suffix is unpublished; read
the last complete verified receipt, and repair/append can truncate only this
unpublished suffix. Any full malformed receipt, invalid chain, missing
committed bytes or checksum mismatch is an error, not a fallback to an older
revision. As with any local append-only journal, loss of an entire final
receipt can be indistinguishable from a crash before publishing it without
a separately remembered latest proof; the local indexed prior revision and
authenticated remote physical inventory detect such regression when available.
No silent reconstruction of data whose only authoritative bytes are gone
is claimed.

Normal loads use the verified logical packed view. Explicit full verify scans
the committed pack afresh, checks every frame/record checksum, logical revision
and resource closure, compares all projected annotations, typed notes and OCR
corrections, and hashes real binary resources. Within a single verification
traversal only immutable current small sidecar parses may be reused while
every revision's projection is still compared. Legacy V1 directories remain
readable, and their exact logical inventories and .lit packages are accepted.

`migrate_unit_to_pack` creates and verifies a separate packed tree, compares
the complete exact logical history/inventory, writes a durable migration
intent, switches directories, and preserves the original V1 directory under
recovery/packed-v1/. Startup finishes interrupted migration before opening
SQLite, or restores the verified original if the staged new tree is damaged.
A compatible complete authenticated V2 remote tree can also be adopted from
a V1 local prefix using this protocol. Divergent adoption still requires the
existing exact archived logical merge-parent proof; the packed physical
inventory is additionally bound to the adoption recovery intent.

`unit_inventory` and `export_unit_directory` continue to expose exact V1
logical proof/compatibility representation, not the packed physical transport
tree. `unit_pack_inventory`, `inspect_unit_pack_directory` and
`export_unit_pack_directory` expose the actual compact physical files.
`inspect_unit_pack_logical_inventory` and
`inspect_unit_pack_transport_inventory` inspect a complete pack/head pair
and its declared binary dependency closure without requiring old media in a
sparse stage. Complete recovery verifies actual binary bytes.
`apply_unit_pack_changes` requires the exact complete authenticated expected
physical inventory, a staged complete pack/head pair and only newly needed
binary files. The local logical history and physical byte prefixes must match,
unchanged binary files are verified using immutable identity receipts, new
media are copied first, then exact new pack bytes are appended and verified
before new head receipts are fsynced. Old originals are never copied for a
normal note-only fast-forward. Divergence, mismatched proof, malformed closure
or a corrupt committed frame is rejected. Remote transfer chunking and
authentication belong to the sync layer.

A V2 .lit ZIP64 contains the compact pack/head pair and real binary resources,
fully verified before installation. The V1 logical .lit produced by a legacy
unit is still accepted; an older reader cannot interpret V2 because the
old physical unit.json/revisions tree is absent (fail closed, not silently
drop metadata). Nested retained semantic-merge branch archives preserve the
exact V1 logical inventory proof for compatibility. Full-library snapshot v3
binds both logical inventory and packed physical file inventory/count/size;
legacy snapshot versions remain readable. Snapshots/exports omit unpublished
staging/tails and derived SQLite/FTS/device state. The extracted text cache is
not an authoritative input; native OCR user corrections are packed.

Physical metadata count remains fixed for ordinary edits; very large typed
records/frames are explicitly bounded. The pack grows append-only, and
automatic compaction, pruning, sector sealing and a verified persistent
offset cache are future work. Physical transport currently receives the full
staged pack/head representation; sync may reconstruct it from verified local
chunks plus downloaded append data, without re-uploading unchanged media.
Linux measured tests and timings are recorded separately; native Windows
fault-injection and complete externally-hosted WebDAV validation remain
independent release gates.


### V2 derived verification evidence (Wave7)
The disposable SQLite cache is one library-local file (a transient journal may be present),
not a serialized unit, index authority, remote object, backup or .lit field.
Only actual physical file hashes are stored, no V2 virtual record receipts. A whole-file
verification still always hashes physical source bytes. Linux local ext4/tmpfs proof
reuse requires exact path/size/SHA, root and unit filesystem identity, opened-file and
current-path stat identity, no hard link, valid checksum and finite non-renewing 24h
age. Unknown filesystems and all yet-unverified OS identity APIs (including Windows)
always hash. Legacy JSON is not trusted; explicit consolidation retires only recognized
derived files and subsequent real verification establishes new records. Damage or
unknown DB schema causes cache misses; explicit reset preserves exact prior bytes
in a quarantine and initializes a clean disposable DB. V2 sparse apply rechecks
existing file identities immediately before publication. Actual 1000-unit test and
65MiB cold/warm/expired data are in （external validation archive）

### Opt-in exact negative search certificate

Schema 6 optionally stores a small global folded UTF-8 byte-gram presence
certificate. Set LIT_INDEX_NEGATIVE=1 before opening the library/querying; it
builds from the actual existing folded projection, without touching
authoritative units. A missing necessary gram can skip only the old literal
fallback, never alter positive FTS/trigram backend results, ordering or
pagination. Certificate generation/dirty/pending state, checked blocks and
a pinned WAL read snapshot bind the proof to the queried rows; invalid or
unready certificate falls back normally. The default is OFF because measured
interactive mutation overhead outweighed broad default suitability. See
（external validation archive） and docs/SEARCH_NEGATIVE_INDEX_PLAN.md for exact results,
limits and proof. Not a guarantee of 10x on every query or all operations.
