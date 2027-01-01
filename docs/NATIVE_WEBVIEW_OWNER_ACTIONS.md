# Native WebView owner actions — evidence and boundaries

This independent host-side feature is not a public browser action route. It reuses the existing embedded GPUI AgentWindow navigation and owner handlers, rather than creating a separate scheduler or session manager.

## Actual local acceptance

The normally merged GUI candidate `2753e76d65e8abe0f3ed7ec3b82ffcc08a9e80ce` (tree `26fb1d2d93a797b9265be5ace24ab8ece429d03f`) includes the exact source through `8b45214df5f8823711b95c3a34bb65614d590bc0`. The root's locked GUI test build and local test execution passed **5/5**:

| Selector | Result |
| --- | --- |
| `webview_actions::tests` | 3/3 |
| `native_webview_selection_rechecks_actual_project_task_and_retired_route` | 1/1 (0.20 s) |
| `lightweight_sidebar_load_requires_exact_record_and_presence` | 1/1 (0.10 s) |

The first selection fixture execution failed because it passed a nonexistent scheduler directory to `StudyStore::create`; `8b45214` corrects only that fixture to use the same create-new directory boundary as native initialization. The prior production checks were not relaxed. The subsequent actual fixture passed.

This proves the tested wire admission constraints, one-use revision and retired navigation ticket, actual temporary project/SQLite scheduler task revision and identity rechecks, and actual lightweight independent catalog exact-header/held-presence loading. It does not establish that a physical WebView owner has permitted, rendered, or executed these actions.

## Remaining production integration

The physical owner must retain and validate the native top-level owner cookie, actual window, held physical read scope, exact selected project/catalog row and continuously current route. The host-only selection receives no renderer-supplied path, raw profile or actor credential. Navigation succeeds only as a request and can be retired before asynchronous installation; the gate must observe the exact actual native selection before issuing a one-use action. Existing review modals and owner handlers remain authoritative. The native read worker cannot mutate, launch or dispatch an agent. Scheduled running-task local inbox remains distinct from provider Send; it cannot be advertised as resumable Pause or ACP delivery.

Full physical Windows product/workbench acceptance remains unverified (the combined platform check is blocked on missing MSVC `lib.exe`). No release to dev or production enablement is implied by these passing local tests.

## Canonical private desktop conversation port

The confirmed canonical composer branch `0450189503bcd7d721df82d26c1a17d7868f015b`
was normally merged (two parents) into the independent owner feature at
`80073b06b3efe0ad46fe18a0d80065f9616250af`. The shared ResearchView uses its
single original composer for child/manual tasks and Coordinator, and the
existing IndependentChatView shell uses the same closed native task port when
explicitly injected. Normal browser preview and existing VS Code/native owner
routes have no such port and are unchanged. There is no new generic HTTP
mutation, native IPC listener, or live agent creation/launch.

`attachNativeTaskPort` is a private host injection seam; `selectNativeTask`
is called only from an explicit owner selection after actual retained read
selection, and `applyNativeTaskSnapshot` / `clearNativeTaskSnapshot` accept
the corresponding real host projection or withdraw it. The native host must
retain its independently verified physical read receipt; public selection
coordinates alone are not authority. The payload is the existing closed
`nativeOwner.intent` with positive safe action revision and actual
send/stop/close, text only for send. No profile, grant, raw path, provider
address, model or actor epoch is accepted. Launch/start, tool permission
choices, scheduled-task cancellation/inbox and `/newtask` are not exposed by
this lane. The port consumes the actual action revision before calling the
transport and clears only the unchanged admitted draft on an exact real
`prompt_admitted` receipt. An unknown/absent receipt is explicitly uncertain,
retains the draft and cannot replay the same revision. Read-only history
remains the only conversation content until a separately implemented actual
live owner transcript/telemetry projection; no speculative streaming, agent
model, outcome, quota or token numbers are synthesized.

