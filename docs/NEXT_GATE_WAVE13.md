# Next implementation/acceptance gate after Wave12

The user wants a usable complete first version aligned with Zotero, not a
code-count demo or a single fast query. Preserve the independent Rust+GPUI
architecture, TS/XPI adapter, native .lit storage, no Zotero sign-in, no
Zotero code reuse, and complete verified source recovery. Do not claim
release while any V1 gate remains in_progress.

## Derived source continuation beyond plaintext

1. Preserve already verified plaintext/Markdown segments on a **new native
   revision whose exact attachment identity/version/SHA/size is unchanged**.
   Rebind the derived coverage to the new authoritative unit revision, and
   rotate the task token to reject stale approvals. Copy or retain validated
   rows only in one projection transaction. Prove old marker, current native
   manifest and complete interval overlap closure, parser/schema version and
   exact source identity; otherwise fall back to safe re-extraction.
   Metadata and notes/annotation edits, or editing a different attachment,
   should not reset a large unchanged text source. Exact changed/removed source
   invalidates only its own continuation. Explicit derived reset still invalidates all.
2. Generalize the durable source cursor to native semantic HTML blocks,
   EPUB chapters and VTT/SRT cue ordinals using Wave12 verified publication
   leaf APIs. Preserve complete UTF-8 blocks and source anchors, exact parser
   scope, source SHA and item/version binding; never mark complete from a
   suffix alone. Budget too small for one semantic record is explicit pending
   with next action, not an endless loop. No automatic speech transcription
   claim. Exact query / facet / pagination tests and no-Catalog restore.
3. PDF page extraction/OCR should schedule exact page receipt cursors and
   preserve verified completed pages across interruption; native original
   file remains immutable. Require runtime missing/malformed source explicit
   pending, not a false complete state.
4. Use GUI progress/continue/reset UI for all supported typed cursors, safe
   cancellation at atomic boundaries and exact source navigation. Explicit
   literal phrase search in GUI, plus source-wide token semantics if it can
   be implemented without displacing legacy query results. Actual native
   GUI pause/reopen, restored exact same source, not just type checking.

## Storage maintenance next bounds

The Wave12 combined copy-only transaction saves an intermediate map generation.
It still retains immutable old maps/pages/bundle targets for exact safety.
Do not delete targets simply because they are no longer referenced by the
current map. First implement read-only historical reference/retention proof
for exact old bundle/container and map targets, with authenticated complete
root ancestry and every committed historical revision/catalog pin. If safe
and necessary, a separately reviewed and independently verified backup +
conditional reclaim may remove only provably redundant copies. No history
revisions or unknown/unpublished objects deleted automatically; fault-inject
lost journal and lost ACK, stale map, old-client fence, source/target corruption.
Report actual physical counts and bytes before/after, including retained maps.

## Performance and product parity

- Use pinned, byte-verified native optimized baseline(s) and same synthetic
  10k corpus, quiet/cold/warm actual queries and write bursts; distinguish
  native cross-version comparison from official Zotero. Prove equivalent
  output, source/hash integrity, and audit/permission checks. Test lazy-lite
  explicit cert maintenance cost and actual commit time. Default remains off
  unless broad matched evidence is good.
- Reuse the actual Wave11 Windows x64 GNU dual PE link evidence as previous
  checkpoint only. Rebuild exact current GUI/CLI target union graph for new
  source when disk allows. Physical Windows and MSVC, Word/Google Docs and
  installed browser toolbar require real authorized runtime/device, never
  claim from cross-link or host doubles.
- Preserve actual local Writer optional explicitly trusted Pandoc citation
  engine and native Rust default, broaden citation/migration fidelity and
  frontend capabilities without automatic program trust.
- Continue independent native OAuth, ACP and TS/XPI scoped runtime parity.
  A strict actual third-party execution boundary is still required; no
  untrusted BBT/Better Notes execution if unavailable. Expand owned plugin
  APIs and real authorized consent/deauthorization/attachment scope tests.

Each wave should record exact source and binaries, user-relevant actual
entry-point tests, failures and boundary. No release or broad 10× claim
until the acceptance matrix is fully satisfied.

### Wave13 实现情况：原生 plaintext revision rebind

已实现，不依赖实验性 row-reuse 开关。常规 native next-revision
transaction 从旧 clean generation marker、精确历史 manifest SHA 证明
旧 projection，逐个比对新旧 Attachment 完整 identity（含 version、
source SHA/size/path、parser 类型），验证现原件 SHA 和文件 identity。
验证旧覆盖连续区间、每段原始 bytes 与 overlap、FTS/trigram membership、
canonical anchor/row ID、folded Unicode 文本；Greek sigma 等有上下文的
特殊折叠使用实际原件窗口核验。任何疑点仅该源 fall back 至重新提取；
不信任旧索引为权威数据。

同一 SQLite transaction 内保留精确不变 plaintext 源的既有 search_docs
rowid、FTS/trigram 行和有效覆盖，更新 source_coverage 的 authoritative
revision，pending task 更换 token（旧 cursor 不能继续提交）。metadata、
note、其他附件的变更不丢失已认证 plaintext 区间；变化/移除源仅自身
失效。新附件获得本次 4MiB 提取工作预算，不为不变旧段重复消耗。
显式 rebuild 仍清空派生任务。如果故障后无法证明旧 generation（例如
权威 revision 提交而 projection transaction 未提交），安全回退至原件
重建，不声称旧派生缓存永远存活。当前 rebind 对原件重新流式校验并验证
段内容有 I/O 成本；不能以关闭 SHA 检查换速度。HTML/EPUB/字幕的同修订
rebind 另待实现。

原生真实回归：metadata/note edits、完成与未完成 source 的 rowids/byte
offset 均保留，token 旋转、旧 token 拒绝，真正重开保留进度；添加及移除
另一 source、不变 source 保留；同 attachment ID 的新 immutable
version 不沿用旧段、历史原 bytes 仍可验证；故意破坏 folded row 时拒绝
复用并安全重新提取；显式 rebuild 清零。原生进度提交后真实 warning cache
与数据库同样最新，普通 mutation、staged metadata-ready completion、移除
partial source 后 sync list 不被过期警告错误阻断。实际测试见
`（external validation archive）`；性能比较由单独同 profile CLI 基准报告，
不以 rowid 保留或单个 benchmark 代替全产品 10× 验收。
