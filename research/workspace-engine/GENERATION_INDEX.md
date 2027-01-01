# WTE 持久 generation-root 索引研究

状态：独立研究，不入 dev、不接入真实文件操作或 MXC。不改变 WorkspaceOperationBackend/PreparedExisting/共享 JournalPort；这只是**现有操作日志的可重建 path-head 物化索引**，不是第二个事务、文件抽象或存储系统。

## 从每个 actor O(N) 到 touched-key 路径复制

现有 Engine::begin 会验证全部 protected heads，View 按值复制 std::map；每个新视图 O(N) metadata 检查及内存，上一阶段“零依赖内容拷贝”不等于零元数据、进程内存或实际吞吐。新模型使用持久 AVL 树（未来生产可替换为持久 B-tree/radix 页）：

- Root = immutable path-head tree + exact generation。节点使用已通过 host 路径规范化/身份核验的 opaque path ID；head 含 immutable version reference、最近一次实际路径 revision、exact physical stamp（纯 proof 是 token）。不存在的已跟踪 tombstone 仍保留 revision，不可与从未跟踪的名字混淆。
- Actor Begin 仅 pin 同一不可变 root，无复制或遍历树；actor 私有 overlay/实际 observed point reads/dirty writes 独立。已验证的普通路径 lookup O(log N)，单次改变 path-copy O(log N) 个 AVL 节点，保持未触及子树身份。多个变更按一个现有事务提交，touched-node 量级 O(t log N)，不是复制整棵树。不共享任何可写真实依赖 inode。
- 严格验证的 durable terminal 才使新 generation/root 可见。Prepare 只是 exact head/dependency preview；旧 actor root 仍可以稳定读取原版本，但不能据此覆盖新的正式 head。经明确审查的 typed disjoint rebase 需要所有已观察/写入 path 的完整旧 head（含 revision，即使版本号 ABA 也不同）仍匹配当前。只要 same-key/读依赖/旧 revision/unknown actor 或 recovery 状态不符即拒绝。未知 native/range read set 和 PreparedExisting 新纳入的既有文件，均保持 exact base，不凭索引猜测跨代授权。
- 新 ordinary output 的生成没有 protected delta，因此不写索引；首次明确的 later edit/delete/rename 由 PreparedExisting 提供真实 prior-before 和 after 引用，且旧 ledger head 确为 absent，终态才建立保护 head。No-op 与仅对话事件不增加 generation。Undo/Redo 复用现有 journal 终态 delta，而不是重跑 producer 或创建另一种索引撤销机制。

## 如何接入原有 journal（未实现生产持久化）

| 共享 journal 的权威记录 | 派生索引作用 |
|---|---|
| Init（原路径与版本） | 建立初始 balanced root、已有版本历史引用 |
| Prepared / PreparedRebase / PreparedNative / PreparedExisting | 尚不发布 root；验证同一 operation、actor、base generation、完整 before/after 和范围；所有待提交版本由现有 recovery/pending pin 保留 |
| Committed / CommittedWithStaging（原实际物理 stamp） | 仅在对应 Prepare 及全部原 receipt 核验后按相同 delta 更新 touched nodes，发布 exact next generation；保留 prior/after 历史引用。PreparedExisting 允许 unknown ledger head 但有经过审查的既有 before，不能伪造历史创建 |
| Undo/Redo 的正常终态 | 完全同一索引 delta 机制、最新 path revision；原历史关系仍归 journal |
| Checkpoint/未提交/冲突/取消 | 无文件 delta、root 不变；失败不能把预览 root 当成功 |
| Reopen | 从已校验的终态重新投影；已有 recovery_required 仍冻结文件发布，不自行重做操作 |

推荐将派生 B-tree page/root（opaque node_id、key、head/version、children、height；root 的 journal committed generation + exact head sequence/digest）纳入原 SQLite journal DB 中同一个确认事务，或在提交后的可重建索引更新事务里严格 CAS 到当前确认 journal head；只在一致时可用。索引故障不逆转已确认文件操作，也不让损坏索引作为权限/修改的证据；暂停依赖索引的新写入、重放经验证的 journal 重建。有 prepared/recovery 未决记录时不准新 publish。不能以另一个 WAL/JSON 运行状态作为权威。

实际多进程 pin：读者持 opaque generation/root token、host writer/lease epoch 和受约束活跃引用，使用短 SQLite 查询读 immutable pages，避免每个长期 agent 持一个 SQLite read transaction 把 WAL 永远钉住。新 root 仅新增 touched pages；旧 root/page GC 需确切未引用证据。进程退出/失联时，不能只根据文件名或旧 TTL 猜 pin 已消失，需实际 lease/process 终态和 durable 恢复检查。当前 shared_ptr 只证明**同一进程**引用语义，不证明磁盘页布局、跨进程 pin 或 WAL 性能。

