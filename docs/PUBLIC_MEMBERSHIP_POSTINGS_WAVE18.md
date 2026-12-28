# Wave18 sealed exact collection membership postings

Scope authorization still requires the immutable approved unit-ID snapshot
intersected with current exact live collection keys and current authoritative
manifest verification. A new disposable public metadata index stores only the
distinct raw collection membership relation:

```sql
CREATE TABLE public_metadata_membership(
  raw_key TEXT COLLATE BINARY NOT NULL,
  unit_id TEXT COLLATE BINARY NOT NULL,
  PRIMARY KEY(raw_key,unit_id)
) WITHOUT ROWID;
CREATE INDEX public_metadata_membership_by_unit
ON public_metadata_membership(unit_id,raw_key);
```

No folded facets, similarity, inferred paths or unstable item row IDs. The
relation contains the exact native raw string, including case/Unicode spelling,
and canonical native unit UUID. A duplicate membership key contributes only
one posting. This is disposable indexed metadata, never remote authority or a
new file in the literature unit.

## Mutation seal, migration and recovery

The membership relation changes in the existing public metadata transaction.
Triggers for INSERT/UPDATE/DELETE invalidate readiness and record both old
and new touched unit IDs during authorized transactions. Unchanged raw
collection JSON retains its posting set, even when unrelated title/metadata
or notes change. Unit deletion removes all its membership postings before
removing public projection identity. No rowid reuse can inherit membership.
Before reseal, exact touched closure checks both directions: every raw
collection JSON key must have its exact posting, and every posting must
refer to a current public item with that exact raw key. Orphans fail.
The full backfill and explicit verify check the same bidirectional full
closure, then existing authoritative manifest/payload/digest/gram checks.
Missing schema objects or schema cookie changes invalidate readiness;
normal direct SQL posting tampering is not treated as an authorized edit.

Schema13 migration is additive with respect to authority, full-text and
source coverage: it recreates only versioned disposable public metadata
tables and performs the existing exact native-authority public backfill.
It deliberately does not trust an old derived index to certify a new
membership relation. Current v12 PDF/semantic task IDs, current revisions,
raw source files, full-text row IDs and receipts stay unchanged. Old
schemas preserve existing migration behavior. Dirty, failed or unavailable
public projection remains unavailable for restricted query, not a certificate
of absent membership. As before, this is an application-owned disposable
index seal, not cryptographic authentication against arbitrary coordinated
rewriting of DB schema and readiness by a hostile database administrator.

## Read paths

- Native consent selects exact key-first postings via the primary key,
  deduplicates UUIDs, joins current item/revision/digest, enforces bounded
  count and streams only eligible candidates, each exact current manifest
  verified before any native approval can be proposed.
- Rare public metadata searches preserve the proven candidate-first byte-gram
  CROSS JOIN plan, intersect with approved IDs and use the reverse membership
  lookup per candidate. The exact per-field literal predicate remains, including
  scope-specific visible collection fields and all native result checks.
- Source-only search retains exact approved ID filtering and applies the
  same membership posting prefilter in every FTS/trigram/literal mode probe
  and resumed plaintext grouped query. An early empty result is valid only
  when the exact scoped set contains no rows of any supported non-metadata
  source kind, not because a tokenizer or global raw metadata query missed.
- Late batch witnesses precheck all expected IDs/current revisions and exact
  posting membership before reading any native candidate. Existing native
  manifest digest, current revision, live membership, fresh generation/root
  and independent MCP credential/audit/collection-definition gates remain.

No raw private metadata fallback, no arbitrary native file hydration, no
cached grant or hidden-source trust. Whole-library text selection does not
use membership as a filter; the new index may add writer cost, so actual
matched optimized measurements are required. Broad scoped query planner
changes beyond the exact membership predicate are deferred until measured.

## Actual evidence

Targeted native Core public tests PASS4/4, 4.76s unoptimized.
Exact distinct raw case and composed/decomposed Unicode keys, duplicate
members, unchanged note membership, approved/live intersection, raw
membership missing/forged direct SQL mutations, touched missing/orphan
reject reseal, transaction rollback, schema-trigger loss/recovery, moved
and deleted membership tested. The v10 then simulated v12 migration
retains exact pending PDF and semantic cursors, source row IDs, current
manifest and native membership. Existing scoped/unscoped literal exact
differential, private fields and gram query planner tests remain green.
See `（external validation archive）` for raw log and source hashes. End-to-end
optimized HTTP, scope consent, writer/storage overhead and genuine Zotero
comparison remain parent benchmark acceptance, not inferred from this test.

Exact current Core direct library suite PASS40/40, zero failures,
three benchmark-only ignored, 21.43s. Includes scoped generation-change
fault and unrelated corrupt private manifest, mixed PDF append,
semantic/UTF-8 continuation, OCR correction and independent recovery
regressions. Raw `lit-wave18-core-full.log`. This confirms current
Core correctness; final full workspace graph and optimized comparison
are separate parent acceptance.
