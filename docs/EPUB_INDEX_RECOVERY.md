# Native EPUB full-text recovery and projection (Wave10)

EPUB chapter text derives from exact immutable native attachment, no PDF
page cache, temporary GUI state or network dependencies. Pure Rust
litshop-publication leaf shared by reader and Core. Check native regular path,
committed attachment SHA256 and size before and after extraction, even
on parser failure. No source modification. EPUB MIME or extension selects
parser, never decode ZIP bytes as plain text.

Chapter row SearchKind::EpubChapter / epub_chapter, source ID
{attachment_uuid}:v{version}:c{one_based_chapter}, attachment ID, page=None,
actual authored chapter text and typed anchor
{kind:"epub_chapter",attachment_version,attachment_sha256,chapter,path}.
GUI verifies exact attachment identity/version/hash and chapter path;
no invented PDF page or silent version remap. Feed same folded/FTS/trigram
projection and advanced query kind filtering. Aggregate 4MiB text/path/
record budget across text attachments and EPUB; 5000 chapters and 128MiB
uncompressed markup attempted aggregate per unit. Leaf ZIP preflight and
bounded extraction stops before malformed/oversize chapter, no truncated
chapter passed off as complete. If parser error lacks cost receipt, stop
subsequent EPUB parsing for this unit. Explicit warnings for incomplete
derived text.

Disposable schema v7 additive migration: v5/v6 old complete units WITH
attachment documents marked pending (conservative superset; no filename
guess), generation dirty/pending and optional certificate invalidated.
No-attachment projection rows and generation unchanged if unaffected.
Normal full refresh or staged completion reprojects affected authoritative
units. New read-only reader refuses old projection and rebuilds transiently
from native source rather than silently missing chapters. Old app fails
closed on newer disposable schema; authoritative unit/.lit format
unchanged. SQLite deletion and independent .lit import recover chapter
index from original source without renderer. Explicit force rebuild never
retains old rows; experimental next-revision reuse checks prior exact
attachment/version/hash/chapter/path anchor, canonical body/folded and FTS
membership; uncertain previous state full fallback.

IndexStatus.complete false on dirty/pending or actual persisted warnings;
GUI scheduler only steps pending>0, degraded banner rather than infinite
retry on permanent parser or budget limitation. Search can return other
healthy rows/completed chapters, negative proof disabled during warnings.
Exact verified source but parser/budget limitation structured warning:
<unit_uuid> [verified-derived-epub] <attachment_uuid>: reason. Source
mismatch/unreadable is blocking, not derived-only. A budget-only skip
still verifies attachment bytes before marking derived limitation.

Library::list_authoritative_unit_ids_for_recovery independently inspects
canonical ordinary native unit directories and exact head manifest (incl
tombstones), not disposable projection. Callers verify media/history
inventory separately. Invalid head, symlink, canonical non-directory
fail closed. Library::projection_has_only_verified_derived_epub_warnings
true only actual clean generation pending0 and ALL nonempty warnings
strict structured verified-derived tag/canonical UUIDs. Existing
list_unit_ids permits this narrow degraded text case ONLY when exact
indexed IDs equal independently inspected native IDs; normal no-warning
fast path unchanged; all other warning/dirty/pending/missing native
identity blocks. Sync adapter still verifies each immutable inventory.

Actual native Core tests: valid EPUB two chapters Latin+CJK exact
source/anchor version/hash/path/page=None, original bytes preserved,
independent .lit import and force rebuild, v6 selective pending migration
with unaffected plain unit rowid preserved, old read-only actual fallback.
Malformed verified-source EPUB degrades text but permits exact authority
IDs and independent recovery of other healthy unit; missing authority
directory refuses sync, source tamper blocks and restore recovers. Tests
use valid real ZIP with actual source attachment, not synthetic SQL-only
chapter rows. Official Core full standard 22/22 (+2 existing ignored).
