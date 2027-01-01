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

## Dedicated source change page

A committed artifact link now offers an explicit Diff entry, opening a
separate right-editor tab (`Diff · filename`) alongside its normal Source /
Preview tab and graph. A Source tab can open its Diff sibling without a
second read: both share the exact immutable verified snapshot. The editor
has separate Unified / Split display modes, virtual rows, original line
numbers (or exact hexadecimal block offsets), red removals / green additions,
and LF / CRLF / EOF indicators. Split alignment is only a presentation of
the same bounded insertion/deletion script: a missing cell is not a made-up
line or a claim of semantic correspondence. Neither mode changes bytes.

A durable Create receipt with an absent before digest establishes an empty
baseline. Replace compares only the complete digest-verified retained
previous bytes, never Agent prose or a guessed Git revision. Restore does
not establish a prior baseline for this display. If old bytes are absent,
too large, or comparison is outside the exact line/block or cost budget,
show the explicit unavailable reason and the verified current source only;
do not display it as all-added or invent a before revision. Large/current
unavailable source is refused. The existing per-side 64 KiB,
4096-line/block and bounded edit-script cost limits remain.

The M/U labels refer to the committed workspace replacement/creation
receipt, not inferred Git status. An opened superseded tab remains a
labeled immutable older snapshot, never a read of current bytes under an
old receipt. Both normal and Diff tabs remain bound to the same exact live
reviewed lease (including asynchronous reply and render); a revoked or
replaced lease clears them. The graph stays a separate virtual tab in
the same optional dock. Closing the final file and graph tab hides the dock.
This is native GPUI owner-local review of recorded workspace mutations, not
an editor write path, arbitrary exec filesystem tracking, or WebView parity.

Source acceptance: `artifact_diff::tests::` checks exact old/new sequence
reconstruction, disjoint edit alignment, empty cells, creation, BOM,
CRLF/EOF, binary and budgets. Existing
`artifact_dock_tabs_actual_workspace_receipts` uses only a synthetic
reviewed workspace and real committed create/replace receipts, exercises
background open/poll and sibling tabs, stale receipt denial, an actual
>64 KiB prior unavailable fallback, and lease revocation. A separate
native GUI/typecheck run is required; this source checkpoint does not
claim a physical platform UI acceptance.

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
