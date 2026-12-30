# Native evidence note synthesis

`add_evidence_note` is an independent, default-off literature **write** tool.
Choose it and `get_verified_excerpt`, native or XML, and review an exact
literature scope. It does not grant attachment bytes, file/terminal access,
network or MCP. Scheduled task attempts do not expose this mutation.

1. Read an exact current title, abstract, ordinary note or stored annotation
   excerpt through `get_verified_excerpt`.
2. Propose text (1–16 KiB), explicit uncertainty (1–2 KiB), target ID/revision,
   and 1–8 source selections (aggregate ≤16 KiB of exact UTF-8 bytes).
   Each selection repeats the read request's source ID/revision/kind/
   offset/length and actual manifest/text SHA-256. A note or annotation
   includes its immutable child ID; annotation comment is an explicit
   Boolean selector. No quote text or caller-created receipt is accepted.
3. The host reconstructs actual quote bytes and verifies current scope and
   stored child record before opening the independent owner dialog. Exact
   source titles, identities, locators, quotes, hashes, note and uncertainty
   are presented; the owner must approve. XML requires its own completed
   response review in addition to this native write confirmation.
4. The sole native library writer rechecks every source and target against
   the reviewed revision, scope, project snapshot, live turn/deadline and
   receipt-ready bytes. It stores the new evidence note plus durable source
   receipt. Existing originals, notes and source revisions are untouched.
   If cancellation precedes publication, no target revision is committed.
   After native publication begins, an interrupted result can be uncertain;
   inspect the current library before retrying.
5. The returned minimal note ID, revision, SHA and source count can be used
   for the independent `verify_evidence_note` read tool (if separately
   granted). Receipt verification can survive export/recovery of the unit;
   foreign source content requires that source's own retained unit history.

A stored excerpt or annotation quote is **not** proof of a scientific
conclusion, PDF glyph location, original attachment bytes or the correctness
of the author's interpretation. The receipt records verified stored text and
owner-reviewed uncertainty only. PDF-page receipts and explicit attachments
remain separate features; this tool does not invent them.
