# ACP provider telemetry boundary

Telemetry is local, ephemeral and display-only. Litshop does not read an Agent's credentials, OAuth storage, local token database or subscription dashboard. It never starts another CLI or invokes a slash command to guess quota. No provider URL or raw extension metadata becomes an action, prompt, or stored history.

- The [ACP v1 usage update](https://agentclientprotocol.com/protocol/v1/prompt-turn#session-usage-updates) reports the live context window and an optional accumulated cost. These values are not account allowance. The [token usage draft](https://agentclientprotocol.com/rfds/token-usage) adds measured model-call usage and optional cumulative tokens. Cumulative totals replace an earlier value rather than being summed; the older prompt-response usage and per-call usage must not be added together.
- The [quota draft](https://agentclientprotocol.com/rfds/quotas-and-limits) defines a connection-level, capability-gated read-only request and complete snapshot notifications. Litshop only sends the fixed `quota/status` request when the initialized reviewed Agent advertises the object capability `quota`. No automatic prompt, external credential lookup, or generic extension invocation. Explicit refresh can ask the current Agent for its account quota; a remote error clears the old display without inventing zero or a retry time. An empty list is provider-reported no data, not unlimited quota. All quota pools and meters are replaced as received; labels, units, windows and reset timestamps are optional and never inferred from meter names. Account/provider changes invalidate observations. No automatic retry based on resets.
- [Codex ACP v2.18.0](https://github.com/agentclientprotocol/codex-acp/blob/v2.18.0/docs/account-quota.md) implements connection-level quota, including genuine provider rate windows, credits and spend caps when available. This is newer than older upstream issue reports about missing structured quota. Its [release history](https://github.com/agentclientprotocol/codex-acp/releases) also documents measured model-call token usage. Actual plan measurements require a user-authorized connected account; no authenticated plan measurement was performed in the development environment.
- [Gemini CLI v0.74.1](https://github.com/google-gemini/gemini-cli/blob/v0.74.1/packages/cli/src/acp/acpSession.ts) reports turn token counts in the older structured usage field and a compatibility metadata projection. The latter is interpreted only for the exact reviewed managed pin, not as account quota. The existing metadata name does not mean subscription allowance. No documented account quota capability established for this version.
- [OpenCode ACP](https://opencode.ai/docs/cli/acp/#usage) documents context-window usage, session cost and legacy prompt token counts. No established account allowance capability for the pinned OpenCode build; absent capability means unavailable.
- Antigravity (agy): no established documented structured ACP account quota capability for the pinned adapter. [Google’s official usage documentation](https://antigravity.google/docs/cli/commands/usage/#using-usage-in-acp-editors) now describes a user-entered bare `/usage` in a connected ACP editor for a human-readable account/session report, without a model turn when the command is supported. A separately launched `agy usage --json` is documented as a CLI command, but cannot prove the identity of the existing ACP connection and is not a documented ACP wire schema. Litshop does not auto-invoke or scrape either command, read internal endpoints, or inspect its database. The owner can manually use the advertised command; standard typed usage/allowances are shown only when supplied by the Agent.

The parser rejects malformed required identity/count fields, duplicate pools/meters, out-of-budget data and invalid numeric/reset values. Unknown pool state is unavailable and unknown meter status is neutral. It does not expose arbitrary account links, descriptions or other raw fields. Owned local protocol fixtures exercise capability refusal, snapshot replacement, typed usage, idle session binding and remote refusal. These are not authenticated provider account tests.

## Optional exact context components

The [standard ACP v1 context usage notification](https://agentclientprotocol.com/protocol/v1/prompt-turn#session-usage-updates) specifies current used/size and optional cost, not distribution across tools, conversation, system prompt or MCP. [Codex ACP 2.18.0](https://github.com/agentclientprotocol/codex-acp/blob/v2.18.0/docs/token-usage.md#context-window) explicitly documents total context counts; [OpenCode](https://opencode.ai/docs/cli/acp/#usage) likewise documents totals. Gemini 0.74.1's prompt counts are separate from current context occupancy. [Antigravity's documented /context command](https://antigravity.google/docs/cli/commands/context/) presents a CLI report, not a verified typed ACP breakdown for the managed pin. Litshop neither scrapes that report nor automatically submits a prompt; no current managed provider is assumed to report these components.

For a cooperating adapter or fixture, Litshop supports the opt-in display-only extension `litshop.contextBreakdown` version 1. Both peers advertise `_meta: {"litshop.contextBreakdown":{"version":1}}` in their respective initialize capability objects. On the exact attached session's standard `usage_update`, the adapter may provide:

```json
{
  "sessionUpdate": "usage_update",
  "used": 80,
  "size": 200,
  "_meta": {
    "litshop.contextBreakdown": {
      "version": 1,
      "tools": 12,
      "conversation": 30,
      "systemPrompt": 8,
      "mcp": 5
    }
  }
}
```

All component counts refer to the same current context snapshot and must be disjoint: tools excludes MCP; conversation excludes separately counted system and tool/MCP tokens. Each component is an optional nonnegative integer token count; absent/null is unreported, while zero is an explicitly reported zero. The sum must not exceed the standard used count. The remaining used tokens are unclassified (25 in this synthetic example), never allocated to an unknown component. If an extension is missing, unsolicited, malformed, unsupported, or overlaps/exceeds the total, Litshop retains valid standard context counts and displays breakdown as unavailable. Each usage update replaces the complete breakdown, so stale component values are never combined across snapshots. Free capacity, when derived, is distinct from unclassified **used** tokens, cumulative usage, cost, and account allowance. No new executable action, prompt or permission follows from telemetry.
