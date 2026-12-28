# 后续：大型来源的可续跑全文索引，而不是永远标记 partial

Wave11 v8 确立了独立派生覆盖状态、精确 source identity/ ranges 和
continuation，真实 >4MiB 纯文本可以无损同步和独立恢复，未完成覆盖时
明确 partial 并禁用否定索引证明。当前 4MiB 共享 unit 文本预算是单次
解析/投影资源边界，不应是产品永远只能检索前缀的限制。

## 设计合同

1. 把 continuation 变为可持久恢复的 **本地派生索引任务**，精确绑定
   unit UUID/revision/attachment UUID/version/source SHA、parser+schema
   version、已确认的 source cursor/coverage 和内部 projection generation。
   权威数据来自独立文献单元；队列、FTS、SQLite、提取缓存均可从零丢弃重建。
2. 每次任务预算严格有界，按完整 Unicode 字节边界和明确源范围生成后续
   segments，单次事务原子发布已验证范围与搜索行，下次从 exact cursor
   继续。任务/应用崩溃不能提前推进 cursor；重复同一事务幂等，相同版本
   保持之前已认证段，不得误将部分数据视为不可存在。
3. 优先真实大 plaintext：流式读取、完整源 hash 绑定和 UTF8 边界。
   若需要跨片精确 literal 查询，定义最大 query byte length 并保留足量
   边界 overlap 或精确位置索引；跨片多词 AND 必须按同一 source
   语义聚合（或明确只针对 section 的查询模式），不能以简单分段丢失
   原有有效命中；重叠命中去重，typed absolute byte anchors 可直接定位。
   同一 source 末端应有 exact total bytes/segments completion proof。
4. EPUB/HTML 用 native semantic block/fragment cursor，字幕用严格
   cue index+timestamp；PDF 用 exact page count + missing page OCR
   receipts。解析错误/unsupported 保留具体原因，不乱猜原始媒体或
   自动语音转写；HTML scope仍是 native semantic/no stylesheet execution。
5. 在 index prepare/staged worker 和 GPUI 状态保留 bounded step、
   进度、取消、继续，用户明确可重新建索引。源 SHA 或版本改变时清理
   仅该不可再用的派生索引任务，原文献或历史不改。
6. 全文 coverage 完成且 generation 一致后才允许必要 gram 否定证明。
   部分查询结果必须明确当前覆盖口径；同步只基于原件和完整历史
   inventory，不能因已验证来源的派生 pending 阻断权威源恢复。
7. 实测多个 >4MiB 源、尾部 unique marker、跨段多词/短语、UTF8
   边界、恶意标记、打断/真正重启与 cursor 重放、源 SHA/版本改变、
   无 Catalog 仅 WebDAV units 恢复后从空本地库继续到全覆盖，索引
   行与来源锚点完全相等。真实写入/恢复/查询成本比较；不靠无界内存、
   丢失查询命中或关闭源验证换性能。

本计划是后续实现合同，不宣称 Wave11 已自动续跑至全文覆盖。

## Wave12：原生 UTF-8 正文续跑已实现

SQLite v9 是增量迁移（v8 的现有文献索引不整体重建）。初次单元投影仍严格
限制共享 4MiB 文本预算。预期可提取的 UTF-8 源从已验证前缀开始，持久
cursor 绑定 unit UUID/revision、attachment UUID/version、原件 SHA/size、
parser version、task ID 和下一绝对 byte。每步 4 字节至 4MiB 新范围；
原件流式重新计算完整 SHA/size，UTF-8 边界不切断字符。追加 search_docs、
FTS/trigram、重叠范围、coverage、cursor、generation 与否定索引状态在
同一 SQLite 事务提交，事务前停止或回滚不推进；已提交后重启从新 cursor
继续，旧 cursor 拒绝。显式重建会重新生成派生任务；权威单元及历史未修改。

