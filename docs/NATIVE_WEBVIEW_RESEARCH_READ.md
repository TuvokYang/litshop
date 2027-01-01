# Native WebView research read lane

The original WebView's unchanged browser host contract is fulfilled by a desktop-owned `NativeWebviewResearch` dispatcher, not a second project database or an HTTP service. The reviewed `ReadScope` owns the exact local library, research base and optional archive base. The dispatcher holds the index of issued project rows, one current retained progress view, the selected task/attempt, exact Coordinator revision, handoff detail scope and structural event watermark. Every operation rechecks the native owner epoch/current predicate and uses the existing bounded, typed application-read methods. No mutation, model/provider call, queue, arbitrary path input or hidden execution authority is introduced.

Supported read route names are the existing browser-preview contract: `research`, `research/select`, `research/task`, `research/task-details`, `research/coordinator`, `research/coordinator-history`, `research/task-history`, `research/evidence`, `research/events`, `research/handoffs`, `research/handoff-detail`. Capability flags are conditional on the actual ReadScope and adapter support. No absent Coordinator or historical attempt is manufactured; session/view IDs, raw transcript epochs, execution/proposal authority and private artifact hashes are not serialized as display fields. Read-only existing presentation role-assignment metadata retains its opaque identifiers, never an authorization grant.

History is bounded to 128 complete visible turns and 128 KiB of text; unfinished chunks are not presented as complete replies. Handoff detail requires the exact previously issued full typed row and participant, and the active project's scope is checked again. Physical endpoint navigation needs bounded exact archived epoch/attempt evidence. Board signal rows are actual graph-route journal receipts, not reconstructed from role labels. Event cursor advancement happens only after the whole bounded suffix succeeds. The UI protocol cannot supply raw protobuf view tokens or direct filesystem paths.

## Acceptance

At integration `0cb5df34` (initial research dispatcher and library wrapper), the root actual locked RPC test build completed in 37.26 seconds and reported 6 passed, 1 ignored (five library, one research), in 2.94 seconds.

At integration `b4aab6d37b7184f6ceb1ddcf7000105cebb31f87` including research source `b5f0e88049346274aac389d9976613ab28dea2ba`, the root actual locked RPC test build completed in 28.51 seconds; 7 passed, 1 ignored (five library, two research including multi-page evidence and stale generation), in 2.89 seconds. These are real local domain/SQLite reads and exact wrapper tests, not a live provider claim or native visual acceptance.

Run the normal combined tests after registering the new module and merging the typed native wrapper:

```sh
cargo test --locked --offline -p litshop-rpc --lib native_webview_research::tests::
```

The retained actual ACP proofs are separate, explicitly invoked only with the original synthetic completed/reaped fixture roots. They must not synthesize, rename or rewrite fixtures.

```sh
LITSHOP_APPROVED_DAG_FIXTURE_ROOT=/absolute/actual/litshop-task-runtime-fixture-approved \
  cargo test --locked --offline -p litshop-rpc --lib actual_native_webview_research_retained_five_child_dag_and_archives -- --ignored
LITSHOP_NATIVE_GRAPH_SIGNAL_FIXTURE_ROOT=/absolute/actual/litshop-graph-signal-fixture-native \
  cargo test --locked --offline -p litshop-rpc --lib actual_native_webview_research_retained_graph_signal_and_both_handoffs -- --ignored
```

At root combined `106043f` the locked native read suite actually passed 10 tests (3 ignored by default). Both new explicitly retained fixtures were then run independently and passed: genuine five-child DAG/visible history 1/1 (0.38 s) and Native graph signal/both handoffs 1/1 (0.18 s). Their original scheduler/archive byte witnesses matched before and after; no fixture was rewritten.

These fixture selectors additionally check the actual five-child task identity/title/dependencies/history and the genuine Native graph event ID, source/recipient attempts, route, both participant projections and archived endpoint evidence. They hash the synthetic scheduler and existing archive members before/after to reject writeback. Physical native WebView visual/transport acceptance remains a separate gate.
