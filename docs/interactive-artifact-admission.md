# Independent interactive HTML artifact renderer: admission gate

Status: source-level protocol/lifecycle gate implemented; **runtime disabled**.
No preview mode or existing application route is changed. Opening a receipt
still uses the existing exact source/static preview.

## Native backend decision

* Existing Windows `prototypes/native-webview-host/src/windows_host.rs` Wry
  workbench owns real application read, settings, task, notification and reader
  bridges. Its `install_filters` itself documents that filters do not establish
  process-level network isolation. Its app CSP retains `frame-src 'none'`.
  Do not mount an artifact within that environment, even with a distinct route.
* MXC in `crates/litshop-mxc` is a separate admission-held component. Its probe
  does not export production workload admission on any backend; its Windows
  and Linux negative-containment conditions are documented there. It supplies
  neither accepted browser containment nor a generic alternative launcher.
* Earlier actual Linux WebKitGTK sandbox startup failed in this cloud host
  (sysfs restrictions); the Windows native WebView2 bridge is not a proof of
  artifact-engine containment; no macOS artifact backend has been established.
  See [research-artifact-dock.md](research-artifact-dock.md).

Therefore no backend may obtain the sealed `VerifiedNativeRuntime` proof.
That type has **no variants**, including in tests. Detecting an engine, accepting
a diagnostic result, testing a boolean or passing a command-line flag cannot
create it. The route and policy test fixtures have no executable launcher,
artifact-byte accessor or browser IPC. The owner wrapper in
`artifact_preview/interactive.rs` revalidates the existing actual
`OwnerArtifactPreview` candidate during admission, binds its original owner
epoch and expiry, generates a fresh private origin, and rechecks the actual
candidate and lease after each allowed navigation or resource transition.
Rejected arbitrary callbacks do not perform workspace I/O.

## Separate lane contract

1. Native owner accepts a **new explicit user gesture** to execute the current
   HTML receipt; never interpret the current ordinary Preview action as this
   gesture. Recheck exact live project/task/view, owner lease, SHA-256, committed
   receipt and bounded UTF-8 candidate via `OwnerArtifactPreview` (existing).
   No API/Agent execution, generic workspace read or renderer-supplied file path.
2. Future native controller must own a fresh isolated browser process tree,
   ephemeral profile, empty environment/no credentials, no workspace/library/
   home access, independent network-off containment, denied OS/device/external
   service capabilities. Never reuse the application browser environment,
   existing profile, opener or host bridge. If these cannot be proven, do not
   construct the verified native runtime.
3. Allocate a fresh cryptographically random 128-bit hex nonce in that native
   owner. Only the two exact private URLs
   `https://artifact-<nonce>.invalid/shell` and `.../document` exist. They are
   intercepted internally, not served by HTTP/DNS on the host or opened in the
   system browser. The suffix is not itself security.
4. Only this serialized controller callback sequence can admit a response:
   top frame navigation to shell; GET document request by exact top frame;
   direct child navigation to document; GET document request by that same
   assigned child. Both navigation and resource callback must provide
   trustworthy physical frame/parent identities, not URL/Origin inference.
   Refuse any backend without that evidence. Requests for aliases, fragments,
   queries, ports, userinfo, redirects, external schemes, other frames,
   subresources, workers, arbitrary methods/body, repeated loads and arbitrary
   navigation are denied. No reload/refresh: a fresh gesture and owner is
   required. The state machine in `artifact_preview/interactive/policy.rs` has no path
   resolver or raw byte release; it emits only exact response classification
   and required headers.
5. Shell is trusted static HTML with only one iframe using
   `sandbox="allow-scripts"` (no allow-same-origin). Shell CSP denies script;
   its only frame target is the exact document. Artifact response sets sandbox
   CSP again; inline scripts/styles may run, but no eval, frames, object,
   images/fonts/media, external script/styles, network connection, forms,
   workers or base URI. Both responses use no-store, nosniff, no-referrer and
   explicit permission denials. Preserve exact artifact bytes: do not inject
   the policy or the trusted shell into them. No application CSP weakening.
   Only self-contained inline HTML, scripts, SVG geometry and canvas without
   loading resources are the intended first profile.
6. The native adapter must **independently** cancel all popup/new window,
   external URI, redirects, download, host object, web/native message,
   clipboard/device/permission, worker and navigation events. CSP and the
   two-route state machine are not a substitute for process isolation; e.g.
   WebRTC and OS services are not proven by a web request filter. Do not
   install any callback exposing shell/app functions to the child.
7. The pure gate automatically retires on expired or dropped owner epoch.
   The future controller must additionally revalidate the actual candidate/
   lease on both response callbacks and runtime admission, invalidate on
   effective source/scope/owner replacement, and terminate/quarantine the
   entire process tree and destroy the ephemeral profile on close, expiry,
   revocation, process failure or incomplete response. It must actively
   schedule expiry even if no callbacks arrive. Never auto retry or silently
   fall back on a different runtime. The gate's Closed state is only an
   admission decision, not proof of OS process teardown.

Required real-platform acceptance before any enabled UI: exact reviewed
byte hash, harmless fixture self-updating its own DOM, opaque-origin and
parent/host access denial, negative filesystem/network/DNS/socket/WebRTC,
navigation/popup/download/worker/permission tests, no old-profile or
workspace access, explicit teardown of all browser descendants and ephemeral
profile on every lifecycle exit. Keep these tests synthetic and disjoint from
the user's actual library or secrets.

## Source-level verification

The tests in `artifact_preview/interactive/policy.rs` exercise the sealed disabled
runtime, exact one-shot callback ordering, the sandbox/response policy,
wrong frame/ancestor/host/URI/resource source/method/redirect denial and
owner retirement/expiry/explicit close. They are not native engine, JS,
network sandbox, or process lifecycle acceptance tests.
