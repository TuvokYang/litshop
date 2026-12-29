# Native evidence-note verification

`verify_evidence_note` is an independent, default-off native research read
permission, available in the explicitly reviewed ACP or strict XML catalog.
It examines existing reviewed note receipts only; it does not open
arbitrary historical records, write, modify notes, access the network or
release historical text. Required arguments are canonical current unit
`id`, exact positive `expected_revision`, canonical `note_id`. Optional
`include_attachments` defaults to false; setting true requires a separately
selected `get_attachment_excerpt` permission in the same lease.

The current note's stored resource must agree with its reviewed note digest.
Up to 16 stored source receipts and 64 KiB aggregate cited range are checked;
distinct sources must also be current/live members of the reviewed grant.
Missing and unauthorized sources are indistinguishable, and omit identifiers
and digests. Up to two explicitly requested original UTF-8 plaintext
attachment checks (64 MiB each) may re-hash complete bytes. Other attachments
are not inferred verified. An annotation receipt must match its immutable
stored historical annotation record and manifest; its recorded page,
timestamp, and associated attachment identity are metadata, not proof of an
actual quote on that page, page geometry, or original file correctness.

The result contains the note digest, exact stored source locator, fingerprint,
excerpt digest and verification status only. It does not include note body,
original attachment bytes, quoted historical bytes, free-form uncertainty
text, paths or conversation history. `content_digest_match: true` requires an
actual successful check. Failure/unavailable/not-requested are not proof
that the claim or source is false or absent. `original_attachment_verified`
is true only for an explicitly checked original plaintext receipt.
`geometry_verified` and `scientific_validity_verified` remain false;
byte identity does not prove scientific validity. The exact report is
recomputed with current scope before release, so an expired/revoked grant
or changed verification cannot discharge the earlier result.

This tool calls native Rust Core directly; the separate optional MCP
server is not involved.
