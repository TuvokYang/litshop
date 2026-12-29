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

Interactive HTML/JavaScript is **not yet available**. The renderer provider
receives only immutable exact artifact bytes, has no path lookup, host callback
or browser launch interface, and explicitly reports SourceOnly when an audited
interactive backend is absent. JS is never evaluated by the native process.
No system browser or shell fallback is permitted.

On Linux the earlier separate native WebKitGTK 4.1 prototype loaded actual
runtime version 2.54.3; the controlled ephemeral native window with WebKit
sandbox enabled failed bubblewrap setup (missing /sys/block) and WebKit
credentials IPC startup in the cloud. It did not verify rendering or JS. On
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
as an egress proof. Test synthetic harmless local interactive pages, attempted
network/file/navigation/host-bridge access and process failure on each supported
native OS; never disable isolation to pass the fixture.

Primary platform references:
- [WebKitGTK WebContext](https://webkitgtk.org/reference/webkit2gtk/stable/class.WebContext.html)
- [WebKitGTK sandbox policy](https://webkitgtk.org/reference/webkit2gtk/2.42.0/method.WebContext.set_sandbox_enabled.html)
- [Microsoft WebView2 distribution](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution)
- [WebView2 Win32 API](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/webview2-idl)
