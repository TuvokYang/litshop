# Dedicated native carrier for the Angular sealed-task artifact section

This candidate connects the previously implemented reusable controller and
Angular presentation to the **actual selected sealed result** in
`research_results_ui::Dialog`. It does not authorize a generic result lookup
from the research board, reconstruct archived workspaces, or claim that the
selected result's group evidence belongs to a task.

## Native parent and physical child

On the native WebView host feature, the actual selected-result detail has a
single "归档任务成果 / 查看" action in place of the former duplicated GPUI task
rows. It opens one existing `owned_dialog` child of the exact result detail
entity, both embedded and modal. A dedicated child rather than a raw HWND
overlaid on a scrolling GPUI list avoids obscuring group evidence and modal
controls. The initial user action requires current library, current Detail,
no busy writer and no other owned modal; it rebinds the parent's existing
Controller to the verified selection, creates a new opaque result view, and
never opens another result. Closing this child releases only that view.

The private surface reuses the established native host's pinned HWND/STA,
`OwnerBinding` and `PrivateContainer`, `ProvisionalView`, actual WebView2
all-resource filters/permission denial, separate context/private temporary
profile and actual top-level sender/source/no-additional-objects validation.
The only page is
`https://litshop.localhost/archived-task/artifacts.html`, with one physical
navigation (no reload, child frame, popup, download, devtools or app IPC
fallback). The custom protocol serves exact packaged archive-owner static
asset keys, never a file/path lookup or any API route. There is no ordinary
HTTP preview entry, DB access or live workbench IPC on this child. Existing
global resource filters do not claim process-level network isolation of the
WebView vendor runtime. The page executes exclusively reviewed AOT app code;
artifact contents are inert text, never user script.

The surface owns one immutable physical binding and result-view alias.
`ready` is sent only after the actual exact document loads. The new native
entry listens synchronously, injects the bound private port, mounts the
existing Angular component and issues one metadata-only
`sealed-task-artifact.initial` request. No query or URL token. Pagehide
retires the port/mount including asynchronous bootstrap race.

All commands follow the closed 2 KiB JSON parser, including duplicate keys,
exact ASCII scalar types, safe positive revision, exact UUIDv4 aliases and
bounded page index. Initial contains only scope/binding; subsequent request
has one of page/select/read. Physical job admission checks binding, exact
selected result scope, current revision, unique requestId, foreground
owned HWND and one pending job. The reviewed Angular code independently
requires a genuine browser `isTrusted` click. The native host additionally
checks actual physical foreground/current owner/source, but does not claim
the WebMessage API can cryptographically prove an individual click. The
asset surface cannot render untrusted executable documents. Inactive,
malformed, stale or duplicate dedicated messages retire instead of
resubmitting. Job cancellation/currentness includes the physical lease,
one-use ticket, 30-second deadline, actual owner/lifetime and existing
library writer. Worker reads check that physical lease throughout the
existing Controller's `prepare_sealed_task_artifacts` / exact one-use read.

The child uses `DialogOwner<Dialog>` callbacks to the real parent entity;
no new controller is constructed, no duplicated library writer, and the
sole verified `ResultSelection` never leaves its actual parent. Initial/page
return current metadata projection, only adjacent allowed page and exact
existing offered task/file aliases admit the Select/Read guarded dispatch.
The existing parent worker/poll installs the actual result before terminal
correlated snapshot. While pending, no other command can execute. Terminal
same-scope request ID and incremented revision are emitted exactly once,
with 256 KiB response bound. Unavailable provenance yields no files; invalid,
expired or uncertain delivery retires rather than showing a group list or
retrying. Owner identity, result screen change, revocation, missing child or
close clear the controller and physical surface. Actual child destroy is
deferred/replayed via the established owner pin before parent modality
releases; uncertain teardown retains its private profile rather than deleting
a profile still held by a child. Group evidence reader remains separate.

This routes the actual **native result detail** task-artifact operation through
Angular when the native WebView feature and a matching packaged asset are
present. Current non-native platforms preserve their previous GPUI fallback
outside this feature; this is not a claim that every platform's result UI has
already migrated. A missing approved archive asset in a native feature build
causes unavailable rather than silently displaying the old GPUI task rows.

## Asset packaging

Dedicated Angular AOT configuration `production,native-archived-task-owner`
emits `artifacts.html`, exact `data-litshop-owner="archived-task"` mount marker,
reviewed module closure and static styles. The same build-side
`package-native-owner.mjs --archived-task` gate produces separate
`LITSHOP-WEBVIEW-ANGULAR-ARCHIVED-TASK-ASSETS-V1` manifest. The Rust build
consumes named `LITSHOP_APPROVED_ARCHIVED_TASK_DIST` and
`LITSHOP_APPROVED_ARCHIVED_TASK_MANIFEST` pair only, verifies original bounds,
SHA/asset closure and embeds under `archived-task/`. The explicit candidate
CLI now always prepares four owners with isolated outputs. No development
server or fallback legacy renderer. This requires a genuine packaged AOT
entry and native host build, not copied/renamed old assets.

## Verification scope

Actual checks in this isolated candidate: eight Rust file parse-only checks,
JS syntax for packaging/CLI/tests, TypeScript syntax (3 files) and Angular
entry parse, actual candidate-plan Node suite **8/8 passed** (including four
distinct owners and actual CLI fail-before-build handling). New dependency-free
Rust wire tests (2), Angular exact physical entry-port tests (2) and actual
AOT manifest fixture test (1) are source-only pending integrated build.
No Cargo build, Angular AOT or physical runtime has been attempted in this
source assignment; no claim of compiled/native acceptance.

After integration:
1. Run actual existing sealed task artifact provenance fixture, GUI controller
   tests and pure archive protocol tests; check full GUI compile and native
   host feature compile. Existing tests can use the real native feature
   candidate build CLI with approved matching assets and offline runtime
   inputs.
2. Build canonical AOT owners, execute frontend Angular archive owner and
   exact port tests, actual asset-manifest test including marker/path
   refusal. Validate ordinary browser preview still has no archive authority.
3. With a disposable actual verified result, use real detail→查看→physical
   Angular child, genuine click task A → exact files → one-use read. Verify
   missing-proof task B unavailable, distinct group preview unchanged;
   page navigation metadata-only, stale callback/reopen blocked, keyboard
   handling and resize, owner/library change or close during pending read
   prevents result delivery and returns focus to exact original owner.
   Current source has not passed this physical acceptance.

The existing Angular research board history still does not carry an actual
sealed-result selection. Do not add lookup-by-ID, ordinary HTTP fallback or
infer archived files from a project/task click. A direct board-to-result
selection would require an explicit genuine selected-result handoff.