Actual lightweight local verification used the existing pinned TypeScript
compiler with an in-memory host, no emit (0 diagnostics), and existing pinned
esbuild with in-memory exact source bundling (`write:false`) followed by real
Node tests: **4/4** new strict port/receipt/stale/draft/presentation tests,
including the actual canonical ResearchView child and Coordinator shells and
IndependentChatView, plus **4/4** pre-existing canonical composer regression
tests. The DOM fixtures are inert, not an actual browser or real provider.
Full packaged native resource closure must include `native-task-port.js`
because it is a static dependency even when the port is absent. Physical
WebView task job/read receipt admission, true native owner review takeover,
real streaming data, full packaged build and Windows physical acceptance
remain separate gates. These tests are not evidence of an actual commercial
provider prompt or real physical native transport.

### Packaged browser task transport

The actual private native top document now attaches the existing same
canonical ResearchView and IndependentChatView to a closed WebView task
transport before the initial native read. No other host or ordinary
browser-preview URL constructs it. User row activation captures one
nonserialized trusted gesture and logical actor; the final native
selected/history read must independently provide the current exact v4
offer UUID in the response header and a matching `workbench.task.offered`
event. Same-coordinate stale events, missing headers, retired documents
and unsolicited offers alone cannot arm navigation. This permit expires in
at most ten seconds, is consumed before the one select message, and is
never retried. Physical owner admission still independently verifies the
held receipt; this renderer is not authority.

Every noncapability actual native read withdraws local action projection
before fetch. While a select or live intent is unresolved, that same
existing read host fences further noncapability reads (including periodic
polls). Action status refresh is read-only; passive same-actor projection
never selects or sends. A physical clear cancels the local epoch, whereas a
withdraw only clears action rights. Exact typed replies and consumed action
revisions retain uncertain drafts, never synthesize a launch or result.

Controlled Node tests bundled against this exact renderer/read-host source
with pinned esbuild in memory: **4/4 passed**, covering actual typed message
correlation, stale header/offer and clear, passive snapshot/no auto
navigation, no replay on timeout, actual BrowserReadHost successful native
header and pending read fence, and rejection of a task binding on the
ordinary preview. This is not a physical WebView or provider acceptance.
The complete integrated TypeScript build and native Windows host gate are
still required. All original canonical DOM/CSS, native review and actual
owner receipt requirements remain unchanged; `native-task-transport.js`
is an explicit static preview asset.

Integrated acceptance of the exact parent source plus physical host
`20461ba` (local normal merge `6ae9d42b`, tree prefix `9339cf49`):
shared WebView full Node suite **172 passed, 0 failed, 1 skipped (173
total)**, including the four transport tests above. The locked
browser-preview build and exact static closure, cold missing-module
negative, and actual persisted daemon library/research read through the
retained approved-board fixture passed **3/3**. The initial DAG fixture's
library was empty; the subsequent actual test used the appropriate
existing populated fixture without changing the assertion. Logs:
`native-host-actual-task-transport-webview.log` and
`native-host-actual-task-transport-preview-real-board.log`.
These are integrated Linux/shared transport and real backend read checks,
not Windows physical WebView, ACP writer, or commercial-provider proof.

### Native issued-page navigation

Native library/research index pages use the actual true-only pagination
capabilities and opaque per-kind tokens from retained RPC/physical read
routes. The ordinary HTTP preview has no such capability and its original
truncated-list behavior is unchanged. The existing library list load-more
and research list-end next-page control replace their bounded issued rows
instead of appending stale selectable rows. A page token is consumed once
before fetch, is not persisted, cannot cross library/research scopes, and
a stale/failed request is not retried. The existing navigation opens the
first page again. Leaving an index page withdraws old data and action
projection; it does not stop the actual agent.

Native board polling rereads the current issued project's actual head via
the existing select-project read, not a new root-index GET on each poll.
On real physical retirement/ready, the previous in-memory page ordinal
may be reissued from a fresh root using only fresh opaque sequential
tokens (at most 128 automatic steps). Reselect only the same exact
previous row identity, revision/generation and title/name where present;
if the catalog has changed, no substitute is inferred. The user's
explicit page navigation is not subject to that automatic recovery bound.
Read-only actor refresh still has no trusted native navigation permit.
Independent history and sealed-result routes keep their separate scopes.

