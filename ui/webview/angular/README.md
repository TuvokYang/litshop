# Litshop Angular WebView migration

This is the sole target WebView implementation. Legacy rendering remains
only during migration; it is removed after equivalent interactions and actual
owner integrations are verified. See [cutover plan](../../../docs/ANGULAR_WEBVIEW_CUTOVER.md). It does not replace GPUI or the Rust daemon. The public application RPC protocol and native owner boundaries remain stable; legacy renderer code is not shipped by the default preview or VS Code build.

## Architecture

- Angular 21.2.28, Angular CLI application builder, strict TypeScript and strict
  template checking, AOT, standalone components, zoneless, OnPush.
- Keep feature code by domain; small, reusable UI components receive immutable
  presentation state and expose typed inputs and outputs. Use ordinary Angular
  template bindings and stable @for keys. Local forms use two-way binding.
- Scoped injectable stores and services own async work, request/revision
  matching, draft state, validation, derived projections and statistical
  formatting. Views must not own domain calculations or infer permissions.
  Reuse the existing pure, validated contracts and domain functions.
- Use dependency-injected owner ports. LibraryOwner wraps the actual VS Code
  message API or the explicitly configured read-only local preview; the
  reading assistant uses its own window-owner-specific port. A route or
  component must never discover a wider RPC scope or grant itself authority.
- Reuse the existing global theme, class names and SVG assets. Angular
  components use native elements where possible (rather than restyling every
  control). Shared modals use native showModal and an open/openChange two-way
  binding, projected forms, accessible title and focus lifecycle. Explicitly
  nonmodal tools, menus and the movable reading assistant remain nonmodal.
- No duplicate manually maintained SVG copy. prepare-assets.mjs stages the
  existing SVG tree beneath the Angular builder root as generated assets.
  AOT output has local external script and CSS, no inline event handlers or
  CDN, and works with the existing owner CSP.

Read the Angular [style guide](https://angular.dev/style-guide),
[signals](https://angular.dev/guide/signals), [zoneless](https://angular.dev/guide/zoneless),
and [component testing](https://angular.dev/guide/testing/components-basics).

## Build and test

```sh
cd ui/webview/angular
npm ci --ignore-scripts
npm run build
npm test
```

The default production Angular entry mounts the library panel with an already
available VS Code owner port; it does not synthesize a development fixture if
the port is absent. The separate reading assistant mount requires an expressly
owned private host. Research composer, Agent settings, the research graph/cards, and the reusable
draggable/collapsible workbench layout share typed services. The existing
production renderer stays usable until its corresponding Angular owner routes
are verified.

For the assembled local read-only workbench, use a separately marked disposable
library/research fixture and the existing preview owner. Run
`npm run build:preview` (outputs to `dist-preview/browser`), then build the
preview server and open its `/angular/`
route as documented in app/browser-preview/README.md. The root redirects to /angular/ and legacy UI scripts are unavailable in
this Angular-only preview. The actual daemon-backed shell includes the three-column layout,
literature paging/search/detail, research groups and tasks, board projections,
event track, scoped historical dialogue, and notifications. Lazy graph and
message components do not load as part of the first screen. There is no live
model execution or native file-reader authority in this read-only owner.

Optional TestBed integrations require explicit disposable preview URLs:
`LITSHOP_ANGULAR_PREVIEW_URL=http://127.0.0.1:<port>` for the library (65+
records and metadata search), and `LITSHOP_ANGULAR_RESEARCH_URL` for the
research shell. They exercise real Angular DOM bindings and local Rust daemon
RPC, not visual/native acceptance. Tests skip absent fixtures; component tests
use jsdom, not Playwright. Keep genuine browser and native PDF acceptance
separate.

### Dedicated owner entries

`npm run build:owners` compiles separate AOT research, settings,
independent-chat, native research, quick-history, private native reader/workbench and dedicated private Agent settings entrypoints using the same Angular components and owner
services. Each requires its expressly owned native or VS Code host port and does
not discover an external API. They remain migration bundles until complete
feature and host parity are verified. All owner mounts share one lifecycle
helper, creating and removing only their own child node.

To package all six Angular VS Code owners, install their locked dependencies
and run `npm --prefix app/vscode run build` from the repository root. The
default package emits an exact owner-only asset manifest for each owner. A
missing or broken manifest fails closed without a legacy fallback. The CSP
still denies network/form/frame/worker access; existing owner-reviewed
intents remain authoritative. The private native workbench and independent
settings resource receipts use the separate native host packager described
in [the native host documentation](../../../prototypes/native-webview-host/README.md).

### Shared presentation and remaining integration

The research transcript and independent chat use the same structured
`shared/message-content` service and Angular template. Marked, KaTeX and parse5
are pinned. Bounded lazy rich-content parsing materializes checked MathML and
SVG nodes and safe inline PNGs through the validated DOM renderer. Raw HTML/JS
and foreign URLs remain inert text. Existing interactive artifact owner
capabilities remain with their original controlled host.

The assembled workbench and isolated owner entries share reusable components,
pure presentation projections, injectable scoped stores and typed host
boundaries. Components do not contain domain computations. The board event
store and signal overlay consume actual scoped receipts; animation is not a
source of task or communication state. The native-reader adapter is separately
tested against the explicit scoped owner contract and requires native host
integration; it cannot admit arbitrary paths or expose attachments through
the read-only browser route. Remaining acceptance includes native reader and
live-host integration, coordinator/Handoff/evidence coverage, controlled
interactive artifact parity, and real visual interaction testing.
