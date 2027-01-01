# Native large HTML reader integration

HTML attachments retain the existing 10,240 MiB source admission limit. The
actual offline reader first uses the bounded existing native HTML5 semantic
layout (including inert embedded-media projection). Only the explicit 16 MiB
effective markup ceiling selects the strict streaming grammar. Other parse,
I/O, invalid-source and cancellation failures remain errors.

A large strict document is scanned and its exact stored SHA256 verified before
any viewport is published. The session-local index stores only independent
raw group spans, SHA256, group-local block ranges, and page offsets in a
private temporary file (maximum 128 MiB index, 262,144 pages). It does not copy
the raw attachment, persist a body/DOM, modify the library, or mark the search
index covered. Navigation re-reads at most the bounded groups required for the
requested page from the pinned source descriptor, verifies each raw group SHA,
and renders the normal native layout blocks. One viewport is at most 48 blocks
and the existing bounded projected page limit. Version/path and source size
checks protect the native library route; source modification or cancelled work
cannot publish a new viewport. Inactive reader tabs retain distinct stream
page cursors, not page contents.

The strict grammar remains the admitted explicit UTF-8 subset described in
`HTML_STREAMING_READER.md`. An unsupported large document is reported rather
than truncated. This is not generic 10 GiB arbitrary HTML5/CSS/JS rendering.
Links stay inert; images require the existing exact declared attachment resource
and checksum. Stream ordinals are **not** old HTML search block/fragment
anchors. Selection-to-AI, fragment jumps, and legacy search hits are disabled
for this mode pending a complete source-scoped anchor/occurrence index, while
whole-attachment research links remain available.