Actual controlled Node tests against exact edited BrowserReadHost source,
pinned esbuild in memory, **4/4 passed**: capability gating and original
browser behavior, cross-kind/one-use exact token, stale/malformed/superseded
responses and fresh bounded ordinal restoration. Exact edited browser and
host sources checked read-only by pinned TypeScript no-emit against the
actual integrated checkout `052923b6`: **0 diagnostics**. Physical
pagination, combined settings/task source and full canonical UI acceptance
are still separate integration gates. No real user library altered.

Integrated pagination/settings union local `b3ecfb47` (tree prefix
`f4e89d50`) ran the complete shared WebView suite: **179 passed,
0 failed, 1 skipped (180 total)** in 7.68 s, including the four new
pagination tests. Log `native-host-pagination-settings-union-webview.log`.
This is not a physical Windows application acceptance.

### Native connection review, not launch

The canonical ResearchView's existing Agent menu now offers its existing
“连接 Agent” action only on an actual Coordinator/manual
`canConnect:true` snapshot, mutually exclusive with send, stop and close.
The private typed action is `connect` with exact current positive native
action revision and no text or provider/profile information. The host
opens the existing owner review, not a provider session. The independent
and scheduled task projections cannot advertise this right. No new
composer, prompt, permission selector, launch, approve, cancellation or
automatic reconnect is introduced.

Only the exact `review_opened` or `unknown` receipt is valid for the
review request, and opening a review is never reported as an admitted
prompt or running actor. A physical conceal may forfeit the reply. The
renderer consumes the exact action revision, retains any draft, and
does not poll on a connect receipt/timeout or infer a new actor. A genuine
native clear/ready after return can reissue the read-only exact actor
projection; no automatic selection, retry or provider start follows.

Exact source in-memory pinned esbuild/Node acceptance: **5/5** controller
and original canonical ResearchView/IndependentChatView shell tests
(including the existing Agent menu on both manual and Coordinator with
no second composer), **6/6** physical-message-shaped transport tests
(including trusted text-free connect, wrong outcome, no optimistic poll,
and conceal/late reply). Exact changed sources checked with pinned
TypeScript no-emit against actual integrated dependencies: **0
diagnostics**. These are controlled renderer tests; native real modal
and physical Windows acceptance still require the integrated owner host.

Integrated exact Connect plus physical clear/suspend source (`93373ff` +
`f49359b0`), local normal merge
`f3b9c12dd5a6171ac8575d31952791e8b076aff3`, tree
`6ce7fc3ac57850d9f4fa5824513c64e7eb0b45fb`, full shared
`npm test`: **182 passed, 0 failed, 1 skipped (183 total)** in 10.04 s,
including all updated targeted 5 controller/shell and 6 transport cases.
Log `native-host-connect-clear-webview.log`. This verifies the integrated
WebView source/controlled contracts; native physical Windows GUI and
actual owner launch review remain separately gated.

### Independent controlled fixture static closure repair

The actual controlled HTTP→ACP fixture regression reached its real daemon
but failed the static dependency walk on `research-evidence-dialog.js`.
The pinned TypeScript AST over the actual compiled ESM starting at
`independent-agent-preview.js` found **29** reachable local modules, no
dynamic imports, and exactly six missing fixed names:
`research-evidence-dialog.js`, `research-evidence-presentation.js`,
`research-graph-records.js`, `native-research-contract.js`,
`native-task-port.js`, and `agent-settings-contract.js`.
All were already real shared static dependencies, not new executable
authority. Only those exact names are added to the independent controlled
fixture's fixed ACL; no path glob, generic writer route, capability,
authentication, or filesystem scope changes. Its actual HTTP closure
test now explicitly checks the six reachable modules and confirms the
unrelated browser/private native task, settings and reader transports
remain unavailable (404). Actual daemon lifecycle re-run remains the
separate integration gate; this fixture is not production native or
commercial provider operation. Prior failure log:
`native-host-independent-actual-fixture-regression.log`.

