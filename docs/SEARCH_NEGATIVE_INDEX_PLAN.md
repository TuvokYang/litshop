# 搜索无命中快路径：保守证明与下一轮验收

**状态：仅设计/源码审计，尚未实现、编译或测量。** 目标是在大型库的无命中查询中避免最后的全量 `instr` 扫描，同时严格保持当前查询结果、排序、分页和错误行为；不能以牺牲召回率换取 10×。

## 1. 现有行为（以当前 Core 源码为准）

审计 `crates/litshop-core/src/index.rs` 的 `query_terms`、`facets_clause`、`search_rows`、`choose_rows`、`bounded_search`、`PreparedDoc` 与 schema 5：

- `query_terms` 按 Unicode 空白切词，原输入最多 4096 UTF-8 字节、32 terms，不做分词、NFC 或模糊扩展。空查询是原有列表/元数据显示入口。
- `search_docs.folded` 由 **完整原始 body 的 Rust `String::to_lowercase()`** 生成。最终 literal 查询对 **每个完整 term 的 `to_lowercase()`** 使用参数绑定 `instr(d.folded, ?) > 0`，所有 term 必须命中同一个 `search_docs` 行，而非在同一文献的不同笔记/页中凑齐。
- `search_fts` 和 `search_trigram` 现在索引的是原始 `body`，不是 `folded`。普通 FTS 用 unicode61/remove_diacritics 2；trigram 用默认 tokenizer。每个 term 被安全引用，然后 AND。无 pending 时，普通条件（未命中当前 CJK 范围检测且存在 alphanumeric）先查词 FTS；有结果即返回。否则所有原 term 至少 3 Unicode scalars 时查 trigram；有结果即返回。两者都无结果才走 literal。FTS 的正结果**不是** literal 的超集，现有语义也不是三种模式结果的并集。
- `bounded_search` 的后续页先做**无 cursor 的全局模式探测**（首屏可重用 limit+1 结果，后页探测 limit 1），再按标题 NOCASE + ID keyset 分页。不能因为某个 cursor 后无 FTS 行而切换到 literal。
- Facets 是同一 item 的 tag/collection/creator 精确折叠匹配（`trim().to_lowercase()`），最多 64 筛选项；kind、cursor 与 LIMIT 进一步缩小结果。Advanced hits 的 FTS 分支有 BM25 排序，literal 分支按标题/ID/kind/source 排序及原始正文 snippet/anchor。
- `index_generation.pending > 0` 时现有搜索只对已投影的 `search_docs` 做 literal；尚未抽取的全文不是当前 projection 的一部分，不能把部分结果宣称为全库完整。

**不安全捷径：** “FTS 无命中”不等于 literal 无命中。普通 token 可错过词内子串，短词不可用 trigram，原始 body 的 SQLite tokenizer 与 Rust 完整 lowercase 不同；即使输入纯 ASCII，也可能命中由非 ASCII 字符折叠成的 ASCII 子串。例：正文含 Kelvin sign K、İ（Rust lower 为 i + 组合点）、希腊 sigma 的上下文变化、非 ASCII 标点及 CJK。不能根据输入 ASCII 或 tokenizer 的 case-insensitive 宣称安全。也不能将普通/trigram 空结果来重定义本来就有的 literal 回退。

## 2. 推荐的最小安全实现：全库 folded 字节 gram 否定证书

加一个**只做否定判定**的 derived certificate，不做新的命中搜索后端。设每个当前可检索行的 UTF-8 字节序列为 `D = d.folded.as_bytes()`，每个 term 的精确折叠为 `T = term.to_lowercase().as_bytes()`。对于长度 n=1、2、3，证书保证包含每个当前 `D` 的全部连续 n 字节窗口；允许多余 bit，但绝不允许缺 bit。

