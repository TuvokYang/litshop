# Imperative WebView retirement: behavioral coverage migration matrix

Status: source audit only. Existing Angular spec names and actual host/HTTP
entry points were inspected. **A listed test is evidence of corresponding
coverage, not a claim every old assertion migrated or a new test run.**
Do not delete old source/tests until the identified missing behavior and
behavioral regressions are completed and accepted.

All short Angular spec paths below are relative to `ui/webview/angular/src/`.
Historical test names refer to `ui/webview/test/`. The separate dependency
manifest enumerates every retired path, actual caller and CSS/icon ownership.

## One external actual test: migrated without changing assertions

`app/vscode/test/permanent_title_actual.test.ts` imports the retained
`board-projection.ts` directly, instead of the retired
`research-board-shell.ts` re-export. The actual lines asserting authored title,
permanent title, fresh/stale overview, same-board selected task, exact
project/generation and read-only capability are unchanged.

Its real fixture is
`crates/litshop-rpc/tests/research_role_summary_actual.rs`:
the Rust scheduler commits a permanent summary in a real isolated scheduler
journal, passes a fresh-title case to the actual TS test, mutates the task TODO
incorporating a new revision, and passes the stale-overview case again.
No provider or login is involved. The focused build helper does not rebuild
the VSIX or Angular and checks the esbuild dependency metafile includes the
canonical board projection and no retired shell.

```sh
node app/vscode/test/build-permanent-title-actual.mjs /absolute/temp/permanent_title_actual.test.cjs
LITSHOP_TEST_VSCODE_PERMANENT_TITLE_ENTRY=/absolute/temp/permanent_title_actual.test.cjs \
  cargo test -p litshop-rpc --test research_role_summary_actual \
  actual_daemon_projects_assigned_roles_and_current_summary_without_fabricating_actor -- --exact
```

The focused bundle was built with the actual current TS dependencies (408 KiB).
The test entry was runnable but skipped without a fixture. The existing Rust
test executable is not available (only dep-info and empty rmeta files); the
existing marked synthetic board fixture has pending tasks rather than this
fresh/stale summary pair. No new heavy Rust build was run. Thus the migrated
real fixture **still needs its actual test run**; do not count the direct
opt-in skip as a pass.

## Primary matrix: all 34 candidate source files

