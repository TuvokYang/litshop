# Native deleted-unit mutation invariant (Wave14 read-only audit)

A tombstoned native unit preserves immutable revisions, original attachments and
other historical resources. It is absent from active search items. Ordinary
editing must reject a tombstoned current head **before** writing binary or
sidecar resources, not merely fail during projection or hide the edit. Explicit
restore/verified semantic merge are different operations.

## Observed gaps (exact v26 + Wave14 inspection, no production changes)

In `crates/litshop-core/src/lib.rs`, these ordinary methods load the current
manifest but do not check `!m.deleted` before mutation:

- `set_metadata`, `set_title`: can create a further tombstone revision.
- `add_attachment`, `add_snapshot`, `add_note`, `update_note`,
  `add_annotation`, `add_delta`: write new resource(s) before commit;
  simply adding a late commit guard would leave unreferenced newly written
  objects or change physical inventory despite a rejected ordinary edit.
- Legacy derived `replace_page_text_internal`/non-correction
  `store_page_text` in index.rs lack the same live-head check. New Wave14
  typed PDF task start/advance/reset gate live attachment identity.

These paths already gate the live head: expected-revision `set_item_fields`,
`apply_metadata_change` and batch prevalidation, update/remove annotation,
remove note/attachment, structured note add/update/restore, OCR correction
store/reset, collection membership, duplicate merge live target/source and
its explicit already-merged tombstone receipt case.

`delete` is intentionally idempotent for an already tombstoned head.
`restore_revision` verifies exact immutable historical inventory, restores a
new live revision explicitly, and preserves latest branch history. Verified
`merge_unit` may choose a tombstone or live result using reviewed conflict
choices and archival branch materialization; native sync/adoption/restore
must preserve authenticated tombstones and cannot be blocked by an ordinary
edit guard. Therefore do not blanket-disallow deleted-state commits in the
generic private `commit` path without explicit operation intent.

## Minimal safe implementation next wave

Add a private `load_live_for_edit(id)` helper/check before all ordinary
writes listed above, ideally before file traversal/resource allocation.
Keep explicit verified restore/semantic merge and delete semantics intact.
Sweep every `self.commit` and immutable-resource writer; add a clear
failure ("unit is deleted; restore a historical revision before editing").
Legacy derived writes should fail early too, rather than create page-cache
rows for a tombstone. No new public bypass to restore without review.
Plugin/GUI checks at the bridge remain defense in depth, not substitute
for Core invariant.

## Actual acceptance to run

In a temp real native library create item with note, PDF, annotation and
display delta, verify inventory and delete to tombstone. Capture exact
latest revision, logical+physical inventory, unit-root direct contents and
local cache generation. Attempt every ordinary operation with otherwise
valid document, note, snapshot and binary inputs, including direct Core API
and actual CLI/TS route where exposed. Assert failure, byte-exact unchanged
tombstone/head/history and unchanged authoritative inventory; no orphan
resource file or derived-cache row. Active search remains empty, sync still
sees exact tombstone. Existing metadata/annotation/structured/collection
revision guards continue passing. Repeat idempotent delete and explicit
restore, then ordinary live edits succeed. Exercise authentic semantic
delete-vs-edit merge/adoption and backup/restore to prove no regression.

This note is a source audit only; do not call these mutation invariants fixed
until production guards and these native tests pass.

## Wave15 implementation and verification

Implemented the early live-head guard on all eight identified ordinary
native edit methods plus legacy PDF page-cache write paths. The guard is
invoked before resource copy/creation, including snapshot traversal; it
does not modify generic commit, authenticated semantic merge or explicit
historical restore. Added bounded explicit Trash keyset navigation by
unit UUID; each candidate absent from active items is checked against its
exact authoritative tombstone revision/digest, and an incomplete/damaged
structural projection refuses navigation rather than mislabeling blocked
units as trash.

Actual native integration tests `tombstone_writes` 2/2 passed:
ordinary valid metadata/note/attachment/snapshot/annotation/delta/PDF
cache/OCR/collection/structured-note operations reject the current
tombstone, exact physical unit tree and pack inventory/history and derived
page-cache/generation marker unchanged, idempotent delete, tombstone
.lit independent import and explicit restore followed by live edits.
Trash pages contain only exact deleted heads in stable cursor order.
Raw evidence `（external validation archive）`.