**证明：** 任一 literal 满足行要求 SQL `instr(d.folded,T)>0` 对每个 term 成立。审计本工程实际依赖的 bundled libsqlite3-sys 0.30.1 SQLite amalgamation `instrFunc`：对 TEXT 用 `sqlite3_value_text/bytes` 和 `memcmp` 精确比较字节（按 UTF-8 字符边界移动；NUL 也由显式字节长度处理），没有 collation 或大小写归一化。故任何正匹配必含完整 T 的字节序列，因而必含 T 的每个连续 n 字节窗口。若一个 term 的任一必需 gram 在覆盖所有当前 D 的证书中为 0，则不存在这样的行，AND 查询无 literal 命中。Facets、kind、cursor、limit 只能缩小集合，所以结论不变。反之所有 bit 为 1 **不证明**有结果，必须走原 literal SQL。

- 对 T 长度 ≥3 字节，取连续 3 字节窗口；可以只测试一个确定性有界子集，错过快路径没关系，错误返回空集不行。长度 1/2 字节用独立 1/2-gram bitset（若首轮省略，必须直接回退，不能从 trigram absence 推断短词 absence）。一个 CJK 字通常已有 3 UTF-8 字节，两个 CJK 字也可使用 byte gram，**无需 SQLite trigram 支持 1–2 Unicode scalars**。
- 对 Unicode lower expansion/context，必须直接使用持久 `folded` 和本次完整 term 的同一 Rust lowercase，不能逐字符 lower、ASCII lower、SQLite lower、Unicode normalization 或重新分词。字节窗口可以跨字符边界或覆盖组合点，没有歧义：它只是精确字节子串存在的必要条件。
- 标点、数字、emoji、NUL、短 ASCII 和多词按完全相同的必要条件处理。空 term（正常 split 不产生）/空查询不启用证书。
- 只在原有 FTS/trigram 探测确实无结果、且**正要进入 literal fallback**时启用。不更改正结果、排序、摘要、offset 或 snippet；特别是后续页有全局 FTS/trigram mode 时，cursor 用尽仍返回该 mode 的空页。
- 快路径也必须进行现有 `facets_clause` 校验和 cursor UUID 校验（抽取纯校验 helper 或调用相同 builder），避免非法查询从原来的 error 偷变成空结果。

### 物理设计与增量更新

用精确的紧凑全局位集合，而不是每个文献的 sidecar 或全库 CAS：1-byte space 32 B；2-byte space 8192 B；3-byte space 2 MiB。3-byte 按首字节切成 256 个 8 KiB BLOB blocks，键为 (n,prefix)，另有证书状态 (format_version, covered_generation, ready)。预建全部 blocks，包括全零块；缺行、错误长度、未知格式、checksum 不符或状态不就绪一律回退（不能当零块）。每块带 SHA-256 防止意外写坏位图；读时验证抽中的块，按 prefix 合并查询，避免加载整个 2 MiB。查询只需任一已验证的必要 bit 为 0 即可返回空集。保守地限定检查窗口数，调优只影响快路径命中率。

**维持的是 monotone superset，而非精确 refcount：** 删除/替换旧 row 不清位，只 OR 新的 `PreparedDoc.folded`。因此删除不可能漏结果，也无需 per-doc refcounts；delete-heavy 库会积累假阳性，定期显式重建可恢复选择性。避免每条文献修改重写整个 2 MiB BLOB；每个写事务只写变化 blocks、批量合并内存 OR。若一个 bit 已设置不写盘。首轮测量 build 和 WAL 放大，过大则保持证书未就绪/禁用，不拖累正常 CRUD。