路径身份、实际 read list/通配/目录 membership 的 phantom 冲突仍须 host 证明；未来范围读取需要明确父目录 revision 和范围 witness，否则 strict generation。真实 live workspace 不受合作 writer 控制时，index CAS 不代表物理文件未变；必须继续验证 exact FD/HANDLE/bytes，发现外部漂移、非选定既有路径冲突或未证明的写句柄就拒绝。只有在 immutable lower 本身已证明物理不可修改时，读它可免每个 actor 重新扫描完整文件树；不能由于索引更快就删除现有外部修改 fencing。未知 native exec 仍需 sealed complete selected baseline 及真实 whole-process quiescence，当前 MXC 未准入。

## GC 与容量独立核算

- Immutable **index node** 与受保护 **文件 version bytes** 是两类引用。旧 root 不再活跃/缓存可释放其独有节点；历史操作仍保留完整前后像和 tombstone lineage，可由 journal 重建历史索引。不能因为旧 root 被释放就删除文件版本。
- 永久引用是 Init 和 durable journal 全部 before/after（包括 PreparedExisting 与恢复、Undo/Redo）；另外 pin active roots、prepared/staging、临时 draft。显式 GC 遍历 root union 时按 immutable node identity 去重；只有确证来源的私有未引用草稿或已有 terminal staging receipt 可以回收；unknown orphan/不明确活跃 pin 均保留。不遍历或清理正式 .venv/node_modules 和普通成果。
- GC 全图遍历是在明确维护阶段，而不是每次 Begin/更新；未来量化缓存/引用索引的空间、代数 retention、WAL/数据库增长和恢复开销。Logical byte 统计、clone 后物理分配、实际可用空间和 reserved capacity 分开；不可把本次 metadata node count 写成节省相同磁盘字节。

## 本次实际验证（不是生产性能）

新增 standalone C++20 wte_generation_index.hpp / wte_generation_index_test.cpp。没有文件操作、路径输入、外部命令、SQLite 重复日志或 MXC；纯 in-memory model 模拟已验证的现有 terminal receipt 投影，实际早先 binary/SQLite journal/recovery 测试保持独立、不声称此索引已写入那套 DB。严格 GCC C++20 -O1 -Wall -Wextra -Wpedantic -Werror，6/6 PASS：

| 试验 | 实际观测 |
|---|---|
| 初始 20,000 个 protected path heads；多个 actor Begin | 20,000 balanced immutable nodes，height=15；Begin **0 个新 index node / 0 次 point lookup**（不表示 actor 所有内存分配为零） |
| 一个 key 实际终态更新 | 14 个复制节点，原 actor root 的旧值不变；prepare 不发布 root，改过的 terminal 拒绝 |
| 一个事务 31 个独立 touched keys | 414 个复制节点，只增加一次 generation；其他 path 不变，AVL 平衡检查通过 |
| 两个 concurrent immutable base actor、rebase | disjoint exact 读写通过；same-key、read-dependency、ABA、未知 native、旧 PreparedExisting 复审拒绝 |
| Ordinary output / later existing / reversal | 最初不跟踪，不新增 root；后来显式修改保留 prior-before/after；delete 后 tombstone revision 保留，正常 reversal 恢复引用 |
| 引用/重建 | active roots 的 shared nodes 去重；释放 pins 后回收 293 个 obsolete **index** nodes，journal 历史文件 version refs 全保留；仅一份有证据弃用草稿可收，unknown 普通对象不猜删除。同一模拟 terminal 序列重建派生 root，拒绝旧/重复/foreign owner 提案 |

复制节点数是算法计数，不是磁盘写入、wall time、RSS 或产品吞吐。初始排序路径 ID 已由 host 检查，现有物理 scope/file metadata fencing 不被替代；未知 exec/范围读集只支持严格 generation。后续需接入同一真实 SQLite terminal CAS、持久 B-tree page/replay/跨进程 pin epoch 与可达性证据，验证实机故障与百万文件 metadata benchmark，再考虑生产 worktree wrapper。不另加第二套操作 API。没有变更 dev、安装依赖、native mounts 或启动 MXC。

## 派生 checkpoint 持久缓存实验

新增 `wte_generation_checkpoint.hpp` 和独立 `wte_generation_checkpoint_test.cpp`。在同一 `GenerationIndex` 终态投影上附加可丢弃的读加速缓存，而非新的 operation journal。实际写入私有新建临时目录里的一个规范 little-endian 二进制快照（路径 ID、版本引用、revision/stamp，按 key 升序；含格式、journal ID、完整 prefix seal、frame sequence、generation、last committed operation、行数）；**不保存文件内容，不保存历史权限或任务授予，不复制 journal 或 undo/redo 事件**。本次使用完整排序 heads 重建平衡 AVL root，checkpoint 仍为 O(N) bytes/读写，不是持久 touched-page 增量 B-tree；日常 path-copy 模型不变。

