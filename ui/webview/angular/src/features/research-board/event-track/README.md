# Actual board stream Angular slice

Place `<lit-board-event-track [availableHeight]="actualBodyHeight"
[locale]="locale" />` below the graph in the existing flex canvas area.
It reserves an empty, 20%-bounded whole-row trapezoid with the existing
`boardReservation` function; real rows enter only after reservation. Include
`static/browser.css`, `static/projected-conveyor.css` and the original theme.

Call `applyBatch(raw, actualBoardGraphProjection, {animateEntrance})` only
for the exact current, owner-received scheduler journal. New mount starts
at cursor 0; remount on project/generation change. Exact decode, projection,
high-water cursor and receipt identity are checked; history gaps replace
retained real rows, not synthetic event text. If the owner must restart a poll
from cursor zero it should remount with non-animated baseline. A history-gap
indicator is provided as accessible description, not a fake log row.

Optional `EVENT_TRACK_SOURCE` injection must resolve only an actual visible
task/coordinator card measured against the current graph and viewport, for the
specific record key. Without this verified geometry the actual record enters
through a normal continuous roll, not an invented source. The pure shared
`projectLive` routine checks the true rectangles and simultaneous slot geometry.
A single keyed Angular row transitions from drop to front; no duplicated DOM
packet or manual row mutation. Manual diagonal scrollbar, wheel/keyboard,
reduced-motion, resize, visibility and disposal are controlled by the scoped
store.

This is the independent event-track slice. Full live research shell, history
panel, exact communication path animation between cards, tooltip/loading, and
physical browser clipping/paint acceptance still require integration. The
current old production board remains unchanged. Do not install this as a
replacement until those checks pass; the fixed drop must be physically checked
in the real pane's clipping/stacking context. Tests use deterministic real
projection/receipt functions and a test clock, not fabricated production data.
