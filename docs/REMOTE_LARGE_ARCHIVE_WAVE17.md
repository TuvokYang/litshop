# Large aggregate metadata and archive profile, bounded memory

Wave17 preserves the Wave16 exact independently backed old-ancestor
duplicate-only reclaim scope, durable remote/local intent, strict provider
conditional DELETE probe, source/container hashes, strong validators,
Catalog/current storage/directory fences and lock refresh. No broader
archive/target/history deletion or automatic GC. All provider fixtures
private, disposable, loopback genuine WsgiDAV4.4.1 with SHA-based strong
ETags; proxy body cap synthetic middleware intentionally emits HTTP413,
not a claim of testing the real user's Cloudflare deployment.

## Production bounded-memory adjustments

- Default ordinary data piece, compaction target and old-ancestry archive
  pack target are 64 MiB. Archive outer AEAD envelope is included in the
  physical <=64 MiB pack ceiling. Existing 413 splitting/part-plan
  halving preserves exact source boundaries and old committed state.
- Wire cipher remains nonce(24) || XChaCha20Poly1305 ciphertext || tag(16),
  same random nonce, key, original AAD and authentication. Allocate one
  exact-capacity output and encrypt detached in-place; existing decrypt
  and independent prior allocating encrypt formats interoperable.
- Owned-buffer authenticated decode for old archive packs and logical
  backup walk consumes verified ciphertext, avoiding a separate equally
  large plaintext allocation. Exact wire hashes/lengths/ETag still
  checked before decoding, AEAD and original file/chunk SHA still
  verified; no unauthenticated plaintext released. Stage immutable PUT
  first verifies exact body readback using existing helper, then compares
  final authenticated readback digest/length and exact wire digest.
- Controlled remote read allocation: content-length hint bounded by
  requested limit and fixed read block, capped growth for unknown/short
  declared length, reject extra bytes. Local backup file read uses
  validated exact length, bounded allocation and one-byte EOF check,
  same inode/reparse/size checks and caller authentication. Cache still
  two verified wire containers per operation, but pre-evict before miss
  rather than transiently allocate a third. Archive pack/range and
  offline direct-source assembly exact capacities bounded by prevalidated
  descriptor lengths.
- No new cross-operation trust cache, no skipped full archive/target
  verification before DELETE, no weakened lock or intent protocol.

## Separate actual large profiles

1. Public typed packed transport fixture (synthetic source content, NOT
   a sample of actual author-created native notes) with actual >100MB
   metadata payload plus separately hashed small media. Default64MiB
   ordinary upload meets stricter45MiB synthetic cap and adapts on real
   HTTP413. Compaction/paging/direct and gate5 archive, exact independently
   verified offline backup and reviewed old-map duplicate reclaim, all
   historical Catalog/current/no-Catalog source and provider-unavailable
   offline restore. Distinguish native transport metadata payload bytes
   from far smaller old map/root/page archive ciphertext; they are
   different workloads, not aggregate interchangeable metrics.
2. Separate high-cardinality authenticated descriptor stress fixture
   (synthetic long opaque historical original validators, multiple
   cumulative map generations, actual encrypted small logical transport
   chunks in current mapped container, actual current SHA ETags).
   >100MB old root/page ciphertexts physically stored on genuine
   provider before any archive stage, not an inferred "logical" size.
   Actual archive pack HTTP413 splitting, live gate4→5 activation,
   exact offline logical+map+archive+Catalog/target backup verification,
   temporary synthetic old ancestor and Catalog quarantine with complete
   independent recovery, then all archive originals restored. No actual
   deletion in this large descriptor stress fixture; actual large payload
   original-ancestry reclaim is a distinct test.

Profiles use standalone optimized integration executables linked directly
against exact prior release dependency fingerprints, with current
litshop-sync crate opt-level=3 and final thin LTO. They are not the final
native app executable or an equivalent Zotero benchmark. RSS is Linux
client process VmHWM (including fixture construction), excluding distinct
WsgiDAV server process and OS cache. Dev exact Cargo-built regression
separately verifies full default existing integration matrix.

## Known remaining cost and principled future optimization

Large append-only metadata history requires proof of EVERY historical
file digest. The existing walk rehashes each distinct full file descriptor;
despite same original chunks, a 2-container bounded cache can revisit large
verified containers for multiple older append prefixes. Do not claim
aggregate proof is cheap, or skip exact ancestor digests/validators for
speed. In a subsequent wave a narrowly safe optimization can record
per-operation exact CompactionObjectId identity hashes, prefix end
offsets and SHA256 digest of the COMPLETE verified prefix at every
validated segmented appendable-file chunk boundary. When walking an
older file, require its entire ordered original chunk identity+length
prefix matches this verified prefix and exact full expected file hash
equals the recorded boundary hash. Any disagreement, non-append path,
changed layout, unsupported version, unknown prior proof or selected
restore output falls back to full verification/read. Current selected
restore still writes complete bytes, not only suffix; operation-scoped
proof never persisted as unchecked ready/cache state. Keep exact object
inventory closure and source validators. This would reduce repeated
network fetch/full digest work without claiming same ETag alone proves
bytes or requiring all manifests resident. Validate with corrupt
same-ETag chunk, different logical file, non-prefix edit, stale head,
distinct historical file lengths and offline backup/restore fault tests.

