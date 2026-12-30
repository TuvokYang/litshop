# 实际 Zotero 插件发行包静态兼容性审计 (V2)

实际从项目官方 GitHub Releases 下载，未解包到程序目录、未安装、未执行任何第三方代码，也未将第三方发行包/代码加入本项目。这里只记录公开发行包及计算结果。本地重现：

```sh
curl -fL -o bbt.xpi https://github.com/retorquere/zotero-better-bibtex/releases/download/v9.0.81/zotero-better-bibtex-9.0.81.xpi
curl -fL -o notes.xpi https://github.com/windingwind/zotero-better-notes/releases/download/v3.3.6/better-notes-for-zotero.xpi
python3 crates/litshop-plugin-host/tools/inspect_xpi.py bbt.xpi notes.xpi
```

此脚本仅从 ZIP 读取经大小上限约束的 manifest 与 JS/TS/XHTML/XUL 成员，检查文本文本模式和 SHA-256，不执行任何代码，不把文件释放到磁盘。词法匹配可能来自注释、内嵌第三方库或未运行路径，也无法发现动态计算的属性；它不是运行时 API 调用追踪，也不是安全审计结论。

| 真实发行包 | SHA-256 | 版本范围 / 清单 | 归档、展开、最大成员 | 结论 |
|---|---|---|---|---|
| [Better BibTeX v9.0.81](https://github.com/retorquere/zotero-better-bibtex/releases/tag/v9.0.81) | `f48816c005362408a9ac0ea3510fb0964aba5de92330f9887e5295f33bc6526c` | Manifest v2，bootstrap.js，Zotero 8.0.1–11.* | 30,125,188 B；138,439,252 B；41,943,040 B；123 成员 | 超出现有 128 MiB 展开/32 MiB 单成员安全限额，安装应拒绝。 |
| [Better Notes v3.3.6](https://github.com/windingwind/zotero-better-notes/releases/tag/v3.3.6) | `9e99f827bf505d60997fb1d1c36195a89fc14c3c0a8321da6d3a2836cb1e0f68` | Manifest v2，bootstrap.js，Zotero 8.0-beta.21–10.99.99 | 5,394,037 B；21,872,444 B；5,456,601 B；278 成员 | 大小和清单形态可进入后续静态验证；不等于安装成功、可运行或兼容。 |

## 代码中的 API 引用信号

- **共同已覆盖子集**：`Items.get/getAsync/getAll`（缓存和分页语义限制）、`Notifier.registerObserver/unregisterObserver`（有限已提交事件）、`Prefs.get/set/clear/registerObserver/unregisterObserver`（插件私有偏好，不对应 Zotero 全局偏好）、`Promise.delay`。这仅表明双方存在接口名称交集，全功能语义仍未验证。
- **Better BibTeX**：24 个候选源成员中，实际词法发现 `ChromeUtils.importESModule`、`Services.scriptloader/prefs/wm/io`、`Components.classes/interfaces`、`Zotero.DB.queryAsync/executeTransaction/columnQueryAsync/valueQueryAsync`、`Zotero.File.getContentsFromURL/putContents/rename`、`Zotero.HTTP.request`、`Zotero.Items.erase/merge/emptyTrash/loadDataTypes`、`Zotero.Utilities.itemToCSLJSON/itemFromCSLJSON`。这些依赖没有完整实现；特权 module/XPCOM、任意 SQL/文件/网络和删除/合并不开放。不通过伪造返回值或破坏安全边界修复。优先将 citekey/export 做成原生接口，再提供 BBT 专用桥。对 40 MiB 合法词典数据需要单独审核和显式额度授权，保留不可绕过的全局硬限额、压缩比/路径/哈希检查及严格进程隔离；V2 未修改安装额度。
- **Better Notes**：34 个候选源成员中，发现 `ChromeUtils.importESModule/defineESModuleGetters`、`Services.wm/ww/scriptloader`、`Zotero.Notes._editorInstances/open/toggleSidebar/copyEmbeddedImages`、`Zotero.Reader.getByTabID/registerEventListener`、`Zotero.Notifier.Queue/trigger`、`Zotero.DB.executeTransaction/requireTransaction/queryAsync`、`Zotero.File.iterateDirectory/putContentsAsync/reveal`、`Zotero.HTTP.request`、`Zotero.Items.trash/erase` 与 `Zotero_Tabs`。另有 28 个成员含 DOM window/document、18 个成员含 chrome/resource URI。需要 GPUI 原生笔记编辑器/阅读器/菜单和生命周期 UI 扩展 API、类型化文件授权/同步接口、文献关系及批注桥，大量 Gecko 私有对象不在兼容范围。当前绝不能宣称可运行。

V2 在 Linux 上仅执行独立原创兼容夹具；严格 bubblewrap 环境不可用则 fail closed，未以 trusted 模式运行以上真实第三方插件。Windows AppContainer 只有 Rust 目标检查，实际 Windows 安装/运行兼容矩阵下一阶段开展。

## V4 更新

增加有限原生 citationKey/Translate.Export 接口、真实 native UI snapshot（Notes/Reader/Tabs）以及关联事件、严格包预检和按 SHA-256 明确审核的额度策略。上面的真实发行包仍不承诺运行兼容，两个项目的任意 SQL、Gecko DOM、特权加载及编辑器内部对象仍刻意未开放。Linux 当前再次预检 bubblewrap 失败（NETLINK_ROUTE Operation not permitted），未运行实际第三方 XPI。V4 仅使用独立原创合约测试实际 Node API 行为。

V4 Rust 原生静态检查实际复测：`cargo run -p litshop-plugin-host --example inspect_package -- bbt.xpi notes.xpi` 退出 0。两包 SHA-256 与上表完全一致，manifest v2、bootstrap.js、ID 和版本均识别。BBT 的 `default_quota_fits=false`，确认只可进入显式审核额度工作流；Better Notes 的 `default_quota_fits=true`，仅表明大小与静态结构合规，不代表可运行。现有两包未安装、未执行。

## V5 实际 bootstrap 静态校验

重新只读下载两款官方发行包并核对原 SHA-256。Better Notes 3.3.6 的 bootstrap 明确使用 initializationPromise、AddonManagerStartup chrome registration、Services.io.newURI、Services.scriptloader.loadSubScript 以及主窗口 document；V5 实现前三类 own-package 合同及脚本加载，但主窗口 HTML/Gecko DOM、BetterNotes 完整 bundle hooks、私有 Notes/Reader 对象仍没有实现。Better BibTeX 9.0.81 的 bootstrap 是 137107 字节的打包脚本，仍有特权 Gecko、SQL/文件/HTTP 等不能无条件开放的依赖。新 output/HTTP response 接口必须 native caller 明确授权，绝非 arbitrary file/SQL/网络兼容。未复制以上插件源码或将发行包纳入项目。

本环境再次实际执行严格 bubblewrap 预检失败（NETLINK_ROUTE Operation not permitted）；未安装或运行真实第三方 XPI。独立原创合约夹具可在显式 trusted 测试模式验证窄适配器，但这不是第三方 runtime 兼容验证。

## Wave 10: narrow public data API parity, not complete plugin certification

The independently authored native host now implements scoped read-only
Tags.getAll/getAllWithin (typed filters, no temporary table), search,
getID/getName (invocation cache), getTagItems (live native membership), and
bounded Item.getExtraField. Tags expose synthetic exact-name identities and
manual/automatic types from authorized bibliography metadata, not Zotero
database rows. Native item refresh replaces clean full snapshots so removed
fields no longer stay cached. Items.reload supports saved canonical objects,
known eager data types and explicit full discard of a worker-local draft;
partial dirty reload is refused to preserve native revision conflict safety.
Actual owned Node/Rust fixtures validate these APIs, private tag denial,
removed field refresh, and stale dirty revision behavior.

This closes concrete data adapter gaps but does not implement arbitrary
database transactions, privileged Gecko/XPCOM, external filesystem/network
access, Zotero private editor internals, or all notifier/UI contracts.
The actual Better BibTeX and Better Notes packages remain unverified at
runtime: the Linux strict namespace preflight still fails, and Landlock ABI
query is unavailable on this host. No third-party plugin was executed via
TrustedUnsandboxed or another isolation bypass. The public raw translator
preview also rejects known credential-bearing explicit URL fields before
launch; this is a narrow URL boundary, not blanket redaction of supplied text.

## Wave 11: detached bibliography API JSON and scoped replacement

The legacy runtime now exposes a bounded, detached bibliographic Item.toJSON
API-shaped subset and validate-before-mutate Item.fromJSON draft conversion;
native DTO compatibility is retained separately. Creator forms, tag types,
hydrated collection keys, local revision checks and typed relation targets
are covered by actual owned Node/Rust fixtures. Source keys/versions cannot
replace identity or bypass native optimistic revision checks. The native
bridge also preserves private native relation targets filtered out of a
scoped DTO, and opaque imported predicates it cannot edit, when visible
relations are replaced. Actual post-save assertions verify private relation
retention and guessed-private mutation denial.

The read-only child export still omits physical paths/storage sync state and
marks Markdown notes and page-only annotation geometry explicitly. It does
not implement remote Zotero patch/synchronization modes, arbitrary XPCOM/SQL,
or attachment/annotation import writes. Complete Better BibTeX and Better
Notes runtime compatibility remains unverified. The environment has not
materially changed since Wave 10's failed strict-isolation preflight; no
third-party plugin was executed via an isolation bypass or repeated sandbox
probe.

### Wave 12: native managed attachment capability
Owned Node/XPI fixtures exercise `attachmentFilename`, `getFilename()`,
`isFileAttachment()`, `isPDFAttachment()`, synchronous grant URI lookup
and live `getFilePathAsync()` / `fileExists()`. These describe managed
attachments and explicitly supplied resource projections, never arbitrary local
paths, actual raw filesystem existence or linked-file modes. A resource grant
associated with an attachment is bound internally to its current version and
committed SHA, with live source existence, deletion and read-scope checks at
bootstrap, capability availability and every read. The user-approved resource
payload may be a projection, not the original file. If the source is removed
during the invocation, even a cached capability URI cannot read the old payload.
General Gecko file APIs, linked external attachments, automatic file import,
and actual third-party plugin runtime parity remain unsupported/unverified.

### Wave 13: native event and selection permission boundary
Native lifecycle notifications no longer serialize the original caller-supplied
ID array into the worker. The native bridge projects only exact current live
authorized item/child, collection, or tag identities, deduplicates results,
and supplies the synthetic numeric alias computed from the true parent/child
identity. READ is mandatory; custom bridges without an explicit projection
deny, as do events with no current authorized target. Removed/deleted objects
without live authority are intentionally not delivered as speculative tombstones.
Scoped selection emits only a visible selected collection; RESOURCE-only
bootstrap omits attachment identity/version metadata even for an explicitly
granted resource. Observer registration is bounded; delivery snapshots the
registration order, honors unregister before a later callback, and gives each
observer its own ID array. Native event type delivery is a controlled subset,
not a persistent Gecko event service or proof of third-party plugin parity.

`Items.getAll(libraryID, onlyTopLevel, includeDeleted, asIDs)` now honors the
explicit top-level filter: false includes current note, attachment and annotation
children. Deleted data remain unsupported, and nonboolean options deny. Native
enumeration traverses only authorized live manifests with the 1,000-object cap,
bounds each response to 512 KiB, and uses deterministic title/identity ordering.
ID-only calls return scoped stable native/synthetic identities (not implicit
full-object hydration). Object pages are reloaded through the typed bridge.
Large catalogs must use bounded `Search`, not arbitrary SQL.

### Wave 14: durable draft and note revision lifecycle

Native-compatible Item setters, saveTx, addNote and explicit reload reject
overlap on the same canonical object until the pending receipt completes.
Failed native operations preserve the local dirty draft and revision. Observer
callbacks run after the receipt and may start a subsequent explicit edit;
an unacknowledged operation never clears an intervening draft. Child metadata
not represented by the native note/attachment schema is rejected instead of
being silently discarded. Creating or appending a child note requires the
current live parent revision; updating a note rejects stale/deleted parents.
The append returns a bounded child receipt and updates only the exact clean
parent cache, never rebasing a dirty/concurrently saving parent. Native scope
and Core writer authority remain mandatory. This is per-object single-flight,
not a general plugin-controlled multi-object transaction.

### Wave 15: acknowledged notifier queues and visible search

The worker supports a bounded Notifier.Queue, Notifier.commit
and Notifier.reset. Pass {notifierQueue:q} to Item.save/saveTx, the native
addNote adapter, or collection membership helpers. A pending native write
reserves queue capacity before commit; a failed write never creates an event.
Only native acknowledged events can enter the queue. Commit validates all
queues, orders events by acknowledgement order and coalesces adjacent matching
action/type with distinct IDs. Reset discards local notifications, not durable
writes; a queue is single-use and cannot commit while a save is pending.
Synthetic Notifier.trigger, arbitrary notifier payloads, unknown flags
(including sync/date/edit bypass flags), and plugin-defined multi-item SQL
transactions remain unsupported. All underlying writes are still independently
permission/revision-checked.

Bibliographic and citation URL projection uses the shared credential-free
HTTP(S) rule. Redacted old URLs cannot be cleared/replaced by plugin writes;
full API JSON import/export omits and preserves them. Private/nonlive or
credential-bearing external relation targets and unknown predicates are
omitted from visible adapter JSON and retained during typed replacements.
The generic READ-only Items.search no longer uses the raw Core metadata
index as a membership selector; it pages current scoped manifests and matches
only exposed fields, bounded note/annotation text, title and visible relation
values. Scoped generic search requires the existing committed summary index
(no private-library rebuild); typed conditions and collection/alias lookup
traverse explicitly approved IDs. Structured URL conditions and quicksearch
use the same visible projection. Attachment-only text requires an explicit resource capability,
not generic plugin READ. This is not blanket redaction of arbitrary text
already authorized to the plugin, nor a claim of constant-time search.

### Wave 16: best managed attachment selection

The public Zotero Item contract for `getBestAttachments()` and
`getBestAttachment()` (see the upstream
[Item API definitions](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/item.js))
is useful to citation exporters and note/reader plugins. This independent
adapter implements the asynchronous array and first-item-or-false subset via
one typed native READ call. The request binds a canonical saved bibliographic
parent and exact current native revision; deleted, stale, unknown, out-of-scope,
child, unsaved and dirty parents fail closed. There is no fallback scan of
unrelated manifests. The bridge returns only current managed attachment DTOs,
with at most 1,000 objects and 512 KiB. Declared PDFs come first; each group
preserves the native manifest order. Zotero's attachment URL matching, original
dateAdded ranking, linked-file/linked-URL modes and deleted children are not
represented in this native model and are intentionally not guessed. This is a
local ranking subset, not Zotero's SQL or preference implementation.

The DTO contains no raw path, digest, original bytes or resource token.
Portable basenames, bounded media-type tokens and safe JS version integers are
required. The selection call does not authorize file existence/content or a
network request; explicit native resource grants remain independently checked.
After a parent revision changes, the caller must explicitly reload before
requesting best attachments again. No `getBestAttachmentState` cache or
implicit file availability claim is implemented.

Owned synthetic TS and legacy bootstrap fixtures test PDF ordering, native
identities, current annotation access, stale removal/reload, empty and invalid
parents, private scope denial, no content/resource grant, and the host's
independent READ permission check even for a fabricated cached descriptor.
These fixtures use the explicitly trusted test mode for original owned code,
not the untrusted third-party runtime. Strict OS sandbox policy is unchanged.
No arbitrary XPI execution or full Better BibTeX/Better Notes compatibility claim.

### Wave 43: direct child collection navigation

Collection.getChildCollections(asIDs=false) exposes the hydrated, explicitly
authorized per-invocation collection catalog. The separate async
getChildCollectionsAsync adapter checks the canonical saved parent, READ
capability, fresh scoped membership catalog, and unchanged native organization
revision and exact snapshot SHA before/after traversal. It returns direct children only, preserving
canonical identities and the legacy numeric/native string ID modes. Scoped
empty or private siblings stay invisible; a guessed parent or unsupported
recursive/filter arguments fail closed. A hierarchy edit requires a fresh
plugin invocation. Synchronous values are a snapshot, not a live hierarchy.
The bridge uses no plugin-supplied SQL or filesystem access. Original owned
TS and legacy fixtures cover these conditions; not full third-party runtime
parity.

### v90 direct child enumeration
Native direct note/attachment IDs in manifest order via explicit READ-gated
`items.children`; exact known parent identity/revision, current manifest
digest re-read, bounded count/response. `getNotesAsync` and
`getAttachmentsAsync` are async compatibility extensions returning IDs (not
resource grants or note bodies). Synchronous counts/has methods reflect the
hydrated current snapshot; external revisions require explicit reload.
Owned TS and legacy XPI fixtures test forged/private identities, wrong kind,
stale native revisions, and explicit reload. No recursive/trashed semantics.

### Exact asynchronous child-parent navigation
`Item.getParentItemAsync()` binds a clean loaded child to its native revision and canonical recorded parent. The READ-scoped bridge verifies the known child, parent relation and current exact attachment version for annotations, then rechecks the native manifest digest before returning the bounded existing public parent DTO. No unrelated scan, raw paths, attachment grant, stale parent substitution, password/account association or third-party execution. Synchronous `parentItem` remains a cached snapshot; explicit `Items.getAsync(child.id)` is required after external revision change. Owned TS and legacy-XPI tests exercise note/attachment/annotation parents, wrong scope/revision/parent and READ denial.

### Native CSL Quick Copy and style discovery

The public [Zotero JavaScript API](https://www.zotero.org/support/dev/client_coding/javascript_api#managing_citations_and_bibliographies) documents style enumeration and Quick Copy bibliography/citation formatting. This independent adapter exposes the actual bundled native APA/IEEE style IDs and titles via Styles.getVisible (and limited identity lookup), not the user's Zotero settings or full CSL archive. Both bibliography:read and citation:export are mandatory for the profile invocation, including any initial formatting snapshot.

QuickCopy.getContentFromItems implements the documented synchronous bibliography string format for the exact selected, already-authorized startup snapshot (at most eight clean bibliographic parents, two styles, 64 KiB cached output); text and HTML use the existing native Hayagriva CSL engine with credential-filtered current metadata. Unsupported style/translator/callback/locale options and dirty or changed worker item identities refuse. This cache is an explicit snapshot, not a claim that native data remained live after startup. The separate QuickCopy.getContentFromItemsAsync is a Litshop extension for 1–32 distinct clean saved items in scope. It checks canonical native revisions and manifest digests before and after native rendering; no arbitrary style XML, filesystem, clipboard, network or arbitrary JS is exposed. The plugin's private preferences are unchanged; no global Quick Copy setting is fabricated. Owned TS and legacy XPI fixtures exercise this limit and permission denial; this does not establish full Better BibTeX/Better Notes runtime compatibility or untrusted OS sandbox acceptance.

### Exact selected collection direct item enumeration

The official [Zotero JavaScript API](https://www.zotero.org/support/dev/client_coding/javascript_api#get_the_items_in_the_selected_collection) documents synchronous Collection.getChildItems() and getChildItems(true). The previous asynchronous-only facade returned a Promise instead of an array. For the owner-selected native collection, the new standard synchronous methods return canonical item objects or their legacy numeric/native string IDs, using an exact complete direct-membership startup snapshot within the invocation's authorized read scope (maximum 64 scoped units and 128 KiB response). An unavailable or oversized snapshot throws, rather than returning a partial list. Child notes/attachments, nested-only literature, private units and unauthorized collections are not included. A changed/reloaded item, pending edit or detected membership drift invalidates the old snapshot. This is not a live database transaction or recursive enumeration.

The independent getChildItemsAsync() extension is the live counterpart (including previously asynchronous callers), using the READ-gated collections.itemsExact bridge with a canonical collection identity, 1,000-unit scan/512 KiB response cap, exact scoped manifest digests including nonmembers, organization identity and before/after scope checks. Worker identity/revision checks prohibit overwriting local drafts or replacing known instances. The same read scope applies regardless of caller arguments. No arbitrary SQL, filesystem/network access, deleted-item or recursive flags; no claim of full Zotero or third-party plugin parity. Owned TS and legacy XPI fixtures cover synchronous arrays, canonical aliases, scope, direct vs nested membership, stale live reads, pending edits and over-budget refusal.

The selected-collection snapshot additionally fences canonical collection/item aliases (including their numeric/string/key identity), refuses unsupported direct nonbibliographic units and avoids implicit full index reconstruction for whole-library enumeration. The native READ capability is independent of any worker-furnished snapshot. The existing bundled legacy XPI selection/membership workflow now exercises both the documented synchronous arrays and the explicit live extension. Owned fixtures attempt private IDs, tampered canonical identities, unsupported flags and arbitrary SQL/transaction/file/Node access; these unapproved operations fail closed. This remains a narrow independently implemented adapter, not a Gecko runtime or a claim that an untested third-party plugin works.

### Canonical collection keys and identity translation

The public Zotero DataObjects API
([upstream API definitions](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/dataObjects.js))
defines library/key lookup and key-to-ID translation. The independently
implemented Collection facade now supports canonical eight-character
key lookup and `getIDFromLibraryAndKey`, plus explicit asynchronous lookup
and ID translation. Synchronous values describe the invocation's hydrated
scope only; they are not a live catalog query. Live lookup returns false for
missing and ungranted keys alike. A previously cached collection that a live
query can no longer authorize is invalidated. UUID, path, name and numeric
aliases, unsupported options, foreign libraries and ambiguous identities
are not accepted as canonical keys.

The READ-gated live bridge uses at most 1,000 scoped native units and a
64 KiB result. It compares the same bounded manifest set, every manifest
digest (including nonmembers), and the organization identity before/after
lookup. No generic index rebuild, arbitrary SQL, file access, network access
or new permission grant occurs. Whole-library authority may see explicitly
defined empty collections; a selected-item scope cannot infer private or
empty siblings. Legacy numeric IDs and native string IDs refer to the same
canonical collection. These are controlled API subsets, not remote Zotero
identity or a guarantee of untested third-party plugin execution.

### Scoped local item URI resolution

The documented/upstream [Zotero URI API](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/uri.js)
provides asynchronous item resolution and synchronous item-ID/library-key
lookup. Litshop implements those operations for its own opaque local identities:
`Zotero.URI.getItemURI`, `getURIItem`, `getURIItemID`, and
`getURIItemLibraryKey`. Regular item URIs retain the existing
`lit://items/<canonical UUID>` format. Loaded child notes, attachments and
annotations use `lit://items/<unit UUID>/<note|attachment|annotation>/<child UUID>`;
an old untyped child UUID is not inferred. No remote account/group IDs, imported
Zotero aliases, API/web URLs, network requests, credential access or external
protocol-handler execution are supported.

The asynchronous resolver has an independent native READ gate, checks exact
parent scope, live canonical manifest and child kind/version, and rechecks
the complete manifest digest before release (bounded to 512 KiB). Missing,
ungranted, foreign and malformed local identities return false without
disclosing metadata. Stale attachments/annotations and tombstones are not
projected. The synchronous methods return only clean hydrated canonical
objects' cached identity, not a live catalog; a failed live resolution or
newer known parent revision invalidates that cached URI. Pending edits and
ambiguous/mutated cached objects cannot silently replace native instances.
There is no support for arbitrary Zotero URI variants or a remote sync
revision. Owned TS and legacy XPI fixtures cover the native scope, malformed
and foreign inputs, exact children, draft and removal invalidation, and READ
denial at the host boundary. These authored fixtures are explicitly trusted
test inputs, not validation of untrusted third-party sandbox execution.

### Exact reverse direct collection membership

The upstream [Zotero Collections API](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/collections.js)
offers `Collections.getCollectionsContainingItems(itemIDs, asIDs)`, which
returns the collections directly containing **every** supplied item. Litshop
implements this asynchronous intersection (not a union or recursive ancestor
lookup) for 1–128 clean, saved, currently hydrated regular-literature IDs;
duplicate IDs are deduplicated and an empty input returns an empty array.
The default returns canonical collection instances; `asIDs=true` returns
legacy numeric or native string IDs in the invocation's local identity model.
No child membership inheritance, trashed collections, key aliases, remote
library IDs or arbitrary SQL are accepted.

The independent native READ gate validates the complete requested item set
before loading; each current scoped manifest must match its exact expected
revision, and the complete manifest digests and current organization
identity are revalidated before release. Only those requested items'
current direct membership facts contribute to the result, not other
library records or the global index. A deleted, ungranted, unknown, stale
or ambiguous item rejects the full query, even if its intersection would
be empty. Deleted and missing-historical collection definitions do not
contribute. Results are bounded and all canonical identities are checked
before any worker cache hydration. The API does not grant new permissions,
perform writes or expose a native file or network channel.

Owned TypeScript and legacy XPI fixtures exercise intersection vs union,
direct vs ancestor, empty and duplicate inputs, canonical object and ID
results, permission denial, private/child/deleted items, dirty drafts and
concurrent membership/organization changes. The test fixtures are local
authored trusted code, not certification of arbitrary third-party plugins.

### Exact top-level literature navigation

The upstream [Zotero Items API](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/items.js)
defines synchronous `Items.getTopLevel(items)` (unique top-level items, in
first-occurrence order) and `Items.keepTopLevel(items)` (remove descendants
only when their top-level item is explicitly among the inputs). Litshop
implements these plus `Item.isTopLevelItem()` and `Item.topLevelItem` for
clean, saved, canonically hydrated local literature, notes, attachments and
annotations. For an annotation the immediate parent remains the attachment;
its top-level item is the bibliographic literature. Cached ancestry checks
matching native revisions, exact root membership and annotation attachment
version, and refuses an unhydrated or stale chain rather than guessing. These
are invocation snapshots, not live Zotero DB transactions. Standalone
nonbibliographic native roots and draft/trashed objects are not supported.
The two array methods take up to 128 item objects, not arbitrary IDs.

The explicit `Item.getTopLevelItemAsync()` Litshop extension resolves the
complete ancestry in one native READ-scoped request. The native handler
checks known canonical identity, exact requested revision, root, immediate
parent and attachment version where relevant, rejects missing, ambiguous,
deleted or ungranted items and verifies the full manifest digest again
before releasing the bounded existing bibliographic root DTO. There is no
unrestricted scan, raw note/annotation body, resource path, network access
or write permission. A changed cache or local draft cannot silently be
replaced. Authored TS/XPI fixtures exercise note/attachment/annotation
ancestry, deduplication and independent child retention, unhydrated roots,
stale external changes, scope and READ denial. This is not emulation of the
Zotero editor, arbitrary Gecko APIs, nor certification of third-party XPI
runtime containment.

### Exact single-item direct membership predicates

The upstream [Item API](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/item.js)
and [Collection API](https://github.com/zotero/zotero/blob/main/chrome/content/zotero/xpcom/data/collection.js)
define `Item.inCollection(collectionID)` and `Collection.hasItem(itemOrID)`
as direct membership checks, not ancestor or recursive searches. Litshop
supports both synchronous methods for clean canonical loaded regular items
and loaded current collection identities, with native string or legacy
numeric IDs (not path/key aliases). Unlike complete collection enumeration,
these predicates need only the particular item's complete hydrated direct
membership snapshot. Cached IDs and descriptors must agree. A child note
or attachment has no independent collection membership here; child,
draft, ambiguous, historical or unhydrated identities refuse rather than
guess or inherit from the parent. Snapshot results are not live authority.

The independent `inCollectionAsync` and `hasItemAsync` extensions use an
explicit native READ-gated boolean-only route, reusing the exact scoped
single-item membership proof. The native code rechecks current manifest
identity/revision and digest and organization identity; it never searches
another item's data or queries the supplied target collection to establish
its existence. A well-formed target that is not an exact direct member
(including an unknown, deleted, hidden or foreign target) returns the same
false. The worker requires canonical already-loaded collection and item
identities and verifies the response against its unchanged snapshot; a stale
or changed snapshot is refused. No unrelated memberships, private names,
native paths, resource data or write permissions are emitted.

Owned TypeScript and legacy XPI fixtures cover positive/negative direct
membership, no ancestor inheritance, exact canonical ID modes, forged and
private inputs, child/draft refusal, stale owner edits and organization
changes, and independent READ denial. No untested Gecko or third-party
runtime containment is implied.