The independent sibling check also identified **19** exact static ESM
modules reachable from `synthetic-agent-preview.js`, with exactly seven
missing names: research evidence dialog/presentation/graph records,
handoff presentation/card, native research contract and native task port.
The separate synthetic controlled ACP fixture's fixed asset ACL now lists
only those actual dependencies in addition to its originals. Its existing
genuine HTTP test walks the actual closure and refuses unrelated private
native/ordinary/independent transports. The previously observed separate
synthetic daemon exact scope error remains a distinct failure to be
diagnosed; no scope proof, authorization, or lifecycle rule was weakened.

Actual independent controlled fixture re-run after the exact closure
repair (local root normal merge `0551130`): **2/2 passed**, genuine
HTTP→compiled controlled local ACP→SQLite create, send/stream, stop,
close and reopen normalized history (23.42 s). Log
`native-host-independent-fixture-closure-real.log`. This is the isolated
fixture only, not production native or commercial provider proof.

### Canonical independent conversation creation

The existing conversation list's plus is rendered in the packaged native
shell only when the physical owner's actual closed menu capability
includes `new-independent-chat`. It is not a new top menu entry,
HTTP write, fake task, model/profile selection, or generic command.
The same native menu dispatcher consumes one fresh exact presentation
and shared monotonic request serial on the actual trusted sidebar
activation. The old task projection and periodic poll withdraw before
the native action. Ordinary browser-preview capability and behavior
remain unchanged.

A native handler-return only acknowledges invocation, never creation.
Only the actual private host's fixed durable
`workbench.independent.created` event requests a new actual independent
catalog read. It supplies no row or ID. The renderer observes the returned
catalog, does not insert or auto-select a guessed row, and does not
connect or launch a provider. The prior selected content is retired only
if the initiating view remained current; a user's subsequent view
remains the selected read-only view. The physical owner independently
fences task routes while original native catalog/workspace filing is
pending. The actual native chooser for a disconnected independent actor
is not exposed by this change.

Pinned in-memory Node menu/transport source suite **9/9 passed**, with
exact sidebar-only capability, shared request sequence, no synthetic top
entry, one-use presentation, handler-return not settlement and malformed
event denial. Exact edited browser/menu sources checked with real
integrated dependencies using pinned TypeScript no-emit: **0 diagnostics**.
The dedicated controlled Chromium script
`ui/webview/test/native-independent-create.browser.mjs` is provided
for integrated packaged-renderer testing after dist build; syntax
checked, actual browser run pending. Native original creation and
physical Windows integration remain distinct gates.

### Held disconnected independent conversation chooser

An existing loaded, writable, persisted independent actor can now render
the original independent header's “连接” control only when its actual
native projection offers `kind:independent, canConnect:true`, with all
live send/stop/close rights false. The same exact text-free trusted
`connect` request enters the existing native owned chooser/review.
No model/profile identifier or draft crosses that wire, and no
chooser result is represented as a running actor, admitted prompt,
launch or approval. The ordinary history view has no inferred connect
right. Native clear/ready and exact current re-read remain the only
automatic presentation return, not an automatic connection attempt.

Actual pinned in-memory controlled source tests **12/12 passed**
(5 controller/canonical shell and 7 message-shaped transport), including
the same original independent header, unchanged unsent draft, disabled
Send, exact no-text request, no premature refresh, and exclusive rights.
Pinned TypeScript exact changed source no-emit **0 diagnostics**.
Physical native chooser/owner authorization and actual Windows GUI
remain separate integration gates.

Integrated actual root normal merge
`a62bb03f2de58a85ee211981dd357e8712454300`, tree
`855af17a07779682176fa75e81937a36c5f645d5`, includes corrected native
owner `d564`, canonical renderer `f5a9`, and accompanying `c0b` /
`fb037` integration sources. Full shared WebView suite **190 passed,
0 failed, 1 skipped (191 total)** in 8.65 s, including the native
independent sidebar capability and durable event source regression.
Log `native-host-independent-create-renderer-webview.log`.
Corrected native common GUI test suite **433 passed, 0 failed, 10
ignored**. These are actual integrated controlled/common tests, not a
physical Windows WebView/chooser or commercial-provider acceptance.
