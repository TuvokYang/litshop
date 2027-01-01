# Native settings Rules authoring host (independent feature)

The existing native Agent Settings/Rules view remains read-only until the
native host explicitly connects the separate reviewed authoring client and
uses its trusted confirmation callback. This source introduces no WebView
message, HTTP endpoint, command, general settings permission card, role edit,
provider launch, or active prompt refresh. Research and Task rules must
eventually use their *existing held* NativeResearchOwner transport/session,
not a second scheduler writer. The current TS host is Global only.

- First canonicalize the owner-chosen daemon/library/config root with
  `canonicalGlobalRulesLaunch`; the native host must display/review that
  exact startup and obtain explicit consent before `connect`.
- `read()` returns one immutable, scope-free saved layer and real revision.
  Submit the retained object with `edit(saved,next,signal)`. The host does
  not expose/delegate raw owner IDs or challenge tokens to the WebView; the
  native callback shows ordered old/new complete rule text, whether the
  exact layer is cleared, and future launches only. Neither old selection
  nor a role review nor a tool action grants approval.
- Client opens the one-use exact saved edit view, validates original and
  formal reverse digest, and accepts only the actual trusted native modal's
  decision. The callback's AbortSignal is invalidated on cancellation or
  loss of the pending review. A late positive callback cannot send a new
  reverse response. There is at most one exact cancel request per operation.
- Original commit and optional cancel response are independent. Cancellation
  is not rollback once commit has crossed the real domain gate.
  `commit_unconfirmed` and `committed_binding_unconfirmed` must be
  presented as requiring inspection, not retried. If the original durable
  receipt arrived but its cancel acknowledgement was lost, preserve the
  actual observed revision and separately show cancel as unconfirmed.
  Reread only on a separately chosen native action/reconnection, never on an
  automatic write retry. Panel disposal ends input and drains output, not
  immediate force-kill. The process may be unavailable until actual exit.
- The daemon's original TTL is the one-use redemption window, not an
  automatically extended transaction deadline. The TS client deadline is a
  local transport bound only. Unknown/expired/lost review cannot approve.
  This is not a claim that arbitrary unknown secrets are recognized or that
  previously launched prompts change.

## Required generation and acceptance (not executed by source author)

Generate from the exact feature branch protobuf with the checked-in pinned
generator; do not hand-write generated descriptors. This checkout requires
the locked workspace Rust metadata/dependency cache (including platform
`protoc-bin-vendored-*` **3.2.0**) and locked npm dependencies
(`@bufbuild/protoc-gen-es` **2.2.5**). Run in a writable isolated normal clone:

```sh
cd crates/litshop-rpc/proto
npm ci --ignore-scripts
npm run generate
cd ../../..
git diff -- crates/litshop-rpc/proto/generated/ts/litshop/application/v1/application_pb.ts
cd app/vscode
npm run typecheck
```

Carry the actual generated source as a normal feature-only checkpoint before
integration; verify exact schema includes tags168/169/170. Until generation
is complete the host sources intentionally reference missing generated types.
No claim of typechecked or working authoring UI is made.

Run the actual isolated Rust daemon acceptance tests in
`crates/litshop-rpc/tests/native_owner_rules_write.rs` first. Use the real
built daemon and a disposable synthetic, initialized Litshop library only:

```sh
cd app/vscode
LITSHOP_TEST_OWNER_RULES_DAEMON=/absolute/path/to/new/litshopd \
LITSHOP_TEST_OWNER_RULES_LIBRARY=/absolute/path/to/synthetic/library \
npm test
```

For focused acceptance use the existing locked esbuild compiler (from
`app/vscode`):

```sh
NODE_PATH="$PWD/node_modules" node_modules/.bin/esbuild test/native_owner_rules_authoring.test.ts \
  --bundle --platform=node --target=node20 --format=cjs \
  --external:vscode --outfile=dist/native_owner_rules_authoring.test.js
LITSHOP_TEST_OWNER_RULES_DAEMON=/absolute/path/to/new/litshopd \
LITSHOP_TEST_OWNER_RULES_LIBRARY=/absolute/path/to/synthetic/library \
node --test dist/native_owner_rules_authoring.test.js
```

The TS tests exercise ordinary decoder denial, actual reviewed old/new text,
explicit denial with no DB, exact cancellation after reverse with a late
positive callback, actual commit, stale two-client row CAS, clear/no-op,
database reopen, and real EOF during the native modal. The previous Rust
tests additionally cover exact scope/research actor and malformed framing.
No ordinary browser or production UI activation is warranted without these
actual receipts and a separate native Rules-tab UI acceptance.
