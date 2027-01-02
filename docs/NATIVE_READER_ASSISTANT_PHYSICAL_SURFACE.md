# Dedicated physical Angular reading assistant

Build the same checkout's approved private owner:

```sh
npm --prefix ui/webview/angular run build -- --configuration production,native-reader-assistant-owner
node ui/webview/angular/package-native-owner.mjs ABSOLUTE_ANGULAR_BROWSER_OUTPUT --reader-assistant > ABSOLUTE_PRIVATE_MANIFEST
```

Set both `LITSHOP_APPROVED_READER_ASSISTANT_DIST` and
`LITSHOP_APPROVED_READER_ASSISTANT_MANIFEST` for the Windows
`native-webview-host` build. This is an optional separately SHA-bound
asset slot, served only as `reader-assistant/assistant.html` and its
allowlisted static assets. Existing workbench/settings manifests and
their routes are unchanged. This is not a public preview URL.

The actual native PDF/publication selection still opens the original
owned `Dialog` via `NativeReaderAssistantHandoff`: one worker, one actual
role configuration and exact library/source witness. The child window
installs a separate WebView2 surface only under the real pinned HWND
and STA, outside GPUI borrows. The physical owner verifies exact source,
additional-object absence, bounded strict request grammar, opaque
binding, request serial, per-request permit and exact child/document
lifetime; the Dialog verifies scope/revision again and handles actual
send/stop. Stop is bound to the existing worker's request ID. Angular
dispatch requires a genuine user event, not an inferred model action.
A private read returns only a current result-guarded projection. The
worker is never relaunched by mounting/remounting Angular, and
unchanged generations do not repeatedly serialize the long transcript.

A real launch or prompt review, missing configured role (Settings),
or retryable result-save failure physically conceals and tears down
the WebView before showing the existing native UI. Those operations
are not remotely approved or replaced by a weaker form. When they
settle, a wholly new physical binding can mount against the same
Dialog/worker. The old command offer is invalidated. The normal
caption/modal ownership and close veto are retained; actual WM_CLOSE
replay uses the pinned exact child cookie. If attach/transport fails,
the GPUI fallback remains, and a temporarily created browser profile
is not deleted on uncertain teardown.

Remaining validation: compile Windows feature and exact owner manifest,
real WebView2 attach and native modal review-hide/restore, actual
configured provider translation and conversation, close during a
streaming response, native fallback with unavailable WebView2 or
missing settings, and physical focus/IME/resize. Summary still uses its
original native surface. These candidate sources are not by themselves
proof of a compiled or physically exercised Windows GUI.
