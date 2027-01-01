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

### Dedicated fixture read-scope correction

The opt-in synthetic browser integration actually failed during initialize
at `SyntheticAgentApplicationClient.connect`'s strict capability check
before the first controlled ACP session. The preexisting Alpha85 source
and later native workbench source both constructed the same dedicated
fixture with `ReadScope::open(library, Some(studies))` and the progress
archive attached. That granted ordinary research progress and advertised
`researchHandoffHistory`, `researchEvidence`, and `researchBoardSignals`
while the synthetic-only client explicitly requires those capabilities to
be absent. Rebuilding without correcting that scope would not solve the
mismatch. The dedicated daemon now binds only its exact fixture library to
ordinary read scope; its actual fixed `SyntheticAgentRuntime` exclusively
retains internal project, physical studies/config bindings, scheduler,
controlled peer, and actual transcript persistence. No client predicate
or RPC authority check is relaxed. Ordinary research/project/progress/
history/evidence/handoff requests on the synthetic daemon are actually
denied, not merely hidden by capability values.

The existing real Rust daemon test now asserts all ordinary research
capabilities absent and ten corresponding RPC requests refused while
preserving controlled real Connect/Send/Stop/EOF/close and archive checks.
Following actual reap, it opens a separate explicitly reviewed ordinary
read-only daemon over the generated fixture library/studies and checks
the same real project ID/generation, without synthetic authority. The
existing cross-language browser test already reopens that separate
read-only daemon after close and remains unchanged. These are isolated
acceptance fixtures only, not a production native user authority change.
Exact coordinated commands after building the matching locked daemon:

```sh
cargo test --locked --offline -p litshop-rpc --test synthetic_agent_runtime -- --nocapture
LITSHOP_TEST_SYNTHETIC_DAEMON=/absolute/path/to/exact/litshopd \
  node --test app/browser-preview/dist/synthetic-agent.test.cjs
```

No actual rerun is claimed until the integrated matching daemon build
and tests are performed. Do not substitute an obsolete binary or any
external/commercial provider.


### Actual subprocess scope acceptance and browser stop fixture timing

The normally merged scope correction (`e96`, matching the dedicated
read-scope source) completed its locked/offline Rust integration build in
44.05 s and all four actual subprocess cases passed in 23.06 s. The
cross-language browser fixture subsequently passed its strict initial
capability check, genuine connect, first stream and completion, and second
send admission. It failed the second exact Stop with HTTP 409 at the
browser test's positive cancellation request, not at startup. The
negative wrong-turn request correctly returned 409 without reaching the
native worker. The old test was waiting only for mailbox-visible Running
and captured that status before actual second-turn wire text; the real
worker may still be installing its cancellation handle and advancing
runtime revision during journal/observer preparation. The controlled
Rust fixture already waits for the actual peer's second wire chunk and
then obtains a fresh same-turn status before cancellation.

The browser test now deliberately follows that sequence, checks the same
conversation, session epoch, exact physical second turn and newly issued
view before one Stop request, and requires the actual partial second
response rather than the full naturally completed echo. It does not retry
an attempted Stop or relax any host/RPC/current-turn validation. If the
one-second controlled peer has already completed before the fresh review,
the fixture fails explicitly. No new delay, production authority change
or new successful browser run is claimed by this test correction.
