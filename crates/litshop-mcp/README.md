# 内置 MCP/OAuth 服务（litshop-mcp）

本地 Rust 服务，默认 HTTP 回环接口（例如 `http://127.0.0.1:38445/mcp`），没有第三方授权服务器、账号登录、公网/局域网监听。MCP 客户端连接后必须在本软件原生界面确认授权。

- CLI：`litshop_mcp::serve(&library_path, address)`，每次在终端显示审批详情，输入 YES 才确认。
- GPUI：`serve_until(&library_path,address,stop,callback)`，仍兼容原 API；默认只读。回调收到 `ApprovalRequest`；展示自报客户端名（不是已验证身份）、完整 ID、回调地址、库路径、权限、匹配文献数量、是否允许离线刷新、授权有效期。只有用户明确同意才返回 true。
- `serve_controlled(...,ready)` 额外提供 `McpControl` 原生管理接口：`authorizations()`、`audit(limit)`、`revoke_family(id)`、`revoke_all()`。不要在 HTTP API 暴露该管理能力。关闭服务时 `stop` 置 true，清空进程内 token/session/pending。若明确批准了 offline_access，原持久同意在有效期内保留，可在重启后刷新；需要撤销时使用原生 revoke。
- `serve_with_store` 支持显式独立本机授权存储路径；默认使用 Windows LOCALAPPDATA / Linux XDG_DATA_HOME 中的 litshop/mcp-auth（按规范化库路径、非秘密 device/mcp-library-id 标记和 issuer 隔离；同路径替换为新库默认不继承旧授权）。拒绝放在文献库或其父目录中。SQLite 仅在设备本地保留客户端、确认的 scope、刷新令牌 SHA-256 摘要和审计；不写原始令牌，不同步，不打包到 .lit。

## HTTP 接口

| 接口 | 用途 |
|---|---|
| `/.well-known/oauth-protected-resource/mcp` | MCP 资源授权发现 |
| `/.well-known/oauth-authorization-server` | 内置 OAuth 服务元数据 |
| `POST /oauth/register` | 本机原生公开客户端动态注册（兼容路径） |
| `GET /oauth/authorize` | Authorization Code + PKCE S256 + resource |
| `GET /oauth/pending` | 浏览器仅等待软件确认，不可批准 |
| `POST /oauth/token` | 一次性授权码或允许的刷新令牌兑换 |
| `POST /oauth/revoke` | 按客户端及令牌撤销授权 |
| `POST /mcp` | OAuth Bearer 保护的 MCP JSON-RPC |
| `DELETE /mcp` | 关闭已有 legacy transport session |

注册只接受规范化 IPv4/IPv6 回环 IP、明确端口且无用户信息/查询/片段的 HTTP 回调 URI，精确匹配注册值，`application_type=native`（也兼容未提供的旧客户端）。授权必须有非空 state、S256 challenge、resource（完整 MCP endpoint），回调包含 issuer (`iss`)。Client ID Metadata Documents 需要访问外部 URL；此本地隐私实现明确不启用，不自动请求外部文档。DCR 是 2026 版本的弃用兼容路径，不是外部身份验证。

- `library:read`：只有原生明确同意后读整个当前库，不跨库、不写。
- `collection:read:<base64url UTF-8 分类路径>`：只读显式选中的分类。当前原生分类使用路径字符串而非稳定 ID，所以授权捕获待批准时的匹配文献 UUID 集合，每次查询还检查当前分类成员，后来新增/迁移进来的文献不会自动扩大授权，必须重新确认。仅返回获准分类名称，不泄露私有分类 metadata。
- 可选写权限仅在本机明确启用 native mutation handler 后可请求：`item:write:notes`、`item:write:metadata`、`item:write:create`（创建仅限 whole-library read）、`item:write:trash`（回收站仅限 whole-library read）、`item:write:attachments`（独立授权原件新增）。没有默认写授权。每次调用 add_note/update_tags/update_item/add_item/trash_item/add_attachment 都在原生应用显示具体变更计划、原值/新值、条目 revision 与客户端；即使 OAuth 已批准写 scope，也必须另行确认该操作。封闭 MutationRequest::apply(&mut Library) 使用唯一 Core 写入者，重新检查相同访问 token 未过期/未撤销、权限/条目/当前分类和 revision 一致、请求未被篡改且只消费一次。过期/否决/撤销/版本更新后拒绝。无任意 SQL、永久删除、任意本机路径上传、外部网络。
- `offline_access` 必须与 read scope 一起请求、注册支持 refresh_token，并在软件内明确批准。访问令牌最长 3600 秒；授权请求 180 秒内确认；授权码 60 秒且一次使用；refresh family 最长 7 天，刷新每次原子保存新哈希、标记旧哈希已使用；重放旧令牌撤销整个 family 与关联 access/session，禁止扩 scope/更换 client 或 resource。可按原生管理接口撤销单个或全部授权。
- 审计仅记录审批、注册、兑换、刷新、重放撤销、工具请求及成功/拒绝结果的时间、client、scope、固定操作标识，不记录 prompt、搜索关键词、正文或原始令牌。

