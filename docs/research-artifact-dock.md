# Research artifact dock: scope and renderer boundary

The right dock is an owner-local, read-only view of committed workspace artifacts
and project graph. It never becomes another ACP tool or direct filesystem
authority. A successful native workspace write/restore emits only the bounded
relative path, project/generation, transaction ID, operation and SHA-256 values.
The XML path uses the corresponding actual typed committed local result. A file
link opens only with the still-live reviewed workspace READ grant. The confined
platform backend checks the durable committed transaction record, current path,
identity, full current SHA-256 and, for replacement, verified retained original
bytes. The old content is never reconstructed from Agent messages. Current and
retained bytes each have a 64 KiB view bound; oversized sources/diffs refuse
instead of presenting a partial file as complete. An opened tab is an immutable
verified snapshot, not a live editor or filesystem handle. No direct edits are
authorized; normal workspace writes still require their exact separate owner
review, revision and retained-history checks.

A replacement may expose a bounded contiguous line diff of the complete prior
and current verified content. Unavailable historical bytes disable the diff.
The M/U labels refer to the committed workspace replacement/creation receipt,
not inferred Git status. They are shown only when the durable record matches
the current digest; restore has no M/U claim. Each artifact tab uses its real
relative filename, type and verified revision. The graph is a virtual tab in the
same optional dock. Closing the final file and graph tab hides the dock.

## Renderer

Static SVG uses the existing pinned native resvg renderer, with a restricted XML
allowlist, strict size/node/depth/viewport limits and disabled data/file/image
resolvers. Scripts, event handlers, external references, DTD, processing
instructions, CSS, animation, raster images, recursive use and foreignObject
are refused. Native pixel tests verify exact output for an owned synthetic SVG
and refusal of remote/file/script cases. It is intentionally not a full SVG,
HTML or browser implementation.

HTML now supports an explicitly **static document projection**, not browser
layout or interactivity. It reuses the native publication parser with a fixed
synthetic document name and no resource reads, then creates a separate bounded
DTO containing only inert document text, structural headings, paragraphs,
quotes, code, list markers, formulas, table cells and dividers. It discards
media/image descriptors, links, resource paths, anchors and metadata. The
GPUI pane paints native text and table cells, not HTML or WebView content.
Script, style, frame, form, hidden and unsupported resource content are not
executed or loaded. Merged table spans, inconsistent adjacent row widths,
oversized text, more than 512 blocks or more than 512 table cells are refused
rather than displayed as an inaccurate scientific table. List markers are
not fabricated source ordinal numbers. The pane explicitly labels its static
status and retains the exact original source view.

Interactive HTML/JavaScript is **not yet available**. The renderer provider
receives only immutable exact artifact bytes, has no path lookup, host callback
or browser launch interface. Standalone scripts remain SourceOnly. JS is never
evaluated by the native process; CSS is not executed or applied by the static
document projection. No system browser or shell fallback is permitted.