缓存必须有同一可信 journal owner 读取时独立核验的 exact prefix witness（研究/journal identity、全 journal frame sequence/内容摘要、generation、最后 operation ID、在确认终态后计算并独立绑定的 checkpoint SHA-256）。仅凭缓存头自身的摘要、mtime、generation、最后 operation ID 或文件存在均不够：无可信 witness 时一律走冷重放。历史 version references、未决操作、durable process/draft pins 从权威 journal/lease 重新取得，**不从缓存取得**。试验的 independent witness 在父进程测试夹具内存中，从先前已确认的模拟 journal facts 计算，不是一个新增的磁盘授权文件；尚未把这一绑定写进真实 SQLite journal 或验证进程重启后的真实可信 root/page witness。此前真实 Engine SQLite/binary recovery 测试保持独立。本次 fixture 也验证对当前模拟 journal prefix 的独立内容核验；不能把它当作真实 journal 已完成身份认证。

- 生产建议：由同一 writer 事务提交 derived root/page digest 与完整确认 journal head 的 CAS，或在 terminal commit 后独立缓存更新事务严格比较原 authority head；必须有可核验的承诺关系。可缺失/损坏的加速表不是第二权威。若生产 authority 无法证明独立绑定，就完全不使用持久缓存，冷重放。权威记录损坏时停止，不能靠旧缓存隐藏或自行截尾。若有已 durable Prepare 未完成，依旧由现有 recovery fencing 禁止新发表/GC，缓存只可读已确认投影。
- 恢复先判断可信 journal prefix/head，包括所有非文件事件序号；同为 generation 0 或同一 generation 亦可能不是同一 stream。检查 bounded payload SHA-256、格式、完整长度、排序唯一 keys、revision/tombstone、version 是否属已核验的历史保留集合。仅在匹配时重建 balanced root，再投影已核验的后续 terminal；cache miss/无法投影后缀时从 authoritative Init 重放，从 Init 仍不能投影则失败。完整 journal 真正的 physical receipt / owner / version bytes 检查保持原有权威逻辑，不能用这个 codec 替换。
- GC 同时看永久 durable before/after refs、当前 root、活跃进程 root/独立保存的进程 pins、durable prepared 与 saved drafts。确切可用的 pin inventory 缺失（包括不明进程死亡、未决 recovery、失效 writer lease）时，任何草稿清理候选都保持未确定、**禁止回收**。缓存本身不建立历史引用也不解除任何 durable pin；未知 orphan 永不猜测清理。旧 index root/page 回收与永久版本文件 bytes 分开，不删除普通成果/依赖树。

实际严格 GCC C++20 `-O1 -Wall -Wextra -Wpedantic -Werror`：**5/5** checkpoint 场景和上一版 persistent index **6/6** 回归通过。

| 试验 | 实测 |
|---|---|
| 512 初始 heads，128 次历史单键变更，再纳入一个此前 ordinary 的既有文件、删除；保存 checkpoint 后两条 verified terminal（恢复/新修改） | 16,566 字节缓存；冷 replay 累计创建 1,651 index nodes，cache + tail 532 nodes；全部当前 heads、tombstone/restore 及完整历史 refs 一致。仅是算法分配计数，未测磁盘吞吐、端到端延时或 RSS |
| 私有新文件写入、fsync + rename + 目录 fsync；子进程只写入 partial staging 后 `_exit(77)` | 已发表 cache 保留；实际覆盖成截断 cache、单字节损坏和额外尾字节均拒绝，冷重放结果一致。不是断电、内核崩溃或生产路径安全验收 |
| 缺 independent digest/witness、错 journal、sequence、prefix seal、operation ID；旧 witness 对变化的模拟 journal prefix | 全部拒绝缓存；不允许从 cache 自称的 hash 建立信任 |
| 已绑定但结构非法的 payload、缺权威保留版本、无效 terminal suffix | 前两项安全 cache miss；无效 authority suffix 在冷重放仍失败，不靠 cache 继续 |
| GC | 历史、当前、process、prepare、saved draft pins 都保留；只有确证私有弃用草稿可候选；pin inventory 不完整则连该候选也保留 |

本次保存实际派生 cache 文件，但**只模拟权威 journal 确认流和独立 witness**，不表示真实 SQLite root pages 已接入、已实现生产冷启动加速或跨进程 pin 持久化。真实多进程 owner/pin fencing、完整 journal 认证、同 DB page/root 原子提交、旧页回收、磁盘失效和 cold-start wall time 是后续独立验收，不加入 dev，不调用 MXC、不生成工作区 overlay、无外部文件路径输入。

