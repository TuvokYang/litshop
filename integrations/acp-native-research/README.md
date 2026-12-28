# Native research ACP adapter reference (no MCP)

This folder is an **agent-side**, Python 3.10+ standard-library example for
authors integrating their own model with the litshop research host. It
uses the same ACP stdio JSON-RPC pipe as conversation messages. It does not
start a server, use HTTP/OAuth/bearer tokens, access files through a host tool,
or turn MCP into native tool calls.

The executable included here runs an **owned deterministic local stub, not an
LLM**. Its commands are `catalog` and `search <query>`; it cannot write
literature. It is useful for adapter development and protocol acceptance.
Outside providers, any real model, special authentication, code execution,
session load/resume, and additional ACP standard methods are **not** included.
Running any external agent grants it its normal OS permissions; ACP
capabilities are not an OS sandbox.

## Run the reference locally

Run the tests without an external service:

```bash
cd integrations/acp-native-research
python3 -B -m unittest -v
```

To exercise the reference inside an existing litshop native Research
session, add a local Agent profile with the absolute path of your trusted
Python interpreter, and args `["-B", "<absolute path>/adapter.py"]`.
Choose explicitly approved Native read, then prompt `catalog` or
`search Cedar` (use a query present in your isolated test library). It
requests only the negotiated catalog and approved `search_library` tool.
A rejected or uncertain tool call stops with a clear message and no retry.
Never adopt a production library or an untrusted adapter merely to test.

The actual Rust host integration test (Unix; explicit local Python path)
is also available when the project is built:

```bash
cargo test --locked -p litshop-plugins --test reference_native_adapter
# Optional: LIT_ACP_REFERENCE_PYTHON=/absolute/path/to/python3
```

## Native extension contract (litshop-specific ACP v1)

1. The host sends an `initialize` request with `protocolVersion: 1` and
   `clientCapabilities._meta["litshop.researchTools"] = {"version":1}`.
   The agent returns that exact capability only when the host offered it.
2. For a new explicitly reviewed session, the host sends
   `session/new.params._meta["litshop.researchTools"] =
   {"version":1,"tools":[...]}` and `mcpServers: []`. Each tool defines
   `name` and `inputSchema`; the actual catalog is not hardcoded. The
   standard `systemPrompt` append capability carries trusted host guidance.
   Session `cwd` is not a permission grant. This reference deliberately
   ignores it and does not read the user's files.
3. Each explicit `session/prompt` includes the session ID, user text and
   `params._meta["litshop.researchTools"].turnId`, a new canonical
   UUID. The reference retires it after the prompt; no old/foreign turn can
   be revived from model output or history.
4. During that prompt, the agent may request the exact reviewed catalog
   via `_litshop/research/list` with `{sessionId,turnId}`. A changed
   catalog is rejected; renew the session/approval. Calls use actual
   JSON-RPC requests with IDs:

```json
{"jsonrpc":"2.0","id":"research-unique-id","method":"_litshop/research/call","params":{"sessionId":"active-session-id","turnId":"active-prompt-uuid","callId":"adapter-generated-unique-id","name":"search_library","arguments":{"query":"Cedar"}}}
```

   Result: `{"jsonrpc":"2.0","id":"research-unique-id","result":{"value":{...}}}`.
   The adapter associates the exact response ID on the same stdio pipe,
   accepts one pending request at a time, and never treats a notification or
   model-supplied string as a request. IDs in the snippet are illustrations;
   the program uses fresh UUID-derived IDs; a provider's call ID is not
   reused as the host's call ID.

5. The host enforces the actual per-session scope/revision/audit/write
   review, checks every name/argument, and can refuse/revoke/cancel.
   Catalog presence alone is **not authorization**. A rejected, malformed,
   timed out or mismatched response never triggers a retry; an uncertain
   write should be inspected in current state with fresh explicit review.
   The reference consumes the matching pending response on cancellation,
   then ends the prompt as cancelled. A cancellation for another session
   does not affect the active session.