On Linux the earlier separate native WebKitGTK 4.1 prototype loaded actual
runtime version 2.54.3; the controlled ephemeral native window with WebKit
sandbox enabled failed bubblewrap setup (missing /sys/block) and WebKit
credentials IPC startup in the cloud. It did not verify rendering or JS.
The Alpha.17 preflight rechecked the current environment: private user/network
namespace creation succeeds, but /sys/block is still unavailable and an
ephemeral private read-only actual sysfs mount is denied by VFS ("Mount too
revealing", exit 32). No host mount was changed, no isolation disabled and
no synthetic sysfs substitute was used. On
Windows the official WebView2 Evergreen registry probe was cross-type-checked,
but no official SDK Win32 controller/loader is present in the pinned product
build and native Windows execution remains untested. Neither runtime
detection nor a registered system browser is a proof of isolated rendering.

Before enabling interactive preview on either platform, implement and verify
a dedicated native embedded WebView controller with independent ephemeral
profile, explicit no-host bridge, no local/remote file or navigation authority,
no external network (including subresources/workers/WebSockets), denied
permissions/downloads, controlled process lifetime, exact revision and owner
close/revoke semantics. Upstream sandbox/profile settings alone are insufficient
as an egress proof. WebKitGTK resource cancellation requires a WebProcess
extension request callback (plus independent network containment); the
WebView2 request-source filter applies to supported document/worker sources
within the relevant profile, not every operating-system network path.
Test synthetic harmless local interactive pages, attempted
network/file/navigation/host-bridge access and process failure on each supported
native OS; never disable isolation to pass the fixture.

Primary platform references:
- [WebKitGTK WebContext](https://webkitgtk.org/reference/webkit2gtk/stable/class.WebContext.html)
- [WebKitGTK WebProcess request cancellation](https://webkitgtk.org/reference/webkitgtk-web-process-extension/stable/signal.WebPage.send-request.html)
- [WebKitGTK sandbox policy](https://webkitgtk.org/reference/webkit2gtk/2.42.0/method.WebContext.set_sandbox_enabled.html)
- [Microsoft WebView2 distribution](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)
- [WebView2 Win32 API](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl)

- [WebView2 request-source filter scope](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_22)

## Dedicated interactive owner: admission contract (not enabled)

The existing workspace/native Angular entries retain frame-src 'none',
their current script policy and their current private route tables. The
VS Code owner also retains its frame-src 'none' policy. No untrusted
artifact can be inserted via innerHTML, srcdoc, an executable blob,
a browser fallback, or a new generic IPC request.

The crate-private InteractiveArtifactCandidate is a dormant byte-admission
proof. It accepts only an already-issued exact HTML Preview receipt, on its
original owner/project/task/view revision, with a still-live reviewed READ
lease. It reads the existing durable transaction and full SHA-256 again;
the stored candidate is bounded exact UTF-8 bytes. A new candidate retires
the prior owner witness. Replacement of the committed bytes, ticket expiry,
view/owner replacement, explicit close/revoke and lease revocation invalidate
revalidation. Standalone JS stays source-only. This type cannot serialize,
release bytes, start a process, or assert runtime sandbox isolation. The
ordinary static artifact DTO and UI do not advertise it.

A subsequent **separate native artifact renderer** must be reviewed and
implemented before a genuine interactive switch is enabled:

1. Only an actual user click requesting interactive execution can enter the
   separate native owner. The physical owner rechecks the exact current view,
   lease and committed artifact receipt and revalidates the candidate immediately
   before admission. A newly selected source, tab, scope or owner retires the
   exact old candidate; no implicit execution when an HTML file opens.
2. Create a separate ephemeral browser profile/process tree, not the workspace
   WebView, using independently verified OS-level containment. No user
   profile/cookies, workspace mount, file access, persistence, outbound
   networking or external URL handler. Destroy this profile and process tree
   on close, scope retirement, expiry, failure or explicit Source switch.
3. An immutable one-shot in-memory resource gate admits only the actual
   isolated shell and exact artifact bytes. One candidate maps to one child
   frame with a unique opaque origin (sandbox="allow-scripts", no
   allow-same-origin, forms, popups, or top-navigation permission). The
   isolated shell is not the app or a child of the workspace document; it
   has no application message handlers, opener, web messages, host objects,
   parent IPC, or other callback surface. No browser-supplied path, query or
   artifact handle can request another document. Preserve the exact artifact
   bytes; enforce policy in the driver's isolated response metadata, never by
   inserting strings into untrusted markup.
4. The isolated renderer's policy permits self-contained inline HTML/JS and
   CSS only within that opaque frame. Deny all remote/local subresources,
   network connections, service workers/web workers, WebSocket, WebRTC,
   forms, downloads, arbitrary navigation, new windows, permissions, device
   access, external protocol handlers, host objects, developer-tool bridging
   and clipboard access. The outer native chrome owns Source/close only.
   Resource/nav/permission callbacks are deny-by-default and independent
   process network containment remains mandatory; neither CSP nor a browser
   request filter is on its own an egress proof.
5. Admit the real renderer only after platform acceptance: actual harmless
   interactive inline JS changes its own display; exact input SHA remains
   unchanged; actual opaque-origin and parent-access denial; all attempted
   navigation/network/file/host-message/cross-window/worker/permission paths
   denied; no persistent profile and no surviving process tree after explicit
   close or owner replacement. A failed or unsupported platform preserves
   the existing static preview/source view. No fallback to a system browser,
   unsandboxed interpreter, or altered global application CSP.

The current native and VS Code interactive artifact owner delivery is not
wired: the existing Angular artifact panel accepts verified static owner
documents, but no actual private physical/VS Code producer publishes those
documents to it yet. Keep the functioning native static artifact dock until
the actual owner replacement. Do not present a mock interactive result as
evidence of that integration.

### Scheduled task artifact and diff ownership

An independent conversation's native ArtifactDock retains its own actual
committed tool receipts and live reviewed workspace lease. It is not the
active scheduled-task owner: the scheduler may hold a different task/run
and lease. Do not bind a selected research task to a convenient active
conversation or infer file history from adjacent open tabs.

The actual scheduled-task integration needs a bounded list of committed
workspace replacement receipts at the exact active attempt's native/XML
result boundary (deduplicate receipt identity and retire on run/lease
change). The foreground owner may then prepare a read-only artifact offer
from its currently selected task and exact existing read lease. A physical
artifact lane should accept opaque handle, owner/revision, one-time request
and explicit action only. A background read revalidates the original
committed source and verified predecessor bytes/digests, not a supplied
path. The renderer may receive a bounded UTF-8 before/after pair only
when the same owner still holds that offer; binary/oversized/unavailable
predecessors stay unavailable. Close, expiry, actor or lease retirement
and selection changes invalidate both pending and published data.

The current native ArtifactDock retains its real independent-conversation
Diff control. The Angular source/static preview toggle is separate.
A future Angular diff component can calculate a bounded exact line
difference (including LF/CRLF/EOF) from the verified pair in a service;
without an actual physical artifact offer and receipt, its button must
remain unavailable. Do not add a generic file read or a simulated diff.
