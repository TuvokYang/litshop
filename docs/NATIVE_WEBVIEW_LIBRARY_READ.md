# In-process native WebView library read access

The exact independent library checkpoint
`9b21d872c0d4f1bd434624a753cca2fa46cad05d` (tree
`dd14f3ada461bae19744cb275657b035e5f67c2c`, parent Alpha.85 dev
`7bd5d4801b89c3f54d767fb881784b3ad2b7ccb6`) reuses the original
`ReadScope` domain dispatcher in-process. No Node, HTTP or CLI subprocess,
arbitrary path selection, raw manifest or writer/provider permission is
added. The native host constructs one immutable reviewed root scope and
keeps its serial adapter instance on the background owner.

Library routes are exactly `library`, `library/results`,
`library/results/page` and `library/select`; the same original read-only
JSON DTO is returned. The index/selection must retain exact issued ID,
title and decimal revision; result paging consumes a one-use browser alias
for the actual host-retained sealed candidate cursor. Changing scope even
at the same physical path, a stale stored result, cancelled admission and
metadata-writer scope cannot acquire this reader. The adapter does not
publish authoring metadata, raw attachments, file paths, note bodies,
transcripts or execution controls. Root-checked library and research reads
share one closed internal typed operation allowlist, never generic browser
RPC `Method`. External transport/visibility admission belongs to the
actual window owner; the native read port is not OS confinement.

## Actual Linux tests

Root's coordinated locked/offline build of the exact library checkpoint
completed in 2m57s; the five real Core fixtures passed **5/5**, exit 0,
1.82s (no failures or skips among those selected):

```sh
cargo test --locked --offline -j1 -p litshop-rpc --lib \
  native_webview_library::tests:: -- --nocapture
```

- Actual indexed library and attachment/note counts, exact visible author
  metadata, selected revision, unknown/forged route/body refusal, stale
  revision after a concurrent authorized writer update, explicit clear,
  same-root new scope rejection, no private source content.
- Revoked current guard and actual separate metadata-writer scope denied.
- Sparse real type-labelled but unsealed result candidates, the actual
  one-use host cursor and refusal to treat a label as a result.
- Real staged/published sealed library result verified by the full existing
  domain seal, bounded scalar projection, unchanged original manifest.
- Actual same-path storage-root physical replacement refused by the existing
  RootBinding; no silent alternate root or fallback.

A subsequent normal combined initial research + library source test
(`0cb5df342c1459d59ffeb7892a9f300fac919333`) built in 37.26s, passed
6 selected tests (both adapters), one explicitly ignored external fixture.
That is not the final research route review.

The independent test source and receipts are not a physical native WebView
window, Windows/macOS test, final unified route dispatcher acceptance or
production mutation/ACP launch capability. Full original WebView UI
embedding and supported host authority are separate, actual integration
gates. No dev/main or browser presentation changes were made by this branch.

## Unified serial read-owner adapter

A separate integration feature normally merges the library checkpoint and
reviewed native research read adapter. `NativeWebviewReadDispatcher` owns
one ordinary exact `ReadScope` by move, the issued library selection and
the retained research view. The native owner may construct it on its
single background worker (the dispatcher does not launch any thread,
process, service or UI itself). A reviewed, existing research base and
optional reviewed progress archive base are supplied only during trusted
local `ReadScope` construction, never read from a UI request.

`dispatch(current, NativeWebviewMethod::{Get,Post}, route, raw_body)`
accepts only exact canonical route names, not arbitrary URL/path or RPC
method. GET requires no body. POST takes original raw bytes up to 2 KiB
and validates a flat object of exact JSON strings or canonical JS-safe
decimal unsigned integers, strict UTF-8, no duplicates after key
unescaping, no nesting/trailing values. Do not parse then reserialize an
untrusted request first. The per-view adapters validate exact field names
and revisions. The combined response is limited to 1 MiB and returns only
the existing canonical presentation DTO. Stable error categories do not
forward internal domain errors or paths.

