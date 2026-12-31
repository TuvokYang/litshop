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