必须覆盖 **所有 search_docs INSERT**，不只是 FTS flush（后者只有 complete rows）：
1. `insert_prepared_docs`（通常/交互修改及 metadata-ready rows），包括删除旧 projection 后重新插入；
2. `NewProjectionBatch::flush`（RELATIONAL_BATCH 可选多行写入路径）；
3. `complete_prepared_projection` 复用旧 metadata row（已覆盖，断言 exact folded 相同），新增 docs 走 1；fallback 完整替换也走 1；
4. `refresh_internal(force)` / recovery / in-memory index 同样遵守；强制全重建可在同一事务清位后重建；部分刷新/删除旧 unit 或损坏隔离**不清位**；
5. page-text/OCR/metadata 编辑等经 projection 写入的正文不得绕开。
建议显式 `NegativeGramAccumulator` 在每次插入时消费**实际写入的 folded bytes**，而不是再次生成 folded 或只从 manifest/attachment 抽取。若任何写入路径无法接入、证书损坏、升级不完整，则将 ready=0 与 projection 的同次事务提交，查询回原法。不要吞掉真正 SQLite I/O/corruption 错误或标记部分构建为完整。

## 3. Generation、事务、schema 安全门

- 默认启用条件：schema 已知、ready、证书 generation 与 **同一读快照**的 index_generation.generation 完全相同、dirty=0、pending=0（有 blocked/warnings 时也保守禁用）；命中查询保持现有状态呈现。
- **WAL 并发要固定查询快照**。现在模式探测与各 SQL 是多条语句，read-only reader 可在期间观察另一次 commit。实现时使用短 read transaction（同一 `Connection`，如果已有 transaction 则使用当前，不重复 BEGIN），覆盖 generation 读取、原 FTS/trigram 探测、证书验证与必要时 literal SQL。至少证书状态、block 读取和被证明的 projection 必须同一 snapshot。禁止从上一 generation 内存缓存读取否定结论后，对下一 generation 的正文返回空。Ready/dirty 状态与 projection 修改及 bit OR 在**同一个 SQLite 写事务**提交；源 mutation dirty intent、SQLite COMMIT、clean marker 顺序保持不变。回滚、重建、crash、generation 切换不得继续使用旧证书。
- 推荐 schema 6 additive migration：当前 open_db 对任意版本差异会重建所有 derived 表，下一轮对 v5→6 单独建 certificate 表 + ready=0，保留原有 FTS/折叠行及 source generation。随后在同一 SQLite snapshot/写事务扫描 `SELECT folded FROM search_docs` 建完整位集合，设置匹配当时 generation 的 ready。无需重新哈希/解包权威文献，也无需重建原有两个 FTS（若 metadata/index corruption 或 schema 未知则用现有安全 rebuild）。构建中/失败时保持原查询；readonly v5 可沿既有 fallback 构建内存或禁用新捷径，不能伪造 ready。
- 初版对 metadata-ready pending>0 直接禁用。若将来优化 pending 查询，必须证明位图覆盖**全部当前可见搜索行**（complete 和 incomplete metadata），并仍显示 pending/incomplete；不能据此声称未索引的 PDF/笔记无命中。构建 completion 最终事务才令证书与新 generation 一致。
- `verify_index` 扩展：从所有当前 `search_docs.folded` 重算实际 gram 集合，验证实际 bits ⊆ 证书，检查块长度、checksum、generation。旧删除 bit 合法。显式验证出现缺 bit：证书不可用、触发派生重建，不返回假空。正常查询无需全扫描验证；其完整性由同事务写入/ready 机制保障，块校验处理物理意外损坏。

## 4. 差分测试与实际 10× 验收

保留可强制禁用证书的开关作为 oracle（原 `choose_rows`/bounded_search 路径）。同一 SQLite fixture、同一 snapshot，逐结果比较 ID、source/kind/page、顺序、revision、anchor/snippet、cursor/next；任何旧路径正结果均不得漏。记录 **实际触发证书的每个 no-hit** 并在测试中强制执行原 literal SQL，断言确实为空。测试不应只比较命中数。

