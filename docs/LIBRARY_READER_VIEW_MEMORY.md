# Local literature last view

Native desktop's unit-title action opens the most recently accepted view
for that canonical library and unit ID. Collection aliases share this
key; changing the title, collection, or unrelated metadata does not
change it. The independent tree chevron still expands children. Search
hits still navigate to their explicit indexed locations, and specific
attachment actions still choose the explicitly clicked attachment.

First open chooses a current PDF before other native HTML/Markdown/EPUB
and media attachments. Unsupported external formats do not automatically
launch an external program; the unit metadata is the fallback. A stored
attachment is accepted only if the active manifest retains the exact
original ID, version and hash, and for displayed PDF deltas the exact
delta ID/hash belongs to that original. The actual native loader verifies
source bytes. If a saved source fails verified open, its old cursor is discarded. A
fresh native default is attempted, PDF first, then other current supported
attachments; verified-open failures advance an exact manifest candidate
chain capped at 32. Cancellation never restarts the chain. All attempted
candidates failing leave current details and the actual error; no external
program is automatically opened. An attachment whose renderer later
fails after verified open retains the existing viewer error. A changed
manifest selection starts with a fresh default, not old offsets.

The record stores PDF page, zoom, fit and logical within-page fraction
from an established viewer; publication chapter/block, actual ready source
byte page, explicit decoding identity and a bounded mounted scroll
position, with existing layout clamping. EPUB uses its actual chapter and
block only. Media time is retained only from an actual decoder position.
Unknown position is not fabricated; no saved page is drawn before source
verification. Render/source mode restoration rejects a changed
representation, not silently reinterpret old coordinates.

Storage uses a bounded atomic local record in device configuration outside
the literature library. Its key is SHA-256 over canonical library location
and unit identity, never a serialized filesystem pathname. No title,
document content, selected text or external credentials are saved; no
library or sync schema is changed. The record is flushed at actual open,
view switch/close and normal window disposal when a valid cursor exists.
Comparison/ordinary editor overlays do not turn a hidden background
reader into the most recent view.
Writes are best effort; a failed device preference does not make an
otherwise successful document open fail. This release does not promise
crash-perfect scroll position, persistence of comparison split state,
or arbitrary cross-layout pixel-exact scroll. Ordinary text drafts and
actual library writers remain governed by existing guards.

## Acceptance

Run existing native GPUI tests plus `reader_view_memory::tests::` on the
normal host. These fixtures use real local manifest originals and
bounded preference files; they check PDF priority, original SHA/version
and missing delta rejection, per-unit/library keying, no source path, and
native source bytes unchanged. Physical GPUI click/reopen (PDF page/zoom,
HTML and Markdown source/render, same unit in multiple collections,
changed/deleted attachment, explicit detail reopen, tree chevron) remains
a native window acceptance item; no provider or network required.
