# Angular migration: legacy WebView retirement manifest (audit only)

**No deletion authorized by this manifest.** The actual product owners load Angular. Retire the obsolete imperative renderer only after the user-approved layout, real backend workflow, native owner controls, and migrated behavioral regression tests are accepted. Keep shared contracts and design assets; do not delete the whole `ui/webview` directory.

## Actual graph scope and results

Read-only static TypeScript AST traversal with the pinned Angular TypeScript compiler. Includes relative import/export, dynamic literal import, import type and import-equals edges; follows every supplied owner entry and additionally all non-test TS source under Angular, VS Code and browser-preview. Includes type edges deliberately. Excludes generated assets and node_modules. Additional selected test traversal includes Angular specs, VS Code tests and browser-preview tests. Non-TS package/script/asset routes were audited separately. This is source dependency evidence, not a new build or renderer acceptance result.

| Closure | Source files reached |
|---|---:|
| angularEntries | 200 |
| vscodeEntry | 59 |
| previewEntries | 39 |
| angularAll | 211 |
| vscodeAll | 65 |
| previewAll | 39 |
| otherTests | 308 |

Actual entry roots:

**angular**

- `ui/webview/angular/src/main.ts`
- `ui/webview/angular/src/entries/research.ts`
- `ui/webview/angular/src/entries/agent-settings.ts`
- `ui/webview/angular/src/entries/independent.ts`
- `ui/webview/angular/src/entries/workbench-preview.ts`
- `ui/webview/angular/src/entries/native-research.ts`
- `ui/webview/angular/src/entries/quick-history.ts`
- `ui/webview/angular/src/entries/native-reader.ts`
- `ui/webview/angular/src/entries/native-settings-window.ts`
- `ui/webview/angular/src/entries/native-reader-assistant.ts`
- `ui/webview/angular/src/entries/native-workbench.ts`
- `ui/webview/angular/src/features/research-fixture-owner/entry.ts`
- `ui/webview/angular/src/entries/independent-fixture.ts`

**vscode**

- `app/vscode/src/extension.ts`

**browserPreview**

- `app/browser-preview/src/main.ts`
- `app/browser-preview/src/synthetic_agent_main.ts`
- `app/browser-preview/src/independent_agent_main.ts`

The `ui/webview/src` inventory has **70 TS files**; 36 are reachable through the conservative production-source closure and **34 are retirement candidates**. No imperative renderer in the candidate list is reached by any production owner. The full per-file import graph, entry roots, usage and test references are in `webview-retirement-dependency-graph.json`.

## Retain shared source modules (36)

These are canonical contracts, projections, calculations, client ports, or transport/state helpers rather than retired DOM renderer classes. Files under the existing src path must survive or be migrated atomically with all dependency paths.
- `src/agent-settings-contract.ts`
- `src/api-statistics-projection.ts`
- `src/artifact-document.ts`
- `src/board-card-presentation.ts`
- `src/board-event-journal.ts`
- `src/board-projection.ts`
- `src/browser-host.ts`
- `src/browser-notifications.ts`
- `src/chat-history-assembly.ts`
- `src/contracts.ts`
- `src/coordinator-history-presentation.ts`
- `src/coordinator-presentation.ts`
- `src/evidence-client.ts`
- `src/graph-record-labels.ts`
- `src/handoff-client.ts`
- `src/handoff-presentation.ts`
- `src/independent-agent-contract.ts`
- `src/library-contracts.ts`
- `src/native-independent-contract.ts`
- `src/native-research-contract.ts`
- `src/native-task-port.ts`
- `src/native-task-transport.ts`
- `src/quick-assistant-contract.ts`
- `src/quick-assistant-controller.ts`
- `src/quick-assistant-history-contract.ts`
- `src/research-evidence-presentation.ts`
- `src/rich-png.ts`
- `src/scroll-rail-geometry.ts`
- `src/sidebar-tree.ts`
- `src/synthetic-agent-contract.ts`
- `src/task-card-client.ts`
- `src/task-card-details.ts`
- `src/topology-layout.ts`
- `src/two-phase-conveyor.ts`
- `src/workbench-menu-contract.ts`
- `src/workbench-menu.ts`

`quick-assistant-contract.ts` and `quick-assistant-controller.ts` are reached by Angular non-entry source and tests; retain pending complete owner parity, not just manifest production entry reachability. Some helpers use structural DOM handles or event port interfaces without producing a renderer (e.g., two-phase-conveyor, workbench-menu). Their actual Angular callers are in the graph, so they cannot be removed based on a name or a browser API grep.

## Candidate retired source modules (34; not yet delete)