| Old source | Existing Angular / current host test coverage (actual names) | Remaining retirement acceptance |
|---|---|---|
| agent-settings-index.ts | features/agent-settings/settings-owner.spec.ts; shared/owner-mount/vscode-owner-port.spec.ts; features/native-settings-window/native-settings-window.spec.ts | Compare owner readiness/disposal and real settings browser behavior; no obsolete entry in VSIX |
| agent-settings-view.ts | features/agent-settings/agent-settings-panel.spec.ts; features/native-settings-window/native-settings-window.spec.ts; features/native-settings/native-settings.spec.ts | Historical browser modal layout, provider role/default fields, actual keyboard and interaction parity; keep all pure settings contract tests |
| api-statistics.ts | features/api-statistics/api-statistics.spec.ts; shared/modal/modal.component.spec.ts | Keep all 4 pure bin tests (hour/day, weighted cache, unknown vs zero); compare actual historical chart geometry/focus |
| artifact-tab-panel.ts | features/artifact-panel/artifact-panel.spec.ts; features/artifact-diff/artifact-diff.spec.ts; features/native-workbench/native-artifact-owner.spec.ts | Retarget validation test to artifact-document; verify actual private owner/source/preview/diff and revoke behavior; interactive JS remains intentionally unavailable |
| browser-menubar.ts | shared/workbench-chrome/workbench-chrome.spec.ts; features/native-workbench/native-chrome-owner/native-chrome-owner.spec.ts | Real browser keyboard focus and stale native menu clicks; preserve all workbench-menu contract tests |
| browser.ts | features/browser-workbench/browser-workbench.spec.ts / browser-workbench-store.spec.ts / native-library-pagination.spec.ts / native-project-pagination.spec.ts / native-reference-open.spec.ts; shared/workbench-layout/workbench-layout.component.spec.ts | Native settings return to exact previous reader/task, actual layout, all real HTTP paging/search/reload flows; see explicit gaps below |
| composer-popup.ts | features/capability-popover/capability-popover.spec.ts; features/research-composer/research-composer.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts | Test actual popup Escape/Tab/outside click without stealing focus or interrupting IME for each enabled menu |
| handoff-card.ts | features/handoff-evidence/handoff-evidence.spec.ts | Real sender/receiver role/card, exact counterpart navigation, overlay and private handoff detail; preserve shared handoff-presentation tests |
| independent-agent-preview.ts | features/independent-fixture-owner/independent-fixture.spec.ts; app/browser-preview/test/independent_agent.test.ts | Actual HTTP→daemon→local ACP/SQLite and browser real input acceptance; normal preview must not expose fixture write routes |
| independent-chat-view.ts | features/independent-chat/independent-chat.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts; features/independent-fixture-owner/independent-fixture.spec.ts | Historical native connect/create, menu/caret and actual read/write fences; retarget appendStandaloneHistory test to chat-history-assembly |
| index.ts | features/research-panel/research-panel.spec.ts; core/library-owner.spec.ts; shared/owner-mount/vscode-owner-port.spec.ts; angular/test/renderer-boundary.test.mjs | Verify actual separate owner entries and no synthetic fallback; historical assistant component moves to separate owner |
| legacy-test/quick-assistant-view.ts | features/quick-assistant/quick-assistant.spec.ts; features/native-reader-assistant/reader-assistant.spec.ts / reader-assistant-physical-port.spec.ts; features/quick-history/quick-history.spec.ts | Distinct old synthetic quick assistant versus actual native reader assistant; verify real drag/focus and live translation/assistant lifecycle; preserve quick-assistant contract/controller tests |
| library-index.ts | core/library-owner.spec.ts; core/read-only-library-port.spec.ts; features/library/library-panel.spec.ts | Verify actual VS Code native library owner entry and no old HTML in package |
| library-preview.ts | features/browser-workbench/browser-workbench.spec.ts; actual app/browser-preview/test/server.test.ts | Retired fake gallery isn't a product feature; preserve separation assertions rather than reintroduce fake rows |
| library-view.ts | features/library/library-panel.spec.ts / library-inspector-split.spec.ts; features/native-reader-owner/native-reader-owner-panel.spec.ts; features/browser-workbench/native-reference-open.spec.ts / native-library-pagination.spec.ts / sidebar/native-collection-tree.spec.ts | Exact attachment/note clicks, selected focus/caret, sealed research results and real metadata/search; preserve library-contract tests |
| native-agent-settings-owner.ts | features/native-settings/native-settings.spec.ts; features/native-settings-window/native-settings-window.spec.ts; features/agent-settings/settings-owner.spec.ts | Old native read-only close/restore semantics with true physical clear, unknown request and saved MCP text; compare old all 9 cases |
| native-independent-index.ts | features/independent-chat/independent-chat.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts | Actual independent owner enabled connect/send/stop/close, exact revision, IME; preserve real VS Code backend tests |
| native-reader-transport.ts | features/native-reader/native-reader-store.spec.ts / native-inspector-contract.spec.ts; features/native-reader-owner/native-reader-owner-panel.spec.ts; features/browser-workbench/native-reference-open.spec.ts | New actual Angular receiver/write fence and physical open route must retain all three old private-top-frame/ready/once tests; old helper isn't shared by production |
| native-research-index.ts | features/native-research-owner/native-research-panel.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts; features/research-panel/research-panel.spec.ts | Actual start/send/stop/close/replacement, historical observer vs live authority, IME and scoped native records |
| native-workbench-read-transport.ts | features/native-workbench/native-read-host.spec.ts; features/browser-workbench/browser-workbench-store.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts | Old generic read-message queue is different from current native private fetch transport. Keep old 6 negative tests until actual replacement tests cover fixed routes, bounds, cancellation/revocation, out-of-order replies and no browser-only operations. |
| native-workbench.ts | features/native-workbench/native-read-host.spec.ts; features/native-workbench/native-chrome-owner/native-chrome-owner.spec.ts; features/native-workbench/native-task-owner/native-task-owner.spec.ts; features/browser-workbench/browser-workbench.spec.ts | Actual complete owner mode/ready/clear lifecycle, not a claim that markup alone replaces live native controller |
| preview.ts | actual app/browser-preview/test/server.test.ts; angular/test/renderer-boundary.test.mjs | Generic preview now real Angular; retire explicitly historical synthetic sample after browser regression migration |
| projected-conveyor.ts | features/research-board/event-track/event-track.spec.ts; features/research-board/signal-overlay/signal-overlay.spec.ts | Retain the 12 pure two-phase-conveyor tests; port fractional/drop/continuous geometry repeated-frame assertions and actual drag/scroll/viewport performance where not already tested |
| projected-scrollbar.ts | features/research-board/event-track/event-track.spec.ts; shared/workbench-layout/workbench-layout.component.spec.ts | Preserve pure slanted geometry (scroll-rail-geometry) tests, exact old SVG drag/wheel/keyboard inverse, interruption/disposal and hit-only rendering; generic layout separator test is not equivalent |
| research-board-events.ts | features/research-board/event-track/event-track.spec.ts; features/research-board/signal-overlay/signal-overlay.spec.ts; actual app/browser-preview/test/server.test.ts | Retarget decoder/projection tests to board-event-journal; preserve expanded main/child structural event and exact fingerprint negative assertions |
| research-board-graph.ts | features/research-board/research-graph.spec.ts; features/research-board/hover-detail/hover-detail.spec.ts; features/research-board/signal-overlay/signal-overlay.spec.ts | Retarget pure board card tests to board-card-presentation; actual topology/drag/zoom/pointer and role/card geometry across view widths |
| research-board-shell.ts | features/research-board/research-graph.spec.ts; features/research-board/event-track/event-track.spec.ts; features/research-panel/research-panel.spec.ts; features/browser-workbench/browser-workbench-store.spec.ts | Missing exact old task-history pane behavior and failed-baseline/event retry regressions; actual permanent-title fixture migrated but needs run |
| research-evidence-dialog.ts | features/handoff-evidence/handoff-evidence.spec.ts; shared/modal/modal.component.spec.ts | Preserve exact path/locator/verification source checks, denial, aborted lazy evidence query and actual modal close/focus |
| research-graph-records.ts | features/graph-records/graph-records.spec.ts; shared/modal/modal.component.spec.ts | Retarget graphRevisionLabel to graph-record-labels; actual modal tabs and pinned/actual graph records tested |
| research-task-history.ts | Partial: features/browser-workbench/sidebar/sidebar.spec.ts (tree identities) and features/research-panel/research-panel.spec.ts (selection) | **Missing equivalent independent board task chronology.** Old panel orders verified createdMs desc, unknown time at end, terminal tasks remain, ended/invalidated times visible; focus/DOM stable after reorder and stale rows cannot select. Sidebar hierarchy is not this feature. Preserve old tests and implement explicit Angular board history parity. |
| research-view.ts | features/research-conversation/research-conversation.spec.ts; features/research-composer/research-composer.spec.ts; features/research-panel/research-panel.spec.ts; features/native-research-owner/native-research-panel.spec.ts; features/api-statistics/api-statistics.spec.ts | API completion card exact receipt/duplicate proof and distinct call-vs-turn timing; structured task-reference copy/header, archive state, role alignment and live-to-history behavior; complete actual Chromium geometry and IME tests |
| rich-content.ts | shared/message-content/message-body.spec.ts; shared/message-content/rich/rich-fence.spec.ts; features/research-conversation/research-conversation.spec.ts; features/independent-chat/independent-chat.spec.ts | Preserve Markdown task list/table/code/emphasis, exact PNG CRC/dimensions, inert HTML details, malformed input preservation and budget regressions; rich HTML artifact scripts remain intentionally held |
| synthetic-agent-preview.ts | features/research-fixture-owner/synthetic-fixture-owner.spec.ts; actual app/browser-preview/test/synthetic_agent.test.ts | Actual controlled HTTP→daemon→local ACP fixture and rendered child/coordinator board; no fabricated execution |
| task-card-hover.ts | features/research-board/hover-detail/hover-detail.spec.ts; features/research-board/research-graph.spec.ts | Exact delayed hover/loading/abort and narrow viewport clamping; keep pure task-card-details/client tests |

