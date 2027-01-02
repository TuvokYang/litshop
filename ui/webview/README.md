# Litshop shared research Webview components

Actual reusable DOM/TypeScript components, not a second Agent runtime or a new design mock. The bundled rich renderer uses pinned local Marked, parse5 and KaTeX dependencies; it has no runtime network or CDN dependency. The base CSS and selected vector assets are carried from the approved design gallery snapshot 5e482cc / its then-current asset state; research.css applies only host sizing, message alignment and task overlay changes. Role icons and controls use the same SVGs. This is a frontend slice, **not** a completed WebView product or file/RPC bridge. Alpha32 currently does not advertise an Agent/workspace bridge.

## Build and preview

**For actual backend-connected inspection:** use [the local browser preview](../../app/browser-preview/README.md), which runs real `litshopd` and reloads these shared source assets. The isolated component sample below is only for component tests and is not the application preview.

For isolated component tests, from this directory:

    npm ci --ignore-scripts
    npm test
    npm run preview

A locked local install is required for rich rendering and esbuild 0.24.2. When an approved existing TypeScript 5.7.3 installation is available, it may be reused after the locked install:

    TSC_JS=/absolute/local/typescript/lib/tsc.js npm run build
    node --test test/*.test.mjs
    PORT=4174 HOST=127.0.0.1 node serve.mjs

Open **/preview.html** (or /): it deliberately uses an explicitly labeled synthetic fixture through the SAME ResearchView class and host contract. It never connects to a real Agent. **/index.html** is production, renders no dummy project/conversation/permission/statistics, and waits for a real host snapshot. A host without a usable task bridge sends research.clear or does not supply a snapshot. Do not deploy preview.js or preview.html as production. To run real headless integration tests if Chromium is installed:

    EVIDENCE_DIR=/tmp/litshop-webview-proof node test/browser.mjs

For the **complete browser interaction regression**, use the separate command:

    CHROMIUM=/absolute/path/to/chromium EVIDENCE_DIR=/tmp/litshop-webview-proof npm run test:browser

This runs every current interactive browser suite sequentially (settings, statistics, board, composer, handoff, independent and research native host entries, and sidebar), and fails if a suite fails or the browser cannot start. Each uses its own temporary fixture; this is separate from real litshopd RPC acceptance and physical GPUI testing. Never count Node-only tests as browser passes.

The browser test starts its own independent loopback server and exercises progress overlay, input, authorization, responsive width, and the empty production entry. In the original build environment the Chromium wrapper had no executable (/usr/lib/chromium/chromium missing); Node tests were run, but the actual browser test must run on a machine with Chromium. No mock result is a claim of browser validation.

## Host boundary

Host may instantiate ResearchView(root,host,iconBase) or load index.js (uses a native VS Code acquireVsCodeApi bridge when available). No browser network/file APIs, no local filesystem paths in structured file references, no automatic permissions or provider login. For a VS Code native Webview the host rewrites static stylesheet/script URIs and CSP using asWebviewUri/cspSource; do not grant external network access.

- research.ready: frontend announces version 1 to the host.
- Host message research.snapshot, version 1, carries a ResearchSnapshot (contracts.ts) for exactly one project/task and monotonically increasing revision. Host sends research.clear to clear the view; a task switch must come from the trusted host. Host sends actual reported stats only, actual tool/Agent choices, approved permissions, actual committed summary and TODOs. Numeric omission means unavailable, not zero. Source snake_case → camelCase mapping belongs to the host adapter.
- User intents research.intent, version 1, include projectId, taskId, expectedRevision, unique view-local requestId and typed Command. Host MUST enforce real identity/revision, dispatch policy and authority. Frontend is presentation, never a capability grant. A submitted draft remains local until the host returns submissionResult {requestId, accepted}; host advances revision on acknowledgement or rejection. A rejection retains the draft. A real host must report accepted/rejected results; unresolved requests must not silently become new execution intents.
- WorkspaceFileRef contains opaque workspaceId, generation, relativePath, optional exact SHA-256. The adapter rejects drive/UNC/file URI, traversal and incompatible normalized paths. The actual host must validate the authorized workspace, generation, path, identity and current operation rights, resolve locally, and never send the resulting absolute filesystem path back across this boundary. No string file paths are inferred from untrusted prose.
- Only declared actual choices and actions display. User/coordinator input aligns right (70% max), API result aligns right (90% max), shared column ≤780px, task summary optional, progress overlay scrolls within conversation and does not displace the composer; draft input stays 3–6 rows, independently scrollable; child-task identity is the actual host task ID. No sample quota or simulated action appears in the production entry.

