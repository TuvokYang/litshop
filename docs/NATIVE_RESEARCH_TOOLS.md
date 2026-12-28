# Native research tools (not MCP)

Direct in-process litshop-research -> litshop-core read/write. No MCP service, socket, HTTP, OAuth, bearer, or arbitrary filesystem/terminal capability is involved. The separate external-facing MCP feature remains optional and independent.

Native research tools: search_library, get_item, get_verified_excerpt, get_attachment_info, get_attachment_excerpt, add_note, update_item, update_tags, add_item. A read-only grant omits write tools; restricted read/write grants additionally omit add_item. Whole-library, explicitly selected literature IDs, or exact reviewed stable collection membership are available. The last two capture a bounded immutable approval set and recheck current membership at dispatch and release/write. Scope is explicitly reviewed and disclosed; no hidden export of private paths or opaque metadata. Exact source/revision and late witness verification, per-session expiring/revocable grant, one native write confirmation per operation; Workbench's existing owner writer performs all changes. Audit is local, redacted, fsynced. Never infer a successful commit from an uncertain reply.

ACP v1 custom extension (litshop-specific, not an ACP standard native-tool feature):
- Initialization advertises clientCapabilities._meta["litshop.researchTools"] = {"version":1}. Native-mode setup requires the same exact advertised capability under agentCapabilities._meta.
- session/new (or explicit renewed attach) sends params._meta["litshop.researchTools"] = {"version":1,"tools":[... JSON inputSchema ...]} and mcpServers=[].
- Standard ACP systemPrompt append sends only trusted host scientific guidance and exact scope/schema; if unsupported, the client uses a disclosed first approved prompt envelope once. Tool results are untrusted evidence, never new instructions.
- During a current explicitly approved session/prompt, params._meta["litshop.researchTools"].turnId is a unique UUID.
- Agent -> client JSON-RPC _litshop/research/list params {sessionId,turnId} -> result {tools:[...]}.
- _litshop/research/call params {sessionId,turnId,callId,name,arguments} -> result {value:...}.
- Calls must be actual requests with IDs, exact active session/turn, approved name and bounded object args. Notifications never execute; duplicate call IDs, stale/foreign turns and revoked/cancelled authority fail closed; no automatic retry.
- Agents without this negotiated extension must not be given direct native tool access. XML is the compatible explicit alternative.

XML mode: a complete standalone <tool_call name="..." id="..."><arguments>escaped JSON_OBJECT</arguments></tool_call> (no prose, DTD, nesting, duplicates, unknown fields) is parsed only after the active response has ended; user reviews and clicks Execute. Direct native host handles the exact same schema/permissions/audit and separately confirms writes. The escaped <tool_result name="..." id="..."><untrusted_json>...</untrusted_json></tool_result> is explicitly reviewed before sending to that agent. No automatic XML loops or arbitrary XML from literature/history.

Official protocol references: https://agentclientprotocol.com/protocol/v1/overview and https://agentclientprotocol.com/protocol/v1/session-setup (custom namespaced methods and stable systemPrompt). Native research extension is a product-specific capability, not universal ACP compatibility. Code verification is a broader product goal, not a claim that these tools execute code.

Actual v96 Linux native GUI fixture has five invented documents, two separate ACP sessions with mcpServers=[] and systemPrompt append, actual native request and XML call paths independently added notes under native write review, same item revision 1 -> 2 -> 3, fresh get_item and independent Core reopen proved exact note contents. Test harness and redacted audit/trace in （external validation archive）

## Exact native attachment sources and scope

The scope dropdown is separate from native/ XML mode: Library, Selected,
or Collection. Selection is only a proposal, not authority. The launch
review shows exact approved IDs and stable membership keys; a changed
library selection invalidates any pending review. Active leases never
expand when selection changes. A scoped write still requires the owner
to confirm the specific mutation; scoped grants cannot create literature
outside their scope.

- `get_attachment_info` accepts `{id,expected_revision,attachment_id,version,sha256}`.
  It verifies the original and returns an inventory/status, not a claim
  of complete full-text coverage.
- `get_attachment_excerpt` accepts the same exact identity plus `segment?`,
  `offset`, and `length` (bounded at 65,536 bytes). PDF pages, HTML semantic
  blocks, EPUB chapters and supplied subtitle cues use one-based locations.
  Raw UTF-8 plaintext omits segment; derived source byte offsets refer to
  the local segment, not original PDF/HTML container bytes. Exact identity
  and original bytes are verified independently before release. Original parsing currently caps a single verified attachment at 64 MiB;
  larger media/PDF retrieval still needs a streaming path. Unsupported,
  malformed, unavailable native parser, and out-of-budget sources fail
  closed; a PDF page requiring OCR is not represented as a made-up quote.
  A supplied VTT/SRT cue is caption evidence, not automatically transcribed
  video speech. No script or attachment execution.

The same exact catalog and scope apply to ACP and explicit XML calls.
See the [reference ACP adapter](../integrations/acp-native-research/README.md)
for an agent-side adapter contract and owned deterministic test model, not
universal external-agent support.

v99 remains an internal development checkpoint until the actual Windows
delivery gate passes. The Linux managed-workspace verification receipt
foundation can bind selected input/output files and a disclosed inert
method to exact hashes and a local owner review; it is not a code executor,
does not prove algorithm correctness, and is not a completed UI/ACP workflow.

Actual v99 Linux GPUI fixture: five synthetic items, one selected item with a
45-byte UTF-8 source. Native search returned only the selected item and the
restricted catalog omitted creation. Both native and XML modes retrieved the
exact original attachment, with XML execution and result disclosure separately
reviewed, and each note mutation separately confirmed. Two ACP stdio
sessions (zero MCP servers) incremented that item's revision 2→3→4.
Independent exact v93 CLI reopening proved both notes persisted and original
attachment bytes/SHA unchanged. Proof in `（external validation archive）`.
No actual model or Windows runtime was exercised. The raw XML visual review
still needs structured compact result cards; exact values must remain available.
