# Angular: archived task artifact presentation and private owner contract

This is a source candidate alongside
`research_results_ui/task_artifacts.rs`. It is **not** an ordinary HTTP
artifact endpoint or a completed native surface integration. No files,
project identifiers, permissions or provider identity have been added to
the current WebView2 task/reader/settings channels.

## Actual owner boundary

The currently checked native workbench has private reader, live task and
settings channels, but none owns `Dialog::Detail`'s verified
`ResultSelection`. Reusing them would allow a stale/live-task selection to
impersonate an archived result. The existing sealed-result detail owner is
the only genuine authority; it remains responsible for selection, the
`Controller` lifecycle, immutable evidence read and worker cancellation.

The Angular module `features/archived-task-artifacts` exposes
`mountArchivedTaskArtifacts(element, port)`. Only a trusted result-detail
native child surface may supply the private port. The module is deliberately
not included in public preview or native workbench bootstrap; mounting without
the injected owner renders no content and has no dispatch path. No global
window interface, HTTP route, direct RPC, provider config, raw file
reader, new permission or graph-derived result selection exists here.

The adapter subscribes synchronously before Angular bootstrap, reuses
`mountOwnedComponent`, and retires on mount failure or teardown. The
test-only injected port must never be shipped as a runtime route.

## Exact private transport contract for native wiring

A physical child surface must bind its own opaque 256-bit `binding`
and the existing controller's actual fresh opaque `resultView` (UUIDv4).
Do not embed them in URL fragments, path, text, or ordinary browser routes.
The parent result owner creates them only after the actual verified
selection is current, and independently retires them on result/library change,
back, close, worker timeout, frame navigation or native owner destruction.

The child SDK receives only a bound private port (not a generic shared
IPC object):
- `current()` checks the physical surface and exact bound result owner.
- `attach(deliver)` subscribes to that surface's exact owner messages; may
  deliver the initial ready snapshot synchronously.
- `issue(request,activation)` dispatches the typed command only from a
  genuine user click. The DOM Event remains local to the renderer adapter,
  is never serialized or treated as a host proof. Native admission still
  independently verifies physical sender, current owner, current request/
  revision fence and its existing approved user-action boundary.
- `retire()` releases this scope and cancels its native jobs; it does not
  control another result view.

Wire frames have closed keys and version 1:
- Snapshot: `{version,type:"sealed-task-artifact.snapshot",binding,resultView,
  revision,requestId,projection}`. Fresh mount starts at revision >=1,
  requestId null, controller freshly bound, page 0, attempt null, never
  an auto-selected file. Projection is exactly Rust's camelCase serde
  shape (actual roles snake_case, optional fields represented by null).
- Request: `{version,type:"sealed-task-artifact.request",binding,resultView,
  expectedRevision,requestId,command}`, command is one of
  `{kind:"page",page}`, `{kind:"select",taskChoice}`,
  `{kind:"read",attemptView,fileChoice}`.
  Native checks exact version/type/keys, canonical scope/aliases, strictly
  increasing safe integer revision, current offered page/task/file, one
  in-flight request and unique requestId, then consumes admission before
  performing any work. Page is a bounded metadata-only call to existing
  controller.projection(detail,page); it must not dispatch a read or select.
  Select and Read map directly to the existing Rust controller typed Intents
  and actual native bounded worker; no additional archive discovery.
- Terminal correlated snapshot returns same binding/resultView,
  revision > previous, same requestId, exact resulting controller projection.
  No intermediate/unsolicited snapshot is needed: Angular reflects local
  pending state and the native owner sends only the authoritative terminal
  result after install/verification. A refusal/timeout or uncertain delivery
  must retire and clear; no automatic retry. Current result changed means
  old mount dies; construct a fresh owner/mount instead of rebinding.
- Clear: `{version,type:"sealed-task-artifact.clear",binding,resultView,revision}`,
  not lower than the last accepted revision. This retires scope permanently.
  Native must independently clear physical content/cancel jobs on destruction,
  even if renderer never receives clear.

Native must bound projection serialization (required maximum 256 KiB;
24 tasks/page, 4096 tasks total, 128 files, 8 MiB each, 2 MiB read limit,
8192-byte source preview before control sanitation). The TS adapter validates
exact keys, aliases, limits, relative display paths, actual role/status and
attempt availability, stable immutable page rows and files, a terminal
correlated selection/read, consumed alias and no unexpected preview paths.
A successful selection is a lookup, not proof of a file. Only an authoritative
ready attempt returned by the existing controller can render file options;
unavailable has no files or preview. Page changes preserve the selected
attempt exactly. A different fresh attempt uses a fresh opaque ID.
The renderer caps a surface at 4096 issued commands, refuses synthetic clicks,
deduplicates in-flight requests, disarms on invalid same-scope payloads,
ignores stale/foreign/replayed frames, and clears data on retirement. It does
not grant authority; native must revalidate every request.

The UI is a bounded inline result-detail section, not a redesign of
the board, reader, research conversation or top-level menu. It uses neutral
theme tokens, full-row controls, stable Angular tracked rows, no internal IDs,
no fabricated role or timestamp (the source archive's current task option
projection does not have those fields), no bold titles and no duplicated
research-group results. File content is text interpolation in a pre element
only, never HTML execution/iframe/markdown interpretation; binary shows
size only. No workspace is restored and no task receives a live capability.

## Validation and required native entry wiring

Source tests added in `archived-task-artifacts.spec.ts`:
- closed actual-DTO field names, bounds, no absolute/traversal path, malformed
  preview, no unauthorized task status/research-group fallback;
- exact current scope/one-use request/receipt/immutable file alias,
  synthetic gesture refusal, stale/foreign replies, consumed alias,
  missing provenance, pending clear, duplicate across page;
- actual Angular TestBed component no-provider refusal, controlled owner
  rendered task/one-use file behavior, stable rows, inert markup, disposal;
- actual shared mount synchronous subscription, sibling preservation,
  synthetic click refusal and late reply after destruction.

These are source tests; no new Angular compile or test has been executed in
this isolated task. Test command after normal candidate integration:
`npm --prefix ui/webview/angular test -- --include='**/archived-task-artifacts.spec.ts'`.
The controlled injection is not physical owner acceptance.

Remaining integration is specifically a native sealed-result detail child
surface with its own exact route/physical witness and build asset, ready
handshake before bootstrap, closed host decoder and existing controller
dispatch adapter. There is no existing private child surface carrying
verified sealed-result selections; do not repurpose native settings/live
task/reader capability, expose a generic result-by-ID API, or silently fall
back to old GPUI rendering. Use the same result-dialog job/lifetime/selection
and existing verified archive bytes as the genuine native acceptance fixture;
run real select→prepare→read once, missing proof/unavailable, separate group
evidence, page only, owner retirement while reading and stale same-result
reopen. Until that is connected and verified, this module is merely a
reusable Angular candidate and the release must not claim all archived
results are rendered through Angular.
