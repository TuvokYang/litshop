# Portable retention-step journal candidate (research only)

This is the next bounded experiment on the independent reversible-operations
branch. It uses the existing `host::Binding`, `host::VersionRef`,
`host::Change`, filesystem identity / stamp contracts, original SHA helper
and the shared retained-slot classifier extracted without altering the
old state-mapping assertions.

It is **not** installed in the existing Engine, SQLite product journal
parser, any application RPC or writable workspace. There are no OS
publication syscalls, file opens, mounts, subprocesses, native/MXC
executors, or automatic artifact cleanup. The isolated fixture's
`sqlite3 :memory:` database models the future *single* journal for this
candidate. It is **not** a second log for an existing workspace, and no
current Engine may consume these experimental frame tags. All namespace,
file-layout, metadata/sync, current-owner facts are synthetic bounded
fixture input; a portable passing test is not a real host grant.

## One operation and one prefix

Version 1 candidate frames have a distinct magic, bounded canonical bytes,
sequence and previous-frame SHA-256. Known tagged bodies only:

- **Genesis**: one exact workspace/subject, synthetic physical root and
  explicitly protected initial objects/immutable refs. Ordinary results
  aren't inferred from paths.
- **Prepared**: one new host-reviewed request and operation at current
  generation and prefix; immutable origin + review/plan digest; sorted
  exact changes, protected prior/post version refs, live/stage/retained
  slot identities, independently staged object, exact Before layout and
  synthetic sync evidence. Existing tracked files must match the exact
  last live physical object, including ctime, prior version and revision.
  The candidate refuses unrelated path aliases and foreign volume/stage
  identities. Only explicit reviewed pre-existing edits/deletes or explicit
  protected creation can add an untracked path. OrdinaryOutput is rejected.
- **ObservedStep**: original request/operation, exact reviewed plan,
  prior path-step sequence, current recorded attempt and actual *synthetic*
  next layout; only immediate Before→After or Before→GapRetained→After.
  Sync receipt required. No generation, no new request or version.
- **RecoveryAdmission**: immutable original operation, separately reviewed
  fresh owner Binding/epoch/review, exact current prefix and all path-step
  witnesses; only exact current durable layout or its immediate next phase
  may be observed. For Gap→After the second move leaves the retained
  slot untouched, so its full exact durable Gap stamp/hash (including
  ctime) must remain unchanged. A newer owner cannot erase an earlier durably observed
  unacknowledged move. An already-observed next step may only record its
  exact receipt, not execute the simulated syscall again. The fixture's
  active-attempt token exists only in its current live connection; replay
  and SQLite backup cannot restore a live approval. Production would need
  a genuine independent owner/namespace/actor proof.
- **Held**: exact unknown, name-conflict or displaced foreign object
  observation remains attached to the pending operation; no overwrite,
  repair, auto-reversal, terminal, cleanup, generation advance or replayed
  grant.
- **Terminal**: every path already has its durable After step and exact
  unchanged current three-slot layout; only this frame updates the original
  generation/heads and closes its pending operation. Frozen plan, recorded
  acting owner and terminal digest remain inspectable.

**Undo/Redo** is an independent reviewed request in this same frame sequence,
not an unreviewed opposite syscall. It refers to the original Forward
operation/request and exact original terminal digest. It must use the
original immutable before/after version IDs in the correct direction, and
every affected current version, exact physical before object and per-path
revision must agree with the original's last effect. An unrelated later
request may advance generation, but a same-version ABA on any affected path
refuses reversal. Terminal of an Undo/Redo updates the original operation's
undo marker and last-effect generation without rewriting its immutable
plan, actor or original terminal digest.

Bounds: 16 paths per plan, 512 frames and 4 MiB logical encoded log in this
fixture. The reducer validates a draft and returns it only after the entire
transition; no partial rejected transition escapes. The actual SQLite fixture
uses one `frames` table plus one derived `head` row, canonical body and
digest chain checked by replay. `BEGIN IMMEDIATE`, exact head compare-and-
swap including prefix/sequence/generation/pending/last-operation and frame
insert occur in one transaction. An injected precommit failure rolls back
both rows; a lost reply **after actual SQLite COMMIT** is inspected by
replay, never a new producer run. SQLite backup to a separate in-memory
connection exercises logical reopen/replay and invalidates the live attempt;
it is not a crash/physical disk/power-loss proof.

## Targeted verification

`wte_retention_state_test` remains the previous shared pure layout tests.
`wte_retention_journal_test` is a standalone C++20 source target with the
existing explicit SQLite headers/library; CMake target included only when
those are supplied. No vendor download or external command inside either
test. Example with existing paths:

```
g++ -std=c++20 -O0 -g0 -Wall -Wextra -Wpedantic -Werror \
  -I"$EXISTING_SQLITE_INCLUDE" wte_retention_journal_test.cpp \
  "$EXISTING_SQLITE_LIB" -pthread -ldl -lm -o wte_retention_journal_test
./wte_retention_journal_test
g++ -std=c++20 -O0 -g0 -Wall -Wextra -Wpedantic -Werror \
  wte_retention_state_test.cpp -o wte_retention_state_test
./wte_retention_state_test
```

The new fixtures check real SQLite stale CAS/rollback/lost reply, exact
forward/gap/recovery/commit, denial of replayed old owner authority,
ordinary output exclusion, explicit editing/deletion of existing ordinary
output, immutable original/Undo/Redo provenance, same-ref revision ABA,
unknown displaced same-byte inode hold, canonical/trailing-byte
corruption and a **correctly rehashed but semantically illegal skipped
phase** inserted into an isolated candidate DB and refused by replay.
Windows/Darwin identities in the held test are synthetic only. Actual
native Windows/macOS namespace/handle/file mode/stream/fork, full dependency
transition code, original Engine protocol integration, physical fsync,
host admission, power loss and uncooperative writers remain separate
unfinished gates.

