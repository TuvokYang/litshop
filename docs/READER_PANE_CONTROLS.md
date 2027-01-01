# Native reader pane controls

Use the existing library split width state and native controls. In the
previous layout, Markdown/HTML used the collections and inspector split
handles, but PDF navigation had a separate fixed 240 px width and the
global reader-navigation action only changed the hidden desktop preference.
The PDF information toolbar, common menu/header and rail also disagreed on
which right pane was toggled.

This checkpoint projects native pane visibility once through
`PaneVisibility` and uses that projection for split width, rail, rendering
and drag admission. PDF thumbnails/outline/annotations occupy the
internal reader's left slot; when visible, this slot uses the same
requested left width and bounded allocation as the normal collections
panel. Its handle is confined to the actual PDF content row beneath its
toolbar. It is not counted again as an outer collections column. Markdown,
HTML and the other publication readers retain the existing collections
and inspector slots and width handles.

- Collapse/reopen each side independently with the existing controls.
  The current PDF viewer retains its own navigation/inspector flags,
  and publication/library retains its desktop preferences. Requested
  widths are shared and do not reset on hide, reopen, view switch or
  automatic window-size clamping. The active PDF toolbar supplies its
  pair of controls instead of duplicating them in the common toolbar;
  the existing View menu routes the same actions.
- Actual inspector hide invokes the existing reader history invalidation
  regardless of route, so a stale asynchronous save cannot reopen it.
  Reopen restores the selected inspector and width rather than forcing a
  new tab. Visible side panels shrink/collapse without reducing the
  document's vertical flex allocation. No new bottom control or persisted
  status is introduced.
- The PDF fit-width calculation consumes the projected shared left and
  right widths exactly once. Auto-fit also responds to the actual
  constrained window width, while manually selected zoom is retained.
  The existing page/fraction scroll preservation remains.
- A stale drag from a collapsed pane, changed pane projection or resized
  window cannot mutate the hidden slot. Narrow PDF annotation filter
  controls can wrap instead of overflowing their adjustable sidebar.

Source acceptance: `cargo check --locked --offline -p litshop-gui --tests -j1`,
then `library_split::tests::` (6 pure geometry/visibility cases).
The two new cases check independently collapsed/retained PDF controls,
shared width restore across publication/PDF, no double allocation for PDF
navigation/citation selection, and actual result view/rail constraints.
A lightweight exact model harness can run this standalone source directly
with the pinned Rust test compiler. Actual native visual regression
requires opening the real PDF and Markdown/HTML readers, dragging each
visible side, collapsing/reopening independently, switching content and
window width, and confirming the center PDF fit/manual zoom and vertical
scroll. Source-only checkpoint; no real desktop interaction claimed.
