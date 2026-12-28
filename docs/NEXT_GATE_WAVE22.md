# Wave22: Plaintext WebDAV default, compact preferences, exact compatibility

User latest: buttons too long, settings layout ugly, encryption not needed
now. New libraries default explicit no-key plaintext WebDAV; existing
encrypted format remains readable/usable without downgrade or implicit
conversion. HTTPS/auth credentials still supported. No claim encrypted
at-rest in plaintext or cryptographic authenticity of public SHA proof.
No secret in default settings UI.

## B transport
Separate typed wire mode (existing encrypted bytes/keys/API retained).
Public library identity, versioned canonical marker under separate plaintext
namespace; explicit create only after authenticated WebDAV listing verifies
empty/new, conditional marker creation, no auto creation on inspect/open,
no adoption from encrypted collection. Plain content remains unencrypted,
distinct magic/format and domain-separated exact SHA256 over context,
length and bytes; preserve strong ETag/length/digest/immutable generations
and per-unit content, adaptive64MiB, locking/journal/retry/recovery, no
Catalog rebuild from authority, no global CAS. SHA is integrity, not
authenticity against malicious provider. Never silently downgrade, convert,
or delete user data. Same synthetic genuine WebDAV old encrypted and new
plaintext actual tests, interruption/413/lock/history/remote-only recovery.
Root/native CLI explicit typed mode; existing encrypted API continues.

## D compact Zotero-like settings
Actual main now familiar menu/tab/tree/table/inspector and concise labels.
Settings should look like standard compact desktop preferences, not
full-width cards: centered ~800×615, short left categories, aligned
field labels+inputs, compact secondary buttons; mere background explanation
on tooltip/help. Sync connection/status/preview/transfer/active conflict,
Backup & Recovery own restore/history/index/reset/maintenance, no repeats.
New unencrypted library standard mode only address/user/password/chunk
settings, no secret key or Generate/Copy actions. Existing encrypted mode
explicit compatibility; show needed secret fields only then. No fake no-key
mode before backend. Keep exact confirmation for destructive operations.
Real native screenshots, not mockup; actual Zotero official main reference,
reader/settings reference still incomplete. Prioritize actual UI alignment.

## A native performance
Wave20 exact paired optimized 10k v19 median14.540s vs v20 15.114s
(0.962x slight regression), all exact full metadata/backup/only-units
restore. Investigate phase detail; compare new-only writer controlled flag;
optimize source-only rebuild with bounded prepared postings/transaction
batch exact closure, avoid existing edit path change, compare same host
only after builds/test stop. Do not relax durable authority proofs.
