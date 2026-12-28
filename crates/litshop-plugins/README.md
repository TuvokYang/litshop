# First-party service crate

This crate provides:
- Stable version-1 built-in plugin registry and a pure citation service JSON contract.
- CSL-JSON, BibTeX, and RIS metadata exports; simple plain reference renderers (not a CSL style engine).
- ACP v1 local stdio client, initialization, session creation, text prompt stream, cancellation and denied permissions. The selected executable is locally launched, not an ACP-server registry auto-installer. No direct database access or host filesystem/terminal tools are exposed over ACP.
- Source-linked AI summary and translation drafts; results are never saved automatically. The model's use of source markers is **not** independently verified.
- TypeScript contract definitions only, not a runnable TS/XPI runtime or Zotero API bridge.

## ACP safety

User must explicitly approve the selected executable and argument list. A trusted external process may operate under the user's native OS permissions; no native sandbox is implemented. Environment variables are cleared by default except basic platform variables, and the working directory is a fresh temporary directory. This is not a security boundary. Credentials and ambient environment can be inherited only deliberately. Windows .bat/.cmd are rejected, and no shell string is constructed. No system prompts or arbitrary document paths are inferred from a tool result. Agent-handled authentication is available only after an advertised, explicitly selected native consent action; terminal login commands are never executed by this client. No ambient API keys are injected automatically. Output limits and timeouts bound individual ACP operations; cancellation handles belong to one turn; a queued cancellation prevents sending source text, and an unconfirmed cancellation faults the transport after bounded waiting and terminates the direct child (not an OS process group).

ACP protocol v1 source: <https://agentclientprotocol.com/protocol/v1/overview>, <https://agentclientprotocol.com/protocol/v1/initialization>, <https://agentclientprotocol.com/protocol/v1/session-setup>, <https://agentclientprotocol.com/protocol/v1/prompt-turn>.

## Test

From workspace root (Linux and Windows):

```
cargo test -p litshop-plugins
cargo test -p litshop-plugins --features test-agent
```

The opt-in test fixture is a deterministic local Rust child process used to test the actual ACP JSON-RPC transport, stream filtering, rejection of permission and filesystem requests, cancellation, and summary source references. No external ACP service credentials are needed. Real third-party agent compatibility must be tested separately.

 
## Multi-Agent native workspace
`AgentProfile` / `AgentRegistry` provides a bounded device-local registry with
atomic save, advisory cross-process lock, CAS digest and exact revision checks.
No implicit process launch, credentials, trust flag or ambient environment
inheritance is persisted. Only explicitly selected env variable names are
resolved immediately on reviewed launch, and an optional direct working
directory is reviewed (default separate temporary workspace).
`AcpClient::spawn_reviewed` requires explicit consent and rechecks executable
canonical path, SHA-256 and cwd before spawn; it does not guarantee a malicious
local process cannot replace the executable after the check or change scripts/
dependencies. Native trust and OS permissions still apply.
 
`SessionManager` owns one process/workspace/ACP session per local conversation.
Different local IDs may have identical remote IDs without mixing history,
streamed text or cancellation. At most eight live workers per manager. Closed
or failed workers are reclaimed by the native UI; nonprompt cancellation during
initialization/attachment faults the transport and terminates the direct child.
No direct library write authority or default source context. History is
in-memory unless explicitly exported; export may contain user material and
uses no-clobber file save. Explicit Load/Resume requires matching profile
revision and executable SHA and supported ACP capabilities. Prior local text is
never automatically re-sent to a newly connected Agent.