Capabilities combine the actual ordinary read scope with the actual
implemented native projections. No unsupported chat, writable metadata,
live Agent or asset-version route is advertised. Clear takes the original
`{view:"library"|"research"}` selection and clears only that view. No
stored literature or research task is deleted. All other route aliases and
operations fail closed. A stale job rejected before admission leaves
existing state unchanged; actual observed revocation during an admitted
job is latched, drops the entire owned read scope and all cursors, and
returns a retired result. A later host must construct a separately
reviewed current scope and repeat list/selection; no stale view or implicit
root rebind. The native host still checks its actual visibility fence
before releasing any response.

New test source: duplicate/escaped-duplicate keys, invalid UTF-8/method/
route/scalar denial; actual same-source library and research dispatch,
genuine project/events, exact empty signal projection and per-view clear
with unchanged original writer/scheduler; pre-admission denial and
mid-admission revocation with new exact scope required. The new unified
module itself has not yet been compiled or executed, and does not establish
physical native window rendering or any production mutation authority.

## Dedicated standalone conversation read catalog (follow-up)

After the initial unified checkpoint, the separately reviewed native chat
read adapter is normally merged alongside the latest research read source.
A trusted application startup may now explicitly call
`ReadScope::with_reviewed_native_webview_chat_root(existing_config_root)`
on its ordinary reviewed local scope. The existing catalog directory is
physically bound and must be disjoint from literature/research storage.
It binds the existing `independent_chat_owner::Owner` solely as a
non-writable in-process reader, with **no creation workspace base** and
no generic owner/runtime negotiation. Before and after every allowed
native dispatch the actual reviewed catalog directory and optional
SQLite objects are revalidated. A generic independent-chat owner scope
(even read-only) remains ineligible; the dedicated scope cannot be passed
to the generic stdio server. Explicitly configured empty catalog storage
is an honest empty list and does not initialize a database. An absent
startup binding omits `independentChatRead`.

The same native serial dispatcher now additionally supports only
`GET chats`, `POST chats/page` and `POST chats/read`. Its capability
requires the actual dedicated readonly catalog and matching real adapter
projection. It retains exact issued row/revision and continuation cursor
in the same owner scope; clear of the research mode also clears the
standalone conversation selection/cursors, matching the original preview.
No `chats/create`, send, live runtime, draft/history mutation, raw
workspace path or owner session is exposed. A revoked admitted job drops
all three adapters and their owned scope as before. Actual previously
stored messages remain readable only within the explicitly reviewed
catalog; the application-owned source remains unchanged.

Source tests add real configured empty catalog absence/no-create checks,
actual SQLite archived message selection with per-view clear, generic
owner exclusion, dedicated stdio denial and physical catalog-root
replacement rejection. The merged chat module's real 33-record
pagination/UTF-8 continuation and stale revision fixture remains
separately exercised by its exact tests. The follow-up is source-only
until coordinated actual build; no newly run physical GUI or commercial
provider is claimed.

### Actual unified library/research and retained signal acceptance

The earlier, pre-chat-integration checkpoint was normally merged and
tested in the supervising root's exact
`106043f37a07f36f5c541f206b0a830d1332cb5e` /
`f6b9eb9c4241bda4247afb7232826a20ef03e22a` tree, containing unified
dispatcher `5147dd61751baa2fb89520a9d4b3227a29e73c06` and research
`3fa4d13035a291b80f5b6dbbe8655dcb31db4169` source. Locked native RPC
test graph compiled in 2m23s. Original native WebView read tests:
**10/10 passed** in 3.60s, three separately ignored fixture tests not
counted. Breakdown: 5 actual library, 2 actual research, 3 unified
dispatcher. Strict flat raw ingress, same-scope actual cross-view
selection/clear, stale-before-admission and latched admitted revocation
all passed.

The same test binary then ran two exact ignored fixtures separately:
`actual_native_webview_research_retained_five_child_dag_and_archives`
**1/1** (0.38s) against the genuine previously reaped five-role DAG,
and
`actual_native_webview_research_retained_graph_signal_and_both_handoffs`
**1/1** (0.18s) against the genuine Native graph-signal fixture. Both
read-side handoff directions, actual graph source/recipient projection
and archived turn selection were verified; original fixture hashes
remained unchanged by inspection. The unused earlier single-Coordinator
fixture case remains ignored and is not counted. These twelve passes
belong to the exact pre-chat source, not the later dedicated chat
startup integration. The latter requires its own coordinated build and
tests (including same native dispatcher/catalog owner scope). No
production window, OS sandbox, writable chat/Agent or commercial model
capability follows from these results.

