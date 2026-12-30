# Read one retained evidence receipt quote

`read_evidence_receipt_quote` is an independently selected, default-off
literature read tool. It also requires the separate `verify_evidence_note`
permission. It is not a generic historical revision reader.

1. Verify a current evidence-bound note with `verify_evidence_note`.
2. Select **one** entry of the returned `sources` array (zero-based index).
   Use current target `id`, `expected_revision`, `note_id`, `note_sha256`,
   `source_index`, and that entry's exact `manifest_fingerprint` and
   `text_sha256`. No historical unit ID, arbitrary revision, byte offset,
   path, or user-supplied quote is accepted.
3. The native library verifies the complete current target note, validates its
   immutable receipt and re-resolves the selected source through current live
   selected-item/collection authority. It reads only the exact recorded
   historical UTF-8 span, re-proves the canonical original manifest and
   record bytes, and checks the current source and target again before release.
   The tool is limited to title, abstract, stored note and stored annotation
   text/comment, up to 64 KiB from one receipt. It never fetches an attachment,
   even if separate attachment read permission exists.
4. The returned `text`, selection, original manifest/text SHA-256 and current
   source revision distinguish the retained quote from a newer source
   revision. If available, recorded annotation coordinates are stored claims,
   not verified PDF geometry. `stored_text_bytes_verified=true` means the
   recorded text bytes match; not scientific validity, experimental proof,
   original PDF content, or full-document coverage.

Missing, deleted, unauthorized, corrupted, stale, cancelled or revoked
receipts do not return text. No current note/source manifest or historical
payload is mutated. Native and strict XML use the same typed dispatcher and
escaping budget; an oversized encoded quote is denied rather than truncated
or fabricated. Unrelated receipt sources, uncertainty prose, arbitrary notes,
filesystem paths, and history traversal are not added to this permission.
