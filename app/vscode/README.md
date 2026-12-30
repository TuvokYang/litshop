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

Only committed event pages are pulled, at most 64 each, with one live cursor. A reset requires a fresh tree query. The client retains at most 64 recent receipts, and reports ambiguous outcomes without claiming success. A lost commit response is never resent automatically; **Re-review Uncertain Operation** on the same explicitly reviewed writable connection submits the retained original operation ID and projection for reconciliation, not an automatic commit. The current extension retains the unresolved operation in memory while its Extension Host remains running; preserve the shown UUID for diagnosis. Daemon receipts survive restart independently of this client. **Revoke Metadata Writer** closes the write gate and checks the read-only capability response.

A real cross-language writer fixture uses a newly initialized temporary library (never your real data) and the actual Rust daemon:

```sh
# Create a new temporary library using the native litshop CLI, then:
cd app/vscode
npm test
LITSHOP_TEST_WRITE_DAEMON=/absolute/temporary/litshopd \
LITSHOP_TEST_WRITE_LIBRARY=/absolute/temporary/EMPTY-fixture-library \
  node --test --test-name-pattern='actual Rust daemon typed metadata writer' dist/rpc.test.js
```

The fixture checks committed creation and edit, fresh revision and digest, same-operation receipt without a second write, canceled review, committed-event poll and revocation. Synthetic framed peer tests separately reject mismatched writer capabilities, tampered review, lost commit reply and event sequence gap.

## Host bridge and limitations

`host.ts` snapshots current workspace folders into URI/scheme/location records (local, remote, virtual), but this is host-local metadata only; it grants no workspace capability and is not sent to the daemon. Remote/virtual workspaces and untrusted workspaces are not connected. Reverse Host RPC is an independent direction of the same binary duplex. The one supported query is preview **capability**, not execution: it returns unsupported for PDF because the public VS Code API cannot prove a particular contributed custom PDF editor has been registered and is available for that scoped document. A native text editor is considered available only with the registered `vscode.open` command and actual native text editor API. No document-opening capability is advertised or executed; all other current reverse requests return unsupported.

Version 1 includes an opt-in reviewed single-item metadata writer and pull-based committed receipts. Unsolicited event subscription, openDocument/showDiff/pickFile, workspace binding/watch, Agent runtime and remote/shared daemon registration are not implemented; the extension does not advertise them. The current GPUI migration is separate. This code is type-checked and bundled; native desktop extension-window acceptance, actual PDF editor integration and Windows/macOS host verification remain required.