### Actual dedicated conversation configuration and combined reads

The supervising root normally merged the final chat integration, exact
source `1ae749cb3eabd2a3e4b6a41415493e172798b7f8` / tree
`70be39be9606ae46d562e71b5662de1db22089ce`, as local integration
`641e71b5`. Locked RPC compile completed in 34.08s. The complete
`native_webview_` selected suite reported **14/14 passed**, 3 ignored,
in 4.12s (5 unified dispatcher, 2 actual SQLite chat, 5 library, 2
research). The same binary ran the retained actual DAG and archived
signal/handoff tests separately: **1/1** (0.41s) and **1/1** (1.54s).
Original fixture hashes remained unchanged. Total **16/16 actual** for
this exact pre-witness source, not physical GUI acceptance.

### Same-owner read rebind after admitted job revocation

A native serial worker may capture `dispatcher.root_witness(current)`
while the exact ordinary read scope is reviewed and current. The opaque
`NativeWebviewRootWitness` retains only the original library/study/archive/
chat RootBinding identities and matching read-only directory lifetime
pins (no live reader, session token, selections, credentials or writer).
The pins keep the original directory identity alive across dispatcher
retirement. Optional roots that were not originally bound remain absent,
even if a previously absent archive directory later appears.

After transient owner visibility revocation, the same native owner may
call `witness.reopen(current, locale)`. This verifies the original bindings
before reconstructing the real ordinary reader, compares every actual new
root binding against the original identities and revalidates physical
identity and the actual owner callback before returning a wholly new
dispatcher. Fresh scope epoch, progress/chat sessions and all browser-issued
rows/cursors are new; the caller must repeat list/selection. There is no
same-path fallback or automatic default lookup. A genuine new library or
configuration owner event must discard the witness and explicitly construct
a newly reviewed ReadScope. This is not a hostile concurrent-filesystem
sandbox; the native host is additionally responsible for an exact current
Workbench owner/root epoch and final response visibility fence.

New source regression cases: actual admitted cancellation followed by
a same-owner fresh read with no stale row; pre/post owner guard failure;
missing optional archive stays absent; each of four independently reviewed
root directories replaced at the same path denied, with explicit fresh
review of the new valid roots still possible; late physical replacement
at the post-open gate denied; generic owner/writer scope cannot produce a
witness. These new cases are source-only pending the coordinated locked
RPC test, separate from the verified 16/16 prior source. Select:

```sh
cargo test --locked --offline -p litshop-rpc --lib native_webview_dispatch_retained -- --nocapture
```

Actual retained-root witness acceptance: the supervising root normally
merged feature source `9f88a428cf1d4d97248193212438c75e2660ee0e` into
integration `e9b233d4a7f75fa489422bf16a4208f7cd112b9c` / tree
`95a4095eb6cb8c827aa628af9617b8bb137613c1`. All five affected Rust
source files match the feature source exactly. Locked RPC test compile
completed in 2m59s. The three exact
`native_webview_dispatch_retained` tests ran **3/3 passed** (0.48s,
35 filtered): same-owner fresh scope after actual admitted revocation,
replacement of each of the four reviewed root directories denied, and
late physical replacement/other owner modes denied. No failures or ignored
cases in this selector. This is real Linux local Core/storage and read
scope acceptance, independent of the earlier 16/16 passed on the
pre-witness integration. Native Workbench physical view recovery and
Windows actual runtime/GUI are separate forthcoming checks; no claim of
physical native visual acceptance follows from this test.

### Native host-only selected conversation/actor receipt

