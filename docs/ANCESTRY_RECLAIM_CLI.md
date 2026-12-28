# Explicit archived-original maintenance (gate5 development)

This is **not automatic synchronization or garbage collection**. It is
a distinct maintenance workflow for the exact old encrypted root/page
objects that are redundant only because a separately authenticated,
live root4/gate5 archive already preserves their original ciphertext,
logical identity, full ancestry and dependent native history. Ordinary
publishing and copy-only maintenance still retain original history.
Never infer a deletion candidate from a WebDAV listing, orphan name,
or an unavailable old object.

Before considering reclamation, all older or non-cooperating clients
must be isolated; exact old executable compatibility fencing is
additional defense, not authorization to leave unknown writers active.
Use a separate storage location for the encrypted backup and recovery
key. The backup is self-contained for the selected native unit and its
authenticated Catalog pins, not a whole-library backup.

Development CLI sequence, **only after reviewing exact plan and backup**:

```sh
litshop dav-ancestry-reclaim-plan UNIT --url DAV > reviewed.json
litshop dav-ancestry-reclaim-backup reviewed.json BACKUP_DIR --url DAV
litshop dav-ancestry-reclaim-verify reviewed.json BACKUP_DIR
litshop dav-ancestry-reclaim-backup-plan BACKUP_DIR
litshop dav-ancestry-reclaim-restore reviewed.json BACKUP_DIR TRANSPORT_REVISION NEW_DIRECTORY
litshop --library INDEPENDENT_NATIVE recover-unit NEW_DIRECTORY
litshop --library INDEPENDENT_NATIVE verify UNIT
```

The verification and restoration commands do not depend on remote
availability; the exact key is still required for encrypted backup.
Choose a new restoration directory, separate from the backup and live
library. The verified native unit can independently reconstruct its
derived index. Restore and verify selected old/current revisions while
remote access is unavailable before deciding whether to reclaim anything.
The explicit read-only backup-plan command recovers and independently
verifies the reviewed plan embedded in the encrypted backup.

Only an operator who has reviewed these exact materials and isolated
all incompatible writers may invoke a separate reclaim command:

```sh
litshop dav-ancestry-reclaim-execute reviewed.json BACKUP_DIR JOURNAL --url DAV --confirm --old-clients-isolated
```

Both attestations plus the verified independent backup are required.
The journal must be separate from the reviewed plan and immutable
backup. The exact authenticated remote progress ledger is retained;
it records only the reviewed operation, permits reconciliation of a
previously durable pending intent after a lost response or local
journal loss, and is never automatically discarded. Repeat only the
same exact reviewed plan and independently verified backup after
checking the diagnosed fault. A fresh plan cannot guess that missing
originals were authorized for deletion.

Conditional deletion applies only to the exact archived old root/page
paths selected by authenticated proof, under the required locks and
strong validators. Current maps/heads, archive index/packs, mapped
containers and direct bundles, native payload/history, Catalog and
unknown paths are not candidates. Failed conditional semantics,
changed heads/bytes/key/backup, or uncertain lock/response conditions
must refuse or stop without any further deletion.

All current fault/deletion acceptance uses independently created
disposable synthetic providers. The application does not automatically
run this workflow against a user's remote. The physical count report
must include live root/pages, archive storage, and retained ledger
overhead. A reduced file count does not imply reduced total bytes.