## 同一个真实 SQLite journal 内的派生 Merkle 页试验

后续新增 `wte_sqlite_index_pages.inc`，通过已有 `SqliteJournal`、`Engine` 和 `--index-pages-sqlite` 入口，在其**原有私有 journal.sqlite3** 中实际运行可选派生页事务。默认 Engine 仍完整从原 Init/Prepared/Committed/Event replay，文件操作、前后像、恢复、撤销和 GC 一律走原 authority；不会从派生页加载真实工作区、不会用缓存授予作用域或删除文件。没有额外数据库、运行状态 journal 或新文件操作 API。这些 hash 页只是内部**索引元数据**，不是文学资料或 workspace 大文件的 CAS 分块存储。

### 确切承诺与写入边界

- `NodeHash = SHA-256(domain="wte:index:node:v1" || canonical(relative path ID/string, version ref or 0, last path revision, complete exact optional Stamp, left child hash, right child hash, subtree count))`。每字段用既有 `Wire` 的 bounded little-endian 长度编码，空树域分离。当前夹具使用已验证完整 Linux `Stamp`（dev、ino、mode、size、mtime、ctime），不是之前纯模型的 token；生产应使用平台稳定规范 identity/stamp 和 schema/normalization version。真实 version descriptors/bytes 仍只归原 authority。
- `derived_index_pages(hash PK, payload)` 不可变，重复 hash 只复用完全相同 payload，冲突/损坏立即拒绝缓存；`derived_index_roots(seq PK, generation, pending, last_operation, logical_bytes, prefix_digest, root_hash)` 只标记特定已确认 head。Prefix commitment 采用 domain + 本机 DB dev/ino + exact `SqlState` + 所有原 frame 的序号和 SHA-256(payload)，包括没有文件变化的事件；不同 journal、恢复后的 identity/格式变化或完整 sequence 变化都必须重新核验，不能只比 generation。当前逐条完整计算 prefix，并依旧使用原 Engine replay 验证真实 journal/operation semantics 和 version descriptors。
- 现有 owner 独占 flock、DB identity/data_version、Engine 未决状态和全部现行 head 的 physical source fence 保持；在 terminal 已成功确认后，开启可选 `BEGIN IMMEDIATE` 事务，再比较 `journal_state` 全字段及当前 data_version；插入未有的 immutable pages，根记录通过 `INSERT ... SELECT ... FROM journal_state WHERE` 全字段 exact CAS。同一事务核验 root 与所有期待的 page payload，WAL/FULL COMMIT + 原私有目录同步。**不 UPDATE authoritative journal_state，不追加 frames、versions 或虚假 terminal**。缓存写失败或终止不倒推原已确认 operation 失败。没有自动保留空并行窗口、未知 writer、待恢复状态或错误物理源的结果。
- Root/page 表自身提供的 digest 不足以建立 trust。此试验从当前实际 authority replay 的完整 heads **独立重算** expected root/pages，核对 prefix、root 及每个 payload；缓存损坏只是一条 cache miss，绝不能绕过 journal/实体源核验。表中的 prefix digest 与 root hash 同库并不是对任意恶意同权限 DB 改写的认证。生产若要从旧 checkpoint 真正加速 cold replay，需在**原 authority 的可信确认路径**对同一确定性 Merkle root、精确前缀、scope/schema/version 形成独立可验证绑定（例如原 terminal record 所支持的版本化可选 commitment，或可信验证器保存认证承诺）。若没有可信绑定、格式不兼容、root/page 不完整或后续确认链不匹配，冷 replay；权威自身损坏则停止，不以缓存修复日志。绝不把 cache-only row 当权限、文件存在、成功 terminal、version GC 或已恢复证明。

### 实际验收与限制

链接既有项目锁定 SQLite **3.46.0**（本机已有静态库与头，不下载或复制入仓库），严格 GCC C++20 `-O1 -Wall -Wextra -Wpedantic -Werror`，真实同一 `Engine` 新增测试 **4/4 PASS**，原 SQLite recovery **15/15 PASS**：

