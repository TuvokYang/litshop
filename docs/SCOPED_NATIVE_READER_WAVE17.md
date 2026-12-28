# Wave17 exact native scope reader

Core exposes `LibraryReader::load_many_exact` for at most 100 distinct
canonical IDs with exact expected nonzero revisions. Scoped calls supply
both the already-granted ID set and current live collection keys; whole
library calls supply neither. Before reading any native manifest, all
input IDs must belong to the explicit approved ID set and every projected
current item must match the expected revision and (if scoped) exact
collection membership. The projection is never the final authority.

An actual SQLite read transaction binds all candidates to one clean
generation and public metadata readiness seal. The native directory
marker must match the SQLite generation and physical units directory.
The native current unit header, latest revision, raw manifest SHA256,
ID, title, live state and exact collection membership are independently
verified. Both directory and packed formats are supported. The native
manifest byte total is bounded at 64 MiB. After transaction completion,
the connection obtains a fresh generation/marker/root identity check.
Any mismatch denies the complete result; no partial witness or stale
projection fallback is used. No cross-call authorization or manifest
cache is introduced. As with any read API, a later writer can commit after
verification: MCP must separately validate live grant/session, physical
library identity and collection definition at response release.

Core also exposes `collection_approval_ids_with_progress` (and a simple
wrapper), a privileged native consent snapshot with an explicit limit
1..100,000. It uses exact stable raw collection key matching against
the same sealed current projection, obtains the bounded total, then
streams only candidate manifests. Every actual candidate is checked
as above. The callback receives (0,total) before reading candidate files
and after at most every 100 verified candidates; cancellation denies the
entire snapshot. It is not authorization by itself and must never disclose
native counts or remote collection existence before approval. Organization
definition/root/grant checks remain in the native authorization layer.
Dirty projection, authority warning, malformed/changed candidate or
generation transition causes failure, not a whole-library reconstruction.
Full-text pending or verified derived-source warnings do not themselves
invalidate exact metadata membership.

The seal has the same application-owned disposable-index boundary as
Wave16; arbitrary hostile simultaneous forgery of database schema/cookie/
state is not a cryptographic attestation. Ordinary direct SQL tampering
invalidates readiness. Final authoritative candidate proof remains mandatory.

Actual dedicated native test passed: mixed independent V1 and V2 unit
formats, exact ordered result, corrupted unrelated private unit not
required/opened by collection snapshot, never-approved ID rejected before
native access, approved-but-outside-live membership rejected before native
access, budget/cancel, concurrent SQLite WAL writer commit during approval,
stale revision, moved/deleted unit, direct projected membership mutation,
dirty generation. Raw log in `（external validation archive）`. Full native MCP
DCR/PKCE/consent, response proof and durable audit are verified separately.

## Actual 10k native read-only diagnostic

The existing synthetic native 10,000-unit Wave16 v12 fixture (no
collection membership) was opened read-only. One hundred same ordered
current manifest witnesses were checked by the existing individual
reader and new batch API; every result was exactly equal on every
repeat. After five warmups, fifteen alternating pairs ran on the
unoptimized debug build while other compiles were active:

| Core phase | median ms | P95 ms |
|---|---:|---:|
| 100 individual loads | 158.906 | 817.211 |
| 100 exact batch loads | 34.991 | 73.019 |
| exact absent collection membership snapshot | 71.975 | 197.471 |

The batch phase was 4.54× median and 11.19× P95 in this contended
diagnostic; P95 is the maximum of only fifteen samples and not a
stable end-to-end speed claim. Duplicate and >100 witnesses were
rejected. The absent scope returned exactly zero. This is not
optimized HTTP, durable OAuth/audit, nonempty 10k scope or Zotero
application comparison; those have separate parent-controlled
acceptance. Raw output, summary and source hashes are in
`（external validation archive）`.
