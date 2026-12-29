# litshop-network

Device-local routing settings for downloads, ACP Agent profiles and future
network services. Storage is `litshop/network-routes.json` beneath the platform
configuration directory (LOCALAPPDATA on Windows; XDG_CONFIG_HOME or ~/.config
elsewhere), not part of .lit documents or WebDAV content.

The effective route is the exact target assignment, then the Agent default
for individual Agent profiles, then the application default. A new device
defaults to Direct. Settings use an advisory writer lock and atomic replacement
with compare-and-swap of the loaded file digest. A stale editor must reload.

- Direct: no ambient proxy for HTTP clients or ACP launch environment.
- Explicit: HTTP, HTTPS, SOCKS5, or SOCKS5H proxy endpoint, without credentials.
  Proxy connection errors do not retry directly. Exclusions accept literal IP
  addresses, CIDR ranges, exact ASCII hostnames, or dot-prefixed DNS suffixes.
  Reqwest always bypasses literal loopback and localhost.
- System (environment): capture validated HTTP_PROXY, HTTPS_PROXY, ALL_PROXY,
  and NO_PROXY variables, including lowercase equivalents. Conflicting
  settings, unsupported bypass syntax, credentials, or no configured proxy
  fail explicitly. If only one scheme is configured without ALL_PROXY, the
  other scheme is direct and is shown as such in the launch review.
  Native desktop proxy autodiscovery and PAC/WPAD are not implemented here.

ACP Agent launch reviews capture the immutable effective route, and verify it
again immediately before starting the process. Changing the route requires a
new review. Device route settings never mutate the host environment, and old
profiles with competing proxy environment references remain editable but
cannot be launched until migrated to Network settings.

Third-party Agent child routing is advisory configuration via process-local
proxy environment variables, not a network sandbox. Agents may ignore those
variables, have their own network settings, or differ in NO_PROXY matching.
The Rust HTTP client factory is the enforced route for requests made through
that factory. It disables ambient proxies and redirects by default; callers
may add a specific verified redirect policy. Credentials in proxy endpoints
are refused; no proxy authentication is supported at present.

The first implementation wires ACP launch and exposes the installer client
factory. Networking of other existing litshop services is unchanged until
they are explicitly migrated to the factory.
