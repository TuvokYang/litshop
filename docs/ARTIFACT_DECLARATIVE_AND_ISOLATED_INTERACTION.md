# Artifact HTML interaction: bounded native disclosure and isolated runtime

## 1. Actual present boundary

The native artifact owner supplies exact current task/receipt-specific read
results. The existing `decodeOwnerArtifactDocument` verifies source SHA-256 and
the exact issued artifact/scope. The current Rust HTML preview
(`artifact_preview/static_html.rs`) deliberately returns only inert text,
tables and dividers; the UI displays **「静态 · 未运行 JS/CSS」**.

The ordinary workbench WebView is not an arbitrary HTML runtime.
`prototypes/native-webview-host/src/windows_host.rs` requires
`ICoreWebView2_22` resource filtering, permits its own private application
origin and bounded image data, denies permissions, restricts navigation,
and has `frame-src 'none'` / `worker-src 'none'`. Its source explicitly says
resource filtering is **not process-level network isolation**. Do not add
raw HTML, an iframe, arbitrary inline CSS, a CSP relaxation, a connected
system browser, or a generic page-to-host bridge here.

`artifact_preview/interactive` already holds a private exact candidate
and a two-response route gate; its `VerifiedNativeRuntime` enum has no
production variant and `runtime_available()` is false. The existing
`prototypes/artifact-renderer-boundary` offscreen frame/input protocol is
a separate executable lab, not a live browser carrier. Its actual Linux
Bubblewrap test failed before child execution at loopback NETLINK_ROUTE;
the diagnostic deliberately never mints isolation authority. Neither a
WebView2 resource event, an independently installed engine, CSP, an opaque
iframe origin alone, a successful synthetic frame test, nor a process
containment flag can establish OS/backend isolation.

## 2. Small finished source candidate: real native disclosure controls

The new Angular slice under
`src/features/artifact-panel/declarative-html/` is a proposed bounded
**safe interactive document view**, not full HTML/JS execution.

It reuses the existing actual `projectRichFences` parser, immutable issued
tree identity, exact source token coverage, checked inline PNG/SVG
validators and `RichFence` rendering. No new sanitizer, generated HTML,
`innerHTML`, arbitrary source tag, DOMParser, or unsafe bypass is introduced.
The native HTML `details` element performs its built-in disclosure action
when its real `summary` is clicked. Author-provided attributes, event handlers,
URLs and executable code do not enter the rendered DOM.

The optional richer mode accepts only an HTML fragment within the existing
closed structural grammar, or a narrowly recognized complete document
wrapper (doctype/html/lang/head containing only UTF-8 charset and title,
attribute-free body). The original body fragment then goes through the
existing exact-token parser; unsupported head/body/wrapper content is NOT
removed to manufacture a safe-looking document. The subset requires at least
one well-formed disclosure with exactly one first nonempty summary, and limits
disclosures to 32 and source to 64 KiB. All remaining tree budgets are the
existing shared ones. Arbitrary scripts, stylesheets, style attributes,
anchors/URLs, forms/inputs, hidden attributes, unknown tags, external
resources and malformed disclosures reject this optional projection as a
whole. Existing inert preview/source behavior remains available and honest.
Inline checked PNG/SVG is only the preexisting shared grammar, not a resource
resolver. There is no author CSS execution; application theme styles are used.

Integration after approval:

1. Only in the existing ArtifactPanelStore's accepted verified document
   state, after exact owner scope and Preview authorization, call
   `projectDeclarativeArtifact(doc)` when ordinary HTML preview is available.
   Never call it on unverified raw payload/model text, and never rescue a
   denied/unavailable native preview.
2. Store the issued projection alongside existing preview state; preserve its
   identity for unchanged verified documents so routine owner refresh does not
   reset local disclosure state. The adapter's WeakMap is keyed by the actual
   decoded document; changed receipt/new document gets a fresh projection.
3. In the existing Render tab, if this projection exists, render
   `<lit-declarative-artifact-view [projection]="p" [locale]="locale" />`.
   Otherwise leave the old inert HTML render exactly unchanged. Keep the
   existing source/render toggle, dimensions, tabs and revocation lifecycle.
   The label is explicitly **「安全交互 · 原生折叠，未执行 JS/CSS」**.
4. Unknown projection identities are rejected. When the owner loses scope,
   retires, switches file, or destroys the view, its already-existing view
   lifetime removes the actual disclosure DOM. No browser storage, provider
   messages, external requests, clipboard, filesystem or tool calls.

This is a meaningful no-script interaction (collapse/expand sections), not
a general script implementation. Internal anchor jumping and ephemeral local
checkbox/text fields are possible later as separately bounded typed controls
with no raw href/name/action, submission, navigation, persistence, or tool
side effect. They are intentionally not represented as functional in this
initial subset. Author CSS/JS-dependent controls remain inert.

