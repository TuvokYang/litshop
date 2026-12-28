# Wave15 restricted integration search and derived public metadata

The native local app retains its complete metadata/FTS search. An external
read grant must not infer omitted metadata or credential URLs from result
membership. Wave15 initially implemented an existing-projection-only
`LibraryReader::search_page_non_metadata` which filters native source kinds
before FTS/trigram/literal mode probes and source-wide continuation
matching, never uses the raw metadata row, and bypasses whole-library gram
certificates. It neither changes local search nor falls back to an
unscoped transient extraction. Actual restricted_search native test
passed, including exact hidden-field FTS collision which cannot suppress
a valid source substring hit.

For efficient whole-library visible metadata matching, v11 adds optional
derived public rows inside the existing SQLite projection. Each item
contains an array of individually lowercased allowed fields (title,
creators, tags, DOI/date/publication/item type, sanitized HTTP(S) URL,
abstract), and a distinct collection-key array. No arbitrary extras,
relations or raw serialized metadata. Each Unicode Rust-lowercased query
term must be a literal substring of an individual visible field (AND
across fields, never a match across artificial separators). Collection
keys are filtered before matching if an explicit permitted key list is
supplied. The shared URL sanitizer rejects userinfo/local URLs/control
characters and known decoded credential query/fragment names, consistent
with the MCP output projection. User-provided arbitrary content in an
allowed public field is not classified as hidden solely by its text.

Migration v10→v11 does not reproject source docs, page caches, semantic
tasks or plaintext cursors. A one-time authoritative backfill compares
each active item revision/title/manifest SHA with its actual current
native head and constructs only public fields. All native projection
writes maintain their corresponding public row in the same transaction;
dirty readiness triggers prevent normal SQL tampering from being treated
as a complete public projection. Query checks public row closure and
revalidates returned candidates against exact current native revision,
digest and recomputed public payload, not a hash-only assertion. Explicit
index verification checks all public payloads against authority. The
public index can be reconstructed from independent .lit units because it
is strictly local derived data. Failure disables this optional index
without replacing raw native app search; integration caller may use its
existing safe authoritative scan, never raw hidden metadata fallback.

This is result membership isolation, not a constant-time guarantee for a
shared source FTS index. Collection field filtering alone is not item
authorization. MCP uses optimized public metadata only for whole-library
grants this wave; scoped grants keep the existing reviewed approved-ID
scan and live membership recheck before loading/releasing item data.
Candidate release always independently rechecks current revision and
scope. A future optimized scoped query needs an exact approved-ID
prefilter as well as live membership/collection visibility.

Bounded limits: public payload <=64MiB per item, collection key argument
<=2MiB JSON, query <=4096 bytes/32 terms, page <=1000 items. Optional
projection unavailable if bounds or integrity proof fail; do not
silently truncate visible fields. One-time migration cost is separate
from primary projection's fast-path diagnostics. No universal 10x or
privacy timing guarantee is claimed.

Actual v11 targeted native tests passed 2/2, including complete visible field
AND, decoded credential URL omissions, scoped collection-field exclusion,
transactional readiness after tampering, forged payload/digest/ready
candidate rejected by exact authoritative recheck, and v10 additive
backfill with exact semantic/PDF rowids and pending cursors unchanged.
The v11 full lib binary also passed 34/34 (+2 ignored) before the last
small indexed-only list wrapper; final aggregate rebuild verifies that
wrapper. Raw logs and final source checksums in `（external validation archive）`.
