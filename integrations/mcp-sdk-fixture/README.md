# Official MCP SDK interoperability witness

This is an **opt-in, owned synthetic integration test**. It creates a temporary library and private authorization store and uses the native server's exact-bound fixture approval callback, never your actual library, user accounts, external services, or model API. SDK requests are restricted to the fixture's numeric loopback origin. The client uses native SDK OAuth discovery, Dynamic Client Registration, PKCE S256, state/issuer verification and confirmation-driven scope step-up. Its browser completion is simulated by following only the synthetic local approval endpoint and intercepting the callback parameters.

Pinned upstream packages: `@modelcontextprotocol/client@2.6.0` (modern auto and explicit pin) and `@modelcontextprotocol/sdk@1.32.3` (legacy Streamable HTTP). Metadata and lock file record exact integrity values. Their upstream project is [modelcontextprotocol/typescript-sdk](https://github.com/modelcontextprotocol/typescript-sdk/releases). Install with lifecycle scripts disabled.

Linux/macOS bash, from repository root:

```sh
(cd integrations/mcp-sdk-fixture && npm ci --ignore-scripts --no-audit --no-fund)
export LIT_MCP_SDK_SCRIPT="$PWD/integrations/mcp-sdk-fixture/sdk-witness.mjs"
export LIT_MCP_SDK_NODE="$(command -v node)"
cargo test --locked -p litshop-mcp --test official_sdk -- --ignored --nocapture
```

The witness is excluded from normal Rust tests and must be explicitly enabled. It requires Node 20+ and the pinned dependencies. Windows runtime has not been verified by this witness. It exercises modern 2026-07-28 auto negotiation and pin, legacy SDK initialize/session, tool catalog/search/get, all ten research prompts, original attachment resource bytes, verified UTF-8 title and attachment excerpts, native-confirmed note publication, an actual two-chunk staged upload with historical retry, and an exact reviewed two-document metadata batch. It validates that four independent OAuth scope step-ups preserve prior permissions while the original read-only bearer remains unable to access newly granted capabilities. It does not claim every third-party app or all optional protocol features work.

Security boundary: this app's current authorization service is **device-local HTTP only**, numeric loopback bound. The official SDK's built-in loopback acceptance requires no TLS/issuer validation override; this fixture is not a certification of a remote/production HTTPS OAuth authorization service. The [2025-11-25 authorization specification](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization#communication-security) requires HTTPS authorization server endpoints; loopback redirect URIs are a separate exception. The [2026-07-28 security and authorization requirements](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) also apply for production deployments. Never expose this fixture or the loopback service to a network, and never disable TLS verification. Modern catalogs use [private, immediately stale cache hints](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/caching).