Focused tests supplied: exact real parser fixtures in the source-only test
harness, including malformed wrappers, scripts/events/style/hidden inputs,
external URLs, invalid/duplicate/nested summaries, source size/depth and
forged issued projection. An Angular TestBed spec checks genuine native
disclosure click/open/close, stable same-projection DOM, and forged projection
withdrawal. The latter needs the project's actual Angular test build; the
isolated parser tests alone do not assert physical browser interaction.

## 3. Full HTML/CSS/JavaScript: independent carrier plan, held

First profile: exact original HTML bytes with **inline CSS and inline JS**
inside one independent opaque-origin document, no multiple-page navigation,
network, arbitrary resource resolver, access to earlier/current research
workspace, environment credentials, clipboard, downloads, external protocol,
host objects or app RPC. No `eval`/external script allowance. Current policy
also forbids remote/local images, fonts, media and workers; any later
self-contained image handling must be an explicitly bounded reviewed route,
not arbitrary URL resolution. The script may update its own DOM, calculate,
animate and handle bounded user events entirely inside that isolated document.

Implement and test the carrier independently, in order:

- **Actual native admission.** Only a genuine explicit interactive-view
  action on the already verified exact artifact can prepare
  `InteractiveArtifactCandidate`. Keep its owner epoch, expiry, receipt and
  byte digest; revalidate original approved bytes before exposure and on
  owner change. An artifact-page request or model text is not a native user
  gesture. A completed sealed archive would need its own equivalent
  immutable selected-result admission; do not extend a revoked active lease.
- **Accepted runtime+OS identity.** A separate pinned renderer helper and
  isolated ephemeral profile, with no Workbench/custom-read route,
  additional-token/host-object/web-message binding, inherited secrets,
  ordinary user filesystem, or unrestricted network. Only an independently
  reviewed, actually verified runtime/process identity can construct the
  sealed runtime witness. Consolidate the protocol lab's placeholder with
  this admitted witness; do not add a flag that enables either enum.
  On Linux the existing isolated launch probe must truly succeed before
  carrier attachment; it is currently held. On Windows a native process
  containment/network and filesystem boundary must cover the actual rendered
  engine and every helper/broker/child, including browser-internal routes;
  creating a separate WebView2 environment or Windows Job Object alone is
  not proof. On macOS likewise require an independently verified helper
  containment. Unsupported platform remains held. No host-shared network,
  shared display socket, unrestricted profile, system-browser fallback,
  direct workbench iframe, or disable-sandbox workaround.
- **Exact response and frame ownership.** Use existing `RouteGate` with a
  private nonce origin and the exact two owner-issued navigation/resource
  transitions. The isolated engine adapter must observe real unique frame,
  parent and request source identity through trusted callbacks and enforce
  every rejection. It cannot infer frame identity from URL, Referer, JSON or
  DOM. The shell contains only its single fixed sandboxed child; artifact
  bytes live only in that child. Apply existing independent response headers
  as actual headers; no Workbench CSP changes.
- **Offscreen/UI carrier.** Reuse `LAF1` bounded latest-frame ingress and
  exact input gate. Parent consumes authenticated private OS pipe output
  only from the actual reviewed helper, renders verified opaque pixel data
  (no HTML/JS or runtime DOM enters Angular), accepts only scoped genuine
  user input against the exact painted frame. Keep the existing native
  Workbench layout; a sibling owner pixel surface or separate private bounded
  tile/row transfer is necessary because a full 1600×1200 BGRA frame
  (up to 7.68 MB) does not fit the ordinary 512 KiB artifact result wire.
  Carrier must enforce latest-only/backpressure, bounded frame frequency,
  total expiry, geometry/input cancellation, and hardware resource budget.
  No generic native handle or unsafe renderer IPC.
- **Retirement order.** First synchronously invalidate candidate and frame/
  input authority, then cancel engine execution and terminate/reap the exact
  helper and descendants, close private pipes and delete ephemeral scratch/
  profile. Owner change, timeout, read revocation, hidden view, process exit,
  parse/transport error or denied navigation retires independently. No retry
  of a potentially executed artifact and no reuse of an older artifact's
  runtime, authority, profile or queued input.

Required physical engine acceptance before adding any runtime variant:
actual inline script updates harmless local DOM/counter and inline CSS renders;
actual click/keyboard/wheel, resizing and teardown. Synthetic canary paths in
a test-only outside directory and real loopback TCP/abstract socket/DNS
observations must demonstrate no host access; test browser navigation/
redirects, HTTP/WS/beacon/worker/service-worker attempts, direct file access,
downloads/popups/external protocol, clipboard/device permissions, parent
access, storage and engine-broker routes. Demonstrate actual unique top and
child frame callbacks and reject wrong/missing identities, replay and reload.
Use only test-owned files/data, not personal secrets. Verify real engine
descendants are reaped on revoke/close and buffers/time limits hold. Source
checks, pure route tests, standalone process probes and browser DOM tests
remain separately labeled; none substitutes for this acceptance.

Until all gates pass for a pinned platform carrier, keep
`runtime_available() == false` and the native execution capability hidden.
The optional safe native disclosure component above needs no arbitrary
runtime activation and no backend or CSP change.
