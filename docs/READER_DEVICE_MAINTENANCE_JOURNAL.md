# Device Reader maintenance ledger: durable journal adapter

This independent feature implements the `OwnedJournal` storage port used
by `reader_maintenance_ledger::Ledger`. No Reader worker, UI, provider
request, cache-control, timer or auto compaction is activated.

## Exact owner scope

Each logical Reader conversation uses the fixed device-local
`reader-maintenance-<conversation UUID>.sqlite3` file beside the existing
private Agent registry. It is not stored in a research/Agent workspace,
a document, archive or global model setting. The caller/model cannot
supply an arbitrary root or filename. A move-only 120-second owner
storage review pins the exact existing parent physical directory chain,
canonical spelling, leaf presence/identity and create-new vs reopen.
Creation requires the exact initial budget/source including known
prior spend (unknown stays blocked). An existing file cannot be
reinitialized, reset or substituted with a fresh zero budget. A missing
previous ledger is not silently re-created on reopen; an explicitly new
ledger still requires complete prior-cost evidence or remains blocked.
No directory is created implicitly. Initialization residue from a crash,
timeout or failed approval is never silently deleted/repaired.

The adapter rejects symlinks/reparse and ordinary-file/hard-link violations
supported by existing native platform helpers. Linux/Unix requires a
non-group/other-writable device root, owner-private files (0600 at
creation), file/directory fsync and the existing physical device/inode
identity helper. SQLite opens with NOFOLLOW, fixed path and physical
identity checked before/after open and during transactions. Before
opening an existing database read-write (which can recover a hot
rollback journal), verify the actual SQLite header application ID and
version. An interrupted/foreign header is unavailable, not adopted.
The two exact STRICT tables contain one opaque logical scope and
bounded sequence/previous hash/digest/canonical typed event bytes;
no triggers/views/foreign schema. Only UUIDs, opaque hashes,
integer currency amounts and state/timing metadata are stored, never
prompt, raw route/profile configuration, key, token or file contents.
The bounded record is checked before allocation: 8 KiB per row,
4,096 rows, 64 MiB database/sidecar size. A hash-valid but illegal
state transition, duplicate sequence, altered serialized bytes or
wrong source is denied on read and before append.

## Transaction and failure semantics

The single-file journal uses SQLite rollback mode DELETE and synchronous
FULL, no WAL/SHM adoption. Each write begins IMMEDIATE with a 150 ms busy
timeout on an off-UI owner lane, revalidates exact schema and entire
bounded legal chain, compares expected head/sequence, appends precisely
one typed canonical record, verifies unchanged physical binding before
COMMIT, then checks committed row digest and binding. No generic query
or provider tool is exposed. Two independent connections cannot both
win the same expected-head CAS. A pre-COMMIT mismatch or lock timeout
does not produce a committed row; observed rollback and same binding
give definite rejection. Commit attempted but not observed,
post-commit receipt/binding failure or uncertain rollback is Unknown and
freezes the current writer. Never retry or issue a provider admission
token on an unknown outcome.

Restart reopens only the exact logical scope, verifies the full journal
and reconstructs accounting without reissuing an old admission. Actual
unresolved Reserved/Admitted rows require the separate exact reviewed
reaped-worker recovery; admitted/uncertain consumes the full hold and
blocks further paid work. Unknown user-turn cost remains blocked.
Changing cap/currency/route does not reset the saved accounting.
The production provider writer still needs an actual accepted model
offer/rates/effective validity/TTL/usage, complete cumulative actual spend,
current exact source and actor proof, fresh quote plus durable reservation
and admission before contact. This storage module alone is not a send
permission or proof of an invoice. Record hash chain protects accidental
corruption and legal transitions, not an adversary with full same-user
device-storage modification and recomputed hashes.

The file/root checks are cooperative physical observations, not a kernel
handle-relative SQLite VFS sandbox; do not claim resistance to a hostile
concurrent pathname replacement or Windows physical crash certification.
Unix initial file and containing directory sync are explicit; Windows
uses existing platform file identity/reparse guards and SQLite FULL, but
actual Windows ACL, power-failure and physical process acceptance must be
tested separately. The bounded read of the full journal before CAS is
intentional fail-closed verification, not an unbounded provider loop.

## Acceptance source

`reader_device_journal::tests::` four actual disposable SQLite fixtures:
1. Create/reopen same exact source with settled spend; explicit denial, no
   hidden zero reset, wrong logical source, owner-private mode.
2. Two physical SQLite writer connections and stale-head CAS; actual
   externally held BEGIN IMMEDIATE times out boundedly with no new row,
   explicit new append after release.
3. Actual commit followed by fixture-only lost acknowledgement; writer
   reports Unknown, reopening sees one admitted row, exact reaped
   uncertain settlement charges full amount, no replay.
4. Physical parent replacement before creation leaves the replacement
   untouched; canonical correctly hashed but illegal event denied even
   on tampered persisted replay; foreign schema trigger rejected.

No actual commercial provider contact or native Reader maintenance timer
occurs. These are source acceptance fixtures, not a completed test run.
