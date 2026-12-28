# Reproducible opt-in upstream ACP SDK v1 integration

This is a synthetic, owned local agent based on the official stable
`@agentclientprotocol/sdk` API, not an AI-provider integration. It uses no API
keys, network AI calls, third-party commands or user literature. All recorded
source/message content and session state are synthetic temporary test files.

Sources:
- https://github.com/agentclientprotocol/typescript-sdk
- https://agentclientprotocol.com/protocol/v1/initialization
- https://agentclientprotocol.com/protocol/v1/session-setup
- https://agentclientprotocol.com/protocol/v1/prompt-turn
- https://agentclientprotocol.com/protocol/v1/session-config-options

The pinned npm SDK 2.16.1's default entrypoint is **stable ACP v1**, not
experimental ACP v2. Peer zod 4.6.7 is pinned in package-lock.json; optional
MCP dependencies are not installed. Both tar files were hash-verified to
official npm registry integrity before execution; no install scripts run.

From a source workspace, install the two pinned fixture dependencies
(`npm ci --ignore-scripts --no-audit --no-fund` in this folder) only when
explicitly testing; do not include node_modules in source packages. On Linux:

```sh
export LIT_ACP_SDK_NODE="$(command -v node)"
export LIT_ACP_SDK_FIXTURE="$PWD/crates/litshop-plugins/tests/upstream-sdk/agent.mjs"
cargo test --locked -p litshop-plugins --features test-agent --test acp_upstream_sdk -- --ignored --nocapture --test-threads=1
```

The tests are opt-in and require absolute paths to the local Node executable
and fixture. In PowerShell use `$env:LIT_ACP_SDK_NODE = (Get-Command node).Source`
and `$env:LIT_ACP_SDK_FIXTURE = (Resolve-Path crates/litshop-plugins/tests/upstream-sdk/agent.mjs).Path`.
A missing dependency, SDK protocol incompatibility or failed assertion causes a
test failure, never a synthetic success.

ACP v1 load and resume preserve the original cwd. A user's explicitly
reviewed stable folder allows such remote reattachment (if the agent also
supports it); default isolated temporary working dirs are removed on close,
so those histories remain exportable but cannot be remotely loaded/resumed
under a fresh cwd. The fixture checks this protocol condition. There is no
automatic retention of temporary workspace files or bypass of local launch approval. On Linux only, a separate opt-in managed workspace
retains the explicitly reviewed private directory. Managed history format 3
binds the workspace registration and remote session; reopening requires an
explicit new review and native exclusive lease. The SDK managed-history test
recreates the SessionManager and performs actual load (with replay) and resume
(without replay) using the exact same child cwd, verifies remote turn order,
tests history forgery and replacement-directory rejection, and verifies
private workspace content persists. This does not enable Windows managed mode.

The tests cover ACP schema negotiation, explicit authentication consent,
select/boolean config choices, stream updates and stops, permission denial,
hidden/foreign event filtering, explicit replay vs resume, simultaneous
independent processes and cancellation, and the actual strict-cwd rejection.
They do not assert universal ACP compliance, ACP v2, external agent/provider
compatibility or Windows runtime.