## Read-only progress projection (Alpha32)
`ResearchSnapshot.progress` is additive, carries actual project/task counts,
bounded task/TODO/attempt projections and recorded-turn evidence. For project
selection use the project ID as the snapshot taskId and set selection=project;
no synthesized task status is displayed. For task selection use exact task ID.
With transcriptAvailable=false, messages and all Agent/write affordances must
be absent; the renderer shows real progress records in the same column and no
composer. The native host task tree remains primary navigation. An optional
project row may issue select_task only when canSelectTask is true; host validates
membership, current revision and selection before fetching another snapshot.
Partial/unknown measured effective work is separate from wall-clock duration.
A latest recorded turn is not total/live statistics; token basis and actual
provider/native counts are retained. Missing fields are not inferred. A bounded
page is not represented as the full set: use host aggregate counts and hasMore
flags. These are presentation types, not a separate task store or runtime.

## Receipt-based artifact actions
The shared component does not implement another source editor, PDF viewer, HTML
iframe or browser. VS Code opens a verified artifact in its existing native
editor/preview; another native host may use its already-existing artifact dock.
Present metadata via `ArtifactRef`: exact canonical durable receipt UUID,
current project ID, opaque workspace ID, positive generation, validated portable
relative path and mandatory SHA-256. A document handle is a host-issued opaque
session capability, not a URI or resolved local path. Metadata without a handle
or live capability is a non-actionable row. Legacy `message.file` and attachment
path labels are plain text, not arbitrary file open commands.

The host advertises **actual** per-kind modes in `artifactCapabilities` and issues
modes for each receipt independently. The renderer shows only their intersection.
An artifact click emits `open_artifact` with exact published receipt and
`open` (read-only native open) or `preview`. `matchArtifactIntent` is a first
layer for host adapters: exact project/task/revision/current row, digest,
generation, capability and opaque handle. The native owner still must establish
the real live session, check ticket and workspace lease, verify durable committed
receipt/bytes, reject revoked/stale/superseded handles, and consume the handle or
authorize repeat opening under its own rules. Never resolve an untrusted path
from the UI or agent text, launch a URL, or pass host absolute paths back to the
projection. Native `OpenDocument` must be wired and advertised only after these
checks exist. The current reverse RPC declares this operation but does not yet
implement it; therefore the production VS Code adapter must not advertise it.

Interactive HTML/JS preview remains a native isolation task. It needs separately
verified sandboxing (no host API, credentials, ambient local reads, network,
popups, or unreviewed external resources). A filename/HTML mime or installed
extension does not establish that capability. Do not mount a script, HTML string,
file URL or artifact iframe in this shared WebView. The isolated fixture tests
intent dispatch only, and never opens a real file or runs artifact code.

## Shared literature list and detail
`library.html` / `library-index.js` is the production entry; it waits for a real
host `library.snapshot`, never imports the fixture, and sends `library.ready`.
`LibraryView` can also be mounted directly for detail-only mode beside an
existing native tree. `library-preview.html` uses the same component with
clearly labeled synthetic data and demonstrates intent routing only. No actual
library is opened or modified.

`LibraryItemSummary` and `LibraryItemDetail` follow existing typed RPC. Convert
protobuf uint64 revision to its exact positive decimal string (never Number).
Unwrap OptionalString values only when present. Read RPC supplies title, creators,
DOI, publication, date, type, attachment/note/annotation counts. Metadata such
as tags, collections, URL and abstract is only displayed when the actual
writer-mode editable projection supplied those values. Counts >0 are passive
icons, not fake child entries; per-child identities/content are not in this RPC.
No author column is fabricated from list summaries. No links or absolute paths
are opened by this component.

