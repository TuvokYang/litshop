# Wave20 exact per-unit compactability review
No new wire format, no remote JSON/catalog rewrite, no global object pool
or automatic deletion. `dav-compactability ID --url URL --container-mib 64`
is read-only (does not open a local library). The returned proof is
authenticated independently from the requested unit's directory/storage
heads and immutable history, with exact available Catalog pins as
additional evidence, not a prerequisite for recovery. The report counts
only known authenticated map roots/pages and current mapped targets,
archive packs/index and exact archived originals physically present.
It does not enumerate unknown objects, directory entries, media,
unmapped direct originals, directory/Catalog heads or overhead; do not
compare it unqualified to an entire DAV collection listing.

The exact physical subset is a closed sum of unarchived root/page files,
pinned physical targets, outer archive packs/index, and archived original
duplicates still physically present. Logical ancestry count includes all
historical root/page objects, even when their originals have already been
reclaimed. Count/byte arithmetic is checked against the full retention
proof; separate exact present/missing counts, and final directory/storage/
available Catalog HEAD rechecks. Never infer a missing object's safe
deletion or provenance from absence.

* `review.kind=stage_archive` only for complete gate4/root3 with old
  ancestry. `review.plan` is the existing exact copy-only archive plan,
  including actual source validators, ciphertext digests and full
  authenticated baseline. Pre-413 greedy pack count/index estimate is
  not actual physical net saving: a lower provider cap may split more
  packs, and activation creates later root/page files. Save **only**
  the nested plan JSON for the existing explicit archive-stage command.
* `review.kind=reclaim_archived_originals` only for gate5 with every
  exact archived old original present and no existing reclaim ledger.
  Nested plan is the existing fresh reviewed duplicate-only reclaim plan.
  Creation/verification of the complete independent encrypted backup,
  explicit reviewed execution, exact lease/ETag/intent/ledger checks and
  old-client isolation still mandatory. No plan side effects or approval.
* `review.kind=blocked` includes unsupported gate, too-small requested
  pack ceiling, missing old originals, existing ledger or no old
  ancestry. A partial or completed old review must not silently become
  a different candidate list. No eligibility for any current target,
  unknown object, current head, live archive pack, or history object.

## Why an additional wire change is not presented as complete
Root4/gate5 authenticates a single immutable live archive index binding
the exact root3 old suffix. Subsequent root4 generations still pin their
cumulative root/pages and old targets. Merely deleting objects with no
current direct locator, swapping the index, or changing the existing
root4 meaning would break historical verification and stale clients.
A future versioned gate6/root5 must bind a bounded ordered chain of
immutable exact archive indexes, each covering disjoint authenticated
old generation suffixes (no overlap/omission), and preserve current
and historic unit/Catalog references. Existing root4 decoders must fail
closed; exact old clients isolated prior to publication. First copy-only
staging, full independent old/new resolver proof, exact conditional
lock/pointer publication with partial-gate repair and rollback/lost ACK
journal; then separately reviewed offline backup, complete chain proof
and exact original-only deletion ledger. No target retirement until
full original ciphertext and every exact locator/reference remain
recoverable through independently authenticated new targets. Test actual
missing/corrupt old roots/pages, current/old archives, same-ETag source
tamper, mixed generations, stale old executable, provider 413, process
death and absent Catalog/provider before considering broad format
migration. This is a planned safety design, not implemented in Wave20.

## Actual evidence
Exact locked Linux compile passed. All13 ordinary unit tests and focused
actual HTTP gate4/gate5 fault/restore/review test pass. Focus verifies
too-small cap blocked, exact copy-only nested plan, zero remote writes in
review, completed gate5 original-only plan, and all old originals absent
(quarantined) still blocks fresh review. Same-ETag corruption, stale
validators, partial activation and old-source quarantine remain fail closed.

Genuine isolated WsgiDAV4.4.1/Cheroot11.1.2 actual exact review-to-backup-
to-reclaim test PASS1/1 (33.17s contended correctness; not a benchmark).
The new report's nested copy-only stage and original-only reclaim plans
were used with existing explicit activation, verified backup and reviewed
execution. Actual complete physical unit footprint:

| Phase | Files | Actual bytes |
|---|---:|---:|
| Before archive | 47 | 88,894 |
| Staged archive | 49 | 130,518 |
| Live gate5 | 54 | 140,851 |
| Exact original-only reclaim with ledger | 37 | 118,256 |

18 exact reviewed old root/page paths removed (22,894B). Ledger299B
retained. Net−10 files but +29,362B inclusive overhead. New report's
known authenticated subset after reclaim20 files/89,631B: 10 unarchived
roots/pages, 8 pinned targets, 2 packs/index. 18 exact originals
missing, zero present; blocked fresh review. Complete raw directory tree
comparison proves only those old original paths removed and Catalog
unchanged. Six exact logical revisions, six map generations and four
Catalog generations verified. Historical/current Catalog/no-Catalog
independent full restore and exact provider-physically-unavailable
independent encrypted backup verify+restore **all six revisions** pass.
Post-reclaim ordinary sync and combined copy-only maintenance preserve
exact live archive. No user remote, no implicit deletion; generated
private test provider cleaned. This is actual existing wire gate
maintenance selected by the new exact read-only plan, not an invented
new storage format or claim of general net byte savings.

Full ordinary actual HTTP regression38/38 (25 opt-in ignored) passed,
253.50s under concurrent builds. Native CLI fixture
`（external validation archive） --verify-compactability`
can additionally drive existing exact nested review plans, verify copy-only
unpublished archive remains out of live authenticated count, and record
before/stage/live/reclaim/no-Catalog known subset and actual whole unit
physical counts. Verification expects no local library creation and no
remote tree mutation on the new CLI inspection itself.

### Exact final native CLI confirmation
Actual final Wave20 debug CLI SHA256
`788a865689d93613eaa0a05d242d8ede11a58fd0fd6eac95440b0124ea014e83`
and frozen historical Wave13 CLI SHA256
`f96e3c8453cd55d239d600f5dc1857d8c68216156a3ef4faebd52c6d23cc60d3`,
genuine isolated WsgiDAV native fixture passed (exit0).

| Review phase | Authenticated physical subset | Full unit physical files / bytes |
|---|---:|---:|
| Gate4 before archive | 17 / 54,497B | 34 / 153,891B |
| Copy-only staged archive (not live) | 17 / 54,497B | 36 / 177,733B |
| Live gate5 plus a modern revision, before reclaim | 24 / 88,470B | 43 / 197,522B |
| After reviewed exact duplicate reclaim | 16 / 76,944B | 36 / 186,294B |
| After reclaim, Catalog absent | 16 / 76,944B | 36 / 186,294B |

Actual live activation before the extra modern revision had41/187,864B.
The reviewed original-only operation removed exactly8 old root/page
paths11,526B and added one298B retained ledger, net−7 files/−11,228B
relative to immediately before reclaim. Relative to prearchive (different
revision count and added archive overhead), still +2 files/+32,403B;
there is no blanket physical reduction claim. Read-only review did not
mutate any remote byte or create a local library. Copy-only archive not
counted as live, exact reviewed nested plan only, blocked fresh plan after
missing originals, exact identical no-Catalog proof. Default64MiB,
old stale sync-execute/native direct push/old compaction rejected with
unsupported head version, independently verified backup and journal
loss recovery, native historical/current and no-Catalog restoration and
source-only index rebuild. See `（external validation archive）`
and retained CLI digests. All synthetic providers cleaned.
