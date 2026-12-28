# Verified V3 duplicate reclamation (phase B)

The native unit data and its full revision chain are authoritative. The remote
storage map is a positional redirect for exact original encrypted record
identities; it is not a new revision or a replacement for historical content.

## Explicit maintenance workflow

1. Preview `dav-compact-plan <unit>`, then after review publish authenticated
   duplicate containers with `dav-compact-execute <copy-plan> --confirm`.
   Verify `dav-compact-inspect <unit>`. This phase never deletes.
2. Preview `dav-reclaim-plan <unit>` into a separate reviewed plan. Its exact
   server, unit, gated directory head, map generation, validators, source
   paths and ciphertext hashes bind the operation. The plan is not a garbage
   collector: candidates must be already relocated exact duplicate records.
3. `dav-reclaim-backup <reclaim-plan> <new-separate-backup-dir>` creates an
   independent encrypted backup of all authenticated committed unit-chain
   manifests and all exact immutable ciphertext required by those revisions,
   including unchanged media. This verification may download media for
   backup; ordinary compaction/delta does not upload or download unchanged
   media. The backup also carries its own authenticated encrypted reviewed
   plan, recoverable offline with `dav-reclaim-backup-plan <backup-dir>`.
   Save the recovery key separately. A backup on
   the same physical device is not a substitute for a separate durable
   off-device backup.
4. `dav-reclaim-verify <reclaim-plan> <backup-dir>` validates every committed
   revision and complete file digest with the key, offline. Test an exact
   historical/current revision using
   `dav-reclaim-restore <reclaim-plan> <backup-dir> <revision-plan-id> <new-dir>`.
   The restored native unit directory can be opened independently using
   `recover-unit` into a new library. Preserve the complete library/catalog
   backup separately; this receipt proves one unit's committed chain, not
   every catalog snapshot across all units.
5. Only after reviewing the exact plan and verified backup, isolating obsolete
   or non-cooperating clients (upgrade or revoke old credentials, not merely
   assuming a format gate protects already-open readers), run
   `dav-reclaim-execute <reclaim-plan> <backup-dir> --confirm --old-clients-isolated`.
   A fresh server capability test on disposable probe paths must prove
   conditional DELETE and locking. Strong validator, fresh complete container
   authentication, original ciphertext and backup match, authenticated map,
   refreshed locks, and a durable exact pending-delete journal precede each
   eligible single-file deletion. The command refuses on a changed HEAD/map,
   mismatched source, expired/missing lock, bad backup, unknown identity, or
   unsupported provider. Resume the same exact plan and journal; do not infer
   success solely from missing files without durable intent. There is no
   automatic or recursive DELETE and no pruning of unknown candidates,
   history identities, storage maps, containers, directory trees or catalog.

The independent remote literature unit and reserved organization control unit
remain sufficient to reconstruct native metadata, collection definitions,
notes, annotations, relations and derived indexes. A lost library-wide
historical atomic catalog is not inferable from current independent unit heads;
recovery publishes a *new* coherent catalog only after explicit approval.
PDF fulltext can be re-extracted locally from the exact protected original;
missing OCR/runtime capabilities remain explicit rather than silently reporting
complete text indexing.

## Transport constraints

The default physical chunk is 64 MiB. Metadata containers must respect the
configured bounded wire size, adapt to 413 and never overwrite published
immutable containers. A small read may use a strictly validated Range 206 +
If-Match; full response fallback is bounded and fully authenticated. Scrub and
reclaim require complete container authentication. Exact object ciphertext and
AEAD/whole-file hash remain authoritative. Reclaim is intentionally heavier
than ordinary synchronization; it trades one-time verification/backup I/O for
fewer remote small paths. The provider must actually pass strict lock and
conditional DELETE tests; do not bypass safety for incompatible servers.

## Validation status

All provided tests use disposable synthetic libraries/servers only. No
production user WebDAV traffic or deletion has been performed. See current
wave evidence and acceptance JSON for what has actually been executed; this
document describes the workflow, not a blanket guarantee for arbitrary servers,
filesystem durability, Windows execution, or full V1 release readiness.