| 试验 | 实测 |
|---|---|
| 31 个受保护的普通小文件初始化、真实 typed 单叶文件修改/terminal 后派生缓存事务 | 初次新增 31 个 page rows，单叶修改新增 **5** 页，原页不重写；同一根重复保存新增 0 页。实际 authority `frames=3`、`versions=32` 不受缓存操作改变 |
| 实际不产生文件变化的 conversation/checkpoint 事件 | generation 不变、frame sequence 增加；旧根按完整 state CAS 拒绝，新 root 关联无需增加页 |
| 子进程真实完成第二个文件 terminal，然后在派生页/根 SQL 插入后、cache COMMIT 前 `_exit(77)` | 新进程从原 journal 恢复已确认文件，generation=2，无待恢复；旧派生页数/根数保持，旧缓存不冒充最新状态；独立缓存重试新增 5 页并核验成功。不会重新执行 producer。这不是断电/文件系统崩溃 |
| 实际 SQLite 中仅破坏当前派生根页 payload；重新打开 | 缓存拒绝、重新发布损坏 immutable row 也拒绝；原 journal 正常打开、确切旧操作 undo 不覆盖后续独立提交；普通成果保留，原 GC 不因缓存丢失任何历史版本 |

注意本次重算 balanced tree 的全量 map（O(N) heads/hash）并完整计算 prefix，验证现有页的 payload；**仅证明实际 SQLite 中 immutable 页的增量写入/共享语义**，不是 O(log N) 端到端写入、已做 B-tree pages、真实 cold-start 优化或性能测量。此前 pure persistent AVL 的 path-copy 与此真实 SQLite cache 尚未融合。插入/删除改变排序平衡树形可能重写大量节点；需下一阶段由持久 AVL/radix tree 的实际变化路径生成新 node hashes/pages，确定性旋转、稳定 key/path identities、page 编码和 immutable node reuse，不能把本次固定长度点更新直接外推百万文件。

### 安全迁移及回收验收矩阵（尚未实现）

| 机制 | 生产最小要求 |
|---|---|
| Commit | 仅原已审核 operation 终态可从 verified prior root + authenticated exact path/revision changes 构造新 root；不能把派生 store 中的 heads 作为原权限或前像证据。持久 root/页与原确认路径 exact CAS；缓存可用性不能使已持久 terminal 被误报失败。旧格式兼容缺承诺的冷 replay，不回改旧历史。 |
| Reopen | 原 authority 先核验完整 head / pending / scope / trustworthy commitment，再 lazily verify 页 hash + schema/ordered key interval/height/count/children/duplicate/cycle/depth bounds。页读取失败停止使用缓存、回退同一已核验 journal；不能靠 cache 获取新权限，也不能跳过 physical FD/HANDLE/bytes verification。需要实测一致快照（短 reader transaction）及崩溃恢复、真实恶意/损坏数据处理。 |
| Multi-agent pin | 独立 durable host lease generation/owner epoch + actor root pin + prepared/staging + saved draft refs。持有旧 root 可读，写入必须 CAS exact path/revision or strict base。未知进程、host recovery、未完成 writer/pin fence 保留全部候选，不能只用 TTL。 |
| Metadata page GC | 当前已确认 root、所有活跃且确切 durable pin/prepare/draft roots、保留的历史缓存 roots 从 immutable child edges 求 union；缓存可随时重建，永久历史文件版本另有原权威 before/after refs。仅对已知私有 derived page IDs 实施候选标记，与 journal head + pin inventory epoch CAS 同事务分批删除；有 corruption、unknown reachability、noncooperative process 或读者 lease 未证明，不删。跨进程旧 reader 必须真实 pin 或通过短 SQLite snapshot 安全终止；不无限钉住 WAL。此试验**没有实现派生页删除**，也不改原 version collection；不会清理普通文件或依赖树。 |
| Performance | 测 changed pages/actual SQLite/WAL bytes + metadata/RSS + disk reserve/VM-crash、100k/1m heads 和并发 pin/GC 成本，不能将 5/31 page row count 宣称为总 I/O、产品延时或空间节省倍数。 |

此阶段保留独立研究 branch；不加入 dev，不建立真实 overlay，不调用 MXC、特权或外部任意程序。Windows/macOS 生产行为仍未验收。

## Durable pin 生命周期与仅派生页 GC（真实 SQLite 后续夹具）

新增 `--index-pins-sqlite`：仍使用现有真实 `Engine/SqliteJournal` 的同一私有 SQLite DB、writer flock、原 terminal/recovery、原 immutable version store 和 cache-only pages/roots。在派生索引表旁增加 `derived_pin_state(epoch)` 和 `derived_root_pins(pin_id, kind, root_seq, root_hash)`，区分 process、reader、saved draft、history。创建/释放必须由明确 owner 生命周期动作、当前原 authority state 和 pin inventory epoch + exact row CAS 完成，**进程退出本身不自动删除持久 pin**。GC 也消费维护 epoch；并未新增 operation/event 或写入版本数据。