Exact initial source `215899530d6154e92850fc15b0f7719c9b9be7fb` strict GCC
C++20 `-O0 -g0 -Wall -Wextra -Wpedantic -Werror`, existing SQLite 3.46.0:
**8/8 actual PASS** (3 isolated SQLite candidate checks and 5 shared layout
classification checks). The exact retained-gap slot stamp follow-up adds
an explicit same-object/ctime-drift denial on owned and fresh recovery
paths; the exact final source `a0a1ff482d970648e70c5bd13535f9a7f1e98957` was
independently rebuilt with the same strict GCC C++20 and SQLite 3.46.0
and passed **8/8 actual** (including retained-slot stamp negatives on
owned and recovery paths). Do not advertise either as production support.
The separate [platform verification plan](PROTECTED_NAMESPACE_PUBLICATION.md)
does not activate any host backend.


## Capacity reservation before effects (Alpha.83, research only)

The isolated v1 candidate previously checked the current encoded frame against
512 frames / 4 MiB, but could accept a Prepared near the end without room for
later evidence. The reducer now checks a derived remaining receipt budget on
the complete draft of every append/replay. No extra journal/table, no pruning
of existing history, and no synthetic recovery grant. Actual v1 maxima are
unchanged. Conservative byte bounds are derived from the canonical encoder
(maximum-width fixed fields, present task, all layout slots present, 64-digit
hashes, actual number of path observations). At most two physical steps per
path, two separately reviewed recovery admissions per operation, plus both
terminal and held receipts are reserved before Prepared becomes visible.
Recording a step or fresh recovery consumes only that slot; terminal/held
end the reserve. A third recovery admission is explicitly refused and the
same durable pending state retained (never clear it, fabricate completion,
or revive an earlier owner after reopen). Current same actor can still record
actual allowed steps/terminal/held; after all live approvals are lost, inspect
the existing pending state without further effects. Infinite crash recovery,
log rollover, real disk preallocation/ENOSPC and a safe native publisher
remain separate unsolved problems. Logical encoded budget is not actual
SQLite file allocation or OS storage reservation.

Candidate tests use the same capacity predicate with smaller finite limits
in an isolated in-memory SQLite fixture to exercise the exact independent
frame/byte boundaries; canonical reduction also checks unchanged real v1
maxima on every append/replay. Capacity rejection occurs before insertion;
no changed head, no validly rehashed over-capacity replay. Separate branches
test SQL rollback, backup/readback, two fresh receipts, third denial,
no reconstructed live approval, and remaining durable terminal **or** held.
The exact amended source `7192f86dc08b822a82e0bc5905417856db8669da`
was independently compiled under strict GCC C++20 `-Werror`, linked with
actual SQLite 3.46.0, and executed: **10/10 PASS** (5 portable SQLite
receipt/capacity/recovery checks and 5 shared retention layout checks).
This includes independent exact frame/byte preflight, SQLite rollback,
backup/reopen, finite fresh reviews and reserved terminal/held receipts.
No real OS publication or power-loss guarantee is demonstrated. These are stricter
candidate admission/replay semantics, not a migration of any existing product
journal or authority. Previously admitted exhausting synthetic histories may
now be rejected rather than assigned fictional free capacity.


## Metadata commitment and immutable version ID (candidate v2)

The prior candidate compared content bytes and a native stamp but only
required that the logical VersionRef metadata digest be nonzero. It also
lacked a global replay-derived identity check for a version ID used later or
on another path. The standalone candidate now records an independently
observed **synthetic** supported-metadata digest in every present ordinary
Object. Exact/moved layout comparison (including retained slot, fresh
recovery and cleanup predicate) and logical VersionRef matching require
that commitment as well as the separate content SHA and native stamp.
The digest represents canonical accepted metadata excluding rename-volatile
ctime/location; real ACL/xattr/fork/ADS/link/flags capture and immutable
object storage must independently verify supported data on each OS or refuse.
No physical metadata capture, kernel or workspace operation is added.

Wire format explicitly bumped from v1 to v2, with separate v2 review digest
domains; v1 is rejected rather than reconstructed from source claims or
silently upgraded. This affects only the isolated research candidate, not
existing Engine/production journals or original protected files. The capacity
budget derives sizes from the amended encoder including both object hashes.
The same reducer derives an ID → complete VersionRef map by replaying Genesis
and durable Prepared (before/after refs); same ID is allowed only if full
content SHA, metadata digest, byte length and ID are exact. Held/pending and
completed/reversed history retain all prior bindings, logical reuse across
independent physical files remains possible; rejected drafts or SQL rollback
never publish a new ID binding. No second index store or new grant.

Added deterministic pure layout and SQLite v2 fixtures: identical bytes and
stamp with changed metadata, exact metadata-only change, forged stage/recovery/
terminal and rehashed frames, legacy wire refusal, unchanged registry after SQL
rollback, competing same-plan and historical same-ID refs differing in content/
metadata/size, exact immutable ref reuse, metadata Undo/Redo and same-ref ABA.
Exact source `5091d61c5603051ab4b4cc9c8a87e4b5eb1b2531` was independently
compiled with strict GCC C++20 `-Werror`, linked against actual SQLite 3.46.0
for the journal fixture, and both executables passed **13/13 actual**
(7 SQLite journal checks and 6 shared pure retention-layout checks). This
includes metadata-only change, same-byte metadata drift, immutable full-ref
identity, rollback/replay/legacy codec and metadata Undo/Redo/ABA fences;
it is not a real native metadata capture, filesystem or production proof.