## High-priority gaps before retirement

1. **Actual permanent title fixture**: need fresh and stale runs from the
   existing Rust test (focused TS entry and canonical projection now ready).
   The current Angular hover and sidebar tests contain permanent title data,
   but that is not equivalent to the actual durable scheduler/RPC test.
2. **Board task history pane**: no equivalent ordered history component was
   identified in the current Angular graph/sidebar source. Retain and migrate
   the chronological history, real title/timestamps/role/status, terminal rows,
   stable identity/focus, and exact selection admission. Do not merely show
   task sidebar tree or attempt history; they have different semantics.
3. **Board stream failure/retry**: old board-track-admission-regression
   checks failed event admission can retry exactly the same event, failed
   baseline can retry, conflicting already admitted receipt cannot be replaced.
   New event-track tests cover real gap/scope/receipt/geometry/row stability,
   but do not directly inject all those failure paths. Port those three
   assertions (or prove the new atomic mechanism prevents entry before
   projection failure and test that specific boundary).
4. **Archive API completion rendering**: Angular conversation store contains
   completion and history projection; existing conversation spec directly
   checks no fabricated completion and no repeated history while live. Old
   api-result-card tests separately require one completion only with exact
   archived duplicate witness, actual invocation start/end (not turn times),
   no duplicate SVG, and real rich writer content. Add exact Angular render
   tests for those specific old assertions, including same report text versus
   actual receipt identity; do not assume duplicate prose establishes identity.
