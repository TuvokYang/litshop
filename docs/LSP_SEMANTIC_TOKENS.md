# Negotiated actual semantic tokens on the native editor bridge

This extends the reviewed LSP service/worker with actual semantic token results. It does not add grammar dependencies, install a server, start a production process, or paint fake colors in an editor.

* The client advertises full/delta requests and accepts delta **only** when the actual initialize response advertises `semanticTokensProvider.full.delta:true` and the same still-open connection/document has an accepted nonempty prior provider result ID and its exact raw relative integer array. Full-only servers still receive full requests. No inference from server/language names.
* The previous provider result ID is private protocol state attached to the exact request. Accepted raw data can be retained across a real edit solely as a delta base, never as the current editor projection. Cancellation, close/reopen, stale version/epoch/response and failed connection cannot install or overwrite a base. Explicit current request receives either a full replacement or raw delta validated against its precise previousResultId.
* Delta edits use **integer array offsets**, not normalized token indexes. Sort edits by original-array start, reject overlap, ambiguous same-offset edits, out-of-range indices, excessive edit/inserted lengths and incomplete five-integer tokens. Reconstruct atomically within the existing cap; run the existing full semantic normalizer against the **current** exact UTF-16 snapshot and negotiated legend, including overlap, modifier and expanded-label budgets. No partial installation or raw edit relay to client.
* An explicit `null` response is NoResult/Unavailable; malformed or server-rejected responses are unavailable and clear the delta cache. Actual empty full tokens are observed empty. A later explicit refresh requests full after invalidated base; no automatic retry, fake empty or stale colors.
* The native service supplies full normalized token replacement frames (camelCase tokenType and resultId field null), never provider IDs/raw delta/source locators. Diagnostic and semantic results occupy two independent bounded latest slots in the owner mailbox. Atomically drain both in globally increasing service sequence, checking live exact document/epoch/revision/text digest. Native Projection independently validates ranges, labels, exact text and sequence; semantic null clears only semantic tokens and retains current diagnostics. Owner edits immediately clear both streams; no extra GUI process route is added. The existing actual InputState is not replaced, and decoded tokens are not claimed to be rendered as inline colors until native editor drawing support is integrated.

Reference: official [LSP 3.17 semantic tokens](https://github.com/microsoft/language-server-protocol/blob/gh-pages/_specifications/lsp/3.17/language/semanticTokens.md).

## Acceptance

```sh
cargo test --locked --offline -p litshop-lsp -- --include-ignored --test-threads=1
cargo check --locked --offline -p litshop-gui --tests
```

New real local controlled Python stdio test `actual_editor_worker_semantic_full_delta_stale_and_null_distinct`: real initialization negotiation, full plus independent diagnostics, actual cancellation and document change, rejected stale delta (must not alter next previousResultId), current unsorted raw delta, full empty replacement to delta, null->explicit full, malformed overlap->explicit full, exact current byte ranges/opaque DTO, actual shutdown/reap. New protocol normalization negative and native pure DTO projection test preserve diagnostics vs semantic null/empty. No installed language-server or physical GUI coloration claim.
