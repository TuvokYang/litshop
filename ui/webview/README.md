# Litshop shared research Webview components

Actual reusable DOM/TypeScript components, not a second Agent runtime or a new design mock. No runtime npm dependencies. The base CSS and selected vector assets are carried from the approved design gallery snapshot 5e482cc / its then-current asset state; research.css applies only host sizing, message alignment and task overlay changes. Role icons and controls use the same SVGs. This is a frontend slice, **not** a completed WebView product or file/RPC bridge. Alpha32 currently does not advertise an Agent/workspace bridge.

## Build and preview

From this directory:

    npm ci
    npm test
    npm run preview

TypeScript 5.7.3 is the only build dependency. When an approved existing TypeScript installation is available, avoid installation by running:

    TSC_JS=/absolute/local/typescript/lib/tsc.js npm run build
    node --test test/*.test.mjs
    PORT=4174 HOST=127.0.0.1 node serve.mjs

Open **/preview.html** (or /): it deliberately uses an explicitly labeled synthetic fixture through the SAME ResearchView class and host contract. It never connects to a real Agent. **/index.html** is production, renders no dummy project/conversation/permission/statistics, and waits for a real host snapshot. A host without a usable task bridge sends research.clear or does not supply a snapshot. Do not deploy preview.js or preview.html as production. To run real headless integration tests if Chromium is installed:

    EVIDENCE_DIR=/tmp/litshop-webview-proof node test/browser.mjs

The browser test starts its own independent loopback server and exercises progress overlay, input, authorization, responsive width, and the empty production entry. In the original build environment the Chromium wrapper had no executable (/usr/lib/chromium/chromium missing); Node tests were run, but the actual browser test must run on a machine with Chromium. No mock result is a claim of browser validation.

## Host boundary

Host may instantiate ResearchView(root,host,iconBase) or load index.js (uses a native VS Code acquireVsCodeApi bridge when available). No browser network/file APIs, no local filesystem paths in structured file references, no automatic permissions or provider login. For a VS Code native Webview the host rewrites static stylesheet/script URIs and CSP using asWebviewUri/cspSource; do not grant external network access.

- research.ready: frontend announces version 1 to the host.
- Host message research.snapshot, version 1, carries a ResearchSnapshot (contracts.ts) for exactly one project/task and monotonically increasing revision. Host sends research.clear to clear the view; a task switch must come from the trusted host. Host sends actual reported stats only, actual tool/Agent choices, approved permissions, actual committed summary and TODOs. Numeric omission means unavailable, not zero. Source snake_case → camelCase mapping belongs to the host adapter.
- User intents research.intent, version 1, include projectId, taskId, expectedRevision, unique view-local requestId and typed Command. Host MUST enforce real identity/revision, dispatch policy and authority. Frontend is presentation, never a capability grant. A submitted draft remains local until the host returns submissionResult {requestId, accepted}; host advances revision on acknowledgement or rejection. A rejection retains the draft. A real host must report accepted/rejected results; unresolved requests must not silently become new execution intents.
- WorkspaceFileRef contains opaque workspaceId, generation, relativePath, optional exact SHA-256. The adapter rejects drive/UNC/file URI, traversal and incompatible normalized paths. The actual host must validate the authorized workspace, generation, path, identity and current operation rights, resolve locally, and never send the resulting absolute filesystem path back across this boundary. No string file paths are inferred from untrusted prose.
- Only declared actual choices and actions display. User/coordinator input aligns right (70% max), API result aligns right (90% max), shared column ≤780px, task summary optional, progress overlay scrolls within conversation and does not displace the composer; draft input stays 3–6 rows, independently scrollable; child-task identity is the actual host task ID. No sample quota or simulated action appears in the production entry.

## Read-only progress projection (Alpha33)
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