完整源当前采用同一附件的 **literal term AND**，不是跨不同附件的 AND。
旧默认空格分词查询不改变；另增加显式
`Library/LibraryReader::search_literal_phrase(&SearchQuery)`，以整个
UTF-8 字符串（含内部空格）作为连续文字查询。4096 byte query 与 Unicode
lowercase 最多 3 标量扩展给出 64KiB 原件 overlap 的保守上界；从同一
Rust Unicode lowercase 算法推导前后 cased/case-ignorable 上下文，避免
Greek final sigma 在 segment 处误折叠。查询逐词在同一 source 的有界
窗口上判定，结果去重为一个 source；稳定 source ID 及第一匹配的精确
原件 byte 范围不依赖物理 step 大小。其他未续跑文献仍使用既有 FTS/
trigram/literal fallback；普通与续跑结果合并，summary 分页按既有
title/ID 排序。续跑 hit snippet 是精确匹配文字，不是任意缓存窗口。
完整 coverage 必须覆盖 [0, source_bytes)，验证还要求每个窗口 body
byte length、版本/hash、实际 overlap 一致、有效区间连续、行数闭合。
未完成预期来源绝不能发布可用的否定证书；source-wide 搜索始终独立
检查每个词，不能只以 FTS 空结果排除。

原件 hash 不匹配的续跑立即移除该来源失效的正文行、标记 SourceCorrupt、
保留阻塞性完整性警告，不混同 verified-source 解析限制。UTF-8 损坏仅
保留已验证的有效前缀、无可用 cursor；原件仍可独立恢复。续跑内容只在
本地可重建 SQLite，未引入新 per-unit 索引文件。独立导入 .lit 后无此
缓存，检查任务重新从原件执行至全部覆盖。

**范围与成本**：目前是真实 plaintext/Markdown UTF-8，不宣称 HTML、
EPUB、字幕已有 Core 自动续跑。Leaf 的语义 cursor 是后续 hook；没有
音视频自动转写。每步为了完整权威 SHA 证明而流式读取全原件一次，
内存有界但大的原件多步重读有 I/O 成本，不冒称全局 10 倍速度。一般
native unit revision 会使该单位的旧 derived cursor/segments 失效
（包括未变附件），不会错误沿用旧 revision；后续可在精确 source
identity 下复用未变段、重新绑定 revision。当前 recovery CLI/GUI 可
有界地迭代新的任务。迁移、完整 SHA、事务回滚、重复 token、重启、
UTF-8 边界、独立 .lit 恢复、跨段精确 phrase/AND、原件同尺寸篡改均
有实际原生回归；日志见 `（external validation archive）`。

### Actual independent recovery acceptance

Final native executable SHA 517243740504db47b9d23c62597822a18c647821a44dc658b4db26f27fbe4cdc:
real WsgiDAV and 199 separate CLI processes recovered two 5,275,648-byte
immutable plaintext attachments while both Catalog and old native paths were
absent. Same 1MiB policy completed eight steps, identical 11 advanced query
rows and exact byte offsets through independent recovery and disposable
SQLite loss. Cross-attachment AND and reversed literal phrase do not match.
Fresh anti-replay task IDs differ across recovered and explicitly reset
projections; stale prior tasks are rejected. Default `dav-recover-all
--execute` automatically attempts up to sixteen 4MiB plaintext steps;
`--plaintext-steps 0` leaves explicit pending, 1–128 is a bounded user choice.
Fresh default recovered 6,356,992 new bytes across three steps; an interrupted
one-step run followed by a new process recovered 1,081,344 + 5,275,648 bytes,
exact same total without resetting completed derived coverage. Source hashes
and exact unit.meta/head remain unchanged. Normal reconciliation preserves
unchanged source continuations; structural derived integrity failure may
trigger an explicit authority-derived full rebuild instead of retaining
corrupt rows. See （external validation archive）

The exact optimized native V23 SHA c0ed9e7b… also passed the full 199-process real WsgiDAV functional acceptance (18.026s), exact same source/query oracle and SQLite-loss recovery. Functional timings were not a controlled debug-vs-release performance comparison.