维护证明：host 从已核验的实际 Engine heads 捕获独立 root witness（exact old `SqlState`、同一 DB 的真实前缀 digest 和完整 expected Merkle page set），不从缓存反向采用信任。当前 proof 将这些小 witness 和可信 pin inventory 保留在测试 owner 内存，受控子进程故障后仍由该 owner 核验。**不是生产跨 host 可靠 pin inventory 或 lease 凭证**；缺失独立 witness、真实 owner 重启无法证明进程/reader/draft/旧 root、pending recovery 等都禁止 GC。现阶段 release 参数中的 bool 只是夹具对 exact `waitpid` / reader COMMIT / owner draft release 事件的明确建模，不可作为产品授权 API，禁用 TTL 猜测/PID 名称匹配。

每次 GC 在同一 writer 锁的 `BEGIN IMMEDIATE` 中比较 `journal_state` 所有字段、DB data_version、完整 pin rows 与 epoch，要求完整 root witness inventory 和实际当前 Engine root 一致。历史 witness 的真实 frame prefix 按其 seq 核对；每个独立 root 内页 hash、完整 bounded 结构（count/depth、排序、唯一 keys、无循环/多余页、版本及 stamp 标志）与实际 SQLite payload 均验证。只针对 owner 明确退休、非当前、非任何 pin 的已知 root 标记其 closure；其他全部已知 root 的内容取 union，候选页只可从退休 root 独占集合中删除；未知 orphan 不猜测清理。逐行 exact hash+payload 删除，根/页删除与 epoch CAS 同一 SQL 事务，最后再核验 current root/authority state。**从未删除版本文件、authority frames/versions、工作区、普通生成成果或依赖树**。未证实的 root、pin、损坏页、scope drift 一律拒绝，无法验证时宁可不回收。

实际 SQLite 3.46.0 严格 GCC C++20（项目已有锁定头/static lib）**3/3 PASS**，原页缓存测试 **4/4** 与原 SQLite recovery **15/15** 均通过：

| 试验 | 实测 |
|---|---|
| 15 个 protected files、2 次真实独立 typed operations，3 个 root，持久 history/process 与 reader/draft pins | stale authority head、stale epoch、缺失 root/page/pin 证明、仍 pinned root 全部拒绝；错误请求后 pin/journal 未变 |
| 受控内部 fork 子进程实际 `_exit(77)`，owner exact `waitpid` 确认完成、重新打开同一 journal | process pin 仍在；未证实 release、错误 root 凭证、旧 epoch 重放拒绝。实际 reader transaction COMMIT 后才能显式释放 reader，saved draft 继续独立阻止 root 回收，最后只保留 history pin |
| 实际 cache-only GC 页/根删除和 epoch bump 后、SQL COMMIT 前 `_exit(77)` | 重新打开时 root/page/epoch 全部回滚；重试只删除 1 个已知退休 root、**1 个独占页**，当前和 history roots 全部共享页保持、未知 orphan 保留、原 SQLite versions/authority head 完全不变；随后旧 operation 的真实 undo 不覆盖其他已提交路径，普通成果保留 |

阶段边界：这仍是保存完整小 witness 的研究验证，GC O(所有已知 roots/pages) 重算与核对，不是百万页可扩展的持久 pin 引用索引。生产需要同一权威 writer 下认证的 root commitments、实体 process handle/job/tenant 生命周期凭证、boot/owner epoch 与租约回收（未证明死活始终保留）、所有持久 draft/reader pin 清单的 crash 一致性，以及受限 hash 页 traversal/批次 GC 与 SQLite 短事务/读者竞争性能。真实 POSIX/Win/mac native namespace 未接入，未调用任意 exec/MXC/挂载。不存在新产品文件操作接口，未合入 dev。


## Alpha.85：可验证 path-copy 节点承诺（纯逻辑候选）

既有 `wte_generation_index.hpp` 的 AVL path-copy 只携带 opaque key/version/stamp token，无可单点验证的完整 head witness；现有 SQLite median 页/前缀重新扫描仍是旧 research 路径。此增量只在同一个 in-memory index 的显式 proof-enabled fixture 模式增加每个节点 canonical SHA-256 commitment。普通模式和原 Engine/持久 SQLite 权威日志不启用它。每个 proof head 包含原 U64 规范 path/version ID、revision、stamp token、完整 synthetic native FileStamp (platform, volume/object IDs, bytes, attributes, modified/changed) 与独立 content+metadata SHA，tombstone 仍是有 revision 的已知缺失。域分离、固定 little-endian 长度、左右子树摘要/height/count 和本节点 height/count 都进入承诺；旧未证明 head 不可混入；路径旋转只对新分配节点 hash，不重扫共享节点。旧 checkpoint-v1 不可编码 proof-enabled head，不默默丢掉 metadata，不解释旧 SQLite median root 为新 AVL root。

