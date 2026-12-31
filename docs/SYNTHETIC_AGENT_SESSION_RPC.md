# Synthetic ACP acceptance RPC

This is a distinct development acceptance transport, not a production Agent
backend. Ordinary library/research, metadata writer, settings and MCP
daemon invocations continue to advertise no interactive Agent authority.
A browser cannot turn on this mode using an ordinary request or host claim.

An explicit local test host may start exactly:

    litshopd --synthetic-agent-owner allow --synthetic-agent-rpc-root /absolute/real-parent/litshop-agent-session-fixture-<v4-UUID>

The selected fixture directory MUST NOT already exist. No personal library,
project/archive, profile path, executable, arbitrary argument, network route
or credentials may be supplied. Both flags are required, and any combination
with normal library, metadata, research, settings or MCP flags is denied.
Current private fixture creation is Unix-only; other platforms fail closed.

The dedicated process creates private device/config/home/tmp directories,
an empty independent library and one fresh research project/schedule. It
overrides its own device configuration and temporary-directory environment
before starting any worker. The single profile is fixed to this daemon
executable (reviewed SHA-256), with the exact argument for its compiled-in
synthetic ACP peer. Profile/role and physical root binding are rechecked.
The peer processes only bounded ACP JSONL protocol messages, emits a clearly
synthetic literal text echo through real session/update and terminal
responses, and handles an actual session/cancel. It does not evaluate the
text, access files, run commands, make network connections, use tools or
authenticate. This is an intentionally controlled compiled peer, not an
OS sandbox for arbitrary external executables.

The sole scheduler writer and actual MainCoordinatorSession/SessionManager
persist the real actor reservation, Ready activation, turns and closure.
Workflow tools, native MCP/tools, arbitrary file/terminal/network access,
attachments, queue, model/role switching and authentication are not enabled.
Application RPC is still private inherited stdio, not a public HTTP service.
Any subsequent development HTTP test host must be separate, explicitly
synthetic, exact localhost, and must never accept paths/executable/argv or
credential-bearing provider configuration from a request.

## Typed protocol

Initialize with host.synthetic_agent_owner=true only on this dedicated
startup. Capability synthetic_agent_runtime and opaque
synthetic_agent_session are returned on actual activation; the production
agent_runtime_bridge remains false.

- RPC 100: status, precise project/generation, fixed profile, exact actor
  conversation/epoch/revision/turn, state, current admitted user text,
  actually received nonempty ACP chunks (absent before any wire text), bounded (16 turns) terminal history,
  can_send/can_stop, reaping and archive failure. No raw provider ID/path.
- RPC 101: connect/send/stop/close, exact one-use view and all identity
  fields echoed. SEND literal UTF-8 text is bounded to 4096 bytes. Accepted
  admission returns the actual SessionManager turn only, not guessed
  completion. Stale/wrong scope is refused. STOP is the exact active turn;
  CLOSE or stdio EOF cancels, reaps the worker and closes the coordinator.
  No auto-resume or second actor.

Do not send real user documents or secrets to the synthetic peer. Keep
actual host approval, provider configuration and scoped research tools
outside this test mode.

## Tests

    cargo test --locked -p litshop-rpc --test synthetic_agent_runtime

Four actual local subprocess regressions exercise ordinary/forged/unclaimed
mode denial, physical non-adoption of existing or mixed-startup roots, and
real initialize/stream/completion/cancel/EOF with exact persisted transcript
and scheduler closure, plus explicit Close with observed worker reap and denied second actor. The test does not imply commercial model or native
browser UI acceptance.