The host uses a monotonic viewRevision (safe integer), selected exact item ID,
and may omit the list in detail-only mode. Selection or paging is an intent,
not optimistic selection or automatic remote search. The Add dropdown opens
only for missing whitelisted fields of a writer-authorized detail with exact
manifest SHA-256; existing fields can request Edit. The intent is a request for
the existing native metadata review flow, not a mutation. `matchLibraryIntent`
checks exact current view/item/revision/digest and presence/absence of the field.
Host must independently re-fetch and compare the exact editable projection,
use the existing metadata dialog for that field, preserve all other values,
create a native operation ID and run the existing review/commit pipeline. The
host alone can approve, commit, cancel or recover; never accept a model-supplied
draft or silently treat an editing request as permission. Unsupported actions
remain hidden. Labels are Chinese/English, and empty information is suppressed.

## Shared composer baseline
The gallery CSS is byte-for-byte the approved gallery revision 5e482cc
(SHA-256 `c9f9a25b5acbd413f3515e0675df30f9f520bcc4a9a75738e809692155714357`).
The component has exactly the approved placement: project permission above,
three-to-six-line textarea, context hint and queue/mic/send inside, @ and attach
then Agent/model/thinking in the single lower strip, center statistics and right
quota/balance/context ring. Shared host-only sizing and the user-requested
neutral focus are the overriding geometry exceptions. Where the actual host has
no voice/context/Agent capability, do not simulate a button. Context and voice
selection dispatch typed host intents only; no audio capture or context file
authorization is implicit. Queue appears only with a nonempty draft and an
advertised queue mode. The artifact path is one native-open/preview link, or
non-actionable text; viewer controls stay in the actual viewer header.

Top-level conversation statistics are actual cumulative rounds and tool calls
and optional actual current-turn TPS. Never substitute average TPS for current
speed. The separate latest recorded turn keeps its own stats scope.

## Actual-browser development hot reload
The browser bridge may advertise its atomic built asset snapshot via fixed
`GET /api/preview/assets-version` with the existing preview header. Both
`cssRevision` and `jsRevision` are lowercase SHA-256 hex. The client polls only
while visible and no actual selection request is in progress. CSS-only change
loads all four existing same-origin stylesheet links using the exact revision
query, then swaps them in one turn, preserving DOM, scroll, draft and selection.
JavaScript/assets change reloads the page. Only the current opaque project,
task or item UUID and navigation mode are retained in tab-local sessionStorage;
no metadata, transcript, generation, content, paths or credentials. On reload
the real list and current generation/revision are fetched anew before selecting
an exact matching ID. No unavailable/missing item is silently rebound by title.
If no asset endpoint exists, the normal real backend remains usable.

## Tool/API rich content

`renderRichContent(target, text)` interprets bounded Markdown (GFM paragraphs, emphasis, lists, task checkmarks, quotes, code, tables), explicit fences `latex`/`tex` (local KaTeX rendered to native MathML), `svg` (simple standalone vector geometry and labels), `png` (canonical base64 PNG), and `html` (inert whitelisted structural HTML). Ordinary inline PNG data URLs and safe inline SVG/HTML are supported too. Formula source is limited to 8 KiB, the raw rich message is limited to 256 KiB, safe SVG to 64 KiB, PNG bytes to 160 KiB with 2048-axis / 1-megapixel limit, and DOM construction to 4,000 nodes, 48 levels, 32 special items. Invalid/unsupported fenced content falls back to source text, and omitted external or prohibited content is labeled. Oversize input remains readable as literal source, not a truncated render.

Rendered elements never receive arbitrary HTML, classes, IDs, styles, URLs or event handlers. No relative or external image/path is loaded; links are visible non-navigating text. SVG excludes animation, CSS, href/use, foreignObject, scripts, arbitrary filters and external resources. PNG permits a bounded static chunk subset with signature and CRC checks; unsupported metadata/animated PNG is not rendered. HTML supports native details/summary disclosure, but arbitrary JavaScript and network-capable forms/iframes are **not** executed; there is no connection to the host or native bridge from tool content. KaTeX trust is disabled and MathML is reconstructed from a closed tag/attribute set. It uses the browser's native MathML typesetting, not an external font. All bundled third-party license notices are preserved in the locally generated rich-content.js. The only CSP change is research page `img-src data:` for checked PNG; script, network and frame authority is unchanged.
