# Verified host operation timeline (research only)

This increment exposes a bounded, chronological read projection from the
existing verified Engine/SQLite journal. It does not add an operation,
database table, persistent audit log, filesystem authority, or native
execution capability. The original journal frame formats (including
HostEnvelope schemas 1–4 and owner recovery) remain unchanged.

Each page contains at most 64 host rows and examines at most 256 existing
replayed events. A derived in-memory operation-to-request index is populated
when the same authoritative frames project their request states. Event
ordinals are positions in the existing replay event vector, **not journal
frame sequence numbers**. An unbound research/fixture event is not promoted
to an authorized host operation. An empty page may have a next cursor when
unbound rows were skipped within the scan budget.

The cursor is a private direct-host, read-only, weak instance witness and
head commitment (physical held journal root identity, current logical
journal size, generation, event count, operation counter, and exact reader
scope/actor/session/lease/epoch). It is expired by any appended frame, a
different owner scope, or reopened Engine; the authorized caller starts
again. This is not a portable serialized token, grant, or new journal.
The existing journal unchanged/owner guards bracket projection. An
in-memory projected-byte watermark and pending/incomplete latch bracket
the original frame append and the end of its replay projection, including
recovery actor insertion. If successful durable append is followed by a
local projection failure, later operations cannot silently skip that event;
reading the incomplete timeline is denied until complete verified replay.
This is a read fence, not a second journal or a new commit decision. No new
version/bytes, relative/absolute path, user contents, credentials or
provider prompt are included in the row. A caller may separately inspect
an exact original request via the existing typed authority.

Every row identifies the original durable request and its original binding,
the binding recorded for that particular event, the actual operation ID,
time, before/current generation, event phase, and the latest state of that
request at this exact read head. Recovery admission is the exact actor
from the original recovery frame, separately from the immutable original
request; the later terminal preserves the original journal actor. These
are recorded actor identities, not a claim that every syscall was issued
by that actor. Undo/Redo point to the exact original operation, not a
new copy of its version data.

A PREPARED row shows **reviewed** create/modify/delete counts only. A
COMMITTED row shows **published** effect counts derived from actual
verified delta receipts. Recovery admission, held, conflict, storage
failure and no-file-effect checkpoint rows have no published counts.
TransportUnknown remains a client response, not a fictional durable
terminal; replay/inspect sees the actual committed or pending row.
An ordinary new output (including a private generated result) is not
promoted to the reversible history. A later separately reviewed edit or
delete of an existing ordinary result may retain its real before image.
Conversation-only/no-effect checkpoints have no new file generation or
versions.

## Acceptance command

On a Linux controlled fixture with the existing explicitly available
SQLite header/library, use the existing standalone CMake target or its
same C++20 fixture entry:

```
wte_fixture --host-timeline-sqlite
```

The added cases exercise the real existing Host Bridge/Engine/SQLite path:
edit, reviewed existing result deletion, no-effect checkpoint, ordinary
output retention, exact Undo/Redo, bounded pages, stale/foreign/revoked
reader, read-only state verification, and reopen. A separate controlled
child exits at actual PREPARED, then one fresh owner admission is revoked
before publication; a second reviewed owner completes the same original
operation. The timeline must preserve both actual admission actors, hold
state and original terminal exactly after SQLite replay.

This does not close the existing protected-namespace publication gate:
the actual first fixture publication/recovery still uses the legacy
controlled research engine, not arbitrary shared workspace writes or
native/MXC process isolation. No unapproved mounts, external workload,
filesystem rollback or production/dev integration. Native Windows/macOS,
actual power-loss durability, and hostile same-user concurrent writers
remain outside this acceptance.

## Actual source and acceptance evidence

Exact source `4725b7c966c4cfa7776653fc46f96244068fa411` compiled
under strict GCC C++20 `-O0 -g0 -Wall -Wextra -Wpedantic -Werror`
with the existing bundled SQLite runtime 3.46.0. Actual isolated fixture
results **19/19 PASS** across `--host-timeline-sqlite`,
`--typed-host-driver-sqlite`, `--host-owner-recovery-sqlite`,
`--typed-view-bridge-sqlite`, and `--host-no-effect-sqlite`:
bounded chronological actor/action/state, explicit recovery identity,
verified existing-result deletion and reversal, ordinary result exclusion,
actual shared lower/copy-up (18 bytes in the controlled typed-view fixture),
no-effect and lost-response behavior, exact origin and replay.

The follow-up watermark case deliberately interrupts only the **local
terminal event projection after the actual SQLite terminal committed**.
It checks the durable generation/frame/request state independently,
requires a transport-unknown response and refuses the incomplete live
timeline; complete reopen/replay must recover the original single terminal,
without producer replay, extra versions or ordinary output changes.
Actual follow-up acceptance is recorded separately after it runs.
