# Research graph component slice

Use `<lit-research-graph [projection]="verifiedProjection" [locale]="locale"
(selectedTask)="select($event)" />` in a dedicated graph pane. The host must
supply its already-decoded `BoardGraphProjection` and validate selection again
before changing route. Remount when changing project or generation. Include the
existing `static/browser.css` graph rules/approved icon assets. This component
does not launch tasks, query RPC, infer a coordinator or fabricate metrics.

The standalone graph uses signals and an instance-scoped injectable store;
native button card components render the exact legacy card CSS classes and
roles, progress, task summaries and metric basis. It calls the existing pure
`layoutTopologyForViewport` / `topologyFitScale` and
`boardCardPresentation` / `boardCoordinatorPresentation` functions.
Actual structural changes reroute; status updates and viewport changes preserve
card identity and topology. Pan, zoom and fit use the existing transform policy.
Pointer capture and measurement are host DOM adapters, not renderer state.

This is deliberately a **static structural graph slice**, not a replacement for
the live research shell. The legacy task-history, evidence/dialogs, cancellable
lazy task details hover, admitted communication signal motion, and 3-D activity
conveyor remain unchanged. Integrate these as independent components before
replacing the live graph. The existing exact graph projection and event
admission authorities remain in charge. No fake communications or event rows
are introduced.

TestBed specs cover real routing, card rendering, stable graph/card identity,
selection revocation, transform changes and fit/pan behavior. These are
controlled DOM interactions, not physical pointer/touch or actual RPC acceptance.
