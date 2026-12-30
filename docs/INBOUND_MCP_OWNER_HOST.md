# Embedded inbound MCP owner transport

The application daemon now has an opt-in, distinct native-owner control lane for the existing read-only inbound OAuth/MCP server. It is **not** the outbound MCP connector or an ACP native tool adapter.

## Trust boundary

The normal daemon, ordinary browser preview, research RPC and agent-settings daemon cannot enable the lane through an RPC request, nor by declaring HostCapabilities.inbound_mcp_review. Only a separately launched local native host can select both an exact existing device-private authorization directory and an unprivileged loopback port, along with the already reviewed library root:

- --library <reviewed-library>
- --inbound-mcp-owner-store <reviewed-device-private-directory>
- --inbound-mcp-owner-port <reviewed-port>

This is an internal startup contract, **not a recommended unattended command**. A trusted app/extension must obtain native owner consent to the exact paths/port **before spawning** that daemon, retain its private inherited stdio, and return the reverse review only after its actual native confirmation. The daemon cannot authenticate human/OS identity or protect against a hostile process already executing as the same OS account and able to choose startup arguments or access files. A self-asserted Host capability in an ordinary process is not authorization. Never expose this startup path or reverse response to a browser/Webview-controlled message, provider, MCP tool, command execution, or network listener. No user-facing VS Code owner launcher/dialog is provided by this backend slice; keep those controls unavailable until the native extension-host entry is wired and independently verified. The existing GPUI direct native approval remains unchanged.

## Wire behavior

Application method 90 lists an actual bounded status page, with an owner-session and single-use view. Entries distinguish pending OAuth consent (self-declared client name, registration fingerprint, exact redirect and scope, logical collection details, snapshot size, attachment and offline-refresh flags, grant lifetime) and existing grant summaries. Management identities are opaque, distinct from OAuth browser polling identifiers and credentials. Neither store/library filesystem paths nor OAuth code, verifier, challenge, state, refresh/access token are projected.

Method 91 requests Start/Stop/Approve/Deny/Revoke for the exact current view. The daemon consumes that view, originates reverse Host review 90 with fresh nonce and exact operation/selected entry, and accepts only the identical typed response after native confirmation. A confirmed Deny sends a denial; declining the review itself changes nothing. One consent decision only targets its exact callback. A reported accepted owner action is not an assertion of token issuance; the original OAuth callback, expiry, audit, S256 PKCE, redirect, resource and revocation checks still decide that.

Start does not listen until confirmed and binds only 127.0.0.1 at the fixed startup port. The original durable authorization store and read-audit group must initialize before reporting Running. Root replacement, faults or owner EOF close the worker and deny outstanding approvals. Physical root bindings are rechecked in each accepted HTTP worker before dispatch and immediately before release, so listener polling is not relied on for an in-flight private response. Stop preserves existing offline-refresh family policy, while explicit revoke destroys the selected credential family in the original backend. No write handler or automatic approval is enabled. Startup/stop/approval never open an external browser or send a network request outside loopback.

## Acceptance

cargo test --locked -p litshop-rpc --test inbound_mcp_owner uses a fresh synthetic library, private auth directory and loopback HTTP only. It exercises default-off/forged claims, declined and tampered native review, stale views, actual S256 authorization and token rejection/issuance, revocation, concurrent pending request separation, disconnect/listener teardown and physical store replacement. It is a mock native confirmation peer, not a real VS Code UI or a commercial external MCP client. Existing MCP OAuth/authorization tests remain the regression baseline. The native_owner_worker_rejects_replaced_store_before_release test exercises an actual physical directory replacement after the successful read is audited and serialized, isolates the worker check from the listener, and requires no private data release and one-way shutdown.
