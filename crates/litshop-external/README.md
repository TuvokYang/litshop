# External PDF edit sessions

Prepare a user-authorized session for a PDF attachment. The returned display
copy is a separate, read-only file, never the stored original. Open that copy in
a trusted viewer/editor; use Save As to write the edited PDF into the session's
`save-as` directory.

Run the capture command periodically while editing. Capture scans only immediate
PDFs in that exact folder, checks for stable metadata, snapshots and hashes the
bytes twice, rejects incomplete PDF structure, and commits each new full saved
PDF as an independent `changes/` resource. The original stays immutable. The
session is bound to the original library and attachment version. Repeated
capture is idempotent against hashes in the core revision manifest.

This MVP does not extract semantic annotation/graphics changes, implement PDF
rendering, automatically launch editors, watch unrelated directories, give OS
sandboxing, or fully validate PDF content. Its conservative structural
header/xref/EOF checks may reject certain noncanonical yet readable PDFs. Saved
files containing executable PDF actions are not sanitized. Review untrusted
documents in a trusted PDF viewer; never open arbitrary files automatically.

## Restart inspection and unexpected writes to the disposable display

`inspect_session(&Library, session_path)` reopens the previously authorized
session manifest, checks exact library/attachment identity and unit integrity,
and hashes the disposable display copy against the original baseline. A
display can be verified read-only, verified but writable, missing, changed,
or unsafe/unstable. The inspection never overwrites or silently captures that
copy. If an external viewer ignored read-only protection and wrote into the
disposable file, keep the user's bytes and ask them to Save As explicitly in
the authorized directory. Existing Save As files and the original are left
untouched. A stale or unverified source baseline is not capture-authorized.
Watcher `CaptureReport.display_warning` is a cheap metadata warning, not a
full digest audit; use explicit inspection to verify contents after restart.