## MCP 版本及能力

依据 [2026-07-28 Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) 与 [Discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover)：modern 无 session/initialize，支持 `server/discover`，逐请求校验 `MCP-Protocol-Version`、`Mcp-Method`、必要的 `Mcp-Name` 与 JSON body `_meta` 对应值，返回版本/头不匹配错误和 JSON 结果；客户端要求声明 JSON/SSE Accept，但服务短任务选择 JSON，不建立长期 SSE 或订阅。Legacy 2025-03-26、2025-06-18、2025-11-25 的 initialize/initialized 仍支持，若初始化创建 session 则其绑定 OAuth grant，后续须提供有效 Mcp-Session-Id，可 DELETE 结束；短旧客户端可在未初始化时使用兼容 stateless JSON。

默认只读工具包括 search_library、get_item、list_collections、get_verified_excerpt；另外支持内置科研 Prompts（独立于 Tools）；明确授权并启用 Mutation Handler 才列出相应写工具。读通过 Core LibraryReader；search_library 最多返回 100 项；非空全库搜索分别使用公开元数据投影与正文来源 keyset，分类授权使用先检查获准 UUID 的可见字段扫描和正文来源 keyset，复核当前分类与版本（详见 Wave 15），不使用完整原始元数据索引作为检索候选；写通过应用唯一 Core 写入者，绝不新开第二个写锁。默认读取没有原始附件内容或本地文件路径；单独授权 attachment:read 后可读受限原始附件资源。没有任意 SQL、任意文件或命令执行。Host 和 Origin 严格回环校验；请求体、字段、活动请求/审批、注册、授权、令牌及刷新次数都有上限，拒绝超量。

这是面向本软件功能的实现子集，不声称通过 MCP 完整一致性认证。尚未支持远程 TLS、任意外部 OAuth issuer/CIMD、非 IP 回环 redirect、HTTPS/custom scheme、资源订阅/MRTR/Tasks/stdio、所有 MCP 客户端、多项原子批量/永久删除或大文件分片上传工具。HTTP 端口虽然回环，仍需用户只启动在可信本机环境；Windows 实机验证待进行。

Linux 测试：`cargo test -p litshop-mcp` 9 passed，含 210 单元跨 page 授权/顺序回归测试和真实回环 HTTP/OAuth MCP 初始化及 scoped 写工具流程、原生确认前无写入、篡改/重复使用/过期令牌/错误库/撤销/过期 revision 拒绝，并验证刷新轮换与权限不扩大。

V5 MCP 集成测试 **10 passed / 0 failed**；新增 native `revoke_all` race：等待中的授权 UI 在撤销后迟到的 Allow 不会重建 pending，已批准但尚未兑换的授权码在撤销后无法取得 token。已有真实 loopback OAuth/refresh、scope、native mutation 逐项确认、过期/revision/撤销和 210 条分页回归继续通过。

## V6 审计事务与设备本地 WAL

