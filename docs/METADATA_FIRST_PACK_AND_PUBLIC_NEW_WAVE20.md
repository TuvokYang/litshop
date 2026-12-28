# Wave20 new-only first packed stage and exact public posting insert

The metadata-only batch path now writes its complete initial frame and head
directly using CREATE_NEW on an unpublished private stage. The normal existing
pack appender and new stage share the same canonical frame encoder: exact
relative logical record bytes, record hashes, codec choice, frame header,
footer, SHA256, receipt and chain origin. The planned manifest bytes are reused
without reserialization. The complete metadata file is synced before its
receipt file is created/synced, then stage directory and ordinary child
directories synced. No existing files are rewritten. The previous immutable
explicit receipt, durable dirty intent, all independent unit renames, both
parent directory syncs, one clean projection commit and marker, completion
receipt remain unchanged.

Published new units are now proved from a bounded fresh request-local
verified packed snapshot: exactly one revision and two permitted logical
records, exact physical file committed lengths (no unpublished tails),
validated header and raw initial manifest digest and identity. The operation
retains this proof even if global cache hints are evicted. Ordinary signature
construction may use a hint from this fresh snapshot but must match its actual
verified signature before projection. No unverified memory is relied on as
published evidence. Existing historical retry uses its prior exact fresh
proof, with no replay of subsequent edits.

New-only public projection rows use plain INSERT RETURNING actual SQLite
rowid, not prior SELECT / UPSERT / SELECT. Indexed reverse checks refuse
existing ID and orphan gram/fallback/member postings before insertion.
Ordinary replacement/update continues the previous exact writer. Cold new
projection and relational new-row batches use this path; same enclosing
transaction, public touched/closure seal, negative proof and both FTS writers.
For controlled A/B only, setting LIT_INDEX_PUBLIC_NEW=0 selects the old
writer. No multi-row public posting batch or schema change in this work.
The default must be assessed on actual matched import/source-only rebuild,
not assumed faster.

Actual full Core native suite PASS52/52, zero failures, four benchmark-only
ignored, 12.91 seconds. Tests compare both physical unit.meta and unit.head
byte-for-byte against the old ordinary path for identical deterministic UUID;
later native note and standalone .lit independent recovery verified. Fault
before initial receipt/truncated head and refusal to overwrite incomplete
stage tested, all five real process-kill/dirty-scope/retry/tombstone/history
regressions pass. New public insert collision/orphan rollback and exact
rebuild proof tested, existing public/hidden metadata/source scope/OCR/PDF/
semantic/backlink tests pass. Raw log and source hashes in （external validation archive）
No stable performance ratio is claimed from these correctness tests.

## Follow-up bounded opt-in public-only batch
The first quiet exact matched 10k import comparison did not show a stable
overall gain: Wave19 13.450/15.631s median14.540s, Wave20 14.010/16.217s
median15.114s (0.962x), with complete same metadata/backup/unit-only
reconstruction. Do not claim regression removed until actual repeat.

A separate contended optimized diagnostic uses immutable Wave19/Wave20
binaries, exactly 1,000 generated native RIS units and exact ordered title
oracle. One run each, phase sums in milliseconds:
- Wave19 stage675.354, prepare140.685, SQL484.622 (FTS66.608), seal135.273.
- Wave20 scalar new stage130.590, prepare125.700, SQL304.218 (FTS38.501), seal60.071.
- Wave20 old-public selection env0 stage159.322, prepare157.300, SQL434.425
  (FTS48.294), seal255.222.
Host contention and large seal variation prevent comparative attribution.
Raw phase records, binary hashes, generator and oracle are archived at
`（external validation archive）`.

The follow-up optional `LIT_INDEX_PUBLIC_BATCH=1` queues only newly projected
public rows inside the existing projection transaction and FTS batching
lifetime; it is independent of the regular relational opt-in. A bounded
64-row/4MiB conservative charge covers serialized payload, gram pairs and
membership buffers. Larger payloads use the existing scalar bounded path.
Each queued payload decodes visible fields and raw collection keys once,
derives the same exact per-field necessary byte grams and exact distinct
raw keys. One plain multirow INSERT RETURNING maps actual returned UUIDs to
rowids, verifies exact cardinality and uniqueness, then checks orphan gram,
fallback and membership rows before any posting insert. Sorted pairs are
written in ≤256-row chunks, exact insertion counts checked. All queued rows
flush before FTS flush and projection seal, including metadata-only partial
completion with no FTS rows. Existing replacement/history/source receipts,
public touched closure, negative proof and independent authoritative checks
stay unchanged. No schema change and no deferred readiness publication.
Setting LIT_INDEX_PUBLIC_NEW=0 retains old scalar path, disabling this queue.
Default remains OFF until actual quiet equivalent 1k/10k source-only and
import benchmark.

Actual opt-in complete Core suite PASS53/53, zero failures, four benchmark-
only ignored, 15.75s. Includes real bounded64 native import exact scoped
Unicode/CJK/raw-key membership, bad ID/orphan rollback and independent
full rebuild, all five true process-kill checkpoints, existing backlink,
PDF/semantic/OCR/source/recovery and restricted search proof. No timed
new-batch performance sample claimed while builds active.
Exact same direct default Core graph also PASS53/53, zero failure,
4 benchmark-only ignored, 20.03s (the option-specific test is a no-op
without explicit enable; enabled evidence above exercises it).
