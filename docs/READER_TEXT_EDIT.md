# Ordinary editable text in the native reader workbench

The File menu has an explicit owner-selected ordinary text path for supported ordinary text and source/configuration files (including TypeScript, Python, Rust and Markdown). It opens a real full-height native workbench text tab, not a fake literature record. Edit is explicit; the original stays read-only until Edit. The tab's `*` reflects the actual buffer compared with the last durable saved text, not editor mode. Save is explicit and never runs on switch/close. Switching to verified literature tabs or Research retains the local draft; close scopes that include a dirty text tab, or application close, require an explicit decision. A rejected/uncertain save retains the draft.

This intentionally does not overwrite immutable literature attachments. Their physical SHA and paths are retained by prior revision manifests, verification, export/recovery and evidence/Assistant references. Overwriting them in place or deleting their historical source bytes would corrupt that existing authority. Ordinary files are not literature records and do not update the library's index or metadata; the UI says so. The selected file path is checked against the current library and any library ancestor with a units directory.

The ordinary editor supplies the shared Workbench footer slot (wired by the integrated Workbench footer). Its native caret is shown as `Ln 3, Col 15`; unknown positions stay unknown. The line count follows the actual editor Rope and line endings are observed across all chunks, including CRLF and mixed. Encoding labels follow exact strict decoding/BOM and remain selectable only when the draft is clean. File size is the durable saved source byte count, labeled Saved while edits are pending. The locked InputState has no public tab-size getter; indentation is not guessed. The normal global footer height and spacing remain authoritative.

The bounded complete editor (2 MiB source cap) accepts only an explicit shared registry of ordinary owner-picked text, source and configuration extensions; the display language is that extension label, not a syntax detector or an execution capability. Recognizable credential names/directories, private-key content and common binary signatures are refused. The strict decoded text must not contain NUL or non-text controls, while valid UTF-16 text/BOM remains supported. This is not a universal binary/credential detector; no ordinary editor content is sent to an Agent. No automatic decoding replacement or implicit charset conversion. Exact selected encoding and BOM survive successful writes; a strict encode/roundtrip failure declines the entire save. The codec is the same reviewed `litshop-publication::text_encoding` module used by the immutable reader. A non-decodable original is not silently treated as UTF-8; the owner can select a valid encoding before editing.

Each explicitly and strictly decoded encoding choice is remembered locally under an opaque device-only digest of the canonical path, native parent/file identity, exact file stamps and content hash. The preference never contains the source path or document bytes and is not part of the literature store. A fresh file or external change cannot borrow another file's preference. A successful save carries an explicit/remembered choice to its verified new physical receipt; an inability to save the preference is reported distinctly from a confirmed successful file save. Dirty/saving editors expose no new encoding menu choice. The native right-click cascade and status encoding button both bind the exact tab, Workbench root, source instance and selection revision.

The Core local port captures whole-file SHA, native volume/inode, parent identity, timestamps and path, refuses link/archive aliases, rechecks before publication, atomically stages and exchanges the selected file, validates both exact new and displaced old identities, then retires only the confirmed old entry. Success stores **no previous source version or backup**. An external race around exchange attempts a no-loss rollback only while both exchanged entries still match; uncertain publication retains recovery data rather than deleting a possibly newer source. Linux uses held directory handles and RENAME_EXCHANGE; Windows uses the native ReplaceFileW backup exchange path with exact witnesses, and requires physical Windows acceptance. Unsupported platforms remain visibly read-only; no unsafe generic overwrite fallback.

Source test selectors:
- `litshop-core --lib editable_text::tests::`: direct actual file replace/no retained copy, stale editor/external change, denied immutable/link/PDF/cancel, strict GBK with CRLF and unrepresentable text (no write), actual competing file change at exchange/rollback exact device-local preference identity across in-place save/external modification, all supported extension mappings, denied credential/binary/control inputs and exact allowed UTF-16 TypeScript save.
- `litshop-gui --lib reader_text_edit_ui::tests::` (or GUI binary test filter): exact dirty text/undo/saved receipt comparison plus actual Rope line ending/encoding/file-size status and real same-file remembered codec migration (Linux).
- Existing reader tab/nav/pane tests and File menu workflow test retained. Actual GPUI acceptance: Open ordinary file, initial read-only, activate Edit, type, star, switch to library and back, reject dirty close until discard or Save, verify original bytes and directory count, test user-file external conflict, and selected encoding exact write/reopen.

Authoring/source syntax validation only; no physical Windows assertion or automatic edit to existing managed library history.

### Library relocation and ordinary drafts

Normal tab/library-pane navigation retains ordinary text buffers. Changing the
library location is different: the owner may close the source window directly.
Both preparation (including automatic migration to an empty location) and
explicit merge application require the actual ordinary Rope to match its saved
text and no pending save. The transfer freezes editing and invalidates pending
open tickets, including stale Edit/Save/encoding callbacks. Receipt processing
checks the same exact buffer before changing the persistent default and retires
only the clean tab in that owner event. If queued input changes the draft, the
copied/merged target remains available but the source window and default
location are retained, with an explicit message. Dirty range-close requests
explain that no other tabs were closed and require a fresh range action after
finishing the ordinary file; they do not retain stale bulk-close authority.