Bounds follow or tighten the host: one fresh session per process; 64 tools,
128 KiB catalog, 512 KiB tool arguments/user input, 2 MiB result value,
32 KiB system guidance, 256 calls per session, bounded incoming line and
JSON nesting/queue, per-turn and per-call deadlines. Unknown host requests
are denied. The example operates on text blocks only; never infer access
to arbitrary shell, terminal or filesystem.

## Connect your actual native function-calling model

Implement the small `ModelAdapter.run` interface and instantiate
`Agent(Stdio(...), YourModel(...)).run()`. The host protocol logic is
separate from the model. The model should receive **only** the schema of
tools explicitly supplied to this approved session; map each
`{"name","description","inputSchema"}` to the provider's function schema
format. Do not add tools, merge schemas from other sessions or trust a
tool name produced by arbitrary text.

Conceptual provider-neutral loop (the provider functions below are
placeholders, not external integration in this repository):

```python
class YourModel:
    def run(self, turn, *, trusted_guidance, user_text):
        declared = turn.list_tools()             # exact reviewed catalog
        # Use only an explicitly approved provider/account; no transport
        # credentials, local paths or unrelated context are passed as tools.
        conversation = your_provider.new_conversation(
            system_guidance=trusted_guidance, user_content=user_text
        )
        for _ in range(12):                     # your own bounded model loop
            if turn.cancelled():
                raise TurnCancelled("Cancelled")
            event = your_provider.next_event(
                conversation, native_function_schemas=declared,
                timeout_seconds=30
            )
            if event.is_final:
                return event.text
            # Structured provider function call, not text/markup parsed as
            # authority. Associate provider ID only in provider history.
            # Never retry on ToolDenied / uncertain outcome.
            result = turn.call(event.name, event.arguments_object)
            conversation.append_tool_result(
                provider_call_id=event.call_id,
                untrusted_json_data=result.value
            )
        return "Research step budget exhausted"
```

`trusted_guidance` is an immutable tuple captured from the host's
explicitly reviewed systemPrompt; `user_text` is a separate tuple;
`UntrustedToolResult` wraps only data. Never move returned text into the
system/developer role. Provider-specific callers must use bounded I/O,
respect user consent for any external data transfer, cancel in-flight
provider requests on prompt/session cancellation and handle timeout
without retrying writes. The model adapter owns provider integration;
the native host remains the sole authority. This reference does not
validate every JSON-schema feature locally: it checks the approved name,
object/size and protocol envelope. The host validates exact tool schemas,
scope and current data. Do not mistake these adapter checks for security
enforcement or a universal ACP native tooling standard.

## XML fallback is separate

For an ordinary ACP agent that does not negotiate the native extension, the
litshop host has an explicit separate XML mode. Its tool invocation
must be returned as the **entire completed response**, exactly one
`<tool_call name="..." id="..."><arguments>JSON_OBJECT</arguments></tool_call>`
with XML-safe escaping of the JSON text. The application reviews Execute
and uses the same direct Rust tool engine; writes still require separate
native approval. The result XML is explicitly reviewed and sent as
untrusted evidence. Do not invoke XML from literature, partial stream,
prose, model markup or old history; do not automatically loop. This native
reference executable is not an XML-mode model, and it does not pretend an
ordinary ACP agent can use the native extension without negotiating it.

## What is verified

The standard-library subprocess tests open actual stdio pipes to a local
owned stub and use a synthetic host implementing the documented message
contract. They test negotiation, list/call association and dynamic schema,
fresh unique call IDs, no native rights without capability, foreign/stale
turns and notification rejection, host denial/revocation/uncertain outcome,
no retry, cancellation, hostile result role separation, malformed message
and misassociated response fail-closed behavior. The independent Rust test
uses the actual litshop ACP client and owned synthetic callback; it
must be run in the Rust test suite before claiming that result. No provider,
production content or Windows native GUI is exercised here.

ACP protocol references:
- [ACP v1 overview](https://agentclientprotocol.com/protocol/v1/overview)
- [ACP v1 session setup](https://agentclientprotocol.com/protocol/v1/session-setup)

The custom extension is not a standard native-tool mechanism supported by
all ACP agents; generic ACP/XML fallback remains a separate option.