- ASCII 1/2/3+、词内子串、FTS positive 但 literal 不同、CJK 1/2/3+、日文/韩文、补充平面、组合码点/İ/K/Greek sigma/emoji、标点/引号/AND 字面量、NUL、Unicode 空白分词、多词同一行/分散多行、多份重复源；生成随机合法 Unicode folded 正例（直接从正文抽 substring 生成 query）及阴性，覆盖任意 gram 边界、lowercase expansion/context。实际 bundled SQLite 调用与 Rust bytes property 两层。
- 同一 item 不同 source 的多 term，facet/kind 特定过滤/不可能过滤、非法 65 筛选项/空或过长 facet、非法 cursor、global FTS positive 而后续页 exhausted、literal 多页、空库/空查询/limit+1 边界。
- 完整/metadata-ready pending、completion、交互笔记/批注/新 PDF 页/OCR、批量写入两种模式、软删/恢复/历史合并/同步、force rebuild、v5→6 additive、损坏 SQLite/块缺失/错误 checksum/证书 generation 不一致、回滚/进程中断、WAL reader/writer 交错（读 snapshot 内 no-hit 不能漏后续可见行）。模拟缺 bit 并运行完整 verify，证明 fail closed。
- actual 10k/100k（相同含多语言、短词、真实 PDF 文本量的 fixture）分别测 cold/warm 首次和重复**从未查过**的无命中 term，常见 gram 组成但不存在的词、1/2 CJK、punctuation、多词、有 facet、后页；记录 p50/p95、SQLite 打开 vs query、本地 full fallback 比例、证书检验/SQL 时间、写入/重建与磁盘/WAL 开销。按相同 Linux/Windows 实测环境、同样查询和 corpus 验证结果；至少实际 no-hit workload 10× 才称达到，不能拿只返回空集的错误实现或热缓存代替。Zotero 对照另需可比真实 Windows corpus。

**局限与可验证后续：** 全局 bitset 是必要条件，不是完备的无命中判定。大型库若多数 gram 已出现，可能常回退；不能承诺所有空查询 10×。若实测不足，可用同样严格语义的**有限 gram postings**：选择固定确定性 gram 子集（如 hash 分桶，写入时对选中 gram 完整索引所有包含该 gram 的 doc rowid），literal 查询只有在 T 包含已完整覆盖的选中 gram 时使用其候选 rowids，再执行原有全部 `instr(d.folded,?)`、facets/排序/pagination；没有适用 gram 或覆盖证书无效则回退。可从 generation-keyed 精确 negative query cache 加速重复查询（第一次仍用原 oracle），不能将这些局部优化冒充无损普适检索。现阶段拒绝任何仅以现有 FTS/trigram no-hit 推断 literal no-hit 的捷径。

## Wave7 实施与保守启用状态

已实现 schema 6 的 additive migration、1/2/3-byte exact global bitset blocks、
block SHA、generation/ready/dirty/pending/warnings 门、写事务内 OR、INSERT/UPDATE
trigger 独立失效和插入计数覆盖检查、读事务固定 snapshot、完整 verify 的实际 gram
子集测试。首次未覆盖/计数不匹配时从当前实际 folded rows 重建，不伪造完整证书。
只有当原有模式选择正要执行 literal fallback 时，且实际检查的完整有效 block
含必要的 0 bit，才跳过扫描；未检查的 block 不参与该证明，检查中的 block 缺失或
损坏则回退。已有正结果、facets/cursor 校验、排序、snippet 和分页模式不变。

官方 Core 定向测试 4/4 通过（随机 Unicode + ASCII/CJK/标点/多 term/短词差分，
exact DTO/错误、v5 additive、pending completion、delete/rebuild/rollback、
corrupt/missing bit、WAL writer/reader）。实际 native 10k 同一投影 A/B 完整结果一致，
多数新无命中查询大幅加速，但多词/常见 gram 组合不一定 10×；写入样本显示明显开销，
因此 **默认 OFF**，LIT_INDEX_NEGATIVE=1 显式启用。启用需在正常 writer open 时从
现有完整 projection 建证书；关闭后写入使旧证书失效，重新启用需重新 open/rebuild。
当前不是所有查询、所有工作负载或真实 Zotero/Windows 的普适 10× 实现。
具体原始 JSON、实际 cold/write/no-hit 时间及资源限制见
（external validation archive）
