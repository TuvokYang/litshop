# Add Agent dedicated Angular carrier

This is a separate physical owner in the existing OwnedDialog Add Agent
child. GPUI keeps the actual AgentWindow, program candidate, file picker,
argument fields, registry state, install/probe/authentication reviews and
receipt. On Windows with the native-webview-host feature and separately
approved assets, the Angular form is attached only to that exact owned modal
HWND and secure owner cookie. Build without those assets retains the existing
native Add form fallback.

The private document is https://litshop.localhost/add-agent/add.html. It is
not a generic preview route and does not share any binding with settings,
workbench, archived task or reader assistant. The separate bounded parser
accepts only read and the closed actual draft commands; no path/argv, shell,
installer, login, authorization, or file API. Exact current HWND foreground,
physical read permit, scoped monotonically ordered command and inner exact
draft revision/id are independently required. Each physical document may
spend at most one handoff. The renderer's trusted click is checked before
issuing a command.

Native handoff order:

1. Verify actual AgentWindow modal identity and private draft witness, take
   the move-only draft receipt without performing any action.
2. Consume the exact physical job, conceal the private child HWND, fence
   reads, acknowledge only physical admission, and fully tear down the
   WebView/private container and profile. Failure does not execute the command.
3. Revalidate the original owner/cookie/draft and dispatch the original
   browse/file/directory, apply, native details or cancel handler. Any
   intercepted/deferred native close wins over an unspent handoff.
4. The trusted file picker or candidate/install/probe/auth review remains
   native. The carrier waits for actual pick/job/dialog/auth state to clear
   and the original active Add owner before creating a new document, new
   binding and new draft scope. For explicit manual path/argv edit, the
   original native form adds a temporary return-to-setup action; it does
   not steal keyboard focus during path edits. Only a safe custom display
   name may accompany a native detail/browse handoff so the typed name
   is not lost; the actual path and args never cross the WebView.
5. Closing retains the original OwnedDialog restoration and GPUI dirty
   check. A forwarded native close is deferred while the surface exists,
   retires it and replays its exact native cookie. Native save uses the
   existing add receipt/registry commit followed by the native owner close;
   when the original parent was an Angular handoff, it returns to a fresh
   settings view rather than forcibly expanding the old GPUI editor.

Dedicated build configuration: production,native-add-agent-owner.
Package only the exact AOT output via package-native-owner.mjs --add-agent,
using LITSHOP-WEBVIEW-ANGULAR-ADD-AGENT-ASSETS-V1 and the paired
LITSHOP_APPROVED_ADD_AGENT_DIST / LITSHOP_APPROVED_ADD_AGENT_MANIFEST.
The other four existing physical owner manifests are unchanged; the candidate
plan prepares all five. No browser preview or VS Code endpoint is added.

Source tests cover strict parser, exact private port, stale scope/revision,
single handoff and separate asset manifest. Physical WebView2 reentrant
close/cookie, actual native picker return, install/probe/authorization
review and actual registry save require integrated native acceptance. This
source candidate alone does not establish those results.
