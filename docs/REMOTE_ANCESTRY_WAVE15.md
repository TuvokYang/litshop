# Live authenticated ancestry root4 / gate5 and remaining deletion boundary

Wave15 implements explicit root4/gate5 activation of the Wave14 immutable
ancestor archive. Root4 preserves all previous current logical records,
containers/bundles and directs, exact root3 predecessor and binds the
reviewed authenticated staged index (archive ID, strong validator, exact
ciphertext and plaintext hashes and size, original root3 baseline). Prior
formats omit the new field so old authenticated bytes remain unchanged;
root4 requires it, previous formats forbid it. Current raw archive-copy
proof remains a separate staging API; it is never silently a live
publication or a deletion authorization.

Reviewed activation plan freezes candidate root4 generation/digest and
exact directory/storage/Catalog heads, full old history and all original
old ancestor bytes still present. Stable reviewed JSON is resumable
transaction identity. Copy immutable root4/pages, verify exact candidate
and archive, take DIRHEAD exclusive lock and conditionally publish
STORAGEHEAD, refresh/recheck exact pointer and linked archive, then CAS
directory version 4→5 with same logical plan/hash. Explicit old-client
isolation required *before* publication and confirmation by operator.
Current ordinary writer performs a final storage generation/digest check
under the same DIRHEAD lock before its CAS, including previously started
upload with cached resolver. Old process cannot retroactively learn this
check; actual old-client isolation is mandatory even for partial migration.

If STORAGEHEAD root4 published but DIRHEAD gate4, all ordinary writes,
compaction and standard complete retention refuse the incomplete gate.
Read-only source recovery can read the complete authenticated root4
and its exact archive. A fresh read-only gate-repair plan reconstructs
the exact root4 candidate from its authenticated predecessor/archive and
candidate generation, verifies complete independent current/history,
Catalog pin scope and every original archived source intact, binds exact
current pointers/validators. If a Catalog advanced, verify its complete
chain includes every original previously authenticated Catalog ancestor
and pin; loss of previously known Catalog blocks gate repair but not
independent read-only recovery. Execute same explicit activation with
fresh reviewed repair plan; under lock only missing DIRHEAD gate changes.
Lost ACK exact readback, immutable candidates retained. After actual
client kill, wait for old lock expiry; no unsafe forced unlock.

Current gate5 ordinary readers explicitly authenticate every linked
index/pack whole ciphertext hash/size/ETag and exact inner old source
hash/AAD; missing/corrupt linked archive fails closed, never falls back
to old duplicates. Complete retention reads old roots/pages solely via
the archive, preserving exact authenticated suffix, all ordinary root4
maintenance copies preserve the exact current link and predecessor.
Normal typed uploads keep gate5, manifest format3 retained. No catalog
is necessary for independent current and historical recovery; when
available authenticate entire committed catalog chain and per-unit exact
revision/transport refs. Physical retention report now distinguishes
archive copies and exact remaining/missing old originals from logical map
locators. Full validation reads archived packs per resolver; no performance
claim for large archives yet.

Existing exact legacy/direct duplicate reclaim is explicitly **disabled
on gate5/root4**. User requested fewer physical objects with full history:
this wave adds authenticated live copies; test-only temporary quarantine
demonstrates independence, but no production deletion or storage reduction.
The live archive is normally indispensable once old originals may be gone.

## Next explicit old original ancestry reclaim (not implemented)

A separately approved gate5-only method can eventually remove exactly
the old map/page ciphertext source paths already represented by the
authenticated live archive index, and **nothing else**, subject to these
minimum guards:

1. Read-only plan with exact current gate5/root4 pointer identity/tag,
   complete archive link and wire/index identity, current Catalog
   pointer and all prior authenticated history pins, all independent
   native unit historical manifests/chunks and mapped target identities
   verified. Candidate scope = archive index’s exact old roots/pages
   only; each exact canonical unit path, old generation/index, original
   SHA/length/ETag and current authenticated archive destination proof.
   Never choose current/new root4 pages, unarchived immediate root3
   baseline, archive index/pack, target bundle/container, native source
   payload/revision, unknown candidate or another unit.
2. Create self-contained independently verified **offline** backup.
   Existing logical revision backup alone is insufficient: include all
   exact old and current physical map roots/pages, archive index/packs
   with byte-exact wire identities, complete native historical revision
   manifests + original object AAD/ciphertexts and all payload hashes,
   signature/AEAD authenticated manifest of the backup, relevant
   authenticated full Catalog ancestry/pins where available. Describe
   exact scope as this unit, not entire library. Backup verify/restore
   independently of server or device baseline: reconstruct every exact
   historical revision and map ancestry, including original root/page
   identities, latest native .lit and derived index rebuild. Missing
   backup/tampered archive/corrupt original must fail closed.
3. Distinct explicit user confirmation and verified old-client isolation
   before **any** DELETE. Exact reviewed plan + independently verified
   offline backup + durable authenticated encrypted reclaim journal
   bind server/unit/heads, archive and every selected old original.
   Strict genuine provider probe verifies both conditional DELETE
   preconditions and lock semantics on disposable random scratch only.
   Any unsupported/ignored If-Match or unknown lock behavior fails before
   touching unit data.
4. Exclusive DIRHEAD lock with lease refresh and exact pointer
   (storage/directory/Catalog) recheck; each source path's exact current
   bytes/hash/tag/size and authenticated live archive destination
   verified immediately before conditional DELETE. Never modify
   source bytes or infer missing original is authorized without exact
   reviewed journal and backup; a fresh plan may classify a source as
   already unavailable and require explicit incident/restore review.
   Retain old/new archive links and current root pointers unchanged.
   Lost response reconciliation: verify exact intended old path missing
   and live archive dependency still healthy before durable completion;
   if presence/exact bytes changed or uncertainty, stop without any
   additional deletion. Stale reviewed current root after ordinary
   sync/maintenance is not automatic approval; review exact new heads
   and proved backup scope again. Unknown/orphan objects stay unknown.
5. Actual provider proof before/after including physical file counts
   and bytes (archive/root/page overhead, retained old copies), all
   history/catalog/no-catalog native index recovery. Re-test real old
   executable failure at every supported stale write entry point after
   exact fence; actual process kill before/after DELETE/ACK, durable
   journal loss, source same-length same-ETag ciphertext corruption,
   missing archive pack/index, stale heads, provider conditional DELETE
   ignored, 413 adaptive when archive aggregate metadata >100MB,
   offline backup corruption, exact conditional restoration.
   Tests only disposable synthetic provider; no user system operations.

Never infer target/ancestor retirement solely from current reachable
records or WebDAV listing. Future archive repacking and deletion of
old *archive* packs or newer map generations are separate format and
proof problems. All original-source history must remain independently
recoverable from authoritative material and offline backup.
