# Shared workspace chrome

- `<lit-workbench-menubar [availability]="menuAvailability" [locale]="locale"
  (activated)="handleAuthorizedMenuAction($event)" />`. Use the current owner
  projection with an immutable actions array and fresh object on authority
  change. Only these explicit currently wired actions are recognized:
  library, research, inspector, agent-settings. The legacy menu order and
  disabled placeholder commands have not been altered. The owner must
  revalidate its scope and capability before dispatch.
- Place `<lit-workbench-notifications [locale]="locale" />` in the existing
  `footer.browser-global-status`. Forward normalized actual host
  error/category/source to its `record()`; use `dismissTransient()` for
  owner dismissal. No raw details, no synthetic success or poll-driven feed.
  Existing bounded inbox / transient expiry and focus reducer are reused.
- Both components are non-modal, close on Escape and outside pointer.
  Actual dialogs remain the responsibility of the owner's shared Modal.
  Include existing `static/browser.css` and `static/gallery.css` with the
  regular static SVG assets; the bell and controls use shared Icon/IconButton.

The menu service controls availability and keyboard traversal; notification
service controls the inbox, count, badge, expiry and focus fallback. Stable
Angular templates keep native elements during updates. The component's DOM
work is limited to inspecting the current focus and applying focus requests.

Integration must use a real owner, not a fixed mock of enabled commands.
The TestBed suite uses controlled capability projections and actual
normalized records, not a real preview process or physical browser test.
