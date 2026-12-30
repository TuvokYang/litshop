# Litshop for VS Code — Application RPC foundation

This desktop extension uses VS Code's native activity bar and two Tree Views: Literature and Research. It never links Rust Core directly or edits the library filesystem. The default connection is read-only; an explicitly reviewed metadata writer uses the typed daemon workflow. It starts a single explicitly selected, locally built `litshopd` child and uses the same single generated TypeScript schema as the native backend contract in `crates/litshop-rpc/proto`. No JSON adapter, custom editor, duplicated PDF viewer, browser, unpacked document access, workspace filesystem binding or Agent runtime.

## Build and test

From the repository root:

```sh
cargo build --locked -p litshop-rpc --bin litshopd
cd app/vscode
npm ci --ignore-scripts
npm run typecheck
npm run build
npm test
```

For real cross-language end-to-end acceptance (not the synthetic Node peer), build the extension tests first, then invoke the existing Rust integration test with the **absolute** Node and script paths:

```sh
# repository root, POSIX shell
LITSHOP_TEST_RPC_NODE="$(command -v node)" \
LITSHOP_TEST_RPC_TS_SCRIPT="$PWD/app/vscode/test/verify-client.mjs" \
  cargo test --locked -p litshop-rpc --test stdio owner_child_real_library_and_reverse_protobuf_host_request -- --nocapture
```

The Rust test constructs isolated temporary Core and Research data and checks original manifest integrity after both clients. Do not substitute your real library in this test. The default Node tests cover the framing, independently scoped request IDs, persistent private process, Host callback, scope check, cancellation, incorrect ID, duplicate envelope, over-limit payload, process exit and timeout; actual daemon test is skipped unless explicit temporary fixture arguments are supplied. The synthetic shebang peer tests are POSIX-only; genuine Rust daemon integration may run on Windows.

To test in a VS Code desktop development host, use the built extension folder as the extension development path, e.g. `code --extensionDevelopmentPath=<absolute-path-to-app/vscode>` (workspace must be trusted and local). The extension is not published or bundled as a VSIX yet.

1. Open Litshop from the activity bar, choose **Connect**.
2. Pick the locally built `litshopd` executable (`litshopd.exe` on Windows), the existing Litshop library directory, and optionally an existing research root.
3. Review canonical paths, then confirm. The child runs with only the reviewed scopes and a small OS environment allowlist, without shell or arbitrary workspace command execution.
4. Literature expands into nonempty read-only metadata; use the search, refresh or Load More buttons. Research shows existing project names and reference counts. Pages are fetched on demand, capped at 64 per request and 4096 displayed entries.
5. Disconnect stops the owned child. Cancellation of an active request also stops it; an unsent canceled request is not transmitted. No replay, background auto-connect, discovery, saved path or remote service is used.

## Optional metadata writer

Read-only **Connect** remains the default. Disconnect first, then use **Connect Metadata Writer** from the command palette or Literature menu. Review the chosen local daemon and exact library; only that explicit choice adds `--metadata-writes allow` to the child invocation. Research remains read-only. A denied capability negotiation closes the child rather than silently substituting another connection.

Use **New Literature** or a current literature item's **Edit Metadata** action. Native quick picks edit only the typed projection: title, authors, tags, collections, DOI, date, publication, type, URL and abstract. Existing fields not edited remain unchanged; each edit uses the exact item revision and full logical manifest SHA-256. The daemon returns the exact before/after snapshot and a single-use review token. The extension opens a read-only virtual document with the human-readable full values and review digest; it is not a working copy. Choose **Review Commit** only after inspection, then explicitly confirm **Commit**, or cancel the review. There are no attachment writes, deletions, implicit edits, or auto-approved commits.

ost commit response is not retried automatically. Connect to the same reviewed library and choose **Inspect Metadata Recovery** to select a retained operation. A different scope cannot inspect the original record. With a recovery-capable daemon the client first requests a read-only native journal inspection; inspect shows exact verified before/after/current metadata when available, current revision and hashes, state and the single allowed native action. A no-journal state authorizes no replay: the owner may mark it inspected (not committed) without removing its record. A native action requires a separate fresh state review and explicit **Commit recovery** confirmation; its exact state digest is recorded before dispatch. The receipt and required action are distinct: even a verified authority commit is kept unresolved if the native status says finalization or projection repair remains. No automatic rollback or re-dispatch is introduced.

When the backend cannot reconstruct an unpublished original proposal, the owner may re-enter the exact original fields and identity manually; both retained local proposal hash and canonical native review digest must match before anything is submitted. No proposal text survives extension restart. An older daemon without the explicit recovery capability still supports normal reviewed metadata operations; it will never receive an unsupported recovery call. A retained in-memory original proposal may be explicitly re-reviewed under the older workflow, otherwise upgrade the daemon for native recovery inspection. **Revoke Metadata Writer** closes the write gate and checks the read-only capability response.