`PointAnchor` 绑定 independently verified scope kind/workspace/journal/subject IDs、project/policy/writer epoch、完整 prefix digest/sequence/generation/last operation 与 root commitment；独立 trusted journal owner 必须已有正确绑定（本纯模块从不认证 caller-supplied prefix）。`prove_point` / `verify_point` 验证指定 key 的有界 AVL 逻辑 search path 与 child commitments，区别已存在 head、带 revision 的 tombstone、真正没有受保护 ledger entry；不证明物理路径缺失、目录 membership、scope授权或可写 lease。无证明、不同 root/epoch/scope/prefix 或异常节点/shape 拒绝；同 generation 不同 journal prefix 不能复用旧证明。原真实头/文件打开、metadata/hash、whole writer custody 与 actual terminal authority 检查均未减少；本模块不做 OS I/O、挂载、执行、物化或写新日志。

新增独立测试组：20,000 synthetic完整heads；Begin 0新增节点/hash，1点/31点度量仅新节点 hash；membership/absence/tombstone、逐项篡改内容/metadata/native stamp、child digest/count/height、key/revision、路径截断/追加、scope/epoch/prefix 与旧 proof、legacy checkpoint held；完整同版本 ABA、ordinary output 不入历史、同已验证 terminal 序列重建相同 commitment。精确源 `ee2e4aedcbe8fd46cda702e597ff96c28b212c37` 已由独立归档在 GCC C++20 `-O0 -g0 -Wall -Wextra -Wpedantic -Werror` 下实际编译、执行两个测试程序，**13/13 PASS**（index 8/8 + checkpoint 5/5，均 exit 0）。20,000 节点证明模式 Begin 不增加 hash/节点，单点更新实际 14 新节点/14 hashes，31 点同事务实际 414 新节点/414 hashes；point/absence/tamper、旧 checkpoint 拒绝丢字段、原 checkpoint/pin GC 等回归均通过。算法计数不是物理磁盘性能或真实 OS proof。


## Alpha.85 后：同一已核验 root 的增量 immutable page packet（纯逻辑候选）

现有 path-copy 已证明单点只新建 O(log N) 个 AVL 节点，但旧实际 SQLite 派生缓存仍完整重放/重算全部 heads 和 prefix、逐页核验。因此本阶段只研究 **在已经独立核验的同一 owner 连续 root 之间，避免日常单次操作重新序列化全部 N 个不可变元数据页**。不将派生页作为文件授权、前像或 terminal 的证据。没有改动 Engine、SQLite journal、恢复、GC、实际物理文件或 MXC。

- 复用原 committed AVL 节点格式；从 `commit_node` 抽出同一 `encode_committed_node`，保持原域分离、规范字段字节、SHA-256 和 count/height 语义。无新格式/历史更改，也不将旧 SQLite median-root cache 当成此 AVL。
- `pack_incremental_pages` 只接受同一进程的 exact retained owner/stats、两个 independently verified prefix/root anchor，以及同作用域/项目/策略/writer epoch 的连续 generation（或经独立确认的同 generation 无文件事件）。比较 current node 的 key 在旧 AVL 的 O(log N) 定位结果与 **实际共享 immutable node 指针**；相同即剪枝整个旧子树，AVL 旋转也不必按对应左右位置猜测。新仍可达节点由原规范编码验证后按 children-first 顺序发出；旧 frontier 只保存该 key/commitment，不重写旧页。普通非文件事件不产生新页。
- `verify_incremental_pages` 独立使用已核验的 prior Pin 和 expected current anchor，而非相信 pack 声称的 root/旧 hash。只建立有界新页/frontier map，验证 canonical payload、child digest/count/height、排序区间、严格 postorder、缺失/多余/重复/循环、root closure；对共享 frontier 在旧 AVL 查 exact key+commitment，并仅沿两端下降验证它在新的合法 key 范围内。未知/篡改/不同 owner or scope 或 guard 不明一律拒绝。统计值不构成权威。
- 每包最多 8192 新页、8 MiB canonical page bytes、8193 旧 frontier；超限不返回部分包。对于 P 个新可达节点和 F 个共享 frontier，导出 O((P+F) log N) 旧树查找、O(P) 规范编码，验证同阶且加有界极端路径检查；包只是局部元数据，不是物理工作目录或数据文件副本。旧 immutable 版本、先前 root 与历史引用均不删除；旧数据行如未来重复存储必须再比较 exact payload。
- 前提仍是可信宿主先证明真实 journal/terminal、root/epoch 与实际 FD/HANDLE/bytes/目录身份，未合作外部 writer、unknown exec/range、未决 recovery、旧 cache-only root 一律不得借此减少原 physical fencing。跨进程持久 prior-root membership/lease、同 DB atomic derived commit、完整真实 prefix 和 physical source 检验仍未接入。日常真实 Engine 当前仍完整核验，不声称此研究已实现产品 O(log N) 总体延迟。

