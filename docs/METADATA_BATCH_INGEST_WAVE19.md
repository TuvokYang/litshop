# Bounded independent metadata-only ingest

A native bibliography import previously published each metadata-only
unit with a durable dirty-intent SQLite operation, unit stage and rename,
single-unit projection commit and synced clean marker. The new path
groups contiguous metadata-only records (up to 64 per batch and 4 MiB
compact record bytes/8 MiB expanded initial manifests) without changing
any unit's complete native packed initial manifest or source history.
Rich records, inter-record RDF relationship resolution and individually
oversized records keep the existing path.

## Explicit operation and recovery

The Core API accepts an explicit canonical operation UUID and exact ordered
`MetadataBatchRecord` values. Assigned unit UUIDs are domain-separated
UUIDv8s derived from operation UUID + ordinal, not content addresses.
No preexisting unit identity is accepted without a matching prior local
operation receipt, even if its initial metadata happens to be identical.
An exact plan records ordered assigned UUIDs, initial raw manifest SHA-256,
exact length-delimited serialized record input digest and optional raw
bibliography source SHA-256/zero-based starting ordinal. A single
bibliography retry requires the original file bytes and exact bounded
slice: same parsed records from different file bytes are insufficient.
Generic record/feeds imports have no file origin and cannot be retried as a
bibliography file.

Each independent unit is fully staged and file/directory-synced. Before
first authority publication, the local operation plan directory is
published atomically and synced. Under the existing exclusive library
writer lock, a durable SQLite dirty intent precedes every complete-unit
rename; each target is checked absent, and no existing published unit is
deleted or overwritten. After all renames, both source staging and units
parent directories are synced under the existing platform durability
helper. Each new native current manifest is reopened and its exact
revision-one digest checked. The existing bounded FTS writer and
public/negative seals publish all *new* projection rows in one FULL
SQLite transaction. The cleaned generation commits before its marker.
A separate atomic completion receipt is written only after the clean
marker.

There is no cross-unit atomicity promise. On crash, any actually published
complete standalone units remain authoritative; the dirty/mismatched
generation forces ordinary native reconciliation. The local plan is
retry identity, not authority and not required for standalone unit import,
remote unit-only recovery or index rebuild. Unpublished staged directories
left by process death are never consulted as authoritative units; unknown
staging paths are not automatically deleted. A retry reconstructs only the
unpublished portion from the explicit matching original input and receipt.
Every preexisting target is checked against exact historical revision one,
then current projection identity after reconciliation, so later edits and
tombstones are not replayed or resurrected. A missing target after an
acknowledged completion is an authority-loss conflict, not permission to
recreate it. A missing or mismatched plan cannot authorize an automatic
idempotent retry.

Core inspection reports the prior completion receipt (acknowledgement)
and per-entry current historical-authority status independently:
Published, Unpublished (only without an acknowledged completion), Conflict. Completion never means unit bytes
can be discarded; a completed operation may later suffer authority loss.
Actual user-initiated tombstones retain history and are Published.
Noncooperating concurrent external modification of the library directory
is outside the exclusive-writer protocol, as in existing single-unit
publication. Unix directory fsync is explicit; other platform durability
continues to use the existing platform helper and no physical Windows
power-loss guarantee is implied by cross-compilation.

A bibliography command failure identifies the exact operation ID and
zero-based starting ordinal/count of the failed bounded chunk. Already
published chunks remain valid; explicit retry is local and exact, not
an implicit restart of an entire file. The plan does not authorize
arbitrary reconstruction of later rich records or unresolved RDF links.

## Verification and performance

Actual tests include abrupt child termination parked at durable dirty intent,
second rename, both directory syncs, SQLite commit and clean marker;
the existing scoped remote release gate is checked with the child still
holding its writer lock. Reopen/reconcile and exact retry verify no duplicate
UUIDs, preserve later edits/tombstones, reject changed input, reconstruct
independently exported .lit units with history, and verify all source and
index data. Tests also exercise collisions without receipt, changed raw
origin, acknowledged authority loss refusal, and real RIS 66-row boundary
and exact raw source binding. Test evidence and actual optimized,
same-workload native import measurements are reported separately after
running; no speed ratio follows from design alone.

Explicit retry/status also invalidates the packed view cache and freshly
verifies physical metadata frames before accepting historical revision one.
This protects even a same-length modification with preserved mtime; it is
not added to the fresh-stage/new import hot path.

Optional `LIT_METADATA_BATCH_PROFILE=1` emits one successful-batch JSON
phase record on stderr: item counts, preparation, staging, receipt,
dirty intent, rename+directory sync, projection preparation/SQL, FTS
subset, seal+commit, marker, completion and total microseconds. No IDs,
titles, credentials, source names or content; normal stdout is unchanged.
The option is for explicit performance diagnostics only. Quiet headline
comparisons should leave profiling disabled.

Initial actual Core batch suite PASS3/3 (including real external child
kill at all five checkpoints), followed by warm profiled final precursor
PASS3/3, 1.46s. Actual capture RIS66 integration PASS1/1, 2.28s. These
preceded the final narrowly added fresh-pack tamper proof; final exact
current reruns are recorded separately.

Final exact fresh-pack Core batch tests PASS3/3, 2.47s; the packed
retry/status test changes committed bytes at constant length and restores
mtime, detects Conflict and refuses replay, then recognizes restored
authority; completed missing target is Conflict. Final capture RIS66
integration PASS1/1, 2.28s. Raw final logs and exact A source digests
are under `（external validation archive）`. Concurrent standard Core direct
run exposed separate in-flight backlink failures (45 passed, 2 failed,
3 benchmark-only ignored, `fresh bounded packed view unavailable`),
reported to the backlink owner and parent immediately; do not infer a
final aggregate pass from A-targeted tests.
