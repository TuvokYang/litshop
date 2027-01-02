# Litshop Angular WebView migration

This is the next shared WebView implementation, developed alongside the
existing production views until equivalent interactions and host integrations
are verified. It does not replace GPUI or the Rust daemon. The old frontend and
the public application RPC protocol remain unchanged during this stage.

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
owned private host. Research composer, Agent settings, the research graph/card slice, and the
shared draggable/collapsible workbench layout are Angular feature components
ready for their existing owners to integrate; not yet switched into the
production workbench. The existing board animation, live communication track
and async hover details remain intact in the old renderer until the matching
Angular features are complete. The legacy WebView stays usable.

For the actual local read-only daemon preview, use a separate explicitly
marked disposable library fixture and the existing preview owner. Build the
Angular entry first, then build the existing preview server. Set
`LITSHOP_PREVIEW_ANGULAR=1` when starting the existing preview server as
documented in app/browser-preview/README.md and open its `/angular/` route.
No extra port or API is exposed, and the legacy preview remains at `/`.
Angular's previously bounded read-only API client is reused. This route
can read real items and scoped metadata, not native PDF attachments or live
assistant/provider operations.

The optional `LITSHOP_ANGULAR_PREVIEW_URL=http://127.0.0.1:<port>` TestBed
test verifies actual Angular-rendered rows, exact selection, pagination, and
metadata search with a real local daemon. Use a marked fixture with at least
65 records and the existing metadata-search capability. Without the explicit reviewed preview URL it is skipped (not reported
as a pass). Component tests use jsdom, not real Playwright or a native reader.
Keep genuine browser and native PDF/overlay acceptance separate.

### Dedicated owner entries

`npm run build:owners` compiles separate AOT research, settings and
independent-chat entrypoints using the same Angular components and owner
services. Each requires a genuine pre-existing VS Code host port and does
not discover an external API. They remain migration bundles until complete
feature and host parity are verified. All owner mounts share one lifecycle
helper, creating and removing only their own child node.

To package the currently verified Angular library inspector with the existing
VS Code extension, install the locked Angular dependencies and run
`npm --prefix app/vscode run build -- --angular-library` from the repository
root. The explicit build flag emits an owner-only asset manifest. The existing
inspector chooses that exact package; a missing or broken opted-in asset
fails closed. Its CSP still denies network/form/frame/worker access and uses
the existing owner-reviewed library intent protocol. Without the flag, the
legacy package is unchanged.

### Shared presentation and remaining integration

The research transcript and independent chat use the same structured
`shared/message-content` projection and Angular template. Marked is pinned
in this package. Model-provided HTML and URL-bearing markup remain inert text;
no `innerHTML` trust bypass is used. Complex MathML/LaTeX, SVG and interactive
HTML still require the existing controlled rendering and artifact owner
migration; their legacy production route must not be replaced by a partial
fallback.

The workbench shell, resizable panels, menu, and notification components,
research graph/cards, research composer and transcript, independent chat,
and agent settings each have isolated stores and typed owner boundaries.
Use the separate owner entrypoints only with the corresponding real owner
port. Remaining work includes actual assembled multi-view workbench,
research live/native-specific host protocol and coordinator/Handoff/evidence
coverage, board communication animations, true reader/attachment paths and
complete rich-content parity. Browser and native interactions need their
own acceptance, beyond the TestBed/daemon tests.
