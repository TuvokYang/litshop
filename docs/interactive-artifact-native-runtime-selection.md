# Interactive HTML: native renderer backend selection

**Decision: do not enable any current backend.** Keep the approved Angular
artifact panel / static source preview and the existing application CSP.
This report narrows the native implementation direction; it is not a runtime
acceptance report.

## Verified current source

The offline audit script `scripts/audit-interactive-native-runtime.py` reads
the lockfile and the original cached crate archives, checks each archive
against its lockfile SHA-256, and inspects the pinned source without extracting
or running it. Example:

```sh
python scripts/audit-interactive-native-runtime.py \
  --lock prototypes/native-webview-host/Cargo.lock \
  --cargo-cache "${CARGO_HOME:-$HOME/.cargo}/registry/cache/<registry-directory>"
```

Exit 0 means the known blockers reproduced, not isolation passed. Missing,
changed, or unknown source returns a held diagnostic. This script is developer
evidence only, not a Litshop product-side external binary verification or
admission mechanism.

Actual sources checked: Wry 0.54.2, webview2-com 0.38.0,
webview2-com-sys 0.38.2, as pinned by the existing native host.

* Wry's `src/webview2/mod.rs` `init_webview` unconditionally calls
  `attach_ipc_handler`. Even without an application callback, the wrapper
  injects the `window.ipc` mapping to `chrome.webview.postMessage` and installs
  the native WebMessageReceived listener. No application callback does not mean
  the browser environment has no bridge.
* Wry's generic navigation closure receives only the URI in a top-frame
  NavigationStarting handler. It lacks physical child-frame identity and
  redirect details. Wry also falls back to an older resource filter and older
  controller when the corresponding newer interfaces are unavailable; no
  fallback may be used for this untrusted preview.
* Direct WebView2 COM is more capable than generic Wry. The pinned interface
  has main-frame/child-frame identifiers, per-frame NavigationStarting and
  explicit permission, web-message and host-object control. However,
  `ICoreWebView2WebResourceRequestedEventArgs` has request, response, deferral
  and resource-context methods; its only extension here adds source kind.
  Neither request object supplies the exact frame or navigation identity.
  The resource all-source-kind filter does not correlate the request to the
  previously admitted frame. A document-kind request alone cannot release
  exact artifact bytes. Do not infer this identity using URI, referrer, event
  order or headers. Microsoft confirms the [source-kind-only extension](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2webresourcerequestedeventargs2).
* The existing native Workbench Wry/WebView2 environment has live application
  bridges and its resource filters are explicitly not a process-level network
  sandbox. Even a separate in-private profile or a strict CSP does not isolate
  filesystem reads, OS broker routes, process descendants and network egress.
