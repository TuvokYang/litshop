# Explicit key-free plaintext WebDAV
New plaintext libraries use a separate mode-specific child collection
`lit-plaintext-v1/` below the user-configured WebDAV base. The old encrypted
library layout remains unchanged and is never silently downgraded, converted,
copied or adopted. Opening an existing plaintext library reads only its
canonical bounded public marker `LIT-WIRE-V1.json` (version 1, mode plaintext,
random public library UUID). It does not initialize anything. Creation is
explicit, requires a positively acknowledged new MKCOL (not an existing
collection), bounded standards-based Depth:1 PROPFIND proof of the exact
empty collection, ordinary safe DAV conditional/lock capability probe in
that new collection, and conditional marker publication with readback.
Existing marker absent or ambiguous partial creation fails closed; re-open
a confirmed marker after a lost response, never adopt unknown files. No
legacy base data written by new mode.

No encryption key or password-like library secret is generated or requested.
The random library UUID is **public identity, not a secret**. Payloads
remain visibly plaintext at rest on the provider. A distinct 40-byte
framing prefix (8-byte magic + SHA256) preserves existing piece bounds;
SHA binds public library UUID, canonical context/path/index, length and
payload. This detects truncation, accidental corruption and cross-context
mix-ups; it is NOT cryptographic authenticity against a malicious provider
able to rewrite all public digests. Existing encrypted nonce/ciphertext/tag
wire and encrypted caller key-bytes remain unchanged. HTTPS still required
except disposable loopback tests; optional WebDAV basic credentials
unchanged. Historic path suffix .enc in the separate plaintext namespace
is an internal shared layout name, not proof of encryption.

A typed mode token and local client constructor require exact current
marker on actual operations; no wrong-mode fallback. Plaintext frames
and encrypted frames decode only in their selected mode. Existing
optimistic strong ETag/CAS, strict locks, immutable generations,
adaptive64MiB pieces, full file SHA, independent directory history,
Catalog optional pin, reviewed backup and reclaim, offline restore and
journal recovery semantics remain. The same independent per-unit
authority can be discovered without a library Catalog. The public token
is persisted only as identity in plaintext backups (`LIT-WIRE-V1.json`)
and decoded locally by `PlaintextKey::from_backup`; no server, encryption
key, or remembered token required for offline verification/restore.
Encrypted backups remain unchanged. Temporary verification scratch in
plaintext mode contains already-clear wire data, private bounded anonymous
handle, not durable or shared across operations.

Public API: `WireKey` sealed trait, old `[u8;32]` or explicit
`WireEncoding::{Encrypted,Plaintext}`; `PlaintextKey` public identifier;
`DavClient::open_plaintext`, explicit `create_plaintext`, local
`for_plaintext` with stored token and subsequent mode checks;
generic `SyncOptions<K= [u8;32]>` preserving old literal/new callers and
`SyncOptions::plaintext(token)`. No wire migration or automatic
encrypted compatibility fallback.

## Actual genuine provider evidence
Final exact locked Linux sync leaf compile PASS, plus 14 ordinary unit
tests including visible unencrypted frame, exact context/UUID binding,
different mode refusal, same-size tamper and truncation. Frozen
production source manifest SHA256
`80fee757459e7742a4ad1d91a5855ae4fe07e8a93977749a842b97d080e4f5a5`.

* Genuine isolated WsgiDAV4.4.1/Cheroot11.1.2 final plaintext lifecycle
  PASS1/1 (22.54s, contended correctness): encrypted legacy parent exact
  bytes unchanged; open missing did not create, explicit create once,
  reopen public marker, duplicate create rejected. Raw server immutable
  original media bytes visible after the 40-byte SHA header. Opposite
  mode, changed marker, damaged payload refused. Six exact independent
  typed revisions and Catalog/no-Catalog restore. Existing separate
  reviewed exact duplicate-only archive reclaim removed 18 old
  map/page copies only after complete independent verified backup.
  Entire provider physically unavailable, public backup marker read
  locally and all six revisions verified/restored without encryption
  key or server.
* Genuine isolated WsgiDAV plaintext default64MiB adaptive cap test
  PASS1/1 (8.80s, contended correctness): 17MiB clear source, actual
  10MiB provider cap, HTTP413 at17,825,832B twice and16,777,256B once;
  accepted8,388,648B piece, three exact8MiB-bounded framed pieces,
  raw server clear bytes independently checked against original slices.
  Fresh peer with public marker only, no Catalog, direct discovery and
  independent exact whole media/metadata restoration.
* Final plaintext API does not imply all other application features
  are plaintext-safe or all 14 product gates complete. Existing
  encrypted regression executed separately, and final native UI/CLI
  workflows need their own actual evidence. No benchmark speed claim.
  No user server, existing encrypted remote modification or data
  disclosure; both generated test providers cleaned.

Raw logs/source fingerprints in `（external validation archive）`.

Final ordinary encrypted-mode HTTP regression38/38 PASS (27 opt-in
ignored, both new plaintext opt-ins actually executed separately above).
First shared-target regression run hit three subprocess spawn ENOENT
when Cargo replaced the executable during test execution; all35 other
tests passed. Re-link against exact final Cargo dependency fingerprints
to an immutable separate test executable, complete actual rerun38/38
PASS338.72s, including process kill, fault, old encrypted recovery and
reviewed maintenance. No encrypted regression observed and no production
change to address the test-run infrastructure issue. All private
synthetic fixture roots removed. Source manifest80fee757… verified.
