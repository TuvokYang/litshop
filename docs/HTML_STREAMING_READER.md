# Bounded semantic HTML publication streaming

## Implemented boundary

The existing 10,240 MiB immutable HTML attachment admission and the offline
inert inline-media snapshot reader are unchanged. The existing native
semantic HTML5 DOM reader still admits at most 16 MiB of effective markup
after bounded inert-payload projection. A 10 GiB raw-source limit does not
mean arbitrary 10 GiB visible markup can be built into a DOM.

The separate `HtmlStreamingReader` API admits a deliberately strict UTF-8
HTML document subset, processes complete independent semantic groups, and
uses the existing HTML5/native layout parser for each bounded group. It
supports explicit html/head/body; plain structural wrappers; heading,
paragraph, pre/code, quotation, list, table, image and divider groups.
Inline formatting and inert local resource identifiers use the same
layout representation. Attributes must have quoted values or be boolean.
Wrapping containers must be plain (no hidden/style/id or other inherited
context). Scripts, styles, implicit closing/foster-parenting constructs
outside the admitted grammar, non-UTF-8 and malformed structures reject
explicitly rather than publishing a truncated "healthy" document.

Memory/work bounds are independent of the immutable attachment size:

- 64 KiB scanner buffer and individual token; 512 KiB independent source group.
- 64 elements of group/container nesting; 512 semantic blocks per group.
- 2 MiB projected group budget; 48 blocks / 512 KiB projected output per page.
- A call stops at approximately 4 MiB source progress plus one bounded group;
  progress-only empty pages are legal (e.g. hidden content).
- Existing fragment HTML/parser node/markup limits remain in effect.

The reader consumes source bytes in order and hashes every byte. The caller
must supply the checked immutable attachment byte length and SHA256. A
returned block has a streaming-scope ordinal and exact **enclosing raw
source** half-open byte span. A group can yield multiple native blocks in
the same span; this is not a rendered-character offset or old full-DOM
index locator. Fragment aliases are candidate evidence for that group only.
Even after EOF, a separate complete ID occurrence index is required to
detect global duplicate IDs (including duplicates suppressed within a
group).

All pages and metadata are provisional until `completion()` returns the
verified EOF source identity. A late parser, budget, cancellation (caller
drops the reader), or source integrity failure leaves no completed proof.
Do not commit annotations, a searchable final index, or "covered" status
from a prefix.

The native streaming API is **not yet wired into GPUI or the library search
coverage planner**. It does not replace the existing HTML snapshot parser or
claim universal HTML5/CSS/JS support.

## Integration path

1. Keep the existing bounded native HTML5 reader for small semantic markup
   and for validated large inert-media projections. Distinguish its
   unsupported/budget results from authoritative attachment I/O, exact
   identity/digest failures, and cancellation.
2. For a genuinely large visible source, try the strict streaming path
   from an owner-reviewed immutable source identity, off the UI thread.
   Encode its different scope and source version explicitly; never route a
   streaming ordinal through old HTML full-DOM locators.
3. Persist output into a private SQLite **staging** table keyed by
   attachment UUID, version, SHA256, parser scope and operation ID.
   Store per-group raw range (and a hash of the group's exact raw bytes
   for future verified random access), canonical visible semantic text
   and its UTF-8 offsets separately. Bound pending rows and disk budget;
   do not hold the entire source or projection in RAM. Only on exact
   EOF completion publish the staged generation atomically after
   revalidating the source and current attachment version. On failure or
   cancel, discard staging and keep the last verified generation/evidence.
   Report the reason through the existing transient notification/history
   mechanism, not a permanently held "coverage" banner.
4. Reader navigation uses a paginated verified group sidecar. It checks
   group bytes against the indexed group digest in the exact attachment
   version before rendering. Reuse the normal publication components;
   maintain explicit distinction between semantic block text offsets and
   raw enclosing spans. A new complete global ID occurrence index (not
   just local candidates) must suppress duplicate/hidden destinations.
5. To support general HTML5 at greater visible scale, implement a
   streaming tokenizer/tree-state adapter with actual byte-offset token
   witnesses, bounded unresolved tree state and disk-backed semantic
   groups. Preserve HTML5 insertion modes, implied closures, adoption
   agency/foster parenting, foreign content, RCDATA/rawtext, entity and
   encoding semantics. Current tokenizer line numbers alone cannot
   establish raw byte ranges. Do not treat arbitrary independent markup
   fragments as equivalent to the full HTML5 tree without that proof.
6. Interactive CSS/JS (if separately requested) belongs to an isolated
   rendering runtime with no ambient filesystem/network/auth access.
   It is never the default trusted literature reader or evidence index.

## Acceptance criteria

- 18 MiB visible UTF-8 HTML with 600 explicit blocks: old DOM rejects,
  streaming pages preserve all ordered content and exact first/last raw
  spans, no overbudget page, final SHA256 matches.
- On admitted small HTML, compare full native block and metadata equality
  (headings, inline styles, links, list/table, images, code, hidden blocks).
- Late malformed/unsupported HTML or wrong SHA after a valid first page:
  no completion, no partial final index publication, no false coverage.
- Additional future integration tests: source version race, truncated/
  enlarged/replaced source, cancellation and low disk, 10 GiB sparse and
  generated visible sources across page boundaries, giant single groups,
  nested styles/hidden wrappers, duplicate fragments across and within
  groups, Unicode/CRLF offsets, and verified random access after restart.
- Test old parser and EPUB/native layout regressions separately. Never
  relax source identity, resource root authorization, or active-content
  restrictions to increase apparent rendering coverage.
