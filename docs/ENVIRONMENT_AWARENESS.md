# Task environment awareness (runtime data, not a model profile)

The environment manager is a host-owned dynamic context producer. It does not modify the frozen system prompt or register an Agent-facing permission to read process environment variables. The configuration describes explicitly registered observation sources, not OS secrets.

## Modes

- Continuous: emit the current observed value on each user/Agent turn.
- Incremental: emit only observed changes since the last acknowledged frame. On the first turn, and after a successful explicitly authorized compaction handoff to a replacement session, emit a full baseline once. Generating or saving a candidate summary is not the handoff.
- When the provider call was not certainly delivered, retain the prepared frame and cursor. Never advance just because the composer queued a request. If delivery outcome is uncertain, preserve the receipt state rather than pretending success. A successful turn acknowledges exactly the earlier frame; changes during delivery remain pending.
- A process restart may require a full new baseline. Durable task and execution records remain authoritative; do not infer missing messages from a clock or a last display snapshot.

Each source is scoped to a specific research group and task/session epoch. A bounded frame is structured data with an explicit untrusted-data marker and source identities. It may guide context but never grant capabilities or override core/role rules.

| Registered source | Provenance | Suggested mode |
|---|---|---|
| Clock | actual host clock, UTC time | Continuous |
| Usage | reported context used/limit, read/write/cache read/cache write; omit unknown | Continuous or incremental |
| Shell | actual authorized executor shell identity, basename only | Incremental |
| FileChange | reviewed workspace transaction/relative path, producing task and revision | Incremental |
| BackgroundExec | owned execution receipt/cursor, bounded sanitized output or status | Incremental |
| PeerTask | same research group, other authorized task state | Incremental |

No arbitrary file-tree scanning to invent activity; no raw OS environment, absolute paths, credentials, argv, proxy details, account identifiers or profile configuration. No claim of shell/background execution while the actual sandbox/executor is unavailable. Cross-project observations must be rejected. Tasks can see only authorized peer state.

The adapter collects real current telemetry and state at safe turn boundaries and emits under the frozen prompt generation. The future Dline standalone runtime can own the same typed source/receipt protocol while Litshop supplies domain/workspace observations. Keep the source registry, frame generation, and delivery acknowledgement independent of the transport. No provider-specific automatic compression or hidden prompt refresh.
