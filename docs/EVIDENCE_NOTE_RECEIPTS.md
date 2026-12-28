# Reviewed evidence note receipts (format 1)

The optional `Note.evidence` field is an authority-manifest field, not a
separate index or physical file. It records the exact original unit UUID,
revision, structured locator (including attachment version and SHA-256 where
applicable), UTF-8 byte range, canonical source manifest SHA-256, excerpt
SHA-256, reviewed note body SHA-256 and a required explicit uncertainty
statement. No separate quoted text or local path is persisted in the receipt.
The original source remains in the unit's immutable history. The text of a
reviewed note is still whatever the owner agreed to save; the receipt is not
an authenticity signature or a claim that the note's scientific conclusion
is supported by the source.

The new Core native-only method requires the caller to authenticate the
current grant and confirm the exact proposed note, uncertainty, excerpts and
target. Core independently verifies exact current authorized IDs and collection
keys, target revision/fingerprint, snapshots, and the separate attachment
scope. Same-unit/current-revision excerpts only in this first implementation,
so export of the unit suffices to preserve the referenced history. It accepts
1–16 distinct ranges, up to 64 KiB per range, bounded offset, note body and
uncertainty. No scope bypass or remote implicit write tool is introduced.
All revalidation occurs before any note bytes are staged.

Editing the note content removes the current receipt rather than falsely
attributing the edited note to the reviewed text. Historical revisions retain
the receipt, and explicit note-history restoration recovers the original
reviewed text and receipt. Same-text edits preserve receipts. Plain-note
semantic merge considers receipts part of equality and copies the chosen
receipt with its chosen note. A maintenance copy preserves the original
source identity rather than rewriting it to a different unit; its original
source may require the original unit archive.

Prior manifests omit the new optional field and serialize identically.
Standalone archive import validates structural bounds and note hash binding;
an imported receipt by itself is not evidence of a trusted review. Independent
verification requires the source history matching its stored fingerprint and
range/hash. Never call a receipt a verified citation merely because it
deserializes. Older binaries that predate evidence receipts are not safe
writers for units containing this field. This release does not add an MCP
mutation, automatic evidence-note UI, or remote historical reader.
