# Linux CUA adapter: reviewed selection boundary

This adapter is deliberately not a global screenshot or desktop automation backend.
The common capability flags stay **false**, even when the desktop advertises the
relevant portal interfaces. The device-local owner-facing integration may ask
for an explicit diagnostic or a one-shot selection trial, but the trial does not
produce an Agent-accessible surface.

- The diagnostic queries only the current local Unix session bus. It resolves
  the *existing* owners of the XDG desktop portal and AT-SPI launcher and
  obtains specific typed capability/status properties. It does not activate
  services, inspect windows, obtain an AT-SPI bus address, change accessibility
  settings, or request a permission. Reported features are not granted features.
- An explicitly approved selection trial creates a dedicated D-Bus connection,
  pins the current ScreenCast service's unique owner, and requests exactly
  one application window, hidden cursor, no persisted grant and no restore
  token. Interface version 4 or newer is required. It validates the exact
  request/session handles, response sender, source type and one stream. Version
  6 and later require the PipeWire serial rather than relying on a reusable
  numerical node ID. Missing metadata, session closure, denial, timeout,
  different service owner, multiple streams, monitor substitution and
  unexpected persistence fail closed.
- A successful selection is **immediately closed** and returns a local
  non-serializable receipt. No PipeWire remote is opened, no pixels are read,
  no AT-SPI elements are read and no input devices are requested. The receipt
  does not establish an application/window identity suitable for a scoped
  semantic or visual grant. Cancellation attempts exact request/session
  closure, and the dedicated connection is closed even on failure; the portal
  contract closes sessions when their creating client disappears.
- All native waits are bounded by the common CallContext (up to 30 seconds),
  plus separate short best-effort cleanup deadlines. The module accepts no
  nonlocal D-Bus transport, exec transport, system bus, global X11 fallback or
  externally supplied native handle in production. Property/response decode
  limits supplement the D-Bus library's own transport message limits; they
  are not a claim of protection against a compromised session bus.
- Before enabling screenshots or semantic actions, a real compositor/PipeWire
  selected-window identity binding, bounded frame reader, sensitive content
  exclusion, AT-SPI selected-surface identity binding, and native acceptance
  tests are required. RemoteDesktop device flags alone are not a safe
  selected-window input authorization. There is no automatic permission grant.

Official contracts:
[ScreenCast](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html),
[Request](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html),
[Session](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html),
[RemoteDesktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html),
[D-Bus](https://dbus.freedesktop.org/doc/dbus-specification.html),
[AT-SPI launcher](https://gitlab.gnome.org/GNOME/at-spi2-core/-/tree/main/bus).

## Protocol verification

The ordinary Linux unit tests need no desktop service. The ignored
`private_bus_real_wire_portal_scope_and_cleanup` test needs a dedicated,
isolated D-Bus daemon, not the current user's bus. Set
`LITSHOP_CUA_TEST_PRIVATE_BUS` to that temporary fixture's address only.
The fixture registers synthetic portal/AT-SPI interfaces, sends responses
before method returns, asserts exact selection options and confirms cleanup.
It checks absence, valid one-window response, monitor substitution, owner
refusal, missing response, wrong session identity, multiple streams,
persistence, and live cancellation.

For a Unix fixture, use an empty isolated session bus with a dedicated socket
named `litshop-cua-private-test.sock` in a private temporary directory under
`/tmp`. In a sandbox which forbids Unix sockets, the **test-only** code also
accepts an explicitly designated isolated D-Bus fixture bound to
`127.0.0.1`; it is not a production fallback. Never use an existing personal
or system bus for this fixture. This validates the real D-Bus wire and mock
portal contract, not a physical desktop/compositor, visual content, permission
dialog or PipeWire stream.

On a headless machine without desktop services the adapter remains unusable
for Agent capture/action. Do not report Linux visual/semantic automation as
implemented until actual selected-surface acceptance passes.
