# Private native reader selection, Angular adapter

This module implements the exact existing native owner wire, not a new
reader or HTTP endpoint. It is dormant unless an actual native owner supplies
NATIVE_READER_OWNER_PORT; its tests exercise the adapter boundary only.

Reviewed original implementation: NativePresentedReader /
NativePresentedReaderLane, native-reader-transport.ts, and
prototypes/native-webview-host/src/protocol/native_reader.rs in the existing
native host integration checkout. Core and physical host, not Angular, own
the attachment ID/version, source witness, file containment, dirty editor
check, current HWND/cookie, move-only read receipt and one-use ReaderJob.

## Mounting

1. Fold the native private owner branch into the actual target (this Angular
   base does not have its production transport). Bind the dedicated private
   host port before the first genuine reader ready edge; do not supply it to
   the read-only HTTP workbench.
2. Retire the held presentation before each non-capabilities native read
   with invalidateBeforeRead(). For the actual current list select intent,
   call beginSelection(snapshot,intent) and retain the returned ticket.
   Start the existing typed native library select RPC, not a file open.
3. Pass that exact current ticket and reply to completeSelection(). This
   returns the ordinary, strict metadata message; the validated native
   choices are presented separately via view(). Never extend the public
   library HTTP decoder to accept native choices.
4. Display actual choice rows, keyed by opaque handle, with the native
   kind. openDocument(serial,handle,$event) is used on the genuine user
   click on that row. Do not guess the default by count/name, auto-post on
   selection refresh, or insert an iframe with a raw file or path. The
   native host independently verifies and opens the real local reader.
5. On each genuine readinessEpoch() change, retire old choices and reissue
   the actual current selected-row read via the owning dispatcher when
   the surface is ready. No cached handle survives clear or reselect.
   An admitted transport receipt does not prove a PDF is loaded.

The currently admitted source types are PDF, HTML/Markdown (publication)
and EPUB, not rich notes. Even a genuine note count cannot authorize opening
a note. Adding direct note navigation requires a separate typed native note
source witness/admission path; selecting a default prior document also needs
real host identity rather than front-end guesses.

Acceptance still needs the actual private owner-enabled WebView/native reader:
repeated same/multiple attachment activation, clear/ready, tab restoration,
dirty editor refusal, source/revision mutation, owner window conceal and
resume, and verified PDF/HTML display. The ordinary read-only browser and
adapter tests alone cannot establish those physical outcomes.
