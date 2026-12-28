# Reviewed native bibliographic field editing (development)

Imported reference metadata and opaque source fields are preserved as
native literature-unit authority. Native canonical bibliographic edits
must control the effective CSL/BibTeX/RIS projection; a historical
`csl_json` field or legacy alias cannot silently resurrect a field the
operator has explicitly cleared.

The typed GUI/editor and CLI share these 14 editable values: volume,
issue, page, edition, publisher, publisher_place, isbn, issn, language,
pmid, arxiv, short_title, journal_abbreviation and citation_key.
Native field validation is bounded and batch atomic. Omit a key to keep
it unchanged; set it to JSON null to explicitly clear only that field.
Previous raw source data and native historical revisions are retained.
Book publisher and native publication authority are coherently mapped;
journal/container title is not accidentally overwritten by a publisher
edit. No raw imported metadata is exposed through a remotely scoped
plugin or public search projection simply because it is retained.

Example (only local native data):

```sh
litshop --library LIB bibliographic-fields UNIT
# patch.json contains: {"volume":"12","issue":null,"page":"101-109"}
litshop --library LIB bibliographic-preview UNIT patch.json > reviewed.json
litshop --library LIB metadata-apply reviewed.json --confirm
litshop --library LIB cite UNIT --format csl-json
```

Inspect the exact before/after local metadata review before applying. It
contains the complete selected local metadata record for optimistic
revision validation, not a redacted public plugin projection; do not
share the reviewed JSON with other services unless intended. Any
stale revision or deleted item refuses the update. Invalid typed
fields reject the entire preview without a partial write. Restoring old
native history remains an explicit new revision.

Structured single-unit `cite` CSL JSON (one-record array), BibTeX and RIS
use the exact same canonical export authority as `export-bibliography`.
The legacy simple plain author/date text format remains compatible.
A standalone .lit archive contains the complete revised unit and
historical authority; import and rebuild retain the effective
correction/clear marker rather than copying a derived search index.

See actual CLI and native typed tests in Wave16 evidence. The desktop
workflow uses the same typed helper, reviewed metadata change and
optimistic revision guard. Actual Word desktop behavior remains a
separate acceptance boundary.
