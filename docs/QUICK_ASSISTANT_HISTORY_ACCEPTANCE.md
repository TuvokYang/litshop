# Quick Assistant read-only archive acceptance

This feature is a dedicated, explicitly reviewed local stdio history reader. It is not a live Quick Assistant bridge. The WebView opens only issued ephemeral selection keys; the owner token, exact catalog revision and cursor stay in the host process. Existing ordinary chat and research owners cannot read this origin via their respective routes. No browser HTTP route, model, launch, write, artifact download or filesystem path authority is added.

The reviewed RPC owner retains one read-only SQLite catalog file binding for its lifetime. It checks both the selected library and the reviewed catalog before and after every read. Same-path replacement (even identical bytes) or creating an initially absent catalog requires a new owner scope.

## Tests

- `cargo test --locked --offline -p litshop-research finalized_quick_history_is_origin_scoped_paged_and_readonly`
- `cargo test --locked --offline -p litshop-research held_finalized_quick_history_refuses_physical_catalog_replacement`
- `cargo test --locked --offline -p litshop-rpc --test quick_assistant_history` (actual daemon, finalized/legacy/pending scopes, revision, chunks, empty artifact index, replaced file/root and initially absent catalog)
- `app/vscode/test/quick_assistant_history.test.ts`: ordinary isolated HostBridge logic unit test; not a daemon claim.

## Actual cross-language acceptance (Linux)

Build the exact integrated native `litshopd` and use its absolute executable path. Bundle the actual smoke script using the pinned local esbuild; the bundle imports the real production client and bridge. Example, from the repository root with restored locked dependencies:

```sh
app/vscode/node_modules/.bin/esbuild app/vscode/test/quick_assistant_history_actual.ts \
  --bundle --platform=node --target=node20 --outfile=/tmp/litshop-quick-history-actual.cjs
LITSHOP_QUICK_HISTORY_SMOKE_DAEMON=/absolute/path/to/litshopd \
LITSHOP_QUICK_HISTORY_SMOKE_NODE="$(command -v node)" \
LITSHOP_QUICK_HISTORY_SMOKE_BUNDLE=/tmp/litshop-quick-history-actual.cjs \
  cargo test --locked --offline -p litshop-research \
  agent_chat_catalog::quick_chat_artifact::tests::cross_language_quick_assistant_history_reads_real_sealed_archive -- --ignored --exact
```

If using a filter without the fully qualified Rust test module name, omit `--exact` or supply it in full (`agent_chat_catalog::quick_chat_artifact::tests::cross_language_quick_assistant_history_reads_real_sealed_archive`). Missing tool paths fail the explicit ignored test; it never reports success via a fixture transport fallback. The test creates a fresh validated literature library and exact SQLite catalog, writes real finalized text through the existing QuickChatWriter, seals actual bytes from a reviewed private temporary root after lifecycle reap using the actual artifact writer, retires and verifies the original temporary root, then starts the real daemon from the production TypeScript client. It checks actual displayed messages plus a nonempty metadata-only sealed artifact index, stale/raw ID/attempted live intent rejection, and that the browser projection contains no raw catalog/artifact IDs or source paths. The Rust fixture owns and removes its own temporary tree. This does not execute or contact a model, network provider or user workspace. Windows/macOS actual reader integration remains separate from this Linux-only physical artifact smoke.
