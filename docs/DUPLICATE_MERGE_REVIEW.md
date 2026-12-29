# Reviewed duplicate merge

Duplicate suggestions are local, not automatic identity assertions. The current
candidate list uses exact normalized DOI or normalized title; a title match
still requires review. No source is removed merely because it appears in a
candidate group.

The existing local CLI workflow is:

    litshop duplicates
    litshop merge-preview TARGET_ID SOURCE_ID [SOURCE_ID...] > preview.json
    litshop merge-apply preview.json --confirm

Choose the surviving target and order the sources deliberately. The target's
existing scalar metadata has priority; for a missing field the first supplied
source fills it. Every different later scalar or extra metadata value is
included in the conflict review and retained as source provenance. The v2
review contains exact source order, source/target manifest SHA-256 (complete
deterministic semantic manifests, including referenced checksums), all proposed
copy counts, conflicts, and the complete resulting metadata. It preserves
byte-distinct raw collection keys, including legacy keys differing only by
case, and deduplicates identical keys. No hidden truncation: oversized reviews
fail and need smaller batches. Preview files from older releases must be
regenerated, not manually upgraded. The preview is private library metadata.

Apply reconstructs the complete review before any payload copying and rejects
changes to reviewed content, source order, revisions, counts, conflicts or
metadata. It verifies every source unit, publishes the exact reviewed
surviving unit once, verifies it, and only then appends recoverable tombstones
for unchanged source heads. The source unit's original files and history
remain; no physical deletion. Rebuild the local index from retained units or
restore a historical source revision if necessary.

A target commit interrupted before the source tombstone can be re-previewed.
The new reserved per-source merge receipt retains both the source revision
and exact manifest digest. The fresh preview explicitly lists
`already_merged` sources; their resource-copy counts are zero, and approval
only finishes the recoverable tombstone. Old revision-only partial receipts
cannot prove the exact source identity; their active originals are preserved
for manual recovery. Source changes after the reviewed merge also refuse
cleanup instead of hiding newer data.