The serial read worker may explicitly call `enable_task_selection_receipts`
for its ordinary reviewed native scope. After the matching successful
actor-bound read and final lifetime/response checks, it may transfer exactly
one `take_task_selection(current)` receipt to the physical native owner.
The project actor comes from the actual retained progress view, held typed
selected task or actual Coordinator row; the catalog actor comes from the
successful typed SQLite history page. A project index, card detail, or
board with no actual Coordinator cannot issue an actor receipt. The exact
selected project directory binding is retained by ProgressViews from actual
open; the receipt holds a read-only identity pin to it and to the reviewed
root directory bindings. The independent catalog DB handle is captured
before the opt-in history read and verified after it and again at physical
admission. No new catalog, scheduler writer, runtime, prompt or mutation is
created by this lane.

`public_selection()` contains just the existing strict task/Coordinator/
independent coordinate DTO, with exact revision values and no local path.
`target()` is a host-private typed value (actual canonical project root or
catalog DB path). It is not itself authority; callers must match exact
physical delivered response/read serial, current Workbench root/epoch and
consume `claim(library_root,current)` move-only. The resulting admitted
route remains revocable, `verify_current` checks all retained physical roots
and exact project/catalog identity; the native owner independently checks
actual live selected actor and current revision/rights before navigation or
send. Dropping the receipt, any subsequent admitted non-capability read,
failed/cancelled observation or dispatcher retirement revokes the prior
receipt/admitted route. A successful exact same-actor history observation
may issue a new receipt, never revive the prior token. The physical native
owner must hold its explicit async-navigation admission only for the
bounded settle interval and avoid overlapping polling during it, then
refresh the actual selected actor. No browser action can self-authorize
from copied coordinates. No uninitialized Coordinator identity is invented.

New source regression tests use an actual pending scheduler/task and real
SQLite saved independent history (default opt-in off, actual coordinates,
move-only take, same-scope refresh, mode/retire/guard denial, same-path DB
replacement). The existing separately ignored real reaped five-child DAG
fixture now also exercises the unified receipt path for actual Coordinator
and task and rechecks original file hashes. Select
`native_webview_dispatch_task_receipt` and separately the existing exact
retained fixture command above. These tests are source-only pending the
coordinated locked check; no physical native send or production owner
permission is enabled by this read-side feature.

Actual selected-actor receipt acceptance: final feature source
`3456b84f57e1855450cb21cf9c27454d0dc0f565` normally merged at
`ae60893e471e7159231986a65442ff342dfa12aa` / tree
`69548a7efe921c80ccfe4e0837eb7c384e100e29`. All six affected Rust
files match that feature source. Locked RPC compilation took 37.66s;
`native_webview_dispatch_task_receipt` passed **2/2** in 0.19s on
real scheduler/project and SQLite records (default opt-in off, exact
receipt/revocation, no fake Coordinator, same-actor refresh, physical
catalog replacement denial). The same binary ran the separately ignored
`actual_native_webview_research_retained_five_child_dag_and_archives`
against the genuine previously reaped five-child fixture: **1/1** in
0.49s, including actual Coordinator and task receipt retirement plus
unchanged archive/journal hashes. This verifies the read-side lane,
not physical native navigation, live Agent send, or Windows runtime.

### Ordinary literature/project list continuation and exact actor refresh

The original native ordinary list exposed only the first `MAX_PAGE=64`
rows despite reporting that more rows existed. The same reviewed domain
read ports now issue one opaque, expiring native token for each actual
ordinary index continuation. Exact GET `library` and GET `research`
return existing `items` or `projects`, `hasMore`, and optional
`nextToken`. POST `library/page` or `research/page` accepts only the
exact flat `{ "token": "<issued UUID>" }` body, returns the corresponding
same DTO. `libraryPagination:true` and `researchPagination:true` are
true-only actual native capabilities (research only when its reviewed
progress scope is available). Browser-preview legacy routes remain
unchanged until actual host/renderer integration.

Each successful page replaces the previous issued row set (maximum 64)
and consumes its private native actual cursor before I/O. A research
index navigation also releases the former held progress view and event
cursor. No previous page item/project identity is selectable unless
reissued; any old reader/task receipt is revoked before the new read.
Wrong view/root/token, replay, clear, missing scope and 300-second expiry
fail closed. The initial GET restarts the index. This is bounded keyset
pagination over current persistent storage, not a frozen global snapshot:
concurrent real library edits can alter subsequent list membership; exact
item revision/project generation is still independently checked on select.
The ordinary cursor is distinct from the existing sealed-result and chat
continuation lanes. The eventual native UI must load the next page from
its existing list control and release/replace old selection, not append
old issued-but-now-unselectable rows or invent a cursor from an ID.