- `src/agent-settings-index.ts`
- `src/agent-settings-view.ts`
- `src/api-statistics.ts`
- `src/artifact-tab-panel.ts`
- `src/browser-menubar.ts`
- `src/browser.ts`
- `src/composer-popup.ts`
- `src/handoff-card.ts`
- `src/independent-agent-preview.ts`
- `src/independent-chat-view.ts`
- `src/index.ts`
- `src/legacy-test/quick-assistant-view.ts`
- `src/library-index.ts`
- `src/library-preview.ts`
- `src/library-view.ts`
- `src/native-agent-settings-owner.ts`
- `src/native-independent-index.ts`
- `src/native-reader-transport.ts`
- `src/native-research-index.ts`
- `src/native-workbench-read-transport.ts`
- `src/native-workbench.ts`
- `src/preview.ts`
- `src/projected-conveyor.ts`
- `src/projected-scrollbar.ts`
- `src/research-board-events.ts`
- `src/research-board-graph.ts`
- `src/research-board-shell.ts`
- `src/research-evidence-dialog.ts`
- `src/research-graph-records.ts`
- `src/research-task-history.ts`
- `src/research-view.ts`
- `src/rich-content.ts`
- `src/synthetic-agent-preview.ts`
- `src/task-card-hover.ts`

Distinguish two replacement transports: `native-reader-transport.ts` and `native-workbench-read-transport.ts` are old pure transport implementations, not DOM renderer classes. They are not used by current production Angular owners (new native-reader contract/store and native-workbench host transport); their old exact-scope/receipt tests must first be checked against the new actual transport. Do not remove security coverage.

Some retiring wrappers re-export canonical helpers; redirect old tests to the actual retained implementation instead of deleting test intent. Examples: `research-board-events -> board-event-journal`, `research-board-shell -> board-projection`, `research-board-graph -> board-card-presentation`, `projected-scrollbar -> scroll-rail-geometry`, `api-statistics -> api-statistics-projection`, `artifact-tab-panel.validateArtifactDocument -> artifact-document.decodeOwnerArtifactDocument`, `rich-content.checkedInlinePng -> rich-png`, `research-graph-records.graphRevisionLabel -> graph-record-labels`, `independent-chat-view.appendStandaloneHistory -> chat-history-assembly`. UI-specific logic (e.g. research board reservation/history rows) requires behavior parity tests against the actual Angular components, not an automatic textual replacement.

## Styles and other asset dependencies

Retain the common SVG registry (`static/icons/**`): Angular prepare-assets stages it, native GPUI design_system includes canonical bytes. Retain these ten CSS files: Angular build and/or owner configurations include them; Rust native_palette includes gallery/browser CSS in its tests. No visual redesign in retirement.
- `static/agent-settings.css`
- `static/api-statistics.css`
- `static/browser.css`
- `static/gallery.css`
- `static/library.css`
- `static/projected-conveyor.css`
- `static/quick-assistant-history.css`
- `static/quick-assistant.css`
- `static/research.css`
- `static/rich-content.css`

Candidate legacy-only CSS:
- `static/independent-agent.css`
- `static/native-independent.css`
- `static/native-research.css`
- `static/synthetic-agent.css`

Candidate legacy-only HTML entry templates (same filenames in Angular outputs are different assets; preserve Angular outputs):
- `static/browser.html`
- `static/independent-agent.html`
- `static/index.html`
- `static/library-preview.html`
- `static/library.html`
- `static/preview.html`
- `static/synthetic-agent.html`

## Actual routes and build ownership

- `app/browser-preview/src/main.ts` starts only the actual Angular dist-preview/browser closure, with real review-marked fixture/daemon; server.ts redirects root to /angular/. `angular_assets.ts` admits only the exact bounded Angular AOT closure. No old ordinary browser route. Existing HTTP tests assert /browser.js and other retired URLs return 404.
- Independent and synthetic research development fixtures load Angular dist-owners/independent-fixture and synthetic-fixture via angular_fixture_assets.ts, not old scripts. Explicit fixture-only conditions remain unchanged.
- `app/vscode/build.mjs` packages Angular library/research/settings/independent/native-research/quick-history owner closures only. Native workbench packaging requires exact Angular approved manifest; its route may be named /browser.html, but that is the Angular compiled entry. Separate native settings/reader-assistant manifests remain.
- Old `ui/webview/package.json` preview script and direct `serve.mjs` were still an ordinary operator-accessible fallback at default 4174, serving old dist HTML/JS. The cutover patch delivered separately makes the generic preview delegate to the real Angular/backend app on 4174 after explicit local fixture review; directly serving legacy samples becomes explicit historical-test-only and cannot occupy 4174. Retain only until test migration; no stale operator preview.
- Old root build.mjs, tsconfig.json and locked package dependencies serve only the imperative historical build/tests after cutover. Do not remove until pure and browser tests are migrated, then remove old mode and root lock/build as a coordinated change. Angular and VS Code use their own pinned dependencies. New canonical UI should not import deprecated renderer solely to share code.

## Tests to migrate/retain before deleting

One external TS test reaches a retired file: `app/vscode/test/permanent_title_actual.test.ts` imports projectBoardProjection through research-board-shell.ts. Switch to retained board-projection.ts and actually rerun the test; it is not included in the current VS Code normal build --test entry list, so add the right independent test command rather than assume it passed. No Angular spec reaches retired modules in this scan.

