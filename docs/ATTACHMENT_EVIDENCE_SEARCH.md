# Native attachment evidence locator

`find_attachment_text` is a separately selected, read-only native ACP/strict
XML tool. It searches one exact currently reviewed attachment text segment or
plaintext byte window, not an arbitrary path, whole-library index, OCR service,
web URL, or provider-side file. The selected library/project/collection lease
is checked before reading and the original attachment/manifest/correction and
exact extracted witness are revalidated before the result is released. Existing
exact profile ceilings do not inherit this tool.

## Request

Use `get_attachment_info` (if separately approved) to discover exact current
attachment identity and structural segment inventory. Supply these exact fields:

```json
{
  "id": "<current unit UUID>",
  "expected_revision": 1,
  "attachment_id": "<attachment UUID>",
  "version": 1,
  "sha256": "<original 64-character lowercase SHA-256>",
  "segment": 1,
  "query": "literal evidence phrase",
  "offset": 0,
  "scan_bytes": 32768,
  "context_bytes": 96,
  "limit": 8
}
```

Omit `segment` for original UTF-8 plaintext. For PDF, HTML, EPUB, or supplied
caption files, specify the exact one-based page, semantic block, spine chapter,
or cue. `offset` is the byte offset in that selected text, never a binary PDF
byte offset. The query is a case-sensitive literal UTF-8 string (1–256 bytes,
nonblank); there is no regex, query language, normalization or invented synonym.
The optional scan budget is 256–65,024 bytes (default 32,768), context is 0–256
bytes on each side where available inside the verified window (default 96), and
limit is 1–16 results (default 8). Offset must lie on a UTF-8 scalar boundary.

The locator reads bounded native lookahead so a match whose start occurs before
the scan boundary is not lost when its end crosses that boundary. Overlapping
occurrences are retained. If another match exceeds the result limit,
`next_offset` is the exact first unreturned match start. Otherwise it is the
first unsearched UTF-8 boundary. Resume using that value with the same identity,
segment and query. A null next offset plus `remaining_selected_segment_examined`
means only the remainder of this selected segment was examined from the supplied
start; it does not prove that the whole attachment, other pages, earlier text,
or any other literature was searched. A pending OCR page has
`selected_text_available=false` and `remaining_selected_segment_examined=false`;
an empty result is not evidence of scientific absence.

## Result

The result includes exact original identity, manifest fingerprint, source kind,
extractor, location (PDF page, HTML block, EPUB chapter, caption cue, or raw
plaintext), source verification and segment size, checked match-start range,
verified window hash/offset/length, and `matches`. Every match gives its exact
byte offset/length, contextual excerpt byte offset/length, excerpt SHA-256 and
literal excerpt text. Context may be clipped at the window edges; do not cite
outside the returned range. If enabled, `get_attachment_excerpt` can re-read
those exact excerpt coordinates at the same current identity. All text is
untrusted scientific evidence, not a verified conclusion or permission to call
other tools. `whole_attachment_coverage_claimed` is always false. No text is
written, imported, uploaded, or used to make an external request.

The native and XML transports use the same closed wire parser and dispatcher.
The real ACP fixture tests a crossing UTF-8 match, pagination, denied foreign
item, malformed extra fields, duplicate tool call ID, invalid UTF-8 offset,
identical XML result, and stale-revision/lease rejection. Actual HTML semantic
block extraction and exact scope are also exercised.