复现：在本研究目录使用现有 GCC C++20，不新增依赖、不读取任何用户 workspace：

```sh
g++ -std=c++20 -O2 -Wall -Wextra -Wpedantic -Werror wte_incremental_page_pack_test.cpp -o /path/to/private-test-binary
/path/to/private-test-binary
```

测试的 20,000 个 synthetic heads、1 个更新、31 个更新报告新可达页、共享 frontier、实际访问/旧树比较次数与规范 payload bytes；显式测试 oracle 另全走两棵树，核验「已有页 + packet」确实包含全部新 root 所需页且不更改旧页。实际 AVL root 旋转、非文件帧、tombstone、同版本 ABA、旧历史引用、非法字段/重复/顺序/超限/foreign scope/prefix 负例均在测试。初次源码已通过 GCC14.2 strict `-fsyntax-only`（新 fixture 与原 generation/checkpoint index fixture），随后在独立测试目录完成下面实际运行。没有创建/挂载/修改实际用户文件或执行外部 workload。

### 实际独立运行结果

精确研究源码 `655f8eb6f3ab1b1d5597e1cfa50c4deed58a207d`,
tree `a7775a2938c1b7500375fb19f2150fb9abb31cc6` 在 GCC14.2 C++20
`-O2 -Wall -Wextra -Wpedantic -Werror` 下实际构建并运行新 packet fixture，
**4/4 PASS**。同条件旧 generation index 回归 **8/8 PASS**，无改变旧 hash/authority 语义。

| 完整合成受保护集合 | 新可达页 | 旧共享 frontier | 实际访问节点 | 旧 AVL 查找步数 | 独立核验旧树步数 | 规范新 page bytes |
|---|---:|---:|---:|---:|---:|---:|
| 20,000 heads，1 次单键更新 | 14 | 13 | 27 | 209 | 272 | 6,930 |
| 同集合，31 个 touched keys 的同一 terminal | 240 | 206 | 446 | 4,732 | 3,618 | 118,800 |

旧 path-copy 回归中另一个 key 分布夹具的 31 点累计建新节点为 414；本包的 240 是当前可达规范新页，不复制同一事务中的中间弃用节点。两者并非同一测量条件，不能据此宣称缩小比例，更不能混作磁盘 I/O。
真实测试还验证损坏、重复、out-of-order/超限、foreign/stale scope/epoch 拒绝，
实际 AVL 旋转、无文件帧不增加页、tombstone/undo/同版本 ABA、旧 immutable
版本仍保留；测试 oracle 另全量核对两棵树包含的规范页。日志：
`wte_incremental_page_pack_test.log`、`wte_generation_index_test.log`。
这是实际 C++ 合成元数据 fixture 的算法计数，不是生产 SQLite DB/WAL 字节数、
磁盘 copy-up、RSS、文件扫描延时或突破整个 workspace 的吞吐。

旧 v1 checkpoint 回归实际 `-O0` strict **5/5 PASS**
（`wte_generation_checkpoint_test_debug.log`）。在 GCC14.2 `-O2 -Werror`
的原临时 `Head` move 处编译诊断 `maybe-uninitialized`：`Head::evidence{}`
原本即为 disengaged optional，legacy v1 不含完整 physical witness。没有放宽警告；
此后窄修将已保留容量 vector 中的 row/Head 原位 value-initialize，再赋原四个
字段，非零版本才 emplace，evidence 保持明确空值。相同 exact C++ 源在
`-O2 -Wall -Wextra -Wpedantic -Werror -S -o -` optimized codegen 的原写法
独立复现 exit1，修正后 exit0（汇编 stdout，不生成/运行 binary）。
修正后精确源 `ba360a949f658c433301b8799bbb00e3125bd206`、tree `aea0acce386d07663336c4cc26f9bb6d5b3a7c7e` 的旧 checkpoint 在相同 GCC14.2 `-O2 -Wall -Wextra -Wpedantic -Werror` 下实际生成并执行 binary，**5/5 PASS**（日志 `wte-checkpoint-optimized.nVCv9P/wte_generation_checkpoint_test.log`）：真实原有私有派生缓存及 tail 重建 1,651→532 个 root 节点分配、16,566 bytes，损坏/外来/部分缓存与未知 pin/lease 拒绝仍通过。此后累计新 pack4、原 index8、修正 checkpoint5，共 **17/17 实际 O2**；packet 与 index 源自先前已测 `655f8eb`，本修复只触及 legacy checkpoint 初始化和文档，未改变两者源码或 authority 行为。未实施实际 workspace 不可变层或生产物理扫描削减。
