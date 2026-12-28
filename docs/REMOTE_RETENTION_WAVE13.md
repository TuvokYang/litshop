# Multi-generation retention proof and retirement boundary

Wave13 exposes `dav-retention-inspect` / `DavClient::inspect_unit_retention`.
This operation does not need a local library, local journal, or a catalog.
It does require the complete authenticated unit format gate. Result proves
known physical map/root/page/container/bundle retention from the exact
current unit and storage pointers, and any available committed catalog
ancestry. It inspects all historical revision payloads using existing
original AAD, SHA, and ETag checks. Returned counts exclude the two mutable
heads, catalog objects, unrelocated origins/parts, duplicate old paths, and
unpublished/unreferenced storage listing entries.

## Why zero targets are proven reclaimable

Concrete protocol facts:

1. Every root/header has `parent_generation,parent_sha256`. The immutable
   predecessor root and every authenticated page are necessary to prove
   ancestry; merely reading the latest cumulative root is insufficient for
   that proof. Current exact page references bind generation/index in AAD,
   so physically equal plaintext pages in different generations are not
   automatically equivalent ciphertext objects.
2. All child maps preserve prior legacy object records and their exact
   ciphertext/offset/validator destinations. Both direct moves and bundles
   are also cumulative and exact. The current physical target descriptor is
   the same as the previously authenticated descriptor; byte-identical
   targets with distinct IDs cannot substitute for each other without a new
   authenticated resolver format and origin proofs.
3. Every historical manifest inherits exact file/part identities, direct
   locators, and catalog pins. Existing already-approved deletion of
   original duplicates does not grant any authority to delete a target
   which subsequent resolution depends on. A successful no-catalog restore
   using the current map is not evidence of the ability to verify deleted
   map ancestry in the future.
4. A missing catalog pointer can mean an independent unit with no catalog
   or unavailable catalog storage. Distinguish the observed state; do not
   assert absence of past external pins. A present pointer with a broken
   authenticated chain always fails inspection.
5. Provider listing cannot distinguish a competing device's uncommitted
   immutable candidate from an abandoned upload. Unknown stays unknown.
   Read-only proof cannot serve as a future delete token.

For these reasons current retained targets are deliberately not offered for
reclamation. Existing Wave8/Wave10 exact original duplicate reclaim remains
a separate approved process. Wave12 reduced intermediate map/page
publications rather than deleting old map history. No extra source or
target deletion is done in Wave13.

## Future minimal safe retirement format (design, not implemented)

A format extension must first define the desired independent recovery
semantics without weakening the user requirement for full history. A
verified copy-only ancestry archive per unit could pack exact old
authenticated root/page ciphertexts, retain locator IDs and original AAD,
hash and lengths, and keep a compact authenticated proof index. It must
bind the entire prior chain, current exact unit history and catalog pins,
including all old map/page versions, no catalog dependency, and fail closed
in readers unable to decode the new gate. The original root/page references
must remain logically verifiable using archived byte-for-byte ciphertext
through a resolver, not rewritten hashes or a statement that old maps were
once valid. Index/pack object counts and byte overhead must be measured
before promising net savings.

Treat directory and catalog pins as immutable; both current unit links and
every retained catalog generation must authorize the exact history
reconstruction. A map/page archive with a different current parent must not
silently erase history. Aliased old path identities must be a closed,
bounded mapping with no cycles, exact authenticated convergence, and
provider 64MiB/413 limits enforced before publication. Include complete
origin coverage if future bundle/container repacking needs to resolve
older targets. No global object pool.

Migration phases (each independently durable and resumable):

- read-only authenticated review with all expected head/tag/hash and exact
  target candidates;
- copy immutable authenticated ancestry/archive or target contents, no
  source deletes; independent whole-history restore through candidate
  resolver; persist exact journal before publication;
- publish new gated authenticated root via exclusive relevant lock and
  conditional strong-validator CAS; verify pinner and old-client isolation.
  Handle ACK loss by exact root re-read, reject competing/stale candidates.
  Gate-only recovery without local journal must be explicitly designed
  before any destructive work;
- independently verified offline backup of complete history, exact
  immutable source/target objects and the migration proof; new fresh
  explicit reclaim review conditional on exact current pointer/old-client
  fence and full source/target hash/coverage verification;
- only exact old physical duplicates proven resolvable by the gated
  format and offline backup may eventually be conditionally removed.
  Preserve all current targets, unknown candidates, unverified old paths
  and every independently authenticated source. No automatic orphan GC,
  destructive expiry, or inference from reachability alone.

Acceptance requires actual provider precondition enforcement, >=100MB
aggregate metadata with per-object cap, synthetic missing/corrupt page or
target, concurrent stale writer, interrupted root and gate publication,
durable journal loss, ACK loss, offline backup independent historical
restore including native index reconstruction and no catalog, old-client
rejection before any delete, conditional DELETE stale tag refusal and
exact deletion/restore reconciliation. Count files and bytes physically
before copy, after copy, and after approved reclaim separately. If proof
fails, preserve originals and report no safe deletion.
