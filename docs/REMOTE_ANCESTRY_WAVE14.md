# Exact old-root/page archive staging and next publication boundary

Implemented in Wave14: staging-format v1, an isolated per-unit immutable
namespace, reviewed plan and explicit archived ancestry verifier. Old
encrypted root/page ciphertext bytes are copied exactly inside outer
authenticated packs, with source generation/page ordinal, original
plaintext hash and ciphertext SHA/size/strong ETag, contiguous bounded
pack range and exact pack ETag/SHA. No re-encryption under a new original
AAD, no source substitution, no synthetic pin facts. The current
root/pages remain live on their original paths; archived identities cover
all preceding generations. The staged archive index is authenticated and
verified before its immutable conditional creation. Stage/readback retains
all original copies, does not advance STORAGEHEAD or DIRHEAD or any
Catalog. It does not need catalog access during independent verification
if absent, but does not infer past missing catalog pins.

The reviewed plan is the transaction identity. Retrying the same plan
uses stable UUID and pack range names, checks existing immutable bodies,
and splits 413 only at whole old-source boundaries. A changing provider
cap during incomplete work may create different unindexed layouts; these
are unknown, never automatic deletion candidates. Index is bounded to
16MiB plaintext, reviewed plan to 8MiB, old objects to 20,000, entire
physical pack cap <=64MiB including outer AEAD. Single-source 413/index
413 produce clear failure, original history remains valid. Aggregate
logical history is bounded by existing retention proof limits.

Explicit verification requires exact original reviewed current directory
and storage head identities/validators; a later normal commit can make
a staged archive stale. It decodes every archived ciphertext through the
same map/page parser, validates all exact parent digests, map cumulative
preservation, directory baseline and all historical payload files/chunks
with original AAD/hash. The explicit old-source loader is exclusive:
no fallback to old paths even if present. This is why isolated synthetic
quarantine demonstrates genuine archived ancestry proof rather than merely
checking a duplicate while still relying on old files. The same current
map supports ordinary historical payload downloads independently of Catalog
in the existing format. Normal retention remains strict and fails if
old roots/pages are absent: **staging is not live publication or approval
to reclaim**. Existing clients are unchanged.

## Proposed next gate (not implemented)

Do not reinterpret root3/gate4. A live format extension must:

1. Introduce authenticated root4 and directory gate5; root4 header binds
   exact immutable staged archive index reference (+ plaintext digest, wire
   digest and strong validator), exact retained root3 predecessor, and
   still-preserved cumulative logical record/direct-origin/target semantics.
   Root4 new page/root layout keeps old map/page AAD and identities for
   archived sources, no rewritten old digests. New ordinary sync, compaction,
   scrub, catalog and history readers all recognize root4/gate5 explicitly.
2. Ensure every old supported client fails closed before writes including
   cached/offline plans and catalog/direct-history reads, not just GUI
   discovery. Actual prior executable proof for each relevant gate version.
   Old-client isolation remains an explicit reclaim requirement. New
   ordinary writers recheck current exact storage format/pointer at final
   DIRHEAD commit while holding the relevant lock; no stale gate4 writer
   may bypass the migration by publishing an old cached head.
3. Verify staged archive+exact current source/history and all available
   catalog pins first. Persist exact migration journal before immutable
   root4 copy and CAS. Publish under DIRHEAD exclusive lock, strong
   validators and exact Catalog recheck; preserve predecessor root3.
   Archive index remains per-unit and does not depend on Catalog.
4. Separate partial migration (root4 published/gate4 DIRHEAD after crash)
   from completed gate5. A fresh explicit gate-only recovery proof
   (including lost local journal) must validate exact root3 predecessor
   and archived-source proof, all original sources still present, all
   targets/pins intact, and CAS **only** DIRHEAD after reviewed exact
   baseline. Lost ACK retry verifies exact immutable/committed candidate.
5. Only after live gate5 + exact independently verified archived-history
   recovery can a distinct backup + reclaim review exist. Backup must be
   self-contained offline exact revision/history and old root/page
   ciphertext+archive index and all physical proof identities. Restore to
   independent native library after loss of derived index. Fresh review
   pinning current storage/directory/Catalog strong tags, exact original
   old-path bytes/validators and immutable archive copies, old-client
   isolation, conditional-delete capability probe and lock refresh.
   Delete only reviewed original duplicate paths no longer required by
   the gated reader and only after independent backup verification.
   Never delete current root/pages, retained archive packs or index,
   live target bundle/container, unknown candidates or history revisions.
6. Every later root4/compatible publication must inherit or extend the
   exact archive links; prove all historical maps using immutable prior
   identities. Further archive-of-archive consolidation is a separate
   bounded design with exact locator closure, not arbitrary recursive
   chaining or deletion inferred from a listing. Distinguish actual file
   count and byte reductions from hypothetical quarantine and new archive
   overhead.

Release gates include provider 413 at >100MB aggregate old metadata,
faulted/ACK-lost index and root/gate publication, missing/corrupt pack and
old manifest/source, stale writer baseline, process kill and journal loss,
independent no-Catalog restore, older real client fail before any
mutation, and strict verified conditional deletion after independent
backup. No real user remote may be used for fault injection or tests.