Historical ui/webview tests are grouped below from actual dist references. Files without explicit retiring references still require review (CSS or dynamic fixture references can be nonliteral). Keep test semantics and source-only test cases, migrate pure tests to canonical modules/Angular tools and DOM/browser tests to actual Angular entries. Never replace interactive/real backend assertions with screenshots only.

### renderer_assertions_to_migrate (31)

- `test/api-result-card.test.mjs` → research-view.js
- `test/api-statistics.test.mjs` → api-statistics.js
- `test/artifact-tab-panel.test.mjs` → artifact-tab-panel.js
- `test/board-expanded-event-regression.test.mjs` → research-board-events.js
- `test/board-presentation-boundary.test.mjs` → research-board-events.js, research-board-graph.js, research-board-shell.js
- `test/board-track-admission-regression.test.mjs` → research-board-shell.js
- `test/browser-host.test.mjs` → browser.html, browser.js
- `test/browser-menubar.test.mjs` → browser-menubar.js
- `test/composer-controls.test.mjs` → research-view.js
- `test/composer-popup.test.mjs` → composer-popup.js
- `test/contracts.test.mjs` → index.html, index.js, preview.html
- `test/coordinator-presentation.test.mjs` → research-board-graph.js, research-board-shell.js
- `test/independent-chat.test.mjs` → independent-chat-view.js
- `test/library.test.mjs` → library-index.js, library-preview.html, library-view.js, library.html
- `test/native-agent-settings-owner.test.mjs` → native-agent-settings-owner.js
- `test/native-reader-transport.test.mjs` → native-reader-transport.js
- `test/native-settings-restore.test.mjs` → browser.js
- `test/native-task-port.test.mjs` → independent-chat-view.js, research-view.js
- `test/native-workbench-read-transport.test.mjs` → native-workbench-read-transport.js
- `test/projected-scrollbar.test.mjs` → projected-conveyor.js, projected-scrollbar.js
- `test/quick-assistant.test.mjs` → legacy-test/quick-assistant-view.js
- `test/research-board-card.test.mjs` → research-board-graph.js
- `test/research-board-events.test.mjs` → research-board-events.js
- `test/research-board-shell.test.mjs` → browser.js, research-board-graph.js, research-board-shell.js, research-task-history.js
- `test/research-graph-records.test.mjs` → research-graph-records.js
- `test/research-layout.test.mjs` → research-view.js
- `test/research-task-history.test.mjs` → research-task-history.js
- `test/rich-content.test.mjs` → rich-content.js
- `test/task-card-details.test.mjs` → task-card-hover.js
- `test/task-header.test.mjs` → research-view.js
- `test/task-history-scope-regression.test.mjs` → research-board-graph.js, research-view.js

### historical_browser_harness (14)

- `test/agent-settings.browser.mjs`
- `test/api-statistics.browser.mjs`
- `test/board-signal.browser.mjs`
- `test/browser.mjs`
- `test/composer-controls.browser.mjs`
- `test/handoff.browser.mjs`
- `test/native-independent-create.browser.mjs`
- `test/native-independent.browser.mjs`
- `test/native-research.browser.mjs`
- `test/native-settings-workbench.browser.mjs`
- `test/native-workbench.browser.mjs`
- `test/quick-assistant.playwright.py`
- `test/run-browser.mjs`
- `test/workbench-sidebar.browser.mjs`

### shared_contract_or_manual_review (13)

- `test/agent-settings.test.mjs`
- `test/artifact-document.test.mjs`
- `test/browser-notifications.test.mjs`
- `test/coordinator-history-presentation.test.mjs`
- `test/handoff-presentation.test.mjs`
- `test/native-index-pagination.test.mjs`
- `test/native-notifications.test.mjs`
- `test/native-task-transport.test.mjs`
- `test/research-evidence.test.mjs`
- `test/sidebar-tree.test.mjs`
- `test/topology-responsive.test.mjs`
- `test/two-phase-conveyor.test.mjs`
- `test/workbench-menu.test.mjs`

## Retirement gate

1. Keep current source and assets durable until all required native/Angular/backend acceptance is complete and the existing approved UI remains intact. Do not delete the code just because unreachable from production today.
2. Migrate all retained historical pure contract tests, concrete DOM/keyboard/drag/click/IME tests and real HTTP/native scope-revocation tests to actual Angular and canonical shared seams. Preserve external actual title fixture and security regressions.
3. Record fresh actual Angular entry/owner build, renderer-boundary test, VS Code bundle/package, browser-preview HTTP actual daemon/fixture tests, and native manifest plus live owner paths. Verify exact build graph after retirement; no old route must be available to ordinary operator. Preserve disabled interactive HTML runtime until independently accepted.
4. Remove only the listed retired TypeScript and historical static assets after parity, update tests and old README/doc references, retire obsolete build/server/package tooling when no tests depend on it. Preserve shared contracts, CSS and SVGs. Then perform actual cross-owner regression and normal merge under the existing dev policy.
