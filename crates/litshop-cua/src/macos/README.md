# macOS scoped native driver acceptance

**Status:** portable bridge/session fence and mock tests, not a macOS native
driver. The public MacosBackend has no installed bridge; every capability is
false even on macOS. The test-only mock cannot be registered by a product
caller. No OS prompt, enumeration, capture, or input is performed. The Linux
host has no Apple SDK; no macOS build/runtime claim is made.

## Native API boundary

| Capability | Documented native API | Required independent evidence |
|---|---|---|
| Owner selection | [SCContentSharingPicker](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpicker), [allowedPickerModes](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpickerconfiguration-c.class/allowedpickermodes), [allowsChangingSelectedContent](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpickerconfiguration-c.class/allowschangingselectedcontent) | Real explicit owner click opens Apple's picker; allow single-window selection only, disallow source changes. Denial, cancel, filter update, window disappearance or stream termination invalidates the selection. No screenshot on opening or cancel. |
| Selected-window snapshot | [SCContentFilter](https://developer.apple.com/documentation/screencapturekit/sccontentfilter), [SCWindow](https://developer.apple.com/documentation/screencapturekit/scwindow), [ScreenCaptureKit sample](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos) | Accepted filter proves exactly one selected window, retained with an incarnation-bound identity. Only that filter's pixels; bounded dimensions, bytes, time; disable audio/microphone. No display capture, desktop crop fallback or unreviewed filter substitution. |
| Scoped accessibility read | [AXUIElementCreateApplication](https://developer.apple.com/documentation/applicationservices/1459374-axuielementcreateapplication), [AXUIElementCopyAttributeValue](https://developer.apple.com/documentation/applicationservices/1462085-axuielementcopyattributevalue) | Retained exact app/window object, bounded AX subtree and explicit messaging timeout, safe role/name projection. No global system root, focused-app enumeration, secure text, arbitrary values, paths, credentials, or clipboard. |
| Scoped semantic accessibility action | [AXUIElement.h](https://developer.apple.com/documentation/applicationservices/axuielement_h) | Individually review exact current snapshot element and operation; revalidate retained native element ownership, liveness, selection and focus immediately before effect. Unsupported operations fail; no global mouse/keyboard fallback. |
| Process/window identity | [NSRunningApplication.processIdentifier](https://developer.apple.com/documentation/appkit/nsrunningapplication/processidentifier), [NSRunningApplication.launchDate](https://developer.apple.com/documentation/appkit/nsrunningapplication/launchdate) | Apple cautions against relying on PID for process equality. Retain actual running-application/window identity and native object references, verify OS-supported equality/liveness. PID, bundle ID, title, rectangle, CGWindowID or simple concatenation are not sufficient. Relaunch/window replacement/new picker epoch invalidates keys. |
| Permission preflight | [AXIsProcessTrustedWithOptions](https://developer.apple.com/documentation/applicationservices/1459186-axisprocesstrustedwithoptions), [CGPreflightScreenCaptureAccess](https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess%28%29) | Read-only preflight where applicable. No permission prompt on load/discovery/Agent request. OS permission never equals litshop target or operation authority. Picker-specific permission behavior should be tested on each supported OS version. |
| Future CGEvent | [CGEvent](https://developer.apple.com/documentation/coregraphics/cgevent), [CGPreflightPostEventAccess](https://developer.apple.com/documentation/coregraphics/cgpreflightposteventaccess%28%29) | **Not implemented or enabled.** Process-targeted events alone do not prove the specific window and element. No event taps, injection, global keyboard/mouse, paste, focus manipulation or coordinate actions. Any future input driver needs separate review and race proof. |

Owner capture selection and AX access are distinct scopes. Do not guess their
correlation from title, rectangle, numeric window ID or undocumented private
AX routines. If public native APIs cannot prove that the AX subtree is the
selected window, leave that capability unavailable. A future bridge retains
the native objects associated with its process/window/picker incarnation
tokens; their equality cannot be reconstructed from external strings.
[Picker observer](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpickerobserver)
callbacks must invalidate the corresponding exact selection on change/loss.

## Contract

The private bridge performs the native operations and supplies native
observations. The Rust fence validates owner-selected single-window identity,
same process/window/picker incarnations, permission scope, expiry/cancellation
and latest snapshot/action keys before and after returning bytes. An in-flight
effect is exclusive; a newer snapshot cannot reuse the action key. The native
effect implementation must use only the pinned native element and invoke the
supplied current fence immediately before the actual side effect. If a platform
cannot uphold that condition, leave the operation unavailable. Once a native
effect might have been dispatched, ambiguous completion is Uncertain and
never replayed automatically. The bridge promises actual bounds, no resource
resolution and no global fallback; shared CUA core provides additional strict
schema and owner-consent fences.

Portable mock tests are not native acceptance. They deliberately model
selected-window cancellation, late owner picker/data returns, same-PID
incarnation change, permission/focus drift, exclusive in-flight effects,
duplicate/unknown snapshot keys and uncertain dispatched results.

## Native acceptance procedure (actual macOS)

1. Record OS, architecture, SDK (sw_vers, uname -m, xcrun --show-sdk-version),
   exact source revision and executable SHA-256; run normal locked build and
   cargo test --locked -p litshop-cua. No signing credential or remote account
   is requested. Native driver tests must record actual packaging and OS
   permission state; Linux cross-build or mock results are not macOS evidence.
2. Launch two independent benign synthetic local apps, with same-title
   windows, multiple windows of one app, ordinary editable and scroll
   controls and secure-text placeholder. No real user data.
3. Verify denied/unavailable state: no enumeration, capture, semantic input
   or OS prompt on launch or Agent request. Owner may authorize OS features
   manually, independently of litshop's exact target approval.
4. Explicitly select one window in Apple's system picker, inspect exact
   proposed target and operation locally. Assert other windows and secure
   controls never appear; every receipt binds the reviewed scope/epoch.
5. Exercise screenshot-only and element-tree-only separately; over-limit,
   unsupported, minimized/closed, disconnected, timed-out targets fail
   closed. Verify each semantic action uses only its separately approved
   current native element, without foreground or coordinate fallback.
6. Revoke TCC permission, dismiss/change picker, terminate/relaunch app,
   close/recreate selected window, and cancel a pending read/effect. Prove
   no stale completion leaks bytes, creates another scope or executes
   input. A dispatched-but-unconfirmed operation is Uncertain, not a
   success or permission for retry.
7. Record actual per-capability outcomes, bounded local receipt digests and
   OS version. Explicitly list unavailable features. Do not expose test
   app contents or native identifiers in reusable Agent tokens.

Only after these native tests pass, a reviewed platform-specific bridge can
be added to the adapter registration. This source deliberately contains
no Apple FFI or fake native capability acceptance.