- 授权 SQLite 日志改用 **WAL + synchronous=FULL**，运行时核验实际 journal_mode 和 synchronous（拒绝静默降级）。SQLite [WAL](https://www.sqlite.org/wal.html) 和 [synchronous](https://www.sqlite.org/pragma.html#pragma_synchronous) 的 FULL 模式每项事务提交仍同步 WAL，不采用 NORMAL/OFF。实际断电耐久性取决于 OS/文件系统/设备是否兑现 flush 语义，不宣称已进行硬件断电试验。
- 每条审计追加和原有最近 10000 行 ID 窗口剪裁在同一事务完成；授权客户端注册、离线 token family 发放、refresh 轮换/重放撤销及 native/HTTP 持久撤销与对应安全审计原子提交。每个普通 MCP 搜索仍有**请求前**和**结果后**两次独立持久审计，不合并掉预操作日志，不减少现有日志字段、权限检查、授权确认或 revision guard。审计失败时已有 faulted 拒绝路径保留。
- 授权路径必须是独立、本机私有目录，SDK 拒绝已知 Linux NFS/CIFS/FUSE/9P 等远程类型及 Windows 网络/未知卷，禁止将 DB、WAL/SHM/journal 放到 WebDAV、共享或同步盘。Unix 校验目录/DB/sidecars 所有者、私有 mode 和文件硬链接数；Windows 新目录使用原生 protected DACL 原子创建，只向当前用户、SYSTEM、Administrators 授权，验证现有 owner/DACL/重解析点/文件硬链接，未知 ACE 语义拒绝，不自动改写已有 ACL。SQLite 打开前和启用 WAL 后都检查主文件及存在的 `-wal/-shm/-journal`。同 OS 用户进程可控制自己的文件，不是 ACL 安全边界。
- 保留 test-only 旧 DELETE/FULL + 分离 append/trim 模式供差分测量；不可从生产配置选择该旧路径。真实子进程 abrupt exit 留下未 checkpoint WAL 后重开验证持久撤销、refresh 哈希状态及审计；注入审计事务失败验证状态回滚；10000 行保留/完整性和恶意权限/符号链接/硬链接/sidecar 拒绝测试。

V6 回归结果（独立冻结 v11 Core + 当前 MCP）：`cargo test -p litshop-mcp -- --test-threads=2` **15 passed、0 failed、1 ignored（性能测量单独运行）**，其中 abrupt-exit 子进程辅助入口是 harness 测试。另在 workspace ext4（不是 /tmp tmpfs）运行 auth_store 测试 5 passed：真实 abrupt process exit 留下未 checkpoint WAL、撤销和审计恢复、旧 DELETE→WAL 保留数据、原子失败回滚/10k trim、私有文件/sidecar 拒绝。Windows GNU 目标对现行 private_store.rs 的原生 ACL + volume FFI 模块独立 Rust 类型检查通过，尚未 Windows 实机或链接运行验证。

实际 1000 单元 native HTTP 性能：两次差分（contended + 协调 quiet）皆 560 个实际请求、每项 ID/title 顺序与 oracle 一致、请求/结果审计计数匹配和 SQLite 完整性通过。Quiet 8 类客户端 round-trip median 改善 **1.48–2.92×**，p95 **1.83–4.36×**；非 Zotero 对比/非 Windows/非 release 测量。详细相位、负向 contended 结果、原始数据与边界见 [（external validation archive）](../../（external validation archive）)。

### Stable collection consent and bounded read paths

Native authorization displays stable collection IDs alongside the current
definition path (or explicitly unavailable/deleted status); paths are labels,
not authorization aliases. Consent snapshots the existing matching item IDs
using paginated native reads. Later additions are not granted automatically.
Every operation still checks current exact membership and an active stable
collection definition. Renames keep the same identity; deleted definitions
disable the scope even while a portable item retains the membership marker.
Revocation remains immediate. Legacy literal membership is supported exactly,
without mapping it to a stable collection's historic name.

Access grants share an immutable in-memory consent snapshot via reference
counting rather than copying every approved ID for each authenticated request.
This does not remove token checks, expiry, identity, scope checks or durable
audit records. The optional 100k-ID clone microprofile records one isolated
component only, not HTTP latency or a comparison with Zotero.

### Wave 8 diagnostic and release checkpoint

Authenticated POST requests validate the bearer digest once. The first
admission still performs comprehensive expired-state cleanup; subsequent
checkpoints verify the exact live credential, grant, resource, family,
expiration and fault state under the authorization lock without another
global sweep. After the durable read outcome and response serialization, the
server rechecks before releasing the response. Concurrent revocation before
that boundary returns no literature data and records release_denied. Bytes
already released to a client cannot be recalled; the successful final check
is the response release linearization point. Mutation admission retains its
separate native approval and revision checks.

The optional diagnostic uses test-only monotonic timings, no secrets or
diagnostics exposed in HTTP responses. Set LIT_MCP_PROFILE_WAVE8=1 and run
the ignored tests::profile_native_mcp_queries_1000_units in the release
test profile. It negotiates actual loopback OAuth PKCE and a legacy MCP
session, verifies exact native IDs/order and titles per request, measures 200
samples + 20 warmups for rare/group/nohit/cap100 queries at fresh/full durable
ledger, and verifies request/outcome record counts and integrity. Use a real
filesystem private TMPDIR and schedule a quiet window; optional
LIT_MCP_PROFILE_BARRIER signals fixture readiness before timed work. The
phase timings are nested and COMMIT is not a standalone fsync measurement.
Raw results must not be treated as a cross-app speed ratio.

### Wave 9 synchronous concurrent read-audit coalescing

The actual server coalesces already-queued intention/outcome records only
when multiple typed read tools are concurrently active, using a second
device-local, validated private WAL
connection with synchronous=FULL. Maximum batch 16, bounded queue 32 (HTTP
admission remains 16). An isolated logical read retains the original primary FULL path (there is
nothing to coalesce), and a group-writer fault cannot be bypassed by that
adaptive routing. There is no artificial batching delay, no asynchronous
acknowledgment, no omitted record. Each request waits for its own durable
transaction acknowledgment before executing a read or releasing a response.
The original separate atomic OAuth state/rotation/revocation and native
mutation audit transactions remain on the primary connection. SQLite's
single-writer serialization preserves order between those transactions and
read batches. An in-process writer gate prioritizes pending primary
OAuth/revocation/mutation transactions before the next read batch, so
continuous read traffic cannot starve a pending security state write. Each record retains the same 10,000-row trim policy. The exact
live token/family/resource checks after durable intention and before releasing
data are unchanged. A group transaction failure denies every affected
request, a failed/closed writer faults access rather than falling back to
unaudited reads, and all server exits close the sender and invalidate handles.

The older single-client phase profile intentionally uses serial read auditing
to preserve its measurement boundary. The new ignored
tests::profile_concurrent_grouped_read_audit_http compares actual HTTP with
PKCE/session, same exact rows and FULL ledger, serial versus adaptive grouping in
fresh/full ledgers with singleton and 8 concurrent clients. It reports raw
request and burst latencies, committed record and batch counts. Use a real
filesystem TMPDIR and quiet window for performance claims. Group coalescing
is a concurrency optimization, not a reason to claim 10× singleton or Zotero
speedup. Deterministic tests verify all-or-nothing FULL batch receipt and
retention, abrupt process exit recovery, actual HTTP outcome failure
fail-closed, and revocation.

### Wave 11 scoped attachment index coverage

The get_item read tool now reports a bounded coverage summary on each returned
attachment and an item-level expected-source status. The native non-rebuilding
indexed coverage read occurs only after live scoped item permission and is
accepted only on exact item revision, attachment identity, version, SHA and
size matching the already-authorized manifest. Missing/stale/corrupt projection
or over-budget attachments return explicit unavailable, while title/metadata
remain readable; no global library rebuild or private source scan is triggered.
Current pending coverage is distinguished from complete expected extractable
sources. Native media with no transcript is metadata-only/not expected fulltext,
not falsely reported as a complete transcription. Index coverage summary fields
contain kind/state, verified flag, expected flag, range count, total segment
count and continuation presence; no raw anchors, filenames inside containers,
attachment hashes, arbitrary detail/continuation payload, physical paths or
global counts. Attachment summary is bounded to the existing 200-attachment
response budget.

Bibliographic URL output additionally omits known decoded credential
query/fragment names (tokens, sessions, signatures and cloud signed-URL
prefixes, consistent with the offline capture/host URL boundary); ordinary
HTTP(S) references may remain. This is narrow URL metadata filtering, not
blanket redaction of notes or source text.

### Native registration and release controls (Wave 12)

The desktop host may call `McpControl::registered_clients()` to list only
self-declared registration metadata, redirect URIs, refresh eligibility and
active authorization counts. `remove_client(client_id)` is native-only:
it removes the registration and all linked pending native consent, unexchanged
codes, access/session state, and persistent refresh families/history in one
authorization-state/audit transaction. A replacement local registration must
obtain new in-app consent. This is not a remote registration management endpoint.
A global revoke during consent snapshot construction invalidates that admission,
and unknown client / unregistered callback requests never scan collection data.

Scoped search and item reads carry a bounded revision/collection witness, checked
after durable outcome logging and before the final credential gate. Changed
membership, deletion, or changed native collection definitions fail closed with
an audited `release_scope_denied` and no serialized scoped response. This is a
snapshot recheck, not a cross-process transaction spanning remote socket writes;
later edits cannot recall already released bytes. Nonempty whole-library
search now also revalidates each bounded candidate and carries a revision
witness (Wave 15); empty whole-library enumeration retains its fast path.
Item reads revalidate the exact revision. For verified contiguous plaintext coverage, `get_item`
adds `plaintext_progress: {indexed_bytes,total_bytes}` (otherwise null);
the core's local continuation remains native-only, without exposing continuation
payloads, raw ranges, hashes or private paths or enabling an MCP indexing write.

### Active service library identity guard (Wave 13)
The private device-local authorization store remains keyed by canonical library
path, random device marker, and local issuer. During a running server, every
credential issuance/admission, guarded read, and release (and native mutation
apply) rechecks the existing marker's exact contents and native file/directory
identity against startup. Missing/replaced/linked marker or replacement of the
library root faults the process, clears local access/session/code/pending
credentials, and durably records only a fixed `library_identity_changed` event.
No marker, fingerprint or root path is returned to the client. Restoring the
original directory does not revive the faulted process; the application must
restart its built-in service. The check cannot protect against an arbitrary
malicious same-OS-user process controlling the whole application, nor recall
bytes already released. Device markers are not synchronized.

### Wave 15: visible-field search, not raw metadata membership

The local Core search index intentionally contains complete Metadata JSON for
the **native application**. MCP must not use its content-dependent candidate
membership: even returning only item IDs would let a client probe a hidden
URL credential, opaque metadata, relation target, or collection key. Nonempty
whole-library search now merges two bounded title/ID keyset lists: the separate
exact public-metadata projection (title, creators, tags, visible collections,
DOI/date/publication/type/public HTTP(S) URL/abstract) and source-only
note/annotation/attachment/PDF/HTML/EPUB/text/caption matches. Visible metadata
matching is Unicode lowercase literal substring AND across individual fields,
independent of the raw metadata FTS mode. Current authoritative revision,
permission and release checks still apply. Arbitrary metadata.extra and other
redacted fields are not searched. The result limit remains 100.

If the public projection is missing, stale or fails validation, the only
fallback is a safe independent manifest scan over visible fields, combined with
the source-only index; if that source projection is unavailable for a needed
source search, the tool fails rather than silently consulting raw metadata.
Collection-scoped grants always use the scope-first scan (approved UUID before
manifest load, current live membership), because the public index's candidate
validation does not yet prefilter the exact approved UUID snapshot. This path
has a bounded 100,000-row scan and can be slower. Its summary enumeration
requires the existing committed index and fails closed rather than transiently
reconstructing a private library projection. Whole-library nonempty results
also carry an exact revision witness before release. Empty whole-library list
retains a direct keyset path. Scope filtering is not a constant-time guarantee
(the source index is shared), nor blanket redaction of arbitrary user-authored
source text, notes, or visible bibliographic fields. The native application's
own complete metadata search is unchanged.

MCP remote metadata mutations cannot probe a hidden old URL through comparison
or approval prompts: clearing/replacing an existing redacted URL requires
explicit native editing, and credential-bearing new URL proposals are denied
before native write approval. Ordinary visible HTTP(S) URLs remain supported.

### Wave 16: scope before public/source candidate selection

Both nonempty search streams now take the exact native approval snapshot
(approved UUIDs) and current live collection keys for collection-scoped
grants. Core applies both filters before public candidate validation and
before source mode probes, trigram/literal/FTS selection and resumed source
grouping. A never-approved item or an approved item that left the active
collection cannot decide which source search mode is used. Newly arrived
items are not silently admitted to an existing grant. Core's public candidate
already verifies its authoritative manifest digest, exact projected fields,
revision/title and live membership; MCP no longer repeats that same pre-audit
read for metadata hits. Pure source hits still require their live native
manifest check. Every bounded response witness is rechecked against current
revision and live scope after the durable outcome and before final grant
release. Missing/stale public projection can still fall back only to the
independent visible scan, with the same scope-filtered source stream and
no private-library rehydration. This is membership isolation, not a
constant-time guarantee against shared-index timing side channels.

### Wave 17: bounded asynchronous collection consent and batched release

Registered loopback OAuth authorization validates exact redirect URI, PKCE
S256, scope syntax and root identity before reserving an in-process pending
request. HTTP immediately redirects to a generic local waiting page; no
collection membership, preparation counter or native approval action is
available there. At most 16 pending/approval callbacks and two concurrent
expensive collection preparations are admitted. A collection preparation
has a separate 60-second deadline, verifies exact stable raw membership
keys against the committed sealed public projection and loads **only**
candidate native manifests. The Core callback checks cancellation and
progress every at most 100 candidates; current root identity, registered
client, native consent epoch, pending state/expiry and service stop are
rechecked. Cancellation, invalid/dirty/unavailable projection, changed
collection definitions, budget or integrity failure do not grant partial
scope. An empty requested scope must pass that same sealed projection
check. Generic temporary-unavailable or expired status is returned without
candidate IDs/counts. Native `McpControl::scope_preparations()` exposes
progress only to the trusted host.

Only after exact snapshot preparation completes is the unchanged native
`ApprovalRequest` callback shown with its exact approved item count and
180-second confirmation interval. Registered client removal, revoke-all,
root replacement and service stop invalidate both preparing and waiting
requests. No external authorization server, browser approval button, or
automatic consent is added. Later arrivals never enter an existing grant.

After durable read outcome and before final credential release, all
nonempty result witnesses use Core's bounded `load_many_exact` API: one
read-only snapshot/connection, exact approved IDs prechecked before file
reads, exact current manifest digest/revision/deleted/live membership,
and fresh generation/root proof. The final auth check and all intent/outcome
audit receipts remain mandatory. If the authoritative committed
projection is missing, dirty, invalidated or changed, the remote response
fails closed (including whole-library `get_item`); native local direct
.lit reading and explicit reconciliation/rebuild remain available. Remote
errors do not reveal private contents or integrity details. No mutable
grant, content or stale membership cache is used.

The owned ignored profile
`profile_visible_search_full_and_scoped_10000` uses deterministic 10,000
native units, an exact 2,001-item scope, Unicode metadata and actual notes,
an independent one-pass authoritative manifest/generated oracle, real
loopback DCR/PKCE approval, exact result IDs/order, per-phase timings and
durable audit counts. Set `LIT_MCP_PROFILE_BARRIER` to a unique directory
for a quiet timed phase after setup; the test writes `ready` and waits for
`go`. Compare only actual measured configurations, not synthetic speed
claims or omitted privacy checks.

### Wave 18: exact native preparation cancellation and request-local streams

Native preparation status now includes a hashed management identity
(`preparation_id`, not the browser request token). Native
`cancel_scope_preparation(id)` cancels exactly one still-preparing request,
durably records denial, and stops the worker at its next cancellation gate.
It neither removes the registered client nor revokes unrelated authorizations
or preparation requests. A stale management ID after transition to native
approval is rejected; native approval controls apply then.

The scoped/full visible query union retains independent bounded ordered
metadata and source page buffers for one request only, with their own exact
keyset and exhaustion state. It no longer re-queries overlapping pages or
repeats an exhausted scoped source mode probe while consuming later public
metadata pages. Core's new sealed collection membership posting index
filters exact raw live keys plus approved UUIDs before any source mode
probe or candidate hydration; its scoped no-source early proof requires
the same approved IDs/kinds/membership, not raw metadata or overall corpus
absence. Pure source hits still need current native manifest validation, and
every nonempty result has the same mandatory late exact batched generation/
scope witness after durable audit and final grant check. A different
revision/title for the same key across the two streams fails closed.
No state is reused across requests, grants, or pre/post audit boundaries.
A forced small-page scoped owned regression checks exact independent oracle,
ordered deduplication, one exhausted source query across five metadata
pages, and fresh source query in a subsequent request.

## 内置科研提示词 / Research Prompts

MCP 客户端授权后使用原生协议 `prompts/list` 获取完整静态目录，
以 `prompts/get` 传入 `name` 和 `arguments` 获取可供用户选择的消息模板。
旧版通过 initialize 声明 prompts capability；modern 通过 server/discover 声明，
静态列表为一个完整页、无下一页、private/ttlMs:0。未知名称、非法输入或游标拒绝。
模板不是 Tool，不执行 AI、读取文献、写入库或扩大权限；客户端明确调用所需的已授权工具。
旧的 loopback HTTP 授权仍是本机模式，不能声称满足现代 OAuth 对 HTTPS 授权端点的全规范要求。
 
| 名称 | 科研任务 |
|---|---|
| research_literature_review | 文献综述 |
| research_evidence_extraction | 证据提取 |
| research_study_appraisal | 质量与偏倚评价 |
| research_methods_comparison | 研究方法比较 |
| research_gap | 研究空白 |
| research_systematic_screening | 系统综述筛选 |
| research_evidence_synthesis | 证据综合 |
| research_citation_verification | 引文/论点核验 |
| research_question | 研究问题与 PICO/PECO |
| research_paper_summary | 单篇文献精读 |
| research_reproduction_plan | 复现计划（不执行） |

Reproduce is plan-only: the template never executes code, changes TODOs, or grants access. Missing prerequisites or no verified comparable run stay unconfirmed/unrun. Only actual separately authorized runs compared to predeclared tolerance can establish a mismatch or reproduction within declared scope. A completed TODO, process exit or hash alone is not proof.

Parameters: required `topic` (≤4096 UTF-8 bytes); optional `scope` and `constraints`
(≤2048 bytes each), `language` (`auto`, `zh`/`zh-CN`, `en`/`en-US`).
`scope` is a task hint, not a grant. Use a valid MCP transport and authorized bearer:
 
```json
{"jsonrpc":"2.0","id":1,"method":"prompts/get","params":{"name":"research_evidence_extraction","arguments":{"topic":"研究问题","language":"zh-CN","constraints":"按研究设计及结局提取"}}}
```
 
The example uses legacy JSON body; modern must add the documented routing headers and
request metadata. Returned content uses role user/text. Templates distinguish author findings,
inference, uncertainties, missing full text, exact item/attachment locators and no invented
citations. Prompt text is guidance; authorization is enforced by the existing OAuth/target
tools, not by the model following the template. Static template retrieval has durable
request/outcome audit without recording arguments and rechecks grant/root before release.

## 原始附件资源 / Original attachment resources

新权限 `attachment:read` 必须与 `library:read` 或精确分类只读权限共同请求，
且单独显示在应用内 OAuth 审阅（旧 token 不继承）。只有这个明确新权限才允许
通过 MCP Resources 读取原始附件。服务不枚举整个文献库：`resources/list`
返回空，授权后 `resources/templates/list` 返回两个参数化本地资源：
 
- `lit://library/{item_id}/{revision}/attachments`：该文献确切当前修订的
  附件 ID、版本、原始 SHA-256、名称、大小、MIME 和范围 URI 模板。无本地路径。
- `lit://library/{item_id}/{revision}/attachments/{attachment_id}/{version}/{sha256}/{offset}/{length}`：
  原始附件字节，Base64 blob；每次最多 1 MiB，原文件上限 512 MiB。
  分片按照偏移组合；每次均在一次打开的普通文件句柄上通过完整 SHA-256 和长度校验，
  不使用修改时间作为内容证明，不返回任意路径，不读取未授权条目。
  完整 PDF 使用 application/pdf，部分字节使用 application/octet-stream，
  不把部分 PDF 假装成完整文档。非当前修订、版本或摘要、脏索引、越界、篡改、
  符号链接和授权撤销均拒绝；远程错误不披露本地路径。
 
单个服务两个并发原件读取上限；不保留内容缓存，完整验证的版本边界明确。
原始附件访问与原有 metadata/tools、科研 prompt 分开授权和审计。MCP 不自动执行
附件内容、不向外部发请求、不导入或覆盖原件。设备专属 OAuth 数据不进入 .lit。
大于 512 MiB 的源、大文件分片上传、自动全文解析及第三方客户端自动拼装仍待单独实现及验收。

## 受控回收站写入
 
新工具 `trash_item` 要求整库只读权限加 `item:write:trash`，且仅在本机启用
写入审批时列出。参数是 `id` 与 `expected_revision`；不接受 permanent/path
等其它参数。每次操作原生独立显示题名、确切修订、附件/笔记/批注数量，
双方身份和授权 scope；审批预览不完整或被改动均拒绝。
提交只追加可恢复的删除修订，保留原件、全部历史、笔记和批注，无永久删除。
可在原生回收站恢复指定历史为新修订。若 authority 已提交但索引投影失败，
核验确切修订与完整单元后返回 committed 警告，否则提示先检查状态再重试；
不会声称失败必然回滚。尚未提供远程永久删除或批量原子提交。

## 原始附件新增（有界直接上传）
 
显式 `item:write:attachments` 后，开启 native write mode 的客户端可请求 `add_attachment`。
参数 `id`、`expected_revision`、稳定 UUID `operation_id`、纯文件名 `file_name`、原件
小写 `sha256` 及 canonical Base64 `data_base64`。
本阶段 MCP 原始字节上限 512 KiB（HTTP body 1MiB，预留 Base64 开销；Core 直接 API 1MiB）。
不接受路径、外部 URL、文件命令或原件替换。申请和审阅之前仅在受限进程内存中保留待确认字节；
原生计划只显示文献、修订、操作 ID、文件名、大小、SHA256，不在审计或提示词中保存原始字节。
 
显式确认后先持久发布同一操作 ID 的精确计划，再保存原件，随后追加修订；
重试同一操作会验证不可变历史目标和原件，返回 `already_committed` 状态而非重复添加。
过期、权限撤销、改变原文或计划、冲突孤立文件拒绝，不覆盖旧原件；
数据库投影失败明确提示重建，不假装回滚。单个 .lit 可恢复完整已提交状态，
操作日志不是索引恢复的依赖。大文件设备私有分片暂存及跨进程重新提交仍待完成。


## v84 可验证科研摘录

`get_verified_excerpt` 在当前读授权范围内工作，不需要写权限。请从
`get_item` 取得条目 ID、当前修订和笔记/批注 ID；原始附件还须明确授权
`attachment:read`，从附件资源清单获取版本及完整 SHA-256。

请求参数：`id`、`revision`、`offset`、`length`、`locator`。
偏移和长度均为 UTF-8 **字节**（不是字符或页码）；必须位于字符边界，
每次最多 64 KiB，任意无效范围拒绝而非截断。定位器仅支持：

- `{"kind":"title"}`、`{"kind":"abstract"}`
- `{"kind":"note","note_id":"<笔记 UUID>"}`
- `{"kind":"annotation","annotation_id":"<批注 UUID>","comment":false}`；
  `comment:true` 读取已存评论。
- `{"kind":"attachment_utf8","attachment_id":"<原件 UUID>","version":1,"sha256":"<完整原件 SHA-256>"}`；
  仅限可校验的 `text/plain` 原件字节，不将 PDF、HTML、OCR、视频或几何锚点
  伪装成验证过的正文。

响应 JSON 含完整 `selection`、精确 `text`、`text_sha256`、
`manifest_fingerprint`（规范化清单 SHA-256）及单位说明。证据引用应保留
完整选择信息和两种校验值；这证明的是库内已存内容，而不是论点的科学正确性。
服务在发送前重新读取并复核该摘录、当前修订、分类成员、库身份及授权。
原件摘录与原件资源共享两路并发校验容量；令牌、摘录值、散列和路径不进入审计。

本工具只读。尚未开放 `add_evidence_note`：目前结构化笔记的 SourceLink
还不能完整持久化条目修订、UTF-8 字节区间、摘录 SHA-256 和清单指纹。
后续需要版本化的类型化凭证、向后兼容编辑/回链解析、单独写权限及原生精确
审批，在最终 Core 写入前逐项重新验证来源凭证、目标修订和当前授权；
不能用可修改的显示标签或拼出的引用冒充已验证的持久证据链接。


### Exact detail pagination

`get_item_details` accepts `id`, exact current `revision`, `kind` (`notes`,
`annotations`, or `attachments`), optional `limit` (1–32, default 16),
and an optional opaque `cursor`. It returns the total count, rows in the
native manifest's stored order, and `next_cursor` (null at end). Note and
annotation text remains explicitly truncated at 8192 and 4096 Unicode
characters respectively (annotation comment has its own truncation flag).
Attachment descriptors do not contain filesystem paths, content, hashes,
or extraction coverage; reading original bytes still requires its separate
scope. The authenticated cursor binds the exact grant, scope, item,
revision, whole native manifest, detail kind, page size, and offset. It is
valid only while that grant, current revision and process remain available.
The client can restart a scan without a cursor after any revision change
or service restart. A durable success audit still precedes the final
whole-manifest and authorization check; stale or revoked output is withheld.
No client-supplied cursor grants access to an item. The 2 MiB projected
response limit and Core's authoritative manifest budget remain enforced.
