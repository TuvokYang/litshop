# Native workbench notification owner (independent checkpoint)

The canonical shared WebView bell retains its existing placement and styling.
The actual native notification owner is still the Workbench's existing
`Notify`, not a parallel JavaScript inbox. The default browser HTTP preview
retains its original local preview-notification behavior.

## Authority boundary

* `NativeNotifyBridge` binds one real `Notify` instance by retained identity,
  owner-supplied scope and epoch. A current snapshot contains only actual
  bounded history, severity, source, unread/badge, owner clock-derived
  transient visibility, mute/open state and opaque decimal identifiers.
* Closed toggle/mute/clear/remove commands use the exact prior projection
  revision. They change that same native owner, not a client-side copy; stale,
  foreign, replayed and unknown operations fail closed.
* Existing native notification messages may include raw exceptions. The
  bridge therefore maps them to closed safe presentation codes and never
  serializes raw exceptions, native paths, provider details or secret values.
  This is intentionally not a claim to detect every possible secret. Richer
  cross-surface notices need explicit typed safe event fields.
* `NativeNotificationInbox` accepts actual scoped snapshots/receipts.
  Pending commands are not optimistic state changes. A stale reply cannot
  replace a newer snapshot. Without an explicit real notification host port,
  native mode renders the existing bell unavailable; it does not claim a
  fabricated green state or create a local history.
* Scope/epoch retirement and owner-bound host dispatch must still be wired
  by the actual native WebView owner. Do not manufacture a second `Notify`
  or enable a generic action route. This checkpoint does not implement or
  claim physical Windows WebView2 integration.

## Acceptance evidence

Source checkpoint `2cb598158b4ae6725e69b59d62c19d9c162a630b`,
tree `c31bffa974874ab0b876190f7556279a2323c222`.
The root integration build used local normal-merge candidate
`b381185c0693d2484ed9461b783dd0f07d856aad`,
tree `7ed590cf78333f16925167837b732aeed51ed761`.
That local composite is not asserted to be a remote branch or a dev release.

* Locked native GUI test binary built in 1m17s.
* Root actual `notify_bridge::tests` 2/2, `menu_owner` 3/3,
  `native_menu` 1/1 passed.
* Full shared WebView suite: 152 total, 151 pass, 1 opt-in skip, 0 fail.
* Canonical asset closure and genuine disposable localhost/daemon scoped
  read: 2/2 passed.
* These are Linux tests of the composed source, notification domain,
  renderer and preview; not physical WebView2, native notification host
  wiring, or an assertion that every native owner action is enabled.

Local build evidence names: `canonical-native-notify-test.log`,
`canonical-native-notify-webview.log`,
`canonical-native-notify-preview-closure.log`. The source feature remains
independent of dev/main.
