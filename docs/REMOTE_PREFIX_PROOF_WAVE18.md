# Wave18: operation-local exact historical metadata-prefix proof
A history walk normally visits the current authenticated manifest then its
exact contiguous parent chain. Historical append-only metadata units can
refer to identical original ciphertext chunks many times, although the
complete file descriptors (length, whole-file SHA, file-plan ID) differ.
The previous proof deduplicated only identical file descriptors. Its
repeated remote container access and local decryption/hash of large known
prefixes were observed costs.

For the five exact metadata pack paths only (`unit.meta`, `unit.head`,
`organization.meta`, `organization.head`, `organization.control`), and
only validated segmented file layouts, this change retains an operation-
local vector per path. Each boundary stores SHA-256 of the complete
canonical logical-object identity, cumulative end offset, SHA-256 of all
plaintext through the boundary. The identity binds exact retained
segment-plan ID, path, offset, index, length, plaintext digest, original
strong ETag (or complete direct locator including original container and
ciphertext identities). A receipt is published only after every original
ciphertext has actually been loaded and independently authenticated
(AEAD/AAD, expected length, plaintext hash), the ordinary logical
ciphertext identity inventory has been updated, and final file size and
SHA-256 have verified. The existing full-file proof and inventory are
not replaced. No receipt stores bytes or survives a single walk.

An older fully authenticated manifest may skip redundant chunk reads
only on exact equality of ordered identity digests and end offsets,
plus equality of its complete file SHA-256 and size at the recorded
boundary. A non-prefix layout, changed validator or origin/segment plan,
wrong historical digest, or unsupported/bounded-out layout falls back
to ordinary full verification. Selection for actual restoration bypasses
both duplicate-file and prefix skipping; it writes and independently
verifies the whole selected file. A subsequent operation reads and
verifies every distinct original logical object again; no persistent
trust or cross-operation validator cache. All manifests, catalog pins,
retention maps, archive, physical target and per-source reclaim proofs
still execute normally; the optimization does not change formats,
reclaim scope, actual conditional DELETE guards or recovery requirements.
Each of five exact paths holds at most 50,000 fixed-size boundaries;
memory bounded to ~18 MB of receipt data, no additional large contents.

Test evidence includes actual encrypted two-revision fixture and direct
locator, exact output and logical inventory, same-size corrupt ciphertext
and missing object in fresh operation, wrong whole historical SHA,
different exact identity with same plaintext. Existing HTTP real
fault/reclaim/restore matrix stays mandatory. The matched genuine
isolated WsgiDAV stress uses the Wave17 exact >115 MB synthetic typed
pack fixture, real HTTP413 at effective45MiB cap, 64MiB default and
full Catalog/no-Catalog/all-history online and independent provider-
absent offline restore. Standalone optimized before/after leaf harnesses
are not final app performance or official Zotero comparison. Full
fixture uses random IDs/nonces, so separately measure read-only exact
proof on the same final remote mapping and assert identical serialized
proof reports. No user remote or broader deletion.

## Actual matched genuine provider evidence
Both standalone optimized exact leaf harnesses PASS1/1 with identical
test source SHA256 `ff5a35d4d8e03a71e04c3f44468481d1a5e7882deef2a0671f0fb4f7c3300782`,
same WsgiDAV4.4.1/Cheroot11.1.2 and synthetic45MiB lower cap under
100,000,000B, same 115,343,392B typed metadata payload and seven
committed revisions, separate unchanged media, four bounded legacy
containers and two actual 413 responses. Each actual strict reclaim
deleted 13 old map/page originals only. Different random IDs/nonces
cause tiny metadata size differences. Both complete historical Catalog
and no-Catalog online and provider-physically-unavailable offline
verification and exact restore of every revision.

| Measurement | Wave17 leaf | Wave18 leaf |
|---|---:|---:|
| Total test wall seconds (contended) | 524.35 | 242.86 |
| Actual HTTP requests | 4429 | 3903 |
| GET count | 3812 | 3286 |
| GET response body bytes yielded by WSGI | 19,961,447,112 | 9,018,720,829 |
| Gate5 reached elapsed s | 228 | 93 |
| Independent backup+verified s | 66.43 | 27.29 |
| Strict reviewed original reclaim seconds | 72.07 | 49.53 |
| No-Catalog all 7 exact restore seconds | 46.17 | 26.87 |
| Provider physically absent offline all 7 seconds | 79.99 | 37.35 |
| Client peak VmHWM KiB | 199,956 | 190,920 |
| Physical prearchive/staged/gate5/postreclaim | 50/52/57/45 | 50/52/57/45 |
| Physical net bytes vs prearchive | +31,823 | +31,829 |

The most precise paired proof uses the exact same final physical remote
state, same provider, same key, same catalog and map chain. Read-only
retention output reports were byte-identical (SHA256
`658935ce01cd59d77f0c6e77501b3ff82371ae233ab35d11b1796f1dc488433c`).
125→92 GETs; 1,115,001,222→355,760,561B actual yielded GET bodies
(−68.09%); 19.282553→8.614773s (2.238× observed), client VmHWM
151,704→137,152KiB. Neither proof writes any remote object. The full
profile reduced response GET body bytes 54.82%, observed wall 2.159×.
These are specific standalone workload measurements including loopback
disk, AEAD/hash and contemporaneous build contention, not TCP wire
accounting or universal app speed. The separate previous-wave 116MB
old-root/page descriptor archive and its no-DELETE boundary are unchanged;
do not mislabel the 33,616B of old map/page ciphertext in this payload test
as >100MB old-map reclaim.

Exact build/test logs, binary/source fingerprints and fixture request
metrics in `（external validation archive）`. Warm Cargo compile PASS, all unit
11/11 and ordinary actual HTTP 37/37 PASS (25 opt-in ignored in ordinary
suite; matched large fixture executed separately). Owned fixture roots
cleaned; no user provider. Source freeze manifest SHA256
`84f4e541ab6ec0195208e62f17592350d56d9498b7983018b5f7a70dff5a0f88`.