* Existing MXC remains admission-held; do not treat its diagnostic as a
  browser workload grant. Previous native Linux WebKitGTK sandboxes failed
  startup on this environment. Its public WebProcess extension
  [send-request callback](https://webkitgtk.org/reference/webkit2gtk-web-extension/2.42.4/signal.WebPage.send-request.html)
  accepts a page/request/redirect response, not a physical request-frame
  identity. This alone is likewise insufficient.

## Proposed separate runtime (not shipped)

I recommend exploring an **offscreen CEF child executable**, independently
sandboxed by the OS and owning only ephemeral memory/profile. CEF is not
currently a pinned Litshop dependency. Its documented APIs offer a better
starting point for this specific exact-frame policy:

* [CefRequestHandler](https://cef-builds.spotifycdn.com/docs/126.2/classCefRequestHandler.html):
  pre-navigation callback with a browser/frame/request/redirect flag, plus
  resource request routing with a browser/frame and explicit disabling of
  default resource loading.
* [CefResourceRequestHandler](https://cef-builds.spotifycdn.com/docs/140.0/classCefResourceRequestHandler.html):
  actual frame/resource callback and separate external-protocol control.
  Missing browser/frame witnesses, e.g. worker-originated requests, must
  always refuse. Only the exact two gate resources can use an in-memory
  response handler; no filesystem-based generic resource manager.
* [CefRenderHandler](https://cef-builds.spotifycdn.com/docs/126.2/classCefRenderHandler.html)
  documents offscreen paint with BGRA pixel data. Use bounded checked pixel
  copies, convert BGRA to RGBA in the trusted owner, and initially refuse GPU
  shared texture/native handle import. Keep the existing approved Angular UI.
  Only verified bounded RGBA pixel frames and narrowly typed native input (pointer/scroll,
  explicitly focused key events) cross the separate owner boundary. Angular
  paints a canvas in its existing artifact dock, not an iframe, HTML string,
  executable URI, embedded app child nor host object. Native controller owns
  the exact current artifact scope, user gesture, profile/child lifecycle,
  repaint bounds and input authorization. Rendering must not add a generic
  JavaScript or OS event bridge.

This is a direction, not an assertion that any CEF release covers all
same-document navigation, custom-scheme, service-worker, sandbox or OS
escape cases. Pin a maintained CEF release first, verify the actual SDK
interfaces, and test pre-navigation cancellation for both direct and
same-frame navigations including URL fragments/schemes; if a native runtime
does not expose a necessary callback, or a frame identity is not stable
across the two exact callbacks, either add a reviewed engine-level policy
hook or refuse that runtime. Do not adjust the gate to guess identity.

A dedicated Chromium process with a private CDP pipe is another candidate.
The official [Fetch API](https://chromedevtools.github.io/devtools-protocol/tot/Fetch/)
provides request-frame identity and request/redirect information;
[Target auto-attach](https://chromedevtools.github.io/devtools-protocol/tot/Target/)
can pause new related targets. This improves correlation but does not itself
supply pre-commit cancellation of every non-resource/same-document
navigation or cover all OS traffic. A stock Chromium CDP adapter is not
yet sufficient for the strict existing navigation gate. Never use a public
debug port or an existing browser. A future dedicated runtime may use
engine-level hooks, with CDP internal-only for acceptance diagnostics.

## Native leaf enforcement and required tests

Keep the private exact artifact byte candidate, nonce and one-use navigation/
resource policy from [interactive-artifact-admission.md](interactive-artifact-admission.md).
The child renderer has no path authority and must receive bytes only after the
actual owner revalidates them and a real isolated runtime has been admitted.

The new executable's trusted owner process should own the browser process
tree, private ephemeral data, an owner-scoped input/display link (not a
page-accessible bridge) and termination. No user credentials, host filesystem,
real research mount, environment inheritance, shared profile, loopback, DNS,
external network, privileged OS service, app message handlers, browser host
objects, downloads, popups, external URIs, permissions or clipboard route.

* Linux: a reviewed offline private user/mount/network/PID/IPC namespace
  and minimal read-only runtime plus private scratch; offscreen process must
  not inherit Wayland/X11/D-Bus or app sockets. Do not mount a user's home,
  library or workspace, nor disable Chromium/WebKit sandbox to make startup
  pass. Actual native runtime startup and containment still unproven.
* Windows: direct independent process/container with exclusive ephemeral
  profile, verified no host filesystem/credentials/network (including
  broker-mediated services), process-tree lifetime; current MXC hold remains.
  A Job object, in-private mode, firewall flags or WebView2 settings alone
  are not equivalent to this policy.
* macOS: separate sandboxed helper with explicitly limited read-only runtime
  and private scratch, no network, no user data entitlements, no app IPC
  exposed to page, complete child lifetime, signed runtime package. No current
  accepted implementation.

Before any native backend is admitted, prove these using only disposable
synthetic HTML and canaries on the exact accepted platform/engine:

| Requirement | Required physical observation |
|---|---|
| Exact bytes | Original SHA-256, same admitted source, no markup rewriting |
| Intradocument JS | A harmless interaction modifies its own DOM/canvas |
| Navigation | Top and current child self-navigation canceled before document replacement; redirect, reload, other frame, arbitrary URI and same-document/fragment paths checked |
| Resource gate | Only exact shell + exact artifact frame receive bodies once; foreign/unknown frame, request kind, method, redirect, worker denied; no implicit network fallback |
| Parent/host | Opaque iframe origin; no opener, app bridge, native object or message callbacks |
| Network | Independent physical canary server sees no connections: HTTP/HTTPS, DNS, WebSocket, WebRTC, local socket/loopback, worker traffic and OS external-route attempts |
| Filesystem | No access to synthetic host/workspace/sibling/credential canaries through file URIs, form/input/drop/downloads or process access; no host writes |
| Lifecycle | Close, source/scope replacement, expiry, revocation, crash and incomplete startup terminate all descendants and destroy private profile; no surviving background process |
| Angular | Canvas reflects only exact owner/revision, bounded frame dimensions and input; stale/revoked frame dropped without reauthorizing navigation or executing on parent DOM |

No physical acceptance here was run. The source-level audit and its negative
tests do not establish these observations. Keep the sealed native-runtime
admission capability unconstructible.