For the actual task selection lane, successful `research/handoffs` and
`research/handoff-detail` now also permit a fresh same-actor read receipt
only when the real typed selected participant is exactly the held task or
Coordinator. This allows existing explicit native selection to finish
reading real history/handoffs before handing the one final exact receipt
to the physical owner, without additional automatic navigation or making
up authority. A failed/mismatched participant read retires the old receipt
and issues none. Native TaskSelect still needs actual physical owner
admission and bounded async navigation settlement before resuming polling.

Source acceptance tests: `native_webview_dispatch_index` verifies actual
66 persisted literature and 66 actual research projects across 64+2 pages,
all exact ID/revision/generation sets, selection beyond the former cutoff,
previous-page selection denial, separate scopes/types, clear/replay and
expiry. The existing retained actual DAG and graph-signal fixture tests
now exercise Coordinator and both actual source/target participant refresh,
reject mismatches, and keep original archive hashes unchanged. These
follow-up tests require coordinated actual RPC execution; physical native
list display and task navigation are separately integrated/tested by the
host and canonical renderer owners. No production send or write route is
added.

Actual ordinary pagination and handoff refresh acceptance: exact feature
source `0a7ac247d281a4f6ef6574b17559f23eafc96d06` matched all three
changed Rust files in normal integrated root
`41a5d419a49be6a88a029b0a3e01e58bfa8f6a2e` / tree
`e12d3c8c1b00552b06e53dabee270c81b6ef0402`. Locked RPC compile took
39.28s, full RPC unit suite **42 passed, 0 failed, 3 ignored** in
19.78s, including both actual 66+66 ordinary index pagination and
one-use/expiry tests. Separately executed two previously ignored actual
retained controlled ACP fixtures with the same binary: five-role DAG
**1/1** (0.46s), real graph signal and both source/target handoffs
**1/1** (0.38s), including same-actor refresh, wrong-participant denial,
prior receipt retirement and unchanged archive/journal hashes. These
verify the native read-side continued lists and exact participant receipt
contract, not physical GUI pagination, navigation or live send.

### Exact native chat root precondition for the separate owner UI

`NativeWebviewRootWitness::verify_native_chat_root(actual_config,current)`
is a host-only positive physical precondition for the original explicit
native independent-conversation creation UI. It accepts only the exact
already reviewed dedicated native chat root, checks current owner guard
and actual physical directory identities before/after, and reuses the
ordinary chat owner's fixed catalog control-file integrity check. Missing
DB/sidecars are valid for a genuinely new owner's catalog; symlink/reparse,
hardlink, changed/other directory or absent reviewed scope fail closed.
No database is opened or initialized, no row/workspace or permission is
created, no command becomes callable through the native read dispatcher.
The separate original native Workbench owner must still admit the exact
physical user action and perform its existing creation/review path.

New source tests `native_webview_dispatch_chat_root_witness` exercise
real reviewed and absent/unrelated roots, owner guard denial, no catalog
initialization, existing actual separately created catalog unchanged,
all four fixed DB/sidecar aliases, hardlink and same-path root replacement
refused. Pending coordinated actual locked RPC tests; no read-side
creation authorization is added.

Actual chat root witness acceptance: exact feature source
`a90be503ffe30f9c8bcd085d5779e46ddf67002e` normally merged in the root
as `c2a3834cf073f6bf1acaffdc7436ea1c30b083a0` / tree
`2ccf1440629deb7cd677b038096ecc16b832de4a`. All three affected Rust
files match exactly. Locked RPC compilation 38.66s; full RPC unit suite
**48 passed, 0 failed, 3 ignored** (13.16s), including both new actual
chat-root witness tests (exact and absent config/no initialization;
fixed controls alias/hardlink and replaced-root denial). These establish
the positive read-side physical precondition, not actual native creation,
workspace/Agent launch or Windows GUI acceptance.
