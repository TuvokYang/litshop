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

The same private Angular document now renders actual launch/prompt reviews,
missing role Settings guidance, save retry, and summary. The full existing
native review notices, exact complete visible arguments/paths/hash/network
route, reported configuration and retained history are obtained only from the
actual pending Dialog review. The existing result guard checks raw and
reversibly escaped text; if that full review cannot safely fit the projection,
the physical child retires and the original local GPUI review is shown.
Neither a partial review nor a renderer-supplied approval object is accepted.

The only new user gestures are exact one-use allow/deny of the *current*
launch or prompt, explicit one-shot summary, retry of the existing
unpersisted result, and opening the original role-specific Settings.
They reuse the native prepared launch, prompt, runtime, writer and
configuration paths. A translator still auto-starts its approved one-shot
selected-text envelope, with no manual review, conversation input, model
picker or extra confirmation. Settings is an exact move-only handoff:
only successful teardown of the real WebView, followed by current
source/epoch/dialog/role revalidation, permits the original
`Dialog::open_reader_settings` close callback. A concurrent close wins.
No generic profile write, tool grant or new network permission exists.
Conversation and summary output reuse the existing bounded safe Markdown
message-body projection; approval text stays literal and exact. Translation
renders only the returned text. The physical owned child remains a compact
draggable window with its normal native caption, not an in-page draggable
overlay. Existing Dialog has no in-place @/attachment/new-conversation
command, so these are deliberately not rendered as fake interactive controls.
A fresh selection still opens a new reading conversation through the existing
native selection handoff; the document history remains associated with its
source.

The normal caption/modal ownership and close veto remain; actual WM_CLOSE
replay uses the pinned exact child cookie. If attach/transport or a full
guarded projection fails, the GPUI fallback remains, and a temporarily
created browser profile is not deleted on uncertain teardown.

Remaining validation: compile Windows feature and exact owner manifest,
real WebView2 attach and native exact review decisions and Settings teardown/handoff, actual
configured provider translation and conversation, close during a
streaming response, native fallback with unavailable WebView2 or
missing settings, and physical focus/IME/resize. These candidate sources are not by themselves
proof of a compiled or physically exercised Windows GUI.


### Close-during-streaming cleanup acceptance

Use a dedicated disposable test library and capture only the exact profile
directory assigned by this run, and the assistant-owned execution scratch
directory. Record separate outcomes:

- Native child closes and ACP worker is reaped; no second dispatch.
- The exact private WebView profile and assistant-owned execution scratch are
  absent, or cleanup is explicitly unconfirmed. A successful HWND close is
  not evidence of directory removal. An injected deletion failure must not
  be reported as successful cleanup or prevent guarded window close/replay.
- The existing document conversation and committed artifacts reopen exactly
  once; do not change the independent conversation's persistent workspace.

Profile-retirement tests exercise controlled directory removal, a simulated
I/O error, uncertain host teardown and repeated retirement. They do not prove
Windows WebView2 process cleanup or secure erasure.