5. **Physical interactions**: preserve real-browser cases covering approved
   narrow-width layout, drag/zoom/diagonal scrollbar, popup focus, Chinese IME,
   actual nested side panels and settings lifecycle. TestBed business logic
   and simulated DOM identify many regressions but are not physical browser
   or native-owner acceptance. Reuse the canonical Angular actual backend
   page/fixtures; do not run the old sample for user inspection.
6. **Native replacement read ports**: audit old native-reader-transport and
   native-workbench-read-transport tests against the current exact private
   host protocol. Unused source can be retired only after the new transport
   preserves admission, bounds, one-use/revocation and cancelled/late request
   handling. Do not weaken strict source-level route restrictions.

Retain pure source tests (contracts, exact authority, scope, board projection,
role/presentation, two-phase conveyor, topology, history, artifact digests,
model metadata and native menu) and migrate their imports to the canonical
shared modules. They still provide useful regression coverage even when
their old DOM wrapper has no production dependencies.

## Verified follow-up: January 2, 2027

This section supersedes the stale coverage statements above, not the
retirement requirement. At the global built-in capability checkpoint,
the complete Angular suite ran against actual compatible local daemon
projections: **51 files, 283 tests passed, zero skipped**. The browser
preview production AOT build and service build succeeded. That daemon is
a compatible assembled build, not the entire latest backend, and jsdom
is not physical browser acceptance.

The next focused run passed **8 files, 76 tests**, including the updated
Rules modal and the following direct historical behavior mappings:

- `board-task-history.spec.ts`: existing ordered task history and actual
  board-task selection (four tests in the complete run).
- `event-track.spec.ts`: existing admission failure/retry and conflicting
  receipt checks, plus the new keyboard interruption of in-flight wheel
  animation, wrong pointer rejection and exact rail navigation.
- `research-conversation.spec.ts`: existing archived-completion assertions,
  actual structured task clipboard payload, permanent title/overview
  revision handling, late clipboard result, and coordinator statistics
  modal with exact main conversation history, generation/revision fences,
  focus restoration and no live command. Project-level coordinator history
  can now chart when selected using its actual separate main identity;
  task-level child history remains separately fenced.
- `library-panel.spec.ts`: same item ID with changed revision, old-page
  retirement/external focus, actual empty metadata and reviewed DOI
  affordance, sparse sealed research result pagination and honest archive
  versus current/scientific validation state.
- `quick-assistant.spec.ts`: exact compact control order, plain/inert text,
  active stop inside composer, actual owner-bound actions and no fabricated
  completion card.
- `native-reader-store.spec.ts`: malformed owner edges, consume before
  reentrant post, old completion cannot settle a new request, and late
  callback cannot revive the destroyed owner.

Retain all historical source and tests until corresponding acceptance is
met. The old physical browser tests remain intentionally retained; exact
real browser PDF/HTML rendering and return-to-view, drag, resize, IME,
focus and native clipboard/pointer inputs still need physical execution.
Current component tests do not establish full physical read-port worker
queue/revocation/teardown. The actual permanent-title scheduler fixture
must be run against the complete current backend after source freeze.
The user requested all remaining functionality complete before merging;
the feature branch is not released to dev.
