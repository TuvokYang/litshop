# Native MCP next-wave scope and witness performance (Wave 16)

## Observed implementation boundary

`LibraryReader::load(id)` obtains a fresh read-only SQLite connection for
`projection_state` before native `load_current` on every item. The visible
public-metadata candidate helper already validates authoritative manifest
digest, exact visible fields, title/revision and current approved collection
membership. Wave 16 removed its duplicate pre-audit load in MCP, but the
late response witness is mandatory and still opens one SQLite reader per
returned ID (up to 100). Native OAuth collection approval builds a snapshot by
scanning the whole library's native manifests before displaying consent.
The independent 10k scope-first scan oracle also incurs many DB opens. Do not
interpret that diagnostic setup cost as end-to-end optimized query timing.

## Candidate A: bounded exact reader batch, no result or grant cache

1. Add a narrow Core read-only `load_many_exact` API with an explicit bound
   (e.g. <=100 native UUIDs), duplicate validation and no arbitrary SQL. The
   caller hands it only exact already-authorized unit IDs (scope approval
   snapshot checked before loading); never widen to global discovery.
2. Reuse one read-only SQLite connection / consistent derived projection
   snapshot to obtain each ID's projection state. For every ID independently,
   invoke the same current native manifest/file identity/digest verification
   and fail-closed integrity checks as the individual loader. The projection
   is a hint, not authority. Missing/stale/corrupt/unavailable projection must
   preserve exact authoritative fallback only if safe, otherwise error; no
   private-library reconstruction.
3. MCP calls this bounded operation after library physical identity guard,
   after durable outcome record, before final exact grant/session release
   gate. Verify expected revision, live membership, deleted state, current
   collection witness. Never reuse cached grant, scope or manifest content
   across calls; no skipped token/revoke check, durable audit or live root
   identity checks. Changed/missing any item denies entire prepared response.
4. Test identical exact results and failure behavior vs individual loads for
   directory and packed native units, replacement same path, stale/forged
   derived state, moved/deleted collection/item, revoke after durable outcome,
   concurrent writer edits during batch, failure on one witness, Unicode and
   100-item bounded order. Synthetic inaccessible outside-approved manifests
   must not be opened.

## Candidate B: exact native collection approval snapshot

Current authorization request enumeration scans all native units to build
the to-be-approved ID snapshot. Replace only if Core can provide a bounded
current membership candidate list from an authenticated committed projection,
with exact raw stable membership key matching and per-candidate authoritative
manifest verification. Enumeration is a privileged native consent
construction step, not remote client disclosure. Empty/missing collection
must remain indistinguishable to the remote client before native consent;
display exact count to native approver only. Do not grant newly arrived
items to an existing snapshot. If projection unavailable, retain explicit
native safe scan or fail closed; never authorize based solely on a stale
facet/cache. Keep native approval, PKCE, loopback, token expiry, revocation
and per-operation write consent unchanged.

## Measurement gate

Run same-host actual optimized loopback HTTP with real owned native OAuth
grants, full and exact collection scope, native durable intent/outcome
receipts, identical returned IDs/titles/order, rare/broad/absent/Unicode/
source-only and private membership-oracle negatives. Isolate client total,
public candidate SQL + authority proof, source mode/candidate SQL, current
witness load/recheck, auth final gate, and durable audit arm/outcome. Compare
A/B in alternating order on identical synthetic 1k and 10k fixtures in a
quiet window. Report raw and median/P95, host contention, exact binary
hashes, audit counts/integrity. Don't claim Zotero ratio from internal phase
microbenchmark or remove security work to obtain a speedup.