Similarly large archive source reclamation's conservative fresh current
archive+target verification for each exact DELETE is intentionally
expensive (especially hundreds of archived page paths). Any future
optimization needs equivalent authenticated bounded immutable-object
proof scoped to actual provider lock/lease and source intent; do not
replace it with HEAD-only or stale digest. No claim of actual >100MB
archive-source deletion here. Reducing physical bytes as well as file
counts and retiring older archive/target/current map objects requires
a distinct authenticated format/proof/backup migration; no permission
in the old-ancestor original duplicate reclaim plan.

Measured checkpoint (not final completion claim): dev 37/37 HTTP and
9/9 unit PASS. Actual large metadata provider accepted adaptive 32MiB
ciphertext after 67,108,904B HTTP413 under a synthetic 45MiB effective cap
with upper100,000,000B limit. Actual eligible compaction data
115,355,135B, three legacy containers; typed metadata payload
115,343,392B. Live gate5 activated, 13 archived old root/page sources
32,937B (not the 115MB payload). Offline complete backup creation/full
verification 85.86s, logical ciphertext116,422,369B and physical evidence
115,488,052B, actual local footprint68 files/231,929,231B; client
VmHWM199,020KiB. Separate descriptor stress produced real
116,407,445B old-root/page ciphertext over93 sources, 3600 exact
synthetic metadata chunks, six mapped generations. Genuine archive
stage 65.61s: actual HTTP413 at66,430,242B and49,977,283B,
4 adaptive packs plus index116,461,998B, client VmHWM316,980KiB.
Final complete results, if available, are in （external validation archive）

Further measured checkpoint: actual >115MB payload old-source reclaim
completed in134.03s: prearchive49 files/231,843,446B, stage51/231,892,742,
gate5 56/231,907,273, actual reclaimed44/231,874,635. Exactly13 old
ancestor originals32,937B removed, retained ledger299B. Net five fewer
actual physical files including all overhead, 31,189 more physical
bytes vs prearchive. No-Catalog and complete backup all-revision restore
still running at this checkpoint. True >116MB archive gate5 and full
independent backup verification completed: actual physical evidence
279,607,445B across142 files, 149.83s, client RSS325,280KiB; seven map
generations. Temporary old ancestors/Catalog quarantine and full
provider-unavailable independent recovery still running at checkpoint.

Final genuine descriptor-archive profile PASS1/1 (496.06s). Actual
116,407,445B old root/page ciphertext, 93 original paths, 4 bounded
packs plus index worth116,461,998B; archive stage65.61s, complete
physical backup evidence279,607,445B/142 files and verify149.83s.
After live gate5, all93 old originals quarantined temporarily on
disposable provider, genuine current/old map ancestry and exact
Catalog/no-Catalog source proof. All originals subsequently restored.
Entire provider physically unavailable while independent encrypted
backup verified and restored exact synthetic logical source with
3600 metadata segments; offline verification+restore9.38s. Seven map
generations, one synthetic logical revision. Final client VmHWM
354,428KiB. No >100MB archive-source DELETE in this stress profile,
no net production file or byte reduction claimed for this fixture.
The separately measured >115MB payload old-map reclaim is distinct.

Final genuine large typed metadata payload profile PASS1/1
718.41s. Actual metadata115,343,392B (not media), eligible
compaction115,355,135B; >100MB logical backup116,422,369B,
physical evidence115,488,052B, backup footprint231,929,231B
(68 files), full creation and verification85.86s. Actual old
map/page duplicate reclaim134.03s, all old-source intent/proof checks
preserved. Physical unit before archive49/231,843,446B,
stage51/231,892,742, gate5 56/231,907,273, actual reclaimed
44/231,874,635: five fewer files including all archive/activation/
ledger overhead, 31,189 more bytes than prearchive. All seven actual
typed transport revisions independently restored and rehashed with
Catalog absent54.58s; full independent encrypted backup verify and
restore EVERY revision with entire genuine provider physically
unavailable108.54s. Client VmHWM199,020KiB. Separate historic archive
ciphertext only32,937B in this payload profile. No claim of app-level
Zotero speed or memory ratio; both actual optimized standalone fixtures
retained exact source and all history under strict existing proofs.
